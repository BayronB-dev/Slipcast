//! El paquete que el instalador lleva dentro: un índice y, detrás, cada archivo comprimido.
//!
//! `magia | SHA-256 de lo que sigue | longitud del índice (u32 LE) | índice (postcard) | archivos (deflate)`

use crate::names::HOST_EXE;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Write};

const MAGIC: &[u8; 8] = b"MIRROR\x00\x01";

/// El instalador está incompleto o dañado.
#[derive(Debug, PartialEq, Eq)]
pub struct DamagedPackage;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    packed: u64,
}

#[derive(Serialize, Deserialize)]
struct Index {
    version: String,
    files: Vec<Entry>,
}

pub struct Package<'a> {
    index: Index,
    build: String,
    data: &'a [u8],
}

pub type PackedFile<'a> = DeflateDecoder<&'a [u8]>;

impl<'a> Package<'a> {
    /// Comprueba el paquete entero: si lo abre, todo lo que hay dentro está bien.
    pub fn open(bytes: &'a [u8]) -> Result<Self, DamagedPackage> {
        let (hash, body) = bytes
            .strip_prefix(MAGIC)
            .and_then(|rest| rest.split_first_chunk::<32>())
            .ok_or(DamagedPackage)?;
        if Sha256::digest(body)[..] != hash[..] {
            return Err(DamagedPackage);
        }
        let (len, rest) = body.split_first_chunk::<4>().ok_or(DamagedPackage)?;
        let (index, data) = rest.split_at_checked(u32::from_le_bytes(*len) as usize).ok_or(DamagedPackage)?;
        let index = mirror_proto::decode(index).map_err(|_| DamagedPackage)?;
        Ok(Self { index, build: hash[..8].iter().map(|b| format!("{b:02x}")).collect(), data })
    }

    pub fn version(&self) -> &str {
        &self.index.version
    }

    /// Distingue dos compilaciones con el mismo número de versión.
    pub fn build(&self) -> &str {
        &self.build
    }

    pub fn size(&self) -> u64 {
        self.index.files.iter().map(|f| f.size).sum()
    }

    pub fn files(&self) -> impl Iterator<Item = (&Entry, PackedFile<'a>)> + '_ {
        let mut rest = self.data;
        self.index.files.iter().map_while(move |entry| {
            let (content, next) = rest.split_at_checked(entry.packed as usize)?;
            rest = next;
            Some((entry, DeflateDecoder::new(content)))
        })
    }

    /// El servicio, que es también quien sabe poner esta versión.
    pub fn host(&self) -> Option<PackedFile<'a>> {
        self.files().find(|(entry, _)| entry.name == HOST_EXE).map(|(_, content)| content)
    }
}

/// Empaqueta los archivos dados: el nombre que tendrán instalados y su contenido.
pub fn write_package(version: &str, files: &[(&str, &[u8])], out: &mut impl Write) -> io::Result<()> {
    let mut index = Index { version: version.into(), files: Vec::new() };
    let mut data = Vec::new();
    for &(name, content) in files {
        if !is_plain_name(name) || index.files.iter().any(|f| f.name.eq_ignore_ascii_case(name)) {
            let text = format!("nombre repetido o no válido: {name:?}");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, text));
        }
        let start = data.len();
        let mut encoder = DeflateEncoder::new(&mut data, Compression::best());
        encoder.write_all(content)?;
        encoder.finish()?;
        index.files.push(Entry {
            name: name.into(),
            size: content.len() as u64,
            packed: (data.len() - start) as u64,
        });
    }
    let index = mirror_proto::encode(&index);
    let body = [&(index.len() as u32).to_le_bytes(), &index[..], &data].concat();
    out.write_all(MAGIC)?;
    out.write_all(&Sha256::digest(&body))?;
    out.write_all(&body)
}

/// Un nombre que no puede salir de la carpeta donde se escribe.
fn is_plain_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.ends_with('.')
        && !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn packed(version: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        write_package(version, files, &mut out).unwrap();
        out
    }

    #[test]
    fn ida_y_vuelta_en_una_carpeta() {
        let mut noise = 7u32;
        let random: Vec<u8> = (0..300_000)
            .map(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (noise >> 24) as u8
            })
            .collect();
        let files = [("Slipcast.exe", &[0x4D; 900_000][..]), ("Slipcast.apk", &random), ("vacio.dll", &[])];
        let bytes = packed("1.2.3", &files);
        assert!(bytes.len() < 400_000, "no comprime: {}", bytes.len());

        let package = Package::open(&bytes).unwrap();
        assert_eq!(package.version(), "1.2.3");
        assert_eq!(package.size(), 1_200_000);
        let dir = std::env::temp_dir().join(format!("mirror-paquete-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (entry, mut content) in package.files() {
            let copied =
                io::copy(&mut content, &mut fs::File::create(dir.join(&entry.name)).unwrap()).unwrap();
            assert_eq!(copied, entry.size);
        }
        let written: Vec<_> = files.iter().map(|(name, _)| fs::read(dir.join(name)).unwrap()).collect();
        let count = fs::read_dir(&dir).unwrap().count();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(count, 3);
        for ((name, original), written) in files.iter().zip(&written) {
            assert!(original == written, "{name} no es igual");
        }
    }

    #[test]
    fn la_compilacion_cambia_con_el_contenido_y_no_con_la_hora() {
        let build = |content: &[u8]| {
            Package::open(&packed("1.0.0", &[("Slipcast.exe", content)])).unwrap().build().to_owned()
        };
        assert_eq!(build(b"uno"), build(b"uno"));
        assert_ne!(build(b"uno"), build(b"dos"));
    }

    #[test]
    fn un_paquete_danado_no_pasa_por_bueno() {
        let good =
            packed("1.0.0", &[("a.dll", b"contenido de a, contenido de a"), ("b.dll", b"contenido de b")]);
        assert!(Package::open(&good).is_ok());
        for len in 0..good.len() {
            assert!(Package::open(&good[..len]).is_err(), "cortado en {len}");
        }
        assert!(Package::open(&[&good[..], &[0]].concat()).is_err(), "con un byte de más");
        for at in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[at] ^= 1 << bit;
                assert!(Package::open(&bad).is_err(), "byte {at}, bit {bit}");
            }
        }
    }

    #[test]
    fn un_nombre_no_puede_salir_de_la_carpeta() {
        let bad =
            ["", ".", "..", r"..\x", "../x", r"sub\x", "sub/x", r"C:\x", "x:y", "x.", "ñ.dll", "a b.dll"];
        for name in bad {
            assert!(write_package("1.0.0", &[(name, b"x")], &mut Vec::new()).is_err(), "acepta {name:?}");
        }
        assert!(write_package("1.0.0", &[("x", b"x"), ("X", b"x")], &mut Vec::new()).is_err(), "repetido");
    }
}
