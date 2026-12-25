//! Lo que hace el servicio antes de dejar que otra versión ocupe su sitio.

use crate::names::Paths;
use crate::notice::hex;
use crate::package::Package;
use crate::windows::{files, system_dir};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Lo que se espera a que un programa recién sacado del paquete diga su versión. Un antivirus puede querer
/// revisarlo antes.
const PATIENCE: Duration = Duration::from_secs(10);

/// Con qué se lanza el programa que hace el cambio. Tiene que sobrevivir a este servicio, que será lo primero
/// que pare: fuera del grupo de procesos que muere con él, sin ventana y con `System32` como carpeta de
/// trabajo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Errand {
    pub exe: PathBuf,
    pub arguments: Vec<String>,
}

/// Pasa lo descargado a la carpeta del cambio y saca de ahí el programa de la versión nueva, que es quien sabe
/// ponerse. Comprueba otra vez la huella, y que ese programa arranca en este PC.
pub fn prepare(paths: &Paths, version: &str, digest: &str) -> io::Result<Errand> {
    prepare_with(paths, version, digest, ask_version)
}

fn prepare_with(
    paths: &Paths,
    version: &str,
    digest: &str,
    ask: impl Fn(&Path) -> io::Result<String>,
) -> io::Result<Errand> {
    let bytes = std::fs::read(paths.download())?;
    if hex(&Sha256::digest(&bytes)) != digest {
        return Err(io::Error::other("lo descargado no es lo que se anunció"));
    }
    let package = Package::open(&bytes).map_err(|_| io::Error::other("el paquete está dañado"))?;
    if package.version() != version {
        let text = format!("el paquete trae la {} y se anunció la {version}", package.version());
        return Err(io::Error::other(text));
    }
    // Lo que dejara otro intento, también lo que alguien dijera entonces en `vivo.json`.
    files::remove(&paths.change(), true)?;
    std::fs::create_dir(paths.change())?;
    let mut host = package.host().ok_or_else(|| io::Error::other("al paquete le falta el servicio"))?;
    files::write(&paths.helper(), &mut host)?;
    let answer = ask(&paths.helper())?;
    if answer != version {
        return Err(io::Error::other(format!("el programa del paquete dice que es la {answer:?}")));
    }
    files::rename(&paths.download(), &paths.package())?;
    let package = paths.package().display().to_string();
    let arguments = ["actualizar", "--paquete", &package, "--huella", digest].map(str::to_owned);
    Ok(Errand { exe: paths.helper(), arguments: arguments.into() })
}

/// Lo que contesta `<exe> version`.
fn ask_version(exe: &Path) -> io::Result<String> {
    let mut child = Command::new(exe)
        .arg("version")
        .current_dir(system_dir()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let begun = Instant::now();
    let ended = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if begun.elapsed() > PATIENCE => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::other("el programa del paquete no contesta"));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if !ended.success() {
        return Err(io::Error::other(format!("el programa del paquete no funciona aquí: {ended}")));
    }
    let mut answer = Vec::new();
    if let Some(output) = child.stdout.take() {
        output.take(100).read_to_end(&mut answer)?;
    }
    Ok(String::from_utf8_lossy(&answer).trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::write_package;
    use std::fs;

    struct Temp(Paths);

    impl Temp {
        fn new(name: &str, package: &[u8]) -> Self {
            let root = std::env::temp_dir().join(format!("mirror-encargo-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let paths = Paths {
                program: root.join("Slipcast"),
                data: root.join("datos"),
                shortcut: root,
                desktop: PathBuf::new(),
            };
            fs::create_dir_all(paths.updates()).unwrap();
            fs::write(paths.download(), package).unwrap();
            Self(paths)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.shortcut);
        }
    }

    fn package(version: &str, name: &str) -> (Vec<u8>, String) {
        let mut bytes = Vec::new();
        write_package(version, &[("Slipcast.exe", b"app"), (name, b"host")], &mut bytes).unwrap();
        let digest = hex(&Sha256::digest(&bytes));
        (bytes, digest)
    }

    fn says(version: &str) -> impl Fn(&Path) -> io::Result<String> + '_ {
        move |exe| {
            assert_eq!(fs::read(exe).unwrap(), b"host", "ya está escrito entero");
            Ok(version.into())
        }
    }

    #[test]
    fn deja_listo_el_programa_y_su_encargo() {
        let (bytes, digest) = package("0.5.0", "slipcast-host.exe");
        let temp = Temp::new("listo", &bytes);
        let paths = &temp.0;
        fs::create_dir(paths.change()).unwrap();
        fs::write(paths.life(), b"de otra vez").unwrap();
        let errand = prepare_with(paths, "0.5.0", &digest, says("0.5.0")).unwrap();
        assert_eq!(errand.exe, paths.helper());
        let package = paths.package().display().to_string();
        assert_eq!(errand.arguments, ["actualizar", "--paquete", &package, "--huella", &digest]);
        assert!(fs::read(paths.package()).unwrap() == bytes && !paths.download().exists());
        assert!(!paths.life().exists(), "nadie ha dado todavía señales de vida");
    }

    #[test]
    fn lo_que_no_cuadra_no_se_lanza() {
        let (bytes, digest) = package("0.5.0", "slipcast-host.exe");
        let (other, other_digest) = package("0.5.0", "otro.exe");
        let zeros = "00".repeat(32);
        let silent = |_: &Path| Err(io::Error::other("no contesta"));
        let check = |name: &str, result: io::Result<Errand>, paths: &Paths| {
            assert!(result.is_err(), "{name}");
            assert!(paths.download().exists(), "{name}: se puede volver a intentar sin descargar");
        };
        let temp = Temp::new("mal", &bytes);
        check("huella", prepare_with(&temp.0, "0.5.0", &zeros, says("0.5.0")), &temp.0);
        check("versión", prepare_with(&temp.0, "0.5.1", &digest, says("0.5.1")), &temp.0);
        check("dice otra", prepare_with(&temp.0, "0.5.0", &digest, says("0.4.0")), &temp.0);
        check("no arranca", prepare_with(&temp.0, "0.5.0", &digest, silent), &temp.0);
        let temp = Temp::new("sin servicio", &other);
        check("sin servicio", prepare_with(&temp.0, "0.5.0", &other_digest, says("0.5.0")), &temp.0);
        fs::write(temp.0.download(), b"basura").unwrap();
        let digest = hex(&Sha256::digest(b"basura"));
        check("dañado", prepare_with(&temp.0, "0.5.0", &digest, says("0.5.0")), &temp.0);
    }

    #[test]
    fn un_programa_que_no_es_el_nuestro_no_pasa() {
        let system = system_dir().unwrap();
        // Busca un equipo llamado «version», no lo encuentra y termina con un error.
        assert!(ask_version(&system.join("ping.exe")).is_err());
        // Termina bien, pero dice otra cosa.
        assert!(ask_version(&system.join("cmd.exe")).unwrap().starts_with("Microsoft Windows"));
        assert!(ask_version(&system.join("no-existe.exe")).is_err());
    }
}
