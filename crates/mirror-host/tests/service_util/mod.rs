//! Lo que comparten las pruebas del servicio entero.
#![allow(dead_code)]

use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender};
use mirror_core::identity::Identity;
use mirror_core::*;
use mirror_host::ipc::{connect, random_name, Pipe, Sender as PipeSender};
use mirror_host::service::consent::{Answer, Consent};
use mirror_host::service::supervisor::Launch;
use mirror_host::service::{run, start_endpoint, Notice, Options};
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind};
use std::io::{BufRead, Read, Write};
use std::net::UdpSocket;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Program, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, CREATE_NO_WINDOW, PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE,
};

pub const LONG: Duration = Duration::from_secs(20);

/// Carpeta y tubería propias, que se borran al terminar. Los servicios van de uno en
/// uno: cada agente ocupa la tarjeta gráfica.
pub struct Place {
    pub folder: PathBuf,
    pub ui_pipe: String,
    _turn: MutexGuard<'static, ()>,
}

impl Place {
    pub fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let ui_pipe = random_name().unwrap();
        let folder = std::env::temp_dir().join(ui_pipe.rsplit('\\').next().unwrap());
        Self { folder, ui_pipe, _turn: turn }
    }

    /// Como la consola, con un texto sintético en lugar del escritorio y alguien que siempre acepta.
    pub fn options(&self) -> Options {
        let logs = self.folder.join("registro").to_string_lossy().into_owned();
        let args = ["agente", "--sintetico", "--registro"].map(String::from);
        let agent = Launch {
            exe: env!("CARGO_BIN_EXE_slipcast-host").into(),
            args: args.into_iter().chain([logs]).collect(),
            privileged: false,
        };
        Options {
            port: 0,
            loopback_only: true,
            ui_pipe: self.ui_pipe.clone(),
            consent: Consent::Always(Answer::Yes),
            ..Options::console(self.folder.clone(), agent)
        }
    }

    pub fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.folder.join("registro").join(format!("{name}.log"))).unwrap_or_default()
    }

    /// Espera a que el registro cuente algo.
    pub fn wait_log(&self, name: &str, text: &str) -> String {
        let deadline = Instant::now() + LONG;
        loop {
            let log = self.log(name);
            if log.contains(text) {
                return log;
            }
            assert!(Instant::now() < deadline, "nadie anotó «{text}»:\n{log}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn ui(&self) -> Ui {
        for _ in 0..200 {
            if let Ok(pipe) = connect(&self.ui_pipe) {
                let pipe = Arc::new(pipe);
                let sender = PipeSender::spawn(pipe.clone(), "prueba").unwrap();
                return Ui { pipe, sender };
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("la tubería de la interfaz no abre");
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for name in ["servicio", "agente"] {
                eprintln!("--- {name}.log\n{}", self.log(name));
            }
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

pub struct Ui {
    pub pipe: Arc<Pipe>,
    sender: PipeSender<UiRequest>,
}

impl Ui {
    pub fn ask(&self, request: UiRequest) {
        self.sender.send(&request);
    }

    pub fn find<T>(&self, pick: impl FnMut(UiEvent) -> Option<T>) -> T {
        self.find_within(LONG, pick)
    }

    pub fn find_within<T>(&self, limit: Duration, mut pick: impl FnMut(UiEvent) -> Option<T>) -> T {
        // Leer espera para siempre: si lo que se busca no llega, alguien tiene que cortar.
        let (_reading, over) = bounded::<()>(0);
        let pipe = self.pipe.clone();
        std::thread::spawn(move || {
            if over.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                pipe.close();
            }
        });
        let mut buffer = Vec::new();
        loop {
            let event = self.pipe.read(&mut buffer).expect("no llegó lo que se esperaba de la interfaz");
            if let Some(found) = pick(event) {
                return found;
            }
        }
    }

    pub fn invite(&self) -> String {
        self.open_door(false)
    }

    /// Espera a que se cierre la puerta tras el que entró: esa noticia cerraría también la que se abriera ya para otro.
    pub fn joined(&self) {
        self.find(|event| matches!(event, UiEvent::PairingEnded { paired: Some(_), .. }).then_some(()));
    }

    /// Abre la pantalla de unir y devuelve el código.
    pub fn open_door(&self, cable: bool) -> String {
        self.ask(UiRequest::BeginPairing { cable });
        self.find(|event| match event {
            UiEvent::Invite { text, .. } => Some(text),
            _ => None,
        })
    }

    /// El primer celular emparejado, en cuanto el servicio lo conozca.
    pub fn first_device(&self) -> DeviceId {
        self.until(|state| state.devices.first().map(|device| device.id))
    }

    /// Mira el estado hasta que diga lo que se espera.
    pub fn until<T>(&self, mut pick: impl FnMut(UiState) -> Option<T>) -> T {
        let deadline = Instant::now() + LONG;
        loop {
            let state = self.state();
            if let Some(found) = pick(state.clone()) {
                return found;
            }
            assert!(Instant::now() < deadline, "el estado no llega a lo que se esperaba: {state:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn state(&self) -> UiState {
        self.ask(UiRequest::Subscribe);
        self.find(|event| match event {
            UiEvent::State(state) => Some(state),
            _ => None,
        })
    }
}

/// Los procesos `slipcast-host.exe` que lanzó otro.
pub fn children(parent: u32) -> Vec<u32> {
    let mut found = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let name = String::from_utf16_lossy(&entry.szExeFile);
            if entry.th32ParentProcessID == parent && name.starts_with("slipcast-host.exe") {
                found.push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        CloseHandle(snapshot).unwrap();
    }
    found
}

/// Hilos de un proceso.
pub fn threads(pid: u32) -> u32 {
    let mut found = 0;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32ProcessID == pid {
                found = entry.cntThreads;
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        CloseHandle(snapshot).unwrap();
    }
    found
}

/// Los agentes que lanzó esta prueba.
pub fn agents() -> Vec<u32> {
    children(std::process::id())
}

/// `false` si ya estaba terminando.
pub fn kill(pid: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) else { return false };
        let killed = TerminateProcess(process, 9).is_ok();
        CloseHandle(process).unwrap();
        killed
    }
}

/// Lo deja como si el controlador de video lo hubiera colgado entero: vivo, pero sin hacer nada.
pub fn freeze(pid: u32) {
    windows::core::link!("ntdll.dll" "system" fn NtSuspendProcess(process: HANDLE) -> i32);
    unsafe {
        let process = OpenProcess(PROCESS_SUSPEND_RESUME, false, pid).unwrap();
        assert_eq!(NtSuspendProcess(process), 0);
        CloseHandle(process).unwrap();
    }
}

/// Memoria que solo usa ese proceso.
pub fn private_bytes(pid: u32) -> usize {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap();
        let target = (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>();
        GetProcessMemoryInfo(process, target, size).unwrap();
        CloseHandle(process).unwrap();
    }
    memory.PrivateUsage
}

/// Identificadores de Windows que tiene abiertos.
pub fn handles(pid: u32) -> u32 {
    use windows::Win32::System::Threading::{GetProcessHandleCount, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut count = 0;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap();
        GetProcessHandleCount(process, &mut count).unwrap();
        CloseHandle(process).unwrap();
    }
    count
}

// ---------------------------------------------------------------- Otro portapapeles

/// Corre esa prueba de este mismo programa en otro proceso, dentro de una estación de ventanas propia. Devuelve cómo
/// terminó.
pub fn run_in_own_station(test: &str) -> u32 {
    use windows::core::{w, HSTRING, PWSTR};
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::StationsAndDesktops::*;
    use windows::Win32::System::Threading::*;
    let exe = std::env::current_exe().unwrap();
    let mut line: Vec<u16> =
        format!("\"{}\" --exact {test} --nocapture", exe.display()).encode_utf16().chain([0]).collect();
    unsafe {
        // La comparten las pruebas del portapapeles del agente: van de una en una.
        let turn = CreateMutexW(None, false, w!("Local\\mirror-pruebas-de-portapapeles")).unwrap();
        WaitForSingleObject(turn, 60_000);
        let own = GetProcessWindowStation().unwrap();
        let station = CreateWindowStationW(None, 0, GENERIC_ALL.0, None).unwrap();
        SetProcessWindowStation(station).unwrap();
        let flags = DESKTOP_CONTROL_FLAGS(0);
        let desktop = CreateDesktopW(w!("pruebas"), None, None, flags, GENERIC_ALL.0, None).unwrap();
        SetProcessWindowStation(own).unwrap();
        let mut name = [0u16; 64];
        let into = Some(name.as_mut_ptr().cast());
        GetUserObjectInformationW(HANDLE(station.0), UOI_NAME, into, 128, None).unwrap();
        let name = String::from_utf16_lossy(&name);
        let name = name.trim_end_matches('\0');
        assert!(!name.eq_ignore_ascii_case("winsta0"), "es el portapapeles de la persona");
        let place = HSTRING::from(format!("{name}\\pruebas"));
        // Hay que nombrarla: sin esto, lo que lance ese proceso nacería en la de la persona.
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(place.as_ptr().cast_mut()),
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let command = Some(PWSTR(line.as_mut_ptr()));
        CreateProcessW(None, command, None, None, false, CREATE_NO_WINDOW, None, None, &startup, &mut info)
            .unwrap();
        let mut code = u32::MAX;
        if WaitForSingleObject(info.hProcess, 90_000).0 == 0 {
            GetExitCodeProcess(info.hProcess, &mut code).unwrap();
        } else {
            let _ = TerminateProcess(info.hProcess, 1);
        }
        let _ = ReleaseMutex(turn);
        for handle in [info.hProcess, info.hThread, turn] {
            CloseHandle(handle).unwrap();
        }
        let _ = CloseDesktop(desktop);
        let _ = CloseWindowStation(station);
        code
    }
}

fn windows_tool(name: &str) -> Program {
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let mut program = Program::new(system.join(name));
    program.creation_flags(CREATE_NO_WINDOW.0);
    program
}

/// Copia como cualquier otro programa, en la estación de quien llama. Solo letras sin tildes.
pub fn copy(text: &str) {
    let mut clip = windows_tool("clip.exe").stdin(Stdio::piped()).spawn().unwrap();
    clip.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(clip.wait().unwrap().success());
}

pub fn paste() -> String {
    let mut shell = windows_tool(r"WindowsPowerShell\v1.0\powershell.exe");
    let order = "[Console]::Out.Write((Get-Clipboard -Raw))";
    let output = shell.args(["-NoProfile", "-NonInteractive", "-Command", order]).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

// ---------------------------------------------------------------- El servicio en otro proceso

/// `slipcast-host consola` en su propio proceso, como la arrancaría cualquiera. Al soltarla
/// muere de golpe, como si se cayera.
pub struct Console(Child);

impl Console {
    /// Acepta a todos los que quieran unirse, salvo que `more` diga otra cosa.
    pub fn start(place: &Place, port: u16, more: &[&str]) -> Self {
        Self::of(env!("CARGO_BIN_EXE_slipcast-host").as_ref(), place, port, more)
    }

    /// Lo mismo con el `slipcast-host.exe` de otra versión.
    pub fn of(program: &Path, place: &Place, port: u16, more: &[&str]) -> Self {
        let mut program = Program::new(program);
        program.arg("consola").arg("--datos").arg(&place.folder);
        program.args(["--puerto", &port.to_string(), "--local", "--interfaz", &place.ui_pipe]);
        if !more.contains(&"--al-unir") {
            program.args(["--al-unir", "si"]);
        }
        program.args(more).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        Self(program.creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap())
    }

    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    pub fn agent(&self) -> u32 {
        let deadline = Instant::now() + LONG;
        loop {
            if let [agent] = children(self.pid())[..] {
                return agent;
            }
            assert!(Instant::now() < deadline, "la consola no tiene su agente");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `slipcast-host emparejar`: la pantalla de unir abierta en otro proceso, que termina cuando alguien se une
/// o cuando se cierra la puerta.
pub struct Joining {
    child: Child,
    /// Los códigos.
    codes: Receiver<String>,
    /// Lo que le va diciendo a la persona.
    notes: Receiver<String>,
}

impl Joining {
    pub fn open(place: &Place, more: &[&str]) -> Self {
        // Hasta que la consola abre su tubería, la orden dice que el servicio no está en marcha.
        drop(place.ui());
        let mut program = Program::new(env!("CARGO_BIN_EXE_slipcast-host"));
        program.args(["emparejar", "--interfaz", &place.ui_pipe]).args(more);
        program.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = program.creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
        let codes = lines(child.stdout.take().unwrap());
        let notes = lines(child.stderr.take().unwrap());
        Self { child, codes, notes }
    }

    pub fn code(&self) -> String {
        self.codes.recv_timeout(LONG).expect("no enseñó ningún código")
    }

    /// Espera a que diga algo así.
    pub fn wait_note(&self, text: &str) -> String {
        loop {
            let note = self.notes.recv_timeout(LONG).unwrap_or_else(|_| panic!("nadie dijo «{text}»"));
            if note.contains(text) {
                return note;
            }
        }
    }

    pub fn write(&mut self, line: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    /// Si terminó porque alguien se unió.
    pub fn joined(mut self) -> bool {
        let deadline = Instant::now() + LONG;
        loop {
            if let Some(ended) = self.child.try_wait().unwrap() {
                return ended.success();
            }
            assert!(Instant::now() < deadline, "la orden de emparejar no termina");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Joining {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn lines(output: impl Read + Send + 'static) -> Receiver<String> {
    let (sent, lines) = unbounded();
    std::thread::spawn(move || {
        let read = std::io::BufReader::new(output).lines().map_while(Result::ok);
        read.for_each(|line| _ = sent.send(line));
    });
    lines
}

/// Un puerto que ahora mismo no usa nadie, para lo que debe volver al mismo sitio.
pub fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

// ---------------------------------------------------------------- El servicio en este proceso

pub struct Pc {
    notify: Sender<Notice>,
    service: Option<JoinHandle<anyhow::Result<()>>>,
    pub place: Place,
}

impl Pc {
    pub fn start() -> Self {
        Self::asking(Consent::Always(Answer::Yes))
    }

    /// `consent` hace de la persona a la que Windows pregunta.
    pub fn asking(consent: Consent) -> Self {
        Self::with(|options| options.consent = consent)
    }

    /// Como la de siempre, menos en lo que se diga.
    pub fn with(change: impl FnOnce(&mut Options)) -> Self {
        let place = Place::new();
        let mut options = place.options();
        change(&mut options);
        let (notify, notices) = unbounded();
        let service = std::thread::spawn(move || run(options, &notices, start_endpoint));
        Self { notify, service: Some(service), place }
    }

    pub fn stop(&mut self) {
        let _ = self.notify.send(Notice::Stop(FarewellReason::ServiceStop));
        if let Some(service) = self.service.take() {
            service.join().unwrap().unwrap();
        }
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.stop();
        }
    }
}

/// Un celular del que se ve cada aviso.
pub struct Phone {
    pub endpoint: Endpoint,
    pub events: Receiver<Event>,
}

impl Phone {
    pub fn open(seed: &IdentitySeed, peers: Vec<PeerRecord>) -> Self {
        let config = EndpointConfig {
            kind: DeviceKind::Phone,
            seed: seed.clone(),
            name: "Celular".into(),
            app_version: "0.1.0".into(),
            peers,
            port: 0,
            cloud_url: None,
            upnp: false,
            lan_only: true,
            loopback_only: true,
        };
        let (sent, events) = unbounded();
        let endpoint = Endpoint::start(config, move |event| _ = sent.send(event)).unwrap();
        Self { endpoint, events }
    }

    /// Empareja con el PC a través de su interfaz, como con el código QR.
    pub fn paired(pc: &Pc) -> (Self, PeerRecord, IdentitySeed) {
        let seed = Identity::generate_seed();
        let phone = Self::open(&seed, Vec::new());
        let ui = pc.place.ui();
        phone.endpoint.send(Command::AcceptInvite { text: ui.invite(), cable: false });
        let record = phone.find(|event| match event {
            Event::PeerUpdated { peer, newly_paired: true } => Some(peer),
            _ => None,
        });
        let paired = ui.find(|event| match event {
            UiEvent::PairingEnded { paired, .. } => Some(paired),
            _ => None,
        });
        assert_eq!(paired.as_deref(), Some("Celular"));
        (phone, record, seed)
    }

    pub fn watch(&self, pc: DeviceId) {
        let want = SessionWant { view_pc: true, view_phone: false };
        let view = Some(ViewRequest::new(StreamKind::PcScreen));
        self.endpoint.send(Command::Connect { peer: pc, want, view });
    }

    pub fn ctl(&self, peer: DeviceId, msg: CtlMsg) {
        self.endpoint.send(Command::Ctl { peer, msg });
    }

    pub fn input(&self, peer: DeviceId, events: Vec<InputEvent>) {
        self.endpoint.send(Command::Input { peer, events });
    }

    pub fn find<T>(&self, mut pick: impl FnMut(Event) -> Option<T>) -> T {
        let deadline = Instant::now() + LONG;
        loop {
            let event = self.events.recv_deadline(deadline).expect("no llegó lo que se esperaba");
            if let Some(found) = pick(event) {
                return found;
            }
        }
    }

    pub fn frame(&self, keyframe: bool) -> VideoPacket {
        self.find(|event| match event {
            Event::Video { packet, .. } if packet.keyframe || !keyframe => Some(packet),
            _ => None,
        })
    }

    /// Olvida lo que ya llegó.
    pub fn forget(&self) {
        self.events.try_iter().for_each(drop);
    }
}
