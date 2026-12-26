//! Cambiar de versión de punta a punta y sin instalar nada: el servicio de la consola, un servidor en 127.0.0.1 con el
//! paquete en partes y avisos firmados con una clave que solo existe aquí. Los archivos y los programas son de
//! verdad, en una carpeta temporal; del servicio y del registro de Windows hace esta prueba.
//!
//! La versión que se pone es la que se acaba de compilar, porque su programa tiene que decir su número. La vieja es
//! el mismo código diciendo otro.
//!
//! Este archivo no puede llamarse «update» ni nada parecido: Windows pide permisos de administrador para cualquier
//! programa que parezca un instalador por su nombre.
#![cfg(windows)]

mod service_util;

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use ed25519_dalek::{Signer, SigningKey};
use mirror_core::clock::unix_ms;
use mirror_core::{Command, DisconnectReason, Event, PathInfo, PeerRecord};
use mirror_host::ipc::{connect, Sender as PipeSender};
use mirror_host::service::launch::active_session;
use mirror_host::service::store::Store;
use mirror_host::service::supervisor::Launch;
use mirror_host::service::updater::{Kit, Machine};
use mirror_host::service::{run, Core, Events, Notice, Options};
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::{FarewellReason, SessionWant};
use mirror_proto::{DeviceId, DeviceKind};
use mirror_setup::life::Life;
use mirror_setup::names::{Paths, GO_BACK_ARG, TRAY_ARG};
use mirror_setup::notice::{hex, seal, Blob, Key, Notice as Published, Release};
use mirror_setup::package::{write_package, Package};
use mirror_setup::setup::{change, install};
use mirror_setup::state::{Change, How, State, TRIAL_MINUTES};
use mirror_setup::system::{Data, OnFailure, Rule, Service, System, Value};
use service_util::*;
use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{sleep, JoinHandle};
use std::time::{Duration, Instant};

const OLD: &str = "0.3.9";
const NEW: &str = env!("CARGO_PKG_VERSION");
const DAY_MS: u64 = 24 * 3600 * 1000;
/// Otra sesión donde estaba abierta la app, y que al volver ya no está.
const ELSEWHERE: u32 = 77;

fn secret(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn phone() -> PeerRecord {
    PeerRecord {
        id: DeviceId::from_public_key(&[5; 32]),
        kind: DeviceKind::Phone,
        name: "moto g(60)".into(),
        public_key: [5; 32],
        pair_key: [6; 32],
        paired_at_ms: 1,
        known_addrs: Vec::new(),
        macs: Vec::new(),
        cloud_url: None,
        cloud_pass: None,
        via: None,
    }
}

// ---------------------------------------------------------------- Lo que se publica

/// Cómo se porta la versión de un paquete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Behavior {
    Good,
    /// Windows no consigue arrancarla.
    Broken,
    /// Arranca, dice que está bien y se cae a los pocos segundos.
    Falls,
    /// Arranca, pero no consigue abrir su puerto.
    Deaf,
    /// Su programa no se puede ejecutar aquí.
    Unusable,
}

/// El programa de verdad, y lo demás solo para reconocerlo después.
fn package(version: &str, behavior: Behavior) -> Vec<u8> {
    let program = env!("CARGO_BIN_EXE_slipcast-host");
    // Todas las copias de trabajo lo compilan en el mismo sitio.
    let said = std::process::Command::new(program).arg("version").output().unwrap().stdout;
    let said = String::from_utf8_lossy(&said).trim().to_owned();
    assert_eq!(said, NEW, "lo compiló otra copia: hay que tocar src/main.rs para que se vuelva a hacer");
    let host = match behavior {
        _ if version != NEW => b"el de antes".into(),
        Behavior::Unusable => b"esto no es un programa".into(),
        _ => std::fs::read(program).unwrap(),
    };
    let (apk, behavior) = (format!("apk {version}").repeat(9_000), format!("{behavior:?}"));
    // Que no se pueda comprimir, para que el paquete ocupe más de una parte.
    let mut noise = vec![0; 6 << 20];
    getrandom::fill(&mut noise).unwrap();
    let files: [(&str, &[u8]); 7] = [
        ("slipcast-host.exe", &host),
        ("Slipcast.exe", b"app"),
        ("Desinstalar.exe", b"desinstalador"),
        ("Slipcast.apk", apk.as_bytes()),
        ("version.txt", version.as_bytes()),
        ("como.txt", behavior.as_bytes()),
        ("relleno.bin", &noise),
    ];
    let mut bytes = Vec::new();
    write_package(version, &files, &mut bytes).unwrap();
    bytes
}

/// Un servidor de archivos que además sabe quedarse callado.
struct Server {
    base: String,
    files: Mutex<HashMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
    /// Desde esa petición de una parte, contando desde uno, no contesta.
    silent_from: Mutex<Option<usize>>,
}

impl Server {
    fn start() -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Arc::new(Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            files: Mutex::default(),
            asked: Mutex::default(),
            silent_from: Mutex::default(),
        });
        let answering = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let Some(first) = lines.next() else { continue };
                lines.take_while(|line| !line.is_empty()).for_each(drop);
                let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                answering.asked.lock().unwrap().push(path.clone());
                let silent = *answering.silent_from.lock().unwrap();
                if path.starts_with("/partes/") && silent.is_some_and(|from| answering.parts_asked() >= from)
                {
                    // La red se quedó muda: nadie cierra la conexión.
                    std::mem::forget(stream);
                    continue;
                }
                let found = answering.files.lock().unwrap().get(&path).cloned();
                let status = if found.is_some() { "200 OK" } else { "404 Not Found" };
                let body = found.unwrap_or_default();
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
                let _ = (&stream).write_all(&[head.as_bytes(), b"Connection: close\r\n\r\n", &body].concat());
            }
        });
        server
    }

    fn parts_asked(&self) -> usize {
        self.asked.lock().unwrap().iter().filter(|path| path.starts_with("/partes/")).count()
    }

    /// Publica una versión como lo haría el autor, firmada con esa clave. Devuelve cómo es su paquete.
    fn publish(&self, series: u64, behavior: Behavior, key: u8) -> Blob {
        static PACKAGES: Mutex<Option<HashMap<Behavior, Arc<Vec<u8>>>>> = Mutex::new(None);
        let bytes = {
            let mut packages = PACKAGES.lock().unwrap();
            let made = || Arc::new(package(NEW, behavior));
            packages.get_or_insert_default().entry(behavior).or_insert_with(made).clone()
        };
        let mut files = self.files.lock().unwrap();
        let blob = Blob::split(&bytes, |name, piece| {
            files.insert(format!("/partes/{name}"), piece.to_vec());
            Ok(())
        });
        let blob = blob.unwrap();
        let now = unix_ms();
        let news = vec!["Conecta más rápido fuera de casa.".into()];
        let package = blob.clone();
        let releases =
            vec![Release { version: NEW.into(), requires: Vec::new(), news, news_en: Vec::new(), package }];
        let notice = Published {
            series,
            issued_ms: now - DAY_MS,
            expires_ms: now + 180 * DAY_MS,
            base: None,
            releases,
        };
        let unsigned = notice.unsigned();
        // Dice siempre que firma la clave de verdad.
        let sealed = seal(&unsigned, 1, &secret(key).sign(&unsigned).to_bytes()).unwrap();
        files.insert("/estable/aviso".into(), sealed);
        blob
    }
}

// ---------------------------------------------------------------- Un Windows en una carpeta

struct FakeCore(Sender<Command>);

impl Core for FakeCore {
    fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }
}

/// El servicio en marcha. Su núcleo es de mentira: los celulares los pone la prueba.
struct Running {
    notify: Sender<Notice>,
    thread: JoinHandle<anyhow::Result<()>>,
    events: Arc<Mutex<Events>>,
    commands: Receiver<Command>,
}

struct World {
    folder: PathBuf,
    ui_pipe: String,
    paths: Paths,
    server: Arc<Server>,
    registry: Mutex<BTreeMap<(String, String), Data>>,
    command: Mutex<Option<String>>,
    running: Mutex<Option<Running>>,
    /// Qué hace si el servicio se cae, y las caídas que lleva contadas.
    on_failure: Mutex<OnFailure>,
    failures: Mutex<u32>,
    free_space: Mutex<u64>,
    /// Lo que se espera como mucho a que una versión diga que está bien.
    patience: Mutex<Duration>,
    /// Se va la luz en cuanto arranque la nueva.
    blackout: AtomicBool,
    changing: AtomicBool,
    app_open: AtomicBool,
    opened: Mutex<Vec<(u32, PathBuf, Vec<String>)>>,
}

fn text_in(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

fn ok_if_missing(result: io::Result<()>) -> io::Result<()> {
    result.or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) })
}

/// Lo que se les presta al instalador y al actualizador.
#[derive(Clone)]
struct Lent(Arc<World>);

/// Con la versión vieja instalada, en marcha y con un celular unido.
struct Bench {
    lent: Lent,
    place: Place,
}

impl Bench {
    fn start() -> Self {
        let place = Place::new();
        let paths = Paths {
            program: place.folder.join("programas").join("Slipcast"),
            data: place.folder.join("datos"),
            shortcut: place.folder.join("Slipcast.lnk"),
            desktop: place.folder.join("Slipcast del escritorio.lnk"),
        };
        std::fs::create_dir_all(paths.program.parent().unwrap()).unwrap();
        let store = Store::open(&paths.data, false).unwrap();
        let mut saved = store.load().unwrap();
        saved.peers.push(phone());
        store.save(&saved).unwrap();
        let lent = Lent(Arc::new(World {
            folder: place.folder.clone(),
            ui_pipe: place.ui_pipe.clone(),
            paths,
            server: Server::start(),
            registry: Mutex::default(),
            command: Mutex::default(),
            running: Mutex::default(),
            on_failure: Mutex::new(OnFailure::Nothing),
            failures: Mutex::default(),
            free_space: Mutex::new(1 << 40),
            patience: Mutex::new(LONG),
            blackout: AtomicBool::new(false),
            changing: AtomicBool::new(false),
            app_open: AtomicBool::new(true),
            opened: Mutex::default(),
        }));
        let old = package(OLD, Behavior::Good);
        install(&lent, &Package::open(&old).unwrap(), &mut |_| {}).unwrap();
        Self { lent, place }
    }

    fn world(&self) -> &World {
        &self.lent.0
    }

    /// Lo que la ventana sabe de las versiones, en cuanto cumpla eso. Si el servicio se va, espera al siguiente.
    fn until(&self, what: &str, mut pick: impl FnMut(&UpdateState) -> bool) -> UpdateState {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut last = None;
        while Instant::now() < deadline {
            let Ok(pipe) = connect(&self.place.ui_pipe) else {
                sleep(Duration::from_millis(20));
                continue;
            };
            let pipe = Arc::new(pipe);
            let window = PipeSender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
            window.send(&UiRequest::Subscribe);
            // Leer espera para siempre: si no llega nada, alguien tiene que cortar.
            let (_reading, over) = unbounded::<()>();
            let reading = pipe.clone();
            std::thread::spawn(move || {
                if over.recv_deadline(deadline) == Err(RecvTimeoutError::Timeout) {
                    reading.close();
                }
            });
            let mut buffer = Vec::new();
            let (since, mut progress) = (Instant::now(), 0);
            while let Ok(event) = pipe.read::<UiEvent>(&mut buffer) {
                let UiEvent::Update(state) = event else { continue };
                progress += u128::from(matches!(state.step, UpdateStep::Downloading { .. }));
                // El primero llega al suscribirse, y otro puede estar de camino.
                assert!(progress <= since.elapsed().as_millis() / 100 + 2, "diez por segundo, como mucho");
                if pick(&state) {
                    return state;
                }
                last = Some(state);
            }
        }
        panic!("no llega: {what}. Lo último fue {last:?}");
    }

    fn order(&self, order: UpdateOrder) {
        let ui = self.place.ui();
        ui.ask(UiRequest::Update(order));
        // Por la misma ventana: cuando conteste, lo anterior ya está atendido.
        ui.ask(UiRequest::Diagnostics);
        ui.find(|event| matches!(event, UiEvent::Diagnostics(_)).then_some(()));
    }

    /// Busca y espera a que se ofrezca la nueva.
    fn find_new(&self) -> UpdateState {
        self.order(UpdateOrder::Check);
        self.until("que se ofrezca", |state| state.step == UpdateStep::Available)
    }

    /// Quién es este PC, a cuántos tiene unidos y qué versión lleva, visto desde la ventana.
    fn seen(&self) -> (DeviceId, usize, String) {
        let state = self.place.ui().state();
        (state.id, state.devices.len(), state.version)
    }

    /// Lo que se recuerda, cuando ya recogió lo que quedara del cambio.
    fn settled(&self) -> State {
        let clean = |state: &State| state.reopen.is_empty() && !self.world().paths.change().exists();
        wait_for("que recoja", || Some(self.lent.recall()).filter(clean))
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let running = self.world().running().take();
        if let Some(Running { notify, thread, .. }) = running {
            let _ = notify.send(Notice::Stop(FarewellReason::ServiceStop));
            let _ = thread.join();
        }
    }
}

impl World {
    fn installed(&self) -> String {
        text_in(&self.paths.program.join("version.txt"))
    }

    /// Si la versión puesta se porta así.
    fn behaves(&self, behavior: Behavior) -> bool {
        text_in(&self.paths.program.join("como.txt")) == format!("{behavior:?}")
    }

    fn running(&self) -> MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap()
    }

    fn tell(&self, event: Event) {
        let events = self.running().as_ref().expect("no hay servicio").events.clone();
        (events.lock().unwrap())(event);
    }

    /// El celular entra a ver el PC.
    fn phone_enters(&self) {
        let (peer, want) = (phone().id, SessionWant { view_pc: true, view_phone: false });
        let view = Some(ViewRequest::new(StreamKind::PcScreen));
        self.tell(Event::Connecting { peer, want, view, asked: true });
        let remote = "127.0.0.1:47821".parse().unwrap();
        self.tell(Event::Connected {
            peer,
            path: PathInfo { kind: PathKind::Local, remote, local_ip: None },
        });
    }

    fn phone_leaves(&self) {
        self.tell(Event::Disconnected { peer: phone().id, reason: DisconnectReason::Remote });
    }
}

impl Lent {
    /// Arranca lo que haya en la carpeta de programa.
    fn launch(&self) {
        let world = &self.0;
        let version = world.installed();
        let kit = Kit {
            machine: Arc::new(self.clone()),
            paths: world.paths.clone(),
            keys: vec![Key::new(1, &hex(secret(1).verifying_key().as_bytes()))],
            base: Some(world.server.base.clone()),
            forced: None,
            state: change::started(self, &version, unix_ms()),
        };
        let logs = world.folder.join("registro").to_string_lossy().into_owned();
        let args = ["agente", "--sintetico", "--registro"].map(String::from).into_iter().chain([logs]);
        let exe = env!("CARGO_BIN_EXE_slipcast-host").into();
        let agent = Launch { exe, args: args.collect(), privileged: false };
        let options = Options {
            port: 0,
            loopback_only: true,
            ui_pipe: world.ui_pipe.clone(),
            app: world.paths.program.join("Slipcast.apk"),
            version: version.clone(),
            updates: Some(kit),
            ..Options::console(world.paths.data.clone(), agent)
        };
        let (notify, notices) = unbounded();
        let (sent, commands) = unbounded();
        let (give, given) = unbounded::<Events>();
        let thread = std::thread::spawn(move || {
            run(options, &notices, move |_, events| {
                give.send(events).unwrap();
                Ok(Box::new(FakeCore(sent)))
            })
        });
        let events = Arc::new(Mutex::new(given.recv_timeout(LONG).expect("el servicio no arrancó")));
        if !world.behaves(Behavior::Deaf) {
            (events.lock().unwrap())(Event::Listening { port: 47_820 });
        }
        *world.running() = Some(Running { notify, thread, events, commands });
        println!("en marcha la {version}");

        if world.behaves(Behavior::Falls) {
            let lent = self.clone();
            std::thread::spawn(move || lent.fall_soon(&version));
        }
    }

    /// Se cae cuando quien la puso ya la dio por buena, o a los pocos segundos si nadie la está poniendo.
    fn fall_soon(&self, version: &str) {
        let signed = || {
            let entries = self.0.registry.lock().unwrap();
            entries
                .iter()
                .any(|((_, name), data)| name == "DisplayVersion" && *data == Data::Text(version.to_owned()))
        };
        let begun = Instant::now();
        while !signed() || self.0.changing.load(Ordering::Relaxed) {
            assert!(begun.elapsed() < LONG, "nadie la dio por buena");
            sleep(Duration::from_millis(50));
        }
        sleep(Duration::from_millis(300));
        println!("se cae la {version}");
        self.halt();
        let failures = {
            let mut failures = self.0.failures.lock().unwrap();
            *failures += 1;
            *failures
        };
        // Lo que haría Windows, sin esperar entre una vez y otra.
        let what = *self.0.on_failure.lock().unwrap();
        match what {
            OnFailure::Nothing => {}
            OnFailure::GoBack if failures >= 3 => self.go_back(),
            OnFailure::GoBack | OnFailure::Restart => self.launch(),
        }
    }

    /// Lo que ejecuta la versión anterior con «volver».
    fn go_back(&self) {
        let version = text_in(&self.0.paths.previous().join("version.txt"));
        println!("vuelve la {version}");
        change::go_back(self, &version, unix_ms(), &mut |_| {}).unwrap();
    }

    fn halt(&self) {
        let running = self.0.running().take();
        if let Some(Running { notify, thread, .. }) = running {
            let _ = notify.send(Notice::Stop(FarewellReason::ServiceStop));
            thread.join().unwrap().unwrap();
        }
    }
}

impl Machine for Lent {
    fn system(&self) -> io::Result<Box<dyn System>> {
        Ok(Box::new(self.clone()))
    }

    /// Las órdenes de `slipcast-host.exe`, sin salir de este proceso: el programa de verdad cambiaría el Slipcast de
    /// este PC.
    fn run(&self, exe: &Path, arguments: &[String]) -> io::Result<u32> {
        let paths = &self.0.paths;
        if let [order] = arguments {
            assert_eq!((order.as_str(), exe), (GO_BACK_ARG, paths.previous_host().as_path()));
            self.go_back();
            return Ok(0);
        }
        let bytes = std::fs::read(paths.package())?;
        let digest = Blob::split(&bytes, |_, _| Ok(()))?.sha256;
        let package = paths.package().display().to_string();
        assert_eq!(exe, paths.helper());
        assert_eq!(arguments, ["actualizar", "--paquete", &package, "--huella", &digest]);
        let result = change::update(self, &Package::open(&bytes).unwrap(), &mut |_| {});
        println!("el cambio terminó: {result:?}");
        Ok(u32::from(result.is_err()))
    }

    fn open(&self, session: u32, exe: &Path, arguments: &[String]) -> io::Result<()> {
        if session == ELSEWHERE {
            return Err(io::Error::other("ahí ya no hay nadie"));
        }
        self.0.opened.lock().unwrap().push((session, exe.into(), arguments.into()));
        self.0.app_open.store(true, Ordering::Relaxed);
        Ok(())
    }
}

impl System for Lent {
    fn paths(&self) -> &Paths {
        &self.0.paths
    }
    fn elevated(&self) -> bool {
        true
    }
    fn lock(&self) -> io::Result<Option<Box<dyn Any>>> {
        struct Turn(Arc<World>);
        impl Drop for Turn {
            fn drop(&mut self) {
                self.0.changing.store(false, Ordering::Relaxed);
            }
        }
        for _ in 0..20 {
            if !self.0.changing.swap(true, Ordering::Relaxed) {
                return Ok(Some(Box::new(Turn(self.0.clone()))));
            }
            sleep(Duration::from_millis(50));
        }
        Ok(None)
    }
    fn free_space(&self) -> io::Result<u64> {
        Ok(*self.0.free_space.lock().unwrap())
    }

    fn exists(&self, path: &Path) -> bool {
        path.symlink_metadata().is_ok()
    }
    fn is_empty(&self, dir: &Path) -> bool {
        dir.read_dir().is_ok_and(|mut entries| entries.next().is_none())
    }
    fn size(&self, path: &Path) -> Option<u64> {
        let info = path.symlink_metadata().ok()?;
        if !info.is_dir() {
            return Some(info.len());
        }
        Some(path.read_dir().ok()?.flatten().filter_map(|entry| self.size(&entry.path())).sum())
    }
    fn create_program_dir(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir(dir)
    }
    fn write_file(&self, path: &Path, source: &mut dyn Read) -> io::Result<()> {
        io::copy(source, &mut std::fs::File::create_new(path)?).map(drop)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        ok_if_missing(if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) })
    }
    fn remove_at_boot(&self, _dir: &Path) -> io::Result<()> {
        unreachable!("nadie desinstala")
    }
    fn prepare_data_dir(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.0.paths.data)
    }
    fn put_helper(&self, host: &Path) -> io::Result<()> {
        let helper = self.0.paths.helper();
        if helper.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(self.0.paths.change())?;
        std::fs::copy(host, helper).map(drop)
    }

    fn recall(&self) -> State {
        State::load(&self.0.paths.state())
    }
    fn remember(&self, state: &State) -> io::Result<()> {
        state.save(&self.0.paths.state())
    }
    fn close_processes(&self, _dir: &Path) -> io::Result<Vec<u32>> {
        let open = self.0.app_open.swap(false, Ordering::Relaxed);
        Ok(if open { vec![active_session().unwrap(), ELSEWHERE] } else { Vec::new() })
    }

    fn service(&self) -> io::Result<Option<Service>> {
        let command = self.0.command.lock().unwrap().clone();
        Ok(command.map(|command| Service { command, running: self.0.running().is_some() }))
    }
    fn put_service(&self, command: &str) -> io::Result<()> {
        *self.0.command.lock().unwrap() = Some(command.into());
        Ok(())
    }
    fn on_failure(&self, what: OnFailure) -> io::Result<()> {
        *self.0.on_failure.lock().unwrap() = what;
        Ok(())
    }
    fn start_service(&self) -> io::Result<()> {
        assert_eq!(self.0.command.lock().unwrap().as_ref(), Some(&self.0.paths.service_command()));
        if self.0.behaves(Behavior::Broken) {
            return Err(io::Error::other("se detuvo al arrancar, código 1067"));
        }
        if self.0.blackout.load(Ordering::Relaxed) {
            // Quien hacía el cambio ya no sigue, y su turno se queda libre.
            self.0.changing.store(false, Ordering::Relaxed);
            self.0.blackout.store(false, Ordering::Relaxed);
            loop {
                std::thread::park();
            }
        }
        if self.0.running().is_none() {
            self.launch();
        }
        Ok(())
    }
    fn await_life(&self, change: &Change, limit: Duration) -> io::Result<()> {
        let deadline = Instant::now() + limit.min(*self.0.patience.lock().unwrap());
        let mut last = "no dijo nada".to_owned();
        while Instant::now() < deadline {
            let bytes = std::fs::read(self.0.paths.life()).unwrap_or_default();
            if let Ok(life) = serde_json::from_slice::<Life>(&bytes) {
                let same = life.version == change.to && life.id == change.id && life.peers == change.peers;
                if same && life.port && (life.agent || !change.agent) {
                    assert!(change.agent && !life.id.is_empty(), "había con qué comparar: {change:?}");
                    return Ok(());
                }
                last = format!("{life:?}");
            }
            sleep(Duration::from_millis(50));
        }
        Err(io::Error::other(last))
    }
    fn stop_service(&self) -> io::Result<()> {
        self.halt();
        self.on_failure(OnFailure::Nothing)
    }
    fn delete_service(&self) -> io::Result<()> {
        *self.0.command.lock().unwrap() = None;
        Ok(())
    }
    fn forget_cloud(&self, _host: &Path) {}

    fn read_value(&self, value: Value) -> io::Result<Option<Data>> {
        let id = (value.key.to_owned(), value.name.to_owned());
        Ok(self.0.registry.lock().unwrap().get(&id).cloned())
    }
    fn write_value(&self, value: Value, data: Option<&Data>) -> io::Result<()> {
        let id = (value.key.to_owned(), value.name.to_owned());
        let mut registry = self.0.registry.lock().unwrap();
        match data {
            Some(data) => registry.insert(id, data.clone()),
            None => registry.remove(&id),
        };
        Ok(())
    }
    fn remove_key(&self, key: &str) -> io::Result<()> {
        self.0.registry.lock().unwrap().retain(|(found, _), _| found != key);
        Ok(())
    }

    /// Como un PC con el firewall de Windows apagado.
    fn firewall_rules(&self) -> io::Result<Option<Vec<Rule>>> {
        Ok(None)
    }
    fn add_firewall_rule(&self, _rule: &Rule) -> io::Result<()> {
        unreachable!("no hay firewall")
    }
    fn remove_firewall_rules(&self, _which: &dyn Fn(&Rule) -> bool) -> io::Result<()> {
        Ok(())
    }
    fn put_shortcut(&self, at: &Path) -> io::Result<()> {
        std::fs::write(at, b"acceso")
    }
    fn remove_shortcut(&self, at: &Path) -> io::Result<()> {
        ok_if_missing(std::fs::remove_file(at))
    }
}

// ---------------------------------------------------------------- Las pruebas

#[test]
fn una_version_buena_se_pone_con_un_clic_cuando_nadie_usa_slipcast() {
    let bench = Bench::start();
    let world = bench.world();
    let (id, ..) = bench.seen();
    let parts = world.server.publish(7, Behavior::Good, 1).parts.len();
    assert!(parts > 1, "el paquete tiene que ir en partes");

    let offered = bench.find_new();
    assert_eq!((offered.version.as_deref(), offered.told, offered.later), (Some(NEW), false, false));
    assert_eq!(offered.news, ["Conecta más rápido fuera de casa."]);
    assert_eq!(world.server.parts_asked(), 0, "no se descarga nada hasta pedirla");

    // Alguien está viendo el PC: se baja, pero espera.
    world.phone_enters();
    bench.order(UpdateOrder::Install);
    let waiting = bench.until("que espere", |state| matches!(state.step, UpdateStep::Waiting { .. }));
    assert_eq!(waiting.step, UpdateStep::Waiting { by: Some("moto g(60)".into()) });
    assert_eq!(world.server.parts_asked(), parts);
    sleep(Duration::from_millis(700));
    assert_eq!(world.installed(), OLD, "con alguien usándolo no se toca nada");

    let free = Instant::now();
    world.phone_leaves();
    let updated = bench.until("que se ponga", |state| state.step == UpdateStep::Updated);
    println!("de quedar libre a contarlo la nueva: {:?}", free.elapsed());
    assert_eq!((updated.version.as_deref(), updated.told, updated.problem), (Some(NEW), false, None));
    assert_eq!(bench.seen(), (id, 1, NEW.to_owned()), "es el mismo PC, con el mismo celular");
    assert_eq!(world.installed(), NEW);

    // La anterior se queda al lado, con sus datos, y Windows sabe llamarla.
    let state = bench.settled();
    let change = state.change.unwrap();
    assert_eq!((change.from.as_str(), change.trial, change.starts.len()), (OLD, true, 1));
    assert_eq!(text_in(&world.paths.previous().join("version.txt")), OLD);
    assert!(world.paths.kept_data().exists());
    assert_eq!(*world.on_failure.lock().unwrap(), OnFailure::GoBack);
    // La app vuelve en la sesión que sigue ahí. La acababa de pedir, así que con su ventana.
    let opened = wait_for("que vuelva la app", || {
        Some(world.opened.lock().unwrap().clone()).filter(|opened| !opened.is_empty())
    });
    assert_eq!(opened, [(active_session().unwrap(), world.paths.app(), Vec::new())]);

    bench.order(UpdateOrder::Told);
    let known = bench.until("que se dé por sabido", |state| state.step != UpdateStep::Updated);
    assert_eq!((known.step, known.problem), (UpdateStep::UpToDate, None));
    phone_takes_the_app(world);

    // Con las 24 horas de uso cumplidas ya no hay a dónde volver.
    bench.lent.halt();
    let mut state = bench.lent.recall();
    state.change.as_mut().unwrap().minutes = TRIAL_MINUTES;
    bench.lent.remember(&state).unwrap();
    bench.lent.launch();
    // Los datos guardados se borran justo detrás de la versión anterior.
    let nothing_kept = || !world.paths.previous().exists() && !world.paths.kept_data().exists();
    wait_for("que se dé por buena", || nothing_kept().then_some(()));
    assert_eq!(bench.lent.recall().change, None);
    assert_eq!(*world.on_failure.lock().unwrap(), OnFailure::Restart);
    assert_eq!(bench.seen(), (id, 1, NEW.to_owned()));
}

/// Y ahora el celular ve que su PC lleva una mayor y la pide.
fn phone_takes_the_app(world: &World) {
    world.phone_enters();
    let peer = phone().id;
    let commands = world.running().as_ref().unwrap().commands.clone();
    let bulk = || loop {
        if let Command::Bulk { msg, .. } = commands.recv_timeout(LONG).expect("el PC no contesta") {
            return msg;
        }
    };
    world.tell(Event::Bulk { peer, msg: BulkMsg::WantApp });
    let BulkMsg::OfferApp { id, version, size } = bulk() else { panic!("no la ofreció") };
    let expected = format!("apk {NEW}").repeat(9_000);
    assert_eq!((version.as_str(), size), (NEW, expected.len() as u64));
    world.tell(Event::Bulk { peer, msg: BulkMsg::Accept { id } });
    let mut received = Vec::new();
    loop {
        match bulk() {
            BulkMsg::Chunk { offset, data, .. } => {
                assert_eq!(offset, received.len() as u64);
                received.extend(data);
                let received = received.len() as u64;
                world.tell(Event::Bulk { peer, msg: BulkMsg::Progress { id, received } });
            }
            BulkMsg::Done { .. } => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(received == expected.as_bytes(), "es la que se instaló con esta versión");
}

#[test]
fn una_que_no_arranca_deja_la_de_antes() {
    let bench = Bench::start();
    let world = bench.world();
    let before = bench.seen();
    world.server.publish(7, Behavior::Broken, 1);
    bench.find_new();
    bench.order(UpdateOrder::Install);
    let undone = bench.until("que vuelva la de antes", |state| state.step == UpdateStep::RolledBack);
    assert_eq!((undone.version.as_deref(), undone.problem), (Some(NEW), Some(UpdateProblem::Failed)));
    assert_eq!((bench.seen(), world.installed().as_str()), (before, OLD));
    check_rejected(&bench);
}

#[test]
fn una_que_se_cae_a_los_pocos_segundos_vuelve_atras_sola() {
    let bench = Bench::start();
    let world = bench.world();
    let before = bench.seen();
    world.server.publish(7, Behavior::Falls, 1);
    bench.find_new();
    bench.order(UpdateOrder::Install);
    let undone = bench.until("que vuelva la de antes", |state| state.step == UpdateStep::RolledBack);
    assert_eq!(undone.version.as_deref(), Some(NEW));
    assert_eq!((bench.seen(), world.installed().as_str()), (before, OLD));
    assert_eq!(*world.failures.lock().unwrap(), 3, "a la tercera, Windows llama a la anterior");
    check_rejected(&bench);
}

/// Nadie llegó a comprobar que funcionara. Al volver la luz se comprueba ella misma.
#[test]
fn si_se_va_la_luz_al_arrancarla_se_comprueba_sola() {
    for behavior in [Behavior::Good, Behavior::Deaf] {
        let bench = Bench::start();
        let world = bench.world();
        let before = bench.seen();
        world.server.publish(7, behavior, 1);
        bench.find_new();
        world.blackout.store(true, Ordering::Relaxed);
        bench.order(UpdateOrder::Install);
        wait_for("que se vaya la luz", || (!world.blackout.load(Ordering::Relaxed)).then_some(()));
        assert_eq!(world.installed(), NEW);
        if behavior == Behavior::Deaf {
            *world.patience.lock().unwrap() = Duration::from_secs(2);
        }
        bench.lent.launch();
        if behavior == Behavior::Good {
            let change = bench.settled().change;
            assert!(change.is_some_and(|change| change.trial && !change.failed), "sigue a prueba");
            assert_eq!(bench.seen(), (before.0, before.1, NEW.to_owned()));
        } else {
            bench.until("que vuelva la de antes", |state| state.step == UpdateStep::RolledBack);
            assert_eq!((bench.seen(), world.installed().as_str()), (before, OLD));
            check_rejected(&bench);
        }
    }
}

/// La que falló en este PC no se vuelve a ofrecer, no quedan restos y la app vuelve igual.
fn check_rejected(bench: &Bench) {
    let world = bench.world();
    let state = bench.settled();
    assert_eq!((state.change, state.rejected), (None, vec![NEW.to_owned()]));
    assert_eq!(state.outcome.unwrap().how, How::Undone);
    assert!(!world.paths.previous().exists() && !world.paths.kept_data().exists());
    assert_eq!(*world.on_failure.lock().unwrap(), OnFailure::Restart, "ya no hay a dónde volver");
    // Sin la que se pidió no hay nada que enseñar: vuelve solo a la bandeja.
    let back = (active_session().unwrap(), world.paths.app(), vec![TRAY_ARG.to_owned()]);
    wait_for("que vuelva la app", || (world.opened.lock().unwrap().last() == Some(&back)).then_some(()));

    bench.order(UpdateOrder::Told);
    bench.order(UpdateOrder::Check);
    let again = bench.until("que busque otra vez", |state| {
        state.step != UpdateStep::Checking && state.checked_at_ms.is_some()
    });
    assert_eq!((again.step, again.told), (UpdateStep::RolledBack, true));
    let asked = world.server.parts_asked();
    bench.order(UpdateOrder::Install);
    sleep(Duration::from_millis(500));
    assert_eq!(world.server.parts_asked(), asked, "ni aunque la ventana la pida");
}

/// Se corta a la mitad y además se apaga el PC. Al volver no se empieza de cero.
#[test]
fn una_descarga_cortada_sigue_donde_iba() {
    let bench = Bench::start();
    let world = bench.world();
    let parts = world.server.publish(7, Behavior::Good, 1).parts.len();
    bench.find_new();
    *world.server.silent_from.lock().unwrap() = Some(parts);
    world.phone_enters();
    bench.order(UpdateOrder::Install);
    wait_for("que pida la última", || (world.server.parts_asked() == parts).then_some(()));
    let halfway = |state: &UpdateState| matches!(state.step, UpdateStep::Downloading { .. });
    bench.until("que diga que la está bajando", halfway);
    bench.lent.halt();
    assert!(world.paths.download().metadata().unwrap().len() > 0);

    *world.server.silent_from.lock().unwrap() = None;
    bench.lent.launch();
    world.phone_enters();
    let offered = bench.until("que la siga ofreciendo", |state| state.step == UpdateStep::Available);
    assert_eq!(offered.version.as_deref(), Some(NEW), "sin preguntar otra vez");
    bench.order(UpdateOrder::Install);
    bench.until("que termine", |state| matches!(state.step, UpdateStep::Waiting { .. }));
    assert_eq!(world.server.parts_asked(), parts + 1, "solo se repite la que faltaba");
    // Y se puede dejar para otro día.
    bench.order(UpdateOrder::Cancel);
    world.phone_leaves();
    sleep(Duration::from_millis(500));
    assert_eq!((world.installed().as_str(), bench.lent.recall().change), (OLD, None));
}

/// Un disco lleno, o un programa que un antivirus no deja abrir. Se dice, y aquí no ha pasado nada.
#[test]
fn si_no_se_puede_preparar_no_se_toca_nada() {
    const MB: u64 = 1 << 20;
    let bench = Bench::start();
    let world = bench.world();
    let before = bench.seen();
    let package = world.server.publish(7, Behavior::Unusable, 1);
    bench.find_new();
    *world.free_space.lock().unwrap() = 40 * MB;
    bench.order(UpdateOrder::Install);
    let full = bench.until("que diga cuánto falta", |state| state.problem.is_some());
    // Lo que se descarga, lo que ocupa instalado y un margen.
    let missing_mb = (package.size * 4 + 32 * MB - 40 * MB).div_ceil(MB) as u32;
    assert_eq!(
        (full.step, full.problem),
        (UpdateStep::Available, Some(UpdateProblem::NoSpace { missing_mb }))
    );
    assert_eq!(world.server.parts_asked(), 0, "se mira antes de descargar");

    *world.free_space.lock().unwrap() = 1 << 40;
    bench.order(UpdateOrder::Install);
    let failed = bench.until("que diga que no se puede", |state| state.problem.is_some());
    assert_eq!((failed.step, failed.problem), (UpdateStep::Available, Some(UpdateProblem::Failed)));
    assert_eq!((bench.seen(), world.installed().as_str()), (before, OLD));
    assert_eq!(bench.lent.recall().change, None);
}

/// Quien tome el servidor puede callarse, pero no ofrecer nada suyo.
#[test]
fn un_aviso_falso_no_ofrece_nada() {
    let bench = Bench::start();
    let world = bench.world();
    world.server.publish(7, Behavior::Good, 9);
    bench.order(UpdateOrder::Check);
    let refused = bench.until("que lo rechace", |state| state.problem.is_some());
    assert_eq!((refused.step, refused.problem), (UpdateStep::Unknown, Some(UpdateProblem::Damaged)));
    bench.order(UpdateOrder::Install);
    sleep(Duration::from_millis(300));
    assert_eq!(world.server.parts_asked(), 0);

    // El de verdad entra; después, uno anterior también de verdad, no.
    world.server.publish(7, Behavior::Good, 1);
    bench.find_new();
    world.server.publish(6, Behavior::Broken, 1);
    bench.order(UpdateOrder::Check);
    let refused = bench.until("que lo rechace", |state| state.problem.is_some());
    assert_eq!((refused.step, refused.version.as_deref()), (UpdateStep::Available, Some(NEW)));
}

fn wait_for<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "no llega: {what}");
        sleep(Duration::from_millis(50));
    }
}
