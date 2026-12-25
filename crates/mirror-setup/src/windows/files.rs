//! Archivos y carpetas.

use super::Plain;
use std::any::Any;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, MoveFileExW, DELETE, FILE_FLAG_DELETE_ON_CLOSE, MOVEFILE_DELAY_UNTIL_REBOOT,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

/// Cuánto se espera a que un antivirus o una ventana suelten lo que retienen.
const PATIENCE: Duration = Duration::from_secs(8);

pub fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn is_busy(error: &io::Error) -> bool {
    [ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION]
        .iter()
        .any(|code| error.raw_os_error() == Some(code.0 as i32))
}

fn insist<T>(mut run: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match run() {
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

/// El turno. `None` si alguien lo sigue teniendo después de `patience`.
pub fn lock(path: &Path, patience: Duration) -> io::Result<Option<Box<dyn Any>>> {
    let deadline = Instant::now() + patience;
    loop {
        let opened = OpenOptions::new()
            .access_mode(GENERIC_WRITE.0 | DELETE.0)
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(path);
        match opened {
            Ok(file) => return Ok(Some(Box::new(file))),
            // Mientras se borra el del anterior, Windows no lo da por ocupado: dice que no hay permiso.
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) => return Ok(None),
            Err(error) => return Err(error),
        }
    }
}

pub fn free_space(dir: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut bytes), None, None) }.plain()?;
    Ok(bytes)
}

pub fn size(path: &Path) -> Option<u64> {
    let info = path.symlink_metadata().ok()?;
    if !info.is_dir() {
        return Some(info.len());
    }
    Some(path.read_dir().ok()?.flatten().filter_map(|entry| size(&entry.path())).sum())
}

pub fn write(path: &Path, source: &mut dyn Read) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    let mut buffer = vec![0; 256 * 1024];
    loop {
        match source.read(&mut buffer)? {
            0 => break,
            len => file.write_all(&buffer[..len])?,
        }
    }
    // Sin esto, un corte de luz tras el cambio de versión podría dejar el ejecutable lleno de ceros.
    file.sync_all()
}

/// `None` si no existe.
pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match insist(|| fs::read(path)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// Cambia el contenido de un archivo, o lo crea. O queda todo lo nuevo o queda todo lo anterior, aunque se
/// corte la luz. Crea su carpeta si falta, pero no la de más arriba: la de datos tiene que nacer cerrada.
pub fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.exists()) {
        fs::create_dir(dir)?;
    }
    let draft = path.with_extension("nuevo");
    let mut file = insist(|| File::create(&draft))?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    let (from, to) = (HSTRING::from(draft.as_path()), HSTRING::from(path));
    let how = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    insist(|| unsafe { MoveFileExW(&from, &to, how) }.plain())
}

pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (HSTRING::from(from), HSTRING::from(to));
    insist(|| unsafe { MoveFileExW(&from, &to, MOVEFILE_WRITE_THROUGH) }.plain())
}

/// Un archivo, o una carpeta con lo que tenga; de un enlace a otra carpeta, solo el enlace. Borra todo lo que
/// pueda aunque algo se resista. Sin `wait` no insiste.
pub fn remove(path: &Path, wait: bool) -> io::Result<()> {
    let run = || ignore_missing(remove_now(path));
    if wait {
        insist(run)
    } else {
        run()
    }
}

fn remove_now(path: &Path) -> io::Result<()> {
    let kind = path.symlink_metadata()?.file_type();
    if kind.is_symlink_dir() {
        return fs::remove_dir(path);
    }
    if !kind.is_dir() {
        return fs::remove_file(path);
    }
    let mut result = Ok(());
    for entry in path.read_dir()? {
        result = result.and(ignore_missing(remove_now(&entry?.path())));
    }
    result?;
    fs::remove_dir(path)
}

/// Encarga a Windows que borre esta carpeta la próxima vez que arranque.
pub fn remove_at_boot(dir: &Path) -> io::Result<()> {
    bottom_up(dir, &mut |path| {
        let path = HSTRING::from(path);
        unsafe { MoveFileExW(&path, PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) }.plain()
    })
}

/// Primero lo de dentro: Windows solo borra una carpeta si está vacía.
pub(super) fn bottom_up(path: &Path, visit: &mut dyn FnMut(&Path) -> io::Result<()>) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        for entry in path.read_dir()? {
            bottom_up(&entry?.path(), visit)?;
        }
    }
    visit(path)
}
