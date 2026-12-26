//! Hace lo que decide [`super::updates`]: pregunta, descarga, guarda lo que hay que recordar y lanza el programa que
//! cambia la versión. Todo en un hilo y en orden, menos lo que espera a otro programa, que va aparte.
//!
//! Lo que toca los archivos y el servicio instalados es de `mirror-setup`: aquí solo se le llama.

use super::launch;
use super::orders::Input;
use super::store::Store;
use super::updates::{Job, News, Terms, Updates};
use crossbeam_channel::{unbounded, Receiver, Sender};
use mirror_core::clock::unix_ms;
use mirror_proto::ipc::UpdateProblem;
use mirror_proto::language::both;
use mirror_setup::fetch::{self, Trouble};
use mirror_setup::keys::KEYS;
use mirror_setup::names::{Paths, GO_BACK_ARG, TRAY_ARG};
use mirror_setup::notice::{is_address, Key, Release, MAX_LEN};
use mirror_setup::prepare::{prepare, Errand};
use mirror_setup::setup::{change, Aftermath, Failure, SetupError};
use mirror_setup::state::State;
use mirror_setup::system::System;
use mirror_setup::windows::build;
use mirror_setup::Windows;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Dónde se publican las versiones, mientras ningún aviso diga otra cosa.
const COMPILED: Option<&str> = option_env!("MIRROR_DESCARGAS");

fn official() -> Option<String> {
    COMPILED.map(str::trim).filter(|base| is_address(base)).map(str::to_owned)
}

/// La página de la que un celular descarga la app: está en ese mismo sitio (`cloud/descargas/pagina`).
pub fn page() -> Option<String> {
    // Un celular no admite otra cosa.
    official().filter(|base| base.starts_with("https://"))
}

/// Lo que ocupa una versión instalada, en veces lo que pesa su paquete. Hoy son dos y media.
const UNPACKED: u64 = 3;
/// Lo que tiene que quedar libre en el disco.
const SPARE: u64 = 32 << 20;
const TELL_EVERY: Duration = Duration::from_millis(100);

/// Lo que hace falta de Windows. Las pruebas ponen otro en su lugar.
pub trait Machine: Send + Sync {
    /// Se abre en el hilo que lo va a usar: no se puede pasar de uno a otro.
    fn system(&self) -> io::Result<Box<dyn System>>;
    /// Ejecuta un programa que sigue en marcha aunque paren este servicio. Vuelve cuando termina, con su código.
    fn run(&self, exe: &Path, arguments: &[String]) -> io::Result<u32>;
    /// Abre un programa en esa sesión de Windows, como si lo abriera la persona.
    fn open(&self, session: u32, exe: &Path, arguments: &[String]) -> io::Result<()>;
}

struct Installed;

impl Machine for Installed {
    fn system(&self) -> io::Result<Box<dyn System>> {
        Ok(Box::new(Windows::new()?))
    }

    fn run(&self, exe: &Path, arguments: &[String]) -> io::Result<u32> {
        launch::run_apart(exe, arguments)
    }

    fn open(&self, session: u32, exe: &Path, arguments: &[String]) -> io::Result<()> {
        launch::open_for_person(session, exe, arguments)
    }
}

/// Con qué cambia de versión un servicio.
pub struct Kit {
    pub machine: Arc<dyn Machine>,
    pub paths: Paths,
    /// Las que pueden firmar un aviso.
    pub keys: Vec<Key>,
    /// Dónde se pregunta, mientras ningún aviso diga otra cosa.
    pub base: Option<String>,
    /// Dónde se pregunta mientras lo diga `desarrollo.json`.
    pub forced: Option<String>,
    /// Lo que se recordaba al arrancar.
    pub state: State,
}

impl Kit {
    /// El del servicio instalado. Hay que pedirlo al arrancar, antes que nada que pueda fallar: si esta versión está
    /// a prueba, aquí se cuenta que arrancó, y sin esa cuenta una que se cae siempre no volvería atrás.
    pub fn installed(version: &str) -> io::Result<Self> {
        let windows = Windows::new()?;
        let state = change::started(&windows, version, unix_ms());
        Ok(Self {
            machine: Arc::new(Installed),
            paths: windows.paths().clone(),
            keys: KEYS.into(),
            base: official(),
            forced: None,
            state,
        })
    }

    pub(super) fn start(self, version: &str, inbox: Sender<Input>) -> io::Result<(Updates, Updater)> {
        let Self { machine, paths, keys, base, forced, state } = self;
        let terms = Terms { version: version.into(), build: build(), keys, base, forced };
        let worker = Arc::new(Worker { machine, paths, version: version.into(), inbox });
        let (jobs, received) = unbounded();
        std::thread::Builder::new().name("actualizador".into()).spawn(move || worker.work(&received))?;
        Ok((Updates::new(terms, state, Instant::now(), unix_ms()), Updater(jobs)))
    }
}

/// Al soltarlo nadie espera al hilo: puede estar pendiente de la red.
pub struct Updater(Sender<Job>);

impl Updater {
    pub fn perform(&self, job: Job) {
        let _ = self.0.send(job);
    }
}

struct Worker {
    machine: Arc<dyn Machine>,
    paths: Paths,
    version: String,
    inbox: Sender<Input>,
}

impl Worker {
    fn work(self: &Arc<Self>, jobs: &Receiver<Job>) {
        for job in jobs {
            match job {
                Job::Save(state) => {
                    if let Err(error) = state.save(&self.paths.state()) {
                        log::error!("no se pudo guardar lo que se recuerda de las versiones: {error}");
                    }
                }
                Job::Tell(life) => {
                    if let Err(error) = life.tell(&self.paths.life()) {
                        log::error!("no se pudo decir que esta versión funciona: {error}");
                    }
                }
                Job::Ask { base } => {
                    let url = format!("{}/estable/aviso", base.trim_end_matches('/'));
                    let answer = fetch::get(&url, MAX_LEN, &AtomicBool::new(false)).map_err(|trouble| {
                        log::warn!("no se pudo preguntar por versiones nuevas: {trouble}");
                        problem(&trouble)
                    });
                    self.tell(News::Asked(answer));
                }
                Job::Bring { base, release, stop } => {
                    self.tell(News::Brought(self.bring(&base, &release, &stop)));
                }
                Job::Change(state, Errand { exe, arguments }) => {
                    let ready = Store::keep_for_return(&self.paths.data)
                        .and_then(|()| state.save(&self.paths.state()));
                    self.hand_over(ready, exe, arguments);
                }
                Job::GoBack(state) => {
                    let ready = state.save(&self.paths.state());
                    self.hand_over(ready, self.paths.previous_host(), vec![GO_BACK_ARG.into()]);
                }
                Job::Finish { proven } => {
                    let worker = self.clone();
                    // Puede esperar tres minutos a que esta versión diga que está bien, y eso lo escribe este hilo.
                    self.aside("recoger", move || News::Finished(worker.finish(proven).map(Box::new)));
                }
                Job::Reopen { sessions, window } => self.reopen(&sessions, window),
            }
        }
    }

    fn tell(&self, news: News) {
        let _ = self.inbox.send(Input::Update(news));
    }

    /// Nadie lo espera: el servicio tiene que poder terminar con eso a medias.
    fn aside(self: &Arc<Self>, name: &str, work: impl FnOnce() -> News + Send + 'static) {
        let worker = self.clone();
        let started = std::thread::Builder::new().name(name.into()).spawn(move || worker.tell(work()));
        if let Err(error) = started {
            log::error!("no se pudo empezar {name}: {error}");
            self.tell(News::Ended);
        }
    }

    fn bring(&self, base: &str, release: &Release, stop: &AtomicBool) -> Result<Errand, UpdateProblem> {
        let Release { version, package, .. } = release;
        self.room_for(package.size)?;
        // Solo esta: la de arriba guarda las claves y la crea el almacén, cerrada a los demás.
        let _ = std::fs::create_dir(self.paths.updates());
        log::info!("se descarga la {version}");
        let mut told: Option<Instant> = None;
        let progress = |done| {
            if told.is_none_or(|at| at.elapsed() >= TELL_EVERY) {
                told = Some(Instant::now());
                self.tell(News::Progress(done));
            }
        };
        fetch::bring(base, package, &self.paths.download(), stop, progress).map_err(|trouble| {
            log::warn!("no se pudo descargar la {version}: {trouble}");
            self.why(&trouble, package.size)
        })?;
        prepare(&self.paths, version, &package.sha256).map_err(|error| {
            log::error!("la {version} llegó bien, pero no se puede poner: {error}");
            self.room_for(package.size).err().unwrap_or(UpdateProblem::Failed)
        })
    }

    fn why(&self, trouble: &Trouble, size: u64) -> UpdateProblem {
        match trouble {
            Trouble::Disk(_) => self.room_for(size).err().unwrap_or(UpdateProblem::Failed),
            other => problem(other),
        }
    }

    /// Que quepan lo que se descarga y la versión instalada al lado de la de ahora.
    fn room_for(&self, package: u64) -> Result<(), UpdateProblem> {
        let free = self.machine.system().and_then(|system| system.free_space()).map_err(|error| {
            log::error!("no se sabe cuánto sitio queda en el disco: {error}");
            UpdateProblem::Failed
        })?;
        match (package * (1 + UNPACKED) + SPARE).saturating_sub(free) {
            0 => Ok(()),
            missing => Err(UpdateProblem::NoSpace { missing_mb: missing.div_ceil(1 << 20) as u32 }),
        }
    }

    /// Le deja el sitio a otro programa, que lo primero que hará es parar este servicio.
    fn hand_over(self: &Arc<Self>, ready: io::Result<()>, exe: PathBuf, arguments: Vec<String>) {
        let worker = self.clone();
        self.aside("cambio", move || {
            let order = arguments.first().cloned().unwrap_or_default();
            log::info!("se lanza «{order}» con {}", exe.display());
            match ready.and_then(|()| worker.machine.run(&exe, &arguments)) {
                Ok(code) => {
                    log::error!("«{order}» terminó con el código {code} y este servicio sigue en marcha")
                }
                Err(error) => log::error!("no se pudo lanzar «{order}»: {error}"),
            }
            News::Ended
        });
    }

    fn finish(&self, proven: bool) -> Result<State, Failure> {
        let system = self.machine.system().map_err(|source| Failure {
            error: SetupError::Windows {
                what: both("No se pudo consultar Windows", "Windows couldn't be checked"),
                source,
            },
            aftermath: Aftermath::Kept,
        })?;
        if proven {
            change::settle(&*system, &self.version)
        } else {
            change::tidy(&*system, &self.version)
        }
    }

    fn reopen(&self, sessions: &[u32], window: bool) {
        let here = launch::active_session().filter(|_| window);
        for session in sessions {
            // Sin argumentos, la app abre su ventana.
            let arguments = if here == Some(*session) { Vec::new() } else { vec![TRAY_ARG.to_owned()] };
            if let Err(error) = self.machine.open(*session, &self.paths.app(), &arguments) {
                log::warn!("la app no volvió a la sesión {session}: {error}");
            }
        }
    }
}

/// Lo que se le cuenta a la persona.
fn problem(trouble: &Trouble) -> UpdateProblem {
    match trouble {
        // Quien lo paró no necesita que se lo expliquen.
        Trouble::Stopped | Trouble::Network(_) | Trouble::Status(_) => UpdateProblem::Offline,
        Trouble::Wrong => UpdateProblem::Damaged,
        Trouble::Disk(_) => UpdateProblem::Failed,
    }
}
