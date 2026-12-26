//! Lo que Android tiene que conceder. Cada cosa se comprueba leyéndola después de concederla.

use crate::adb::Output;
use crate::app::{component, is_component};
use crate::handset::{AppPermissions, AppState, Handset};
use crate::{said, Both, CableError, Check, Phone, Role, PACKAGE};
use mirror_proto::Language;
use serde::Serialize;

const INPUT_SERVICE: &str = "control.InputService";
const KEYBOARD: &str = "control.RemoteIme";
const ALERT_LISTENER: &str = "service.AlertListener";
const SERVICES: &str = "enabled_accessibility_services";
/// Lo que Android llama «pausar la app si no se usa»: la detiene y le quita los permisos.
const UNUSED: &str = "AUTO_REVOKE_PERMISSIONS_IF_UNUSED";
/// Android 13. Desde aquí las notificaciones necesitan permiso y el teclado propio ya no hace falta.
pub(crate) const TIRAMISU: u32 = 33;
/// Los permisos de Xiaomi no tienen nombre, solo número. Este es abrir una ventana sin estar a la vista.
const MIUI_WINDOWS: &str = "10021";
/// Abrirla con la pantalla bloqueada y, los otros dos, arrancar con el celular. El último es de HyperOS 2: en
/// los anteriores da un error y no hace falta.
const MIUI_OTHERS: [&str; 3] = ["10020", "10008", "10053"];

/// Lo que debe quedar listo en el celular.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Battery,
    SecureSettings,
    Capture,
    /// Abrir la ventana de captura sin que nadie toque el celular. Solo en Xiaomi.
    Windows,
    Notifications,
    Keyboard,
    Accessibility,
    /// Oírlo en el PC. Si falta, el celular está igual de listo: ver [`soundless`].
    Sound,
    Pairing,
    // Los tres siguientes, solo en un ayudante.
    /// Que siga en marcha aunque nadie la abra en meses.
    Unused,
    /// Que el televisor conserve la red al apagarse.
    Standby,
    /// Que la app sepa que es un ayudante.
    Helper,
}

const FOR_HELPERS: [Item; 4] = [Item::Helper, Item::Standby, Item::Battery, Item::Unused];
const PERMISSIONS: [Item; 7] = [
    Item::Accessibility,
    Item::Capture,
    Item::Windows,
    Item::Keyboard,
    Item::Notifications,
    Item::Battery,
    Item::SecureSettings,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Granted,
    /// Android se negó.
    Refused,
    /// Sin error, pero al leerlo sigue sin estar.
    Ignored,
}

pub(crate) type Grants = Vec<(Item, Outcome)>;

/// Concede todo lo que se puede conceder por adb. Lo que falle no detiene lo demás.
///
/// La batería va primero: al conceder la accesibilidad Android inicia la app, y desde Android 12
/// la cierra si arranca su servicio en segundo plano sin esa exención.
pub(crate) fn grant_all(phone: &Handset, about: &Phone, role: Role) -> Result<Grants, CableError> {
    let sdk = about.sdk;
    let mut grants = Vec::new();
    let mut note = |item, change: &Output, granted: bool| {
        let outcome = match granted {
            true => Outcome::Granted,
            false if change.refused() => Outcome::Refused,
            false => Outcome::Ignored,
        };
        grants.push((item, outcome));
    };

    let change = phone.shell(&["dumpsys", "deviceidle", "whitelist", &format!("+{PACKAGE}")])?;
    let list = phone.shell(&["dumpsys", "deviceidle", "whitelist"])?;
    note(Item::Battery, &change, list.out.lines().any(|line| line.split(',').nth(1) == Some(PACKAGE)));

    if role == Role::Helper {
        // Android detiene las apps que nadie abre en tres meses, y Google TV, en uno. A un ayudante no
        // lo abre nadie.
        let change = phone.shell(&["appops", "set", "--uid", PACKAGE, UNUSED, "ignore"])?;
        let mode = phone.shell(&["appops", "get", PACKAGE, UNUSED])?;
        note(Item::Unused, &change, op_mode(&mode.out, UNUSED) == Some("ignore"));
        let power = phone.shell(&["dumpsys", "power"])?;
        note(Item::Standby, &power, !sleeps_without_network(&power.out));
        return Ok(grants);
    }

    let mut runtime = vec![
        (Item::SecureSettings, "android.permission.WRITE_SECURE_SETTINGS"),
        // Slipcast no usa el micrófono: sin este permiso, Android tampoco deja pasar lo que suena.
        (Item::Sound, "android.permission.RECORD_AUDIO"),
    ];
    if sdk >= TIRAMISU {
        runtime.push((Item::Notifications, "android.permission.POST_NOTIFICATIONS"));
    }
    for (item, permission) in runtime {
        let change = phone.shell(&["pm", "grant", "--user", "current", PACKAGE, permission])?;
        let dump = phone.shell(&["dumpsys", "package", PACKAGE])?;
        note(item, &change, is_granted(&dump.out, permission));
    }

    let change = phone.shell(&["appops", "set", PACKAGE, "PROJECT_MEDIA", "allow"])?;
    let mode = phone.shell(&["appops", "get", PACKAGE, "PROJECT_MEDIA"])?;
    note(Item::Capture, &change, op_mode(&mode.out, "PROJECT_MEDIA") == Some("allow"));

    if sdk < TIRAMISU {
        let change = phone.shell(&["ime", "enable", &component(KEYBOARD)])?;
        let list = phone.shell(&["ime", "list", "-s"])?;
        note(Item::Keyboard, &change, list.out.lines().any(|line| is_component(line.trim(), KEYBOARD)));
    }

    // Para que instale su propia versión nueva. Si no se deja, se seguirá actualizando por cable. Android 11 cierra
    // la app al cambiarlo: después de ponerla en marcha sería tarde.
    phone.shell(&["appops", "set", PACKAGE, "REQUEST_INSTALL_PACKAGES", "allow"])?;
    if sdk >= TIRAMISU {
        lift_restriction(phone)?;
    }

    let mut list = phone.shell(&["settings", "get", "secure", SERVICES])?;
    let mut change = None;
    // Sin saber lo que había no se escribe: se apagarían los servicios de otras apps.
    if let Some(longer) = read_services(&list).and_then(with_ours) {
        change = Some(phone.shell(&["settings", "put", "secure", SERVICES, &longer])?);
        list = phone.shell(&["settings", "get", "secure", SERVICES])?;
    }
    let granted = read_services(&list).is_some_and(has_ours);
    note(Item::Accessibility, change.as_ref().unwrap_or(&list), granted);

    if about.brand.is_xiaomi() {
        let allow = |op| phone.shell(&["appops", "set", PACKAGE, op, "allow"]);
        let change = allow(MIUI_WINDOWS)?;
        for op in MIUI_OTHERS {
            allow(op)?;
        }
        let mode = phone.shell(&["appops", "get", PACKAGE, MIUI_WINDOWS])?;
        let name = format!("MIUIOP({MIUI_WINDOWS})");
        note(Item::Windows, &change, op_mode(&mode.out, &name) == Some("allow"));
    }
    Ok(grants)
}

/// Deja que una app que no viene de una tienda use la accesibilidad. Si no surte efecto se nota después, porque
/// no arranca.
pub(crate) fn lift_restriction(phone: &Handset) -> Result<(), CableError> {
    phone.shell(&["appops", "set", PACKAGE, "ACCESS_RESTRICTED_SETTINGS", "allow"]).map(drop)
}

/// Deja que la app lea las notificaciones, para enseñarlas en el PC. Solo si la persona ya lo encendió en el celular: lo
/// que dicen es suyo, y preparar el cable no es pedirlo. Si no surte efecto, la app se lo pide.
pub(crate) fn allow_alerts(phone: &Handset, app: &AppState) -> Result<(), CableError> {
    if app.wants_alerts == Some(true) {
        phone.shell(&["cmd", "notification", "allow_listener", &component(ALERT_LISTENER)])?;
    }
    Ok(())
}

/// `dumpsys package` escribe cada permiso como `nombre: granted=true, flags=[…]`.
fn is_granted(dump: &str, permission: &str) -> bool {
    let mut states = dump.lines().filter_map(|line| line.trim().strip_prefix(permission));
    states.any(|state| state.starts_with(": granted=true"))
}

/// El modo de todo el usuario de la app, si está fijado, manda sobre el del paquete.
fn op_mode<'a>(text: &'a str, op: &str) -> Option<&'a str> {
    let mode = |prefix: String| text.lines().find_map(|line| line.trim().strip_prefix(&prefix));
    let mode = mode(format!("Uid mode: {op}: ")).or_else(|| mode(format!("{op}: ")))?;
    mode.split(';').next().map(str::trim)
}

/// Desde Android 13, un televisor puede cortar la red a todas las apps mientras está apagado.
fn sleeps_without_network(dump: &str) -> bool {
    let Some((_, standby)) = dump.split_once("Low Power Standby Controller:") else { return false };
    let mut lines = standby.lines().map(str::trim);
    lines.find_map(|line| line.strip_prefix("mIsEnabled=")) == Some("true")
}

/// La lista tal como está en el celular. `None` si lo que contestó no es una lista.
fn read_services(output: &Output) -> Option<&str> {
    let text = output.out.trim();
    let is_entry =
        |entry: &str| entry.is_empty() || entry.contains('/') && !entry.contains(char::is_whitespace);
    match text {
        _ if !output.ok() => None,
        "null" => Some(""),
        _ => text.split(':').all(is_entry).then_some(text),
    }
}

fn has_ours(list: &str) -> bool {
    list.split(':').any(|entry| is_component(entry, INPUT_SERVICE))
}

/// La lista con nuestro servicio al final. `None` si ya estaba.
fn with_ours(list: &str) -> Option<String> {
    let others = list.trim_end_matches(':');
    match others {
        _ if has_ours(list) => None,
        "" => Some(component(INPUT_SERVICE)),
        _ => Some(format!("{others}:{}", component(INPUT_SERVICE))),
    }
}

impl AppState {
    /// Si la app lo tiene, o al menos no le falta. `None` si no dice nada de eso.
    fn has(&self, item: Item) -> Option<bool> {
        let AppPermissions { battery, secure_settings, capture, windows, notifications, ime, accessibility } =
            self.permissions;
        match item {
            Item::Battery => battery,
            Item::SecureSettings => secure_settings,
            Item::Capture => capture,
            Item::Windows => windows,
            Item::Notifications => notifications,
            Item::Keyboard => ime,
            Item::Accessibility if self.limit().is_some() => Some(true),
            Item::Accessibility => accessibility,
            Item::Helper => self.helper,
            Item::Sound | Item::Pairing | Item::Unused | Item::Standby => None,
        }
    }

    /// Lo que se le concedió y aún no tiene en marcha. Lo que el celular negó no va a llegar.
    pub fn pending<'a>(&'a self, grants: &'a Grants) -> impl Iterator<Item = Item> + 'a {
        let given = grants.iter().filter(|(_, outcome)| *outcome == Outcome::Granted);
        given.map(|(item, _)| *item).filter(|&item| self.has(item) == Some(false))
    }

    /// La Protección avanzada de Android 17 apaga la accesibilidad de apps como esta. La encendió la persona, así
    /// que no falta nada que arreglar.
    pub fn limit(&self) -> Option<Both> {
        let off = self.advanced_protection == Some(true) && self.permissions.accessibility != Some(true);
        off.then_some((
            "Este celular tiene activada la Protección avanzada de Android: podrás verlo desde el PC, pero no \
             manejarlo.",
            "This phone has Android's Advanced Protection turned on: you can view it from the PC, but not control it.",
        ))
    }
}

/// Qué decir si se podrá ver y manejar, pero no oír. No va con los demás problemas porque no impide usarlo.
pub(crate) fn soundless(grants: &Grants) -> Option<Both> {
    let missing = |(item, outcome): &(Item, Outcome)| *item == Item::Sound && *outcome != Outcome::Granted;
    grants.iter().any(missing).then_some((
        "Para oírlo también en el PC falta un permiso: en el celular, abre Ajustes > Aplicaciones > Slipcast > \
         Permisos > Micrófono y permítelo. Slipcast no usa el micrófono, pero Android lo pide para enviar el sonido.",
        "To hear it on the PC too, a permission is missing: on the phone, open Settings > Apps > Slipcast > \
         Permissions > Microphone and allow it. Slipcast doesn't use the microphone, but Android asks for it to send \
         the sound.",
    ))
}

/// El resultado de cada permiso. La última palabra es de la app, que es quien lo usa; lo leído
/// por adb vale si ella no dice nada.
pub(crate) fn checks(grants: &Grants, app: &AppState, about: &Phone, role: Role) -> Vec<Check> {
    let outcome = |item| grants.iter().find(|(granted, _)| *granted == item).map(|(_, outcome)| *outcome);
    let granted = |item| matches!(outcome(item), None | Some(Outcome::Granted));
    let fine = |item| app.has(item).unwrap_or(granted(item));
    let phone = |item| {
        let refused = !fine(item) && outcome(item) == Some(Outcome::Refused);
        // Con guía, lo de volver a intentarlo se dice una sola vez y para todos: ver `Report::blocked`.
        let again = refused && about.brand.grant(Language::current()).is_empty();
        Check { item, problem: (!fine(item)).then(|| advice(item, again)), refused }
    };
    let television = |item| Check {
        item,
        problem: (!fine(item)).then(|| said(television_advice(item)).into()),
        refused: false,
    };
    match role {
        // Lo que no se le dio porque no existe en su sistema no le falta.
        Role::Phone => PERMISSIONS
            .into_iter()
            .filter(|&item| item != Item::Windows || outcome(item).is_some())
            .map(phone)
            .collect(),
        Role::Helper => FOR_HELPERS.map(television).into(),
    }
}

/// Con los nombres que usa Google TV.
fn television_advice(item: Item) -> Both {
    match item {
        Item::Standby => (
            "El televisor se queda sin red al apagarse, y así no puede encender el PC. En él, abre Configuración > Sistema > Encendido y energía y permite la conexión de red en modo en espera.",
            "The TV loses its network connection when it turns off, so it can't turn on the PC. On it, open Settings > System > Power & Energy and allow the network connection in standby.",
        ),
        Item::Unused => (
            "El televisor puede detener Slipcast si pasa un mes sin que nadie lo abra. Ábrelo allí de vez en cuando.",
            "The TV may stop Slipcast if nobody opens it for a month. Open it there now and then.",
        ),
        Item::Helper => (
            "Slipcast está en el televisor como un celular más. Ábrelo allí, elige usarlo como ayudante y repite.",
            "Slipcast is on the TV as if it were another phone. Open it there, choose to use it as a helper, and try again.",
        ),
        _ => (
            "El televisor puede cerrar Slipcast para ahorrar energía. En él, abre Configuración > Aplicaciones > Acceso especial de apps > Optimización de energía y elige que Slipcast no se optimice.",
            "The TV may close Slipcast to save energy. On it, open Settings > Apps > Special app access, look for the energy or battery option, and choose not to optimize Slipcast.",
        ),
    }
}

/// `again`: explicar también cómo volver a intentarlo por cable.
fn advice(item: Item, again: bool) -> String {
    let by_hand = said(match item {
        Item::Accessibility => (
            "Falta el permiso para manejar el celular. En el celular, abre Ajustes > Accesibilidad > Slipcast y actívalo; si ya lo está, apágalo y enciéndelo otra vez.",
            "The permission to control the phone is missing. On the phone, open Settings > Accessibility > Slipcast and turn it on; if it's already on, turn it off and on again.",
        ),
        Item::Capture => (
            "Falta el permiso para mostrar la pantalla sin preguntar: el celular pedirá aceptarlo cuando quieras verlo desde el PC.",
            "The permission to show the screen without asking is missing: the phone will ask you to accept when you want to view it from the PC.",
        ),
        Item::Windows => (
            "Falta un permiso para ver el celular sin tocarlo. En él, abre Slipcast > Ajustes > Permisos y toca «Verlo sin tocar el celular».",
            "A permission to view the phone without touching it is missing. On it, open Slipcast > Settings > Permissions and tap “View it without touching the phone”.",
        ),
        Item::Keyboard => (
            "Falta el teclado con el que se escribe desde el PC. En el celular, abre Ajustes > Sistema > Idiomas y entrada > Teclado en pantalla y activa «Teclado del PC».",
            "The keyboard used to type from the PC is missing. On the phone, open Settings > System > Languages & input > On-screen keyboard and turn on “PC keyboard”.",
        ),
        Item::Notifications => (
            "Las notificaciones de Slipcast están apagadas. En el celular, abre Ajustes > Aplicaciones > Slipcast > Notificaciones y actívalas.",
            "Slipcast's notifications are off. On the phone, open Settings > Apps > Slipcast > Notifications and turn them on.",
        ),
        Item::Battery => (
            "El ahorro de batería puede cerrar Slipcast. En el celular, abre Ajustes > Aplicaciones > Slipcast > Batería y elige «Sin restricciones».",
            "Battery saving may close Slipcast. On the phone, open Settings > Apps > Slipcast > Battery and choose “Unrestricted”.",
        ),
        Item::SecureSettings => (
            "Falta el permiso para que Slipcast se repare solo: si el celular apaga la accesibilidad, habrá que volver a activarla a mano.",
            "The permission for Slipcast to repair itself is missing: if the phone turns off accessibility, you'll have to turn it on again by hand.",
        ),
        // Los demás no son permisos de un celular.
        _ => ("Falta unir el celular con este PC.", "The phone still has to be paired with this PC."),
    });
    if !again {
        return by_hand.into();
    }
    let retry = said((
        "Este celular no dejó concederlo por cable; para intentarlo otra vez, en Opciones para desarrolladores activa \
         «Depuración USB (ajustes de seguridad)» o desactiva «Supervisión de permisos».",
        "This phone didn't allow it over the cable; to try again, open Developer options and turn on “USB debugging \
         (Security settings)” or turn off “Permission monitoring”.",
    ));
    format!("{by_hand} {retry}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Brand;

    fn services(out: &str) -> Option<String> {
        read_services(&Output { code: 0, out: out.into(), err: String::new() }).map(Into::into)
    }

    #[test]
    fn reconoce_la_lista_de_accesibilidad() {
        assert_eq!(services("null\r\n").as_deref(), Some(""));
        assert_eq!(services("\r\n").as_deref(), Some(""));
        assert_eq!(services("a.b/.C$D:e/f.G\r\n").as_deref(), Some("a.b/.C$D:e/f.G"));
        assert_eq!(services("a/b::c/d:").as_deref(), Some("a/b::c/d:"));
        for not_a_list in
            ["cmd: Can't find service: settings", "Error", "a/b: c/d", "Permission denied: x/y z"]
        {
            assert_eq!(services(not_a_list), None, "{not_a_list}");
        }
    }

    #[test]
    fn amplia_la_lista_sin_repetir() {
        let ours = component(INPUT_SERVICE);
        assert_eq!(with_ours("").as_ref(), Some(&ours));
        assert_eq!(with_ours("a/b:").unwrap(), format!("a/b:{ours}"));
        assert_eq!(with_ours(&format!("a/b:{ours}:c/d")), None);
    }

    #[test]
    fn lee_los_permisos_concedidos() {
        let dump = "    requested permissions:\n      android.permission.CAMERA\n      android.permission.CAMERA_EXTRA: granted=true\n\
                    \x20     android.permission.POST: granted=false, flags=[ X]\r\n      android.permission.SEND: granted=true, flags=[ X]\r\n";
        assert!(is_granted(dump, "android.permission.SEND"));
        assert!(!is_granted(dump, "android.permission.POST"));
        assert!(!is_granted(dump, "android.permission.CAMERA"));
    }

    #[test]
    fn lee_el_modo_de_captura() {
        let is_allowed = |text| op_mode(text, "PROJECT_MEDIA") == Some("allow");
        assert!(is_allowed("PROJECT_MEDIA: allow\r\n"));
        assert!(is_allowed("PROJECT_MEDIA: allow; time=+3m2s118ms ago; duration=+12s\n"));
        assert!(!is_allowed("No operations.\nDefault mode: ignore\n"));
        assert!(!is_allowed("Uid mode: PROJECT_MEDIA: ignore\nPROJECT_MEDIA: allow\n"));
        assert!(is_allowed("Uid mode: PROJECT_MEDIA: allow\nPROJECT_MEDIA: ignore\n"));
        assert_eq!(op_mode("Uid mode: X: ignore\r\n", "X"), Some("ignore"));
        assert_eq!(op_mode("Uid mode: XY: ignore\r\n", "X"), None);
        // Los de Xiaomi, sin nombre.
        assert_eq!(op_mode("MIUIOP(10021): allow; time=+1h2m ago\r\n", "MIUIOP(10021)"), Some("allow"));
        assert_eq!(op_mode("MIUIOP(10021): ignore\r\n", "MIUIOP(10021)"), Some("ignore"));
    }

    /// Como lo escribe `LowPowerStandbyController.dump` de Android 14, al final de `dumpsys power`.
    #[test]
    fn sabe_si_el_televisor_se_queda_sin_red_al_apagarse() {
        let dump = |enabled: &str| {
            format!(
                "POWER MANAGER (dumpsys power)\r\n  mIsEnabled=true\r\n\r\nLow Power Standby Controller:\r\n  \
                 mIsActive=false\r\n  mIsEnabled={enabled}\r\n  mSupportedConfig=true\r\n"
            )
        };
        assert!(sleeps_without_network(&dump("true")));
        assert!(!sleeps_without_network(&dump("false")));
        assert!(!sleeps_without_network("POWER MANAGER (dumpsys power)\r\n  mIsEnabled=true\r\n"));
        assert!(!sleeps_without_network(""));
    }

    #[test]
    fn la_app_tiene_la_ultima_palabra() {
        let grants = vec![(Item::Battery, Outcome::Granted), (Item::Capture, Outcome::Ignored)];
        let permissions =
            AppPermissions { battery: Some(false), accessibility: Some(true), ..AppPermissions::default() };
        let app = AppState { permissions, ..AppState::default() };
        let about = Phone {
            serial: "ZY22".into(),
            model: "moto g(60)".into(),
            android: "14".into(),
            sdk: 34,
            brand: Brand::default(),
        };
        let checks = checks(&grants, &app, &about, Role::Phone);
        let fine = |item| checks.iter().find(|c| c.item == item).unwrap().problem.is_none();
        assert!(!fine(Item::Battery), "adb lo dio por concedido, pero la app no lo tiene");
        assert!(!fine(Item::Capture), "la app no dice nada: vale lo leído por adb");
        assert!(fine(Item::Accessibility) && fine(Item::Notifications));
    }
}
