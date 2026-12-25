//! Reúne en un paquete lo que el instalador llevará dentro.
//!
//! `empaquetar <salida> <versión> <archivo>...` Cada archivo se instala con el nombre que tiene.

use mirror_setup::package::{write_package, Package};
use std::io::{Error, Result};
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    let (Some(output), Some(version)) = (arguments.next(), arguments.next()) else {
        return Err(Error::other("uso: empaquetar <salida> <versión> <archivo>..."));
    };
    let mut files = Vec::new();
    for path in arguments.map(PathBuf::from) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let content = std::fs::read(&path).map_err(|e| Error::other(format!("{}: {e}", path.display())))?;
        files.push((name, content));
    }
    let files: Vec<_> = files.iter().map(|(name, content)| (name.as_str(), content.as_slice())).collect();
    let mut bytes = Vec::new();
    write_package(&version, &files, &mut bytes)?;
    let package =
        Package::open(&bytes).map_err(|_| Error::other("el paquete recién escrito no se puede abrir"))?;
    println!(
        "{} archivos, {:.1} MB que ocupan {:.1} MB, compilación {}",
        package.files().count(),
        package.size() as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        package.build()
    );
    std::fs::write(output, bytes)
}
