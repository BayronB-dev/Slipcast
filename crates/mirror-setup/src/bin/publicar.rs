//! Prepara lo que se publica para que los PC se actualicen. No sube nada y no ve nunca la clave secreta: la
//! firma la hace OpenSSL. `scripts/publicar.sh` da los pasos en orden.
//!
//! `publicar preparar <paquete> <carpeta> <por firmar> [--novedad <frase>]... [--news <frase>]... [--requiere <condición>]...`
//!     Parte el paquete en `<carpeta>/partes` y escribe aparte lo que hay que firmar. `--news` son las mismas
//!     novedades en inglés, en el mismo orden: ninguna, o tantas como `--novedad`. Conserva la versión
//!     anterior que hubiera en `<carpeta>/estable/aviso`, por si la nueva no sirve en algún PC. Con el paquete
//!     que ya estaba publicado, solo renueva la fecha.
//! `openssl pkeyutl -sign -rawin -inkey <clave.pem> -in <por firmar> -out <firma>`
//! `publicar sellar <por firmar> <firma> <número de clave> <carpeta>`
//!     Junta las dos cosas en `<carpeta>/estable/aviso`, si un PC las aceptaría.
//! `publicar comprobar <dirección>`
//!     Baja lo publicado como lo haría un PC. Es obligatorio después de subirlo.

use mirror_setup::fetch;
use mirror_setup::keys::KEYS;
use mirror_setup::notice::{hex, seal, Blob, Key, Notice, Release, MAX_LEN};
use mirror_setup::package::Package;
use mirror_setup::state::Seen;
use mirror_setup::version::is_newer;
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type Outcome<T> = Result<T, Box<dyn Error>>;

const DAY_MS: u64 = 24 * 3600 * 1000;
/// Sirve para descubrir que alguien retiene las novedades. Hay que publicar algo antes, aunque sea lo mismo.
const LIFE_MS: u64 = 180 * DAY_MS;
/// Lo que cabe en la ventana del PC.
const MAX_NEWS: usize = 3;
const MAX_NEWS_LEN: usize = 140;

fn main() -> ExitCode {
    let Err(why) = obey() else { return ExitCode::SUCCESS };
    eprintln!("No se pudo: {why}.");
    ExitCode::FAILURE
}

fn obey() -> Outcome<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    match words[..] {
        ["preparar", package, folder, unsigned, ref options @ ..] => {
            let notice = prepare(Path::new(package), Path::new(folder), read_options(options)?, now_ms)?;
            if Path::new(unsigned).parent().is_some_and(|parent| same_folder(parent, Path::new(folder))) {
                return Err("lo que hay que firmar no puede quedar en la carpeta que se publica".into());
            }
            fs::write(unsigned, notice.unsigned())?;
            for release in &notice.releases {
                let (parts, size) = (release.package.parts.len(), release.package.size as f64 / 1e6);
                println!("{}: {parts} partes, {size:.1} MB", release.version);
            }
            println!("serie {}; falta firmar {unsigned}", notice.series);
        }
        ["sellar", unsigned, signature, number, folder] => {
            let (unsigned, signature) = (read(Path::new(unsigned))?, read(Path::new(signature))?);
            let key = number.parse().map_err(|_| format!("la clave es un número, no «{number}»"))?;
            let notice = finish(&unsigned, &signature, key, Path::new(folder), &KEYS, now_ms)?;
            println!("aviso {} sellado con la clave {number}", notice.series);
        }
        ["comprobar", base] => check(base, &KEYS, now_ms)?,
        _ => return Err("hay que pedir «preparar», «sellar» o «comprobar», con lo que pide cada una".into()),
    }
    Ok(())
}

fn read(file: &Path) -> Outcome<Vec<u8>> {
    fs::read(file).map_err(|why| format!("{}: {why}", file.display()).into())
}

fn same_folder(one: &Path, other: &Path) -> bool {
    matches!((one.canonicalize(), other.canonicalize()), (Ok(one), Ok(other)) if one.starts_with(&other))
}

/// Lo que se dice de una versión, además del paquete.
#[derive(Debug, Default, PartialEq)]
struct Options {
    news: Vec<String>,
    news_en: Vec<String>,
    requires: Vec<String>,
}

fn read_options(options: &[&str]) -> Outcome<Options> {
    let mut read = Options::default();
    for option in options.chunks(2) {
        match *option {
            ["--novedad", text] => read.news.push(sentence(text)?),
            // Pasarlas cambiadas es fácil, y nadie lo vería hasta que alguien las leyera en su PC.
            ["--news", text] if text.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '¿', '¡', '«']) => {
                return Err(format!("--news va en inglés, y esto no lo parece: {text}").into());
            }
            ["--news", text] => read.news_en.push(sentence(text)?),
            ["--requiere", what] => read.requires.push(what.to_owned()),
            _ => return Err(format!("no se entiende {}", option.join(" ")).into()),
        }
    }
    let (spanish, english) = (read.news.len(), read.news_en.len());
    if spanish > MAX_NEWS {
        return Err(format!("caben {MAX_NEWS} novedades y hay {spanish}").into());
    }
    if english != 0 && english != spanish {
        return Err(
            format!("hay {spanish} --novedad y {english} --news: son las mismas en los dos idiomas").into()
        );
    }
    Ok(read)
}

fn sentence(text: &str) -> Outcome<String> {
    if text.chars().count() > MAX_NEWS_LEN {
        return Err(format!("esa novedad pasa de {MAX_NEWS_LEN} caracteres: {text}").into());
    }
    if text.trim().is_empty() || text.contains(char::is_control) {
        return Err("una novedad es una sola frase".into());
    }
    Ok(text.trim().to_owned())
}

/// Deja las partes en la carpeta y devuelve el aviso, todavía sin firmar.
fn prepare(package: &Path, folder: &Path, options: Options, now_ms: u64) -> Outcome<Notice> {
    let bytes = read(package)?;
    let version = Package::open(&bytes).map_err(|_| "el paquete está dañado")?.version().to_owned();
    let parts = folder.join("partes");
    fs::create_dir_all(&parts)?;
    fs::create_dir_all(folder.join("estable"))?;
    let published = match fs::read(folder.join("estable").join("aviso")) {
        Ok(bytes) => Some(published(&bytes).ok_or("no se entiende el aviso que ya estaba publicado")?),
        Err(_) => None,
    };
    let package = Blob::split(&bytes, |name, piece| fs::write(parts.join(name), piece))?;
    let Options { news, news_en, requires } = options;
    let release = Release { version, requires, news, news_en, package };
    // Ningún PC la elegiría, ni siquiera uno que cumpla todo lo que pide.
    let probe =
        Notice { series: 0, issued_ms: 0, expires_ms: 0, base: None, releases: vec![release.clone()] };
    let from = release.requires.iter().find_map(|what| what.strip_prefix("desde-")).unwrap_or("0.0.0");
    if probe.best(from, &[], u32::MAX).is_none() {
        return Err(format!("nadie podría instalar la {} con esas condiciones", release.version).into());
    }

    // La hora no necesita que se guarde nada. Si el reloj se atrasó, manda la anterior.
    let last = published.as_ref().map_or(0, |notice| notice.series);
    let series = (now_ms / 1000).max(last + 1);
    let older = |old: &Release| is_newer(&release.version, &old.version);
    let before = published.into_iter().flat_map(|notice| notice.releases).find(older);
    let releases: Vec<Release> = [Some(release.clone()), before].into_iter().flatten().collect();
    let notice = Notice { series, issued_ms: now_ms, expires_ms: now_ms + LIFE_MS, base: None, releases };

    let used: Vec<&String> =
        notice.releases.iter().flat_map(|release| &release.package.parts).map(|part| &part.sha256).collect();
    for file in fs::read_dir(&parts)?.flatten() {
        if !used.iter().any(|name| file.file_name() == name.as_str()) {
            fs::remove_file(file.path())?;
        }
    }
    Ok(notice)
}

/// Lo que dice un aviso propio, sin comprobar la firma: solo sirve para seguir la cuenta.
fn published(bytes: &[u8]) -> Option<Notice> {
    let end = bytes.iter().position(|byte| *byte == b'\n')?;
    serde_json::from_slice(&bytes[end + 1..]).ok()
}

/// Sella el aviso y lo deja en su sitio si un PC lo aceptaría y están todas sus partes.
fn finish(
    unsigned: &[u8],
    signature: &[u8],
    number: u32,
    folder: &Path,
    keys: &[Key],
    now_ms: u64,
) -> Outcome<Notice> {
    let sealed = seal(unsigned, number, signature).ok_or("eso no lo escribió «preparar»")?;
    let (notice, _) = Notice::open(&sealed, keys, &Seen::default(), now_ms)
        .map_err(|why| format!("ningún PC lo aceptaría: {why}. Las claves están en src/keys.rs"))?;
    for part in notice.releases.iter().flat_map(|release| &release.package.parts) {
        let content = read(&folder.join("partes").join(&part.sha256))?;
        if hex(&Sha256::digest(&content)) != part.sha256 {
            return Err(format!("la parte {} no es la que se anuncia", part.sha256).into());
        }
    }
    fs::write(folder.join("estable").join("aviso"), sealed)?;
    Ok(notice)
}

fn check(base: &str, keys: &[Key], now_ms: u64) -> Outcome<()> {
    let stop = AtomicBool::new(false);
    let bytes = fetch::get(&format!("{base}/estable/aviso"), MAX_LEN, &stop)?;
    let (notice, seen) = Notice::open(&bytes, keys, &Seen::default(), now_ms)?;
    let days = (notice.expires_ms - now_ms) / DAY_MS;
    println!("aviso {} bueno, firmado con la clave {}; caduca en {days} días", seen.series, seen.key);
    for release in &notice.releases {
        let begun = Instant::now();
        let file = std::env::temp_dir().join(format!("mirror-publicado-{}", std::process::id()));
        let brought = fetch::bring(base, &release.package, &file, &stop, |_| {});
        let content = fs::read(&file);
        let _ = fs::remove_file(&file);
        brought.map_err(|why| format!("la {} no se puede bajar: {why}", release.version))?;
        let content = content?;
        let package = Package::open(&content).map_err(|_| "el paquete está dañado")?;
        if package.version() != release.version {
            return Err(format!("anuncia la {} y trae la {}", release.version, package.version()).into());
        }
        println!("{}: bajada y comprobada en {:.1?}", release.version, begun.elapsed());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use mirror_setup::package::write_package;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;

    const NOW: u64 = 1_798_060_000_000;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mirror-publicar-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// Un paquete de esa versión, de varias partes: esto no se puede comprimir.
        fn package(&self, version: &str) -> PathBuf {
            let mut noise = version.bytes().fold(7u32, |sum, byte| sum.wrapping_mul(31) ^ u32::from(byte));
            let mut next = || {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (noise >> 24) as u8
            };
            let content: Vec<u8> = (0..9_000_000).map(|_| next()).collect();
            let mut bytes = Vec::new();
            write_package(version, &[("slipcast-host.exe", &content)], &mut bytes).unwrap();
            let path = self.0.join(format!("{version}.paquete"));
            fs::write(&path, bytes).unwrap();
            path
        }

        fn public(&self) -> PathBuf {
            self.0.join("publico")
        }

        fn prepare(&self, version: &str, now_ms: u64) -> Notice {
            prepare(&self.package(version), &self.public(), Options::default(), now_ms).unwrap()
        }

        fn parts(&self) -> usize {
            fs::read_dir(self.public().join("partes")).unwrap().count()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn secret() -> SigningKey {
        SigningKey::from_bytes(&[5; 32])
    }

    fn keys() -> [Key; 1] {
        [Key::new(1, &hex(secret().verifying_key().as_bytes()))]
    }

    fn publish(temp: &Temp, notice: &Notice, now_ms: u64) -> Outcome<Notice> {
        let unsigned = notice.unsigned();
        let signature = secret().sign(&unsigned).to_bytes();
        finish(&unsigned, &signature, 1, &temp.public(), &keys(), now_ms)
    }

    #[test]
    fn se_conservan_las_dos_ultimas_y_la_serie_siempre_crece() {
        let temp = Temp::new("series");
        let mut last = 0;
        // La hora se atrasa un día entre la segunda y la tercera.
        for (version, now_ms) in [("0.5.0", NOW), ("0.6.0", NOW + DAY_MS), ("0.7.0", NOW)] {
            let notice = temp.prepare(version, now_ms);
            assert!(notice.series > last, "{} no pasa de {last}", notice.series);
            last = notice.series;
            assert_eq!(publish(&temp, &notice, now_ms).unwrap(), notice);
        }
        let notice = temp.prepare("0.8.0", NOW);
        let versions: Vec<_> = notice.releases.iter().map(|release| release.version.as_str()).collect();
        assert_eq!(versions, ["0.8.0", "0.7.0"]);
        let used: usize = notice.releases.iter().map(|release| release.package.parts.len()).sum();
        assert_eq!(temp.parts(), used, "ni partes de más ni de menos");
        assert_eq!(used, 6, "tres partes cada una");

        // Con la misma, solo se renueva la fecha.
        publish(&temp, &notice, NOW).unwrap();
        let renewed = temp.prepare("0.8.0", NOW + 90 * DAY_MS);
        assert_eq!(renewed.releases, notice.releases);
        assert_eq!(renewed.expires_ms, NOW + 270 * DAY_MS);
    }

    #[test]
    fn no_se_sella_lo_que_un_pc_no_aceptaria() {
        let temp = Temp::new("sellar");
        let notice = temp.prepare("0.5.0", NOW);
        let unsigned = notice.unsigned();
        let signature = secret().sign(&unsigned).to_bytes();
        let public = temp.public();
        let seal = |number, signature: &[u8], keys: &[Key]| {
            finish(&unsigned, signature, number, &public, keys, NOW).map(drop).map_err(|why| why.to_string())
        };
        assert!(seal(1, &[0; 64], &keys()).is_err(), "la firma de otra cosa");
        assert!(seal(2, &signature, &keys()).is_err(), "el número de otra clave");
        let missing = seal(1, &signature, &[Key::new(1, "")]).unwrap_err();
        assert!(missing.contains("no se conoce") && missing.contains("keys.rs"), "{missing}");
        assert!(finish(b"{}", &signature, 1, &public, &keys(), NOW).is_err());
        assert!(!public.join("estable").join("aviso").exists());

        let part = public.join("partes").join(&notice.releases[0].package.parts[0].sha256);
        let good = fs::read(&part).unwrap();
        fs::write(&part, b"otra cosa").unwrap();
        assert!(seal(1, &signature, &keys()).is_err(), "falta una parte");
        fs::write(&part, good).unwrap();
        seal(1, &signature, &keys()).unwrap();
        assert!(public.join("estable").join("aviso").exists());
    }

    /// Un servidor de archivos en este mismo equipo, como el que tendrá lo publicado.
    fn serve(folder: PathBuf) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let Some(first) = lines.next() else { continue };
                lines.take_while(|line| !line.is_empty()).for_each(drop);
                let path = first.split(' ').nth(1).unwrap_or_default().trim_start_matches('/').to_owned();
                let (status, body) = match fs::read(folder.join(path)) {
                    Ok(body) => ("200 OK", body),
                    Err(_) => ("404 Not Found", Vec::new()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
                let head = format!("{head}Connection: close\r\n\r\n");
                let _ = (&stream).write_all(&[head.as_bytes(), &body].concat());
            }
        });
        base
    }

    #[test]
    fn lo_publicado_se_comprueba_como_lo_haria_un_pc() {
        let temp = Temp::new("comprobar");
        for version in ["0.5.0", "0.6.0"] {
            publish(&temp, &temp.prepare(version, NOW), NOW).unwrap();
        }
        let base = serve(temp.public());
        check(&base, &keys(), NOW).unwrap();
        assert!(check(&base, &KEYS, NOW).is_err(), "no lo firmó ninguna de las que lleva la app");
        assert!(check(&base, &keys(), NOW + 181 * DAY_MS).is_err(), "ya caducó");
        // Falta por subir una parte.
        let part = fs::read_dir(temp.public().join("partes")).unwrap().flatten().next().unwrap();
        fs::remove_file(part.path()).unwrap();
        assert!(check(&base, &keys(), NOW).is_err());
    }

    #[test]
    fn las_novedades_y_las_condiciones_tienen_su_medida() {
        let read = |options: &[&str]| read_options(options);
        let (faster, sound) = ("Conecta más rápido.", "El sonido ya no se corta.");
        let (faster_en, sound_en) = ("Connects faster.", "The sound no longer cuts out.");
        let one = read(&["--novedad", faster, "--requiere", "windows-22000"]).unwrap();
        assert_eq!((one.news, one.requires), (vec![faster.into()], vec!["windows-22000".into()]));
        assert!(one.news_en.is_empty(), "para renovar un aviso que se publicó sin inglés");
        // El orden es el de cada idioma, vayan como vayan.
        let both = read(&["--news", faster_en, "--novedad", faster, "--novedad", sound, "--news", sound_en]);
        let both = both.unwrap();
        assert_eq!(
            (both.news, both.news_en),
            (vec![faster.into(), sound.into()], vec![faster_en.into(), sound_en.into()])
        );

        let (long, long_en) = ("á".repeat(141), "a".repeat(141));
        for wrong in [
            &["--novedad", &long][..],
            &["--novedad", "a\nb"],
            &["--novedad"],
            &["--novedades", "x"],
            &["--novedad", "x", "--news", &long_en],
            &["--novedad", "x", "--news", " "],
            &["--novedad", "x", "--novedad", "y", "--news", "x"],
            &["--news", "x"],
            &["--novedad", faster, "--news", faster],
        ] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
        assert!(read(&["--novedad", "x"].repeat(4)).is_err(), "caben tres");

        let temp = Temp::new("condiciones");
        let package = temp.package("0.5.0");
        let ask = |what: &str| {
            let options = Options { requires: vec![what.into()], ..Options::default() };
            prepare(&package, &temp.public(), options, NOW).is_ok()
        };
        assert!(ask("windows-22000") && ask("desde-0.4.0"));
        assert!(!ask("ventanas-22000") && !ask("desde-0.5.0") && !ask("desde-x"));
    }
}
