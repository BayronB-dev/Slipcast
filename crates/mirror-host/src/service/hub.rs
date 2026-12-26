//! El estado central: recibe lo que cuentan el núcleo, el agente y la interfaz y decide
//! qué hace cada uno. No espera a nadie ni toca Windows, así que se prueba entero.
//!
//! Reglas que lo guían:
//! - Solo hay un espectador del PC. El último que entra se queda con la imagen, y solo
//!   quien mira maneja el teclado y el ratón.
//! - Sin nadie mirando no se captura.
//! - Un corte suelta toda la entrada enseguida; la imagen se para hasta que vuelva.
//! - Que el agente caiga no se nota en la conexión: al volver sigue donde estaba.
//! - Un celular nuevo entra solo con la pantalla de unir abierta en una ventana y con el sí que la persona
//!   le dé a Windows. La ventana no puede darlo por ella.
//! - Con alguien usando Slipcast no se cambia de versión.

use super::arrivals::{is_from_phone, Arrivals};
use super::cloud;
use super::consent::{self, shown_name, Newcomer};
use super::files::Transfers;
use super::notices::Notices;
use super::orders::{Input, Orders, Output, UiId};
use super::power::{farewell, Countdown, Tick, FAREWELL};
use super::quality::{anyone, Change, Director};
use super::store::Saved;
use super::untold::{Arrived, Untold};
use super::updates::{Scene, Updates};
use crate::agent::video::trial::Note;
use mirror_core::clock::unix_ms;
use mirror_core::files::Effect;
use mirror_core::{Command, DisconnectReason, Event, LinkStats, PairingError, PeerRecord, Reachability};
use mirror_proto::cloud::Why;
use mirror_proto::ipc::*;
use mirror_proto::language::Both;
use mirror_proto::pairing::invite_link;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::{say, DeviceId, DeviceKind, Language};
use mirror_setup::life::Life;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// Si el celular no termina de conectar en este tiempo, se deja de capturar para él.
const EARLY_PATIENCE: Duration = Duration::from_secs(15);
/// Lo que se espera a que un celular al que se llamó aparezca y mande su imagen.
const PHONE_PATIENCE: Duration = Duration::from_secs(20);
/// Con Windows bloqueado nadie ve los celulares abiertos en este PC. Pasado este rato se dejan de ver, y así pueden
/// apagar la pantalla: toda la noche encendida los dejaría sin batería.
const UNSEEN_PATIENCE: Duration = Duration::from_secs(30);
/// Quien deja de ver el PC sin colgar, porque está enviando algo, puede volver enseguida. Pasado este rato es que ya
/// terminó: lo mismo que tarda la app en despedirse cuando nadie vuelve a ella.
const LEFT_PATIENCE: Duration = Duration::from_secs(60);
/// La interfaz no necesita más de diez estados por segundo.
const STATE_EVERY: Duration = Duration::from_millis(100);
/// Lo que se espera antes de repetir algo a un celular que no hace caso.
const REPEAT: Duration = Duration::from_secs(1);
/// Windows no dice si se apaga o se reinicia; Slipcast lo sabe si lo pidió hace poco.
const DECISION_LIFE: Duration = Duration::from_secs(300);
/// Lo que puede tardar en irse un equipo que se reinicia para abrir el BIOS, contando con que un programa
/// lo retenga y haya que decirle a Windows que siga. Más tarde es que se canceló, y nadie lo cuenta.
const FIRMWARE_LIFE: Duration = Duration::from_secs(120);

/// Un agente que no contesta está colgado, y uno que no manda ni un cuadro, también:
/// con la pantalla quieta salen dos por segundo.
const PING_EVERY: Duration = Duration::from_secs(3);
const PONG_PATIENCE: Duration = Duration::from_secs(9);
/// Con agente, este hilo despierta al menos cada [`PING_EVERY`]. Un salto mayor es que el PC durmió.
const SLEPT: Duration = Duration::from_secs(8);
const SILENCE_PATIENCE: Duration = Duration::from_secs(6);
/// Hay averías que solo se arreglan empezando de nuevo, como actualizar el controlador
/// de video en marcha.
const FAILURE_PATIENCE: Duration = Duration::from_secs(12);
/// Sin un solo cuadro en este tiempo, hay que decírselo a quien espera verlo. Da para que el agente que releva
/// a uno mudo ([`SILENCE_PATIENCE`]) llegue a mandar imagen, y para despertar un monitor.
const DARK_PATIENCE: Duration = Duration::from_secs(8);
/// Lo que tarda un agente en preparar su primer codificador. Si cae antes, la culpa es de ese codificador.
const WARM_UP: Duration = Duration::from_secs(5);
/// Las veces que puede tirar al agente un mismo codificador, o dejarlo mudo, antes de prescindir de él.
const MAX_FALLS: usize = 2;
/// Entre reinicios se espera cada vez más: quizá solo está apagado el monitor.
const RESTART_GAP: Duration = Duration::from_secs(30);
const MAX_RESTART_GAP: Duration = Duration::from_secs(600);

const MAX_NAME: usize = 60;
const MAX_VERSION: usize = 24;

/// Lo que no cambia mientras el servicio corre.
#[derive(Clone, Debug)]
pub struct Setup {
    pub id: DeviceId,
    pub name: String,
    pub version: String,
    pub can_suspend: bool,
    /// El punto de encuentro de Slipcast. Compilado para pruebas, ninguno.
    pub official: Option<String>,
    /// La página de la que un celular descarga la app: `https://servidor`. Compilado para pruebas, ninguna.
    pub page: Option<String>,
    /// La versión de Windows, para Diagnóstico.
    pub windows: String,
    /// El puerto que se pidió; 0 si daba igual.
    pub port: u16,
    /// Lo que hay forzado en `desarrollo.json`, si existe.
    pub development: Option<String>,
    /// El agente ve también los avisos de administrador y el inicio de sesión. El de la consola, no.
    pub sees_secure: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Link {
    #[default]
    Down,
    Connecting,
    Up,
    Interrupted,
}

/// Un dispositivo emparejado y lo que se sabe ahora de él.
struct Peer {
    record: PeerRecord,
    link: Link,
    path: Option<PathKind>,
    /// Por dónde llegó la última vez: lo más probable es que repita.
    last_path: PathKind,
    /// Lo que quiere ver del PC, según lo último que pidió.
    view: Option<ViewRequest>,
    /// Otro le quitó la imagen, o se la cortaron desde el PC: volver a conectar solo no
    /// se la devuelve, tiene que pedirla.
    dismissed: bool,
    /// Se conectó porque el PC lo llamó, así que lo despide el PC.
    called: bool,
    /// Vio el PC en algún momento de esta conexión.
    was_viewer: bool,
    /// Cuándo dejó de verlo, si la conexión sigue y no ha vuelto.
    left_at: Option<Instant>,
    /// Última vez que se le pidió dejar de mandar una imagen que nadie ve.
    hushed_at: Option<Instant>,
    phone: Option<PhoneState>,
    stats: Option<LinkStats>,
    report: Option<RxReport>,
    /// Tasa que dio cada tipo de vía la última vez.
    known_bps: [Option<u32>; 3],
    near: bool,
    cloud: bool,
    outdated: Option<Outdated>,
    version: Option<String>,
    last_seen_ms: u64,
    pointer_seq: u32,
    /// Resumen del último texto que copió, para no devolvérselo.
    copied: Option<u64>,
}

impl Peer {
    fn new(record: PeerRecord) -> Self {
        Self {
            record,
            link: Link::Down,
            path: None,
            last_path: PathKind::Local,
            view: None,
            dismissed: false,
            called: false,
            was_viewer: false,
            left_at: None,
            hushed_at: None,
            phone: None,
            stats: None,
            report: None,
            known_bps: [None; 3],
            near: false,
            cloud: false,
            outdated: None,
            version: None,
            last_seen_ms: 0,
            pointer_seq: 0,
            copied: None,
        }
    }
}

/// Quien está mirando el PC.
struct Viewer {
    peer: DeviceId,
    director: Director,
    /// Todavía no conectó: la captura se adelanta, pero no para siempre.
    early_until: Option<Instant>,
    /// Se cortó la conexión: no se captura hasta que vuelva.
    paused: bool,
    /// Desde cuándo no ve nada nuevo, y si ya se le dijo. Que releven al agente no lo cambia.
    dark_since: Instant,
    told_dark: bool,
}

/// Un celular que se está viendo en la interfaz.
struct Watch {
    ui: UiId,
    view: ViewRequest,
    /// Hasta cuándo se espera su imagen; `None` cuando ya llega.
    until: Option<Instant>,
    /// A la interfaz le falta un cuadro: nada le sirve hasta la próxima clave.
    needs_key: bool,
    asked_key_at: Instant,
}

/// La ventana que tiene a la vista la pantalla de unir.
struct Pairing {
    ui: UiId,
    /// Para preparar un celular por cable.
    cable: bool,
    /// Por quién está preguntando Windows.
    asking: Option<u32>,
    /// Lo rechazado no lo rechazó la persona: no hubo a quién preguntar.
    unattended: bool,
}

/// Por qué se da por perdido a un agente que sigue en marcha.
#[derive(Clone, Copy, PartialEq)]
enum Doubt {
    Frozen,
    Silent,
    /// Dice qué le pasa, y no se le pasa. La culpa no es del codificador: quizá solo está apagado el monitor.
    Failing,
}

impl Doubt {
    fn text(self) -> &'static str {
        match self {
            Self::Frozen => "no contesta",
            Self::Silent => "no manda imagen",
            Self::Failing => "sigue fallando",
        }
    }
}

struct Agent {
    up: bool,
    /// Cayó sin avisar, o no se sabe cómo acabó el de la ejecución anterior del servicio:
    /// puede haber dejado algo pulsado.
    crashed: bool,
    starts: u32,
    /// La sesión de Windows en la que está, o estuvo el último.
    session: Option<u32>,
    monitors: Vec<MonitorInfo>,
    desktop: DesktopState,
    info: Option<StreamInfo>,
    stats: Option<EncoderStats>,
    cursor: Option<CursorPos>,
    /// Lo que puede este PC, según el último que lo contó: el siguiente podrá lo mismo.
    ability: VideoAbility,
    /// Por dónde codifica este, y desde cuándo está listo.
    step: Option<(Via, Codec)>,
    ready_at: Option<Instant>,
    /// Con qué codificador iba cada vez que se cayó o se quedó mudo, y con cuáles ya no se prueba. Solo hasta
    /// que el servicio vuelva a arrancar: un mal día del controlador no puede estropear un PC para siempre.
    falls: Vec<(Via, Codec)>,
    avoided: Vec<(Via, Codec)>,
    /// El último al que se culpó, mientras no se sepa en qué sesión de Windows está el siguiente agente.
    blamed: Option<(Via, Codec)>,
    /// Por qué no da imagen, según él mismo, y de qué pantalla. Con dos gráficas, la de una puede no dejarse
    /// capturar y la de la otra sí.
    no_picture: Option<(NoPicture, u8)>,
    failure: Option<Both>,
    failing_since: Option<Instant>,
    /// Última señal del video, y último latido enviado y contestado.
    video_at: Instant,
    ping_at: Instant,
    pong_at: Instant,
    /// Antes de esto no se le vuelve a dar por perdido.
    trusted_until: Instant,
    restart_gap: Duration,
}

/// «Probar el video».
#[derive(Default)]
struct Trial {
    running: bool,
    /// Las ventanas que esperan el resultado.
    askers: Vec<UiId>,
    /// Lo que dejó escrito la última. Se redacta al enseñarlo, en el idioma de cada ventana.
    notes: Vec<Note>,
}

/// Una interfaz conectada.
#[derive(Default)]
struct Ui {
    /// Pidió estar al tanto.
    subscribed: bool,
    /// En el que lee quien la tiene delante.
    language: Language,
}

pub struct Hub {
    setup: Setup,
    seed: Saved,
    peers: BTreeMap<DeviceId, Peer>,
    names: BTreeMap<DeviceId, String>,
    settings: Settings,

    viewer: Option<Viewer>,
    /// Por qué no llegó la imagen la última vez que alguien quiso verla, si podía pasarse sola.
    dark: Option<NoPicture>,
    watches: BTreeMap<DeviceId, Watch>,
    transfers: Transfers,
    /// Lo que envían los celulares.
    arrivals: Arrivals,
    countdown: Option<Countdown>,
    /// Acción ya decidida que espera a que salga la despedida.
    leaving: Option<(Instant, PowerAction, bool)>,
    /// Por qué se va el equipo, si lo decidió Slipcast, y si al volver debe abrir el BIOS.
    decided: Option<(Instant, FarewellReason, bool)>,
    /// Cuándo avisó Windows de que el equipo se iba, o se dormía.
    left_at: Option<Instant>,
    agent: Agent,
    /// Si hay alguien con la sesión de Windows abierta, y si está bloqueada. Y desde cuándo lo está.
    session: (bool, bool),
    locked_at: Option<Instant>,
    wake: WakeStatus,

    uis: BTreeMap<UiId, Ui>,
    pairing: Option<Pairing>,
    cloud_online: bool,
    cloud_refused: Option<CloudRefusal>,
    /// Si está enchufado, y si se le pidió a Windows que no lo suspenda solo.
    mains: bool,
    staying: bool,
    port: Option<u16>,
    port_open: Option<bool>,
    port_problem: Option<PortProblem>,
    trial: Trial,
    updates: Option<Updates>,
    /// Las notificaciones de los celulares.
    notices: Notices,
    /// Lo que enviaron y no se le ha podido contar a quien lo recibió.
    untold: Untold,

    /// Cambió algo que la interfaz o los demás equipos deben saber.
    dirty: bool,
    told_state: Option<UiState>,
    told_update: Option<UpdateState>,
    told_host: Option<HostState>,
    told_at: Instant,
    started: Instant,
    now: Instant,
    out: Orders,
}

impl Hub {
    pub fn new(setup: Setup, saved: Saved, now: Instant) -> Self {
        let peers = saved.peers.iter().map(|record| (record.id, Peer::new(record.clone()))).collect();
        Self {
            setup,
            peers,
            names: saved.names.clone(),
            settings: saved.settings.clone(),
            seed: saved,
            viewer: None,
            dark: None,
            watches: BTreeMap::new(),
            transfers: Transfers::default(),
            arrivals: Arrivals::default(),
            countdown: None,
            leaving: None,
            decided: None,
            left_at: None,
            agent: Agent {
                up: false,
                crashed: true,
                starts: 0,
                session: None,
                monitors: Vec::new(),
                desktop: DesktopState::default(),
                info: None,
                stats: None,
                cursor: None,
                ability: anyone(),
                step: None,
                ready_at: None,
                falls: Vec::new(),
                avoided: Vec::new(),
                blamed: None,
                no_picture: None,
                failure: None,
                failing_since: None,
                video_at: now,
                ping_at: now,
                pong_at: now,
                trusted_until: now,
                restart_gap: RESTART_GAP,
            },
            session: (false, false),
            locked_at: None,
            wake: WakeStatus::default(),
            uis: BTreeMap::new(),
            pairing: None,
            cloud_online: false,
            cloud_refused: None,
            mains: false,
            staying: false,
            port: None,
            port_open: None,
            port_problem: None,
            trial: Trial::default(),
            updates: None,
            notices: Notices::default(),
            untold: Untold::default(),
            dirty: true,
            told_state: None,
            told_update: None,
            told_host: None,
            told_at: now,
            started: now,
            now,
            out: Orders::default(),
        }
    }

    /// Solo quien sabe cambiar la versión instalada busca otras.
    pub fn with_updates(self, updates: Option<Updates>) -> Self {
        Self { updates, ..self }
    }

    /// Atiende algo que acaba de pasar. Después hay que recoger lo decidido con
    /// [`Self::take_outputs`].
    pub fn handle(&mut self, input: Input, now: Instant) {
        self.set_clock(now);
        match input {
            Input::Core(event) => self.core_event(event),
            Input::Agent(message) => self.agent_message(message),
            Input::AgentGone { by_itself } => {
                if by_itself {
                    self.blame_encoder();
                    if let Some(updates) = &mut self.updates {
                        updates.agent_fell(now);
                    }
                }
                self.agent_gone();
            }
            Input::Ui(ui, request) => self.ui_request(ui, request),
            Input::UiGone(ui) => self.ui_gone(ui),
            Input::PhoneVideoDropped(ui) => self.phone_video_dropped(ui),
            Input::File { transfer, news } => {
                let peer = self.transfers.peer(transfer);
                let connected = peer.is_some_and(|id| self.link(id) == Link::Up);
                self.transfers.news(transfer, news, connected, now, &mut self.out);
                if let Some(id) = peer {
                    self.reach_or_leave(id);
                }
            }
            Input::Arriving(Effect::Send(peer, msg)) => self.out.core(Command::Bulk { peer, msg }),
            Input::Arriving(Effect::Event(event)) => {
                self.arrivals.happened(event, || self.transfers.number(), now, &mut self.out);
            }
            Input::Landed { peer, id, place } => self.arrivals.landed(peer, id, place, now, &mut self.out),
            Input::Desktop { user_session, locked } => self.set_session(user_session, locked),
            Input::Wake(wake) => {
                self.dirty |= self.wake != wake;
                self.wake = wake;
            }
            Input::Leaving(reason) => {
                let decided = self.decided.filter(|(at, ..)| now < *at + DECISION_LIFE);
                let (reason, firmware) = match (reason, decided) {
                    (FarewellReason::Shutdown, Some((at, decided, firmware))) => {
                        (decided, firmware && now < at + FIRMWARE_LIFE)
                    }
                    (other, _) => (other, false),
                };
                if firmware {
                    // Ahora y no al pedirlo: la placa lo recuerda hasta cumplirlo, y si un programa
                    // hubiera impedido este reinicio, el BIOS se abriría por sorpresa en otro.
                    self.out.push(Output::OpenFirmware);
                }
                self.left_at = Some(now);
                self.out.core(Command::Farewell { reason, wait: FAREWELL });
            }
            Input::NetworkChanged => self.out.core(Command::NetworkChanged),
            Input::Mains(mains) => self.mains = mains,
            Input::Awake => {
                // Si lo que decidió Slipcast fue dormirlo, ya está hecho: lo próximo será por otra cosa.
                self.decided = None;
                self.out.core(Command::NetworkChanged);
                self.renew_stay();
            }
            Input::Answered { token, answer } => self.answered(token, answer),
            Input::NotAdmin(ui) => self.refuse_pairing(ui),
            Input::VideoTested(notes) => {
                (self.trial.running, self.trial.notes) = (false, notes);
                for ui in std::mem::take(&mut self.trial.askers) {
                    self.tell_diagnostics(ui);
                }
            }
            Input::Reported { ui, text } => self.out.ui(ui, UiEvent::Report { text }),
            Input::Update(news) => {
                if let Some(updates) = &mut self.updates {
                    updates.news(news, now, unix_ms());
                }
            }
            Input::Unseen(missed) => missed.into_iter().for_each(|(id, key)| self.notices.unseen(id, key)),
            Input::Untold(arrived) => {
                // Pudo olvidarse ese celular mientras se intentaba.
                if arrived.sender().is_some_and(|id| self.peers.contains_key(&id)) {
                    self.untold.wait(*arrived, now);
                }
            }
        }
        self.review(now);
    }

    pub fn take_outputs(&mut self) -> Vec<Output> {
        self.out.take()
    }

    /// El reloj de Windows cuenta también el tiempo dormido, y el agente durmió con el PC: que no contestara
    /// no quiere decir nada.
    fn set_clock(&mut self, now: Instant) {
        if now.saturating_duration_since(self.now) > SLEPT {
            let agent = &mut self.agent;
            (agent.video_at, agent.ping_at, agent.pong_at) = (now, now, now);
            agent.failing_since = agent.failing_since.map(|_| now);
            self.viewer.iter_mut().for_each(|viewer| viewer.dark_since = now);
            // Se pidió antes de dormir: apagarlo ahora sorprendería a quien acaba de despertarlo.
            self.cancel_power();
            // Con la suspensión moderna, Windows no siempre avisa al despertar.
            self.renew_stay();
        }
        self.now = now;
    }

    /// Lo que depende del tiempo. Hay que llamarla al vencer [`Self::deadline`].
    pub fn review(&mut self, now: Instant) {
        self.set_clock(now);
        self.review_power();
        self.review_viewer();
        self.review_left();
        self.review_watches();
        self.transfers.review(now, &mut self.out);
        self.review_arrivals();
        self.review_agent();
        self.review_stay();
        self.review_updates();
        self.tell_state();
    }

    /// Cuándo hay que volver a llamar a [`Self::review`] aunque no pase nada.
    pub fn deadline(&self) -> Option<Instant> {
        let viewer = self.viewer.as_ref().and_then(|viewer| {
            let director = (!viewer.paused).then(|| viewer.director.deadline()).flatten();
            director.into_iter().chain(viewer.early_until).chain(self.dark_deadline()).min()
        });
        let state = self.dirty.then(|| self.told_at + STATE_EVERY);
        [
            self.countdown.map(|countdown| countdown.deadline()),
            self.leaving.map(|(at, ..)| at),
            viewer,
            self.peers.values().filter_map(|peer| peer.left_at).min().map(|at| at + LEFT_PATIENCE),
            self.watches.values().filter_map(|watch| watch.until).min(),
            self.locked_at.filter(|_| !self.watches.is_empty()).map(|at| at + UNSEEN_PATIENCE),
            self.transfers.deadline(),
            self.arrivals.deadline(),
            self.agent.up.then(|| self.agent_deadline()),
            self.updates.as_ref().and_then(Updates::deadline),
            state,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn link(&self, id: DeviceId) -> Link {
        self.peers.get(&id).map_or(Link::Down, |peer| peer.link)
    }

    fn ctl(&mut self, peer: DeviceId, msg: CtlMsg) {
        self.out.core(Command::Ctl { peer, msg });
    }

    fn save(&mut self) {
        let mut saved = self.seed.clone();
        saved.peers = self.peers.values().map(|peer| peer.record.clone()).collect();
        saved.names = self.names.clone();
        saved.settings = self.settings.clone();
        self.out.push(Output::Save(Box::new(saved)));
    }

    // ------------------------------------------------------------ El núcleo

    fn core_event(&mut self, event: Event) {
        match event {
            Event::Listening { port } => self.port = Some(port),
            Event::Invite { text, ttl, ended } => {
                let ended = ended.map(|why| self.pairing_problem(why));
                let ttl_secs = ttl.as_secs().min(u16::MAX.into()) as u16;
                // Por el cable no lo lee ninguna cámara: va tal cual.
                let by_cable = self.pairing.as_ref().is_some_and(|pairing| pairing.cable);
                let page = self.setup.page.as_deref().filter(|_| !by_cable);
                let text = page.map_or(text.clone(), |page| invite_link(page, &text));
                self.tell_pairing(UiEvent::Invite { text, ttl_secs, ended });
            }
            Event::PairingAsk { name, left } => {
                let name = shown_name(&name, self.pairing_language());
                self.tell_pairing(UiEvent::PairingAsk { name, left });
            }
            Event::PairingApproval { token, name, kind } => self.ask_windows(token, &name, kind),
            Event::PairingEnded { paired, reason } => self.pairing_ended(paired, reason),
            Event::PeerUpdated { peer, newly_paired } => self.peer_updated(peer, newly_paired),
            Event::PeerGone { peer, .. } => self.remove(peer),

            Event::Connecting { peer, want, view, asked } => self.connecting(peer, want, view, asked),
            Event::Connected { peer, path } => self.connected(peer, path.kind),
            Event::PathChanged { peer, path } => self.path_changed(peer, path.kind),
            Event::Interrupted { peer } => self.interrupted(peer),
            Event::Disconnected { peer, reason } => self.disconnected(peer, reason),
            Event::Presence { peer, reachable, state } => {
                let here = reachable != Reachability::None;
                self.with(peer, |peer| {
                    if peer.link == Link::Down {
                        // Con una conexión abierta es ella quien dice si está.
                        peer.near = here;
                    }
                    if here {
                        (peer.last_seen_ms, peer.outdated) = (unix_ms(), None);
                    }
                    if let Some(state) = state {
                        peer.version = shown_version(&state.app_version);
                        if let Some(phone) =
                            peer.phone.as_mut().filter(|phone| state.remote_ready && lacks(phone))
                        {
                            // Sin poder manejarlo contaba que tampoco se podía escribir. Ahora no se sabe: lo dirá al
                            // conectar, y mientras tanto no hay que pedir nada.
                            phone.can_type |= !phone.can_control;
                            (phone.can_capture, phone.can_control) = (true, true);
                        }
                    }
                });
            }
            Event::Outdated { peer, which } => {
                self.with(peer, |peer| (peer.last_seen_ms, peer.outdated) = (unix_ms(), Some(which)));
            }
            Event::Signal { peer, msg_id, body } => self.signal(peer, msg_id, body),
            Event::Cloud { online, members } => {
                self.cloud_online = online;
                if online {
                    self.cloud_refused = None;
                }
                for (id, peer) in &mut self.peers {
                    let member = members.iter().find(|member| member.id == *id);
                    let before = std::mem::replace(&mut peer.cloud, member.is_some_and(|m| m.online));
                    let same = peer.version.as_ref() == Some(&self.setup.version);
                    if peer.cloud && !before && (peer.outdated.is_some() || !same) {
                        // Quizá vuelve porque lo actualizaron, y la nube no sabe de versiones.
                        self.out.core(Command::Probe { peer: *id });
                    }
                    peer.last_seen_ms = peer.last_seen_ms.max(member.map_or(0, |member| member.last_seen_ms));
                }
                self.dirty = true;
            }
            Event::CloudRefused { why, .. } => {
                self.cloud_refused = match why {
                    Why::Closed | Why::Busy => Some(CloudRefusal::Closed),
                    Why::Blocked => Some(CloudRefusal::Blocked),
                    // Lo demás se arregla solo, y la persona no puede hacer nada.
                    _ => None,
                };
                self.dirty = true;
            }
            Event::PortMapping { external, error } => {
                (self.port_open, self.port_problem) = (Some(external.is_some()), error);
                self.dirty = true;
            }

            Event::Video { peer, stream: StreamKind::PhoneScreen, packet, arrival } => {
                self.phone_video(peer, packet, arrival);
            }
            Event::Audio { peer, packet } => self.phone_audio(peer, packet),
            Event::Ctl { peer, msg } => self.message(peer, msg),
            Event::Bulk { peer, msg: BulkMsg::WantApp } => {
                log::info!("«{}» quiere la app de este PC", self.name_of(peer));
                self.transfers.want_app(peer, &self.setup.version, self.now, &mut self.out);
            }
            Event::Bulk { peer, msg } if is_from_phone(&msg) => self.receive(peer, msg),
            Event::Bulk { peer, msg } => {
                self.transfers.message(peer, msg, self.now, &mut self.out);
                self.reach_or_leave(peer);
            }
            Event::Input { peer, events } if self.controls(peer) => self.out.agent(ToAgent::Input(events)),
            Event::Pointer { peer, pointer } => {
                self.with_quietly(peer, |peer| peer.pointer_seq = pointer.seq);
                self.point(peer, pointer);
            }
            Event::TouchMove { peer, touches } => {
                // El primer dedo hace de ratón. No trae número: vale el último que hubo.
                let seq = self.peers.get(&peer).map_or(0, |peer| peer.pointer_seq);
                if let Some(touch) = touches.first() {
                    self.point(peer, PointerState { seq, pos: touch.pos });
                }
            }
            Event::Report { peer, report } => self.with_quietly(peer, |peer| peer.report = Some(report)),
            Event::KeyframeNeeded { peer, stream: StreamKind::PcScreen } if self.shows(peer) => {
                self.out.agent(ToAgent::Keyframe);
            }
            Event::FramesLost { peer, stream: StreamKind::PcScreen, first, last } if self.shows(peer) => {
                self.out.agent(ToAgent::Invalidate { first, last });
            }
            Event::BitrateTarget { peer, bps } => self.bitrate_target(peer, bps),
            Event::Stats { peer, stats } => self.with(peer, |peer| peer.stats = Some(stats)),
            // Lo demás solo le interesa a un celular, o es de quien ya no mira.
            _ => {}
        }
    }

    fn with(&mut self, id: DeviceId, change: impl FnOnce(&mut Peer)) {
        self.with_quietly(id, change);
        self.dirty = true;
    }

    /// Para lo que cambia muchas veces por segundo y no se muestra.
    fn with_quietly(&mut self, id: DeviceId, change: impl FnOnce(&mut Peer)) {
        if let Some(peer) = self.peers.get_mut(&id) {
            change(peer);
        }
    }

    fn connecting(&mut self, id: DeviceId, want: SessionWant, view: Option<ViewRequest>, asked: bool) {
        let Some(peer) = self.peers.get_mut(&id) else { return };
        peer.view = view.filter(|view| want.view_pc && view.stream == StreamKind::PcScreen);
        if peer.link == Link::Down {
            peer.link = Link::Connecting;
        }
        // Si lo acaba de pedir el usuario, vale aunque la conexión anterior de su app, que
        // murió sin despedirse, todavía parezca viva.
        peer.dismissed &= !asked;
        self.dirty = true;
        // Adelantar la captura ahorra la mitad de la espera hasta la primera imagen. Si
        // otro está mirando no se le quita hasta que este conecte de verdad.
        if let Some(view) = peer.view.clone().filter(|_| self.viewer.is_none() && !peer.dismissed) {
            self.show_to(id, view, true);
        }
    }

    fn connected(&mut self, id: DeviceId, path: PathKind) {
        let Some(peer) = self.peers.get_mut(&id) else { return };
        peer.link = Link::Up;
        (peer.path, peer.last_path) = (Some(path), path);
        peer.last_seen_ms = unix_ms();
        log::info!("«{}» conectado ({path:?})", peer.record.name);
        // Está despierto: es el momento de saber qué versión lleva.
        self.out.core(Command::Probe { peer: id });
        let (view, dismissed) = (peer.view.clone(), peer.dismissed);
        self.dirty = true;
        match view {
            // La recupera sola tras un corte, pero mientras tanto se la quedó otro.
            Some(_) if dismissed => self.end_for(id, StreamEndReason::StoppedLocally),
            Some(view) => self.show_to(id, view, false),
            // Salió de la sesión durante un corte: quizá no llegue a decirlo.
            None if self.shows(id) => self.left(id),
            None => {}
        }
        if let Some(watch) = self.watches.get_mut(&id) {
            watch.needs_key = true;
            // Tras un corte, lo que hay en el visor es de antes: tiene que volver a llegar, o hay que decirlo.
            watch.until.get_or_insert(self.now + PHONE_PATIENCE);
            let view = watch.view.clone();
            self.ctl(id, CtlMsg::StartView(view));
        }
        if let Some(countdown) = &self.countdown {
            let (action, seconds) = (countdown.action, countdown.seconds(self.now));
            self.ctl(id, CtlMsg::PowerCountdown { action, seconds });
        }
        self.transfers.connected(id, self.now, &mut self.out);
    }

    fn path_changed(&mut self, id: DeviceId, path: PathKind) {
        self.with(id, |peer| (peer.path, peer.last_path) = (Some(path), path));
        self.resume(id);
        let now = self.now;
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.peer == id) {
            let change = viewer.director.set_path(path, now);
            self.limit_bitrate();
            self.apply(change);
        }
    }

    fn interrupted(&mut self, id: DeviceId) {
        log::info!("«{}» dejó de responder", self.name_of(id));
        self.with(id, |peer| peer.link = Link::Interrupted);
        if self.shows(id) {
            self.out.agent(ToAgent::ReleaseInput);
            self.out.agent(ToAgent::Stop);
            if let Some(viewer) = &mut self.viewer {
                viewer.paused = true;
            }
        }
    }

    /// La conexión de siempre volvió a dar señales sin que se anunciara otra.
    fn resume(&mut self, id: DeviceId) {
        if self.link(id) != Link::Interrupted {
            return;
        }
        self.with(id, |peer| peer.link = Link::Up);
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.peer == id && viewer.paused) {
            (viewer.paused, viewer.dark_since) = (false, self.now);
            self.start_capture();
        }
    }

    fn disconnected(&mut self, id: DeviceId, reason: DisconnectReason) {
        log::info!("«{}» desconectado ({reason:?})", self.name_of(id));
        if self.shows(id) {
            self.stop_showing();
        }
        self.lock_after(id);
        self.with(id, |peer| {
            (peer.link, peer.path, peer.stats, peer.report) = (Link::Down, None, None, None);
            (peer.view, peer.dismissed, peer.called) = (None, false, false);
            // Que contestara antes de conectar ya no dice nada.
            peer.near &= !matches!(reason, DisconnectReason::Lost | DisconnectReason::Unreachable);
        });
        if self.transfers.sending(id) && reason != DisconnectReason::Local {
            let name = self.name_of(id);
            for (ui, Ui { language, .. }) in self.uis.iter().filter(|(_, ui)| ui.subscribed) {
                let text = say!(
                    language,
                    "No se pudo enviar: «{name}» no responde.",
                    "Couldn't send it: “{name}” isn't responding."
                );
                self.out.ui(*ui, UiEvent::Error { text });
            }
        }
        self.transfers.disconnected(id, self.now, &mut self.out);
        self.out.push(Output::DropFiles(id));
        // Perder la conexión no es querer irse: se le vuelve a llamar una vez.
        let retry = reason == DisconnectReason::Lost;
        if let Some(watch) = self.watches.get_mut(&id).filter(|watch| retry && watch.until.is_none()) {
            watch.until = Some(self.now + PHONE_PATIENCE);
            self.call(id);
        } else if self.watches.contains_key(&id) {
            let reason = match reason {
                DisconnectReason::Remote => StreamEndReason::StoppedLocally,
                DisconnectReason::Local => StreamEndReason::Requested,
                _ => StreamEndReason::Failed,
            };
            self.stop_watching(id, reason);
        }
    }

    fn signal(&mut self, id: DeviceId, msg_id: u64, body: SignalBody) {
        let answer = match body {
            SignalBody::Power { action, force } => {
                let result = self.schedule(action, force);
                SignalBody::PowerAck { request: msg_id, result }
            }
            SignalBody::CancelPower => {
                // Cuando se despide de todos ya no hay vuelta atrás, y Windows tarda en apagarse.
                let decided = self.decided.is_some_and(|(at, ..)| self.now < at + DECISION_LIFE);
                let late = decided && self.countdown.is_none();
                self.cancel_power();
                let result = if late { PowerResult::Failed } else { PowerResult::Cancelled };
                SignalBody::PowerAck { request: msg_id, result }
            }
            // El PC no hace de ayudante para encender a otros.
            SignalBody::Wake { .. } => SignalBody::WakeAck { request: msg_id, sent: false },
            SignalBody::Farewell { .. } => return self.with(id, |peer| peer.near = false),
            // De confirmarlas ya se encargó el núcleo.
            SignalBody::Alert(alert) => return self.phone_alert(id, alert),
            SignalBody::AlertGone { key } => return self.phone_alert_gone(id, key),
            _ => return,
        };
        self.out.core(Command::Signal { peer: id, body: answer });
    }

    /// Quien veía este PC dejó de verlo, y sigue conectado. Si no vuelve a tiempo, es que terminó: ver [`LEFT_PATIENCE`].
    fn left(&mut self, id: DeviceId) {
        self.stop_showing();
        let now = self.now;
        self.with(id, |peer| peer.left_at = Some(now));
    }

    fn message(&mut self, id: DeviceId, msg: CtlMsg) {
        match msg {
            CtlMsg::StartView(view) if view.stream == StreamKind::PcScreen => {
                self.with(id, |peer| {
                    peer.view = Some(view.clone());
                    peer.dismissed = false;
                });
                self.resume(id);
                self.show_to(id, view, false);
            }
            CtlMsg::StopView { stream: StreamKind::PcScreen } => {
                self.with(id, |peer| peer.view = None);
                if self.shows(id) {
                    self.left(id);
                }
                self.end_for(id, StreamEndReason::Requested);
            }
            CtlMsg::StreamInfo(info) if info.stream == StreamKind::PhoneScreen => {
                if let Some(watch) = self.watches.get_mut(&id) {
                    self.dirty |= watch.until.take().is_some();
                    self.out.ui(watch.ui, UiEvent::PhoneStream { id, info });
                }
            }
            CtlMsg::StreamEnded { stream: StreamKind::PhoneScreen, reason } => self.stop_watching(id, reason),
            CtlMsg::Clipboard { text } if self.settings.share_clipboard => {
                self.paste(id, text);
            }
            CtlMsg::TypeText { text } if self.controls(id) => self.out.agent(ToAgent::TypeText(text)),
            CtlMsg::SetAudio { enabled } if self.shows(id) => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.director.set_audio(enabled);
                    let audio = viewer.director.current().audio;
                    self.out.agent(ToAgent::SetAudio(audio));
                }
            }
            CtlMsg::SecureAttention if self.controls(id) => self.out.push(Output::SecureAttention),
            CtlMsg::Power { action, force } => _ = self.schedule(action, force),
            CtlMsg::CancelPower => self.cancel_power(),
            CtlMsg::Phone(state) => {
                self.with(id, |peer| peer.phone = Some(state));
                self.broadcast(UiEvent::PhoneInfo { id, state });
            }
            CtlMsg::PhoneSound(state) => {
                if let Some(watch) = self.watches.get(&id) {
                    self.out.ui(watch.ui, UiEvent::PhoneSound { id, state });
                }
            }
            _ => {}
        }
    }

    /// Pone en el portapapeles de este PC algo que viene de ese celular.
    fn paste(&mut self, id: DeviceId, text: String) {
        self.with_quietly(id, |peer| peer.copied = Some(digest(&text)));
        self.agent.session.into_iter().for_each(|session| self.untold.copied(session));
        self.out.agent(ToAgent::Clipboard(text));
    }

    // ------------------------------------------------------------ Lo que envía el celular

    /// Se acepta sin preguntar, y también si no se le deja manejar este PC: recibir no es manejar. De un ayudante, no:
    /// unirlo solo le dio permiso para encenderlo.
    fn receive(&mut self, id: DeviceId, msg: BulkMsg) {
        let phone = self.peers.get(&id).is_some_and(|peer| peer.record.kind == DeviceKind::Phone);
        match msg {
            BulkMsg::Offer { id: number, .. } | BulkMsg::Text { id: number, .. } if !phone => {
                self.out.core(Command::Bulk { peer: id, msg: BulkMsg::Refuse { id: number } });
            }
            BulkMsg::Text { id: number, text } => {
                let msg = self.receive_text(id, number, text);
                self.out.core(Command::Bulk { peer: id, msg });
            }
            msg => {
                if let BulkMsg::Offer { .. } = msg {
                    self.arrivals.expect(id, self.now);
                }
                self.out.push(Output::Receive(id, msg));
            }
        }
    }

    /// La persona lo envió a propósito: no depende de que se comparta el portapapeles.
    fn receive_text(&mut self, peer: DeviceId, id: u32, text: String) -> BulkMsg {
        if text.is_empty() || text.len() > MAX_SHARED_TEXT {
            return BulkMsg::Refuse { id };
        }
        if !self.session.0 {
            return BulkMsg::Declined { id, why: Declined::NobodyThere };
        }
        // El portapapeles lo pone el agente. Si justo se está relevando, el texto se perdería sin que nadie lo supiera.
        if !self.agent.up {
            return BulkMsg::Declined { id, why: Declined::CannotWrite };
        }
        self.paste(peer, text);
        // Con agente en marcha siempre se sabe en qué sesión está: ese portapapeles es el que lo tiene.
        let session = self.agent.session.unwrap_or_default();
        self.tell_arrived(Arrived { session, event: UiEvent::TextReceived { id: peer } });
        BulkMsg::Accept { id }
    }

    /// Solo a la ventana de quien lo recibió, junto con lo que ya le faltara por saber.
    fn tell_arrived(&mut self, arrived: Arrived) {
        self.untold.wait(arrived, self.now);
        self.tell_untold();
    }

    /// También al volver alguien o abrirse una ventana: quizá sea la que faltaba.
    fn tell_untold(&mut self) {
        let uis = self.subscribed();
        if uis.is_empty() {
            return;
        }
        for arrived in self.untold.take(self.now) {
            self.out.push(Output::Arrived { uis: uis.clone(), arrived });
        }
    }

    fn review_arrivals(&mut self) {
        for id in self.arrivals.review(self.now, &mut self.out) {
            self.reach_or_leave(id);
        }
        for (session, event) in self.arrivals.take_news() {
            let uis = self.subscribed();
            self.out.push(Output::InSession { session, uis, event });
        }
        for arrived in self.arrivals.take_arrived() {
            self.tell_arrived(arrived);
        }
    }

    // ------------------------------------------------------------ Quien mira el PC

    fn shows(&self, id: DeviceId) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.peer == id)
    }

    /// Solo maneja quien está mirando, y si el usuario lo permite.
    fn controls(&self, id: DeviceId) -> bool {
        self.settings.allow_control
            && self.link(id) == Link::Up
            && self.viewer.as_ref().is_some_and(|viewer| viewer.peer == id && !viewer.paused)
    }

    fn capturing(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| !viewer.paused)
    }

    fn show_to(&mut self, id: DeviceId, view: ViewRequest, early: bool) {
        if let Some(old) = self.viewer.as_ref().map(|viewer| viewer.peer).filter(|old| *old != id) {
            // A quien aún está conectando no se le quita nada: cuando llegue será el último.
            if self.link(old) != Link::Connecting {
                self.with(old, |peer| peer.dismissed = true);
                self.end_for(old, StreamEndReason::StoppedLocally);
            }
            self.out.agent(ToAgent::ReleaseInput);
        }
        let Some(peer) = self.peers.get_mut(&id) else { return };
        peer.was_viewer |= !early;
        peer.left_at = None;
        let path = peer.path.unwrap_or(peer.last_path);
        let known = peer.known_bps[path as usize];
        let source = self.source_size(view.monitor);
        let ability = &self.agent.ability;
        let director = Director::new(view, &self.settings, ability, path, source, known, self.now);
        let early_until = early.then(|| self.now + EARLY_PATIENCE);
        self.viewer = Some(Viewer {
            peer: id,
            director,
            early_until,
            paused: false,
            dark_since: self.now,
            told_dark: false,
        });
        self.dirty = true;
        self.start_capture();
    }

    /// También con la captura en marcha: así quien llega recibe el estado completo y un
    /// cuadro clave.
    fn start_capture(&mut self) {
        let Some(viewer) = &self.viewer else { return };
        self.out.agent(ToAgent::Start(viewer.director.current()));
        self.agent.video_at = self.now;
        self.limit_bitrate();
    }

    fn limit_bitrate(&mut self) {
        let Some(viewer) = &self.viewer else { return };
        let (min_bps, max_bps) = viewer.director.limits();
        self.out.core(Command::BitrateLimits { peer: viewer.peer, min_bps, max_bps });
    }

    fn stop_showing(&mut self) {
        if self.viewer.take().is_none() {
            return;
        }
        self.out.agent(ToAgent::ReleaseInput);
        self.out.agent(ToAgent::Stop);
        self.agent.failing_since = None;
        self.dirty = true;
    }

    /// Terminó la sesión de alguien que estuvo viendo el PC. Dejar de mirar un momento
    /// no cuenta, ni que otro siga mirando.
    fn lock_after(&mut self, id: DeviceId) {
        let Some(peer) = self.peers.get_mut(&id) else { return };
        peer.left_at = None;
        let was_viewer = std::mem::take(&mut peer.was_viewer);
        if was_viewer && self.settings.lock_after_session && self.viewer.is_none() {
            self.out.agent(ToAgent::Lock);
        }
    }

    /// Quien dejó de ver el PC y no volvió terminó su sesión, aunque la conexión siga porque está enviando algo.
    fn review_left(&mut self) {
        let over = |peer: &Peer| peer.left_at.is_some_and(|at| at + LEFT_PATIENCE <= self.now);
        let left: Vec<DeviceId> =
            self.peers.iter().filter(|(_, peer)| over(peer)).map(|(id, _)| *id).collect();
        for id in left {
            if self.watches.contains_key(&id) {
                // Lo está viendo alguien sentado a este PC: se bloqueará al colgar.
                self.with_quietly(id, |peer| peer.left_at = None);
            } else {
                self.lock_after(id);
            }
        }
    }

    /// Le dice a un celular que ya no ve el PC.
    fn end_for(&mut self, id: DeviceId, reason: StreamEndReason) {
        self.ctl(id, CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason });
    }

    fn source_size(&self, monitor: u8) -> (u32, u32) {
        let monitors = &self.agent.monitors;
        let found = monitors.iter().find(|info| info.index == monitor).or(monitors.first());
        found.map_or((1920, 1080), |info| (info.width.into(), info.height.into()))
    }

    fn point(&mut self, id: DeviceId, pointer: PointerState) {
        if self.controls(id) {
            self.out.agent(ToAgent::Pointer(pointer));
        } else if let Some(cursor) = self.agent.cursor.filter(|_| self.shows(id)) {
            // Con el control desactivado, el cursor del celular debe volver a su sitio.
            let cursor = CursorPos { echo: pointer.seq, ..cursor };
            self.out.core(Command::Cursor { peer: id, cursor });
        }
    }

    fn bitrate_target(&mut self, id: DeviceId, bps: u32) {
        let now = self.now;
        self.with_quietly(id, |peer| {
            if let Some(path) = peer.path {
                // Baja despacio: justo antes de un corte la tasa se hunde, y eso no dice
                // nada de lo que dará la red al volver.
                let known = &mut peer.known_bps[path as usize];
                *known = Some(known.map_or(bps, |known| bps.max(known - known / 16)));
            }
        });
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.peer == id && !viewer.paused) {
            let change = viewer.director.set_target(bps, now);
            self.apply(change);
        }
    }

    fn apply(&mut self, change: Option<Change>) {
        match change.filter(|_| self.capturing()) {
            None => {}
            Some(Change::Bitrate(bps)) => self.out.agent(ToAgent::Bitrate { bps }),
            Some(Change::Restart(params)) => {
                log::info!(
                    "video: hasta {}x{} a {} cuadros por segundo y {} kbps",
                    params.max_width,
                    params.max_height,
                    params.fps,
                    params.bitrate_bps / 1000
                );
                self.out.agent(ToAgent::Start(params));
            }
        }
    }

    fn review_viewer(&mut self) {
        let now = self.now;
        let Some(viewer) = &mut self.viewer else { return };
        if self.peers.get(&viewer.peer).is_some_and(|peer| peer.link == Link::Up) {
            viewer.early_until = None;
        } else if viewer.early_until.is_some_and(|until| until <= now) {
            log::info!("el celular no terminó de conectar");
            return self.stop_showing();
        }
        if !viewer.paused {
            let change = viewer.director.review(now);
            self.apply(change);
        }
        if self.dark_deadline().is_some_and(|at| at <= now) {
            self.tell_dark();
        }
    }

    /// Cuándo hay que decirle a quien mira que no le llega la imagen.
    fn dark_deadline(&self) -> Option<Instant> {
        let viewer = self.viewer.as_ref().filter(|viewer| !viewer.paused && !viewer.told_dark)?;
        if self.link(viewer.peer) != Link::Up || self.barred() {
            return None;
        }
        // Lo que no se va a pasar solo no hay que esperarlo.
        let lasting = self.lasting_problem(self.monitor()).is_some();
        Some(viewer.dark_since + if lasting { Duration::ZERO } else { DARK_PATIENCE })
    }

    /// Se le dice una vez, y se sigue intentando: si la imagen vuelve, llega sola.
    fn tell_dark(&mut self) {
        let why = self.problem(self.monitor()).unwrap_or(NoPicture::Broken);
        let Some(viewer) = &mut self.viewer else { return };
        viewer.told_dark = true;
        let peer = viewer.peer;
        log::warn!("a «{}» no le llega la imagen: {why:?}", self.name_of(peer));
        self.dark = Some(why).filter(|why| !why.lasting());
        self.dirty = true;
        // En este orden: el celular se queda con el primer final que recibe, y ya tiene que saber por qué.
        self.ctl(peer, CtlMsg::NoPicture { why });
        self.end_for(peer, StreamEndReason::Failed);
    }

    /// La pantalla que se está pidiendo. Sin nadie mirando, el agente prepara la primera.
    fn monitor(&self) -> u8 {
        self.viewer.as_ref().map_or(0, |viewer| viewer.director.current().monitor)
    }

    /// Por qué no llega la imagen de esa pantalla, si el agente lo sabe.
    fn problem(&self, monitor: u8) -> Option<NoPicture> {
        self.agent.no_picture.filter(|(_, of)| *of == monitor).map(|(why, _)| why)
    }

    /// Por qué este PC no puede mostrar esa pantalla, si se sabe que esperar no sirve de nada.
    fn lasting_problem(&self, monitor: u8) -> Option<NoPicture> {
        self.problem(monitor).filter(|why| why.lasting())
    }

    // ------------------------------------------------------------ El celular en el PC

    fn call(&mut self, id: DeviceId) {
        let want = SessionWant { view_pc: false, view_phone: self.watches.contains_key(&id) };
        self.with(id, |peer| peer.called = true);
        self.out.core(Command::Call { peer: id, want });
    }

    fn open_phone(&mut self, ui: UiId, id: DeviceId, view: ViewRequest) {
        if !self.peers.contains_key(&id) {
            return self.out.ui(ui, UiEvent::PhoneEnded { id, reason: StreamEndReason::Failed });
        }
        let view = ViewRequest { stream: StreamKind::PhoneScreen, ..view };
        let until = Some(self.now + PHONE_PATIENCE);
        let watch = Watch { ui, view: view.clone(), until, needs_key: true, asked_key_at: self.now };
        if let Some(old) = self.watches.insert(id, watch).filter(|old| old.ui != ui) {
            self.out.ui(old.ui, UiEvent::PhoneEnded { id, reason: StreamEndReason::StoppedLocally });
        }
        self.dirty = true;
        match self.link(id) {
            Link::Up => self.ctl(id, CtlMsg::StartView(view)),
            // Al volver se le pide.
            Link::Interrupted | Link::Connecting => {}
            Link::Down => self.call(id),
        }
    }

    /// Deja de verlo por decisión de este lado.
    fn close_phone(&mut self, id: DeviceId) {
        if self.watches.remove(&id).is_none() {
            return;
        }
        self.dirty = true;
        if self.link(id) == Link::Up {
            self.out.core(Command::Input { peer: id, events: vec![InputEvent::ReleaseAll] });
            self.ctl(id, CtlMsg::StopView { stream: StreamKind::PhoneScreen });
        }
        self.reach_or_leave(id);
    }

    /// Dejó de verse sin que la interfaz lo pidiera.
    fn stop_watching(&mut self, id: DeviceId, reason: StreamEndReason) {
        let Some(watch) = self.watches.remove(&id) else { return };
        self.out.ui(watch.ui, UiEvent::PhoneEnded { id, reason });
        self.dirty = true;
        self.reach_or_leave(id);
    }

    fn review_watches(&mut self) {
        if self.locked_at.is_some_and(|at| at + UNSEEN_PATIENCE <= self.now) {
            let unseen: Vec<_> = self.watches.iter().map(|(id, watch)| (*id, watch.ui)).collect();
            for (id, ui) in unseen {
                log::info!("Windows está bloqueado: se deja de ver el celular");
                self.out.ui(ui, UiEvent::PhoneEnded { id, reason: StreamEndReason::Requested });
                self.close_phone(id);
            }
        }
        let expired = |watch: &Watch| watch.until.is_some_and(|until| until <= self.now);
        let late: Vec<DeviceId> =
            self.watches.iter().filter(|(_, watch)| expired(watch)).map(|(id, _)| *id).collect();
        for id in late {
            log::info!("el celular no mandó su imagen a tiempo");
            self.stop_watching(id, StreamEndReason::Failed);
        }
    }

    /// Llama a un celular si hace falta para un archivo, o lo despide si se conectó solo
    /// porque el PC lo llamó y ya no hay nada que hacer con él.
    fn reach_or_leave(&mut self, id: DeviceId) {
        let Some(peer) = self.peers.get(&id) else { return };
        let needed = self.watches.contains_key(&id) || self.transfers.busy(id);
        // Lo que envía él no es motivo para llamarlo, pero sí para no colgarle.
        let coming = self.arrivals.busy(id);
        match peer.link {
            Link::Down if needed && !peer.called => self.call(id),
            Link::Down if !needed && peer.called => {
                // Deja de llamar.
                self.with(id, |peer| peer.called = false);
                self.out.core(Command::Disconnect { peer: id });
            }
            Link::Up | Link::Interrupted | Link::Connecting
                if !needed && !coming && peer.called && peer.view.is_none() =>
            {
                self.out.core(Command::Disconnect { peer: id });
            }
            _ => {}
        }
    }

    fn phone_video(&mut self, id: DeviceId, packet: VideoPacket, arrival: mirror_core::FrameArrival) {
        let now = self.now;
        let Some(watch) = self.watches.get_mut(&id) else {
            // Se dejó de ver durante un corte y no se enteró.
            let recently = |peer: &Peer| peer.hushed_at.is_some_and(|at| now < at + REPEAT);
            if self.peers.get(&id).is_some_and(|peer| !recently(peer)) {
                self.with_quietly(id, |peer| peer.hushed_at = Some(now));
                self.ctl(id, CtlMsg::StopView { stream: StreamKind::PhoneScreen });
            }
            return;
        };
        if packet.keyframe {
            watch.needs_key = false;
        } else if watch.needs_key {
            if now >= watch.asked_key_at + REPEAT {
                watch.asked_key_at = now;
                self.out.core(Command::RequestKeyframe { peer: id, stream: StreamKind::PhoneScreen });
            }
            return;
        }
        self.dirty |= watch.until.take().is_some();
        // Dentro del PC todas las horas son del reloj del PC: cuándo se capturó en el
        // celular y cuándo terminó de llegar.
        let frame = VideoPacket {
            capture_us: arrival.captured_local_us.unwrap_or(arrival.first_packet_us),
            encoded_us: arrival.complete_us,
            ..packet
        };
        self.out.ui(watch.ui, UiEvent::PhoneFrame { id, frame });
    }

    /// Queda anotado en lo que se pide ver: tras un corte vuelve a pedirse con ello.
    fn want_phone_sound(&mut self, id: DeviceId, enabled: bool) {
        let Some(watch) = self.watches.get_mut(&id) else { return };
        watch.view.audio = enabled;
        if matches!(self.link(id), Link::Up | Link::Interrupted) {
            self.ctl(id, CtlMsg::SetAudio { enabled });
        }
    }

    /// Lo que siga llegando después de dejar de pedirlo ya no se toca.
    fn phone_audio(&mut self, id: DeviceId, packet: AudioPacket) {
        if let Some(watch) = self.watches.get(&id).filter(|watch| watch.view.audio) {
            self.out.ui(watch.ui, UiEvent::PhoneAudio { id, packet });
        }
    }

    fn phone_video_dropped(&mut self, ui: UiId) {
        for (id, watch) in self.watches.iter_mut().filter(|(_, watch)| watch.ui == ui && !watch.needs_key) {
            (watch.needs_key, watch.asked_key_at) = (true, self.now);
            self.out.core(Command::RequestKeyframe { peer: *id, stream: StreamKind::PhoneScreen });
        }
    }

    // ------------------------------------------------------------ Las notificaciones de los celulares

    fn phone_alert(&mut self, id: DeviceId, alert: Alert) {
        let phone = self.peers.get(&id).is_some_and(|peer| peer.record.kind == DeviceKind::Phone);
        if !phone || !self.settings.phone_alerts {
            return;
        }
        let attended = self.attended();
        self.notices.arrived(id, alert.clone(), !attended, self.now);
        if attended {
            // Con alguien viendo este PC, el cartel saldría en su imagen: quizá en el mismo celular del que viene.
            let quiet = self.viewer.is_some();
            self.tell_attended(vec![UiEvent::PhoneAlert { id, alert, quiet }]);
        }
    }

    fn phone_alert_gone(&mut self, id: DeviceId, key: u64) {
        self.notices.gone(id, key);
        // Aunque aquí no conste: puede seguir a la vista desde antes de que el servicio se reiniciara.
        self.tell_attended(vec![UiEvent::PhoneAlertGone { id, key }]);
    }

    /// Las que llegaron cuando no había quien las viera. Sin cartel: ya pasaron, y saldrían una detrás de otra.
    fn show_waiting(&mut self) {
        if !self.attended() {
            return;
        }
        let waiting = self.notices.take_waiting(self.now).into_iter();
        let events: Vec<_> =
            waiting.map(|(id, alert)| UiEvent::PhoneAlert { id, alert, quiet: true }).collect();
        if !events.is_empty() {
            self.tell_attended(events);
        }
    }

    /// Hay alguien con Windows sin bloquear, y una ventana a la que contárselo. Si es la suya, y si puede verlo, se mira
    /// al enviarlo.
    fn attended(&self) -> bool {
        self.session == (true, false) && self.uis.values().any(|ui| ui.subscribed)
    }

    fn tell_attended(&mut self, events: Vec<UiEvent>) {
        let uis = self.subscribed();
        if !uis.is_empty() {
            self.out.push(Output::Attended { uis, events });
        }
    }

    /// Las ventanas que pidieron estar al tanto.
    fn subscribed(&self) -> Vec<UiId> {
        self.uis.iter().filter(|(_, ui)| ui.subscribed).map(|(id, _)| *id).collect()
    }

    // ------------------------------------------------------------ El agente

    fn agent_message(&mut self, message: FromAgent) {
        if !matches!(message, FromAgent::Pong(_) | FromAgent::Clipboard(_) | FromAgent::Audio(_)) {
            self.agent.video_at = self.now;
        }
        let viewer = self.viewer.as_ref().filter(|viewer| !viewer.paused).map(|viewer| viewer.peer);
        // Antes de conectar no hay a quién enviarle nada: al hacerlo se repite todo.
        let viewer = viewer.filter(|id| self.link(*id) == Link::Up);
        match message {
            FromAgent::Ready { pid, session, monitors } => self.agent_ready(pid, session, monitors),
            FromAgent::Video(packet) => {
                (self.agent.failure, self.agent.failing_since) = (None, None);
                self.agent.restart_gap = RESTART_GAP;
                self.dirty |= self.agent.no_picture.take().is_some() | self.dark.take().is_some();
                if let Some(viewer) = &mut self.viewer {
                    (viewer.dark_since, viewer.told_dark) = (self.now, false);
                }
                if let Some(peer) = viewer {
                    self.out.core(Command::Video { peer, stream: StreamKind::PcScreen, packet });
                }
            }
            FromAgent::Audio(packet) => {
                if let Some(peer) = viewer {
                    self.out.core(Command::Audio { peer, packet });
                }
            }
            FromAgent::Cursor(cursor) => {
                self.agent.cursor = Some(cursor);
                if let Some(peer) = viewer {
                    self.out.core(Command::Cursor { peer, cursor });
                }
            }
            FromAgent::StreamInfo(info) => {
                self.agent.info = Some(info);
                let (now, size) = (self.now, (info.source_width.into(), info.source_height.into()));
                let change = self.viewer.as_mut().and_then(|viewer| viewer.director.set_source(size, now));
                self.apply(change);
                viewer.into_iter().for_each(|id| self.ctl(id, CtlMsg::StreamInfo(info)));
            }
            FromAgent::CursorShape(shape) => {
                viewer.into_iter().for_each(|id| self.ctl(id, CtlMsg::CursorShape(shape.clone())));
            }
            FromAgent::Monitors(monitors) => {
                viewer.into_iter().for_each(|id| self.ctl(id, CtlMsg::Monitors(monitors.clone())));
                self.agent.monitors = monitors;
            }
            FromAgent::Desktop(state) => {
                viewer.into_iter().for_each(|id| self.ctl(id, CtlMsg::Desktop(state)));
                self.set_desktop(state);
                self.set_session(state.user_session, state.locked);
                self.dirty = true;
            }
            FromAgent::Clipboard(text) => self.copied_here(text),
            FromAgent::Stats(stats) => self.agent.stats = Some(stats),
            FromAgent::NoPicture { why, text } => {
                if self.capturing() {
                    // Lo que falle sin nadie mirando no corre prisa.
                    self.agent.failing_since.get_or_insert(self.now);
                }
                let problem = (why, self.monitor());
                if self.agent.no_picture.replace(problem) != Some(problem) {
                    log::warn!("el agente no puede mostrar la pantalla: {why:?}, {text}");
                    self.dirty = true;
                }
                self.agent.failure = Some(text);
            }
            FromAgent::Pong(_) => self.agent.pong_at = self.now,
            FromAgent::Ability(ability) => self.agent_can(ability),
        }
    }

    /// Lo cuenta al empezar, y otra vez si tuvo que seguir por otro codificador.
    fn agent_can(&mut self, mut ability: VideoAbility) {
        let unable = self.agent.no_picture.is_some_and(|(why, _)| why.lasting());
        if ability.codecs.is_empty() {
            // No puede con ninguno. Lo que se le pida sigue siendo lo de antes: quizá vuelva a poder.
            let VideoAbility { codecs, max_fps, max_side, .. } = self.agent.ability.clone();
            ability = VideoAbility { codecs, max_fps, max_side, ..ability };
            if !unable {
                self.agent.no_picture = Some((NoPicture::NoEncoder, self.monitor()));
            }
        } else if unable {
            // Lo volvió a probar, también sin nadie delante, y ahora sí.
            self.agent.no_picture = None;
        }
        let step = ability.using.map(|step| (step.via, step.codec));
        if let Some(using) = ability.using.filter(|_| step != self.agent.step) {
            log::info!("video: por {}, con {} ({})", using.name(), ability.gpu, ability.driver);
        }
        (self.agent.step, self.agent.ability) = (step, ability);
        self.dirty = true;
        let (ability, now) = (&self.agent.ability, self.now);
        let change = self.viewer.as_mut().and_then(|viewer| viewer.director.set_ability(ability, now));
        if change.is_some() {
            self.limit_bitrate();
            self.apply(change);
        }
    }

    /// El agente cayó, o se quedó mudo, por el codificador que llevaba. A la segunda se prescinde de él.
    fn blame_encoder(&mut self) {
        let warming = self.agent.ready_at.is_none_or(|at| self.now < at + WARM_UP);
        let busy = warming || self.capturing();
        // Detrás del de Windows no hay ninguno: sin él tampoco habría imagen.
        let Some(step) = self.agent.step.take().filter(|(via, _)| busy && *via != Via::Windows) else {
            return;
        };
        self.agent.falls.push(step);
        self.agent.blamed = Some(step);
        let falls = self.agent.falls.iter().filter(|other| **other == step).count();
        if falls == MAX_FALLS {
            log::warn!("se prescinde de un codificador que falló {falls} veces: {step:?}");
            self.agent.avoided.push(step);
            self.out.push(Output::Avoid(self.agent.avoided.clone()));
        }
    }

    /// La sesión de Windows en la que estaba se cerró: al agente lo terminó Windows, y se notó tarde.
    fn absolve_encoder(&mut self, step: (Via, Codec)) {
        self.agent.falls.pop();
        if self.agent.avoided.last() == Some(&step) {
            self.agent.avoided.pop();
            self.out.push(Output::Avoid(self.agent.avoided.clone()));
        }
    }

    fn agent_ready(&mut self, pid: u32, session: u32, monitors: Vec<MonitorInfo>) {
        log::info!("agente {pid} listo en la sesión {session}, con {} pantallas", monitors.len());
        let now = self.now;
        let agent = &mut self.agent;
        (agent.up, agent.monitors) = (true, monitors);
        agent.starts += 1;
        let moved = agent.session.replace(session) != Some(session);
        if let Some(updates) = self.updates.as_mut().filter(|_| moved) {
            updates.agent_moved();
        }
        (agent.video_at, agent.ping_at, agent.pong_at) = (now, now, now);
        (agent.ready_at, agent.failing_since) = (Some(now), None);
        if let Some(step) = agent.blamed.take().filter(|_| moved) {
            self.absolve_encoder(step);
        }
        self.dirty = true;
        if std::mem::take(&mut self.agent.crashed) {
            // Un proceso que cae no suelta lo que tuviera pulsado.
            self.out.agent(ToAgent::ReleaseInput);
        }
        if self.capturing() {
            self.start_capture();
        }
        if moved {
            self.tell_untold();
        }
    }

    fn agent_gone(&mut self) {
        self.agent.up = false;
        self.agent.crashed |= self.viewer.is_some();
        // Lo que dijo valía para él: el siguiente lo vuelve a comprobar.
        (self.agent.step, self.agent.ready_at, self.agent.no_picture) = (None, None, None);
        self.set_desktop(DesktopState::default());
        self.dirty = true;
    }

    fn set_session(&mut self, user_session: bool, locked: bool) {
        let before = std::mem::replace(&mut self.session, (user_session, locked));
        self.dirty |= self.session != before;
        self.locked_at = locked.then(|| self.locked_at.unwrap_or(self.now));
        if self.session != before {
            self.show_waiting();
            self.tell_untold();
        }
    }

    fn set_desktop(&mut self, state: DesktopState) {
        let barred = self.barred();
        self.agent.desktop = state;
        if barred {
            self.agent.failing_since = None;
            if let Some(viewer) = &mut self.viewer {
                viewer.dark_since = self.now;
            }
        }
    }

    /// Lo que está a la vista no se le deja ver al agente: es normal que no mande nada, y el celular sabe que es
    /// eso.
    fn barred(&self) -> bool {
        self.agent.desktop.secure && !self.setup.sees_secure
    }

    fn agent_deadline(&self) -> Instant {
        let agent = &self.agent;
        let ping = agent.ping_at + PING_EVERY;
        self.agent_doubt().map_or(ping, |(at, _)| ping.min(at.max(agent.trusted_until)))
    }

    /// Cuándo habrá que darlo por perdido si nada cambia, y por qué.
    fn agent_doubt(&self) -> Option<(Instant, Doubt)> {
        let agent = &self.agent;
        // Lo que no se va a pasar solo tampoco lo arregla otro agente.
        let expected = self.capturing() && !self.barred() && self.lasting_problem(self.monitor()).is_none();
        [
            Some((agent.pong_at + PONG_PATIENCE, Doubt::Frozen)),
            expected.then(|| (agent.video_at + SILENCE_PATIENCE, Doubt::Silent)),
            agent.failing_since.filter(|_| expected).map(|at| (at + FAILURE_PATIENCE, Doubt::Failing)),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|(at, _)| *at)
    }

    fn review_agent(&mut self) {
        if !self.agent.up {
            return;
        }
        let now = self.now;
        if now >= self.agent.ping_at + PING_EVERY {
            self.agent.ping_at = now;
            self.out.agent(ToAgent::Ping(now.duration_since(self.started).as_millis() as u64));
        }
        if let Some((at, why)) = self.agent_doubt().filter(|_| now >= self.agent.trusted_until) {
            if now >= at {
                log::warn!("se reinicia el agente: {}", why.text());
                if why != Doubt::Failing {
                    self.blame_encoder();
                }
                self.agent.trusted_until = now + self.agent.restart_gap;
                self.agent.restart_gap = (self.agent.restart_gap * 2).min(MAX_RESTART_GAP);
                self.out.push(Output::RestartAgent);
                self.agent_gone();
            }
        }
    }

    /// El usuario copió algo en el PC: va a los celulares con los que hay algo abierto.
    fn copied_here(&mut self, text: String) {
        self.agent.session.into_iter().for_each(|session| self.untold.copied(session));
        if !self.settings.share_clipboard {
            return;
        }
        let copied = Some(digest(&text));
        let interested = |id: &DeviceId| self.shows(*id) || self.watches.contains_key(id);
        let to: Vec<DeviceId> = self
            .peers
            .iter()
            .filter(|(id, peer)| peer.link == Link::Up && peer.copied != copied && interested(id))
            .map(|(id, _)| *id)
            .collect();
        for id in to {
            self.ctl(id, CtlMsg::Clipboard { text: text.clone() });
        }
        // Copiar otra cosa y volver a copiar lo del celular sí es una copia nueva.
        self.peers.values_mut().for_each(|peer| peer.copied = None);
    }

    // ------------------------------------------------------------ La interfaz

    fn broadcast(&mut self, event: UiEvent) {
        for (ui, _) in self.uis.iter().filter(|(_, ui)| ui.subscribed) {
            self.out.ui(*ui, event.clone());
        }
    }

    fn language(&self, ui: UiId) -> Language {
        self.uis.get(&ui).map(|ui| ui.language).unwrap_or_default()
    }

    fn ui_request(&mut self, ui: UiId, request: UiRequest) {
        let asker = self.uis.entry(ui).or_default();
        match request {
            UiRequest::Language(language) => asker.language = language,
            UiRequest::Subscribe => {
                asker.subscribed = true;
                // A todas, para que quede anotado: si el estado vuelve enseguida a lo último que se contó, nadie le
                // diría a esta que lo que vio ya no es así.
                self.told_state = None;
                self.tell_state_now();
                let update = self.updates.as_ref().map(Updates::shown).unwrap_or_default();
                self.out.ui(ui, UiEvent::Update(update));
                if let Some(countdown) = &self.countdown {
                    self.out.ui(ui, left(countdown, countdown.seconds(self.now)));
                }
                self.show_waiting();
                self.tell_untold();
                self.probe_away();
            }
            UiRequest::BeginPairing { cable } => {
                if !self.has_pairing(ui) {
                    self.pairing_ended(None, None);
                }
                self.pairing = Some(Pairing { ui, cable, asking: None, unattended: false });
                self.out.core(Command::BeginPairing { cable });
            }
            UiRequest::PairingNumber { digits } if self.has_pairing(ui) => {
                self.out.core(Command::PairingNumber { digits });
            }
            UiRequest::CancelPairing if self.has_pairing(ui) => self.close_pairing(),
            UiRequest::Forget { id } if self.peers.contains_key(&id) => {
                self.out.core(Command::Forget { peer: id });
                self.remove(id);
            }
            UiRequest::Rename { id, name } if self.peers.contains_key(&id) => {
                let name: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
                if name.is_empty() {
                    self.names.remove(&id);
                } else {
                    self.names.insert(id, name);
                }
                self.dirty = true;
                self.save();
            }
            UiRequest::SetSettings(settings) => self.set_settings(ui, settings),
            UiRequest::OpenPhone { id, view } => self.open_phone(ui, id, view),
            UiRequest::ClosePhone { id } if self.watched_by(ui, id) => self.close_phone(id),
            UiRequest::PhoneInput { id, events } if self.watched_by(ui, id) => {
                self.out.core(Command::Input { peer: id, events });
            }
            UiRequest::PhoneTouchMove { id, touches } if self.watched_by(ui, id) => {
                self.out.core(Command::TouchMove { peer: id, touches });
            }
            UiRequest::PhoneReport { id, report } if self.watched_by(ui, id) => {
                self.out.core(Command::Report { peer: id, report });
            }
            UiRequest::PhoneNeedsKeyframe { id } if self.watched_by(ui, id) => {
                self.out.core(Command::RequestKeyframe { peer: id, stream: StreamKind::PhoneScreen });
            }
            UiRequest::PhoneSound { id, enabled } if self.watched_by(ui, id) => {
                self.want_phone_sound(id, enabled);
            }
            UiRequest::SendFile { id, path } if self.peers.contains_key(&id) => {
                let asker = (ui, self.language(ui));
                self.transfers.request(asker, id, path, self.now, &mut self.out);
                self.reach_or_leave(id);
            }
            UiRequest::CancelFile { transfer } => {
                if self.arrivals.cancel(transfer, self.now, &mut self.out) {
                    return;
                }
                let peer = self.transfers.peer(transfer);
                self.transfers.cancel(transfer, self.now, &mut self.out);
                peer.into_iter().for_each(|id| self.reach_or_leave(id));
            }
            UiRequest::EndSession { id } => self.end_session(id),
            UiRequest::CancelPower => self.cancel_power(),
            UiRequest::RestartToFirmware if self.wake.can_open_firmware => {
                self.count_down(PowerAction::Restart, false, true);
            }
            UiRequest::Diagnostics => self.tell_diagnostics(ui),
            UiRequest::TestVideo => self.test_video(ui),
            UiRequest::Update(order) => {
                if let Some(updates) = &mut self.updates {
                    updates.order(order, self.now);
                }
            }
            UiRequest::Report { window } => {
                let language = self.language(ui);
                let (lines, names) = (self.diagnostics(language), self.known_names(language));
                self.out.push(Output::Report { ui, language, lines, names, window });
            }
            _ => log::debug!("petición de la interfaz que ya no tiene sentido"),
        }
    }

    fn tell_diagnostics(&mut self, ui: UiId) {
        let lines = self.diagnostics(self.language(ui));
        self.out.ui(ui, UiEvent::Diagnostics(Diagnostics { lines, testing: self.trial.running }));
    }

    /// Contesta ya, y otra vez al terminar. Si hay una en marcha, vale para quien la pida ahora.
    fn test_video(&mut self, ui: UiId) {
        if !std::mem::replace(&mut self.trial.running, true) {
            self.out.push(Output::TestVideo);
        }
        if !self.trial.askers.contains(&ui) {
            self.trial.askers.push(ui);
        }
        self.tell_diagnostics(ui);
    }

    /// Pregunta quién está cerca. De los que ya se ven por la nube no hace falta. Solo al suscribirse, que la
    /// ventana repite mientras está abierta: la bandeja está siempre, y despertaría a los celulares toda la noche.
    fn probe_away(&mut self) {
        // Una ventana que se quedó abierta con Windows bloqueado tampoco la mira nadie.
        if self.locked_at.is_some() {
            return;
        }
        // Al que le faltaba un permiso, también: quizá ya se lo dieron, y la ventana sigue pidiéndolo.
        let unsure = |peer: &Peer| !peer.cloud || peer.phone.as_ref().is_some_and(lacks);
        let away = self.peers.iter().filter(|(_, peer)| peer.link == Link::Down && unsure(peer));
        away.for_each(|(id, _)| self.out.core(Command::Probe { peer: *id }));
    }

    fn watched_by(&self, ui: UiId, id: DeviceId) -> bool {
        self.watches.get(&id).is_some_and(|watch| watch.ui == ui)
    }

    fn ui_gone(&mut self, ui: UiId) {
        self.uis.remove(&ui);
        if self.has_pairing(ui) {
            self.close_pairing();
        }
        let watched: Vec<DeviceId> =
            self.watches.iter().filter(|(_, watch)| watch.ui == ui).map(|(id, _)| *id).collect();
        watched.into_iter().for_each(|id| self.close_phone(id));
    }

    fn set_settings(&mut self, ui: UiId, asked: Settings) {
        let Some(mut settings) = cloud::accepted(asked) else {
            let text = self.language(ui).pick(
                "Escribe la dirección del punto de encuentro así: https://servidor",
                "Enter the meeting point's address like this: https://server",
            );
            return self.out.ui(ui, UiEvent::Error { text: text.into() });
        };
        settings.max_fps = settings.max_fps.clamp(10, 240);
        let old = std::mem::replace(&mut self.settings, settings);
        self.dirty = true;
        if old == self.settings {
            return;
        }
        self.save();
        let official = self.setup.official.as_deref();
        let address = cloud::address(&self.settings, official);
        if address != cloud::address(&old, official) {
            self.cloud_refused = None;
            self.out.core(Command::SetCloudUrl(address));
        }
        if old.lan_only != self.settings.lan_only {
            (self.port_open, self.port_problem, self.cloud_refused) = (None, None, None);
            self.out.core(Command::SetLanOnly(self.settings.lan_only));
        }
        if !self.settings.phone_alerts {
            // Las que ya se ven las retira cada ventana al enterarse.
            self.notices.clear();
        }
        if old.allow_control && !self.settings.allow_control && self.viewer.is_some() {
            self.out.agent(ToAgent::ReleaseInput);
        }
        if let Some(viewer) = &mut self.viewer {
            let before = viewer.director.current();
            let change = viewer.director.set_settings(&self.settings, self.now);
            let audio = viewer.director.current().audio;
            if audio != before.audio {
                self.out.agent(ToAgent::SetAudio(audio));
            }
            self.apply(change);
        }
    }

    /// Cortar desde el PC a quien lo esté usando.
    fn end_session(&mut self, id: DeviceId) {
        if self.shows(id) {
            self.stop_showing();
        }
        // También a quien está conectando mientras mira otro: si no, se quedaría esperando la imagen.
        if self.peers.get(&id).is_some_and(|peer| peer.view.is_some() && !peer.dismissed) {
            self.end_for(id, StreamEndReason::StoppedLocally);
        }
        self.lock_after(id);
        self.with(id, |peer| (peer.view, peer.dismissed) = (None, true));
        if self.watches.contains_key(&id) || self.transfers.busy(id) || self.arrivals.busy(id) {
            // Ahora la conexión la necesita el PC. Cuando termine lo que haya en camino, cuelga él.
            self.with(id, |peer| peer.called = true);
        } else if self.link(id) != Link::Down {
            self.out.core(Command::Disconnect { peer: id });
        }
    }

    fn peer_updated(&mut self, record: PeerRecord, newly_paired: bool) {
        let id = record.id;
        match self.peers.get_mut(&id) {
            Some(peer) => peer.record = record,
            None => _ = self.peers.insert(id, Peer::new(record)),
        }
        self.dirty = true;
        self.save();
        if newly_paired {
            // Para unirse hubo que entenderse.
            self.with(id, |peer| (peer.last_seen_ms, peer.outdated) = (unix_ms(), None));
        }
    }

    fn remove(&mut self, id: DeviceId) {
        if self.shows(id) {
            self.stop_showing();
        }
        self.lock_after(id);
        self.transfers.disconnected(id, self.now, &mut self.out);
        self.arrivals.forget(id);
        self.out.push(Output::DropFiles(id));
        self.peers.remove(&id);
        self.names.remove(&id);
        self.notices.forget(id);
        self.untold.forget(id);
        self.stop_watching(id, StreamEndReason::Failed);
        self.dirty = true;
        self.save();
    }

    fn name_of(&self, id: DeviceId) -> String {
        let own = self.peers.get(&id).map(|peer| peer.record.name.clone());
        self.names.get(&id).cloned().or(own).unwrap_or_default()
    }

    // ------------------------------------------------------------ Unirse

    fn has_pairing(&self, ui: UiId) -> bool {
        self.pairing.as_ref().is_some_and(|pairing| pairing.ui == ui)
    }

    fn close_pairing(&mut self) {
        self.pairing = None;
        self.out.core(Command::CancelPairing);
    }

    /// El de la ventana que abrió la puerta: también es el de quien contesta en Windows.
    fn pairing_language(&self) -> Language {
        self.pairing.as_ref().map(|pairing| self.language(pairing.ui)).unwrap_or_default()
    }

    /// Se dice antes de enseñar un código que no va a servir. A otra ventana que esté uniendo uno no se le quita.
    fn refuse_pairing(&mut self, ui: UiId) {
        log::info!("no se atiende a nadie: la cuenta de esa ventana no es de administrador");
        if self.has_pairing(ui) {
            self.close_pairing();
        }
        self.out.ui(ui, UiEvent::PairingEnded { paired: None, reason: Some(PairingProblem::NotAdmin) });
    }

    /// Lo que pasa al unirse se le cuenta solo a la ventana que lo enseña: el código lleva un secreto.
    fn tell_pairing(&mut self, event: UiEvent) {
        match &self.pairing {
            Some(pairing) => self.out.ui(pairing.ui, event),
            // Venía de camino cuando la ventana se fue. Sin nadie que lo vea no se atiende a nadie.
            None => self.close_pairing(),
        }
    }

    /// Un celular demostró que sabe el secreto. Decide la persona, y se lo pregunta Windows: la ventana
    /// de Slipcast la puede manejar cualquier programa suyo.
    fn ask_windows(&mut self, token: u32, name: &str, kind: DeviceKind) {
        let language = self.pairing_language();
        let name = shown_name(name, language);
        self.tell_pairing(UiEvent::PairingConfirm { name: name.clone() });
        if let Some(pairing) = &mut self.pairing {
            log::info!("«{name}» quiere unirse: se le pregunta a la persona");
            pairing.asking = Some(token);
            let newcomer = Newcomer { name, kind, by_cable: pairing.cable, language };
            self.out.push(Output::AskWindows { token, newcomer });
        }
    }

    /// Una pregunta que ya no vale puede seguir en la pantalla: contestarla no decide nada.
    fn answered(&mut self, token: u32, answer: consent::Answer) {
        let Some(pairing) = self.pairing.as_mut().filter(|pairing| pairing.asking == Some(token)) else {
            return log::info!("la respuesta de Windows llegó cuando ya no hacía falta");
        };
        log::info!("en Windows: {answer:?}");
        pairing.asking = None;
        // Quien abrió la pantalla de unir sí es administrador: si falta uno, es que ahora se ve la sesión de otra cuenta.
        pairing.unattended = matches!(answer, consent::Answer::Nobody | consent::Answer::NotAdmin);
        // Si nadie contesta no hay nada que decir: el plazo lo lleva el núcleo.
        if answer != consent::Answer::Silence {
            self.out.core(Command::ApprovePairing { token, yes: answer == consent::Answer::Yes });
        }
    }

    fn pairing_ended(&mut self, paired: Option<DeviceId>, reason: Option<PairingError>) {
        let reason = reason.map(|why| self.pairing_problem(why));
        let Some(pairing) = self.pairing.take() else { return };
        if paired.is_some() {
            // Primero la lista: cuando la ventana lo celebre, el celular ya tiene que estar en ella.
            self.tell_state_now();
            // Y si está o no, sin esperar a la próxima ronda.
            self.probe_away();
        }
        let paired = paired.map(|id| self.name_of(id));
        self.out.ui(pairing.ui, UiEvent::PairingEnded { paired, reason });
    }

    /// Terminó una petición. Al núcleo se le dijo que no aunque no hubiera a quién preguntar.
    fn pairing_problem(&mut self, why: PairingError) -> PairingProblem {
        let unattended = self.pairing.as_mut().is_some_and(|pairing| {
            pairing.asking = None;
            std::mem::take(&mut pairing.unattended)
        });
        match why {
            PairingError::Declined if unattended => PairingProblem::Unattended,
            PairingError::Declined => PairingProblem::Declined,
            PairingError::Expired => PairingProblem::Expired,
            PairingError::Reused => PairingProblem::Reused,
            PairingError::TooManyAttempts => PairingProblem::TooManyAttempts,
            PairingError::WrongDigits => PairingProblem::WrongDigits,
            PairingError::NoAnswer => PairingProblem::NoAnswer,
            // Los demás son de quien lee un código, y un PC no lee ninguno.
            PairingError::NotAnInvite
            | PairingError::Corrupt
            | PairingError::OtherNetwork
            | PairingError::Outdated => PairingProblem::NoAnswer,
        }
    }

    // ------------------------------------------------------------ Energía

    fn schedule(&mut self, action: PowerAction, force: bool) -> PowerResult {
        let possible = action != PowerAction::Suspend || self.setup.can_suspend;
        if !self.settings.allow_power || !possible {
            return PowerResult::Unsupported;
        }
        // Con el bloqueo no se pierde nada, y quien lo pide desde lejos lo quiere ya.
        if action == PowerAction::Lock {
            self.out.push(Output::Power { action, force });
            return PowerResult::Done;
        }
        self.count_down(action, force, false);
        PowerResult::Scheduled
    }

    fn count_down(&mut self, action: PowerAction, force: bool, firmware: bool) {
        let same = |old: Countdown| (old.action, old.force, old.firmware) == (action, force, firmware);
        // Repetir lo mismo no alarga la espera.
        if self.leaving.is_some() || self.countdown.is_some_and(same) {
            return;
        }
        log::info!("energía: {action:?} en {} segundos", super::power::NOTICE_SECS);
        self.countdown = Some(Countdown::new(action, force, firmware, self.now));
    }

    fn cancel_power(&mut self) {
        let Some(countdown) = self.countdown.take() else { return };
        log::info!("energía: {:?} cancelado", countdown.action);
        // Cero segundos: ya no hay nada programado.
        self.broadcast(left(&countdown, 0));
        for id in self.connected_ids() {
            self.ctl(id, CtlMsg::CancelPower);
        }
    }

    fn review_power(&mut self) {
        while let Some(tick) = self.countdown.as_mut().and_then(|countdown| countdown.poll(self.now)) {
            let Some(countdown) = self.countdown else { return };
            let Countdown { action, force, firmware, .. } = countdown;
            match tick {
                Tick::Announce(seconds) => {
                    self.broadcast(left(&countdown, seconds));
                    for id in self.connected_ids() {
                        self.ctl(id, CtlMsg::PowerCountdown { action, seconds });
                    }
                }
                Tick::Due => {
                    self.countdown = None;
                    self.broadcast(left(&countdown, 0));
                    let mut wait = Duration::ZERO;
                    if let Some(reason) = farewell(action) {
                        self.decided = Some((self.now, reason, firmware));
                        wait = FAREWELL;
                        self.out.core(Command::Farewell { reason, wait });
                    }
                    self.leaving = Some((self.now + wait, action, force));
                }
            }
        }
        if let Some((_, action, force)) = self.leaving.filter(|(at, ..)| *at <= self.now) {
            self.leaving = None;
            self.out.push(Output::Power { action, force });
        }
    }

    /// Que Windows no lo suspenda solo, si la persona lo pidió y no se gasta la batería, o mientras llega algo de un
    /// celular: quien lo envía ya no está delante de este PC.
    fn review_stay(&mut self) {
        let wanted = self.settings.keep_available && self.mains || self.arrivals.any();
        if self.staying != wanted {
            self.staying = wanted;
            self.out.push(Output::StayAwake(wanted));
        }
    }

    /// Windows da por terminada la petición cuando alguien suspende el PC a mano.
    fn renew_stay(&mut self) {
        if self.staying {
            self.out.push(Output::StayAwake(true));
        }
    }

    // ------------------------------------------------------------ Las versiones nuevas

    fn review_updates(&mut self) {
        if !self.updates.as_ref().is_some_and(|updates| updates.needs_review(self.now)) {
            return;
        }
        let scene = Scene {
            in_use: self.in_use().map(|who| who.map(|id| self.name_of(id))),
            life: Life {
                version: self.setup.version.clone(),
                id: self.setup.id.to_string(),
                peers: self.peers.len(),
                port: self.port.is_some(),
                agent: self.agent.up,
            },
            may_ask: self.settings.notify_updates && !self.settings.lan_only,
        };
        let Some(updates) = &mut self.updates else { return };
        updates.review(scene, self.now, unix_ms());
        updates.take_jobs().into_iter().for_each(|job| self.out.push(Output::Update(job)));
        let state = updates.shown();
        if self.told_update.as_ref() != Some(&state) {
            self.broadcast(UiEvent::Update(state.clone()));
            self.told_update = Some(state);
        }
    }

    /// Si alguien usa Slipcast ahora, y con qué dispositivo. Cambiar de versión lo cerraría.
    fn in_use(&self) -> Option<Option<DeviceId>> {
        let session = |(_, peer): &(&DeviceId, &Peer)| peer.link != Link::Down;
        let device = self
            .viewer
            .as_ref()
            .map(|viewer| viewer.peer)
            .or_else(|| self.watches.keys().next().copied())
            .or_else(|| self.transfers.any_peer())
            .or_else(|| self.peers.iter().find(session).map(|(id, _)| *id));
        // Con el equipo a punto de irse, el cambio se quedaría a la mitad. Si al final no se va, se olvida.
        let gone_at = self.decided.map(|(at, ..)| at).max(self.left_at);
        let here = self.pairing.is_some()
            || self.countdown.is_some()
            || self.trial.running
            || gone_at.is_some_and(|at| self.now < at + DECISION_LIFE);
        device.map(Some).or(here.then_some(None))
    }

    fn connected_ids(&self) -> Vec<DeviceId> {
        self.peers.iter().filter(|(_, peer)| peer.link == Link::Up).map(|(id, _)| *id).collect()
    }

    // ------------------------------------------------------------ Lo que se cuenta

    fn tell_state(&mut self) {
        let too_soon = self.told_state.is_some() && self.now < self.told_at + STATE_EVERY;
        if self.dirty && !too_soon {
            self.tell_state_now();
        }
    }

    fn tell_state_now(&mut self) {
        self.dirty = false;
        self.told_at = self.now;
        let state = self.state();
        if self.told_state.as_ref() != Some(&state) {
            self.broadcast(UiEvent::State(state.clone()));
            self.told_state = Some(state);
        }
        let host = self.host_state();
        if self.told_host.as_ref() != Some(&host) {
            self.out.core(Command::SetHostState(host.clone()));
            self.told_host = Some(host);
        }
    }

    fn state(&self) -> UiState {
        let view = |(id, peer): (&DeviceId, &Peer)| DeviceView {
            id: *id,
            name: self.name_of(*id),
            kind: peer.record.kind,
            online: peer.link == Link::Up || peer.near || peer.cloud,
            last_seen_ms: peer.last_seen_ms.max(peer.record.paired_at_ms),
            viewing_pc: self.shows(*id) && peer.link != Link::Connecting,
            viewed_from_pc: self.watches.get(id).is_some_and(|watch| watch.until.is_none()),
            // Sin vía es como la interfaz reconoce un corte.
            path: peer.path.filter(|_| peer.link == Link::Up),
            // Redondeado: si no, cambiaría en cada medida.
            rtt_us: peer.stats.map(|stats| stats.rtt_us.div_ceil(1000) * 1000),
            phone: peer.phone,
            outdated: peer.outdated,
            version: peer.version.clone(),
        };
        UiState {
            id: self.setup.id,
            name: self.setup.name.clone(),
            version: self.setup.version.clone(),
            devices: self.peers.iter().map(view).collect(),
            settings: self.settings.clone(),
            cloud_online: self.cloud_online,
            port_open: self.port_open,
            wake: self.wake.clone(),
            cloud_refused: self.cloud_refused,
            port_problem: self.port_problem,
            // Quien lee la ventana tiene la pantalla encendida.
            no_picture: self.lasting_problem(0).or(self.dark).filter(|why| *why != NoPicture::NoScreen),
        }
    }

    fn host_state(&self) -> HostState {
        let (user_session, locked) = self.session;
        let wake = &self.wake;
        // De lo que Windows no sabe no se dice que falte.
        let wakes = wake.armed != Answer::No && wake.from_shutdown != Answer::No;
        // Por Wi-Fi casi ningún PC despierta. Sin dirección, el celular no ofrece «Despertar».
        let reachable = wake.wired || wake.armed == Answer::Yes;
        HostState {
            kind: DeviceKind::Pc,
            name: self.setup.name.clone(),
            app_version: self.setup.version.clone(),
            user_session,
            locked,
            busy: self.viewer.is_some(),
            macs: wake.mac.into_iter().filter(|_| reachable).collect(),
            wake_ready: wake.wired && wakes && wake.fast_startup_off,
            remote_ready: self.agent.up,
            codecs: if self.lasting_problem(0).is_some() {
                Vec::new()
            } else {
                self.agent.ability.codecs.clone()
            },
        }
    }
}

/// Lo que falta, para la ventana de este PC.
fn left(countdown: &Countdown, seconds: u8) -> UiEvent {
    UiEvent::PowerCountdown { action: countdown.action, seconds, firmware: countdown.firmware }
}

/// Como los entiende el agente: `nvenc:hevc,vendor:h264`.
pub(super) fn names_of(steps: &[(Via, Codec)]) -> String {
    // Quién reparta la tasa no sale en el nombre.
    let name =
        |(via, codec): &(Via, Codec)| VideoStep { via: *via, codec: *codec, rate: RateMode::Own }.name();
    steps.iter().map(name).collect::<Vec<_>>().join(",")
}

fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A este celular le falta un permiso para verlo o manejarlo. Si no tiene ninguno, es que no se los dio a este PC.
fn lacks(phone: &PhoneState) -> bool {
    let PhoneState { can_capture, can_control, can_type, .. } = *phone;
    !(can_capture && can_control) && (can_capture || can_control || can_type)
}

/// La escribe otro equipo.
fn shown_version(version: &str) -> Option<String> {
    let plain = |c: &char| c.is_ascii_alphanumeric() || ".-+".contains(*c);
    Some(version.chars().filter(plain).take(MAX_VERSION).collect())
        .filter(|version: &String| !version.is_empty())
}

#[path = "diagnosis.rs"]
mod diagnosis;

#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
