//! Contrato JSON entre Kotlin y el núcleo.
//!
//! La otra mitad está en `android/app/src/main/java/dev/mirror/app/core/Contract.kt`.
//! Ambas leen los mismos ejemplos (`android/app/src/test/resources/contrato.json`) en
//! sus pruebas: si una cambia sin la otra, algo falla. Lo que ocurre muchas veces por
//! segundo (puntero, cursor, video) no pasa por aquí, sino por llamadas JNI directas.
//!
//! Los identificadores de 64 bits viajan como texto, porque no caben en un `Long`.

pub use mirror_core::sending::SendEnd;
use mirror_core::{DisconnectReason, NearPc, PairingError, PathInfo, Reachability};
use mirror_proto::cloud::MemberPresence;
use mirror_proto::ipc::Outdated;
use mirror_proto::session::*;
use mirror_proto::signal::{FarewellReason, HostState, PowerAction, PowerResult, SessionWant};
use mirror_proto::{DeviceId, DeviceKind};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// Con qué etiqueta anota el núcleo en el registro de Android. La app usa la misma, y su informe recoge solo lo
/// que la lleva.
pub const LOG_TAG: &str = "Slipcast";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub name: String,
    pub app_version: String,
    pub kind: DeviceKind,
    pub port: u16,
    pub lan_only: bool,
}

/// De Kotlin al núcleo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum CommandJson {
    /// Buscar los PC cercanos con la pantalla de unir abierta. Responde `near`. Enciende la radio cada
    /// segundo: solo mientras se mira la lista.
    Seek {
        on: bool,
    },
    /// Unirse a uno de `near`. Responde `join_digits`. Cada intento sustituye al anterior.
    JoinNear {
        addr: SocketAddr,
    },
    /// Lo mismo con un código. `cable`: llegó por el receptor que Android reserva a adb.
    AcceptInvite {
        text: String,
        cable: bool,
    },
    CancelJoin,
    Forget {
        peer: DeviceId,
    },
    /// También sirve para cambiar lo que se quiere ver con la sesión ya abierta.
    Connect {
        peer: DeviceId,
        want: SessionWant,
        view: Option<ViewRequest>,
    },
    Disconnect {
        peer: DeviceId,
    },
    Probe {
        peer: DeviceId,
    },
    NetworkChanged,
    /// El celular despertó, o alguien encendió la pantalla: ver si la nube sigue ahí, sin abrir otra
    /// conexión.
    Awoke,
    SetState {
        state: HostState,
    },
    SetLanOnly {
        value: bool,
    },
    /// Funciona sin sesión abierta. Responde `power_result`.
    Power {
        peer: DeviceId,
        action: PowerAction,
        force: bool,
    },
    /// Lo mismo. El PC responde `cancelled`, o `failed` si ya se está apagando.
    CancelPower {
        peer: DeviceId,
    },
    /// Pide a un ayudante que encienda el PC que lo presentó. Responde `wake_result`.
    Wake {
        peer: DeviceId,
        target: DeviceId,
        macs: Vec<[u8; 6]>,
    },
    WakeAck {
        peer: DeviceId,
        request: String,
        sent: bool,
    },
    Farewell {
        reason: FarewellReason,
    },
    /// Enseñar en el PC una notificación de este celular. Funciona sin sesión abierta. Responde `alert_ended`. Con la
    /// misma `key` sustituye a la anterior.
    Alert {
        peer: DeviceId,
        key: String,
        package: String,
        app: String,
        title: String,
        text: String,
    },
    /// Esa ya no está en el celular. Responde lo mismo.
    AlertGone {
        peer: DeviceId,
        key: String,
    },

    // --- Con sesión abierta ---
    StartView {
        peer: DeviceId,
        view: ViewRequest,
    },
    StopView {
        peer: DeviceId,
        stream: StreamKind,
    },
    StreamEnded {
        peer: DeviceId,
        stream: StreamKind,
        reason: StreamEndReason,
    },
    Clipboard {
        peer: DeviceId,
        text: String,
    },
    TypeText {
        peer: DeviceId,
        text: String,
    },
    SetAudio {
        peer: DeviceId,
        enabled: bool,
    },
    SecureAttention {
        peer: DeviceId,
    },
    PhoneState {
        peer: DeviceId,
        state: PhoneState,
    },
    Input {
        peer: DeviceId,
        events: Vec<InputJson>,
    },
    BitrateLimits {
        peer: DeviceId,
        min_bps: u32,
        max_bps: u32,
    },
    RefuseFile {
        peer: DeviceId,
        id: u32,
    },
    CancelFile {
        peer: DeviceId,
        id: u32,
    },
    /// Pide al PC la app que lleva, porque es más nueva. Responde `app_offer`.
    WantApp {
        peer: DeviceId,
    },
    /// Contesta a `set_audio`, y al `start_view` que lo pida. También cuando cambia.
    PhoneSound {
        peer: DeviceId,
        state: PhoneSound,
    },
    /// Texto para el portapapeles de ese PC, hasta `MAX_SHARED_TEXT`. Como un archivo entregado con `sendFile`: el `id`
    /// lo elige la app, hace falta conexión y termina con `send_ended`.
    SendText {
        peer: DeviceId,
        id: u32,
        text: String,
    },
    /// Ya no se quiere enviar ese archivo o ese texto.
    CancelSend {
        id: u32,
    },
}

/// Del núcleo a Kotlin, siempre en orden y desde un mismo hilo que no es el de red.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum EventJson {
    Listening {
        port: u16,
    },
    Near {
        pcs: Vec<NearPc>,
    },
    /// Enseñar estas cifras, que hay que escribir en el PC. Sale otra vez, con las mismas y un intento
    /// menos en `left`, si se escribieron mal.
    JoinDigits {
        digits: String,
        left: u8,
    },
    /// Falta aceptar el aviso de Windows.
    JoinConfirm,
    PairingFailed {
        reason: PairingError,
    },
    /// `record` se guarda tal cual, cifrado, y se devuelve en `create`. También llega así el que
    /// presenta un PC, con `via` y sin `newly_paired`: hay que guardarlo aunque sea nuevo.
    /// `by_cable`: se acaba de unir con la invitación que él mismo entregó por adb.
    PeerUpdated {
        peer: PeerJson,
        record: serde_json::Value,
        newly_paired: bool,
        by_cable: bool,
    },
    /// Borrar el que tenga ese `id` y ese `via`.
    PeerGone {
        peer: DeviceId,
        via: Option<DeviceId>,
    },
    Connecting {
        peer: DeviceId,
        want: SessionWant,
    },
    Connected {
        peer: DeviceId,
        path: PathInfo,
    },
    PathChanged {
        peer: DeviceId,
        path: PathInfo,
    },
    Interrupted {
        peer: DeviceId,
    },
    Disconnected {
        peer: DeviceId,
        reason: DisconnectReason,
    },
    Presence {
        peer: DeviceId,
        reachable: Reachability,
        state: Option<HostState>,
    },
    /// Está ahí, pero su versión de Slipcast no se entiende con la de este equipo.
    Outdated {
        peer: DeviceId,
        which: Outdated,
    },
    /// El otro equipo avisó de por qué dejará de responder (`SignalBody::Farewell`).
    Farewell {
        peer: DeviceId,
        reason: FarewellReason,
    },
    Cloud {
        online: bool,
        members: Vec<MemberPresence>,
    },
    /// El PC pide que este celular se conecte.
    Call {
        peer: DeviceId,
        want: SessionWant,
    },
    PowerResult {
        peer: DeviceId,
        result: PowerResult,
    },
    /// Este equipo es ayudante y le piden encender otro. Contestar con `wake_ack`.
    WakeRequest {
        peer: DeviceId,
        request: String,
        target: DeviceId,
        macs: Vec<[u8; 6]>,
    },
    WakeResult {
        peer: DeviceId,
        sent: bool,
    },
    /// El PC recibió la notificación, o su retirada; o, sin `ok`, no contestó.
    AlertEnded {
        peer: DeviceId,
        key: String,
        ok: bool,
    },

    // --- Con sesión abierta ---
    StreamInfo {
        peer: DeviceId,
        info: StreamInfo,
    },
    /// Ya hay imagen en la superficie.
    FirstFrame {
        peer: DeviceId,
    },
    /// El decodificador falló y se está recuperando; `fatal` si ya no puede.
    VideoProblem {
        peer: DeviceId,
        text: String,
        fatal: bool,
    },
    StreamEnded {
        peer: DeviceId,
        stream: StreamKind,
        reason: StreamEndReason,
    },
    /// El PC quiere ver este celular con estas condiciones.
    StartView {
        peer: DeviceId,
        view: ViewRequest,
    },
    StopView {
        peer: DeviceId,
        stream: StreamKind,
    },
    Clipboard {
        peer: DeviceId,
        text: String,
    },
    TypeText {
        peer: DeviceId,
        text: String,
    },
    Monitors {
        peer: DeviceId,
        monitors: Vec<MonitorInfo>,
    },
    Desktop {
        peer: DeviceId,
        state: DesktopState,
    },
    PowerCountdown {
        peer: DeviceId,
        action: PowerAction,
        seconds: u8,
    },
    CancelPower {
        peer: DeviceId,
    },
    /// Una vez por segundo.
    Stats {
        peer: DeviceId,
        stats: StatsJson,
    },
    /// El PC envía un archivo. Aceptar con `acceptFile` o rechazar con `refuse_file`.
    FileOffer {
        peer: DeviceId,
        id: u32,
        name: String,
        size: u64,
    },
    FileProgress {
        peer: DeviceId,
        id: u32,
        received: u64,
        size: u64,
    },
    FileEnded {
        peer: DeviceId,
        id: u32,
        ok: bool,
    },
    /// El codificador de este celular dejó de funcionar.
    CaptureFailed {
        text: String,
    },
    /// El PC no puede mostrar su pantalla. Detrás llega `stream_ended`.
    NoPicture {
        peer: DeviceId,
        why: NoPicture,
    },
    /// La app que se pidió con `want_app`. Desde aquí es un archivo como los demás: se acepta o se rechaza
    /// con ese `id`, y lo que falta lo cuentan `file_progress` y `file_ended`.
    AppOffer {
        peer: DeviceId,
        id: u32,
        version: String,
        size: u64,
    },
    /// El punto de encuentro dice que ese PC olvidó a este celular. No borra nada: solo lo cuenta.
    Forgotten {
        peer: DeviceId,
    },
    /// El PC que mira este celular quiere oírlo, o ya no. Contestar con `phone_sound`.
    SetAudio {
        peer: DeviceId,
        enabled: bool,
    },
    /// Lo que ese PC confirmó de un archivo que le envía este celular. El primero, con cero, dice que ya le toca; si se
    /// corta la conexión, vuelve a empezar.
    SendProgress {
        peer: DeviceId,
        id: u32,
        sent: u64,
        size: u64,
    },
    /// Cada envío termina una sola vez.
    SendEnded {
        peer: DeviceId,
        id: u32,
        how: SendEnd,
    },
}

/// Lo que Kotlin necesita saber de un equipo emparejado o presentado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerJson {
    pub id: DeviceId,
    pub kind: DeviceKind,
    pub name: String,
    pub macs: Vec<[u8; 6]>,
    /// El PC que lo presentó. El mismo equipo puede llegar una vez por cada PC.
    pub via: Option<DeviceId>,
}

/// Entrada remota que llega al celular, y también la poco frecuente que sale de él.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum InputJson {
    Button { button: MouseButton, down: bool, x: u16, y: u16 },
    Wheel { dx: i16, dy: i16 },
    Key { code: u16, down: bool },
    Text { text: String },
    Touch { id: u8, phase: TouchPhase, x: u16, y: u16 },
    Global { action: GlobalAction },
    ReleaseAll,
}

/// Un decodificador del celular. Con la lista se elige el más rápido y se sabe qué
/// ajustes de baja latencia probar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecoderJson {
    pub name: String,
    pub codec: Codec,
    pub hardware: bool,
    /// Declara `FEATURE_LowLatency`.
    pub low_latency: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatsJson {
    pub rtt_us: u32,
    pub target_bps: u32,
    pub received_bps: u32,
    pub loss_pct: f32,
    /// Cuadros mostrados en el último segundo.
    pub fps: f32,
    pub decode_us: u32,
    /// Desde la captura en el PC hasta que se entrega a la pantalla del celular.
    pub total_us: u32,
}

impl From<InputEvent> for InputJson {
    fn from(event: InputEvent) -> Self {
        match event {
            InputEvent::Button { button, down, pos } => Self::Button { button, down, x: pos.x, y: pos.y },
            InputEvent::Wheel { dx, dy } => Self::Wheel { dx, dy },
            InputEvent::Key { code, down } => Self::Key { code: code.0, down },
            InputEvent::Text(text) => Self::Text { text },
            InputEvent::Touch { id, phase, pos } => Self::Touch { id, phase, x: pos.x, y: pos.y },
            InputEvent::Global(action) => Self::Global { action },
            InputEvent::ReleaseAll => Self::ReleaseAll,
        }
    }
}

impl From<InputJson> for InputEvent {
    fn from(event: InputJson) -> Self {
        match event {
            InputJson::Button { button, down, x, y } => Self::Button { button, down, pos: Point { x, y } },
            InputJson::Wheel { dx, dy } => Self::Wheel { dx, dy },
            InputJson::Key { code, down } => Self::Key { code: KeyCode(code), down },
            InputJson::Text { text } => Self::Text(text),
            InputJson::Touch { id, phase, x, y } => Self::Touch { id, phase, pos: Point { x, y } },
            InputJson::Global { action } => Self::Global(action),
            InputJson::ReleaseAll => Self::ReleaseAll,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::BTreeSet;

    const EXAMPLES: &str = include_str!("../../../android/app/src/test/resources/contrato.json");

    /// Lee cada ejemplo y lo vuelve a escribir: debe quedar igual, sin campos de más ni de menos.
    fn check<T: Serialize + serde::de::DeserializeOwned>(section: &str) -> BTreeSet<String> {
        let all: Value = serde_json::from_str(EXAMPLES).unwrap();
        let mut tags = BTreeSet::new();
        for example in all[section].as_array().expect("falta la sección") {
            let parsed: T =
                serde_json::from_value(example.clone()).unwrap_or_else(|e| panic!("{example}: {e}"));
            assert_eq!(&without_nulls(serde_json::to_value(&parsed).unwrap()), example);
            tags.insert(example["t"].as_str().unwrap_or("").to_owned());
        }
        tags
    }

    /// Kotlin omite los campos nulos.
    fn without_nulls(value: Value) -> Value {
        match value {
            Value::Object(map) => {
                map.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, without_nulls(v))).collect()
            }
            Value::Array(items) => items.into_iter().map(without_nulls).collect(),
            other => other,
        }
    }

    #[test]
    fn los_ejemplos_coinciden_y_cubren_todo() {
        // Quien añada una variante debe añadir también su ejemplo.
        assert_eq!(check::<CommandJson>("commands").len(), 35);
        assert_eq!(check::<EventJson>("events").len(), 44);
        assert_eq!(check::<InputJson>("inputs").len(), 7);
        check::<Config>("config");
        check::<DecoderJson>("decoders");
    }

    /// Si dejaran de coincidir, al informe del celular le faltaría lo que anotó el núcleo.
    #[test]
    fn la_etiqueta_del_registro_es_la_misma_en_los_dos_lados() {
        let all: Value = serde_json::from_str(EXAMPLES).unwrap();
        assert_eq!(all["log_tag"], LOG_TAG);
    }

    /// Uno más largo no cabría en un mensaje, y el PC nunca contestaría.
    #[test]
    fn los_dos_lados_cortan_el_texto_por_el_mismo_sitio() {
        let all: Value = serde_json::from_str(EXAMPLES).unwrap();
        assert_eq!(all["max_shared_text"], MAX_SHARED_TEXT);
    }

    #[test]
    fn la_entrada_se_convierte_en_ambos_sentidos() {
        let all: Value = serde_json::from_str(EXAMPLES).unwrap();
        for example in all["inputs"].as_array().unwrap() {
            let json: InputJson = serde_json::from_value(example.clone()).unwrap();
            assert_eq!(InputJson::from(InputEvent::from(json.clone())), json);
        }
    }
}
