//! Los avisos de Windows: los de la propia app, los de lo que llega de un celular y sus notificaciones.
//!
//! Cada uno lleva un grupo y un nombre, para sustituirlo o retirarlo después, y qué hacer con cada clic. El clic no lo
//! cuenta el aviso, que puede llevar horas en el centro de notificaciones: Windows llama a [`ACTIVATOR`], que el
//! instalador deja apuntado en el registro y en el acceso directo, y si hace falta abre antes la app.
//!
//! Lo que dice la notificación de un celular es de la persona: aquí no se anota nunca, tampoco al fallar.

use mirror_proto::signal::Alert;
use mirror_proto::{say, DeviceId, Language};
use std::collections::{BTreeSet, VecDeque};
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::{implement, Error, IUnknown, Interface, Ref, Result, BOOL, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Data::Xml::Dom::{IXmlNode, XmlDocument, XmlElement};
use windows::Foundation::{DateTime, IReference, PropertyValue};
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER};
use windows::Win32::System::Com::{
    CoIncrementMTAUsage, CoInitializeEx, CoRegisterClassObject, CoUninitialize, IClassFactory,
    IClassFactory_Impl, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, REGCLS_MULTIPLEUSE,
};
use windows::Win32::System::RemoteDesktop::{
    WTSActive, WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SESSION,
    WTS_SESSIONSTATE_LOCK,
};
use windows::Win32::UI::Notifications::{
    INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA,
};
use windows::UI::Notifications::{
    NotificationMirroring, NotificationSetting, ToastNotification, ToastNotificationHistory,
    ToastNotificationManager,
};

/// Con este número llama Windows a la app cuando la persona pulsa un aviso. El mismo que en `mirror_setup::names`.
const ACTIVATOR: GUID = GUID::from_u128(0x110f7eca_1db2_4c73_823e_66574429a37f);
/// Sin instalar, Windows no conoce a la app y no enseñaría nada: en desarrollo salen a nombre de PowerShell, y los
/// clics no llegan.
const POWERSHELL: &str = r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";

/// Los de la propia app.
const OWN: &str = "slipcast";
/// Los de lo que envió un celular.
const RECEIVED: &str = "recibido";
/// Los de lo que se grabó.
const FILMED: &str = "video";
/// Delante del celular: cada uno tiene su grupo.
const PHONE: &str = "celular-";

/// Lo que cuenta la propia app deja de ser verdad enseguida.
const BRIEF: Duration = Duration::from_secs(5 * 60);
/// Lo demás espera a que la persona vuelva, pero no hasta el día siguiente.
const LONG: Duration = Duration::from_secs(12 * 3600);
/// De cuántos avisos se recuerda dónde quedó aquello de lo que hablan.
const PLACES: usize = 20;

/// Lo que se puede pedir desde un aviso. Viaja en él como texto, y cualquier programa de la persona puede llamar a la app
/// con otro: solo valen estas órdenes, y ninguna lleva una ruta ni una dirección.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Action {
    /// Abrir Slipcast.
    #[default]
    Open,
    /// Ver ese celular.
    ViewPhone(DeviceId),
    /// Abrir la carpeta de lo que llegó: el número que dio [`Toaster::remember`].
    ShowFolder(u32),
    /// Lo mismo con la de lo que se grabó.
    ShowVideo(u32),
}

impl Action {
    fn order(self) -> String {
        match self {
            Self::Open => "abrir".into(),
            Self::ViewPhone(id) => format!("ver:{id}"),
            Self::ShowFolder(which) => format!("carpeta:{which}"),
            Self::ShowVideo(which) => format!("video:{which}"),
        }
    }

    fn parse(order: &str) -> Option<Self> {
        match order.split_once(':') {
            None => (order == "abrir").then_some(Self::Open),
            Some(("ver", id)) => id.parse().ok().map(Self::ViewPhone),
            Some(("carpeta", which)) => which.parse().ok().map(Self::ShowFolder),
            Some(("video", which)) => which.parse().ok().map(Self::ShowVideo),
            Some(_) => None,
        }
    }
}

#[derive(Clone, Default)]
pub struct Toast {
    /// Otro con el mismo grupo y el mismo nombre lo sustituye. Windows admite hasta 64 letras en cada uno.
    pub group: String,
    pub tag: String,
    pub title: String,
    pub body: String,
    /// De quién es, debajo y en letra pequeña.
    pub attribution: String,
    /// Lo que hace pulsarlo, y lo que hacen sus botones.
    pub click: Action,
    pub buttons: Vec<(String, Action)>,
    /// Al centro de notificaciones, sin cartel ni sonido.
    pub quiet: bool,
    /// Cuánto se queda ahí si la persona no lo quita.
    pub life: Duration,
    /// Si no vale después de reiniciar el PC.
    pub until_reboot: bool,
}

impl Toast {
    /// Uno de la propia app.
    pub fn own(title: &str, body: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        title.hash(&mut hasher);
        Self {
            group: OWN.into(),
            tag: format!("{:016x}", hasher.finish()),
            title: title.into(),
            body: body.into(),
            life: BRIEF,
            ..Self::default()
        }
    }

    /// La notificación de una app de ese celular, que se llama `from`.
    pub fn phone_alert(id: DeviceId, from: &str, alert: &Alert, quiet: bool) -> Self {
        let app = alert.app.trim();
        // Las hay sin título, y hasta sin nada: al menos dicen de qué app son.
        let (title, body) = match (alert.title.trim(), alert.text.trim()) {
            ("", "") => (if app.is_empty() { from } else { app }, ""),
            ("", text) => (text, ""),
            both => both,
        };
        Self {
            group: phone_group(id),
            tag: phone_tag(alert.key),
            title: title.into(),
            body: body.into(),
            attribution: if app.is_empty() { from.into() } else { format!("{app} · {from}") },
            click: Action::Open,
            buttons: vec![(say!(Language::current(), "Ver celular", "View phone"), Action::ViewPhone(id))],
            quiet,
            life: LONG,
            // Mientras el PC está apagado, el celular no puede decir que ya no está.
            until_reboot: true,
        }
    }

    /// Llegaron `count` archivos de ese celular. `which`: lo que dio [`Toaster::remember`] con la ruta del último.
    pub fn files_received(from: &str, count: u32, which: u32) -> Self {
        let (title, body) = batch(Language::current(), from, count);
        Self { title, body, ..Self::received() }.leading_to(Action::ShowFolder(which))
    }

    /// Se guardó lo que se estaba grabando, o qué pasó. `which`: lo que dio [`Toaster::remember`] con la ruta, si quedó
    /// algo grabado.
    pub fn video(problem: Option<&str>, which: Option<u32>) -> Self {
        let language = Language::current();
        let title = match problem {
            None => language.pick("Video guardado", "Video saved"),
            Some(_) => language.pick("Problema al grabar el video", "Problem recording the video"),
        };
        let place =
            language.pick("Está en Videos, carpeta Slipcast.", "It's in Videos, in the Slipcast folder.");
        let body = problem.unwrap_or(place).into();
        let toast = Self {
            group: FILMED.into(),
            tag: "problema".into(),
            title: title.into(),
            body,
            life: LONG,
            ..Self::default()
        };
        match which {
            Some(which) => toast.leading_to(Action::ShowVideo(which)),
            None => toast,
        }
    }

    /// Pulsarlo abre esa carpeta, y su botón también. Cada uno tiene la suya: no sustituye al anterior.
    fn leading_to(self, folder: Action) -> Self {
        let button = (say!(Language::current(), "Abrir carpeta", "Open folder"), folder);
        Self { tag: folder.order(), click: folder, buttons: vec![button], ..self }
    }

    /// Ese celular dejó un texto en el portapapeles. El siguiente lo sustituye, como en el portapapeles.
    pub fn text_received(from: &str) -> Self {
        let language = Language::current();
        Self {
            tag: "texto".into(),
            title: say!(language, "{from} envió un texto", "{from} sent some text"),
            body: say!(
                language,
                "Ya está copiado: pégalo donde quieras.",
                "It's already copied: paste it wherever you like."
            ),
            ..Self::received()
        }
    }

    fn received() -> Self {
        Self { group: RECEIVED.into(), life: LONG, ..Self::default() }
    }
}

/// Qué se dice de una tanda de archivos.
fn batch(language: Language, from: &str, count: u32) -> (String, String) {
    let (title, body) = if count == 1 {
        (
            say!(language, "{from} envió un archivo", "{from} sent a file"),
            language
                .pick("Está en Descargas, carpeta Slipcast.", "It's in Downloads, in the Slipcast folder."),
        )
    } else {
        (
            say!(language, "{from} envió {count} archivos", "{from} sent {count} files"),
            language.pick(
                "Están en Descargas, carpeta Slipcast.",
                "They're in Downloads, in the Slipcast folder.",
            ),
        )
    };
    (title, body.into())
}

fn phone_group(id: DeviceId) -> String {
    format!("{PHONE}{id}")
}

fn phone_tag(key: u64) -> String {
    format!("{key:016x}")
}

/// Pone y quita los avisos. Todo lo que hace puede esperar un momento a Windows.
pub struct Toaster {
    app: HSTRING,
    /// Dónde quedó lo que llegó y lo que se grabó, por su número. Solo aquí, y no en el aviso: ver [`Action`].
    places: VecDeque<(u32, PathBuf)>,
    last_place: u32,
    /// Ya se retiraron los que puso la app la vez anterior.
    started: bool,
    /// Ya se anotó que no salen: con cada notificación del celular se llenaría el registro.
    complained: bool,
}

impl Toaster {
    /// `identifier`: el de la app en su configuración, que es también el de su acceso directo.
    pub fn new(identifier: &str) -> Self {
        let app = if cfg!(debug_assertions) { POWERSHELL } else { identifier };
        // Los avisos duran más que la app. Contando desde cero, uno de ayer abriría la carpeta de lo de hoy.
        let last_place = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as u32;
        Self { app: app.into(), places: VecDeque::new(), last_place, started: false, complained: false }
    }

    /// Los que puso la app la vez anterior ya no dicen la verdad: la versión que anunciaban quizá es esta. Se espera a
    /// tener algo que hacer: al iniciar sesión, Windows puede tardar en atender esto, y la bandeja no debe esperar.
    fn start(&mut self) {
        if !std::mem::replace(&mut self.started, true) {
            self.clear(OWN);
        }
    }

    pub fn show(&mut self, toast: &Toast) {
        self.start();
        match self.try_show(toast) {
            Ok(()) => self.complained = false,
            Err(e) if !std::mem::replace(&mut self.complained, true) => {
                log::warn!("no se pudo mostrar un aviso de Windows: {e}");
            }
            Err(_) => {}
        }
    }

    fn try_show(&self, toast: &Toast) -> Result<()> {
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&self.app)?;
        // Antes del primero, Windows todavía no conoce a la app y no sabe decirlo.
        let setting = notifier.Setting().unwrap_or(NotificationSetting::Enabled);
        if setting != NotificationSetting::Enabled {
            return Err(Error::new(E_FAIL, "la persona o el equipo los tienen apagados para Slipcast"));
        }
        notifier.Show(&notification(toast)?)
    }

    /// Retira uno. Si no está, no pasa nada.
    pub fn remove(&self, group: &str, tag: &str) {
        self.tidy(|history| history.RemoveGroupedTagWithId(&tag.into(), &group.into(), &self.app));
    }

    /// Retira los de un grupo.
    pub fn clear(&self, group: &str) {
        self.tidy(|history| history.RemoveGroupWithId(&group.into(), &self.app));
    }

    /// Retira la notificación de ese celular que tenía esa clave.
    pub fn remove_alert(&self, id: DeviceId, key: u64) {
        self.remove(&phone_group(id), &phone_tag(key));
    }

    /// Retira las notificaciones de los celulares que no estén aquí, también las que ya estaban al abrir la app.
    pub fn keep_alerts(&mut self, phones: &[DeviceId]) {
        self.start();
        let kept: Vec<String> = phones.iter().copied().map(phone_group).collect();
        self.tidy(|history| {
            let mut gone = BTreeSet::new();
            for toast in history.GetHistoryWithId(&self.app)? {
                let group = toast.Group()?.to_string();
                if group.starts_with(PHONE) && !kept.contains(&group) {
                    gone.insert(group);
                }
            }
            gone.iter().try_for_each(|group| history.RemoveGroupWithId(&group.into(), &self.app))
        });
    }

    fn tidy(&self, work: impl FnOnce(&ToastNotificationHistory) -> Result<()>) {
        // Así dice Windows también que no había ninguno, o que esta app no ha enseñado nunca nada.
        if let Err(e) = ToastNotificationManager::History().and_then(|history| work(&history)) {
            log::debug!("Windows no retiró ningún aviso: {e}");
        }
    }

    /// Recuerda dónde quedó algo que llegó o se grabó, y devuelve el número con que lo nombra su aviso.
    pub fn remember(&mut self, path: PathBuf) -> u32 {
        self.last_place = self.last_place.wrapping_add(1);
        if self.places.len() >= PLACES {
            self.places.pop_front();
        }
        self.places.push_back((self.last_place, path));
        self.last_place
    }

    /// `None` si el aviso es de antes de abrir la app, o ya hubo muchos después.
    pub fn place(&self, which: u32) -> Option<&Path> {
        self.places.iter().find(|(number, _)| *number == which).map(|(_, path)| path.as_path())
    }
}

fn notification(toast: &Toast) -> Result<ToastNotification> {
    let made = ToastNotification::CreateToastNotification(&content(toast)?)?;
    made.SetGroup(&toast.group.as_str().into())?;
    made.SetTag(&toast.tag.as_str().into())?;
    made.SetSuppressPopup(toast.quiet)?;
    made.SetExpirationTime(&expiry(SystemTime::now() + toast.life)?)?;
    made.SetExpiresOnReboot(toast.until_reboot)?;
    // Lo que venía de un celular no tiene por qué seguir a los demás equipos de su cuenta de Microsoft.
    made.SetNotificationMirroring(NotificationMirroring::Disabled)?;
    Ok(made)
}

fn expiry(at: SystemTime) -> Result<IReference<DateTime>> {
    /// De 1601 a 1970, en los pasos de 100 ns con que cuenta Windows.
    const EPOCH: i64 = 116_444_736_000_000_000;
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let time = DateTime { UniversalTime: EPOCH + (since.as_nanos() / 100) as i64 };
    PropertyValue::CreateDateTime(time)?.cast()
}

/// Pieza a pieza y nunca pegando texto: lo que dice lo escribió otra app, quizá con lo que le mandó un desconocido.
fn content(toast: &Toast) -> Result<XmlDocument> {
    let document = XmlDocument::new()?;
    let add = |parent: &IXmlNode, name: &str, attributes: &[(&str, &str)], text: &str| -> Result<IXmlNode> {
        let element: XmlElement = document.CreateElement(&name.into())?;
        for (name, value) in attributes {
            element.SetAttribute(&(*name).into(), &(*value).into())?;
        }
        if !text.is_empty() {
            element.AppendChild(&document.CreateTextNode(&text.into())?)?;
        }
        parent.AppendChild(&element)
    };
    let root = add(&document.cast()?, "toast", &[("launch", &toast.click.order())], "")?;
    let visual = add(&root, "visual", &[], "")?;
    let binding = add(&visual, "binding", &[("template", "ToastGeneric")], "")?;
    let lines: [(&[(&str, &str)], &str); 3] =
        [(&[], &toast.title), (&[], &toast.body), (&[("placement", "attribution")], &toast.attribution)];
    for (attributes, text) in lines {
        let text = plain(text);
        if !text.is_empty() {
            add(&binding, "text", attributes, &text)?;
        }
    }
    if !toast.buttons.is_empty() {
        let actions = add(&root, "actions", &[], "")?;
        for (label, action) in &toast.buttons {
            add(&actions, "action", &[("content", label), ("arguments", &action.order())], "")?;
        }
    }
    if toast.quiet {
        add(&root, "audio", &[("silent", "true")], "")?;
    }
    Ok(document)
}

/// Sin lo que XML no admite: con un solo carácter de esos, Windows no enseñaría el aviso.
fn plain(text: &str) -> String {
    let allowed = |c: &char| !matches!(c, '\u{FFFE}' | '\u{FFFF}');
    let spaced = |c: char| if c.is_control() && c != '\n' { ' ' } else { c };
    text.chars().filter(allowed).map(spaced).collect::<String>().trim().to_owned()
}

/// Si la persona tiene delante esta sesión de Windows, y sin bloquear. El servicio ya lo miró antes de mandar una
/// notificación, pero ha podido cambiar desde entonces. Si Windows no lo dice, es que no.
pub fn is_on_view() -> bool {
    let (mut buffer, mut size) = (PWSTR::null(), 0);
    unsafe {
        let asked =
            WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut size);
        if asked.is_err() || buffer.is_null() {
            return false;
        }
        let info = (size as usize >= size_of::<WTSINFOEXW>())
            .then(|| buffer.0.cast::<WTSINFOEXW>().read_unaligned())
            .filter(|info| info.Level == 1)
            .map(|info| info.Data.WTSInfoExLevel1);
        WTSFreeMemory(buffer.0.cast());
        info.is_some_and(|info| {
            info.SessionState == WTSActive && info.SessionFlags != WTS_SESSIONSTATE_LOCK as i32
        })
    }
}

type Answer = Arc<dyn Fn(Action) + Send + Sync>;

/// Desde ahora, los clics en los avisos llegan a `answer`, también los de antes de abrir la app. La llama un hilo de
/// COM: debe volver enseguida.
pub fn answer_clicks(answer: impl Fn(Action) + Send + Sync + 'static) {
    // La de verdad puede estar abierta a la vez, y se quedaría sin los suyos.
    if cfg!(debug_assertions) {
        return;
    }
    if let Err(e) = register(ACTIVATOR, Arc::new(answer)) {
        log::error!("pulsar un aviso no hará nada: {e}");
    }
}

fn register(id: GUID, answer: Answer) -> Result<()> {
    // En un hilo que atienda sin cola de mensajes: con la del hilo de la ventana, un clic esperaría a que esta termine lo
    // que esté haciendo.
    let registered = std::thread::spawn(move || unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let done = CoIncrementMTAUsage().and_then(|_| {
            // Lo primero mantiene vivo a quien atiende cuando este hilo termine. Hasta que termine la app, no se quita.
            let factory: IClassFactory = Factory(answer).into();
            CoRegisterClassObject(&id, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)
        });
        CoUninitialize();
        done.map(drop)
    });
    registered.join().unwrap_or_else(|_| Err(E_FAIL.into()))
}

#[implement(IClassFactory)]
struct Factory(Answer);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        wanted: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        if object.is_null() || wanted.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: COM da un sitio donde dejarlo, y se acaba de mirar que no falte.
        unsafe { object.write(std::ptr::null_mut()) };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let activator: INotificationActivationCallback = Activator(self.0.clone()).into();
        // SAFETY: los dos punteros son los que dio COM.
        unsafe { activator.query(wanted, object) }.ok()
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        // La app no se cierra porque nadie la use: vive en la bandeja.
        Ok(())
    }
}

#[implement(INotificationActivationCallback)]
struct Activator(Answer);

impl INotificationActivationCallback_Impl for Activator_Impl {
    fn Activate(
        &self,
        _: &PCWSTR,
        order: &PCWSTR,
        _: *const NOTIFICATION_USER_INPUT_DATA,
        _: u32,
    ) -> Result<()> {
        // SAFETY: Windows lo da terminado en cero, o nulo si el aviso no traía ninguna.
        let order =
            if order.is_null() { String::new() } else { unsafe { order.to_string() }.unwrap_or_default() };
        match Action::parse(&order) {
            Some(action) => (self.0)(action),
            None => log::warn!("alguien llamó a los avisos de la app con una orden que no es suya"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows::Win32::System::Com::CoCreateInstance;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    const ID: DeviceId = DeviceId([1; 16]);

    fn alert(title: &str, text: &str) -> Alert {
        let (title, text) = (title.into(), text.into());
        Alert { key: 77, package: "com.x".into(), app: "Mensajes".into(), title, text }
    }

    fn xml(toast: &Toast) -> String {
        content(toast).unwrap().GetXml().unwrap().to_string()
    }

    #[test]
    fn la_notificacion_de_un_celular_dice_de_que_app_y_de_quien_es() {
        let toast = Toast::phone_alert(ID, "moto g60", &alert("Ana", "Ya voy"), false);
        let expected = format!(
            "<toast launch=\"abrir\"><visual><binding template=\"ToastGeneric\"><text>Ana</text><text>Ya voy</text>\
             <text placement=\"attribution\">Mensajes · moto g60</text></binding></visual>\
             <actions><action content=\"Ver celular\" arguments=\"ver:{ID}\"/></actions></toast>"
        );
        assert_eq!(xml(&toast), expected);
        // Sin cartel tampoco suena.
        let quiet = xml(&Toast { quiet: true, ..toast });
        assert_eq!(quiet, expected.replace("</toast>", "<audio silent=\"true\"/></toast>"));
    }

    #[test]
    fn la_que_viene_incompleta_dice_lo_que_tiene() {
        let told = |app: &str, title: &str, text: &str| {
            let toast =
                Toast::phone_alert(ID, "moto g60", &Alert { app: app.into(), ..alert(title, text) }, false);
            (toast.title, toast.body, toast.attribution)
        };
        let row = |title: &str, body: &str, from: &str| (title.to_owned(), body.to_owned(), from.to_owned());
        assert_eq!(told("Reloj", " ", "Alarma"), row("Alarma", "", "Reloj · moto g60"));
        assert_eq!(told("Reloj", "Alarma", ""), row("Alarma", "", "Reloj · moto g60"));
        assert_eq!(told("Reloj", "", ""), row("Reloj", "", "Reloj · moto g60"));
        assert_eq!(told("", "", ""), row("moto g60", "", "moto g60"));
    }

    /// Lo que escribe otro no puede añadir un botón, cambiar qué hace un clic ni dejar el aviso sin salir.
    #[test]
    fn lo_que_escribe_otro_es_solo_texto() {
        let evil =
            "</text></binding></visual><actions><action content=\"x\" arguments=\"carpeta:1\"/></actions>";
        let toast = Toast::phone_alert(
            ID,
            "\"&<b>",
            &alert(evil, "a\u{0}b\u{1B}c\nd\u{FFFF}\u{FFFE} 🙂 & ]]>"),
            true,
        );
        let document = content(&toast).unwrap();
        let count = |name: &str| document.GetElementsByTagName(&name.into()).unwrap().Length().unwrap();
        assert_eq!((count("text"), count("action"), count("actions")), (3, 1, 1));
        // Windows lo lee del texto, así que tiene que poder volver a leerse igual.
        let again = XmlDocument::new().unwrap();
        again.LoadXml(&document.GetXml().unwrap()).unwrap();
        let read = |at: u32| {
            let node = again.GetElementsByTagName(&"text".into()).unwrap().Item(at).unwrap();
            node.InnerText().unwrap().to_string()
        };
        assert_eq!([read(0), read(1)], [evil, "a b c\nd 🙂 & ]]>"]);
        assert_eq!(read(2), "Mensajes · \"&<b>");
    }

    #[test]
    fn lo_que_llega_dice_cuanto_y_abre_su_carpeta() {
        let mut toaster = Toaster::new("x");
        let first = toaster.remember(r"C:\Users\Ana\Downloads\Slipcast\foto.jpg".into());
        let many = Toast::files_received("moto g60", 3, first);
        let xml = xml(&many);
        let order = format!("carpeta:{first}");
        assert!(xml.contains(&format!("launch=\"{order}\"")), "{xml}");
        assert!(xml.contains(&format!("content=\"Abrir carpeta\" arguments=\"{order}\"")), "{xml}");
        assert!(!xml.contains("Ana"), "la ruta no viaja en el aviso: {xml}");

        let next = toaster.remember("otra".into());
        assert_ne!(Toast::files_received("moto g60", 3, next).tag, many.tag, "cada tanda tiene el suyo");
        assert_eq!(toaster.place(next), Some(Path::new("otra")));
        for _ in 0..PLACES {
            toaster.remember("más".into());
        }
        assert_eq!((toaster.place(first), toaster.place(next), toaster.places.len()), (None, None, PLACES));

        let text = Toast::text_received("moto g60");
        assert_eq!((&*text.title, text.click), ("moto g60 envió un texto", Action::Open));
    }

    #[test]
    fn el_de_un_video_abre_la_carpeta_de_lo_grabado() {
        let saved = xml(&Toast::video(None, Some(7)));
        assert!(saved.contains("Video guardado") && saved.contains("launch=\"video:7\""), "{saved}");
        assert!(saved.contains("content=\"Abrir carpeta\" arguments=\"video:7\""), "{saved}");
        // Con el disco lleno también quedó algo, y es lo que se quiere ver.
        let cut = xml(&Toast::video(Some("Casi no queda espacio."), Some(8)));
        assert!(
            cut.contains("Problema") && cut.contains("Casi no queda") && cut.contains("video:8"),
            "{cut}"
        );
        // Quien bloqueó el PC y se fue los lee al volver.
        assert_eq!([Toast::video(None, Some(7)).life, Toast::video(Some("x"), Some(8)).life], [LONG; 2]);
        // Sin nada grabado no hay carpeta que abrir.
        let nothing = xml(&Toast::video(Some("No se grabó nada."), None));
        assert!(nothing.contains("launch=\"abrir\"") && !nothing.contains("<action"), "{nothing}");
    }

    /// Un aviso sigue ahí aunque la app se cierre y se vuelva a abrir.
    #[test]
    fn el_numero_de_un_aviso_de_antes_no_abre_lo_de_ahora() {
        let mut toaster = Toaster::new("x");
        let now = toaster.remember("lo de ahora".into());
        // Con los números de siempre, el primero de cada vez sería el mismo.
        assert!(now > PLACES as u32 && (1..=PLACES as u32).all(|old| toaster.place(old).is_none()));
    }

    #[test]
    fn una_tanda_se_cuenta_bien_en_los_dos_idiomas() {
        let said = |language, count| {
            let (title, body) = batch(language, "moto g60", count);
            format!("{title}. {body}")
        };
        for (language, count, expected) in [
            (Language::Es, 1, "moto g60 envió un archivo. Está en Descargas, carpeta Slipcast."),
            (Language::Es, 3, "moto g60 envió 3 archivos. Están en Descargas, carpeta Slipcast."),
            (Language::En, 1, "moto g60 sent a file. It's in Downloads, in the Slipcast folder."),
            (Language::En, 3, "moto g60 sent 3 files. They're in Downloads, in the Slipcast folder."),
        ] {
            assert_eq!(said(language, count), expected);
        }
    }

    #[test]
    fn solo_se_atienden_ordenes_conocidas() {
        for action in [Action::Open, Action::ViewPhone(ID), Action::ShowFolder(7), Action::ShowVideo(7)] {
            assert_eq!(Action::parse(&action.order()), Some(action));
        }
        for order in
            ["", "Abrir", "abrir:", "ver:", "ver:otra-cosa", "carpeta:-1", r"video:C:\Windows", "https://x"]
        {
            assert_eq!(Action::parse(order), None, "{order}");
        }
    }

    /// Windows corta o rechaza los nombres más largos.
    #[test]
    fn los_nombres_caben() {
        let toast = Toast::phone_alert(ID, "x", &Alert { key: u64::MAX, ..alert("a", "b") }, false);
        assert!(toast.group.len() <= 64 && toast.tag.len() <= 64);
        assert_ne!(phone_group(ID), phone_group(DeviceId([2; 16])));
        // El mismo aviso de la app se sustituye, y otro no.
        assert_eq!(Toast::own("a", "b").tag, Toast::own("a", "c").tag);
        assert_ne!(Toast::own("a", "b").tag, Toast::own("b", "b").tag);
    }

    /// En Windows, quien avisa del clic es otro programa. Aquí hace de él otra copia de esta prueba, con un número que no
    /// es el de la app: si Slipcast está abierto en este PC, ni se entera.
    #[test]
    fn un_clic_llega_desde_otro_programa() {
        let id = GUID::new().unwrap();
        let (tx, clicks) = unbounded();
        register(id, Arc::new(move |action| _ = tx.send(action))).unwrap();
        let other = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "toast::tests::pulsa_desde_fuera", "--ignored", "--nocapture"])
            .env(CLICKED, format!("{:x}", id.to_u128()))
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .unwrap();
        assert!(other.status.success(), "{}", String::from_utf8_lossy(&other.stderr));
        let heard: Vec<Action> = clicks.try_iter().collect();
        assert_eq!(heard, [Action::ViewPhone(ID), Action::Open], "lo desconocido no llega, y no rompe nada");
    }

    const CLICKED: &str = "MIRROR_ACTIVADOR";

    #[test]
    #[ignore = "la lanza `un_clic_llega_desde_otro_programa`"]
    fn pulsa_desde_fuera() {
        let Ok(id) = std::env::var(CLICKED) else { return };
        let id = GUID::from_u128(u128::from_str_radix(&id, 16).unwrap());
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
            let activator: INotificationActivationCallback =
                CoCreateInstance(&id, None, CLSCTX_LOCAL_SERVER).unwrap();
            for order in [&*Action::ViewPhone(ID).order(), r"carpeta:C:\Windows", "abrir"] {
                activator.Activate(&HSTRING::from("app"), &HSTRING::from(order), &[]).unwrap();
            }
        }
    }

    /// Con Windows de verdad, a nombre de PowerShell. Va directo al centro de notificaciones, sin cartel ni sonido, y se
    /// retira al momento.
    #[test]
    #[ignore = "pone un aviso en el centro de notificaciones de este PC durante un instante"]
    fn windows_lo_guarda_y_lo_retira() {
        struct Clean(DeviceId);
        impl Drop for Clean {
            fn drop(&mut self) {
                Toaster::new("x").clear(&phone_group(self.0));
            }
        }
        let id = DeviceId(GUID::new().unwrap().to_u128().to_le_bytes());
        let _clean = Clean(id);
        let mut toaster = Toaster::new("x");
        let app = toaster.app.clone();
        let there = || {
            let all = ToastNotificationManager::History().unwrap().GetHistoryWithId(&app).unwrap();
            let mine = all.into_iter().filter(|toast| toast.Group().unwrap() == *phone_group(id));
            mine.map(|toast| toast.Tag().unwrap().to_string()).collect::<Vec<_>>()
        };
        for (key, text) in [(1, "uno"), (2, "dos"), (1, "uno, otra vez")] {
            let alert = Alert { key, ..alert("Prueba", text) };
            toaster.try_show(&Toast::phone_alert(id, "prueba", &alert, true)).unwrap();
        }
        let mut now = there();
        now.sort();
        assert_eq!(now, [phone_tag(1), phone_tag(2)], "la misma clave sustituye");
        toaster.remove_alert(id, 1);
        assert_eq!(there(), [phone_tag(2)]);
        toaster.keep_alerts(&[id]);
        assert_eq!(there(), [phone_tag(2)], "la de un celular unido se queda");
        toaster.keep_alerts(&[]);
        assert!(there().is_empty());
    }
}
