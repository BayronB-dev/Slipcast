//! Un celular simulado: hace lo mismo que la app, sin salir del PC. Se une a un PC por
//! cualquiera de las tres vías, conecta, mira su pantalla, la decodifica para comprobar que
//! llega íntegra y mide. También atiende al PC cuando este quiere ver la suya o mandarle un
//! archivo, le envía archivos y texto, y puede hacerlo todo a través de una red mala. O se queda en
//! casa como ayudante y atiende las peticiones de encender el PC.
//!
//! ```no_run
//! # fn main() -> anyhow::Result<()> {
//! use mirror_sim::{Phone, Plan};
//! let mut phone = Phone::open(None, true)?;
//! let pc = phone.pair("SLIPCAST1:…")?;
//! let report = phone.watch(pc, &Plan::seconds(5))?;
//! assert_eq!(report.decode_errors, 0);
//! # Ok(()) }
//! ```

mod decoder;
mod files;
pub mod middle;
mod screen;
pub mod script;
mod sending;
mod sound;

use anyhow::{bail, ensure, Context, Result};
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError};
use decoder::DecoderThread;
use files::Files;
use middle::{Conditions, Middle};
use mirror_core::clock::mono_us;
use mirror_core::identity::Identity;
use mirror_core::*;
use mirror_proto::ipc::PathKind;
use mirror_proto::pairing::PairInvite;
use mirror_proto::session::*;
use mirror_proto::signal::{Alert, FarewellReason, HostState, SessionWant, SignalBody};
use mirror_proto::{DeviceId, DeviceKind, PHONE_PORT};
use screen::Screen;
use script::{Action, Step};
use sending::Sharing;
use serde::{Deserialize, Serialize};
use sound::Tone;
use std::fs::File;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Más de lo que tarda el núcleo en rendirse por su cuenta.
const PATIENCE: Duration = Duration::from_secs(15);
/// Lo mismo al unirse, que puede esperar a que alguien escriba o acepte algo en el PC.
const PAIRING_PATIENCE: Duration = Duration::from_secs(660);
/// Lo que se espera a que el PC presente a un ayudante, y a que este conteste.
const HELPER_PATIENCE: Duration = Duration::from_secs(6);
/// Cada cuánto le cuenta al PC cómo va la imagen, como la app.
const REPORT_EVERY: Duration = Duration::from_millis(100);
const MEMORY: &str = "celular.json";

/// Lo que recuerda entre ejecuciones. Son claves de prueba y se guardan sin proteger.
#[derive(Serialize, Deserialize)]
struct Memory {
    seed: [u8; 32],
    peers: Vec<PeerRecord>,
}

pub struct Phone {
    endpoint: Arc<Endpoint>,
    events: Receiver<Event>,
    memory: Memory,
    file: Option<PathBuf>,
    middle: Option<Middle>,
    files: Files,
    sharing: Sharing,
}

/// Qué hacer en una sesión.
#[derive(Clone, Debug)]
pub struct Plan {
    pub view: ViewRequest,
    /// Cuánto mirar desde que conecta.
    pub time: Duration,
    pub script: Vec<Step>,
    /// Dónde guardar el video tal como llega.
    pub save: Option<PathBuf>,
}

impl Plan {
    pub fn seconds(seconds: u64) -> Self {
        Self {
            view: ViewRequest::new(StreamKind::PcScreen),
            time: Duration::from_secs(seconds),
            script: Vec::new(),
            save: None,
        }
    }
}

/// Distribución de una medida, en microsegundos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Spread {
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
    pub max: u64,
}

impl Spread {
    /// `None` si no hay nada que medir.
    pub fn of(mut values: Vec<u64>) -> Option<Self> {
        values.sort_unstable();
        let at = |p: usize| values.get(values.len() * p / 100).or(values.last()).copied();
        Some(Self { p50: at(50)?, p95: at(95)?, p99: at(99)?, max: *values.last()? })
    }
}

/// Resultado de una sesión.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub pc_name: String,
    pub path: Option<PathKind>,
    /// Desde que se pidió conectar.
    pub connect_ms: f64,
    /// Hasta que llegó completo el primer cuadro, y hasta que se decodificó.
    pub first_frame_ms: Option<f64>,
    pub first_picture_ms: Option<f64>,

    pub info: Option<StreamInfo>,
    pub frames: u32,
    pub keyframes: u32,
    pub recoveries: u32,
    /// Entre el primer cuadro y el último.
    pub fps: f64,
    pub bitrate_bps: u64,
    /// Lo que más tardó en llegar un cuadro después de otro.
    pub longest_gap_ms: f64,
    /// Desde la captura hasta que llega completo.
    pub latency_us: Option<Spread>,

    /// Cuadros que se dieron por perdidos, y paquetes perdidos al final.
    pub frames_lost: u32,
    pub loss_pct: f32,
    pub rtt_us: u32,
    pub interruptions: u32,
    /// Por qué terminó, si fue antes de tiempo.
    pub ended: Option<DisconnectReason>,

    /// Imágenes decodificadas sin errores, y cuadros que no se pudieron decodificar.
    pub pictures: u32,
    pub decode_errors: u32,
    pub picture_size: (usize, usize),
    pub decode_us: u64,

    pub audio_packets: u32,
    pub cursor_moves: u32,

    /// Lo primero que dijo el PC si no pudo mostrar su pantalla: por qué, y que se acabó.
    pub no_picture: Option<NoPicture>,
    pub stream_ended: Option<StreamEndReason>,
    /// Si el PC se despidió, por qué se iba.
    pub farewell: Option<FarewellReason>,
    /// Los archivos que mandó.
    pub files: Vec<String>,

    /// Cómo fue cada segundo desde el primer cuadro.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub by_second: Vec<Second>,
    /// Cada formato en que llegó la imagen, y cuándo se anunció.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<(f64, StreamInfo)>,
    /// Cuándo se envió cada entrada del guion, en el reloj monótono del equipo.
    #[serde(skip)]
    pub input_sent_us: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Second {
    pub frames: u32,
    pub kbps: u32,
    pub latency_us: Option<Spread>,
}

/// Lo que pasó mientras el PC miraba este celular.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Shown {
    /// Desde que el PC llamó.
    pub connect_ms: Option<f64>,
    pub frames: u32,
    pub keyframes: u32,
    /// Tramas de su sonido, si el PC quiso oírlo.
    pub audio_packets: u32,
    /// Lo que hizo el usuario del PC en la pantalla del celular.
    #[serde(skip)]
    pub input: Vec<InputEvent>,
    pub touch_moves: u32,
    /// Los archivos que mandó.
    pub files: Vec<String>,
    /// Por qué terminó, si fue antes de tiempo.
    pub ended: Option<DisconnectReason>,
}

/// Una petición de encendido que atendió el ayudante.
#[derive(Clone, Debug, Serialize)]
pub struct WakeOrder {
    pub from: String,
    pub target: DeviceId,
    pub macs: Vec<[u8; 6]>,
}

impl Phone {
    /// Con `data`, recuerda ahí su identidad y los PC emparejados. `loopback_only` lo
    /// limita a este equipo; sin eso, Windows puede preguntar si se le permite la red.
    pub fn open(data: Option<&Path>, loopback_only: bool) -> Result<Self> {
        Self::open_as(DeviceKind::Phone, "Celular simulado", data, loopback_only)
    }

    /// Un ayudante de encendido en vez de un celular. Con los datos de un celular, es ese mismo
    /// celular que ahora se queda en casa.
    pub fn open_helper(data: Option<&Path>, loopback_only: bool) -> Result<Self> {
        Self::open_as(DeviceKind::Watcher, "Ayudante simulado", data, loopback_only)
    }

    fn open_as(kind: DeviceKind, name: &str, data: Option<&Path>, loopback_only: bool) -> Result<Self> {
        let file = data.map(|folder| folder.join(MEMORY));
        let memory = match &file {
            Some(file) if file.exists() => {
                let text = std::fs::read_to_string(file)?;
                serde_json::from_str(&text).with_context(|| format!("{} está dañado", file.display()))?
            }
            _ => Memory { seed: Identity::generate_seed().0, peers: Vec::new() },
        };
        let config = EndpointConfig {
            kind,
            seed: IdentitySeed(memory.seed),
            name: name.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            peers: memory.peers.clone(),
            port: if loopback_only { 0 } else { PHONE_PORT },
            cloud_url: None,
            upnp: false,
            lan_only: loopback_only,
            loopback_only,
        };
        let (sender, events) = unbounded();
        let sharing = Sharing::new()?;
        let endpoint = Arc::new(Endpoint::start(config, sharing.router(sender))?);
        sharing.link(&endpoint);
        Ok(Self { endpoint, events, memory, file, middle: None, files: Files::default(), sharing })
    }

    /// Desde ahora acepta los archivos que le mande un PC y los guarda ahí. Antes los rechaza.
    pub fn save_files_in(&mut self, folder: &Path) {
        self.files.save_in(folder);
    }

    fn receive(&mut self, peer: DeviceId, msg: BulkMsg) -> Result<()> {
        if let Some(msg) = self.files.receive(peer, msg)? {
            self.endpoint.send(Command::Bulk { peer, msg });
        }
        Ok(())
    }

    /// Quién es, para el PC.
    pub fn id(&self) -> DeviceId {
        Identity::from_seed(&IdentitySeed(self.memory.seed)).id()
    }

    /// Los PC que conoce, el último emparejado al final.
    pub fn pcs(&self) -> Vec<DeviceId> {
        self.memory.peers.iter().filter(|peer| peer.via.is_none()).map(|peer| peer.id).collect()
    }

    /// Para lo que no cubren las demás funciones.
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Se une al PC del código, que tiene que aceptarlo. Si ya lo conocía, no hace nada.
    pub fn pair(&mut self, invite: &str) -> Result<DeviceId> {
        self.accept_invite(invite, false)
    }

    /// Lo mismo, con la invitación que el PC entrega por el cable: vale aunque esté en otra red.
    pub fn pair_by_cable(&mut self, invite: &str) -> Result<DeviceId> {
        self.accept_invite(invite, true)
    }

    fn accept_invite(&mut self, text: &str, cable: bool) -> Result<DeviceId> {
        let invite = PairInvite::from_text(text)?;
        if let Some(known) = self.pcs().into_iter().find(|pc| invite.is_from(*pc)) {
            return Ok(known);
        }
        self.join(Command::AcceptInvite { text: text.to_owned(), cable }, |_, _| {})
    }

    /// Los PC con la pantalla de unir abierta que contestan en ese tiempo. Pregunta a toda la red, así
    /// que no encuentra nada si está limitado a este equipo.
    pub fn search(&mut self, time: Duration) -> Result<Vec<NearPc>> {
        let end = Instant::now() + time;
        let mut found = Vec::new();
        self.endpoint.send(Command::Seek { on: true });
        while let Some(event) = self.next_event(end)? {
            match event {
                Event::Near { pcs } => found = pcs,
                event => self.note(event)?,
            }
        }
        self.endpoint.send(Command::Seek { on: false });
        Ok(found)
    }

    /// Se une a un PC cercano. `show` recibe las seis cifras que hay que escribir en él y las veces que
    /// aún se puede fallar; se le llama otra vez tras cada fallo.
    pub fn pair_near(&mut self, addr: SocketAddr, show: impl FnMut(&str, u8)) -> Result<DeviceId> {
        self.join(Command::JoinNear { addr }, show)
    }

    /// Las cifras que enseñará la próxima vez, en vez de unas al azar.
    pub fn use_digits(&self, digits: &str) -> Result<()> {
        ensure!(self.endpoint.simulate_digits(digits), "tienen que ser seis cifras");
        Ok(())
    }

    fn join(&mut self, how: Command, mut show: impl FnMut(&str, u8)) -> Result<DeviceId> {
        self.endpoint.send(how);
        let limit = Instant::now() + PAIRING_PATIENCE;
        while let Some(event) = self.next_event(limit)? {
            match event {
                Event::JoinDigits { digits, left } => show(&digits, left),
                Event::JoinConfirm => log::info!("falta aceptar en el PC"),
                Event::PeerUpdated { peer, newly_paired: true } => {
                    let pc = peer.id;
                    self.remember(peer)?;
                    return Ok(pc);
                }
                Event::PairingFailed { reason } => bail!("no se pudo unir: {reason}"),
                event => self.note(event)?,
            }
        }
        bail!("la unión no terminó");
    }

    fn remember(&mut self, peer: PeerRecord) -> Result<()> {
        self.memory.peers.retain(|known| (known.id, known.via) != (peer.id, peer.via));
        self.memory.peers.push(peer);
        self.save()
    }

    /// Lo que hay que guardar pase lo que pase. Lo demás no le interesa a quien llama.
    fn note(&mut self, event: Event) -> Result<()> {
        match event {
            Event::PeerUpdated { peer, .. } => self.remember(peer),
            Event::PeerGone { peer, via } => {
                self.memory.peers.retain(|known| (known.id, known.via) != (peer, via));
                self.save()
            }
            _ => Ok(()),
        }
    }

    fn save(&self) -> Result<()> {
        if let Some(file) = &self.file {
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(file, serde_json::to_vec_pretty(&self.memory)?)?;
        }
        Ok(())
    }

    /// Se queda en casa como ayudante. Anota cada petición de encendido y contesta que la envió,
    /// pero no enciende nada.
    pub fn help(&mut self, time: Duration) -> Result<Vec<WakeOrder>> {
        let end = Instant::now() + time;
        let mut orders = Vec::new();
        while let Some(event) = self.next_event(end)? {
            let Event::Signal { peer, msg_id: request, body: SignalBody::Wake { target, macs } } = event
            else {
                self.note(event)?;
                continue;
            };
            let from = self.memory.peers.iter().find(|known| known.id == peer);
            let from = from.map(|known| known.name.clone()).unwrap_or_default();
            log::info!("«{from}» pide encender {target}");
            orders.push(WakeOrder { from, target, macs });
            let body = SignalBody::WakeAck { request, sent: true };
            self.endpoint.send(Command::Signal { peer, body });
        }
        Ok(orders)
    }

    /// Pide que enciendan ese PC a los ayudantes que él presentó, y espera a que lo haga si aún no
    /// hay ninguno. Devuelve los nombres de los que contestan que enviaron la señal.
    pub fn wake(&mut self, pc: DeviceId) -> Result<Vec<String>> {
        let limit = Instant::now() + HELPER_PATIENCE;
        let helpers = |phone: &Self| -> Vec<_> {
            let known = phone.memory.peers.iter().filter(|known| known.via == Some(pc));
            known.map(|known| (known.id, known.name.clone())).collect()
        };
        while helpers(self).is_empty() {
            match self.next_event(limit)? {
                Some(event) => self.note(event)?,
                None => bail!("ese PC no presentó a ningún ayudante"),
            }
        }
        let macs = self.memory.peers.iter().find(|known| known.id == pc).map(|known| known.macs.clone());
        let body = SignalBody::Wake { target: pc, macs: macs.unwrap_or_default() };
        let mut waiting = helpers(self);
        for (peer, _) in &waiting {
            self.endpoint.send(Command::Signal { peer: *peer, body: body.clone() });
        }
        let (limit, mut done) = (Instant::now() + HELPER_PATIENCE, Vec::new());
        while !waiting.is_empty() {
            match self.next_event(limit)? {
                Some(Event::Signal { peer, body: SignalBody::WakeAck { sent, .. }, .. }) => {
                    let answered = waiting.extract_if(.., |(id, _)| *id == peer);
                    done.extend(answered.filter(|_| sent).map(|(_, name)| name));
                }
                Some(event) => self.note(event)?,
                None => break,
            }
        }
        Ok(done)
    }

    /// Lo que cuenta de sí ese PC, sin conectar.
    pub fn state_of(&mut self, pc: DeviceId) -> Result<HostState> {
        self.endpoint.send(Command::Probe { peer: pc });
        let limit = Instant::now() + PATIENCE;
        while let Some(event) = self.next_event(limit)? {
            match event {
                Event::Presence { peer, state: Some(state), .. } if peer == pc => return Ok(state),
                event => self.note(event)?,
            }
        }
        bail!("el PC no dice cómo está");
    }

    /// Enseña en ese PC una notificación de este celular, sin conectar. Falso si el PC no la recibió.
    pub fn alert(&mut self, pc: DeviceId, alert: Alert) -> Result<bool> {
        let key = alert.key;
        self.tell_alert(pc, key, SignalBody::Alert(alert.fitting()))
    }

    /// Esa notificación ya no está en el celular.
    pub fn alert_gone(&mut self, pc: DeviceId, key: u64) -> Result<bool> {
        self.tell_alert(pc, key, SignalBody::AlertGone { key })
    }

    fn tell_alert(&mut self, pc: DeviceId, wanted: u64, body: SignalBody) -> Result<bool> {
        self.endpoint.send(Command::Signal { peer: pc, body });
        let limit = Instant::now() + PATIENCE;
        while let Some(event) = self.next_event(limit)? {
            match event {
                Event::Alerted { peer, key, ok } if (peer, key) == (pc, wanted) => return Ok(ok),
                event => self.note(event)?,
            }
        }
        bail!("no se supo qué fue de la notificación");
    }

    /// Lo siguiente que cuente el núcleo, o nada si se acaba el tiempo.
    fn next_event(&self, limit: Instant) -> Result<Option<Event>> {
        match self.events.recv_deadline(limit) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("el núcleo se detuvo"),
        }
    }

    /// Desde ahora habla con ese PC a través de una red como la que se indica, y con nadie
    /// más. Devuelve el intermediario, para cambiarla en marcha.
    pub fn through(&mut self, pc: DeviceId, conditions: Conditions) -> Result<&Middle> {
        if let Some(middle) = &self.middle {
            middle.set(conditions);
        } else {
            let known = self.memory.peers.iter().find(|peer| peer.id == pc);
            let addr =
                known.and_then(|peer| peer.known_addrs.first()).context("ese PC no está emparejado")?;
            let middle = Middle::start(*addr, conditions)?;
            self.endpoint.simulate_detour(*addr, middle.addr());
            self.middle = Some(middle);
        }
        self.middle.as_ref().context("no hay intermediario")
    }

    /// Espera a que el PC llame, conecta y le manda una pantalla sintética mientras la
    /// pida, con un tono si quiere oírlo, o recibe sus archivos. Vuelve cuando el PC cuelga o al
    /// acabarse el tiempo.
    pub fn show(&mut self, time: Duration) -> Result<Shown> {
        let end = Instant::now() + time;
        let mut shown = Shown::default();
        let mut called: Option<(DeviceId, Instant)> = None;
        let mut screen: Option<Screen> = None;
        let mut tone: Option<Tone> = None;
        let mut next_frame = end;
        loop {
            let now = Instant::now();
            if now >= end {
                break;
            }
            if let (Some((peer, _)), Some(screen)) = (called, screen.as_mut().filter(|_| now >= next_frame)) {
                // Si se atrasa, los cuadros que faltan no salen de golpe.
                next_frame = (next_frame + screen.interval()).max(now);
                let packet = screen.capture()?;
                shown.frames += 1;
                shown.keyframes += u32::from(packet.keyframe);
                self.endpoint.send(Command::Video { peer, stream: StreamKind::PhoneScreen, packet });
                for packet in tone.iter_mut().flat_map(Tone::play) {
                    shown.audio_packets += 1;
                    self.endpoint.send(Command::Audio { peer, packet });
                }
            }
            let event =
                match self.events.recv_deadline(if screen.is_some() { next_frame.min(end) } else { end }) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => bail!("el núcleo se detuvo"),
                };
            match event {
                Event::Signal { peer, body: SignalBody::Call { want }, .. } => {
                    called = Some((peer, Instant::now()));
                    self.endpoint.send(Command::Connect { peer, want, view: None });
                }
                Event::Connected { peer, .. } => {
                    let since = called.map(|(_, at)| at.elapsed().as_secs_f64() * 1_000.0);
                    shown.connect_ms = shown.connect_ms.or(since);
                    called.get_or_insert((peer, Instant::now()));
                    // Como la app: tras un corte sigue mandando. Lo que pida el PC puede llegar antes que esta noticia.
                    screen.iter_mut().for_each(Screen::restart);
                    self.endpoint.send(Command::Ctl { peer, msg: CtlMsg::Phone(screen::STATE) });
                }
                Event::Ctl { peer, msg: CtlMsg::StartView(view) }
                    if view.stream == StreamKind::PhoneScreen =>
                {
                    let started = Screen::new(&view)?;
                    self.endpoint.send(Command::Ctl { peer, msg: CtlMsg::StreamInfo(started.info) });
                    screen = Some(started);
                    next_frame = Instant::now();
                    self.sound(peer, view.audio, &mut tone)?;
                }
                Event::Ctl { peer, msg: CtlMsg::SetAudio { enabled } } if screen.is_some() => {
                    self.sound(peer, enabled, &mut tone)?;
                }
                Event::Ctl { peer, msg: CtlMsg::StopView { stream: StreamKind::PhoneScreen } } => {
                    (screen, tone) = (None, None);
                    let (stream, reason) = (StreamKind::PhoneScreen, StreamEndReason::Requested);
                    self.endpoint.send(Command::Ctl { peer, msg: CtlMsg::StreamEnded { stream, reason } });
                }
                Event::KeyframeNeeded { .. } | Event::FramesLost { .. } => {
                    screen.iter_mut().for_each(Screen::restart);
                }
                Event::Input { events, .. } => shown.input.extend(events),
                Event::TouchMove { .. } => shown.touch_moves += 1,
                Event::Bulk { peer, msg } => self.receive(peer, msg)?,
                // Sin haber conectado, es el final de lo que se estuviera haciendo antes.
                Event::Disconnected { reason, .. } if called.is_some() => {
                    (shown.ended, shown.files) = (Some(reason), self.files.take_done());
                    return Ok(shown);
                }
                event => self.note(event)?,
            }
        }
        if let Some((peer, _)) = called {
            self.endpoint.send(Command::Disconnect { peer });
        }
        shown.files = self.files.take_done();
        Ok(shown)
    }

    /// Como la app: contesta cada vez que se lo piden, y al dejar de pedirlo.
    fn sound(&self, peer: DeviceId, wanted: bool, tone: &mut Option<Tone>) -> Result<()> {
        let state = match (wanted, tone.is_some()) {
            (true, playing) => {
                if !playing {
                    *tone = Some(Tone::new()?);
                }
                PhoneSound::On
            }
            (false, true) => {
                *tone = None;
                PhoneSound::Off
            }
            (false, false) => return Ok(()),
        };
        self.endpoint.send(Command::Ctl { peer, msg: CtlMsg::PhoneSound(state) });
        Ok(())
    }

    /// Conecta, mira la pantalla del PC mientras sigue el guion y desconecta.
    pub fn watch(&mut self, pc: DeviceId, plan: &Plan) -> Result<Report> {
        let Some(known) = self.memory.peers.iter().find(|peer| peer.id == pc) else {
            bail!("ese PC no está emparejado");
        };
        let mut report = Report { pc_name: known.name.clone(), ..Report::default() };
        let save =
            plan.save.as_ref().map(File::create).transpose().context("no se puede guardar el video")?;
        let decoder = DecoderThread::spawn(Endpoint::clone(&self.endpoint), pc, save);
        while let Ok(event) = self.events.try_recv() {
            self.note(event)?;
        }

        let (asked, asked_us) = (Instant::now(), mono_us());
        let since = |us: u64| us.saturating_sub(asked_us) as f64 / 1_000.0;
        let want = SessionWant { view_pc: true, view_phone: false };
        self.endpoint.send(Command::Connect { peer: pc, want, view: Some(plan.view.clone()) });

        let mut film = Film::default();
        let mut connected: Option<Instant> = None;
        let mut steps = plan.script.iter().peekable();
        let mut next_report = asked + REPORT_EVERY;
        loop {
            let now = Instant::now();
            let end = connected.map_or(asked + PATIENCE, |at| at + plan.time);
            if now >= end {
                break;
            }
            while let Some(step) = steps.next_if(|step| connected.is_some_and(|at| now >= at + step.at)) {
                if let Action::Input(_) = step.action {
                    report.input_sent_us.push(mono_us());
                }
                self.act(pc, &step.action);
            }
            if now >= next_report {
                next_report = now + REPORT_EVERY;
                self.endpoint.send(Command::Report { peer: pc, report: film.tell(&decoder) });
            }
            let step = steps.peek().and_then(|step| connected.map(|at| at + step.at));
            let wake = step.into_iter().chain([end, next_report]).min().unwrap_or(end);
            let event = match self.events.recv_deadline(wake) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => bail!("el núcleo se detuvo"),
            };
            match event {
                Event::Connected { path, .. } => {
                    if connected.is_none() {
                        connected = Some(Instant::now());
                        report.connect_ms = since(mono_us());
                    }
                    report.path = Some(path.kind);
                }
                Event::PathChanged { path, .. } => report.path = Some(path.kind),
                Event::Interrupted { .. } => report.interruptions += 1,
                Event::Disconnected { reason, .. } => {
                    report.ended = Some(reason);
                    break;
                }
                Event::Stats { stats, .. } => {
                    (report.rtt_us, report.loss_pct) = (stats.rtt_us, stats.loss_pct);
                    report.frames_lost = stats.frames_lost;
                }
                Event::Ctl { msg: CtlMsg::StreamInfo(info), .. } => {
                    report.info = Some(info);
                    report.formats.push((since(mono_us()), info));
                }
                Event::Ctl { msg: CtlMsg::NoPicture { why }, .. } => {
                    report.no_picture.get_or_insert(why);
                }
                Event::Ctl { msg: CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason }, .. } => {
                    report.stream_ended.get_or_insert(reason);
                }
                Event::Signal { body: SignalBody::Farewell { reason }, .. } => report.farewell = Some(reason),
                Event::Bulk { peer, msg } => self.receive(peer, msg)?,
                Event::Audio { .. } => report.audio_packets += 1,
                Event::Cursor { .. } => report.cursor_moves += 1,
                Event::Video { stream: StreamKind::PcScreen, packet, arrival, .. } => {
                    report.first_frame_ms.get_or_insert(since(arrival.complete_us));
                    report.keyframes += u32::from(packet.keyframe);
                    report.recoveries += u32::from(packet.recovery);
                    film.add(packet.data.len(), &arrival);
                    decoder.push(packet);
                }
                event => self.note(event)?,
            }
        }
        self.endpoint.simulate_cut(false);
        self.endpoint.send(Command::Disconnect { peer: pc });
        if connected.is_none() {
            bail!(match report.ended {
                None => "el PC no terminó de conectar a tiempo",
                Some(DisconnectReason::Unreachable) => "el PC no contesta",
                Some(DisconnectReason::Forgotten) => "el PC ya no reconoce a este celular",
                Some(_) => "el PC cerró la conexión antes de empezar",
            });
        }
        let decoded = decoder.finish();
        report.first_picture_ms = decoded.first_at.map(|at| (at - asked).as_secs_f64() * 1_000.0);
        (report.pictures, report.decode_errors) = (decoded.pictures, decoded.errors);
        report.picture_size = decoded.size;
        report.decode_us = decoded.busy.as_micros() as u64 / decoded.pictures.max(1) as u64;
        report.files = self.files.take_done();
        film.summarize(&mut report);
        Ok(report)
    }

    fn act(&self, pc: DeviceId, action: &Action) {
        match action {
            Action::Pointer(pos) => self.endpoint.send(Command::Pointer { peer: pc, pos: *pos }),
            Action::Input(events) => self.endpoint.send(Command::Input { peer: pc, events: events.clone() }),
            Action::Cut(cut) => self.endpoint.simulate_cut(*cut),
        }
    }
}

/// Los tiempos de cada cuadro recibido.
#[derive(Default)]
struct Film {
    arrivals_us: Vec<u64>,
    latencies_us: Vec<u64>,
    bytes: u64,
    /// Bytes y latencias de cada segundo desde el primer cuadro.
    seconds: Vec<(u32, u64, Vec<u64>)>,
    /// Cuadros y latencias que ya se le contaron al PC.
    told: (u32, usize),
}

impl Film {
    fn add(&mut self, bytes: usize, arrival: &FrameArrival) {
        self.arrivals_us.push(arrival.complete_us);
        self.bytes += bytes as u64;
        // Hasta sincronizar los relojes no se sabe.
        let latency = arrival.captured_local_us.map(|at| arrival.complete_us.saturating_sub(at));
        self.latencies_us.extend(latency);
        let first = self.arrivals_us.first().copied().unwrap_or_default();
        let second = (arrival.complete_us.saturating_sub(first) / 1_000_000) as usize;
        if self.seconds.len() <= second {
            self.seconds.resize_with(second + 1, Default::default);
        }
        let (frames, total, latencies) = &mut self.seconds[second];
        *frames += 1;
        *total += bytes as u64;
        latencies.extend(latency);
    }

    fn tell(&mut self, decoder: &DecoderThread) -> RxReport {
        let progress = decoder.progress();
        let fresh = &self.latencies_us[self.told.1..];
        let network_us = (fresh.iter().sum::<u64>() / fresh.len().max(1) as u64) as u32;
        let decode_us = (progress.busy.as_micros() / progress.pictures.max(1) as u128) as u32;
        let shown = progress.pictures - self.told.0;
        self.told = (progress.pictures, self.latencies_us.len());
        RxReport {
            last_frame: progress.last_frame,
            frames_shown: shown.min(u16::MAX.into()) as u16,
            frames_dropped: 0,
            decode_us,
            network_us,
            total_us: network_us + decode_us,
        }
    }

    fn summarize(self, report: &mut Report) {
        report.frames = self.arrivals_us.len() as u32;
        report.latency_us = Spread::of(self.latencies_us);
        let second = |(frames, bytes, latencies): (u32, u64, Vec<u64>)| {
            let kbps = (bytes * 8 / 1_000) as u32;
            Second { frames, kbps, latency_us: Spread::of(latencies) }
        };
        report.by_second = self.seconds.into_iter().map(second).collect();
        let gaps = self.arrivals_us.windows(2).map(|pair| pair[1].saturating_sub(pair[0]));
        report.longest_gap_ms = gaps.max().unwrap_or(0) as f64 / 1_000.0;
        let (Some(first), Some(last)) = (self.arrivals_us.first(), self.arrivals_us.last()) else { return };
        let seconds = last.saturating_sub(*first) as f64 / 1e6;
        if seconds > 0.0 {
            report.fps = (report.frames - 1) as f64 / seconds;
            report.bitrate_bps = (self.bytes as f64 * 8.0 / seconds) as u64;
        }
    }
}
