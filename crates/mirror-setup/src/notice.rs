//! El aviso de que hay una versión nueva: un texto corto firmado con una clave que no está en ningún servidor.
//!
//! `MIRROR-AVISO-1 <número de clave> <firma en base64url>\n` y detrás el JSON de [`Notice`]. Se firma [`SEAL`]
//! seguido del JSON tal como viaja, y se comprueba antes de interpretar nada. Quien controle el servidor o la
//! red puede callarse, pero no inventar una versión ni devolver una vieja.

use crate::state::Seen;
use crate::version::{is_newer, numbers};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;

const HEAD: &str = "MIRROR-AVISO-1";
/// Delante de lo firmado: una firma hecha para otra cosa con la misma clave no sirve aquí.
const SEAL: &[u8] = b"mirror-aviso-1\n";
pub const MAX_LEN: usize = 64 * 1024;
/// Las partes son pequeñas porque el servidor no sabe continuar una descarga cortada.
pub const PART: usize = 4 << 20;
const MAX_PART: u32 = 16 << 20;
const MAX_PACKAGE: u64 = 512 << 20;
/// Lo que puede atrasar el reloj del PC sin que un aviso recién firmado parezca del futuro.
const CLOCK_ERROR_MS: u64 = 48 * 3600 * 1000;

/// Una clave pública de las que la app lleva dentro: [`crate::keys`].
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub number: u32,
    public: Option<[u8; 32]>,
}

impl Key {
    /// `hex` son 64 cifras, o nada si la clave todavía no existe. Una mal copiada no compila.
    pub const fn new(number: u32, hex: &str) -> Self {
        let text = hex.as_bytes();
        if text.is_empty() {
            return Self { number, public: None };
        }
        assert!(text.len() == 64, "una clave pública son 64 cifras hexadecimales");
        let (mut public, mut at) = ([0; 32], 0);
        while at < 32 {
            public[at] = digit(text[at * 2]) << 4 | digit(text[at * 2 + 1]);
            at += 1;
        }
        Self { number, public: Some(public) }
    }
}

const fn digit(letter: u8) -> u8 {
    match letter {
        b'0'..=b'9' => letter - b'0',
        b'a'..=b'f' => letter - b'a' + 10,
        b'A'..=b'F' => letter - b'A' + 10,
        _ => panic!("una clave pública son 64 cifras hexadecimales"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Crece con cada aviso, también si solo se renueva la fecha.
    pub series: u64,
    pub issued_ms: u64,
    pub expires_ms: u64,
    /// Si viene, de aquí en adelante se pregunta en esta otra dirección.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// De la más nueva a la más vieja.
    pub releases: Vec<Release>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// Condiciones que el PC tiene que cumplir: `windows-<compilación>` y `desde-<versión instalada>`, como
    /// mínimo. Una que no se conozca es que no se cumple.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Qué cambia, en frases para la persona. En español, que es lo único que leen las versiones 0.4.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub news: Vec<String>,
    /// Lo mismo en inglés, frase por frase. Vacío en las versiones que se publicaron sin él.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub news_en: Vec<String>,
    pub package: Blob,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub size: u64,
    pub sha256: String,
    pub parts: Vec<Part>,
}

/// Está en `<dirección>/partes/<sha256>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub size: u32,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("no es un aviso de Slipcast")]
    Malformed,
    #[error("lo firma una clave que no se conoce")]
    UnknownKey,
    #[error("lo firma una clave ya jubilada")]
    RetiredKey,
    #[error("la firma no es buena")]
    BadSignature,
    #[error("es más viejo que el último que se vio")]
    Older,
    #[error("tiene el número del último, pero dice otra cosa")]
    Changed,
    #[error("caducó")]
    Expired,
    #[error("está firmado en el futuro: la fecha de este PC no es correcta")]
    FromTheFuture,
}

impl Notice {
    /// Comprueba un aviso recién llegado, o uno guardado. Devuelve también lo que hay que recordar de él.
    pub fn open(bytes: &[u8], keys: &[Key], seen: &Seen, now_ms: u64) -> Result<(Self, Seen), Refused> {
        use Refused::*;
        if bytes.len() > MAX_LEN {
            return Err(Malformed);
        }
        let end = bytes.iter().position(|b| *b == b'\n').ok_or(Malformed)?;
        let (head, body) = (&bytes[..end], &bytes[end + 1..]);
        let mut words = std::str::from_utf8(head).map_err(|_| Malformed)?.split(' ');
        let (Some(HEAD), Some(number), Some(signature), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Err(Malformed);
        };
        let number: u32 = number.parse().map_err(|_| Malformed)?;
        let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| Malformed)?;
        let signature = Signature::from_slice(&signature).map_err(|_| Malformed)?;
        let key =
            keys.iter().find(|key| key.number == number).and_then(|key| key.public).ok_or(UnknownKey)?;
        if number < seen.key {
            return Err(RetiredKey);
        }
        VerifyingKey::from_bytes(&key)
            .and_then(|key| key.verify_strict(&signed(body), &signature))
            .map_err(|_| BadSignature)?;

        let notice: Self = serde_json::from_slice(body).map_err(|_| Malformed)?;
        let digest = hex(&Sha256::digest(body));
        if notice.series < seen.series {
            return Err(Older);
        }
        if notice.series == seen.series && digest != seen.digest {
            return Err(Changed);
        }
        if !notice.is_sound() {
            return Err(Malformed);
        }
        if notice.issued_ms > now_ms.saturating_add(CLOCK_ERROR_MS) {
            return Err(FromTheFuture);
        }
        if notice.expires_ms <= now_ms {
            return Err(Expired);
        }
        let seen = Seen { series: notice.series, digest, key: number };
        Ok((notice, seen))
    }

    /// Quien firma se puede equivocar: mejor no hacer nada que bajar algo imposible.
    fn is_sound(&self) -> bool {
        let base = self.base.as_ref().is_none_or(|base| is_address(base));
        base && self.releases.iter().all(|release| {
            let Blob { size, sha256, parts } = &release.package;
            numbers(&release.version).is_some()
                && is_digest(sha256)
                && *size <= MAX_PACKAGE
                && parts.iter().all(|part| is_digest(&part.sha256) && (1..=MAX_PART).contains(&part.size))
                && parts.iter().map(|part| u64::from(part.size)).sum::<u64>() == *size
        })
    }

    /// La más nueva que sirve en este PC, si lo es más que la que hay y que todas las que ya fallaron en él.
    /// `build` es la compilación de Windows.
    pub fn best(&self, installed: &str, rejected: &[String], build: u32) -> Option<&Release> {
        let fits = |release: &&Release| {
            let known = rejected.iter().map(String::as_str).chain([installed]);
            known.into_iter().all(|old| is_newer(&release.version, old))
                && release.requires.iter().all(|what| meets(what, installed, build))
        };
        self.releases.iter().filter(fits).max_by_key(|release| numbers(&release.version))
    }

    /// El texto del aviso y, delante, lo que se firma con él. La firma la hace OpenSSL, y [`seal`] la une.
    pub fn unsigned(&self) -> Vec<u8> {
        signed(&serde_json::to_vec(self).unwrap_or_default())
    }
}

/// Junta lo que devolvió [`Notice::unsigned`] con su firma. Quien lo publica tiene que comprobarlo después con
/// [`Notice::open`].
pub fn seal(unsigned: &[u8], number: u32, signature: &[u8]) -> Option<Vec<u8>> {
    let body = unsigned.strip_prefix(SEAL)?;
    Some([format!("{HEAD} {number} {}\n", URL_SAFE_NO_PAD.encode(signature)).as_bytes(), body].concat())
}

fn signed(body: &[u8]) -> Vec<u8> {
    [SEAL, body].concat()
}

/// Si este PC cumple esa condición.
fn meets(what: &str, installed: &str, build: u32) -> bool {
    match what.split_once('-') {
        Some(("windows", least)) => least.parse().is_ok_and(|least: u32| build >= least),
        Some(("desde", least)) => numbers(least).is_some() && !is_newer(least, installed),
        _ => false,
    }
}

impl Blob {
    /// Parte `content` y devuelve su descripción; `keep` guarda cada parte con su nombre.
    pub fn split(content: &[u8], mut keep: impl FnMut(&str, &[u8]) -> io::Result<()>) -> io::Result<Self> {
        let mut parts = Vec::new();
        for piece in content.chunks(PART) {
            let sha256 = hex(&Sha256::digest(piece));
            keep(&sha256, piece)?;
            parts.push(Part { size: piece.len() as u32, sha256 });
        }
        Ok(Self { size: content.len() as u64, sha256: hex(&Sha256::digest(content)), parts })
    }
}

/// Sin cifrar solo se admite un servidor de pruebas en este mismo equipo.
pub fn is_address(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://127.0.0.1:")
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    pub const DAY: u64 = 24 * 3600 * 1000;
    pub const NOW: u64 = 1_800_000_000_000;

    fn secret(n: u8) -> SigningKey {
        SigningKey::from_bytes(&[n; 32])
    }

    fn key(number: u32, secret: &SigningKey) -> Key {
        Key::new(number, &hex(secret.verifying_key().as_bytes()))
    }

    pub fn keys() -> [Key; 2] {
        [key(1, &secret(1)), key(2, &secret(2))]
    }

    /// Con la clave de ese número.
    pub fn sign(notice: &Notice, number: u32) -> Vec<u8> {
        sign_with(notice, number, &secret(number as u8))
    }

    fn sign_with(notice: &Notice, number: u32, secret: &SigningKey) -> Vec<u8> {
        let unsigned = notice.unsigned();
        seal(&unsigned, number, &secret.sign(&unsigned).to_bytes()).unwrap()
    }

    fn release(version: &str) -> Release {
        let package = Blob::split(version.as_bytes(), |_, _| Ok(())).unwrap();
        let (requires, news, news_en) = (Vec::new(), Vec::new(), Vec::new());
        Release { version: version.into(), requires, news, news_en, package }
    }

    pub fn notice(series: u64, versions: &[&str]) -> Notice {
        let releases = versions.iter().map(|version| release(version)).collect();
        Notice { series, issued_ms: NOW - DAY, expires_ms: NOW + 60 * DAY, base: None, releases }
    }

    fn open(bytes: &[u8], seen: &Seen) -> Result<(Notice, Seen), Refused> {
        Notice::open(bytes, &keys(), seen, NOW)
    }

    #[test]
    fn ida_y_vuelta() {
        let sent = notice(7, &["0.5.0"]);
        let (read, seen) = open(&sign(&sent, 1), &Seen::default()).unwrap();
        assert_eq!(read, sent);
        assert_eq!((seen.series, seen.key), (7, 1));
        open(&sign(&sent, 1), &seen).expect("el mismo vale otra vez");
    }

    #[test]
    fn nada_alterado_ni_cortado_pasa() {
        let good = sign(&notice(7, &["0.5.0"]), 1);
        for at in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[at] ^= 1 << bit;
                assert!(open(&bad, &Seen::default()).is_err(), "byte {at}, bit {bit}");
            }
            assert!(open(&good[..at], &Seen::default()).is_err(), "cortado en {at}");
        }
        assert_eq!(open(&vec![b'x'; MAX_LEN + 1], &Seen::default()), Err(Refused::Malformed));
    }

    #[test]
    fn solo_firman_las_claves_que_lleva_la_app() {
        let sent = notice(7, &["0.5.0"]);
        assert_eq!(open(&sign(&sent, 3), &Seen::default()), Err(Refused::UnknownKey));
        assert_eq!(open(&sign_with(&sent, 1, &secret(3)), &Seen::default()), Err(Refused::BadSignature));
        assert_eq!(open(&sign_with(&sent, 2, &secret(1)), &Seen::default()), Err(Refused::BadSignature));
    }

    /// Antes de que el autor cree las suyas. Una clave de ceros no es lo mismo que ninguna: es una de las que
    /// cualquiera puede imitar.
    #[test]
    fn sin_claves_no_vale_ningun_aviso() {
        let sent = sign(&notice(7, &["0.5.0"]), 1);
        let missing = [Key::new(1, ""), Key::new(2, "")];
        assert_eq!(Notice::open(&sent, &missing, &Seen::default(), NOW), Err(Refused::UnknownKey));
        let zeros = [Key::new(1, &"00".repeat(32))];
        let unsigned = notice(7, &["6.6.6"]).unsigned();
        let forged = seal(&unsigned, 1, &[0; 64]).unwrap();
        assert_eq!(Notice::open(&forged, &zeros, &Seen::default(), NOW), Err(Refused::BadSignature));
    }

    #[test]
    fn una_clave_se_lee_de_su_texto() {
        assert_eq!(Key::new(1, &"0aF1".repeat(16)).public, Some([0x0A, 0xF1].repeat(16).try_into().unwrap()));
        for wrong in ["0a", &"0a".repeat(33), &"0g".repeat(32), &"ñ".repeat(32)] {
            assert!(std::panic::catch_unwind(|| Key::new(1, wrong)).is_err(), "{wrong}");
        }
    }

    /// Hecha con OpenSSL 3.5.7 y una clave que ya no existe:
    /// `openssl pkeyutl -sign -rawin -inkey clave.pem -in aviso.por-firmar`.
    #[test]
    fn vale_lo_que_firma_openssl() {
        let unsigned = include_bytes!("../tests/aviso.por-firmar");
        let signature = include_bytes!("../tests/aviso.firma");
        let public = include_str!("../tests/aviso.clave").trim();
        let sealed = seal(unsigned, 1, signature).unwrap();
        let (notice, _) = Notice::open(&sealed, &[Key::new(1, public)], &Seen::default(), NOW).unwrap();
        assert_eq!(notice.releases[0].version, "0.5.0");
        let mut spoiled = unsigned.to_vec();
        *spoiled.last_mut().unwrap() = b' ';
        let sealed = seal(&spoiled, 1, signature).unwrap();
        let opened = Notice::open(&sealed, &[Key::new(1, public)], &Seen::default(), NOW);
        assert_eq!(opened, Err(Refused::BadSignature));
    }

    /// El servidor tomado puede servir un aviso viejo de verdad, con un fallo ya conocido.
    #[test]
    fn no_se_vuelve_a_un_aviso_anterior() {
        let old = sign(&notice(6, &["0.4.0"]), 1);
        let (_, seen) = open(&sign(&notice(7, &["0.5.0"]), 1), &Seen::default()).unwrap();
        assert_eq!(open(&old, &seen), Err(Refused::Older));
        assert_eq!(open(&sign(&notice(7, &["0.4.9"]), 1), &seen), Err(Refused::Changed));
    }

    /// Si se filtra la principal basta con firmar una vez con la de repuesto.
    #[test]
    fn la_de_repuesto_jubila_a_la_principal() {
        let (_, seen) = open(&sign(&notice(8, &["0.5.0"]), 2), &Seen::default()).unwrap();
        assert_eq!(open(&sign(&notice(9, &["6.6.6"]), 1), &seen), Err(Refused::RetiredKey));
        open(&sign(&notice(9, &["0.5.1"]), 2), &seen).unwrap();
    }

    #[test]
    fn caduca_y_no_puede_venir_del_futuro() {
        let sent = sign(&notice(7, &["0.5.0"]), 1);
        let at = |now| Notice::open(&sent, &keys(), &Seen::default(), now).map(drop);
        assert_eq!(at(NOW + 61 * DAY), Err(Refused::Expired));
        assert_eq!(at(NOW - 10 * DAY), Err(Refused::FromTheFuture));
        assert_eq!(at(NOW - 2 * DAY), Ok(()), "un reloj algo atrasado no lo impide");
        let forever = Notice { issued_ms: u64::MAX, expires_ms: u64::MAX, ..notice(7, &[]) };
        assert_eq!(open(&sign(&forever, 1), &Seen::default()), Err(Refused::FromTheFuture));
    }

    #[test]
    fn se_ofrece_la_mas_nueva_que_sirva() {
        let mut sent = notice(7, &["0.10.0", "0.9.1", "0.4.0"]);
        let best = |sent: &Notice, installed: &str, rejected: &[&str]| {
            let rejected: Vec<String> = rejected.iter().map(ToString::to_string).collect();
            sent.best(installed, &rejected, 22000).map(|release| release.version.clone())
        };
        assert_eq!(best(&sent, "0.4.0", &[]).as_deref(), Some("0.10.0"), "aunque se salte la 0.9.1");
        assert_eq!(best(&sent, "0.10.0", &[]), None);
        assert_eq!(best(&sent, "0.11.0", &[]), None, "nunca hacia atrás");
        for unknown in
            ["algo-que-esta-version-no-conoce", "windows-22001", "windows-", "desde-0.4.1", "desde-x"]
        {
            sent.releases[0].requires = vec!["windows-22000".into(), unknown.into()];
            assert_eq!(best(&sent, "0.4.0", &[]).as_deref(), Some("0.9.1"), "{unknown}");
        }
        sent.releases[0].requires = vec!["windows-22000".into(), "desde-0.4.0".into()];
        assert_eq!(best(&sent, "0.4.0", &[]).as_deref(), Some("0.10.0"));
        // La que falló en este PC no vuelve, ni ninguna más vieja.
        assert_eq!(best(&sent, "0.4.0", &["0.10.0"]), None);
        assert_eq!(best(&sent, "0.4.0", &["0.9.1", "0.5.0"]).as_deref(), Some("0.10.0"));
    }

    /// Un aviso de mañana puede traer más cosas: las que no se conozcan no molestan.
    #[test]
    fn los_campos_nuevos_no_lo_rompen() {
        let mut json = serde_json::to_value(notice(7, &["0.5.0"])).unwrap();
        json["color"] = "azul".into();
        json["releases"][0]["firma_de_windows"] = "x".into();
        let unsigned = signed(&serde_json::to_vec(&json).unwrap());
        let bytes = seal(&unsigned, 1, &secret(1).sign(&unsigned).to_bytes()).unwrap();
        assert_eq!(open(&bytes, &Seen::default()).unwrap().0, notice(7, &["0.5.0"]));
    }

    /// El aviso de la 0.4.4 no trae el inglés, y el de la 0.5.0 lo tienen que entender también los PC con una 0.4.
    #[test]
    fn el_ingles_de_las_novedades_puede_faltar() {
        let mut sent = notice(7, &["0.5.0"]);
        sent.releases[0].news = vec!["Conecta más rápido.".into()];
        let json = |notice: &Notice| serde_json::to_value(notice).unwrap()["releases"][0].clone();
        assert_eq!(json(&sent).get("news_en"), None, "si no lo hay, el aviso no cambia");
        assert_eq!(open(&sign(&sent, 1), &Seen::default()).unwrap().0, sent);

        sent.releases[0].news_en = vec!["Connects faster.".into()];
        assert_eq!(json(&sent)["news"][0], "Conecta más rápido.", "lo que lee una 0.4 sigue en su sitio");
        assert_eq!(open(&sign(&sent, 1), &Seen::default()).unwrap().0, sent);
    }

    #[test]
    fn lo_imposible_no_se_intenta_bajar() {
        let bad: [fn(&mut Notice); 6] = [
            |n| n.releases[0].package.size += 1,
            |n| n.releases[0].package.sha256 = "../../x".into(),
            |n| n.releases[0].package.parts[0].sha256.make_ascii_uppercase(),
            |n| n.releases[0].package.parts[0].size = 0,
            |n| n.releases[0].version = "0.5".into(),
            |n| n.base = Some("http://otro.sitio".into()),
        ];
        for (n, spoil) in bad.into_iter().enumerate() {
            let mut sent = notice(7, &["0.5.0"]);
            // Una huella con letras, para que ponerlas en mayúsculas cambie algo.
            sent.releases[0].package.parts[0].sha256 = "ab".repeat(32);
            assert!(sent.is_sound());
            spoil(&mut sent);
            let opened = open(&sign(&sent, 1), &Seen::default());
            assert_eq!(opened, Err(Refused::Malformed), "{n}");
        }
    }
}
