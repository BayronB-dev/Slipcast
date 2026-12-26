//! Mensajes entre los procesos de Slipcast dentro del PC.
//!
//! Transporte: tuberías con nombre. Cada mensaje es `longitud u32 LE | postcard`.
//! - Servicio y agente: tubería de nombre aleatorio, solo para SYSTEM.
//! - Servicio e interfaz: [`UI_PIPE`], para usuarios con sesión interactiva.
//!
//! Los tiempos `*_us` son del reloj monótono del equipo (QueryPerformanceCounter
//! en microsegundos), común a todos los procesos.

use crate::ids::{DeviceId, DeviceKind};
use crate::language::{Both, Language};
use crate::session::*;
use crate::signal::{Alert, PowerAction};
use serde::de::{value, IntoDeserializer};
use serde::{Deserialize, Serialize};

pub const UI_PIPE: &str = r"\\.\pipe\slipcast-interfaz";
/// Tamaño máximo de un mensaje; protege de longitudes corruptas.
pub const MAX_IPC_LEN: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncodeParams {
    pub codec: Codec,
    pub max_width: u16,
    pub max_height: u16,
    pub fps: u8,
    pub bitrate_bps: u32,
    pub monitor: u8,
    pub audio: bool,
    pub quality: Quality,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToAgent {
    /// Empieza a capturar, o cambia de parámetros si ya lo hacía.
    Start(EncodeParams),
    Stop,
    Bitrate {
        bps: u32,
    },
    Keyframe,
    /// Cuadros que el receptor no tiene: no volver a usarlos como referencia.
    Invalidate {
        first: u32,
        last: u32,
    },
    Input(Vec<InputEvent>),
    Pointer(PointerState),
    ReleaseInput,
    Clipboard(String),
    TypeText(String),
    SetAudio(bool),
    Lock,
    Ping(u64),
    Exit,
    /// Apagar o reiniciar desde la sesión del usuario: es la única forma de que Windows
    /// deje a los programas avisar de lo que está sin guardar.
    Power {
        action: PowerAction,
        force: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FromAgent {
    Ready {
        pid: u32,
        session: u32,
        monitors: Vec<MonitorInfo>,
    },
    StreamInfo(StreamInfo),
    Video(VideoPacket),
    Audio(AudioPacket),
    Cursor(CursorPos),
    CursorShape(CursorShape),
    Desktop(DesktopState),
    Monitors(Vec<MonitorInfo>),
    Clipboard(String),
    Stats(EncoderStats),
    /// No hay imagen, y por qué. `text` es para el registro y el diagnóstico.
    NoPicture {
        why: NoPicture,
        text: Both,
    },
    Pong(u64),
    /// Tras [`Self::Ready`] y cada vez que cambie.
    Ability(VideoAbility),
}

/// Por dónde se codifica la pantalla de este PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// NVIDIA, sin intermediarios.
    Nvenc,
    /// El codificador de la tarjeta, sea de la marca que sea, a través de Windows.
    #[serde(alias = "tarjeta")]
    Vendor,
    /// El de Windows, en el procesador.
    Windows,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nvenc => "nvenc",
            Self::Vendor => "vendor",
            Self::Windows => "windows",
        }
    }
}

impl std::str::FromStr for Via {
    type Err = value::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::deserialize(text.into_deserializer())
    }
}

/// Quién reparte la tasa entre los cuadros.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateMode {
    /// El propio codificador.
    Driver,
    /// Slipcast, que elige la calidad de cada uno.
    Own,
}

/// Un peldaño de la escalera de codificadores: si falla, se baja al siguiente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoStep {
    pub via: Via,
    pub codec: Codec,
    pub rate: RateMode,
}

impl VideoStep {
    /// Cómo se le nombra al agente uno que no debe probar: `--evitar nvenc:hevc,vendor:h264`. Quién reparta
    /// la tasa da igual, porque lo que se evita es el codificador.
    pub fn name(&self) -> String {
        format!("{}:{}", self.via.as_str(), self.codec.as_str())
    }
}

/// Lo que este PC puede codificar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoAbility {
    /// Vacía si no puede mostrar su pantalla.
    pub codecs: Vec<Codec>,
    pub max_fps: u8,
    /// Del lado más largo.
    pub max_side: u16,
    /// La tarjeta gráfica y la versión de su controlador, como los llama Windows.
    pub gpu: String,
    pub driver: String,
    /// El que está en marcha, o el último que lo estuvo.
    pub using: Option<VideoStep>,
}

/// Un cuadro codificado completo (Annex B).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoPacket {
    pub frame_id: u32,
    pub codec: Codec,
    pub keyframe: bool,
    /// No depende de los cuadros invalidados.
    pub recovery: bool,
    pub capture_us: u64,
    pub encoded_us: u64,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// Una trama Opus.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPacket {
    pub seq: u32,
    pub capture_us: u64,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EncoderStats {
    pub fps: f32,
    pub bitrate_bps: u32,
    /// Desde que Windows entrega el cuadro hasta que sale codificado.
    pub encode_us_p50: u32,
    pub encode_us_p95: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum UiRequest {
    Subscribe,
    /// La pantalla de unir está a la vista en esta ventana: desde ahora se atiende a quien quiera
    /// unirse, y se le cuenta solo a ella. Si ya estaba, empieza de cero; si estaba en otra, la pierde.
    ///
    /// Con `cable`, una sola invitación de dos minutos para entregarla por adb, y nadie más puede unirse
    /// mientras tanto.
    ///
    /// En la sesión de una cuenta que no es de administrador no se atiende a nadie, y se contesta
    /// [`PairingProblem::NotAdmin`] en vez de la invitación.
    BeginPairing {
        cable: bool,
    },
    /// Esa pantalla dejó de estar a la vista.
    CancelPairing,
    Forget {
        id: DeviceId,
    },
    Rename {
        id: DeviceId,
        name: String,
    },
    SetSettings(Settings),
    /// Ver y manejar el celular.
    OpenPhone {
        id: DeviceId,
        view: ViewRequest,
    },
    ClosePhone {
        id: DeviceId,
    },
    PhoneInput {
        id: DeviceId,
        events: Vec<InputEvent>,
    },
    PhoneTouchMove {
        id: DeviceId,
        touches: Vec<TouchPoint>,
    },
    PhoneReport {
        id: DeviceId,
        report: RxReport,
    },
    PhoneNeedsKeyframe {
        id: DeviceId,
    },
    SendFile {
        id: DeviceId,
        path: String,
    },
    CancelFile {
        transfer: u32,
    },
    /// Corta la sesión de quien esté usando este PC.
    EndSession {
        id: DeviceId,
    },
    CancelPower,
    Diagnostics,
    /// Reiniciar este PC y abrir su BIOS, con la cuenta atrás de siempre. Solo si
    /// [`WakeStatus::can_open_firmware`].
    RestartToFirmware,
    /// El número que la persona escribió tras [`UiEvent::PairingAsk`].
    PairingNumber {
        digits: String,
    },
    Update(UpdateOrder),
    /// El informe para contar un problema. `window` son las últimas líneas del registro de la ventana, que el
    /// servicio no puede leer: 64 KB como mucho. Contesta [`UiEvent::Report`].
    Report {
        window: String,
    },
    /// Probar los codificadores de este PC. Contesta [`UiEvent::Diagnostics`] en el acto, con la prueba en
    /// marcha, y otra vez al terminar.
    TestVideo,
    /// Oír en este PC el celular que se está viendo, o dejar de oírlo. Vale para esta vez que se ve, también si se
    /// corta y vuelve.
    PhoneSound {
        id: DeviceId,
        enabled: bool,
    },
    /// En qué idioma hablarle a la persona de esa ventana. Hasta que lo diga, en español.
    Language(Language),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum UiEvent {
    State(UiState),
    /// El código que vale ahora. Llega al empezar y cada vez que cambia, sin pedirlo. Con `ended`, además
    /// terminó sin unirse el celular al que se atendía. Sin él, ese sigue su curso.
    Invite {
        text: String,
        ttl_secs: u16,
        ended: Option<PairingProblem>,
    },
    /// Ya no se atiende a nadie: se unió `paired`, o por `reason`. Sin nada, la pantalla de unir se abrió en
    /// otra ventana. Para seguir hace falta otro [`UiRequest::BeginPairing`].
    PairingEnded {
        paired: Option<String>,
        reason: Option<PairingProblem>,
    },
    PhoneStream {
        id: DeviceId,
        info: StreamInfo,
    },
    PhoneFrame {
        id: DeviceId,
        frame: VideoPacket,
    },
    PhoneEnded {
        id: DeviceId,
        reason: StreamEndReason,
    },
    PhoneInfo {
        id: DeviceId,
        state: PhoneState,
    },
    FileProgress {
        transfer: u32,
        id: DeviceId,
        name: String,
        sent: u64,
        size: u64,
        failed: bool,
        /// Viene del celular. Los que envía él se cuentan a todas las ventanas.
        incoming: bool,
    },
    /// `firmware`: al volver se abrirá el BIOS. Solo se puede pedir desde este PC.
    PowerCountdown {
        action: PowerAction,
        seconds: u8,
        firmware: bool,
    },
    Diagnostics(Diagnostics),
    Error {
        text: String,
    },
    /// Un celular cercano quiere unirse: hay que escribir las seis cifras que enseña. Si no eran esas, llega
    /// otra vez con un intento menos (`left`: 3, 2 y 1).
    PairingAsk {
        name: String,
        left: u8,
    },
    /// Un celular demostró que sabe el secreto y Windows ya le está preguntando a la persona. La ventana
    /// solo puede decirle que mire ese aviso.
    PairingConfirm {
        name: String,
    },
    /// Cómo va lo de la versión nueva. Llega al suscribirse y en cada cambio; el progreso de la descarga,
    /// diez veces por segundo como mucho.
    Update(UpdateState),
    /// Ya sin nombres, direcciones ni claves: se guarda tal cual.
    Report {
        text: String,
    },
    /// Si la cuenta de Windows de esa ventana es de administrador. Con otra no se une ninguno, y conviene decirlo
    /// antes de ofrecerlo. Llega cada vez que se suscribe, delante del estado.
    Account {
        admin: bool,
    },
    /// El sonido del celular que se está viendo. Las horas son del reloj del celular.
    PhoneAudio {
        id: DeviceId,
        packet: AudioPacket,
    },
    /// Si ese sonido llega. Va también en respuesta a [`UiRequest::PhoneSound`].
    PhoneSound {
        id: DeviceId,
        state: PhoneSound,
    },
    /// Una notificación de ese celular. Solo se cuenta en la sesión de Windows que está delante y sin bloquear.
    /// `quiet`: dejarla en el centro de notificaciones, sin cartel.
    PhoneAlert {
        id: DeviceId,
        alert: Alert,
        quiet: bool,
    },
    /// Esa ya no está en el celular.
    PhoneAlertGone {
        id: DeviceId,
        key: u64,
    },
    /// Llegó una tanda de archivos de ese celular, `count` en total. `path`: dónde quedó el último.
    FilesReceived {
        id: DeviceId,
        count: u32,
        path: String,
    },
    /// Ese celular dejó un texto en el portapapeles de este PC.
    TextReceived {
        id: DeviceId,
    },
}

/// Lo que la persona decide sobre la versión nueva. Nunca una dirección ni un archivo: de eso se encarga el
/// servicio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOrder {
    /// Buscar ahora.
    Check,
    /// Descargarla y ponerla en cuanto nadie use Slipcast.
    Install,
    /// Dejar de descargarla, o de esperar para ponerla.
    Cancel,
    /// «Ahora no»: desde entonces esa versión solo se ofrece en Ajustes.
    Later,
    /// Ya se contó: el aviso de que hay una versión nueva, o cómo acabó el último cambio. No hay que
    /// repetirlo.
    Told,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    pub step: UpdateStep,
    /// La que se ofrece, se descarga o se puso; en [`UpdateStep::RolledBack`], la que falló.
    pub version: Option<String>,
    /// Qué trae, en frases para la persona.
    pub news: Vec<String>,
    /// La última vez que se pudo preguntar, hora Unix en milisegundos.
    pub checked_at_ms: Option<u64>,
    /// Por qué no salió bien lo último que se intentó.
    pub problem: Option<UpdateProblem>,
    /// Ya se avisó de ella fuera de la ventana.
    pub told: bool,
    /// La persona dijo «Ahora no»: solo se ofrece en Ajustes.
    pub later: bool,
    /// Lo de `news` en inglés. Vacío si esa versión solo lo trae en español.
    pub news_en: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStep {
    /// Todavía no se ha preguntado.
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available,
    /// En bytes.
    Downloading {
        done: u64,
        total: u64,
    },
    /// Ya descargada, espera a que nadie use Slipcast. `by`: quién lo está usando.
    Waiting {
        by: Option<String>,
    },
    /// Slipcast está a punto de cerrarse para cambiar de versión.
    Installing,
    Updated,
    /// La nueva no funcionó y volvió la de antes.
    RolledBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateProblem {
    /// No se pudo llegar al servidor.
    Offline,
    /// Lo que llegó no es lo que se publicó.
    Damaged,
    NoSpace {
        missing_mb: u32,
    },
    /// El último aviso caducó: puede haber una versión nueva que no se está contando.
    Expired,
    /// La fecha de este PC está mal, y con ella no se puede saber si el aviso vale.
    Clock,
    /// Se intentó poner y no se pudo.
    Failed,
}

/// Por qué no se unió un celular, o por qué se dejó de atender.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum PairingProblem {
    Expired,
    TooManyAttempts,
    NoAnswer,
    Declined,
    WrongDigits,
    /// No se llegó a preguntar, y sin preguntar no entra nadie.
    Unattended,
    /// Alguien más lo leyó. Como no se sabe cuál es el de la persona, no entra ninguno y el código cambia.
    Reused,
    /// Un celular unido maneja también los avisos de administrador: una cuenta corriente no puede dar lo que no
    /// tiene.
    NotAdmin,
}

impl PairingProblem {
    /// Qué pasó, para la persona. `who`: lo que se estaba uniendo, un celular o un ayudante.
    pub fn text(self, language: Language, who: DeviceKind) -> &'static str {
        let television = who == DeviceKind::Watcher;
        match self {
            Self::Expired => language
                .pick("Se acabó el tiempo sin que nadie lo aceptara.", "Time ran out before anyone accepted it."),
            Self::TooManyAttempts => {
                language.pick("Hubo demasiados intentos fallidos.", "There were too many failed attempts.")
            }
            Self::NoAnswer if television => {
                language.pick("El televisor dejó de responder.", "The TV stopped responding.")
            }
            Self::NoAnswer => language.pick("El celular dejó de responder.", "The phone stopped responding."),
            Self::Declined => language.pick(
                "En el aviso de Windows se contestó que no.",
                "The answer to the message from Windows was no.",
            ),
            Self::WrongDigits => language.pick(
                "El número no coincidió ninguna de las tres veces.",
                "The number didn't match in any of the three tries.",
            ),
            Self::Unattended => language.pick(
                "Windows no pudo preguntar si lo aceptas: la sesión estaba bloqueada o no había nadie en ella.",
                "Windows couldn't ask if you accept it: the session was locked or nobody was signed in.",
            ),
            Self::Reused if television => language.pick(
                "Dos televisores usaron el mismo código, así que no entró ninguno.",
                "Two TVs used the same code, so neither one was paired.",
            ),
            Self::Reused => language.pick(
                "Dos celulares usaron el mismo código, así que no entró ninguno.",
                "Two phones used the same code, so neither one was paired.",
            ),
            Self::NotAdmin if television => language.pick(
                "Para unir un televisor, entra en Windows con una cuenta de administrador.",
                "To pair a TV, sign in to Windows with an administrator account.",
            ),
            Self::NotAdmin => language.pick(
                "Para unir un celular, entra en Windows con una cuenta de administrador.",
                "To pair a phone, sign in to Windows with an administrator account.",
            ),
        }
    }
}

/// En el idioma de este proceso, para quien une un celular.
impl std::fmt::Display for PairingProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.text(Language::current(), DeviceKind::Phone))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiState {
    pub id: DeviceId,
    pub name: String,
    pub version: String,
    pub devices: Vec<DeviceView>,
    pub settings: Settings,
    pub cloud_online: bool,
    /// Puerto abierto en el router; `None` mientras se comprueba.
    pub port_open: Option<bool>,
    pub wake: WakeStatus,
    /// El punto de encuentro no deja entrar a este PC, y no es cuestión de esperar un momento.
    pub cloud_refused: Option<CloudRefusal>,
    /// Por qué no está abierto el puerto del router.
    pub port_problem: Option<PortProblem>,
    /// Este PC no puede mostrar su pantalla.
    pub no_picture: Option<NoPicture>,
}

/// Qué punto de encuentro usa este PC. Aparte de la dirección, para que una versión nueva pueda cambiar la de
/// Slipcast sin tocar la que puso la persona.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudChoice {
    #[default]
    Slipcast,
    /// El de [`Settings::cloud_url`].
    Own,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudRefusal {
    /// No atiende a nadie más por ahora: no admite PC nuevos, o agotó su cupo del día, y eso deja fuera también a
    /// los que ya estaban.
    Closed,
    /// Quien lo lleva apartó a este PC.
    Blocked,
}

/// Por qué no se pudo abrir el puerto en el router.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortProblem {
    /// No contesta: lo normal es que tenga UPnP desactivado.
    Silent,
    /// El proveedor de internet reparte una misma dirección entre varias casas.
    Shared,
    /// Hay otro router delante.
    Nested,
    /// Contestó que no.
    Refused,
    /// Otro equipo ocupa los puertos.
    Taken,
    /// El router, o este PC, no tiene conexión.
    Offline,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceView {
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub online: bool,
    pub last_seen_ms: u64,
    pub viewing_pc: bool,
    pub viewed_from_pc: bool,
    pub path: Option<PathKind>,
    pub rtt_us: Option<u32>,
    pub phone: Option<PhoneState>,
    /// Está ahí, pero sus versiones de Slipcast no se entienden: cuál hay que actualizar.
    pub outdated: Option<Outdated>,
    /// La que lleva, si ya la contó.
    pub version: Option<String>,
}

/// De dos equipos cuyas versiones no se entienden, el que lleva la vieja.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outdated {
    This,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Local,
    Direct,
    Relay,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub lan_only: bool,
    /// La del punto de encuentro propio. Solo la hay, y solo se le hace caso, con [`CloudChoice::Own`].
    pub cloud_url: Option<String>,
    pub allow_control: bool,
    pub share_audio: bool,
    pub share_clipboard: bool,
    pub max_fps: u8,
    /// Bloquear Windows al terminar una sesión remota.
    pub lock_after_session: bool,
    pub allow_power: bool,
    pub cloud: CloudChoice,
    /// Preguntar una vez al día si hay una versión nueva, y avisar.
    pub notify_updates: bool,
    /// Que Windows no suspenda solo este PC mientras esté enchufado.
    pub keep_available: bool,
    /// Ya se contó que este PC se duerme solo.
    pub sleep_told: bool,
    /// Enseñar en este PC las notificaciones que manden sus celulares. Qué mandar se decide en cada celular.
    pub phone_alerts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lan_only: false,
            cloud_url: None,
            allow_control: true,
            share_audio: true,
            share_clipboard: true,
            max_fps: 120,
            lock_after_session: false,
            allow_power: true,
            cloud: CloudChoice::Slipcast,
            notify_updates: true,
            keep_available: false,
            sleep_told: false,
            phone_alerts: true,
        }
    }
}

/// Lo que Windows sabe de algo. Callar que no se sabe mandaría a la persona a arreglar lo que quizá está
/// bien.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Yes,
    No,
    #[default]
    Unknown,
}

impl From<bool> for Answer {
    fn from(yes: bool) -> Self {
        if yes {
            Self::Yes
        } else {
            Self::No
        }
    }
}

/// Diagnóstico del encendido por red desde el lado de Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeStatus {
    pub adapter: Option<String>,
    pub mac: Option<[u8; 6]>,
    /// La tarjeta de red puede despertar este PC.
    pub armed: Answer,
    /// Y también encenderlo cuando está apagado.
    pub from_shutdown: Answer,
    /// Cómo se llama esa opción en Windows y el valor que la activa. Sin nada, su controlador no la enseña.
    pub shutdown_option: Option<(String, String)>,
    pub fast_startup_off: bool,
    pub wired: bool,
    /// Windows puede reiniciar este PC y abrir su BIOS, donde está lo que él no puede comprobar.
    pub can_open_firmware: bool,
    pub board: Board,
    /// El modelo del equipo o de su placa, para buscar su BIOS.
    pub model: String,
    pub sleep: SleepPlan,
}

/// De quién son los pasos del BIOS que hay que enseñar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Board {
    Asus,
    Msi,
    Gigabyte,
    Asrock,
    Hp,
    Lenovo,
    /// Los pasos generales.
    #[default]
    Other,
}

/// Cuándo se duerme solo este PC, enchufado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepPlan {
    /// Segundos sin usarlo; nada si no se duerme solo.
    pub after_s: Option<u32>,
    /// Con suspensión moderna: dormido, todavía hace algunas cosas.
    pub modern: bool,
    pub battery: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Diagnostics {
    pub lines: Vec<(String, String)>,
    /// La prueba de video está en marcha.
    pub testing: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un televisor no es un celular, tampoco cuando algo falla.
    #[test]
    fn por_que_no_se_unio_se_dice_en_los_dos_idiomas_y_de_quien_es() {
        use PairingProblem::*;
        for why in [Expired, TooManyAttempts, NoAnswer, Declined, WrongDigits, Unattended, Reused, NotAdmin] {
            for who in [DeviceKind::Phone, DeviceKind::Watcher] {
                let [spanish, english] = Language::ALL.map(|language| why.text(language, who));
                assert!(spanish != english && spanish.ends_with('.') && english.ends_with('.'), "{why:?}");
                let named = spanish.contains("celular") || english.contains("phone");
                assert!(!named || who == DeviceKind::Phone, "{spanish} / {english}");
            }
        }
        assert_eq!(NoAnswer.to_string(), "El celular dejó de responder.");
        assert_eq!(NoAnswer.text(Language::En, DeviceKind::Watcher), "The TV stopped responding.");
    }

    #[test]
    fn cuadro_grande_ida_y_vuelta() {
        let msg = FromAgent::Video(VideoPacket {
            frame_id: 9,
            codec: Codec::H264,
            keyframe: true,
            recovery: false,
            capture_us: 1,
            encoded_us: 2,
            data: vec![0xAB; 300_000],
        });
        let bytes = crate::encode(&msg);
        assert!(bytes.len() < 300_040, "los datos no deben crecer al serializar");
        assert_eq!(crate::decode::<FromAgent>(&bytes).unwrap(), msg);
    }

    /// La app y el servicio se actualizan juntos, pero entre una cosa y otra pueden cruzarse: lo que ya
    /// existía conserva su número.
    #[test]
    fn lo_nuevo_va_al_final() {
        let number = |bytes: Vec<u8>| bytes[0];
        assert_eq!(number(crate::encode(&UiRequest::BeginPairing { cable: true })), 1);
        assert_eq!(number(crate::encode(&UiRequest::RestartToFirmware)), 17);
        assert_eq!(number(crate::encode(&UiRequest::PairingNumber { digits: "048291".into() })), 18);
        assert_eq!(number(crate::encode(&UiEvent::Error { text: String::new() })), 10);
        assert_eq!(number(crate::encode(&UiEvent::PairingAsk { name: "x".into(), left: 3 })), 11);
        assert_eq!(number(crate::encode(&UiEvent::PairingConfirm { name: "x".into() })), 12);
        assert_eq!(crate::encode(&UiRequest::Update(UpdateOrder::Check)), [19, 0]);
        assert_eq!(crate::encode(&UiRequest::Update(UpdateOrder::Told)), [19, 4]);
        assert_eq!(number(crate::encode(&UiRequest::Report { window: String::new() })), 20);
        assert_eq!(crate::encode(&UiRequest::TestVideo), [21]);
        assert_eq!(number(crate::encode(&UiEvent::Update(UpdateState::default()))), 13);
        assert_eq!(number(crate::encode(&UiEvent::Report { text: String::new() })), 14);
        assert_eq!(crate::encode(&UiEvent::Account { admin: true }), [15, 1]);
        assert_eq!(crate::encode(&UiRequest::Language(Language::En)), [23, 1]);
        let id = DeviceId([0; 16]);
        assert_eq!(number(crate::encode(&UiEvent::PhoneAlertGone { id, key: 1 })), 19);
        assert_eq!(number(crate::encode(&UiEvent::TextReceived { id })), 21);
        assert_eq!(crate::encode(&PairingProblem::Reused), [6]);
        assert_eq!(crate::encode(&PairingProblem::NotAdmin), [7]);
    }

    #[test]
    fn lo_nuevo_ida_y_vuelta() {
        use crate::language::both;
        let step = VideoStep { via: Via::Vendor, codec: Codec::H264, rate: RateMode::Own };
        for message in [
            FromAgent::NoPicture { why: NoPicture::OtherGpu, text: both("no se deja", "it won't") },
            FromAgent::Ability(VideoAbility {
                codecs: vec![Codec::H264],
                max_fps: 60,
                max_side: 1920,
                gpu: "Intel(R) Iris(R) Xe Graphics".into(),
                driver: "32.0.101.5762".into(),
                using: Some(step),
            }),
        ] {
            assert_eq!(crate::decode::<FromAgent>(&crate::encode(&message)).unwrap(), message);
        }
        let update = |step, problem| UpdateState {
            step,
            version: Some("0.5.0".into()),
            news: vec!["Conecta más rápido fuera de casa.".into()],
            checked_at_ms: Some(1_798_060_115_682),
            problem,
            told: true,
            later: false,
            news_en: vec!["Connects faster away from home.".into()],
        };
        for state in [
            UpdateState::default(),
            update(UpdateStep::Downloading { done: 1, total: 23_003_724 }, None),
            update(UpdateStep::Waiting { by: Some("moto g(60)".into()) }, None),
            update(UpdateStep::Available, Some(UpdateProblem::NoSpace { missing_mb: 120 })),
            update(UpdateStep::RolledBack, Some(UpdateProblem::Failed)),
        ] {
            let event = UiEvent::Update(state);
            assert_eq!(crate::decode::<UiEvent>(&crate::encode(&event)).unwrap(), event);
        }
        let wake = WakeStatus {
            armed: Answer::Yes,
            from_shutdown: Answer::No,
            shutdown_option: Some(("Shutdown Wake-On-Lan".into(), "Enabled".into())),
            board: Board::Gigabyte,
            model: "Z790 AORUS".into(),
            sleep: SleepPlan { after_s: Some(900), modern: true, battery: false },
            ..WakeStatus::default()
        };
        assert_eq!(crate::decode::<WakeStatus>(&crate::encode(&wake)).unwrap(), wake);
        assert_eq!((WakeStatus::default().armed, Answer::from(false)), (Answer::Unknown, Answer::No));
    }

    /// Los escribe el servicio y los lee el agente, en su línea de órdenes.
    #[test]
    fn cada_peldano_se_nombra_y_se_reconoce() {
        for via in [Via::Nvenc, Via::Vendor, Via::Windows] {
            for codec in [Codec::H264, Codec::Hevc] {
                let name = VideoStep { via, codec, rate: RateMode::Own }.name();
                let (one, other) = name.split_once(':').unwrap();
                assert_eq!((one.parse(), other.parse()), (Ok(via), Ok(codec)), "{name}");
            }
        }
        assert_eq!("tarjeta".parse(), Ok(Via::Vendor), "como lo escribe una persona");
        assert!("".parse::<Via>().is_err() && "av1".parse::<Codec>().is_err());
    }

    #[test]
    fn ajustes_incompletos_toman_los_valores_por_defecto() {
        let s: Settings = serde_json::from_str(r#"{"lan_only":true}"#).unwrap();
        assert!(s.lan_only && s.allow_control && s.max_fps == 120);
    }
}
