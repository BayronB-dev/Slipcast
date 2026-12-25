//! Registro de la app: la versión instalada no tiene consola donde leer lo que falla.
//!
//! Va en la carpeta de la cuenta del usuario y nunca lleva lo que se escribe, se copia o se ve.

use log::{Level, LevelFilter, Log, Metadata, Record};
use parking_lot::Mutex;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::Win32::System::SystemInformation::GetLocalTime;

const FILE: &str = "registro.log";
const MAX_SIZE: u64 = 512 * 1024;

struct Journal {
    path: Option<PathBuf>,
    output: Mutex<Option<(File, u64)>>,
}

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Donde la app deja lo suyo, en la cuenta del usuario.
pub fn folder() -> PathBuf {
    FOLDER.get().cloned().unwrap_or_else(std::env::temp_dir)
}

/// Las últimas líneas enteras que quepan en esos bytes. Si el registro acaba de empezar, sigue por el anterior.
pub fn tail(bytes: usize) -> String {
    tail_of(&folder().join(FILE), bytes)
}

fn tail_of(path: &Path, bytes: usize) -> String {
    let read = |path: &Path| String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned();
    let mut text = read(path);
    if text.len() < bytes {
        text = read(&previous(path)) + &text;
    }
    let Some(extra) = text.len().checked_sub(bytes).filter(|extra| *extra > 0) else { return text };
    // Desde la primera línea que empieza dentro: justo antes de ella hay un salto.
    let start = text.as_bytes()[extra - 1..].iter().position(|byte| *byte == b'\n');
    start.map_or_else(String::new, |at| text.split_off(extra + at))
}

fn previous(path: &Path) -> PathBuf {
    path.with_extension("anterior.log")
}

/// Empieza a anotar en la carpeta de la app. Los pánicos también quedan anotados. Solo cuenta la
/// primera vez.
pub fn start(identifier: &str) {
    let folder = std::env::var_os("LOCALAPPDATA").map(|data| Path::new(&data).join(identifier));
    folder.iter().for_each(|folder| _ = FOLDER.set(folder.clone()));
    // Dura lo que el proceso.
    let journal = Box::leak(Box::new(Journal::new(folder.map(|folder| folder.join(FILE)))));
    if log::set_logger(journal).is_err() {
        return;
    }
    log::set_max_level(LevelFilter::Info);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("pánico: {info}");
        before(info);
    }));
}

impl Journal {
    fn new(path: Option<PathBuf>) -> Self {
        let output = Mutex::new(path.as_deref().and_then(open));
        Self { path, output }
    }

    fn write(&self, line: &str) {
        let mut output = self.output.lock();
        let full = output.as_ref().is_some_and(|(_, size)| size + line.len() as u64 > MAX_SIZE);
        if let Some(path) = self.path.as_deref().filter(|_| full) {
            *output = None;
            // El anterior se conserva: ahí puede estar la causa de lo que se ve en el nuevo.
            let _ = fs::rename(path, previous(path));
            *output = open(path).filter(|(_, size)| *size < MAX_SIZE);
        }
        // Sin disco no hay registro, pero la app sigue.
        if let Some((file, size)) = output.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                *size += line.len() as u64;
            }
        }
    }
}

fn open(path: &Path) -> Option<(File, u64)> {
    fs::create_dir_all(path.parent()?).ok()?;
    let file = OpenOptions::new().create(true).append(true).open(path).ok()?;
    let size = file.metadata().ok()?.len();
    Some((file, size))
}

impl Log for Journal {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.target().starts_with("mirror") || metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = unsafe { GetLocalTime() };
        // En una sola línea: lo que venga de fuera no puede fabricar anotaciones.
        let message = record.args().to_string().replace(['\r', '\n'], " ");
        let line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {:5} {}: {message}\n",
            now.wYear,
            now.wMonth,
            now.wDay,
            now.wHour,
            now.wMinute,
            now.wSecond,
            record.level(),
            record.target().rsplit("::").next().unwrap_or_default(),
        );
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
        self.write(&line);
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_registro_sigue_donde_estaba_y_no_crece_sin_limite() {
        let folder = std::env::temp_dir().join(format!("mirror-registro-{}", std::process::id()));
        let path = folder.join("registro.log");
        Journal::new(Some(path.clone())).write("uno\n");
        let journal = Journal::new(Some(path.clone()));
        journal.write("dos\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "uno\ndos\n");

        let line = "x".repeat(999) + "\n";
        for _ in 0..3 * MAX_SIZE / 1000 {
            journal.write(&line);
        }
        let sizes: Vec<u64> =
            fs::read_dir(&folder).unwrap().map(|file| file.unwrap().metadata().unwrap().len()).collect();
        drop(journal);
        fs::remove_dir_all(&folder).unwrap();
        assert!(sizes.len() == 2 && sizes.iter().all(|size| *size <= MAX_SIZE), "{sizes:?}");
    }

    #[test]
    fn el_final_del_registro_son_lineas_enteras() {
        let folder = std::env::temp_dir().join(format!("mirror-registro-final-{}", std::process::id()));
        let path = folder.join(FILE);
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(tail_of(&path, 100), "", "todavía no hay nada");
        fs::write(&path, "tres\ncuatro ñ\n").unwrap();
        fs::write(previous(&path), "uno\ndos\n").unwrap();
        assert_eq!(
            tail_of(&path, 100),
            "uno\ndos\ntres\ncuatro ñ\n",
            "si acaba de empezar, sigue por el anterior"
        );
        for (bytes, expected) in [
            (23, "uno\ndos\ntres\ncuatro ñ\n"),
            (22, "dos\ntres\ncuatro ñ\n"),
            (19, "dos\ntres\ncuatro ñ\n"),
            (18, "tres\ncuatro ñ\n"),
            (14, "cuatro ñ\n"),
            (10, "cuatro ñ\n"),
            // Ni a mitad de una letra, ni una línea sin su principio.
            (9, ""),
            (2, ""),
            (0, ""),
        ] {
            assert_eq!(tail_of(&path, bytes), expected, "{bytes}");
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn sin_carpeta_la_app_sigue() {
        Journal::new(None).write("nada\n");
        Journal::new(Some(r"Z:\no\existe\registro.log".into())).write("nada\n");
    }
}
