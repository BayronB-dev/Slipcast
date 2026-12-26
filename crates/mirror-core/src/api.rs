//! Contrato público del núcleo.

use mirror_proto::cloud::{MemberPresence, Why};
use mirror_proto::ipc::{AudioPacket, Outdated, PathKind, PortProblem, VideoPacket};
use mirror_proto::pairing::InviteError;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// Semilla de la clave Ed25519 del dispositivo. Quien usa el núcleo la guarda
/// (DPAPI en Windows, Keystore en Android); el núcleo nunca la escribe en disco.
#[derive(Clone)]
pub struct IdentitySeed(pub [u8; 32]);

impl std::fmt::Debug for IdentitySeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdentitySeed(oculta)")
    }
}

/// Un dispositivo emparejado, o presentado por uno que lo está. Contiene la clave del par:
/// guardar protegido.
///
/// Se distinguen por `id` y `via` juntos: dos PC pueden presentar al mismo ayudante, cada uno con
/// su propia clave.
#[derive(Clone, Serialize, Deserialize)]
pub struct PeerRecord {
    pub id: DeviceId,
    pub kind: DeviceKind,
    pub name: String,
    pub public_key: [u8; 32],
    pub pair_key: [u8; 32],
    pub paired_at_ms: u64,
    /// Direcciones que funcionaron, la más reciente primero (máximo 8).
    #[serde(default)]
    pub known_addrs: Vec<SocketAddr>,
    #[serde(default)]
    pub macs: Vec<[u8; 6]>,
    #[serde(default)]
    pub cloud_url: Option<String>,
    /// El pase que dio ese PC para entrar en su grupo del punto de encuentro, en base64url. Llega un instante
    /// después de unirse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_pass: Option<String>,
    /// El PC que lo presentó; vacío si el usuario lo emparejó. Con un presentado no hay sesiones:
    /// solo se le puede preguntar si está y pedirle que encienda ese PC.
    #[serde(default)]
    pub via: Option<DeviceId>,
}

impl std::fmt::Debug for PeerRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerRecord")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("via", &self.via)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct EndpointConfig {
    pub kind: DeviceKind,
    pub seed: IdentitySeed,
    pub name: String,
    pub app_version: String,
    pub peers: Vec<PeerRecord>,
    /// Puerto UDP preferido; 0 elige uno libre (pruebas).
    pub port: u16,
    /// El punto de encuentro de este PC. Un celular usa el de cada PC al que está unido.
    pub cloud_url: Option<String>,
    /// Abrir el puerto en el router. Solo tiene sentido en el PC.
    pub upnp: bool,
    /// Sin nube, sin STUN y sin UPnP.
    pub lan_only: bool,
    /// Solo pruebas: usar exclusivamente 127.0.0.1.
    pub loopback_only: bool,
}

#[derive(Clone, Debug)]
pub enum Command {
    // --- Unión, en el PC ---
    /// Abre la puerta: desde ahora se atiende a quien quiera unirse, y sale un [`Event::Invite`] con el
    /// código que hay que enseñar. Se cierra sola cuando alguien se une, a los 10 minutos o tras cinco
    /// peticiones fallidas; lo cuenta [`Event::PairingEnded`]. Si ya estaba abierta, empieza de cero.
    ///
    /// Con `cable` la invitación se entrega por adb: es una sola, vale dos minutos y no exige que los
    /// dos equipos estén en la misma red. Mientras tanto no puede unirse nadie más, y si esa petición
    /// no sale bien se cierra.
    BeginPairing {
        cable: bool,
    },
    /// El número que el usuario escribió tras [`Event::PairingAsk`].
    PairingNumber {
        digits: String,
    },
    /// Lo que el usuario contestó en Windows a [`Event::PairingApproval`]. Si no contesta no hace falta
    /// decir nada: caduca a los 65 segundos. Una respuesta a una pregunta que ya no vale se ignora.
    ApprovePairing {
        token: u32,
        yes: bool,
    },
    /// Cierra la puerta: la pantalla de unir dejó de estar a la vista. No sale ningún aviso.
    CancelPairing,

    // --- Unión, en el celular ---
    /// Busca en la red los PC con la pantalla de unir abierta; salen en [`Event::Near`]. Enciende la
    /// radio cada segundo: hay que apagarlo al dejar la pantalla, y se apaga solo a los 10 minutos.
    Seek {
        on: bool,
    },
    /// Pide unirse a uno de los de [`Event::Near`]. Contesta [`Event::JoinDigits`]. Sustituye a
    /// cualquier otro intento.
    JoinNear {
        addr: SocketAddr,
    },
    /// Acepta un código. `cable`: llegó por el receptor reservado a adb. Una invitación para el cable
    /// que llegue por otro lado, como la cámara, se rechaza. Sustituye a cualquier otro intento.
    AcceptInvite {
        text: String,
        cable: bool,
    },
    /// Deja de intentar unirse. No sale ningún aviso.
    CancelJoin,

    /// Deja de confiar en el dispositivo y corta su sesión.
    Forget {
        peer: DeviceId,
    },

    // --- Conexión ---
    /// Celular: conecta con el PC. Si ya hay sesión, solo actualiza lo que quiere ver.
    Connect {
        peer: DeviceId,
        want: SessionWant,
        view: Option<ViewRequest>,
    },
    Disconnect {
        peer: DeviceId,
    },
    /// PC: pide al celular que se conecte.
    Call {
        peer: DeviceId,
        want: SessionWant,
    },
    /// Pregunta si el equipo responde ahora mismo; termina en [`Event::Presence`].
    Probe {
        peer: DeviceId,
    },
    /// El sistema avisó de un cambio de red: revisar direcciones y reconectar.
    NetworkChanged,
    /// El equipo despertó, o la persona lo está mirando, en la misma red: comprobar que la nube sigue ahí sin
    /// abrir otra conexión si contesta.
    Awoke,
    /// Lo que este equipo contará de sí mismo.
    SetHostState(HostState),
    /// Envía un mensaje de señalización por todas las vías (encendido, energía). No necesita
    /// sesión. Un `Wake` se puede enviar también al ayudante que presentó el PC de `target`.
    Signal {
        peer: DeviceId,
        body: SignalBody,
    },
    /// Avisa a todos y espera hasta `Duration` a que salga; para apagado y suspensión.
    Farewell {
        reason: FarewellReason,
        wait: Duration,
    },
    /// En el PC: cambia [`EndpointConfig::cloud_url`].
    SetCloudUrl(Option<String>),
    SetLanOnly(bool),

    // --- Dentro de la sesión ---
    Video {
        peer: DeviceId,
        stream: StreamKind,
        packet: VideoPacket,
    },
    Audio {
        peer: DeviceId,
        packet: AudioPacket,
    },
    Ctl {
        peer: DeviceId,
        msg: CtlMsg,
    },
    Bulk {
        peer: DeviceId,
        msg: BulkMsg,
    },
    Input {
        peer: DeviceId,
        events: Vec<InputEvent>,
    },
    /// Posición del puntero: solo importa la última.
    Pointer {
        peer: DeviceId,
        pos: Point,
    },
    TouchMove {
        peer: DeviceId,
        touches: Vec<TouchPoint>,
    },
    Cursor {
        peer: DeviceId,
        cursor: CursorPos,
    },
    Report {
        peer: DeviceId,
        report: RxReport,
    },
    /// El decodificador necesita empezar de nuevo (superficie nueva, error).
    RequestKeyframe {
        peer: DeviceId,
        stream: StreamKind,
    },
    /// Límites para el control de tasa del video que se envía.
    BitrateLimits {
        peer: DeviceId,
        min_bps: u32,
        max_bps: u32,
    },
}

#[derive(Clone, Debug)]
pub enum Event {
    /// Puerto UDP definitivo; es siempre el primer evento.
    Listening {
        port: u16,
    },

    // --- Unión, en el PC ---
    /// El código que vale ahora. Sale al abrir la puerta y cada vez que cambia, también mientras se
    /// atiende a un celular: el código sigue sirviendo, y conviene que siga a la vista. Si trae `ended`,
    /// además terminó sin unir a nadie la petición que anunció [`Self::PairingAsk`] o
    /// [`Self::PairingApproval`], y ya no hay que pedir ni aceptar nada.
    Invite {
        text: String,
        ttl: Duration,
        ended: Option<PairingError>,
    },
    /// Un celular cercano quiere unirse: pedir al usuario las seis cifras que ve en él y pasarlas con
    /// [`Command::PairingNumber`]. Si se equivoca sale otra vez, con un intento menos.
    PairingAsk {
        name: String,
        left: u8,
    },
    /// Un celular que demostró saber el secreto quiere unirse: preguntar en Windows, con «No» de
    /// fábrica, y contestar con [`Command::ApprovePairing`]. El nombre lo escribe el otro equipo.
    PairingApproval {
        token: u32,
        name: String,
        kind: DeviceKind,
    },
    /// La puerta se cerró: porque alguien se unió, y ya salió su [`Event::PeerUpdated`], o por
    /// `reason`. Con [`Command::CancelPairing`] no sale.
    PairingEnded {
        paired: Option<DeviceId>,
        reason: Option<PairingError>,
    },

    // --- Unión, en el celular ---
    /// Los PC cercanos a los que se puede unir ahora. Sale al empezar a buscar y cuando la lista cambia.
    Near {
        pcs: Vec<NearPc>,
    },
    /// Enseñar estas cifras, que el usuario tiene que escribir en el PC. `left`: veces que aún puede
    /// equivocarse. Sale otra vez, con las mismas, tras cada equivocación.
    JoinDigits {
        digits: String,
        left: u8,
    },
    /// Los dos equipos ya se reconocieron: falta que el usuario acepte el aviso de Windows.
    JoinConfirm,
    /// El intento terminó. Si sale bien, lo que llega es un [`Event::PeerUpdated`].
    PairingFailed {
        reason: PairingError,
    },

    // --- Equipos conocidos ---
    /// Hay que guardar el registro. También se emite cuando cambia uno conocido y cuando un PC
    /// presenta a otro equipo: entonces trae `via`, y `newly_paired` es falso aunque sea nuevo,
    /// porque el usuario no emparejó nada.
    PeerUpdated {
        peer: PeerRecord,
        newly_paired: bool,
    },
    /// Borrar el registro con ese `id` y ese `via`: el otro equipo nos olvidó, o el PC que lo
    /// presentó ya no lo conoce.
    PeerGone {
        peer: DeviceId,
        via: Option<DeviceId>,
    },

    // --- Conexión ---
    /// `asked`: lo acaba de pedir el usuario. Si no, es la conexión que vuelve sola.
    Connecting {
        peer: DeviceId,
        want: SessionWant,
        view: Option<ViewRequest>,
        asked: bool,
    },
    Connected {
        peer: DeviceId,
        path: PathInfo,
    },
    /// La sesión sigue viva pero cambió de red o de vía.
    PathChanged {
        peer: DeviceId,
        path: PathInfo,
    },
    /// Sin datos: se está reconectando. El último cuadro debe seguir en pantalla.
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
    /// Está ahí, pero su versión de Slipcast no se entiende con la de este equipo. Sale con cada
    /// mensaje suyo; cuando llega uno que sí se entiende, sale `Presence`.
    Outdated {
        peer: DeviceId,
        which: Outdated,
    },
    /// Llamadas, energía y encendido: decide quien usa el núcleo.
    Signal {
        peer: DeviceId,
        msg_id: u64,
        body: SignalBody,
    },
    /// Qué fue de una notificación, o de su retirada: `ok` si el PC la recibió. Si otra de la misma `key` la sustituye
    /// antes, solo se cuenta la última.
    Alerted {
        peer: DeviceId,
        key: u64,
        ok: bool,
    },
    Cloud {
        online: bool,
        members: Vec<MemberPresence>,
    },
    /// El punto de encuentro no deja entrar en el grupo de ese PC. Se vuelve a intentar solo, con la calma
    /// que él pida. En un celular, [`Why::Revoked`] es que ese PC lo olvidó.
    CloudRefused {
        group: DeviceId,
        why: Why,
    },
    /// Resultado de abrir el puerto en el router.
    PortMapping {
        external: Option<SocketAddr>,
        error: Option<PortProblem>,
    },

    // --- Dentro de la sesión ---
    Video {
        peer: DeviceId,
        stream: StreamKind,
        packet: VideoPacket,
        arrival: FrameArrival,
    },
    Audio {
        peer: DeviceId,
        packet: AudioPacket,
    },
    Ctl {
        peer: DeviceId,
        msg: CtlMsg,
    },
    Bulk {
        peer: DeviceId,
        msg: BulkMsg,
    },
    /// En orden y sin duplicados.
    Input {
        peer: DeviceId,
        events: Vec<InputEvent>,
    },
    Pointer {
        peer: DeviceId,
        pointer: PointerState,
    },
    TouchMove {
        peer: DeviceId,
        touches: Vec<TouchPoint>,
    },
    Cursor {
        peer: DeviceId,
        cursor: CursorPos,
    },
    Report {
        peer: DeviceId,
        report: RxReport,
    },
    /// El receptor necesita un cuadro independiente.
    KeyframeNeeded {
        peer: DeviceId,
        stream: StreamKind,
    },
    /// El receptor no tiene estos cuadros: invalidarlos como referencia.
    FramesLost {
        peer: DeviceId,
        stream: StreamKind,
        first: u32,
        last: u32,
    },
    /// Tasa a la que conviene codificar.
    BitrateTarget {
        peer: DeviceId,
        bps: u32,
    },
    Stats {
        peer: DeviceId,
        stats: LinkStats,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum PairingError {
    #[error("el código no es de Slipcast")]
    NotAnInvite,
    #[error("el código está dañado o incompleto")]
    Corrupt,
    #[error("el código ya no vale")]
    Expired,
    #[error("demasiados intentos")]
    TooManyAttempts,
    /// En el PC, el celular dejó de insistir.
    #[error("el otro equipo no respondió; comprueba que ambos estén en la misma red")]
    NoAnswer,
    #[error("el PC está en otra red")]
    OtherNetwork,
    #[error("no se aceptó en el PC")]
    Declined,
    #[error("el número no coincidió ninguna de las tres veces")]
    WrongDigits,
    /// El código es de otra versión.
    #[error("hay que actualizar Slipcast en los dos equipos")]
    Outdated,
    /// Solo en el PC: alguien más lo leyó, y a los dos celulares se les dice que ya no vale.
    #[error("dos celulares usaron el mismo código")]
    Reused,
}

impl From<InviteError> for PairingError {
    fn from(error: InviteError) -> Self {
        match error {
            InviteError::NotAnInvite => Self::NotAnInvite,
            InviteError::Corrupt => Self::Corrupt,
            InviteError::Outdated => Self::Outdated,
        }
    }
}

/// Un PC con la pantalla de unir abierta.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearPc {
    pub name: String,
    pub addr: SocketAddr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisconnectReason {
    /// Lo pidió este equipo.
    Local,
    /// Se despidió el otro.
    Remote,
    Rejected,
    /// No se encontró ninguna vía dentro del plazo.
    Unreachable,
    /// Se perdió la conexión y se agotaron los reintentos.
    Lost,
    Forgotten,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reachability {
    Local,
    Cloud,
    /// Nadie responde por ninguna vía.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathInfo {
    pub kind: PathKind,
    pub remote: SocketAddr,
    pub local_ip: Option<IpAddr>,
}

/// Tiempos de llegada de un cuadro, en el reloj monótono local.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameArrival {
    pub first_packet_us: u64,
    pub complete_us: u64,
    /// Momento de la captura traducido al reloj local; `None` hasta sincronizar.
    pub captured_local_us: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkStats {
    pub rtt_us: u32,
    pub target_bps: u32,
    pub sent_bps: u32,
    pub received_bps: u32,
    pub loss_pct: f32,
    pub frames_received: u32,
    pub frames_lost: u32,
}

/// Recibe los eventos en el hilo de red: debe volver enseguida.
pub trait EventSink: Send + 'static {
    fn on_event(&mut self, event: Event);
}

impl<F: FnMut(Event) + Send + 'static> EventSink for F {
    fn on_event(&mut self, event: Event) {
        self(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lo que guarda un celular de su PC, como lo escribió la 0.4.0. Lo de los PC se comprueba en `store.rs`, de
    /// `slipcast-host`.
    #[test]
    fn los_registros_de_la_0_4_0_se_siguen_leyendo() {
        let mut saved = serde_json::json!({
            "id": DeviceId([1; 16]),
            "kind": "pc",
            "name": "PC de la sala",
            "public_key": vec![2; 32],
            "pair_key": vec![3; 32],
            "paired_at_ms": 5,
            "known_addrs": ["192.168.1.10:47820"],
            "macs": [[1, 2, 3, 4, 5, 255]],
            "cloud_url": "https://ejemplo.workers.dev",
            "cloud_pass": "cGFzZQ",
            "via": null,
        });
        let read = |saved: &serde_json::Value| serde_json::from_value::<PeerRecord>(saved.clone()).unwrap();
        assert_eq!(serde_json::to_value(read(&saved)).unwrap(), saved);
        // De un ayudante presentado no hay nube ni pase. Tampoco pase si la app se cerró antes de que llegara.
        (saved["via"], saved["cloud_url"]) = (serde_json::json!(DeviceId([9; 16])), serde_json::Value::Null);
        saved.as_object_mut().unwrap().remove("cloud_pass");
        assert_eq!((read(&saved).via, read(&saved).cloud_pass), (Some(DeviceId([9; 16])), None));
        assert_eq!(serde_json::to_value(read(&saved)).unwrap(), saved);
    }
}
