//! Las capturas de la pantalla del celular: de la página del visor a la carpeta Imágenes.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_CREATE};

/// La pantalla más grande que se le pide a un celular, sin comprimir nada, ocupa la mitad.
pub const MAX_LEN: usize = 32 << 20;
/// Lo que cabe del nombre del celular en el del archivo.
const MAX_NAME: usize = 60;

/// Si es un PNG y está entero.
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_LEN
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")
        && bytes.ends_with(b"\0\0\0\0IEND\xae\x42\x60\x82")
}

/// Donde Windows tenga puesta Imágenes, que puede no ser la carpeta de siempre.
pub fn folder() -> io::Result<PathBuf> {
    let path = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_CREATE, None)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        text.map_err(io::Error::other)?
    };
    Ok(Path::new(&path).join("Slipcast"))
}

/// Nunca encima de otra. Puede tardar: Imágenes puede estar en una unidad de red.
pub fn save(folder: &Path, phone: &str, png: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let name = name(phone, unsafe { GetLocalTime() });
    let mut copy = 1;
    loop {
        let path =
            folder.join(if copy == 1 { format!("{name}.png") } else { format!("{name} ({copy}).png") });
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let written = file.write_all(png);
                drop(file);
                if written.is_err() {
                    // Media captura no sirve.
                    let _ = fs::remove_file(&path);
                }
                return written.map(|()| path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => copy += 1,
            Err(e) => return Err(e),
        }
    }
}

/// El celular se llama como quiera su dueño, y Windows no admite cualquier nombre.
fn name(phone: &str, at: SYSTEMTIME) -> String {
    let allowed = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c };
    let clean: String = phone.chars().map(allowed).take(MAX_NAME).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let phone = Some(clean.trim_matches(['.', ' '])).filter(|name| !name.is_empty()).unwrap_or("Celular");
    format!(
        "{phone} {}-{:02}-{:02} {:02}.{:02}.{:02}",
        at.wYear, at.wMonth, at.wDay, at.wHour, at.wMinute, at.wSecond
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Un punto negro.
    pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x08\0\0\0\0\x3a\x7e\x9b\x55\
        \0\0\0\x0aIDAT\x78\x9c\x63\x60\0\0\0\x02\0\x01\x48\xaf\xa4\x71\0\0\0\0IEND\xae\x42\x60\x82";

    /// Una carpeta propia, que todavía no existe.
    pub fn some_folder() -> PathBuf {
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        std::env::temp_dir().join(format!("slipcast-capturas-{:x}", u64::from_le_bytes(random)))
    }

    #[test]
    fn solo_vale_un_png_entero() {
        assert!(is_png(PNG));
        for bad in [&b""[..], b"\x89PNG", &PNG[..PNG.len() - 1], &PNG[1..], b"GIF89a"] {
            assert!(!is_png(bad), "{bad:?}");
        }
    }

    #[test]
    fn el_nombre_vale_en_windows_con_cualquier_celular() {
        let at = SYSTEMTIME {
            wYear: 2026,
            wMonth: 1,
            wDay: 2,
            wHour: 3,
            wMinute: 4,
            wSecond: 5,
            ..Default::default()
        };
        for (phone, expected) in [
            ("moto g60", "moto g60"),
            (r"..\..\Ana: «casa»?", "Ana «casa»"),
            ("uno\ndos\t/ tres.", "uno dos tres"),
            ("CON", "CON"),
            ("ñandú 🙂", "ñandú 🙂"),
            (" . ", "Celular"),
        ] {
            assert_eq!(name(phone, at), format!("{expected} 2026-01-02 03.04.05"));
        }
        assert!(name(&"x".repeat(500), at).len() < 100);
    }

    #[test]
    fn dos_en_el_mismo_segundo_no_se_pisan() {
        let folder = some_folder();
        let saved: Vec<_> = (0..5).map(|_| save(&folder, "moto g60", PNG).unwrap()).collect();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), saved.len());
        assert!(saved.iter().all(|path| fs::read(path).unwrap() == PNG));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn se_guardan_en_imagenes() {
        assert!(folder().unwrap().is_absolute() && folder().unwrap().ends_with("Slipcast"));
    }
}
