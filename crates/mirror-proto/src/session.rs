//! Mensajes dentro de una sesión ya establecida y cifrada.
//!
//! Canales de datos, con número fijo:
//! - [`CHANNEL_CTL`]: fiable y ordenado, lleva [`CtlMsg`].
//! - [`CHANNEL_RT`]: reservado. [`RtMsg`] viaja por un flujo RTP propio, sin orden ni
//!   reenvío, porque con pérdidas SCTP retiene incluso lo que no reenvía.
//! - [`CHANNEL_BULK`]: fiable y ordenado, lleva [`BulkMsg`] (archivos).
//!
//! Medios RTP: video (formato de [`crate::video`]) y audio Opus de 48 kHz estéreo.
//!
//! Coordenadas: [`Point`] va de 0 a 65535 sobre la superficie transmitida, sea
//! cual sea su resolución.

use serde::de::{value, IntoDeserializer};
use serde::{Deserialize, Serialize};

pub const CHANNEL_CTL: u16 = 0;
pub const CHANNEL_RT: u16 = 2;
pub const CHANNEL_BULK: u16 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Codec {
    H264 = 0,
    Hevc = 1,
}

impl Codec {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::H264),
            1 => Some(Self::Hevc),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
        }
    }
}

impl std::str::FromStr for Codec {
    type Err = value::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::deserialize(text.into_deserializer())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum StreamKind {
    PcScreen = 0,
    PhoneScreen = 1,
}

impl StreamKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::PcScreen),
            1 => Some(Self::PhoneScreen),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    /// Se adapta a la red.
    #[default]
    Auto,
    /// Prioriza fluidez: menos resolución, más cuadros.
    Speed,
    /// Prioriza nitidez del texto.
    Sharp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewRequest {
    pub stream: StreamKind,
    /// Códecs que sabe decodificar quien mira, por orden de preferencia.
    pub codecs: Vec<Codec>,
    pub max_width: u16,
    pub max_height: u16,
    pub max_fps: u8,
    pub audio: bool,
    pub quality: Quality,
    pub monitor: u8,
}

impl ViewRequest {
    pub fn new(stream: StreamKind) -> Self {
        Self {
            stream,
            codecs: vec![Codec::H264],
            max_width: 1920,
            max_height: 1920,
            max_fps: 60,
            audio: stream == StreamKind::PcScreen,
            quality: Quality::Auto,
            monitor: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub stream: StreamKind,
    pub codec: Codec,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    /// Tamaño real de la pantalla de origen.
    pub source_width: u16,
    pub source_height: u16,
    pub monitor: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: u8,
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub refresh_hz: u16,
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamEndReason {
    Requested,
    /// El usuario del equipo controlado la detuvo.
    StoppedLocally,
    /// Falta un permiso; ver [`PhoneState`].
    PermissionMissing,
    Failed,
}

/// Por qué un PC no puede mostrar su pantalla.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoPicture {
    /// No hay ninguna pantalla encendida.
    NoScreen,
    /// No queda ningún codificador que funcione.
    NoEncoder,
    /// A Windows le falta la pieza que codifica video: pasa en sus ediciones «N».
    MissingComponent,
    /// La pantalla es de una tarjeta gráfica que no deja capturarla desde aquí.
    OtherGpu,
    /// Cualquier otra avería.
    Broken,
}

impl NoPicture {
    /// No se va a pasar solo: ni esperar ni volver a arrancar el agente sirve de nada.
    pub fn lasting(self) -> bool {
        matches!(self, Self::NoEncoder | Self::MissingComponent | Self::OtherGpu)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CtlMsg {
    StartView(ViewRequest),
    StopView {
        stream: StreamKind,
    },
    StreamInfo(StreamInfo),
    StreamEnded {
        stream: StreamKind,
        reason: StreamEndReason,
    },
    CursorShape(CursorShape),
    Clipboard {
        text: String,
    },
    /// Texto largo para escribir en el otro equipo (los cortos van como entrada).
    TypeText {
        text: String,
    },
    Monitors(Vec<MonitorInfo>),
    Desktop(DesktopState),
    Phone(PhoneState),
    SetAudio {
        enabled: bool,
    },
    /// Ctrl+Alt+Supr.
    SecureAttention,
    Power {
        action: crate::signal::PowerAction,
        force: bool,
    },
    /// Cuenta atrás visible en el PC; se puede cancelar desde ambos lados.
    PowerCountdown {
        action: crate::signal::PowerAction,
        seconds: u8,
    },
    CancelPower,
    /// Cierre ordenado de la sesión.
    Bye,
    /// Lo que conviene recordar de quien lo envía para encontrarlo después. Lo
    /// intercambian los núcleos al conectar; no llega a quien los usa.
    Remember {
        name: String,
        macs: Vec<[u8; 6]>,
        cloud_url: Option<String>,
    },
    /// Por qué el PC no puede mostrar su pantalla. Detrás va siempre [`Self::StreamEnded`], que es lo que la da
    /// por terminada.
    NoPicture {
        why: NoPicture,
    },
    /// Si el sonido del celular llega a quien lo mira. Lo envía el celular cuando se lo piden, con
    /// [`ViewRequest::audio`] o con [`Self::SetAudio`], y cada vez que cambia.
    PhoneSound(PhoneSound),
}

/// Qué pasa con el sonido del celular cuando lo piden desde el PC. Mientras se envía, el celular se queda en silencio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneSound {
    /// Llega, aunque ahora no suene nada.
    On,
    /// Se dejó de pedir: vuelve a sonar en el celular.
    Off,
    /// Falta que la persona lo permita en el celular.
    NoPermission,
    /// Android no lo da.
    Unavailable,
    /// Suena algo que no llega: la app que suena no deja que otra lo tome. Mientras tanto se oye en el celular. Cuando
    /// vuelve a llegar, [`Self::On`].
    Withheld,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopState {
    /// Pantalla de administrador (UAC) o de inicio de sesión.
    pub secure: bool,
    pub locked: bool,
    pub user_session: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneState {
    pub screen_on: bool,
    pub locked: bool,
    /// Accesibilidad activa: se puede tocar a distancia.
    pub can_control: bool,
    /// Captura disponible sin pedir permiso.
    pub can_capture: bool,
    pub can_type: bool,
    pub battery: u8,
    pub charging: bool,
}

/// Imagen del cursor en RGBA sin premultiplicar. Se envía una vez por forma.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorShape {
    pub id: u32,
    pub width: u16,
    pub height: u16,
    pub hot_x: u16,
    pub hot_y: u16,
    #[serde(with = "serde_bytes")]
    pub rgba: Vec<u8>,
}

impl CursorShape {
    /// Lado máximo; las formas mayores se reducen antes de enviarlas.
    pub const MAX_SIDE: u16 = 128;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RtMsg {
    /// Entrada que no se puede perder: se repite completa hasta su confirmación.
    Input {
        first_seq: u32,
        events: Vec<InputEvent>,
    },
    /// Confirma todo lo anterior a `next_seq`.
    InputAck {
        next_seq: u32,
    },
    /// Solo importa el más reciente.
    Pointer(PointerState),
    TouchMove {
        seq: u32,
        touches: Vec<TouchPoint>,
    },
    Cursor(CursorPos),
    /// Cuadros que no llegaron. Se repite mientras dure el hueco.
    Lost {
        stream: StreamKind,
        first: u32,
        last: u32,
    },
    ClockPing {
        t0_us: u64,
    },
    /// `received_bytes` es la cuenta (que da la vuelta) de lo recibido en la sesión:
    /// entre dos respuestas dice cuánto entrega la red de verdad.
    ClockPong {
        t0_us: u64,
        t1_us: u64,
        t2_us: u64,
        received_bytes: u32,
    },
    Report(RxReport),
    /// Trozos de video que no llegaron y aún están a tiempo de servir.
    Resend {
        stream: StreamKind,
        chunks: Vec<MissingChunks>,
    },
}

/// Trozos consecutivos de un cuadro; `count` en 0 pide el cuadro entero, porque
/// quien no recibió ninguno no sabe cuántos eran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingChunks {
    pub frame_id: u32,
    pub first: u16,
    pub count: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointerState {
    pub seq: u32,
    pub pos: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TouchPoint {
    pub id: u8,
    pub pos: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPos {
    pub seq: u32,
    pub pos: Point,
    pub visible: bool,
    pub shape: u32,
    /// Último [`PointerState::seq`] ya aplicado; permite corregir el cursor local.
    pub echo: u32,
}

/// Toda entrada con posición la trae consigo: un clic nunca depende de que
/// haya llegado antes el movimiento.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEvent {
    Button {
        button: MouseButton,
        down: bool,
        pos: Point,
    },
    /// En 1/120 de muesca; positivo hacia arriba y hacia la derecha.
    Wheel {
        dx: i16,
        dy: i16,
    },
    Key {
        code: KeyCode,
        down: bool,
    },
    /// Texto tal cual, incluidos tildes, ñ y emojis.
    Text(String),
    Touch {
        id: u8,
        phase: TouchPhase,
        pos: Point,
    },
    Global(GlobalAction),
    /// Suelta todo lo que siga pulsado.
    ReleaseAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchPhase {
    Down,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlobalAction {
    Back,
    Home,
    Recents,
    Notifications,
    QuickSettings,
    PowerMenu,
    LockScreen,
    /// Enciende la pantalla del celular.
    WakeScreen,
    VolumeUp,
    VolumeDown,
}

/// Tecla física como scancode del juego 1. Las extendidas llevan 0xE0 en el
/// byte alto, por ejemplo 0xE053 para Supr.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyCode(pub u16);

impl KeyCode {
    pub const ESC: Self = Self(0x01);
    pub const BACKSPACE: Self = Self(0x0E);
    pub const TAB: Self = Self(0x0F);
    pub const ENTER: Self = Self(0x1C);
    pub const CTRL: Self = Self(0x1D);
    pub const SHIFT: Self = Self(0x2A);
    pub const ALT: Self = Self(0x38);
    pub const SPACE: Self = Self(0x39);
    pub const F1: Self = Self(0x3B);
    pub const F11: Self = Self(0x57);
    pub const F12: Self = Self(0x58);
    pub const ALT_GR: Self = Self(0xE038);
    pub const PRINT_SCREEN: Self = Self(0xE037);
    pub const HOME: Self = Self(0xE047);
    pub const UP: Self = Self(0xE048);
    pub const PAGE_UP: Self = Self(0xE049);
    pub const LEFT: Self = Self(0xE04B);
    pub const RIGHT: Self = Self(0xE04D);
    pub const END: Self = Self(0xE04F);
    pub const DOWN: Self = Self(0xE050);
    pub const PAGE_DOWN: Self = Self(0xE051);
    pub const INSERT: Self = Self(0xE052);
    pub const DELETE: Self = Self(0xE053);
    pub const WIN: Self = Self(0xE05B);
    pub const MENU: Self = Self(0xE05D);
    pub const MEDIA_PREV: Self = Self(0xE010);
    pub const MEDIA_NEXT: Self = Self(0xE019);
    pub const MUTE: Self = Self(0xE020);
    pub const PLAY_PAUSE: Self = Self(0xE022);
    pub const VOLUME_DOWN: Self = Self(0xE02E);
    pub const VOLUME_UP: Self = Self(0xE030);

    pub fn scancode(self) -> u16 {
        self.0 & 0xFF
    }

    pub fn extended(self) -> bool {
        self.0 & 0xFF00 == 0xE000
    }
}

/// Lo que cuenta quien mira, unas diez veces por segundo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RxReport {
    pub last_frame: u32,
    pub frames_shown: u16,
    pub frames_dropped: u16,
    /// Promedios del periodo, en microsegundos.
    pub decode_us: u32,
    pub network_us: u32,
    pub total_us: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BulkMsg {
    Offer {
        id: u32,
        name: String,
        size: u64,
    },
    Accept {
        id: u32,
    },
    Refuse {
        id: u32,
    },
    Chunk {
        id: u32,
        offset: u64,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// Bytes ya escritos en disco; sirve de control de flujo.
    Progress {
        id: u32,
        received: u64,
    },
    Done {
        id: u32,
    },
    Cancel {
        id: u32,
    },
    /// El celular quiere la app que lleva el PC, porque es más nueva que la suya.
    WantApp,
    /// Contesta a [`Self::WantApp`]. Desde aquí es un envío como los demás, con ese `id`: el celular solo lo
    /// acepta si la pidió.
    OfferApp {
        id: u32,
        version: String,
        size: u64,
    },
    /// El PC no puede recibir lo que le ofrece el celular, y por qué. Contesta también a [`Self::Text`]. Los
    /// celulares que no lo entienden tampoco envían nada, así que nunca les llega.
    Declined {
        id: u32,
        why: Declined,
    },
    /// Texto que la persona comparte desde el celular: el PC lo deja en su portapapeles y contesta
    /// [`Self::Accept`]. Cabe en un mensaje: ver [`MAX_SHARED_TEXT`].
    Text {
        id: u32,
        text: String,
    },
}

/// Lo más largo que se envía con [`BulkMsg::Text`], en bytes. Si pasa de ahí, va como archivo.
pub const MAX_SHARED_TEXT: usize = 48 * 1024;
/// Los envíos del celular llevan este bit en su número: los de cada lado empiezan en 1, y `Cancel` vale para los dos.
pub const PHONE_TRANSFER: u32 = 1 << 31;

/// Por qué un PC no recibe un archivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Declined {
    NoSpace,
    /// Nadie ha iniciado sesión en Windows: no hay carpeta donde dejarlo.
    NobodyThere,
    /// Windows no dejó escribir en la carpeta.
    CannotWrite,
    /// Demasiados a la vez.
    TooMany,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teclas_extendidas() {
        assert!(KeyCode::DELETE.extended());
        assert_eq!(KeyCode::DELETE.scancode(), 0x53);
        assert!(!KeyCode::ESC.extended());
    }

    #[test]
    fn mensajes_ida_y_vuelta() {
        let msg = RtMsg::Input {
            first_seq: 41,
            events: vec![
                InputEvent::Button { button: MouseButton::Left, down: true, pos: Point { x: 1, y: 65535 } },
                InputEvent::Text("ñandú 🙂".into()),
                InputEvent::ReleaseAll,
            ],
        };
        assert_eq!(crate::decode::<RtMsg>(&crate::encode(&msg)).unwrap(), msg);
    }

    /// Los equipos sin actualizar distinguen los mensajes por su posición, y descartan los que no conocen.
    #[test]
    fn lo_nuevo_va_al_final_y_lo_de_antes_no_se_mueve() {
        let remember = CtlMsg::Remember { name: String::new(), macs: Vec::new(), cloud_url: None };
        assert_eq!(crate::encode(&remember)[0], 16);
        assert_eq!(crate::encode(&BulkMsg::Cancel { id: 1 })[0], 6);
        let reasons = [
            NoPicture::NoScreen,
            NoPicture::NoEncoder,
            NoPicture::MissingComponent,
            NoPicture::OtherGpu,
            NoPicture::Broken,
        ];
        for (why, number) in reasons.into_iter().zip(0..) {
            let msg = CtlMsg::NoPicture { why };
            assert_eq!(crate::encode(&msg), [17, number]);
            assert_eq!(crate::decode::<CtlMsg>(&[17, number]).unwrap(), msg);
        }
        assert_eq!(crate::encode(&BulkMsg::WantApp), [7]);
        let offer = BulkMsg::OfferApp { id: 7, version: "0.5.0".into(), size: 13_830_000 };
        assert_eq!(crate::encode(&offer)[0], 8);
        assert_eq!(crate::decode::<BulkMsg>(&crate::encode(&offer)).unwrap(), offer);
        assert_eq!(crate::encode(&BulkMsg::Declined { id: 1, why: Declined::NobodyThere }), [9, 1, 1]);
        assert_eq!(crate::encode(&BulkMsg::Text { id: 1, text: "ñ".into() })[0], 10);
    }

    #[test]
    fn solo_se_espera_a_lo_que_puede_pasarse() {
        use NoPicture::*;
        assert!(NoEncoder.lasting() && MissingComponent.lasting() && OtherGpu.lasting());
        assert!(!NoScreen.lasting() && !Broken.lasting());
    }

    #[test]
    fn rechaza_basura_sin_entrar_en_panico() {
        for len in 0..64usize {
            let junk: Vec<u8> = (0..len).map(|i| (i * 37 % 251) as u8).collect();
            let _ = crate::decode::<RtMsg>(&junk);
            let _ = crate::decode::<CtlMsg>(&junk);
            let _ = crate::decode::<BulkMsg>(&junk);
        }
    }
}
