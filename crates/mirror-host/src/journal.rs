//! Registro en archivo, con un tamaño máximo.
//!
//! Quien anota nunca espera al disco: con él ocupado, escribir una línea puede tardar
//! segundos, y quien la escribe puede ser el hilo que lleva la entrada o el video.
//!
//! Aquí no se escribe nunca nada de lo que se teclea, se copia o se ve, ni claves ni
//! direcciones públicas completas. Quien llama a `log` es responsable de cumplirlo.

use crossbeam_channel::{bounded, Sender};
use log::{Level, LevelFilter, Log, Metadata, Record};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_SIZE: u64 = 2 * 1024 * 1024;
/// Archivos anteriores que se conservan.
const KEPT: u32 = 4;
/// Líneas que pueden esperar al disco. Si no da abasto, las demás se pierden.
const MAX_WAITING: usize = 10_000;
/// Lo que se espera al terminar a que salga todo.
const FAREWELL: Duration = Duration::from_secs(1);
/// Bibliotecas que en detalle escribirían claves o direcciones.
const QUIET: [&str; 5] = ["tungstenite", "igd_next", "rustls", "ureq", "attohttpc"];

struct Journal {
    orders: Sender<Order>,
}

enum Order {
    Write(String),
    /// Al soltarlo, todo lo anterior ya está escrito.
    Flush(Sender<()>),
}

struct Output {
    folder: PathBuf,
    name: String,
    file: Option<File>,
    size: u64,
}

/// Empieza a anotar en `carpeta/nombre.log`; con `echo`, también en la consola. Los
/// pánicos quedan anotados. Solo cuenta la primera vez.
///
/// Antes de terminar el proceso hay que llamar a [`finish`].
pub fn start(folder: Option<&Path>, name: &str, echo: bool) {
    let mut output = folder.map(|folder| {
        let mut output = Output { folder: folder.into(), name: name.into(), file: None, size: 0 };
        output.open();
        output
    });
    let journal = Journal::new(move |line| {
        if echo {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        if let Some(output) = &mut output {
            output.write(line);
        }
    });
    let level = std::env::var("MIRROR_LOG").ok().and_then(|level| level.parse().ok());
    // Dura lo que el proceso.
    if log::set_logger(Box::leak(Box::new(journal))).is_err() {
        return;
    }
    log::set_max_level(level.unwrap_or(LevelFilter::Info));
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("pánico: {info}");
        finish();
        before(info);
    }));
}

/// Espera un momento a que lo anotado llegue al disco.
pub fn finish() {
    log::logger().flush();
}

/// Las últimas líneas de un registro, sin pasar de esos bytes. Si el archivo acaba de empezar, sigue por el
/// anterior. Vacío si no hay nada.
pub fn tail(folder: &Path, name: &str, lines: usize, bytes: usize) -> String {
    let read = |age| {
        let bytes = std::fs::read(path(folder, name, age)).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut text = read(0);
    if text.lines().count() < lines {
        text = read(1) + &text;
    }
    last_lines(&text, lines, bytes).to_owned()
}

/// Las últimas líneas enteras que quepan en esos bytes.
pub fn last_lines(text: &str, lines: usize, bytes: usize) -> &str {
    let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1));
    let starts: Vec<usize> = starts.filter(|at| *at < text.len()).collect();
    let fits = |at: &&usize| text.len() - **at <= bytes;
    let start = starts.iter().rev().take(lines).take_while(fits).last();
    start.map_or("", |at| &text[*at..])
}

fn path(folder: &Path, name: &str, age: u32) -> PathBuf {
    match age {
        0 => folder.join(format!("{name}.log")),
        _ => folder.join(format!("{name}.{age}.log")),
    }
}

impl Journal {
    fn new(mut write: impl FnMut(&str) + Send + 'static) -> Self {
        let (orders, waiting) = bounded(MAX_WAITING);
        // Sin hilo no hay registro, pero el programa sigue.
        let _ = std::thread::Builder::new().name("registro".into()).spawn(move || {
            for order in waiting {
                match order {
                    Order::Write(line) => write(&line),
                    Order::Flush(done) => drop(done),
                }
            }
        });
        Self { orders }
    }
}

impl Log for Journal {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let quiet = QUIET.iter().any(|library| metadata.target().starts_with(library));
        !quiet || metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = unsafe { GetLocalTime() };
        let place = record.target().rsplit("::").next().unwrap_or_default();
        let mut line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {:5} {place}: ",
            now.wYear,
            now.wMonth,
            now.wDay,
            now.wHour,
            now.wMinute,
            now.wSecond,
            now.wMilliseconds,
            record.level()
        );
        // En una sola línea: lo que venga de fuera no puede fabricar anotaciones.
        let start = line.len();
        let _ = write!(line, "{}", record.args());
        let message = line.split_off(start).replace(['\r', '\n'], " ");
        line = line + &message + "\n";
        let _ = self.orders.try_send(Order::Write(line));
    }

    fn flush(&self) {
        let (done, written) = bounded(0);
        if self.orders.send_timeout(Order::Flush(done), FAREWELL).is_ok() {
            let _ = written.recv_timeout(FAREWELL);
        }
    }
}

impl Output {
    fn path(&self, age: u32) -> PathBuf {
        path(&self.folder, &self.name, age)
    }

    fn open(&mut self) {
        // Solo esta: la de arriba guarda las claves y la crea el almacén, cerrada a los demás.
        let _ = std::fs::create_dir(&self.folder);
        self.file = OpenOptions::new().create(true).append(true).open(self.path(0)).ok();
        self.size = self.file.as_ref().and_then(|file| file.metadata().ok()).map_or(0, |data| data.len());
    }

    fn write(&mut self, line: &str) {
        if self.size + line.len() as u64 > MAX_SIZE {
            self.rotate();
        }
        // Sin disco no hay registro, pero el programa sigue.
        if let Some(file) = &mut self.file {
            if file.write_all(line.as_bytes()).is_ok() {
                self.size += line.len() as u64;
            }
        }
    }

    fn rotate(&mut self) {
        self.file = None;
        for age in (0..KEPT).rev() {
            let _ = std::fs::rename(self.path(age), self.path(age + 1));
        }
        self.open();
        if self.size > MAX_SIZE {
            // Otro programa lo tiene abierto y no deja cambiarle el nombre.
            self.file = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::store::tests::Folder;

    fn output(folder: &Folder) -> Output {
        let mut output = Output { folder: folder.0.clone(), name: "prueba".into(), file: None, size: 0 };
        output.open();
        output
    }

    #[test]
    fn el_registro_no_crece_sin_limite() {
        let folder = Folder::new();
        let mut journal = output(&folder);
        let line = "x".repeat(9_999) + "\n";
        for _ in 0..(MAX_SIZE * (u64::from(KEPT) + 3) / 10_000) {
            journal.write(&line);
        }
        let sizes: Vec<u64> = std::fs::read_dir(&folder.0)
            .unwrap()
            .map(|file| file.unwrap().metadata().unwrap().len())
            .collect();
        assert_eq!(sizes.len(), KEPT as usize + 1);
        assert!(sizes.iter().all(|size| *size <= MAX_SIZE), "{sizes:?}");
    }

    /// Creada desde aquí nacería con los permisos de ProgramData, y ahí lee cualquiera.
    #[test]
    fn el_registro_no_crea_la_carpeta_de_datos() {
        let folder = Folder::new();
        let mut output =
            Output { folder: folder.0.join("registro"), name: "prueba".into(), file: None, size: 0 };
        output.open();
        output.write("nada\n");
        assert!(output.file.is_none() && !folder.0.exists());
    }

    #[test]
    fn al_reiniciar_sigue_donde_estaba() {
        let folder = Folder::new();
        output(&folder).write("uno\n");
        let mut again = output(&folder);
        assert_eq!(again.size, 4);
        again.write("dos\n");
        assert_eq!(std::fs::read_to_string(again.path(0)).unwrap(), "uno\ndos\n");
    }

    #[test]
    fn anotar_no_espera_al_disco_y_nada_se_pierde_al_terminar() {
        let (sent, written) = crossbeam_channel::unbounded();
        let journal = Journal::new(move |line: &str| {
            std::thread::sleep(Duration::from_millis(20));
            sent.send(line.trim_end().rsplit(' ').next().unwrap_or_default().to_owned()).unwrap();
        });
        let start = std::time::Instant::now();
        for i in 0..20 {
            journal.log(&Record::builder().level(Level::Info).args(format_args!("línea {i}")).build());
        }
        assert!(start.elapsed() < Duration::from_millis(20), "{:?}", start.elapsed());
        journal.flush();
        let written: Vec<String> = written.try_iter().collect();
        assert_eq!(written, (0..20).map(|i| i.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn se_leen_las_ultimas_lineas_aunque_el_archivo_acabe_de_empezar() {
        let folder = Folder::new();
        assert_eq!(tail(&folder.0, "prueba", 9, 999), "", "todavía no hay registro");
        let mut journal = output(&folder);
        for n in 1..=5 {
            journal.write(&format!("línea {n}\n"));
        }
        assert_eq!(tail(&folder.0, "prueba", 2, 999), "línea 4\nlínea 5\n");
        journal.rotate();
        journal.write("línea 6\n");
        assert_eq!(tail(&folder.0, "prueba", 3, 999), "línea 4\nlínea 5\nlínea 6\n");
        assert_eq!(tail(&folder.0, "prueba", 99, 999).lines().count(), 6);
        // Solo líneas enteras, y ninguna letra partida.
        let small = tail(&folder.0, "prueba", 99, "nea 5\nlínea 6\n".len());
        assert_eq!(small, "línea 6\n");
        // Un apagón deja a veces el final del archivo con lo que hubiera en el disco.
        std::fs::write(folder.0.join("prueba.log"), b"bien\n\xFF\xFE\0\0").unwrap();
        assert!(tail(&folder.0, "prueba", 99, 999).contains("bien\n"));
    }

    #[test]
    fn el_detalle_de_las_bibliotecas_no_se_anota() {
        let journal = Journal::new(|_| {});
        let enabled =
            |target: &str, level| journal.enabled(&Metadata::builder().target(target).level(level).build());
        assert!(!enabled("tungstenite::handshake", Level::Trace) && !enabled("igd_next", Level::Debug));
        assert!(enabled("tungstenite", Level::Warn) && enabled("mirror_host::ipc", Level::Debug));
    }
}
