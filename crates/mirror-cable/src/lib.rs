//! Prepara un celular Android por cable: le instala Slipcast, le da los permisos que Android solo
//! deja dar por adb y lo une a este PC. Después el cable no vuelve a hacer falta.
//!
//! A un televisor, que se queda en casa para encender este PC, se llega por la red: ver
//! [`Television`]. Lo demás es igual.
//!
//! Todo espera a que termine lo que pide, así que se llama desde un hilo de trabajo. Repetirlo
//! no daña nada. `examples/preparar.rs` muestra el uso completo.
#![cfg(windows)]

mod adb;
mod app;
mod brand;
mod error;
mod handset;
mod install;
mod mdns;
mod permissions;
mod television;
mod usb;

pub use app::PACKAGE;
pub use brand::Brand;
pub use error::CableError;
pub use permissions::Item;
pub use television::Television;
pub use usb::phone_plugged;

use adb::{Adb, Listed};
use app::component;
use handset::{clean, AppState, Ask, Handset};
use mirror_proto::pairing::PairInvite;
use parking_lot::Mutex;
use permissions::Grants;
use serde::Serialize;
use std::panic::resume_unwind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

/// Cada cuánto se vuelve a preguntar mientras se espera algo del celular.
pub(crate) const PAUSE: Duration = Duration::from_millis(400);
/// Lo que tarda adb, como mucho, en ver un celular que Windows ya ve.
const ADB_NOTICES: Duration = Duration::from_secs(3);
/// Lo que se espera a que un celular que no contesta lo haga solo.
const STUCK: Duration = Duration::from_secs(3);
/// Lo que tarda en volver después de reiniciar su conexión.
const COMES_BACK: Duration = Duration::from_secs(5);
/// Lo que tarda en contestar una app recién instalada, con margen.
const APP_START: Duration = Duration::from_secs(12);
/// Lo que tarda Android en poner en marcha lo concedido, sobre todo la accesibilidad.
const SETTLE: Duration = Duration::from_secs(5);
/// Lo que puede tardar la app en tener guardada una unión después de contestar que no pudo.
const LATE_PAIRING: Duration = Duration::from_secs(4);
/// Lo que se espera a que la persona acepte en Windows. El servicio se rinde antes, a los 65 s.
const DECISION: Duration = Duration::from_secs(70);
/// Cada cuánto se mira si la app ya contestó, mientras se escucha a este PC.
const GLANCE: Duration = Duration::from_millis(20);
const ACCEPT_IN_WINDOWS: &str = "Acepta el aviso que Windows muestra en este PC.";

/// Acceso al cable con un adb propio, que no usa ni detiene el de otros programas.
///
/// Mientras exista se queda con la conexión del celular; soltarlo cierra su servidor y la deja
/// libre. Puede tardar un momento, igual que [`open`](Self::open).
pub struct Cable {
    adb: Adb,
    stuck: Mutex<Stuck>,
    mdns_port: u16,
}

impl Cable {
    /// `adb`: el `adb.exe` que viene con Slipcast, con `AdbWinApi.dll` y `AdbWinUsbApi.dll` al lado.
    /// `data_dir`: carpeta donde dejar `adb.log`, por si hay que averiguar un fallo.
    ///
    /// La clave con la que el celular reconoce a este PC no se guarda ahí: adb para Windows la
    /// lee y la crea siempre en `.android`, en la carpeta personal, y no permite cambiarlo.
    ///
    /// `cancel` se pone en `true` desde otro hilo para dejar de esperar, aquí y en lo demás.
    pub fn open(adb: &Path, data_dir: &Path, cancel: &AtomicBool) -> Result<Self, CableError> {
        Ok(Self::with(Adb::open(adb, data_dir, true, Cancel(cancel))?))
    }

    fn with(adb: Adb) -> Self {
        Self { adb, stuck: Mutex::default(), mdns_port: mdns::PORT }
    }

    /// Qué hay conectado ahora mismo. Se puede repetir cada segundo; así, además, intenta que
    /// conteste un celular que se quedó a medias.
    pub fn detect(&self, cancel: &AtomicBool) -> Result<Detection, CableError> {
        let cancel = Cancel(cancel);
        let detection = match look(ADB_NOTICES, cancel, || self.adb.devices(cancel), usb::explain_absence)? {
            Ok(listed) => {
                let mut found = listed
                    .into_iter()
                    .map(|phone| self.describe(phone, cancel))
                    .collect::<Result<Vec<_>, _>>()?;
                if found.len() == 1 {
                    Detection::One(found.remove(0))
                } else {
                    Detection::Several(found)
                }
            }
            Err(why) => Detection::None(why),
        };
        let mut stuck = self.stuck.lock();
        match detection {
            Detection::One(Connected::Offline { ref serial }) => match stuck.remedy(serial, Instant::now()) {
                Some(Remedy::Reconnect) => {
                    log::warn!("el celular no contesta: se reinicia su conexión");
                    self.adb.run(&["reconnect".as_ref(), "offline".as_ref()], adb::SHORT, cancel)?;
                }
                Some(Remedy::OtherServer) => {
                    log::warn!("el celular sigue sin contestar: se cambia el servidor de adb");
                    self.adb.stop();
                }
                None => {}
            },
            // Con la conexión recién reiniciada desaparece un momento: no es que falte.
            Detection::None(_) => {
                if let Some(serial) = stuck.returning(Instant::now()) {
                    return Ok(Detection::One(Connected::Offline { serial }));
                }
            }
            _ => *stuck = Stuck::default(),
        }
        Ok(detection)
    }

    fn describe(&self, listed: Listed, cancel: Cancel) -> Result<Connected, CableError> {
        if let Some(trouble) = listed.trouble() {
            return Ok(trouble);
        }
        let phone = Handset { adb: &self.adb, serial: &listed.serial, cancel };
        let about = phone.describe()?;
        Ok(about.map_or(Connected::Offline { serial: listed.serial }, Connected::Ready))
    }

    /// Deja listo un celular. Puede tardar minutos si el celular pide confirmar la instalación.
    ///
    /// `door` es este PC, que da la invitación y sabe cómo acaba. `progress` se llama al empezar cada paso y
    /// cuando la persona tiene algo que hacer.
    ///
    /// Un permiso que falte o una unión fallida no son un error: van en [`Report`].
    pub fn prepare(
        &self,
        order: &Order,
        mut door: impl Door,
        mut progress: impl FnMut(Progress),
    ) -> Result<Report, CableError> {
        let phone = Handset { adb: &self.adb, serial: order.serial, cancel: Cancel(order.cancel) };
        let mut tell = |step, hint| progress(Progress { step, hint });

        tell(Step::Find, None);
        phone.wait_ready()?;
        let about = phone.describe()?.ok_or(CableError::Disconnected)?;
        log::info!(
            "se prepara: {} con Android {} (API {}), {:?}",
            about.model,
            about.android,
            about.sdk,
            about.brand
        );

        tell(Step::Install, None);
        let look = match order.role {
            Role::Phone => "Mira el celular: puede estar pidiendo permiso para instalar la app.",
            Role::Helper => "Mira el televisor: puede estar pidiendo permiso para instalar la app.",
        };
        install::install(&phone, order, &about, || tell(Step::Install, Some(look)))?;
        // En un televisor no se abre a diario.
        if order.role == Role::Phone {
            install::compile(&phone)?;
        }

        // En las demás marcas ya arranca con el celular. Aquí se le da aparte, y eso se dice antes de hacerlo.
        let own = order.role == Role::Phone && about.brand.is_xiaomi();
        let note = "Slipcast también recibe permiso para arrancar con el celular y seguir en marcha.";
        tell(Step::Grant, own.then_some(note));
        let grants = permissions::grant_all(&phone, &about, order.role)?;
        phone.shell(&["am", "start", "-n", &component("MainActivity")])?;
        let mut started = wait_for_app(&phone, &grants, order.role)?;
        // Android 15 vuelve a restringir una app poco después de instalarla, y entonces apaga su accesibilidad.
        let off = started.pending(&grants).any(|item| item == Item::Accessibility);
        if off && about.sdk >= permissions::TIRAMISU {
            permissions::lift_restriction(&phone)?;
            started = wait_for_app(&phone, &grants, order.role)?;
        }

        tell(Step::Pair, None);
        let joined = pair(&phone, &started, order.role, &mut door, &mut |hint| tell(Step::Pair, hint))?;
        let (state, problem) = match joined {
            Ok(state) => (state, None),
            Err(why) => (phone.ask(Ask::State)?.unwrap_or(started), Some(why)),
        };

        let mut checks = permissions::checks(&grants, &state, &about, order.role);
        checks.push(Check { item: Item::Pairing, problem, refused: false });
        // Si el celular negó los permisos, el del sonido se arregla con los demás.
        let refused = checks.iter().any(|check| check.refused);
        let soundless = permissions::soundless(&grants).filter(|_| !refused);
        let limit = state.limit().or(soundless);
        Ok(Report { phone: about, app_version: clean(&state.version, 32), checks, limit })
    }
}

/// Espera a que la app conteste y tenga en marcha lo que se le concedió.
fn wait_for_app(phone: &Handset, grants: &Grants, role: Role) -> Result<AppState, CableError> {
    // A un ayudante no hay nada que ponerle en marcha: ni se ve ni se maneja.
    let helper = role == Role::Helper;
    let ask = || phone.ask(if helper { Ask::State } else { Ask::Repair });
    let mut state = phone.until(APP_START, ask)?.ok_or(CableError::AppSilent)?;
    let start = Instant::now();
    while !helper && state.pending(grants).next().is_some() && start.elapsed() < SETTLE {
        phone.cancel.sleep(PAUSE)?;
        state = phone.ask(Ask::State)?.unwrap_or(state);
    }
    Ok(state)
}

/// Este PC mientras un celular se une a él por el cable.
///
/// A quien solo sepa dar la invitación le basta con una función: cómo acabó se le pregunta al celular.
pub trait Door {
    /// La invitación, de las hechas para el cable. Se pide una sola vez, cuando la app ya la espera, porque
    /// vence a los dos minutos. Si falla, su texto pasa al informe.
    fn invite(&mut self) -> Result<String, String>;

    /// Lo próximo que pase por este lado, si pasa algo en ese tiempo.
    fn news(&mut self, limit: Duration) -> Option<News> {
        thread::sleep(limit);
        None
    }
}

impl<F: FnMut() -> Result<String, String>> Door for F {
    fn invite(&mut self) -> Result<String, String> {
        self()
    }
}

/// Cómo va una unión según este PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// El celular demostró quién es: falta que la persona acepte en Windows.
    Asking,
    Joined,
    /// Ya no se unirá, y por qué.
    Refused(String),
}

/// Lo que se sabe de la unión por el lado de este PC.
struct Listening<'a> {
    door: &'a mut dyn Door,
    tell: &'a mut dyn FnMut(Option<&'static str>),
    last: Option<News>,
    since: Instant,
}

impl Listening<'_> {
    fn listen(&mut self, limit: Duration) {
        if matches!(self.last, Some(News::Joined | News::Refused(_))) {
            // Ya no hay más que saber.
            return thread::sleep(limit);
        }
        let Some(news) = self.door.news(limit) else { return };
        (self.tell)((news == News::Asking).then_some(ACCEPT_IN_WINDOWS));
        (self.last, self.since) = (Some(news), Instant::now());
    }
}

/// Devuelve cómo quedó la app o qué impidió la unión. `before`: la app justo antes. `tell`: qué tiene que
/// hacer la persona mientras tanto.
fn pair(
    phone: &Handset,
    before: &AppState,
    role: Role,
    door: &mut dyn Door,
    tell: &mut dyn FnMut(Option<&'static str>),
) -> Result<Result<AppState, String>, CableError> {
    let text = match door.invite() {
        Ok(text) => text,
        Err(why) => return Ok(Err(why)),
    };
    let invite = PairInvite::from_text(&text).ok();
    let paired = |state: &AppState| {
        let mut ids = state.paired.iter().filter_map(|id| id.parse().ok());
        invite.as_ref().is_some_and(|invite| ids.any(|id| invite.is_from(id)))
    };

    let mut side = Listening { door, tell, last: None, since: Instant::now() };
    let answer = thread::scope(|scope| {
        let asked = scope.spawn(|| phone.ask(Ask::Pair(&text)));
        while !asked.is_finished() {
            side.listen(GLANCE);
        }
        asked.join().unwrap_or_else(|panic| resume_unwind(panic))
    })?;
    if let Some(done) = answer.as_ref().filter(|answer| answer.ok && paired(answer)) {
        return Ok(Ok(phone.ask(Ask::State)?.unwrap_or_else(|| done.clone())));
    }

    // Que la app diga que no puede ser solo que se cansó: ella espera unos segundos, y la persona puede tardar
    // un minuto en aceptar en Windows. Lo que cuente este PC manda.
    if side.last.is_none() {
        side.listen(PAUSE);
    }
    let named = |text: &str| match role {
        Role::Phone => text.to_owned(),
        Role::Helper => text.replace("celular", "televisor"),
    };
    // Si ya tenía este PC, verlo en su lista no demuestra nada, salvo que él mismo lo dé por unido.
    let undecided = invite.is_some() && answer.is_some() && !paired(before);
    let mut end = Instant::now() + LATE_PAIRING;
    loop {
        phone.cancel.check()?;
        match &side.last {
            Some(News::Refused(why)) => return Ok(Err(named(why))),
            // Mientras ella decide no hay nada que preguntarle al celular.
            Some(News::Asking) if side.since.elapsed() < DECISION => end = Instant::now() + LATE_PAIRING,
            last => {
                if !undecided && *last != Some(News::Joined) {
                    break;
                }
                if let Some(state) = phone.ask(Ask::State)?.filter(paired) {
                    return Ok(Ok(state));
                }
                if Instant::now() >= end {
                    break;
                }
            }
        }
        side.listen(PAUSE);
    }
    if side.last == Some(News::Joined) {
        return Ok(Err(named("Este PC aceptó al celular, pero él no llegó a guardarlo. Repite.")));
    }
    let Some(answer) = answer else {
        return Ok(Err(match role {
            Role::Phone => CableError::AppSilent.to_string(),
            Role::Helper => CableError::AppSilent.on_television(),
        }));
    };
    let why = clean(answer.error.as_deref().unwrap_or_default(), 200);
    let mut text = vec!["No se pudo unir.", &why];
    if !why.contains("misma red") {
        text.push(match role {
            Role::Phone => "Conecta el celular por Wi-Fi a la misma red que este PC y repite.",
            Role::Helper => "Comprueba que el televisor siga en la misma red que este PC y repite.",
        });
    }
    text.retain(|part| !part.is_empty());
    Ok(Err(text.join(" ")))
}

/// Qué preparar y cómo.
pub struct Order<'a> {
    /// El de [`Phone::serial`].
    pub serial: &'a str,
    pub apk: &'a Path,
    /// Si la app instalada tiene otra firma ([`CableError::SignatureMismatch`]), desinstalarla.
    /// Borra sus ajustes y su unión con este PC: solo después de que la persona lo confirme.
    pub replace: bool,
    pub role: Role,
    /// Se pone en `true` desde otro hilo para cancelar lo que esté en marcha.
    pub cancel: &'a AtomicBool,
}

/// Para qué va a servir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Se ve y se maneja desde este PC, y desde él se maneja el PC.
    Phone,
    /// Se queda en casa y enciende este PC cuando se lo piden desde fuera. No necesita más permisos
    /// que los de seguir en marcha.
    Helper,
}

/// Aviso de que hay que terminar cuanto antes.
#[derive(Clone, Copy)]
pub(crate) struct Cancel<'a>(pub &'a AtomicBool);

static NEVER: AtomicBool = AtomicBool::new(false);

impl Cancel<'_> {
    pub const NEVER: Cancel<'static> = Cancel(&NEVER);

    pub fn check(self) -> Result<(), CableError> {
        if self.0.load(Relaxed) {
            Err(CableError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn sleep(self, time: Duration) -> Result<(), CableError> {
        let start = Instant::now();
        while start.elapsed() < time {
            self.check()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        self.check()
    }
}

/// Pregunta a adb qué celulares hay. Si no ve ninguno pero Windows sí, espera un poco: al conectar
/// el cable, primero aparece el celular y después su depuración. `Err` dentro: por qué no hay.
fn look<T>(
    patience: Duration,
    cancel: Cancel,
    mut list: impl FnMut() -> Result<Vec<T>, CableError>,
    explain: impl Fn() -> Absent,
) -> Result<Result<Vec<T>, Absent>, CableError> {
    let start = Instant::now();
    loop {
        let found = list()?;
        if !found.is_empty() {
            return Ok(Ok(found));
        }
        let why = explain();
        if why == Absent::NoData || start.elapsed() >= patience {
            return Ok(Err(why));
        }
        cancel.sleep(PAUSE)?;
    }
}

/// Un celular que está conectado y no contesta. Al enchufarlo, la conexión puede quedar a medias
/// hasta que se empieza de nuevo; visto en un moto g60 que todavía no había dado permiso al PC.
#[derive(Debug, Default)]
struct Stuck {
    serial: String,
    /// Desde cuándo se espera, a que conteste solo o a que haga efecto lo último que se intentó.
    since: Option<Instant>,
    tries: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Remedy {
    /// Como si se hubiera vuelto a enchufar el cable.
    Reconnect,
    OtherServer,
}

impl Stuck {
    /// Lo que toca intentar ahora, si toca algo.
    fn remedy(&mut self, serial: &str, now: Instant) -> Option<Remedy> {
        if self.serial != serial {
            *self = Self { serial: serial.into(), ..Self::default() };
        }
        let since = *self.since.get_or_insert(now);
        if now < since + if self.tries == 0 { STUCK } else { COMES_BACK } {
            return None;
        }
        self.since = Some(now);
        self.tries += 1;
        Some(if self.tries % 2 == 1 { Remedy::Reconnect } else { Remedy::OtherServer })
    }

    /// El celular que se espera que vuelva, si aún está a tiempo.
    fn returning(&self, now: Instant) -> Option<String> {
        let tried = self.since.filter(|_| self.tries > 0)?;
        (now < tried + COMES_BACK).then(|| self.serial.clone())
    }
}

/// Lo que hay conectado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Detection {
    None(Absent),
    One(Connected),
    Several(Vec<Connected>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Connected {
    /// Falta aceptar en el celular el aviso de depuración.
    Unauthorized {
        serial: String,
    },
    /// Está, pero no contesta.
    Offline {
        serial: String,
    },
    Ready(Phone),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Phone {
    pub serial: String,
    /// Texto del fabricante, por ejemplo «moto g(60)».
    pub model: String,
    /// Versión visible, por ejemplo «12».
    pub android: String,
    /// Nivel de API, por ejemplo 31. Cero si no se pudo leer.
    pub sdk: u32,
    pub brand: Brand,
}

/// Por qué no aparece ningún celular, según lo que ve Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Absent {
    /// Nada conectado, o un cable que solo carga.
    NoData,
    /// Hay un celular, pero sin la depuración activada.
    DebuggingOff(Brand),
    /// La depuración está activada y Windows no tiene su controlador.
    NoDriver(Brand),
    /// Otro programa tiene tomada la conexión.
    Busy,
}

/// Los cuatro pasos, en orden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Find,
    Install,
    Grant,
    Pair,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// El paso en marcha; los anteriores ya están hechos.
    pub step: Step,
    /// Qué hacer en el celular mientras tanto.
    pub hint: Option<&'static str>,
}

/// Cómo quedó el celular.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub phone: Phone,
    /// Versión de Slipcast en el celular.
    pub app_version: String,
    /// Cada permiso y, al final, la unión.
    pub checks: Vec<Check>,
    /// Lo que este celular no hará aunque esté listo, y no se arregla desde aquí.
    pub limit: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub item: Item,
    /// Qué falta y cómo arreglarlo a mano. `None` si está bien.
    pub problem: Option<String>,
    /// Falta porque el celular no dejó darlo por cable.
    pub refused: bool,
}

impl Report {
    pub fn ready(&self) -> bool {
        self.checks.iter().all(|check| check.problem.is_none())
    }

    /// Si el celular se negó a dar permisos, los pasos para que deje. Es una sola causa: con ellos sobra lo que
    /// dice cada uno de los que tengan [`Check::refused`]. Vacío si su marca no los tiene.
    pub fn blocked(&self) -> &'static [String] {
        if self.checks.iter().any(|check| check.refused) {
            self.phone.brand.grant()
        } else {
            &[]
        }
    }
}

/// Qué pasa y qué hacer. Si hay pasos, van numerados debajo, y `text` los presenta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Help {
    pub text: &'static str,
    pub steps: &'static [String],
}

impl From<&'static str> for Help {
    fn from(text: &'static str) -> Self {
        Self { text, steps: &[] }
    }
}

impl Help {
    /// Los pasos de una marca con la frase que los presenta o, si no los tiene, lo que se dice siempre.
    fn guided(steps: &'static [String], intro: &'static str, usual: &'static str) -> Self {
        Self { text: if steps.is_empty() { usual } else { intro }, steps }
    }
}

impl Detection {
    /// Qué pasa y qué hacer. `None` si hay uno solo y está listo.
    pub fn help(&self) -> Option<Help> {
        match self {
            Self::None(why) => Some(why.help()),
            Self::One(phone) => phone.help().map(Help::from),
            Self::Several(_) => {
                Some("Hay más de un celular conectado. Deja solo el que quieras preparar.".into())
            }
        }
    }
}

impl Connected {
    pub fn help(&self) -> Option<&'static str> {
        match self {
            Self::Ready(_) => None,
            Self::Unauthorized { .. } => Some(
                "El celular espera tu permiso. Desbloquéalo, marca «Permitir siempre desde esta computadora» y toca \
                 «Permitir». Si no aparece el aviso, desconecta el cable y vuelve a conectarlo.",
            ),
            Self::Offline { .. } => Some(
                "El celular está conectado, pero no responde. Desbloquéalo y vuelve a conectar el cable. Si sigue \
                 igual, reinícialo.",
            ),
        }
    }
}

impl Absent {
    pub fn help(self) -> Help {
        match self {
            Self::NoData => Help {
                text: "Necesitas un cable USB y la depuración por USB activada en el celular. Si ya lo está, basta con el primer paso:",
                steps: &brand::FIRST,
            },
            Self::DebuggingOff(brand) => Help::guided(
                brand.debugging(),
                "El celular está conectado, pero falta activar la depuración. Haz esto en él; si algo no aparece, \
                 búscalo con la lupa de Ajustes:",
                "El celular está conectado, pero falta activar la depuración. En el celular, abre Ajustes (o \
                 Configuración) > Acerca del teléfono y toca siete veces «Número de compilación». Después, en \
                 Sistema > Opciones para desarrolladores, activa «Depuración por USB».",
            ),
            Self::NoDriver(brand) => Help::guided(
                brand.driver(),
                "Windows no tiene el controlador de este celular. Espera un minuto por si lo está instalando; si no \
                 cambia nada, haz esto:",
                "Windows no tiene el controlador de este celular. Espera un minuto por si lo está instalando; si no \
                 cambia nada, instala el controlador USB del fabricante y vuelve a conectar el cable.",
            ),
            Self::Busy => {
                "El celular está conectado, pero lo está usando otro programa de este PC, como Android Studio o \
                 scrcpy. Ciérralo; si no basta, finaliza «adb.exe» en el Administrador de tareas."
            }
            .into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn espera_a_adb_solo_si_windows_ve_un_celular() {
        let calls = Cell::new(0);
        let appears_at = |nth: u32| {
            calls.set(0);
            let calls = &calls;
            move || {
                calls.set(calls.get() + 1);
                Ok(if calls.get() >= nth { vec!["ZY22"] } else { vec![] })
            }
        };
        let patience = Duration::from_millis(900);
        let never = Cancel::NEVER;

        assert_eq!(look(patience, never, appears_at(1), || unreachable!()), Ok(Ok(vec!["ZY22"])));
        // Sin nada conectado contesta enseguida.
        assert_eq!(look(patience, never, appears_at(9), || Absent::NoData), Ok(Err(Absent::NoData)));
        assert_eq!(calls.get(), 1);
        // Conectado pero todavía a medias: aparece mientras espera.
        let brand = Brand::default();
        for halfway in [Absent::DebuggingOff(brand), Absent::NoDriver(brand), Absent::Busy] {
            assert_eq!(look(patience, never, appears_at(3), || halfway), Ok(Ok(vec!["ZY22"])));
        }
        // Si no llega a aparecer, dice por qué.
        let start = Instant::now();
        assert_eq!(look(patience, never, appears_at(99), || Absent::Busy), Ok(Err(Absent::Busy)));
        assert!(start.elapsed() >= patience && start.elapsed() < patience * 2);
        assert_eq!(
            look::<()>(patience, never, || Err(CableError::AdbFailed), || Absent::Busy),
            Err(CableError::AdbFailed)
        );
        // Quien se va no tiene que esperar a adb.
        let gone = AtomicBool::new(true);
        let start = Instant::now();
        assert_eq!(
            look(patience, Cancel(&gone), appears_at(99), || Absent::Busy),
            Err(CableError::Cancelled)
        );
        assert!(start.elapsed() < patience / 2);
    }

    /// Palabra por palabra lo que se les decía antes de que hubiera guías.
    #[test]
    fn a_un_motorola_y_a_un_pixel_se_les_dice_lo_de_siempre() {
        for name in ["motorola", "google"] {
            let brand = Brand::named(name).unwrap();
            for (why, text) in [
                (
                    Absent::DebuggingOff(brand),
                    "El celular está conectado, pero falta activar la depuración. En el celular, abre Ajustes (o Configuración) > Acerca del teléfono y toca siete veces «Número de compilación». Después, en Sistema > Opciones para desarrolladores, activa «Depuración por USB».",
                ),
                (
                    Absent::NoDriver(brand),
                    "Windows no tiene el controlador de este celular. Espera un minuto por si lo está instalando; si no cambia nada, instala el controlador USB del fabricante y vuelve a conectar el cable.",
                ),
            ] {
                assert_eq!(why.help(), Help { text, steps: &[] });
            }
            let blocked = CableError::InstallBlocked(brand);
            assert_eq!(blocked.help(), None);
            assert_eq!(
                blocked.to_string(),
                "El celular bloqueó la instalación. Desbloquéalo, repite y acepta el aviso que aparezca. Si no aparece ninguno, en Opciones para desarrolladores desactiva «Verificar aplicaciones por USB» o, si es Xiaomi, activa «Instalar vía USB»."
            );
        }
    }

    /// Quien prepara su primer celular no sabe que existe la depuración: se le dice antes de que conecte nada.
    #[test]
    fn sin_ningun_celular_ya_se_dice_todo_lo_que_hace_falta() {
        let help = Absent::NoData.help();
        assert!(help.text.contains("cable USB") && help.text.contains("depuración por USB"));
        assert_eq!(help.steps.len(), 3, "sin botones caben tres");
        assert!(help.steps[0].starts_with("Conecta el celular") && help.steps[0].contains("otro cable"));
        assert_eq!(help.steps[1..], *Brand::default().debugging());
    }

    #[test]
    fn a_los_demas_se_les_dan_los_pasos_de_su_marca() {
        let samsung = Brand::named("samsung").unwrap();
        let help = Absent::DebuggingOff(samsung).help();
        assert_eq!(help.text, "El celular está conectado, pero falta activar la depuración. Haz esto en él; si algo no aparece, búscalo con la lupa de Ajustes:");
        assert_eq!(help.steps, samsung.debugging());
        let help = CableError::InstallBlocked(samsung).help().unwrap();
        assert_eq!(
            (help.text, help.steps),
            ("El celular bloqueó la instalación. Haz esto:", samsung.install())
        );
        assert_eq!(Absent::DebuggingOff(Brand::default()).help().steps.len(), 2);
        // Sin controlador propio que recomendar, lo de siempre.
        assert!(Absent::NoDriver(Brand::default()).help().steps.is_empty());
    }

    #[test]
    fn insiste_con_un_celular_que_no_contesta() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut stuck = Stuck::default();
        assert_eq!(stuck.remedy("ZY22", at(0)), None);
        assert_eq!(stuck.remedy("ZY22", at(2_900)), None, "puede ser que aún esté arrancando");
        assert_eq!(stuck.returning(at(2_900)), None, "si desaparece ahora, es que lo desenchufaron");
        assert_eq!(stuck.remedy("ZY22", at(3_000)), Some(Remedy::Reconnect));
        assert_eq!(stuck.returning(at(7_900)).as_deref(), Some("ZY22"));
        assert_eq!(stuck.returning(at(8_000)), None);
        // Volvió, y sigue igual.
        assert_eq!(stuck.remedy("ZY22", at(7_900)), None);
        assert_eq!(stuck.remedy("ZY22", at(8_000)), Some(Remedy::OtherServer));
        assert_eq!(stuck.remedy("ZY22", at(13_000)), Some(Remedy::Reconnect));
        // Otro celular empieza de cero.
        assert_eq!(stuck.remedy("R58M", at(60_000)), None);
        assert_eq!(stuck.remedy("R58M", at(63_000)), Some(Remedy::Reconnect));
    }
}
