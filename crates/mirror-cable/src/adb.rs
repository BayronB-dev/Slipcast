//! Un adb propio: su servidor, sus órdenes con tiempo límite y su cierre.

use crate::handset::brief;
use crate::{CableError, Cancel, Connected};
use parking_lot::Mutex;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW};

/// Lo que debería tardar una orden corta, con mucho margen.
pub(crate) const SHORT: Duration = Duration::from_secs(15);
/// Unirse a un televisor: adb espera 10 s a que conteste y después cruza unos mensajes con él.
const ACCEPT: Duration = Duration::from_secs(20);
const SERVER_START: Duration = Duration::from_secs(10);
const SERVER_STOP: Duration = Duration::from_secs(3);
/// Cada cuánto se mira si hay que cortar una orden en marcha.
const SLICE_MS: u32 = 50;
/// Lo que se conserva de cada salida. La más larga, `dumpsys package`, no llega a 100 KB.
const MAX_OUTPUT: u64 = 1024 * 1024;

/// El servidor corre como hijo directo y dentro de un trabajo de Windows: si Slipcast se cierra de
/// golpe, muere con él en vez de quedarse con el celular.
pub(crate) struct Adb {
    exe: PathBuf,
    log: PathBuf,
    /// Si mira el USB. Para un televisor no hace falta, y así no le quita a nadie el celular enchufado.
    usb: bool,
    server: Mutex<Option<Server>>,
    job: Job,
}

struct Server {
    process: Child,
    port: u16,
}

pub(crate) struct Output {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// La orden no llegó a terminar en el celular: lo cuenta adb o, si se cortó a mitad, sale con
    /// 255 sin explicar nada. Repetir una orden que el celular sí terminó así no hace daño.
    pub fn cut(&self) -> bool {
        let err = self.err.trim_start();
        // `F adb` es un error fatal suyo: aborta si la conexión se cae mientras copia un archivo.
        // Con `* ` cuenta que no encuentra su servidor.
        let by_adb = ["adb", "error:", "* "].iter().any(|own| err.starts_with(own)) || err.contains(" F adb");
        // La falta de espacio también la cuenta adb, pero esa respuesta sí es del celular.
        !self.ok() && (by_adb && !err.contains("No space left") || err.is_empty() && self.code == 255)
    }

    /// Android se negó, por ejemplo porque el fabricante le quita ese permiso a adb.
    pub fn refused(&self) -> bool {
        self.err.contains("SecurityException") || self.out.contains("SecurityException")
    }
}

impl Adb {
    pub fn open(exe: &Path, data_dir: &Path, usb: bool, cancel: Cancel) -> Result<Self, CableError> {
        if !exe.is_file() {
            return Err(CableError::AdbMissing);
        }
        let log = data_dir.join("adb.log");
        // Si falla solo se pierde el registro. Se vacía una vez y no en cada servidor: si uno muere,
        // ahí está el motivo.
        let _ = fs::create_dir_all(data_dir).and_then(|()| File::create(&log));
        let job = Job::new().map_err(failed)?;
        let adb = Self { exe: exe.to_owned(), log, usb, server: Mutex::new(None), job };
        adb.port(cancel)?;
        Ok(adb)
    }

    pub fn devices(&self, cancel: Cancel) -> Result<Vec<Listed>, CableError> {
        let mut output = self.run(&["devices".as_ref()], SHORT, cancel)?;
        if !output.ok() {
            // Si el servidor acababa de morir, a la segunda ya hay otro.
            output = self.run(&["devices".as_ref()], SHORT, cancel)?;
        }
        if output.ok() {
            Ok(read_devices(&output.out))
        } else {
            Err(failed(output.err.trim()))
        }
    }

    /// Que un televisor acepte a este PC, con el código que enseña. Devuelve cómo se anuncia en la
    /// red, si lo dice.
    pub fn pair(
        &self,
        address: SocketAddrV4,
        code: &str,
        cancel: Cancel,
    ) -> Result<Option<String>, CableError> {
        let told = self.by_network(&["pair", &address.to_string(), code], ACCEPT, cancel)?;
        if told.starts_with("Successfully paired to ") {
            let name = told.split_once("[guid=").and_then(|(_, rest)| rest.split_once(']'));
            return Ok(name.map(|(name, _)| name.to_owned()).filter(|name| is_label(name)));
        }
        Err(if told.contains("Wrong password") { CableError::CodeRejected } else { CableError::NotReached })
    }

    pub fn connect(&self, address: SocketAddrV4, cancel: Cancel) -> Result<(), CableError> {
        let told = self.by_network(&["connect", &address.to_string()], SHORT, cancel)?;
        if ["connected to ", "already connected to "].iter().any(|good| told.starts_with(good)) {
            return Ok(());
        }
        // «cannot connect» es que no hay nadie en ese puerto; con «failed», contestó y se negó.
        Err(if told.starts_with("failed to ") { CableError::NotAccepted } else { CableError::NotReached })
    }

    /// Lo que cuenta adb de un equipo de la red. Sale con cero también cuando no pudo.
    fn by_network(&self, args: &[&str], limit: Duration, cancel: Cancel) -> Result<String, CableError> {
        let args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        match self.run(&args, limit, cancel) {
            Err(CableError::Timeout) => Err(CableError::NotReached),
            Err(why) => Err(why),
            Ok(output) => {
                log::info!("por la red: {} {}", brief(&output.out), brief(&output.err));
                Ok(output.out.trim().to_owned())
            }
        }
    }

    pub fn run(&self, args: &[&OsStr], limit: Duration, cancel: Cancel) -> Result<Output, CableError> {
        self.run_patiently(args, limit, cancel, limit, || {})
    }

    /// Como [`run`](Self::run), y avisa una vez si la orden dura más de `patience`.
    pub fn run_patiently(
        &self,
        args: &[&OsStr],
        limit: Duration,
        cancel: Cancel,
        patience: Duration,
        mut slow: impl FnMut(),
    ) -> Result<Output, CableError> {
        cancel.check()?;
        let mut child = self.client(self.port(cancel)?, args)?;
        let (out, err) = (collect(child.stdout.take()), collect(child.stderr.take()));
        let start = Instant::now();
        let mut warned = false;
        while !wait(&child, SLICE_MS) {
            let late = start.elapsed() >= limit;
            if late || cancel.check().is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if late { CableError::Timeout } else { CableError::Cancelled });
            }
            if start.elapsed() >= patience && !warned {
                warned = true;
                slow();
            }
        }
        // En Windows siempre hay código.
        let code = child.wait().map_err(failed)?.code().unwrap_or(-1);
        // El proceso ya terminó: lo que quede por leer llega enseguida.
        let read =
            |text: mpsc::Receiver<String>| text.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
        Ok(Output { code, out: read(out), err: read(err) })
    }

    /// Una orden para el servidor de ese puerto. Con `-H`, adb no arranca ningún servidor por su cuenta.
    fn client(&self, port: u16, args: &[&OsStr]) -> Result<Child, CableError> {
        let mut command = self.command();
        command.args(["-H", "127.0.0.1", "-P", &port.to_string()]).args(args);
        let child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
        self.job.add(&child);
        Ok(child)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.exe);
        // Lo que dejen puesto otras herramientas llevaría las órdenes a otro servidor o a otro celular.
        // `ADB_USB` se respeta: con «0» adb no mira el USB, y así se prueba sin tocar ningún celular.
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy().to_ascii_uppercase();
            if (text.starts_with("ADB_") && text != "ADB_USB") || text.starts_with("ANDROID_") {
                command.env_remove(name);
            }
        }
        // Sin mDNS no salta el aviso del firewall; sin emuladores no aparecen celulares que no son.
        command.env("ADB_MDNS", "0").env("ADB_EMU", "0");
        if !self.usb {
            command.env("ADB_USB", "0");
        }
        command.stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0);
        command
    }

    /// El puerto del servidor propio, que se vuelve a arrancar si murió.
    fn port(&self, cancel: Cancel) -> Result<u16, CableError> {
        let mut server = self.server.lock();
        if let Some(Server { process, port }) = server.as_mut() {
            if matches!(process.try_wait(), Ok(None)) {
                return Ok(*port);
            }
            log::warn!("el servidor de adb terminó solo");
        }
        let started = self.start_server(cancel)?;
        Ok(server.insert(started).port)
    }

    fn start_server(&self, cancel: Cancel) -> Result<Server, CableError> {
        for _ in 0..3 {
            cancel.check()?;
            let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .and_then(|l| l.local_addr())
                .map_err(failed)?
                .port();
            let log = || File::options().append(true).open(&self.log).map_or(Stdio::null(), Stdio::from);
            let mut command = self.command();
            command.args(["-P", &port.to_string(), "server", "nodaemon"]);
            let mut process = command.stdout(log()).stderr(log()).spawn().map_err(failed)?;
            self.job.add(&process);

            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let start = Instant::now();
            let waiting = || cancel.check().is_ok() && start.elapsed() < SERVER_START;
            while matches!(process.try_wait(), Ok(None)) && waiting() {
                if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
                    return Ok(Server { process, port });
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = process.kill();
            let _ = process.wait();
        }
        cancel.check()?;
        Err(failed(format_args!("el servidor no arranca; ver {}", self.log.display())))
    }
}

impl Drop for Adb {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Adb {
    /// Cierra el servidor propio y ningún otro. Se le pide a él, para que suelte bien el USB. La
    /// próxima orden arranca uno nuevo.
    pub fn stop(&self) {
        let Some(Server { mut process, port }) = self.server.lock().take() else { return };
        let stop_ms = SERVER_STOP.as_millis() as u32;
        if let Ok(mut order) = self.client(port, &["kill-server".as_ref()]) {
            if !wait(&order, stop_ms) {
                let _ = order.kill();
            }
        }
        if !wait(&process, stop_ms) {
            let _ = process.kill();
        }
        let _ = process.wait();
    }
}

/// Un celular tal como lo nombra `adb devices`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub serial: String,
    pub link: Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Ready,
    Unauthorized,
    Offline,
}

impl Listed {
    /// `None` si está listo.
    pub fn trouble(&self) -> Option<Connected> {
        let serial = self.serial.clone();
        match self.link {
            Link::Ready => None,
            Link::Unauthorized => Some(Connected::Unauthorized { serial }),
            Link::Offline => Some(Connected::Offline { serial }),
        }
    }
}

fn read_devices(text: &str) -> Vec<Listed> {
    let lines = text.lines().filter_map(|line| line.trim_end().split_once('\t'));
    lines
        .filter(|(serial, _)| !serial.is_empty())
        .map(|(serial, state)| Listed {
            serial: serial.to_owned(),
            link: match state {
                "device" => Link::Ready,
                "unauthorized" | "authorizing" => Link::Unauthorized,
                _ => Link::Offline,
            },
        })
        .collect()
}

/// Si sirve como una parte de un nombre de la red: va dentro de una pregunta por mDNS.
fn is_label(text: &str) -> bool {
    (1..=63).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic() && b != b'.')
}

/// Lee hasta el final en otro hilo, para que el proceso nunca se quede esperando a que alguien lea.
fn collect(stream: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (send, text) = mpsc::channel();
    let read = move || {
        let Some(mut stream) = stream else { return };
        let mut kept = Vec::new();
        let _ = stream.by_ref().take(MAX_OUTPUT).read_to_end(&mut kept);
        let _ = send.send(String::from_utf8_lossy(&kept).into_owned());
        let _ = io::copy(&mut stream, &mut io::sink());
    };
    // Sin hilo la salida queda vacía y la orden cuenta como fallida.
    let _ = std::thread::Builder::new().name("mirror-adb".into()).spawn(read);
    text
}

/// Si el proceso ya terminó, o termina en ese tiempo.
fn wait(process: &Child, limit_ms: u32) -> bool {
    unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), limit_ms) == WAIT_OBJECT_0 }
}

fn failed(why: impl std::fmt::Display) -> CableError {
    log::error!("adb: {why}");
    CableError::AdbFailed
}

/// Trabajo de Windows que cierra todos sus procesos cuando se suelta, también si Slipcast muere.
struct Job(HANDLE);

// Un identificador de trabajo se puede usar desde cualquier hilo.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    fn new() -> windows::core::Result<Self> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let job = Self(unsafe { CreateJobObjectW(None, None) }?);
        let size = size_of_val(&limits) as u32;
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size,
            )
        }?;
        Ok(job)
    }

    fn add(&self, process: &Child) {
        // Solo falla si el proceso ya terminó.
        let _ = unsafe { AssignProcessToJobObject(self.0, HANDLE(process.as_raw_handle())) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
#[path = "adb_real_tests.rs"]
mod real_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn output(code: i32, out: &str, err: &str) -> Output {
        Output { code, out: out.into(), err: err.into() }
    }

    #[test]
    fn lee_la_lista_de_celulares() {
        let text = "* daemon started\r\nList of devices attached\r\nZY22\tdevice\r\nR5 8M\tunauthorized\r\n\
                    0123\tno permissions (missing udev rules?); see [http://x]\r\n\tdevice\r\n\r\n";
        let found = |serial: &str, link| Listed { serial: serial.into(), link };
        assert_eq!(
            read_devices(text),
            [found("ZY22", Link::Ready), found("R5 8M", Link::Unauthorized), found("0123", Link::Offline)]
        );
        assert_eq!(read_devices("List of devices attached\n\n"), []);
    }

    /// Salidas de adb 37.0.3 al cortarle la conexión en distintos momentos.
    #[test]
    fn distingue_un_corte_de_una_respuesta() {
        let push = "Performing Push Install\r\n";
        let fault = "12-22 07:14:09.369 17684 23028 F adb.exe : file_sync_client.cpp:503 protocol fault: \
                     failed to read stat response: Broken pipe\r\n";
        for cut in [
            output(1, "", "adb.exe: device 'ZY22' not found\r\n"),
            output(1, "", "adb.exe: device offline\r\n"),
            output(1, "", "error: closed\r\n"),
            output(255, "", ""),
            output(255, "a medias\r\n", ""),
            output(-1, push, "adb: error: failed to get feature set: device offline\r\n"),
            output(-1, push, "adb: error: connect failed: closed\r\n"),
            output(-1073740791, "", fault),
            output(1, "", "* cannot start server on remote host\r\nadb.exe: failed to check server version: cannot connect\r\n"),
        ] {
            assert!(cut.cut(), "{} {} {}", cut.code, cut.out, cut.err);
        }
        let full = "adb: error: failed to copy 'a' to 'b': remote write failed: No space left on device\r\n";
        for answer in [
            output(0, "", ""),
            output(1, "Performing Push Install\r\nFailure [INSTALL_FAILED_X]\r\n", ""),
            output(255, "", "\r\nException occurred while executing 'grant':\r\n"),
            output(1, "", "Error type 3\r\nError: Activity class {x} does not exist.\r\n"),
            output(-1, push, full),
        ] {
            assert!(!answer.cut(), "{} {} {}", answer.code, answer.out, answer.err);
        }
    }

    /// `ping` hace de orden que no termina: viene con Windows y no sale del equipo.
    #[test]
    fn el_trabajo_cierra_lo_que_quede_dentro() {
        let job = Job::new().unwrap();
        let mut child = Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap();
        job.add(&child);
        assert!(!wait(&child, 100));
        drop(job);
        assert!(wait(&child, 2000), "sigue en marcha");
        child.wait().unwrap();
    }
}
