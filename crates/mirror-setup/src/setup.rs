//! La secuencia de instalar y desinstalar, con vuelta atrás. La de cambiar de versión sin nadie delante está
//! en [`change`].
//!
//! Al actualizar, la versión nueva se copia entera antes de tocar la anterior, y la anterior no se borra hasta
//! que la nueva funciona. Cada cambio anota antes cómo deshacerlo. Si se va la luz a la mitad no hay quien
//! deshaga nada: mientras dura el cambio, lo que Windows tiene apuntado para arrancar es el rescate.

use crate::names::*;
use crate::package::Package;
use crate::state::{How, State};
use crate::system::{Data, OnFailure, Rule, System, Value};
use crate::version::is_newer;
use mirror_proto::language::{both, Both};
use mirror_proto::{say, Language};
use std::any::Any;
use std::cell::RefCell;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub mod change;
#[cfg(test)]
mod tests;

/// Quién puede enviar Ctrl+Alt+Supr: el bit 1 son los servicios; el 2, las apps de accesibilidad.
const SAS: Value = Value {
    key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
    name: "SoftwareSASGeneration",
};
const SAS_SERVICES: u32 = 1;

const NAME: Value = entry("DisplayName");
/// Se escribe lo último: mientras diga otra cosa, nadie ha comprobado todavía que la versión puesta funciona.
const VERSION: Value = entry("DisplayVersion");
const SIZE_KB: Value = entry("EstimatedSize");

/// Para no llenar el disco del todo.
const SPARE_BYTES: u64 = 32 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Copying,
    Closing,
    Replacing,
    Configuring,
    Starting,
    Removing,
}

impl Step {
    pub fn text(self) -> &'static str {
        let (es, en) = match self {
            Self::Copying => ("Copiando archivos", "Copying files"),
            Self::Closing => ("Cerrando Slipcast", "Closing Slipcast"),
            Self::Replacing => ("Poniendo la versión nueva", "Putting the new version in place"),
            Self::Configuring => ("Preparando Windows", "Getting Windows ready"),
            Self::Starting => ("Poniendo Slipcast en marcha", "Starting Slipcast"),
            Self::Removing => ("Quitando Slipcast de Windows", "Removing Slipcast from Windows"),
        };
        Language::current().pick(es, en)
    }
}

/// Lo mismo en español y en inglés. Van juntos hasta el final porque quien cambia la versión sin nadie delante no sabe
/// en qué idioma se leerá lo que anota.
pub(crate) type Said = (&'static str, &'static str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub step: Step,
    pub percent: u8,
}

pub type Report<'a> = &'a mut dyn FnMut(Progress);

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    NeedsAdmin,
    Busy,
    /// La que ya tiene este PC.
    Newer(String),
    /// Los MB que faltan en el disco de Windows.
    NoSpace(u64),
    FolderTaken(PathBuf),
    Incomplete(PathBuf),
    /// `what`: qué no se pudo, sin el punto final.
    Windows {
        what: Both,
        source: io::Error,
    },
}

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.text(Language::current()))
    }
}

impl SetupError {
    fn text(&self, language: Language) -> String {
        match self {
            Self::NeedsAdmin => {
                say!(language, "Hace falta permiso de administrador.", "Administrator permission is needed.")
            }
            Self::Busy => say!(
                language,
                "Ya hay otra instalación de Slipcast en marcha.",
                "Another Slipcast installation is already running."
            ),
            Self::Newer(installed) => say!(
                language,
                "Este PC ya tiene Slipcast {installed}, más nueva que la de este instalador.",
                "This PC already has Slipcast {installed}, which is newer than the one in this installer."
            ),
            Self::NoSpace(missing) => say!(
                language,
                "Faltan {missing} MB libres en el disco de Windows.",
                "The Windows drive needs {missing} MB more of free space."
            ),
            Self::FolderTaken(folder) => say!(
                language,
                "Otro programa usa ya la carpeta {}.",
                "Another program already uses the folder {}.",
                folder.display()
            ),
            Self::Incomplete(file) => say!(
                language,
                "Falta {}. Usa el instalador de Slipcast.",
                "{} is missing. Use the Slipcast installer.",
                file.display()
            ),
            Self::Windows { what, .. } => format!("{}.", what.text(language)),
        }
    }

    /// Qué falló y la causa que dio Windows, para quien lo guarde y se lea después.
    fn account(&self) -> Both {
        let cause = std::error::Error::source(self);
        let es = cause.map(|cause| format!(" ({cause})")).unwrap_or_default();
        let en = cause.map(|cause| format!(" ({cause:+})")).unwrap_or_default();
        both(self.text(Language::Es) + &es, self.text(Language::En) + &en)
    }
}

pub(crate) trait During<T> {
    fn during(self, what: Said) -> Result<T, SetupError>;
}

impl<T> During<T> for io::Result<T> {
    fn during(self, (es, en): Said) -> Result<T, SetupError> {
        self.map_err(|source| SetupError::Windows { what: both(es, en), source })
    }
}

/// Cómo quedó el PC tras un fallo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Aftermath {
    /// No había nada instalado y sigue sin haberlo.
    Untouched,
    /// Lo que había sigue funcionando.
    Kept,
    /// Esto no se pudo deshacer.
    Damaged(Vec<&'static str>),
}

#[derive(Debug)]
pub struct Failure {
    pub error: SetupError,
    pub aftermath: Aftermath,
}

impl Failure {
    /// La causa que dio Windows, para quien tenga que ayudar. Si es nuestra, en el idioma de este proceso.
    pub fn detail(&self) -> Option<String> {
        let cause = std::error::Error::source(&self.error)?;
        Some(Language::current().pick(format!("{cause}"), format!("{cause:+}")))
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(&self.error)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} ", self.error)?;
        match &self.aftermath {
            Aftermath::Untouched => write!(f, "No se cambió nada."),
            Aftermath::Kept => write!(f, "Lo que había sigue funcionando."),
            Aftermath::Damaged(what) => {
                write!(f, "Quedó sin hacer: {}. Vuelve a intentarlo.", what.join(", "))
            }
        }
    }
}

type UndoStep<'a> = Box<dyn FnOnce(&dyn System) -> io::Result<()> + 'a>;

/// Cómo deshacer lo hecho hasta ahora. Se deshace solo si nadie lo da por bueno, también ante un pánico.
struct Undo<'a> {
    sys: &'a dyn System,
    steps: Vec<(&'static str, UndoStep<'a>)>,
    /// Por qué se deshace, para quien lo anote.
    why: Rc<RefCell<Both>>,
}

impl<'a> Undo<'a> {
    /// Se llama antes del cambio, que puede quedar hecho aunque Windows diga que falló.
    fn push(&mut self, what: &'static str, step: impl FnOnce(&dyn System) -> io::Result<()> + 'a) {
        self.steps.push((what, Box::new(step)));
    }

    /// Sigue aunque una parte falle: cuanto más se recupere, mejor. Devuelve lo que no se pudo.
    fn roll_back(&mut self) -> Vec<&'static str> {
        let mut failed = Vec::new();
        while let Some((what, step)) = self.steps.pop() {
            if let Err(error) = step(self.sys) {
                log::error!("al deshacer, no se pudo {what}: {error}");
                failed.push(what);
            }
        }
        failed
    }
}

impl Drop for Undo<'_> {
    fn drop(&mut self) {
        self.roll_back();
    }
}

/// Mientras viva, nadie más puede instalar ni quitar Slipcast.
type Turn = Option<Box<dyn Any>>;

/// Hace el trabajo sin otra instalación a la vez y, si falla, lo deshace. Si sale bien devuelve el
/// turno, para lo que quede por hacer.
fn attempt<'a>(
    sys: &'a dyn System,
    work: impl FnOnce(&mut Undo<'a>) -> Result<(), SetupError>,
) -> Result<Turn, Failure> {
    // Antes que `undo`, para que un pánico deshaga lo hecho sin haber soltado el turno.
    let mut turn: Turn = None;
    let why = Rc::new(RefCell::new(both("se cerró de golpe", "it closed unexpectedly")));
    let mut undo = Undo { sys, steps: Vec::new(), why: why.clone() };
    let run = || {
        if !sys.elevated() {
            return Err(SetupError::NeedsAdmin);
        }
        turn = sys.lock().during(("No se pudo empezar la instalación", "The installation couldn't start"))?;
        match turn {
            Some(_) => work(&mut undo),
            None => Err(SetupError::Busy),
        }
    };
    let Err(error) = run() else {
        undo.steps.clear();
        return Ok(turn);
    };
    *why.borrow_mut() = error.account();
    let damaged = undo.roll_back();
    let aftermath = if !damaged.is_empty() {
        Aftermath::Damaged(damaged)
    } else if sys.exists(&sys.paths().host()) {
        Aftermath::Kept
    } else {
        Aftermath::Untouched
    };
    Err(Failure { error, aftermath })
}

/// Instala Slipcast o lo actualiza; sobre la misma versión, la repara. La persona está delante, así que la
/// anterior no se guarda.
pub fn install(sys: &dyn System, package: &Package, report: Report) -> Result<(), Failure> {
    let _turn = attempt(sys, |undo| {
        put(sys, undo, package, report, |state, _| (state.change, state.outcome) = (None, None))?;
        start(sys, undo, report)?;
        protect(sys).during((
            "No se pudo terminar de registrar el servicio de Slipcast",
            "The Slipcast service couldn't be fully registered",
        ))?;
        sign(sys, undo, package.version(), Some(package.build()))
    })?;
    // Lo que no se pueda borrar ahora lo borrará el servicio, o la próxima instalación.
    let _ = clear(sys, false);
    report(Progress { step: Step::Starting, percent: 100 });
    Ok(())
}

/// Lo que no se pudo borrar al desinstalar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Leftovers {
    /// Casi siempre, el propio desinstalador. Windows lo borrará la próxima vez que arranque.
    pub at_boot: bool,
    /// Carpetas que retiene otro programa y que tiene que borrar la persona.
    pub stuck: Vec<PathBuf>,
}

/// Quita Slipcast de Windows. Con `keep_data`, los dispositivos unidos se quedan para otra vez.
pub fn uninstall(sys: &dyn System, keep_data: bool, report: Report) -> Result<Leftovers, Failure> {
    let paths = sys.paths();
    let _turn = attempt(sys, |undo| {
        recover(sys)?;
        shut_down(sys, undo, report, 5)?;
        report(Progress { step: Step::Removing, percent: 40 });
        unregister(sys, undo)?;
        // Al final: si se fuera la luz antes, el desinstalador tiene que seguir donde Windows lo busca.
        if sys.exists(&paths.program) {
            sys.remove(&paths.doomed()).during(folder_in_use())?;
            shift(sys, undo, &paths.program, &paths.doomed(), "recuperar Slipcast").during(folder_in_use())?;
        }
        Ok(())
    })?;
    report(Progress { step: Step::Removing, percent: 70 });
    let mut leftovers = Leftovers::default();
    if keep_data {
        for spare in [paths.updates(), paths.kept_data()] {
            let _ = sys.remove(&spare);
        }
    } else {
        let host = paths.doomed().join(HOST_EXE);
        if sys.exists(&host) && sys.exists(&paths.data) {
            sys.forget_cloud(&host);
        }
        // Esta no se le encarga a Windows: al arrancar podría ser ya la de otra instalación.
        if sys.remove(&paths.data).is_err() {
            leftovers.stuck.push(paths.data.clone());
        }
    }
    if sys.remove(&paths.doomed()).is_err() {
        match sys.remove_at_boot(&paths.doomed()) {
            Ok(()) => leftovers.at_boot = true,
            Err(_) => leftovers.stuck.push(paths.doomed()),
        }
    }
    report(Progress { step: Step::Removing, percent: 100 });
    Ok(leftovers)
}

/// Deja en su sitio los archivos del paquete y todo lo que lleva Windows, con el servicio detenido. `note`
/// cambia lo que se recuerda; recibe las sesiones donde estaba abierta la app.
fn put(
    sys: &dyn System,
    undo: &mut Undo,
    package: &Package,
    report: Report,
    note: impl FnOnce(&mut State, Vec<u32>),
) -> Result<(), SetupError> {
    let paths = sys.paths();
    check(sys, package)?;
    recover(sys)?;
    copy(sys, undo, package, report)?;
    let trays = shut_down(sys, undo, report, 56)?;
    if sys.exists(&paths.program) {
        sys.prepare_data_dir().during(data_not_protected())?;
        let before = sys.recall();
        let mut state = before.clone();
        note(&mut state, trays);
        if state != before {
            sys.remember(&state).during((
                "No se pudo anotar el cambio de versión",
                "The version change couldn't be recorded",
            ))?;
        }
        stand_by(sys, undo, &paths.staging().join(HOST_EXE))?;
        // Al deshacer, qué pasó queda anotado antes de que la versión de antes pueda volver a arrancar.
        let why = undo.why.clone();
        undo.push("anotar lo que pasó", move |s| {
            let mut state = s.recall();
            let Some(change) = &state.change else { return Ok(()) };
            let how = if change.trial { How::Undone } else { How::NotStarted };
            state.give_up(how, &why.borrow());
            s.remember(&state)
        });
        shift(sys, undo, &paths.program, &paths.previous(), "recuperar la versión anterior")
            .during(folder_in_use())?;
    }
    report(Progress { step: Step::Replacing, percent: 64 });
    shift(sys, undo, &paths.staging(), &paths.program, "apartar la versión nueva").during((
        "No se pudo poner la versión nueva en su sitio",
        "The new version couldn't be put in place",
    ))?;
    configure(sys, undo, report)
}

fn folder_in_use() -> Said {
    (
        "Algo está usando la carpeta de Slipcast. Cierra las ventanas que la tengan abierta",
        "Something is using the Slipcast folder. Close any windows that have it open",
    )
}

fn data_not_protected() -> Said {
    ("No se pudo proteger la carpeta de datos", "The data folder couldn't be protected")
}

fn check(sys: &dyn System, package: &Package) -> Result<(), SetupError> {
    let paths = sys.paths();
    let installed = read(sys, VERSION)?;
    let ours = installed.is_some() || sys.exists(&paths.host()) || sys.exists(&paths.uninstaller());
    if let Some(Data::Text(installed)) = installed {
        if is_newer(&installed, package.version()) {
            return Err(SetupError::Newer(installed));
        }
    }
    if sys.exists(&paths.program) && !ours && !sys.is_empty(&paths.program) {
        return Err(SetupError::FolderTaken(paths.program.clone()));
    }
    let missing = (package.size() + SPARE_BYTES).saturating_sub(
        sys.free_space()
            .during(("No se pudo consultar el espacio libre", "The free space couldn't be checked"))?,
    );
    if missing > 0 {
        return Err(SetupError::NoSpace(missing.div_ceil(1 << 20)));
    }
    Ok(())
}

/// Recoge lo que dejó a medias otro cambio. Después, en la carpeta de programa está la última versión que
/// funcionaba, y al lado no hay nada.
fn recover(sys: &dyn System) -> Result<(), SetupError> {
    let what = (
        "No se pudieron recoger los restos de otra instalación",
        "What another installation left behind couldn't be cleaned up",
    );
    let paths = sys.paths();
    let service = sys.service().during(what)?;
    // También si el rescate está en marcha: espera el turno, o a que algo suelte una carpeta.
    let halfway = service.as_ref().is_some_and(|service| service.command == paths.rescue_command());
    restore(sys, halfway).during(what)?;
    if halfway {
        sys.put_service(&paths.service_command()).during(what)?;
    }
    if sys.exists(&paths.previous()) {
        // Había una versión a prueba. Antes de borrar la anterior, que Windows deje de contar con ella.
        if service.is_some() {
            sys.on_failure(OnFailure::Restart).during(what)?;
        }
        discard(sys, &paths.previous()).during(what)?;
    }
    sys.remove(&paths.staging()).during(what)
}

/// Deja en su sitio la última versión que se sabe que funciona. `halfway`: un cambio se cortó, y la que hay
/// puesta, si hay alguna, no llegó a demostrar nada. Para mover su carpeta hay que cerrar la app, que alguien pudo
/// abrir mientras tanto: devuelve las sesiones donde estaba.
fn restore(sys: &dyn System, halfway: bool) -> io::Result<Vec<u32>> {
    let paths = sys.paths();
    let missing = !sys.exists(&paths.host());
    let good = if sys.exists(&paths.previous_host()) && (halfway || missing) {
        paths.previous()
    } else if halfway && missing && sys.exists(&paths.staging().join(HOST_EXE)) {
        // Algo se llevó la anterior, por ejemplo un antivirus. La nueva está entera: mejor esa que ninguna.
        paths.staging()
    } else {
        return Ok(Vec::new());
    };
    let trays = sys.close_processes(&paths.program)?;
    discard(sys, &paths.program)?;
    sys.rename(&good, &paths.program).map(|()| trays)
}

/// Borra una carpeta de programa. Primero le cambia el nombre, que es todo o nada; lo que después se resista
/// ya no se confunde con una versión entera, y lo borrará [`clear`].
fn discard(sys: &dyn System, dir: &Path) -> io::Result<()> {
    let doomed = sys.paths().doomed();
    if sys.exists(dir) {
        sys.remove(&doomed)?;
        sys.rename(dir, &doomed)?;
    }
    let _ = sys.remove(&doomed);
    Ok(())
}

/// Borra lo que queda alrededor de una versión que ya funciona. Si está a `trial`, la anterior se queda.
fn clear(sys: &dyn System, trial: bool) -> io::Result<()> {
    let paths = sys.paths();
    if !trial {
        discard(sys, &paths.previous())?;
        sys.remove(&paths.kept_data())?;
    }
    // Que uno se resista no salva a los demás.
    let mut result = Ok(());
    for leftover in [paths.staging(), paths.doomed(), paths.change()] {
        result = result.and(sys.remove(&leftover));
    }
    result
}

fn copy(sys: &dyn System, undo: &mut Undo, package: &Package, report: Report) -> Result<(), SetupError> {
    let what = ("No se pudieron copiar los archivos", "The files couldn't be copied");
    let staging = sys.paths().staging();
    undo.push("borrar los archivos nuevos", {
        let staging = staging.clone();
        move |s| s.remove(&staging)
    });
    sys.create_program_dir(&staging).during(what)?;
    let (mut done, mut last) = (0, None);
    for (entry, content) in package.files() {
        let mut source = Watched {
            source: content,
            on_read: |bytes| {
                done += bytes as u64;
                let percent = (done * 55 / package.size().max(1)) as u8;
                if last.replace(percent) != Some(percent) {
                    report(Progress { step: Step::Copying, percent });
                }
            },
        };
        sys.write_file(&staging.join(&entry.name), &mut source).during(what)?;
    }
    Ok(())
}

struct Watched<R, F> {
    source: R,
    on_read: F,
}

impl<R: Read, F: FnMut(usize)> Read for Watched<R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let bytes = self.source.read(buffer)?;
        (self.on_read)(bytes);
        Ok(bytes)
    }
}

/// Detiene el servicio y cierra lo que esté abierto desde la carpeta de Slipcast. Devuelve las sesiones donde
/// estaba la app.
fn shut_down(sys: &dyn System, undo: &mut Undo, report: Report, percent: u8) -> Result<Vec<u32>, SetupError> {
    let unknown =
        ("No se pudo consultar el servicio de Slipcast", "The Slipcast service couldn't be checked");
    if sys.service().during(unknown)?.is_some_and(|s| s.running) {
        report(Progress { step: Step::Closing, percent });
        undo.push("volver a arrancar el servicio", resume);
        sys.stop_service().during((
            "No se pudo detener el servicio de Slipcast",
            "The Slipcast service couldn't be stopped",
        ))?;
    }
    if !sys.exists(&sys.paths().program) {
        return Ok(Vec::new());
    }
    report(Progress { step: Step::Closing, percent: percent + 5 });
    sys.close_processes(&sys.paths().program)
        .during(("No se pudo cerrar Slipcast", "Slipcast couldn't be closed"))
}

/// Entre apartar una versión y poner la otra hay un instante sin ninguna en su sitio. Si se va la luz justo
/// ahí, Windows arrancaría un servicio que no está: mientras dura el cambio, el que tiene apuntado es el
/// rescate, que es una copia de `host` fuera de esa carpeta.
fn stand_by(sys: &dyn System, undo: &mut Undo, host: &Path) -> Result<(), SetupError> {
    let what = ("No se pudo preparar el cambio de versión", "The version change couldn't be prepared");
    let Some(service) = sys.service().during(what)? else { return Ok(()) };
    undo.push("borrar el rescate", |s| {
        // Mientras Windows cuente con él, no. Y si es quien está trabajando, no se puede borrar a sí mismo. En los
        // dos casos lo hará el servicio.
        if s.service()?.is_none_or(|service| service.command != s.paths().rescue_command()) {
            let _ = s.remove(&s.paths().change());
        }
        Ok(())
    });
    sys.put_helper(host).during(what)?;
    let places = |s: &dyn System| (s.exists(&s.paths().host()), s.exists(&s.paths().previous_host()));
    let before = places(sys);
    undo.push("restaurar el servicio", move |s| {
        // Si algo retiene una carpeta y no se pudo devolver a su sitio, lo terminará el rescate en cuanto la suelte.
        let done = places(s) == before;
        s.put_service(&if done { service.command } else { s.paths().rescue_command() })
    });
    sys.put_service(&sys.paths().rescue_command()).during(what)
}

/// Mueve una carpeta y anota cómo devolverla. Es todo o nada, así que nunca queda a medias.
fn shift(sys: &dyn System, undo: &mut Undo, from: &Path, to: &Path, back: &'static str) -> io::Result<()> {
    undo.push(back, {
        let (from, to) = (from.to_owned(), to.to_owned());
        move |s| {
            if s.exists(&from) || !s.exists(&to) {
                return Ok(());
            }
            s.close_processes(&to)?;
            s.rename(&to, &from)
        }
    });
    sys.rename(from, to)
}

/// Todo lo que lleva Windows, menos el servicio y la versión.
fn configure(sys: &dyn System, undo: &mut Undo, report: Report) -> Result<(), SetupError> {
    let paths = sys.paths();
    report(Progress { step: Step::Configuring, percent: 66 });
    let data = paths.data.clone();
    if !sys.exists(&data) {
        undo.push("quitar la carpeta de datos", move |s| s.remove(&data));
    }
    sys.prepare_data_dir().during(data_not_protected())?;

    if read(sys, NAME)?.is_none() {
        undo.push("quitar la entrada de Aplicaciones instaladas", |s| s.remove_key(ENTRY));
    }
    let sas = sas_mode(sys)?;
    if sas & SAS_SERVICES == 0 {
        write(sys, undo, SAS_CHANGED, Some(Data::Number(1)))?;
        write(sys, undo, SAS, Some(Data::Number(sas | SAS_SERVICES)))?;
    }
    // Antes que el registro, para deshacerse después: el acceso directo dice quién atiende los avisos solo si está ahí.
    let answered = read(sys, ACTIVATOR)?.is_some();
    if !sys.exists(&paths.shortcut) {
        undo.push("quitar el acceso directo", |s| s.remove_shortcut(&s.paths().shortcut));
    } else if !answered {
        undo.push("volver a poner el acceso directo", |s| s.put_shortcut(&s.paths().shortcut));
    }
    if !answered {
        undo.push("restaurar el registro", |s| s.remove_key(ACTIVATOR_KEY));
    }
    for (value, data) in fixed_values(paths) {
        write(sys, undo, value, Some(data))?;
    }

    sys.put_shortcut(&paths.shortcut).during((
        "No se pudo crear el acceso directo del menú Inicio",
        "The Start menu shortcut couldn't be created",
    ))?;
    put_on_desktop(sys, undo)?;
    allow(sys, undo, vec![Rule::ours(paths)])
        .during(("No se pudo abrir el paso en el firewall", "The firewall couldn't be opened for Slipcast"))
}

/// Pone el acceso directo del escritorio una sola vez: a quien lo borre no le vuelve a salir con cada versión nueva.
/// Hay antivirus que no dejan escribir ahí, y por eso no se deja de instalar.
fn put_on_desktop(sys: &dyn System, undo: &mut Undo) -> Result<(), SetupError> {
    let place = &sys.paths().desktop;
    if read(sys, ON_DESKTOP)?.is_some() {
        return Ok(());
    }
    if !sys.exists(place) {
        undo.push("quitar el acceso directo del escritorio", |s| set_on_desktop(s, false));
    }
    match sys.put_shortcut(place) {
        Ok(()) => write(sys, undo, ON_DESKTOP, Some(Data::Number(1))),
        Err(error) => {
            log::warn!("no se pudo poner el acceso directo en el escritorio: {error}");
            Ok(())
        }
    }
}

/// Deja el acceso directo del escritorio como estaba. Si no se llegó a tocar no se intenta: el mismo antivirus tampoco
/// dejaría ahora, y se diría que quedó algo a medias.
fn set_on_desktop(sys: &dyn System, wanted: bool) -> io::Result<()> {
    let place = &sys.paths().desktop;
    match (wanted, sys.exists(place)) {
        (true, false) => sys.put_shortcut(place),
        (false, true) => sys.remove_shortcut(place),
        _ => Ok(()),
    }
}

/// Registra el servicio y lo pone en marcha.
fn start(sys: &dyn System, undo: &mut Undo, report: Report) -> Result<(), SetupError> {
    let what =
        ("No se pudo registrar el servicio de Slipcast", "The Slipcast service couldn't be registered");
    let paths = sys.paths();
    match sys.service().during(what)? {
        None => undo.push("quitar el servicio", |s| {
            s.stop_service()?;
            s.delete_service()
        }),
        Some(old) => {
            if !old.running {
                undo.push("detener el servicio nuevo", |s| s.stop_service());
            }
            // Se deshace antes que lo anterior: si era el rescate, tiene que volver a serlo antes de parar.
            undo.push("restaurar el servicio", move |s| s.put_service(&old.command));
        }
    }
    sys.put_service(&paths.service_command()).during(what)?;
    report(Progress { step: Step::Starting, percent: 78 });
    sys.start_service().during(change::NOT_STARTED)
}

/// Le dice a Windows qué hacer si el servicio se cae.
fn protect(sys: &dyn System) -> io::Result<()> {
    let trial = sys.recall().change.is_some_and(|change| change.trial);
    let back = trial && sys.exists(&sys.paths().previous_host());
    sys.on_failure(if back { OnFailure::GoBack } else { OnFailure::Restart })
}

/// Que el servicio quede en marcha, y dicho qué hacer si se cae.
fn resume(sys: &dyn System) -> io::Result<()> {
    let armed = protect(sys);
    if sys.service()?.is_some_and(|service| !service.running) {
        sys.start_service()?;
    }
    armed
}

/// Anota en Windows qué versión hay. Es lo último: hasta entonces nadie ha comprobado que funciona.
fn sign(sys: &dyn System, undo: &mut Undo, version: &str, build: Option<&str>) -> Result<(), SetupError> {
    let size = sys.size(&sys.paths().program).unwrap_or(0).div_ceil(1024);
    write(sys, undo, SIZE_KB, Some(Data::Number(size.try_into().unwrap_or(u32::MAX))))?;
    // Sin saber cuál es, mejor ninguna: con la de la otra, el instalador creería que es la suya.
    write(sys, undo, BUILD, build.map(|build| Data::Text(build.into())))?;
    write(sys, undo, VERSION, Some(Data::Text(version.into())))
}

/// La entrada de Aplicaciones instaladas se quita la última: mientras siga, se puede terminar de quitar.
fn unregister(sys: &dyn System, undo: &mut Undo) -> Result<(), SetupError> {
    let what = ("No se pudo quitar Slipcast de Windows", "Slipcast couldn't be removed from Windows");
    if let Some(service) = sys.service().during(what)? {
        undo.push("volver a registrar el servicio", move |s| s.put_service(&service.command));
        sys.delete_service().during(what)?;
    }
    allow(sys, undo, Vec::new()).during(what)?;
    write(sys, undo, RUN, None)?;
    write(sys, undo, RUN_APPROVED, None)?;
    if read(sys, SAS_CHANGED)?.is_some() {
        let rest = sas_mode(sys)? & !SAS_SERVICES;
        write(sys, undo, SAS, (rest != 0).then_some(Data::Number(rest)))?;
    }
    if sys.exists(&sys.paths().shortcut) {
        undo.push("volver a poner el acceso directo", |s| s.put_shortcut(&s.paths().shortcut));
        sys.remove_shortcut(&sys.paths().shortcut).during(what)?;
    }
    // Antes que el acceso: si se corta aquí y se vuelve a instalar, se pone otra vez.
    write(sys, undo, ON_DESKTOP, None)?;
    if sys.exists(&sys.paths().desktop) {
        undo.push("volver a poner el acceso directo del escritorio", |s| set_on_desktop(s, true));
        // Si un antivirus no deja tocar el escritorio, queda un icono que no abre nada: peor sería no poder quitar Slipcast.
        if let Err(error) = sys.remove_shortcut(&sys.paths().desktop) {
            log::warn!("no se pudo quitar el acceso directo del escritorio: {error}");
        }
    }
    // Detrás de los accesos directos: si hay que volver a ponerlos, esto ya estará otra vez.
    write(sys, undo, ACTIVATOR, None)?;
    sys.remove_key(ACTIVATOR_KEY).during(what)?;
    let own = [VERSION, SIZE_KB, BUILD, SAS_CHANGED];
    let fixed = fixed_values(sys.paths()).into_iter().map(|(value, _)| value).filter(|v| v.key == ENTRY);
    for value in fixed.chain(own) {
        write(sys, undo, value, None)?;
    }
    sys.remove_key(ENTRY).during(what)
}

/// Deja estas reglas en el grupo de Slipcast, y ninguna más. Quita también las que Windows o el usuario pusieran
/// a sus ejecutables, porque un bloqueo gana siempre a un permiso.
fn allow(sys: &dyn System, undo: &mut Undo, wanted: Vec<Rule>) -> io::Result<()> {
    let Some(rules) = sys.firewall_rules()? else { return Ok(()) };
    let before: Vec<Rule> = rules.into_iter().filter(|rule| rule.group == FIREWALL_GROUP).collect();
    undo.push("restaurar el firewall", move |s| set_rules(s, &before));
    set_rules(sys, &wanted)?;
    let program = &sys.paths().program;
    sys.remove_firewall_rules(&|rule| {
        rule.group != FIREWALL_GROUP && is_inside(program, Path::new(&rule.program))
    })
}

/// Primero pone las que faltan y después quita las que sobran: en ningún momento se queda cerrado.
fn set_rules(sys: &dyn System, wanted: &[Rule]) -> io::Result<()> {
    let ours: Vec<Rule> = sys.firewall_rules()?.unwrap_or_default();
    let ours: Vec<Rule> = ours.into_iter().filter(|rule| rule.group == FIREWALL_GROUP).collect();
    for rule in wanted.iter().filter(|rule| !ours.iter().any(|old| old.does_the_same(rule))) {
        sys.add_firewall_rule(rule)?;
    }
    sys.remove_firewall_rules(&|rule| {
        rule.group == FIREWALL_GROUP && !wanted.iter().any(|wanted| wanted.does_the_same(rule))
    })
}

/// Lo que hay siempre en el registro, sea cual sea la versión.
fn fixed_values(paths: &Paths) -> Vec<(Value, Data)> {
    let text = |text: String| Data::Text(text);
    vec![
        (RUN, text(format!("\"{}\" {TRAY_ARG}", paths.app().display()))),
        // Sin ventana: qué abrir lo dice el clic.
        (ACTIVATOR, text(format!("\"{}\" {TRAY_ARG}", paths.app().display()))),
        (NAME, text("Slipcast".into())),
        (entry("Publisher"), text("Slipcast".into())),
        (entry("DisplayIcon"), text(paths.app().display().to_string())),
        (entry("InstallLocation"), text(paths.program.display().to_string())),
        (entry("UninstallString"), text(format!("\"{}\"", paths.uninstaller().display()))),
        (entry("NoModify"), Data::Number(1)),
        (entry("NoRepair"), Data::Number(1)),
    ]
}

fn read(sys: &dyn System, value: Value) -> Result<Option<Data>, SetupError> {
    sys.read_value(value).during(("No se pudo leer el registro", "The registry couldn't be read"))
}

fn write(sys: &dyn System, undo: &mut Undo, value: Value, data: Option<Data>) -> Result<(), SetupError> {
    let before = read(sys, value)?;
    if before == data {
        return Ok(());
    }
    undo.push("restaurar el registro", move |s| s.write_value(value, before.as_ref()));
    sys.write_value(value, data.as_ref())
        .during(("No se pudo escribir en el registro", "The registry couldn't be written"))
}

fn sas_mode(sys: &dyn System) -> Result<u32, SetupError> {
    Ok(match read(sys, SAS)? {
        Some(Data::Number(mode)) => mode,
        _ => 0,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub version: String,
    pub build: Option<String>,
    /// Está todo lo que deja la instalación y el servicio funciona.
    pub complete: bool,
}

/// Qué hay instalado. No necesita permisos de administrador.
pub fn status(sys: &dyn System) -> io::Result<Option<Status>> {
    let Some(Data::Text(version)) = sys.read_value(VERSION)? else { return Ok(None) };
    let build = match sys.read_value(BUILD)? {
        Some(Data::Text(build)) => Some(build),
        _ => None,
    };
    Ok(Some(Status { version, build, complete: is_complete(sys)? }))
}

fn is_complete(sys: &dyn System) -> io::Result<bool> {
    let paths = sys.paths();
    let size = sys.size(&paths.program).unwrap_or(0).div_ceil(1024);
    let files = sys.exists(&paths.host())
        && matches!(sys.read_value(SIZE_KB)?, Some(Data::Number(expected)) if size >= expected.into());
    let service = sys.service()?.is_some_and(|s| s.running && s.command == paths.service_command());
    let ours = Rule::ours(paths);
    let firewall = sys.firewall_rules()?.is_none_or(|rules| {
        let blocked = |r: &Rule| !r.allow && r.enabled && is_inside(&paths.program, Path::new(&r.program));
        rules.iter().any(|rule| rule.does_the_same(&ours)) && !rules.iter().any(blocked)
    });
    let sas = matches!(sys.read_value(SAS)?, Some(Data::Number(mode)) if mode & SAS_SERVICES != 0);
    for (value, data) in fixed_values(paths) {
        if sys.read_value(value)? != Some(data) {
            return Ok(false);
        }
    }
    Ok(files && service && firewall && sas && sys.exists(&paths.shortcut))
}

/// Qué ofrecer según lo que hay en el PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Update,
    /// Está esta misma versión, pero le falta algo.
    Repair,
    Uninstall,
    /// El PC tiene una versión más nueva que la del paquete.
    Newer,
    /// Ni está instalado ni hay paquete que instalar.
    Nothing,
}

pub fn next_action(status: Option<&Status>, package: Option<&Package>) -> Action {
    match (status, package) {
        (None, None) => Action::Nothing,
        (None, Some(_)) => Action::Install,
        (Some(_), None) => Action::Uninstall,
        (Some(status), Some(package)) => {
            if is_newer(&status.version, package.version()) {
                Action::Newer
            } else if status.version != package.version() || status.build.as_deref() != Some(package.build())
            {
                Action::Update
            } else if status.complete {
                Action::Uninstall
            } else {
                Action::Repair
            }
        }
    }
}
