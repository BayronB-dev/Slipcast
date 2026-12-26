//! Un Windows de mentira, en memoria. Es más estricto que el de verdad: se detiene ante descuidos que allí
//! pasarían inadvertidos, y puede fallar o quedarse sin luz en la operación que se le pida.
//!
//! Sabe también arrancar el servicio que tenga apuntado, volver a arrancarlo si se cae y llamar a la versión
//! anterior, como haría Windows. El contenido de `slipcast-host.exe` dice qué versión es y cómo se porta:
//! `host 0.5.0`, y detrás, si acaso, [`BROKEN`] o [`SILENT`].

use crate::names::{is_inside, Paths, ACTIVATOR, HOST_EXE, RESCUE_ARG, SERVICE_ARG};
use crate::setup::{change, Failure};
use crate::state::{self, Change};
use crate::system::{Data, OnFailure, Rule, Service, System, Value};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use windows::Win32::Foundation::ERROR_SHUTDOWN_IN_PROGRESS;

/// Como acaba el contenido de un servicio que se cae al arrancar.
pub const BROKEN: &[u8] = b"se cae al arrancar";
/// Y el de uno que arranca, pero al que le falta algo de lo que tenía el de antes.
pub const SILENT: &[u8] = b"no dice que vaya bien";
/// Nadie pide tantas operaciones entre una trampa y otra: quien llega aquí da vueltas y no va a terminar.
const ENDLESS: usize = 100_000;

pub struct Fake {
    paths: Paths,
    pub state: RefCell<State>,
    pub trap: Cell<Trap>,
    /// Si la luz se va mientras se borra una carpeta: que lo primero en desaparecer sea su programa, o lo último.
    pub host_goes_first: Cell<bool>,
    /// Antes de qué operación vuelve Windows a arrancar un servicio que se cayó mientras alguien trabajaba: no
    /// sabe que lo están cambiando.
    pub late_restart: Cell<Option<usize>>,
    /// Lo que arrancó entonces fue el rescate, que espera su turno.
    rescue_waits: Cell<bool>,
    operations: Cell<usize>,
    locked: Rc<Cell<bool>>,
    /// Quien trabaja ahora es el propio servicio.
    serving: Cell<bool>,
}

/// Qué falla, contando las operaciones desde cero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trap {
    None,
    /// Falla sin hacer nada.
    Before(usize),
    /// Se hace, pero Windows responde que falló.
    After(usize),
    /// Se va la luz: esa y todas las siguientes se pierden.
    PowerOff(usize),
    /// La persona apaga el PC: desde la primera, Windows detiene el servicio y no arranca ninguno más. Desde la
    /// segunda se pierden todas.
    ShutDown(usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub elevated: bool,
    pub free_space: u64,
    pub dirs: BTreeMap<PathBuf, Access>,
    pub files: BTreeMap<PathBuf, Vec<u8>>,
    /// Sesión y ejecutable de cada proceso en marcha, sin contar el servicio ni este instalador.
    pub processes: Vec<(u32, PathBuf)>,
    /// Dónde está el ejecutable de quien trabaja.
    pub installer: PathBuf,
    pub service: Option<Service>,
    pub on_failure: OnFailure,
    /// Las caídas seguidas que lleva contadas Windows, sean de la versión que sean.
    pub failures: u32,
    pub registry: BTreeMap<(String, String), Data>,
    pub rules: Vec<Rule>,
    pub firewall_off: bool,
    /// Y si dicen quién atiende los avisos.
    pub shortcuts: BTreeMap<PathBuf, bool>,
    /// Un antivirus no deja escribir en el escritorio.
    pub desktop_guarded: bool,
    /// Lo que Windows borrará la próxima vez que arranque.
    pub at_boot: Vec<PathBuf>,
    /// Un archivo que otro programa tiene abierto y no deja borrar.
    pub held: Option<PathBuf>,
    /// El punto de encuentro ya olvidó a este PC.
    pub cloud_forgotten: bool,
    pub now_ms: u64,
}

/// Quién puede escribir en una carpeta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Escriben los administradores y leen todos.
    Program,
    /// Solo los administradores, incluso para leer.
    Data,
    /// La creó otra cuenta.
    Anyone,
}

fn failure(text: impl Into<String>) -> io::Error {
    io::Error::other(text.into())
}

impl Default for Fake {
    fn default() -> Self {
        let paths = Paths {
            program: r"C:\Program Files\Slipcast".into(),
            data: r"C:\ProgramData\Slipcast".into(),
            shortcut: r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Slipcast.lnk".into(),
            desktop: r"C:\Users\Public\Desktop\Slipcast.lnk".into(),
        };
        let state = State {
            elevated: true,
            free_space: 1 << 40,
            dirs: BTreeMap::new(),
            files: BTreeMap::new(),
            processes: Vec::new(),
            installer: r"D:\Descargas\Slipcast-Instalador.exe".into(),
            service: None,
            on_failure: OnFailure::Nothing,
            failures: 0,
            registry: BTreeMap::new(),
            rules: Vec::new(),
            firewall_off: false,
            shortcuts: BTreeMap::new(),
            desktop_guarded: false,
            at_boot: Vec::new(),
            held: None,
            cloud_forgotten: false,
            now_ms: 1_798_060_000_000,
        };
        Self {
            paths,
            state: RefCell::new(state),
            trap: Cell::new(Trap::None),
            host_goes_first: Cell::new(true),
            late_restart: Cell::new(None),
            rescue_waits: Cell::new(false),
            operations: Cell::new(0),
            locked: Rc::default(),
            serving: Cell::new(false),
        }
    }
}

/// Qué pasó al arrancar Windows el servicio.
enum Launch {
    Running,
    Fell,
    /// No hay nada que arrancar, y Windows no insiste.
    Missing,
}

impl Fake {
    /// Cuántas operaciones se han pedido desde la última trampa.
    pub fn operations(&self) -> usize {
        self.operations.get()
    }

    pub fn set_trap(&self, trap: Trap) {
        self.trap.set(trap);
        self.operations.set(0);
    }

    /// Vuelve la luz para quedarse.
    pub fn reboot(&self) {
        self.set_trap(Trap::None);
        self.boot();
    }

    /// Arranca Windows: los procesos ya no están, se borra lo encargado y arranca el servicio. Con una trampa
    /// puesta, la luz puede volver a irse durante todo esto.
    pub fn boot(&self) {
        self.locked.set(false);
        self.rescue_waits.set(false);
        {
            let mut s = self.state.borrow_mut();
            s.processes.clear();
            s.failures = 0;
            s.now_ms += 60_000;
            s.service.iter_mut().for_each(|service| service.running = false);
            for dir in std::mem::take(&mut s.at_boot) {
                s.files.retain(|file, _| !is_inside(&dir, file));
                s.dirs.remove(&dir);
            }
        }
        if let Launch::Fell = self.launch() {
            self.react();
        }
        self.settle_in();
    }

    /// El servicio se cae de golpe, y Windows hace lo que se le haya dicho hasta que uno arranque.
    pub fn crash(&self) {
        assert!(self.running_version().is_some(), "ya estaba caído");
        self.fall();
        self.react();
    }

    /// Quien trabajaba ya terminó. Si Windows había arrancado el rescate, ahora le toca a él.
    pub fn let_the_rescue_work(&self) {
        if self.rescue_waits.take() {
            self.serving.set(true);
            let _ = change::rescue(self);
            self.serving.set(false);
            self.fall();
            self.react();
        }
    }

    fn restart_late(&self) {
        let service = self.state.borrow().service.clone().filter(|service| !service.running);
        let Some((exe, argument)) = service.map(|service| split(&service.command)) else { return };
        let mut s = self.state.borrow_mut();
        let falls_again = s.files.get(&exe).is_none_or(|content| content.ends_with(BROKEN));
        if s.failures == 0 || falls_again {
            return;
        }
        self.rescue_waits.set(argument == RESCUE_ARG);
        s.service.iter_mut().for_each(|service| service.running = true);
    }

    /// Lo que hace el servicio cuando lleva un momento en marcha: recoger, volver atrás si toca y devolver la
    /// bandeja a cada sesión.
    pub fn settle_in(&self) {
        if self.is_dark() || self.running_version().is_none() {
            return;
        }
        let version = self.version();
        self.serving.set(true);
        let tidied = change::tidy(self, &version);
        self.serving.set(false);
        let Ok(mut remembered) = tidied else { return };
        if remembered.change.as_ref().is_some_and(|change| change.failed) {
            self.call_previous();
            if self.version() != version {
                self.settle_in();
            }
            return;
        }
        let app = self.paths.app();
        let sessions = std::mem::take(&mut remembered.reopen);
        if !sessions.is_empty() {
            self.serving.set(true);
            let _ = self.remember(&remembered);
            self.serving.set(false);
            let trays = sessions.into_iter().map(|session| (session, app.clone()));
            self.state.borrow_mut().processes.extend(trays);
        }
    }

    /// La versión que estaba a prueba cumplió el plazo.
    pub fn settle(&self) -> Result<state::State, Failure> {
        self.serving.set(true);
        let settled = change::settle(self, &self.version());
        self.serving.set(false);
        settled
    }

    /// Pasa el tiempo sin que ocurra nada. A los diez minutos, Windows olvida las caídas.
    pub fn wait_minutes(&self, minutes: u64) {
        let mut s = self.state.borrow_mut();
        s.now_ms += minutes * 60_000;
        if minutes >= 10 {
            s.failures = 0;
        }
    }

    /// Lo que ejecuta ahora mismo el servicio, si está en marcha.
    pub fn running_version(&self) -> Option<Vec<u8>> {
        let state = self.state.borrow();
        let service = state.service.as_ref().filter(|service| service.running)?;
        state.files.get(&split(&service.command).0).cloned()
    }

    /// El número de la versión que está en marcha.
    fn version(&self) -> String {
        version_of(&self.running_version().unwrap_or_default())
    }

    /// Se fue la luz: desde aquí ya no pasa nada.
    fn is_dark(&self) -> bool {
        matches!(self.trap.get(), Trap::PowerOff(n) | Trap::ShutDown(_, n) if self.operations.get() > n)
    }

    /// Ya falló lo que se le pidió. Quien está deshaciendo no puede dejarlo todo como debería.
    fn is_sprung(&self) -> bool {
        matches!(self.trap.get(), Trap::Before(n) | Trap::After(n) if self.operations.get() > n)
    }

    /// Falla, como el administrador de servicios, si Windows se está apagando.
    fn accepts_services(&self) -> io::Result<()> {
        match self.trap.get() {
            Trap::ShutDown(n, _) if self.operations.get() > n => {
                Err(io::Error::from_raw_os_error(ERROR_SHUTDOWN_IN_PROGRESS.0 as i32))
            }
            _ => Ok(()),
        }
    }

    /// Windows arranca lo que tenga apuntado.
    fn launch(&self) -> Launch {
        let Some(service) = self.state.borrow().service.clone() else { return Launch::Missing };
        let (exe, argument) = split(&service.command);
        let Some(content) = self.state.borrow().files.get(&exe).cloned() else { return Launch::Missing };
        self.state.borrow_mut().service.iter_mut().for_each(|service| service.running = true);
        if argument == RESCUE_ARG {
            self.serving.set(true);
            // Salga como salga termina con un fallo.
            let _ = change::rescue(self);
            self.serving.set(false);
            self.fall();
            return Launch::Fell;
        }
        self.serve(&content);
        if content.ends_with(BROKEN) {
            self.fall();
            return Launch::Fell;
        }
        Launch::Running
    }

    /// Lo primero que hace el servicio al arrancar.
    fn serve(&self, content: &[u8]) {
        if !self.is_dark() {
            let mut s = self.state.borrow_mut();
            assert_eq!(s.dirs.get(&self.paths.data), Some(&Access::Data), "datos sin proteger");
            s.files.entry(self.paths.data.join("identidad")).or_insert_with(|| b"clave nueva".into());
        }
        let now_ms = self.state.borrow().now_ms;
        self.serving.set(true);
        change::started(self, &version_of(content), now_ms);
        self.serving.set(false);
    }

    fn fall(&self) {
        if self.is_dark() {
            return;
        }
        let mut s = self.state.borrow_mut();
        s.service.iter_mut().for_each(|service| service.running = false);
        s.failures += 1;
        s.now_ms += 5_000;
    }

    /// El servicio se acaba de caer.
    fn react(&self) {
        for _ in 0..10 {
            let (what, failures) = (self.state.borrow().on_failure, self.state.borrow().failures);
            let launched = match what {
                _ if self.is_dark() || self.running_version().is_some() => return,
                OnFailure::Nothing => return,
                OnFailure::GoBack if failures >= 3 => {
                    self.call_previous();
                    // Windows ya hizo lo suyo: sin otra caída no vuelve a hacer nada.
                    if self.state.borrow().failures == failures {
                        return;
                    }
                    continue;
                }
                OnFailure::Restart | OnFailure::GoBack => self.launch(),
            };
            if !matches!(launched, Launch::Fell) {
                return;
            }
        }
    }

    /// Alguien ejecuta `volver` con la versión anterior.
    fn call_previous(&self) {
        let host = self.paths.previous_host();
        let Some(content) = self.state.borrow().files.get(&host).cloned() else { return };
        assert!(!content.ends_with(BROKEN), "quien vuelve atrás tampoco funciona");
        let (now_ms, before) = (self.state.borrow().now_ms, self.state.borrow().installer.clone());
        self.state.borrow_mut().installer = host;
        let _ = change::go_back(self, &version_of(&content), now_ms, &mut |_| {});
        self.state.borrow_mut().installer = before;
    }

    /// Lo mismo, pero solo se puede hacer con el turno: otra instalación a la vez lo estropearía.
    fn exclusive<T>(&self, name: &str, run: impl FnOnce(&mut State) -> io::Result<T>) -> io::Result<T> {
        assert!(self.locked.get() || self.is_dark(), "{name} sin haber cogido el turno");
        self.operation(name, run)
    }

    fn operation<T>(&self, name: &str, run: impl FnOnce(&mut State) -> io::Result<T>) -> io::Result<T> {
        let number = self.operations.replace(self.operations.get() + 1);
        // Al deshacer tras ese mismo fallo no se repite: dos a la vez cerrarían la prueba sin decir cuál fue.
        assert!(number < ENDLESS || std::thread::panicking(), "no termina nunca: vuelve a pedir {name}");
        if self.late_restart.get() == Some(number) {
            self.restart_late();
        }
        match self.trap.get() {
            Trap::Before(n) if n == number => Err(failure(format!("falla {name}"))),
            Trap::After(n) if n == number => {
                run(&mut self.state.borrow_mut())?;
                Err(failure(format!("falla {name} después de hacerlo")))
            }
            Trap::PowerOff(n) | Trap::ShutDown(_, n) if number >= n => {
                Err(failure(format!("sin luz en {name}")))
            }
            Trap::ShutDown(n, _) if number == n => {
                self.state.borrow_mut().service.iter_mut().for_each(|service| service.running = false);
                run(&mut self.state.borrow_mut())
            }
            _ => run(&mut self.state.borrow_mut()),
        }
    }

    /// Un archivo se escribe en dos veces, para que la luz se pueda ir a la mitad.
    fn write(&self, name: &str, path: &Path, content: Vec<u8>) -> io::Result<()> {
        self.operation(&format!("{name}, a medias"), |s| {
            s.files.insert(path.into(), content[..content.len() / 2].into());
            Ok(())
        })?;
        self.operation(name, |s| {
            s.files.insert(path.into(), content);
            Ok(())
        })
    }
}

/// `host 0.5.0 …` es la 0.5.0.
fn version_of(content: &[u8]) -> String {
    String::from_utf8_lossy(content).split(' ').nth(1).unwrap_or_default().to_owned()
}

/// El programa y su argumento.
fn split(command: &str) -> (PathBuf, &'static str) {
    let path = command.strip_prefix('"').and_then(|rest| rest.split_once('"'));
    let (exe, argument) = path.expect("la ruta del servicio va entre comillas");
    let known = [SERVICE_ARG, RESCUE_ARG].into_iter().find(|known| *known == argument.trim());
    (exe.into(), known.expect("argumento desconocido"))
}

impl State {
    /// Lo que se está ejecutando desde esa carpeta, sin contar a quien trabaja.
    fn running_from(&self, dir: &Path) -> Option<PathBuf> {
        let service = self.service.as_ref().filter(|s| s.running).map(|s| split(&s.command).0);
        let processes = self.processes.iter().map(|(_, exe)| exe);
        processes.chain(&service).find(|exe| is_inside(dir, exe)).cloned()
    }
}

impl System for Fake {
    fn paths(&self) -> &Paths {
        &self.paths
    }

    fn elevated(&self) -> bool {
        self.state.borrow().elevated
    }

    fn lock(&self) -> io::Result<Option<Box<dyn Any>>> {
        struct Guard(Rc<Cell<bool>>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        self.operation("lock", |_| {
            let free = !self.locked.replace(true);
            Ok(free.then(|| Box::new(Guard(self.locked.clone())) as Box<dyn Any>))
        })
    }

    fn free_space(&self) -> io::Result<u64> {
        self.operation("free_space", |s| Ok(s.free_space))
    }

    fn exists(&self, path: &Path) -> bool {
        let state = self.state.borrow();
        state.dirs.contains_key(path)
            || state.files.keys().any(|file| file == path || is_inside(path, file))
            || state.shortcuts.contains_key(path)
    }

    fn is_empty(&self, dir: &Path) -> bool {
        !self.state.borrow().files.keys().any(|file| is_inside(dir, file))
    }

    fn size(&self, path: &Path) -> Option<u64> {
        let state = self.state.borrow();
        let files = state.files.iter().filter(|(file, _)| *file == path || is_inside(path, file));
        self.exists(path).then(|| files.map(|(_, content)| content.len() as u64).sum())
    }

    fn create_program_dir(&self, dir: &Path) -> io::Result<()> {
        self.exclusive("create_program_dir", |s| match s.dirs.insert(dir.into(), Access::Program) {
            Some(_) => panic!("la carpeta ya existía: {}", dir.display()),
            None => Ok(()),
        })
    }

    fn write_file(&self, path: &Path, source: &mut dyn io::Read) -> io::Result<()> {
        let access = path.parent().and_then(|dir| self.state.borrow().dirs.get(dir).copied());
        assert_eq!(access, Some(Access::Program), "escribe en una carpeta sin proteger");
        let mut content = Vec::new();
        source.read_to_end(&mut content)?;
        self.write("write_file", path, content)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.exclusive("rename", |s| {
            if let Some(exe) = s.running_from(from) {
                return Err(failure(format!("en uso: {}", exe.display())));
            }
            if s.dirs.contains_key(to) {
                return Err(failure(format!("ya existe {}", to.display())));
            }
            let serving = s.service.as_ref().is_some_and(|s| s.running && split(&s.command).1 == SERVICE_ARG);
            assert!(
                from != self.paths.previous() || !serving || s.on_failure != OnFailure::GoBack,
                "Windows cuenta con ella por si el servicio se cae"
            );
            let access =
                s.dirs.remove(from).ok_or_else(|| failure(format!("no existe {}", from.display())))?;
            s.dirs.insert(to.into(), access);
            let moved = |path: &Path| to.join(path.strip_prefix(from).unwrap());
            if is_inside(from, &s.installer) {
                s.installer = moved(&s.installer);
            }
            s.files = std::mem::take(&mut s.files)
                .into_iter()
                .map(|(path, content)| (if is_inside(from, &path) { moved(&path) } else { path }, content))
                .collect();
            Ok(())
        })
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        let is_version = path.parent() == self.paths.program.parent();
        assert!(!is_version || self.locked.get() || self.is_dark(), "remove sin haber cogido el turno");
        assert_ne!(
            path, self.paths.program,
            "la luz se puede ir a la mitad: antes hay que cambiarle el nombre"
        );
        assert_ne!(path, self.paths.previous(), "a medio borrar parecería una versión entera");
        let host_first = self.host_goes_first.get();
        self.operation("remove, a medias", |s| {
            if let Some(exe) = s.running_from(path) {
                assert!(self.rescue_waits.get(), "borra lo que se está ejecutando: {}", exe.display());
                return Err(failure("en uso: el rescate"));
            }
            let kept = [Some(s.installer.clone()), s.held.clone()];
            s.files.retain(|file, _| {
                let goes = is_inside(path, file) && file.ends_with(HOST_EXE) == host_first;
                !goes || kept.iter().flatten().any(|kept| kept == file)
            });
            Ok(())
        })?;
        self.operation("remove", |s| {
            let kept = [Some(s.installer.clone()), s.held.clone()];
            let inside = |file: &Path| file == path || is_inside(path, file);
            s.files.retain(|file, _| !inside(file) || kept.iter().flatten().any(|kept| kept == file));
            if let Some(file) = s.files.keys().find(|file| inside(file)) {
                return Err(failure(format!("en uso: {}", file.display())));
            }
            s.dirs.remove(path);
            Ok(())
        })
    }

    fn remove_at_boot(&self, dir: &Path) -> io::Result<()> {
        self.exclusive("remove_at_boot", |s| {
            assert_eq!(dir, self.paths.doomed(), "para entonces podría ser otra cosa");
            s.at_boot.push(dir.into());
            Ok(())
        })
    }

    fn prepare_data_dir(&self) -> io::Result<()> {
        self.operation("prepare_data_dir", |s| {
            let dir = &self.paths.data;
            if s.dirs.get(dir) == Some(&Access::Anyone) {
                s.files.retain(|file, _| !is_inside(dir, file));
            }
            s.dirs.insert(dir.clone(), Access::Data);
            Ok(())
        })
    }

    fn put_helper(&self, host: &Path) -> io::Result<()> {
        assert!(self.locked.get() || self.is_dark(), "put_helper sin haber cogido el turno");
        let (installer, access, content) = {
            let s = self.state.borrow();
            (s.installer.clone(), s.dirs.get(&self.paths.data).copied(), s.files.get(host).cloned())
        };
        assert_eq!(access, Some(Access::Data), "escribe en una carpeta abierta");
        if installer == self.paths.helper() {
            return Ok(());
        }
        let content = content.ok_or_else(|| failure(format!("falta {}", host.display())))?;
        self.write("put_helper", &self.paths.helper(), content)
    }

    fn recall(&self) -> state::State {
        self.state.borrow().files.get(&self.paths.state()).map(|b| state::State::parse(b)).unwrap_or_default()
    }

    fn remember(&self, state: &state::State) -> io::Result<()> {
        let content = serde_json::to_vec(state)?;
        self.operation("remember", |s| {
            let running =
                s.service.as_ref().is_some_and(|service| service.running) && !self.rescue_waits.get();
            assert!(self.serving.get() || !running, "eso lo lleva el servicio, que está en marcha");
            assert_eq!(s.dirs.get(&self.paths.data), Some(&Access::Data), "escribe en una carpeta abierta");
            s.files.insert(self.paths.state(), content);
            Ok(())
        })
    }

    fn close_processes(&self, dir: &Path) -> io::Result<Vec<u32>> {
        self.exclusive("close_processes", |s| {
            // El rescate no está en esa carpeta, tanto si espera como si es quien la cierra.
            let rescuing = self.rescue_waits.get() || self.serving.get();
            let service = s.service.as_ref().is_some_and(|service| service.running) && !rescuing;
            assert!(
                !service || self.is_sprung(),
                "cerraría el servicio sin detenerlo y Windows lo volvería a arrancar"
            );
            s.service.iter_mut().for_each(|found| found.running &= !service);
            let (closed, open): (Vec<_>, Vec<_>) =
                std::mem::take(&mut s.processes).into_iter().partition(|(_, exe)| is_inside(dir, exe));
            s.processes = open;
            Ok(closed.into_iter().filter(|(_, exe)| *exe == self.paths.app()).map(|(id, _)| id).collect())
        })
    }

    fn service(&self) -> io::Result<Option<Service>> {
        self.operation("service", |s| Ok(s.service.clone()))
    }

    fn put_service(&self, command: &str) -> io::Result<()> {
        self.exclusive("put_service", |s| {
            let (exe, _) = split(command);
            assert!(s.files.contains_key(&exe), "si se fuera la luz, no habría qué arrancar: {command}");
            let running = s.service.as_ref().is_some_and(|service| service.running);
            s.service = Some(Service { command: command.into(), running });
            Ok(())
        })
    }

    fn on_failure(&self, what: OnFailure) -> io::Result<()> {
        self.operation("on_failure", |s| {
            if s.service.is_none() {
                return Err(failure("no hay servicio"));
            }
            let back = s.files.contains_key(&self.paths.previous_host());
            assert!(what != OnFailure::GoBack || back, "nadie podría volver atrás");
            s.on_failure = what;
            Ok(())
        })
    }

    fn start_service(&self) -> io::Result<()> {
        let content = self.exclusive("start_service", |s| {
            self.accepts_services()?;
            let service = s.service.as_mut().ok_or_else(|| failure("no hay servicio"))?;
            let (exe, argument) = split(&service.command);
            let content = s.files.get(&exe).cloned().ok_or_else(|| failure("falta el ejecutable"))?;
            if std::mem::replace(&mut service.running, true) {
                return Ok(None);
            }
            // El rescate espera a que quien lo arrancó suelte el turno.
            self.rescue_waits.set(argument == RESCUE_ARG);
            Ok((argument != RESCUE_ARG).then_some(content))
        })?;
        // Lo que ya estaba en marcha se queda como estaba, y el rescate no tiene nada que demostrar.
        let Some(content) = content else { return Ok(()) };
        self.serve(&content);
        self.exclusive("start_service, un momento después", |s| {
            self.accepts_services()?;
            if content.ends_with(BROKEN) {
                s.service.iter_mut().for_each(|service| service.running = false);
                s.failures += 1;
                return Err(failure("el servicio se detuvo al arrancar"));
            }
            Ok(())
        })
    }

    fn await_life(&self, _change: &Change, _limit: Duration) -> io::Result<()> {
        self.exclusive("await_life", |s| {
            self.accepts_services()?;
            let service = s.service.as_ref().filter(|service| service.running);
            let service = service.ok_or_else(|| failure("el servicio se detuvo"))?;
            let content = &s.files[&split(&service.command).0];
            if content.ends_with(SILENT) {
                return Err(failure("perdió la identidad de este PC"));
            }
            Ok(())
        })
    }

    fn stop_service(&self) -> io::Result<()> {
        self.exclusive("stop_service", |s| {
            s.on_failure = OnFailure::Nothing;
            s.service.iter_mut().for_each(|service| service.running = false);
            self.rescue_waits.set(false);
            Ok(())
        })
    }

    fn delete_service(&self) -> io::Result<()> {
        self.exclusive("delete_service", |s| {
            assert!(!s.service.as_ref().is_some_and(|s| s.running), "borra el servicio en marcha");
            s.service = None;
            Ok(())
        })
    }

    fn forget_cloud(&self, host: &Path) {
        let _ = self.exclusive("forget_cloud", |s| {
            assert!(s.files.contains_key(host), "falta quien lo pide");
            assert!(s.dirs.contains_key(&self.paths.data), "sin los datos no se sabe quién es este PC");
            assert!(!s.service.as_ref().is_some_and(|s| s.running), "el servicio volvería a presentarse");
            s.cloud_forgotten = true;
            Ok(())
        });
    }

    fn read_value(&self, value: Value) -> io::Result<Option<Data>> {
        let id = (value.key.to_owned(), value.name.to_owned());
        self.operation("read_value", |s| Ok(s.registry.get(&id).cloned()))
    }

    fn write_value(&self, value: Value, data: Option<&Data>) -> io::Result<()> {
        let id = (value.key.to_owned(), value.name.to_owned());
        self.operation("write_value", |s| {
            match data {
                Some(data) => s.registry.insert(id, data.clone()),
                None => s.registry.remove(&id),
            };
            Ok(())
        })
    }

    fn remove_key(&self, key: &str) -> io::Result<()> {
        self.operation("remove_key", |s| {
            let inside = format!(r"{key}\");
            s.registry.retain(|(k, _), _| k != key && !k.starts_with(&inside));
            Ok(())
        })
    }

    fn firewall_rules(&self) -> io::Result<Option<Vec<Rule>>> {
        self.operation("firewall_rules", |s| Ok((!s.firewall_off).then(|| s.rules.clone())))
    }

    fn add_firewall_rule(&self, rule: &Rule) -> io::Result<()> {
        self.operation("add_firewall_rule", |s| {
            assert!(!s.firewall_off);
            s.rules.push(rule.clone());
            Ok(())
        })
    }

    fn remove_firewall_rules(&self, which: &dyn Fn(&Rule) -> bool) -> io::Result<()> {
        self.operation("remove_firewall_rules", |s| {
            s.rules.retain(|rule| !which(rule));
            Ok(())
        })
    }

    fn put_shortcut(&self, at: &Path) -> io::Result<()> {
        self.operation("put_shortcut", |s| {
            if s.desktop_guarded && at == self.paths.desktop {
                return Err(failure("acceso denegado"));
            }
            let activator = s.registry.contains_key(&(ACTIVATOR.key.into(), ACTIVATOR.name.into()));
            s.shortcuts.insert(at.into(), activator);
            Ok(())
        })
    }

    fn remove_shortcut(&self, at: &Path) -> io::Result<()> {
        self.operation("remove_shortcut", |s| {
            if s.desktop_guarded && at == self.paths.desktop {
                return Err(failure("acceso denegado"));
            }
            s.shortcuts.remove(at);
            Ok(())
        })
    }
}
