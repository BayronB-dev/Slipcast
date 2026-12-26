//! El núcleo tal como lo usa la app: traduce órdenes y avisos, y une la red con el
//! decodificador, el codificador, el sonido y los archivos.
//!
//! No sabe de JNI ni de Android: eso queda detrás de [`Platform`] y de [`Upcalls`].

use crate::contract::*;
use crate::decoder::{self, Action, Control, Frame, Opener, Pipeline, VideoSink};
use crate::encoder::{self, Emitted, Encoder, EncoderEvent, EncoderOrder};
use crate::settings::{self, Settings};
use crate::sound::Sounds;
use crate::stats::VideoMeter;
use crate::upcalls::{Cursor, Upcall, Upcalls};
use crossbeam_channel::{bounded, unbounded, Sender};
use mirror_core::files::{Effect, FileEvent, Files, Target};
use mirror_core::sending::{self, Outgoing, SendEvent, Sending};
use mirror_core::{Command, Endpoint, EndpointConfig, Event, LinkStats, PeerRecord};
use mirror_proto::cloud::Why;
use mirror_proto::pairing::PairInvite;
use mirror_proto::session::*;
use mirror_proto::signal::{Alert, PowerResult, SessionWant, SignalBody};
use mirror_proto::{DeviceId, DeviceKind};
use mirror_sound::playout::{self, AudioSink, Notice, Speaker};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Un cierre de MediaCodec atascado no debe congelar la app.
const RELEASE_TIME: Duration = Duration::from_secs(2);
const FAREWELL_TIME: Duration = Duration::from_millis(1_500);
/// Mientras no se sabe cuánto admite la red.
const START_BPS: u32 = 8_000_000;
const MIN_BPS: u32 = 300_000;

/// Lo que solo existe en un celular.
pub trait Platform: Send + Sync + 'static {
    type Surface: PartialEq + Send + 'static;
    type Opener: Opener<Surface = Self::Surface>;
    type Speaker: Speaker;
    type Encoder: Encoder;

    /// Los decodificadores que abra mandan sus avisos a `events`, con su número.
    fn opener(&self, events: Sender<(u64, decoder::CodecEvent)>) -> Self::Opener;
    fn speaker(&self, notices: Sender<Notice>) -> Self::Speaker;
    /// Codificador en marcha y la superficie donde hay que dibujar.
    fn encoder(
        &self,
        codec: Codec,
        settings: &Settings,
        events: Sender<EncoderEvent>,
    ) -> anyhow::Result<(Self::Encoder, Self::Surface)>;
    /// Da al hilo que llama la prioridad de los hilos de video.
    fn prioritize(&self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureSpec {
    pub codec: Codec,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    /// A cuántos cuadros por segundo se le pide trabajar; si no pasa de `fps`, no se le pide nada.
    pub speed: u16,
    pub bitrate_bps: u32,
}

impl CaptureSpec {
    fn new(
        (width, height, fps, speed): (i32, i32, i32, i32),
        codec: Codec,
        target_bps: Option<u32>,
    ) -> Option<Self> {
        // El color va a la mitad de resolución: los tamaños impares no se pueden codificar.
        let side = |value: i32| (64..=8192).contains(&value).then_some(value as u16 & !1);
        let (width, height, fps) = (side(width)?, side(height)?, fps.clamp(1, 240) as u8);
        let speed = speed.clamp(fps.into(), 960) as u16;
        let mut spec = Self { codec, width, height, fps, speed, bitrate_bps: 0 };
        spec.bitrate_bps = spec.limit(target_bps.unwrap_or(START_BPS));
        Some(spec)
    }

    /// Una décima de bit por píxel ya se ve nítida; más solo alargaría cada envío.
    fn limit(&self, bps: u32) -> u32 {
        let most = self.width as u32 * self.height as u32 / 10 * self.fps as u32;
        bps.min(most.min(20_000_000)).max(MIN_BPS)
    }

    fn info(&self) -> StreamInfo {
        StreamInfo {
            stream: StreamKind::PhoneScreen,
            codec: self.codec,
            width: self.width,
            height: self.height,
            fps: self.fps,
            source_width: self.width,
            source_height: self.height,
            monitor: 0,
        }
    }
}

/// Envía órdenes al núcleo sin mantenerlo vivo.
#[derive(Clone)]
struct Link(Arc<dyn Fn(Command) + Send + Sync>);

impl Link {
    fn send(&self, command: Command) {
        (self.0)(command);
    }

    fn ctl(&self, peer: DeviceId, msg: CtlMsg) {
        self.send(Command::Ctl { peer, msg });
    }

    fn input(&self, peer: DeviceId, event: InputEvent) {
        self.send(Command::Input { peer, events: vec![event] });
    }
}

/// El PC que se está manejando y la cuenta de posiciones que se le enviaron.
#[derive(Default)]
struct Pointing {
    active: Option<DeviceId>,
    /// La cuenta que lleva el núcleo para cada equipo, desde que lo conoce.
    sent: HashMap<DeviceId, u32>,
    /// La que llevaba el activo cuando empezó a serlo.
    base: u32,
}

impl Pointing {
    fn activate(&mut self, peer: Option<DeviceId>) -> bool {
        if self.active == peer {
            return false;
        }
        self.active = peer;
        self.base = peer.and_then(|peer| self.sent.get(&peer).copied()).unwrap_or(0);
        true
    }

    /// Si se vuelve a emparejar, el núcleo empezará otra cuenta.
    fn forget(&mut self, peer: DeviceId) {
        self.sent.remove(&peer);
        if self.active == Some(peer) {
            self.base = 0;
        }
    }

    /// Sin nadie elegido, se atiende a cualquiera.
    fn accepts(&self, peer: DeviceId) -> bool {
        self.active.is_none_or(|active| active == peer)
    }

    /// Cuántas de las enviadas desde que el activo lo es ya se aplicaron.
    fn echo(&self, echo: u32) -> u32 {
        (echo.wrapping_sub(self.base) as i32).max(0) as u32
    }
}

/// La invitación que llegó por adb, si es la del último intento. Al PC que prepara por cable este
/// celular se le deja manejarlo, y solo a él: recordar que el intento fue por cable no bastaría, porque
/// el que termina puede ser otro anterior.
type CableInvite = Arc<Mutex<Option<PairInvite>>>;

pub struct Host<P: Platform> {
    platform: Arc<P>,
    endpoint: Option<Arc<Endpoint>>,
    link: Link,
    cable: CableInvite,
    pointing: Arc<Mutex<Pointing>>,
    surface: Mutex<bool>,
    video: Option<Sender<Control<P::Surface>>>,
    frames: VideoSink,
    audio: AudioSink,
    files: Files,
    sending: Sending,
    captures: Arc<Captures>,
    sounds: Sounds,
    upcalls: Upcalls,
    threads: Vec<JoinHandle<()>>,
}

impl<P: Platform> Host<P> {
    pub fn start(platform: P, config: EndpointConfig, upcalls: Upcalls) -> anyhow::Result<Self> {
        let platform = Arc::new(platform);
        let endpoint: Arc<OnceLock<Weak<Endpoint>>> = Arc::default();
        let link = {
            let endpoint = endpoint.clone();
            Link(Arc::new(move |command| {
                if let Some(endpoint) = endpoint.get().and_then(Weak::upgrade) {
                    endpoint.send(command);
                }
            }))
        };
        let pointing: Arc<Mutex<Pointing>> = Arc::default();
        let captures = Arc::new(Captures::new(link.clone(), upcalls.clone()));
        let sounds = {
            let link = link.clone();
            Sounds::new(move |peer, packet| link.send(Command::Audio { peer, packet }))
        };
        let meter = Arc::new(VideoMeter::new(Instant::now()));

        let (video, video_control, video_inbox) = decoder::channel();
        let decoding = {
            let (platform, meter, link) = (platform.clone(), meter.clone(), link.clone());
            let (pointing, upcalls) = (pointing.clone(), upcalls.clone());
            spawn("mirror-video", move || {
                platform.prioritize();
                let mut act = |action| act_on_video(action, &pointing, &link, &upcalls);
                loop {
                    let (events, codec) = unbounded();
                    let pipeline = Pipeline::new(platform.opener(events), meter.clone());
                    let attempt = || decoder::run(pipeline, &video_inbox, &codec, &mut act);
                    match catch_unwind(AssertUnwindSafe(attempt)) {
                        Ok(()) => return,
                        Err(_) => {
                            log::error!("fallo interno del decodificador");
                            act(Action::Problem { text: "fallo interno".into(), fatal: true });
                        }
                    }
                }
            })?
        };

        let (notices, notices_rx) = unbounded();
        let audio = AudioSink::new(notices.clone());
        let playing = {
            let (sink, platform) = (audio.clone(), platform.clone());
            spawn("mirror-sonido", move || playout::run(sink, notices_rx, platform.speaker(notices)))?
        };

        let files = {
            let (link, upcalls) = (link.clone(), upcalls.clone());
            Files::spawn(DeviceKind::Phone, move |effect| match effect {
                Effect::Send(peer, msg) => link.send(Command::Bulk { peer, msg }),
                Effect::Event(event) => upcalls.event(event.into()),
            })?
        };

        let sending = {
            let (link, upcalls) = (link.clone(), upcalls.clone());
            Sending::spawn(move |effect| match effect {
                sending::Effect::Send(peer, msg) => link.send(Command::Bulk { peer, msg }),
                sending::Effect::Event(event) => upcalls.event(event.into()),
            })?
        };

        let cable = CableInvite::default();
        let router = Router {
            link: link.clone(),
            cable: cable.clone(),
            pointing: pointing.clone(),
            video: video.clone(),
            meter,
            audio: audio.clone(),
            files: files.clone(),
            sending: sending.clone(),
            captures: captures.clone(),
            upcalls: upcalls.clone(),
        };
        let started = Arc::new(Endpoint::start(config, move |event| router.route(event))?);
        let _ = endpoint.set(Arc::downgrade(&started));
        Ok(Self {
            platform,
            endpoint: Some(started),
            link,
            cable,
            pointing,
            surface: Mutex::new(false),
            video: Some(video_control),
            frames: video,
            audio,
            files,
            sending,
            captures,
            sounds,
            upcalls,
            threads: vec![decoding, playing],
        })
    }

    pub fn command(&self, command: CommandJson) {
        match command {
            CommandJson::RefuseFile { peer, id } => self.files.refuse(peer, id),
            CommandJson::CancelFile { peer, id } => self.files.cancel(peer, id),
            CommandJson::SendText { peer, id, text } => self.sending.text(peer, id, text),
            CommandJson::CancelSend { id } => self.sending.cancel(id),
            CommandJson::Farewell { reason } => {
                // Es la única que espera, y la app no puede esperar.
                let (link, wait) = (self.link.clone(), FAREWELL_TIME);
                let sent = spawn("mirror-despedida", move || link.send(Command::Farewell { reason, wait }));
                if let Err(error) = sent {
                    log::warn!("no se pudo enviar la despedida: {error}");
                }
            }
            command => {
                match &command {
                    // Cada intento sustituye al anterior.
                    CommandJson::JoinNear { .. } | CommandJson::CancelJoin => *self.cable.lock() = None,
                    CommandJson::AcceptInvite { text, cable } => {
                        *self.cable.lock() = PairInvite::from_text(text).ok().filter(|_| *cable);
                    }
                    CommandJson::Forget { peer } => self.pointing.lock().forget(*peer),
                    CommandJson::WantApp { peer } => self.files.want_app(*peer),
                    // Además por la sesión, si la hay: por ahí no importa que alguna de las dos horas esté mal,
                    // y lo que se cancela pudo pedirlo otro equipo o alguien en el propio PC.
                    CommandJson::CancelPower { peer } => self.link.ctl(*peer, CtlMsg::CancelPower),
                    // Con la sesión ya abierta no habrá otra conexión que lo anuncie.
                    CommandJson::Connect { want: SessionWant { view_pc: true, .. }, .. }
                    | CommandJson::StartView {
                        view: ViewRequest { stream: StreamKind::PcScreen, .. }, ..
                    } => {
                        self.frames.expect_image();
                    }
                    _ => {}
                }
                if let Some(command) = to_core(command) {
                    self.link.send(command);
                }
            }
        }
    }

    // --- Manejar el PC

    pub fn set_active_peer(&self, peer: Option<DeviceId>) {
        if self.pointing.lock().activate(peer) {
            self.upcalls.forget_cursor();
        }
    }

    pub fn pointer(&self, x: i32, y: i32) {
        let mut pointing = self.pointing.lock();
        let Some(peer) = pointing.active else { return };
        // Con el candado tomado: la cuenta debe seguir el orden en que se envían.
        let sent = pointing.sent.entry(peer).or_default();
        *sent = sent.wrapping_add(1);
        self.link.send(Command::Pointer { peer, pos: point(x, y) });
    }

    pub fn button(&self, button: i32, down: bool, x: i32, y: i32) {
        use MouseButton::*;
        let Some(button) = [Left, Right, Middle, Back, Forward].get(button as usize).copied() else { return };
        self.input(InputEvent::Button { button, down, pos: point(x, y) });
    }

    pub fn wheel(&self, dx: i32, dy: i32) {
        let short = |value: i32| value.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.input(InputEvent::Wheel { dx: short(dx), dy: short(dy) });
    }

    pub fn key(&self, code: i32, down: bool) {
        if let Ok(code) = u16::try_from(code) {
            self.input(InputEvent::Key { code: KeyCode(code), down });
        }
    }

    pub fn text(&self, text: String) {
        if !text.is_empty() {
            self.input(InputEvent::Text(text));
        }
    }

    fn input(&self, event: InputEvent) {
        if let Some(peer) = self.pointing.lock().active {
            self.link.input(peer, event);
        }
    }

    pub fn replay_cursor(&self) {
        self.upcalls.replay_cursor();
    }

    // --- Ver el PC

    pub fn set_decoders(&self, catalog: Vec<DecoderJson>) {
        self.control_video(Control::Catalog(catalog));
    }

    /// Al volver, la superficie anterior ya no la usa nadie.
    pub fn set_video_surface(&self, surface: Option<P::Surface>) {
        // El candado ordena las llamadas de hilos distintos.
        let mut has_surface = self.surface.lock();
        let had_surface = std::mem::replace(&mut *has_surface, surface.is_some());
        let (released, wait) = bounded(0);
        self.control_video(Control::Surface(surface, released));
        if had_surface && wait.recv_timeout(RELEASE_TIME) == Err(crossbeam_channel::RecvTimeoutError::Timeout)
        {
            log::error!("el decodificador no soltó la superficie a tiempo");
        }
    }

    fn control_video(&self, control: Control<P::Surface>) {
        if let Some(video) = &self.video {
            let _ = video.send(control);
        }
    }

    pub fn set_audio_enabled(&self, enabled: bool) {
        self.audio.set_enabled(enabled);
    }

    // --- Dejarse ver

    pub fn start_capture(
        &self,
        peer: DeviceId,
        size: (i32, i32, i32, i32),
        codec: Codec,
    ) -> Option<P::Surface> {
        let Some(spec) = CaptureSpec::new(size, codec, self.captures.target(peer)) else {
            log::error!("no se puede codificar una pantalla de {}x{}", size.0, size.1);
            return None;
        };
        self.captures.start(self.platform.clone(), peer, spec)
    }

    pub fn stop_capture(&self) {
        self.captures.stop();
    }

    /// Desde ahora, lo que se entregue en [`Self::sound`] es para ese equipo.
    pub fn start_sound(&self, peer: DeviceId) -> anyhow::Result<()> {
        self.sounds.start(peer)
    }

    /// Lo que acaba de sonar, con los canales intercalados. Solo lo oye quien está mirando.
    pub fn sound(&self, samples: impl Iterator<Item = f32>) {
        self.sounds.push(samples, |peer| self.captures.is_viewer(peer));
    }

    pub fn stop_sound(&self) {
        self.sounds.stop();
    }

    pub fn accept_file(&self, peer: DeviceId, id: u32, target: Target) {
        self.files.accept(peer, id, target);
    }

    /// Termina con un `send_ended`, llegue o no.
    pub fn send_file(&self, peer: DeviceId, id: u32, file: Outgoing) {
        self.sending.file(peer, id, file);
    }

    pub fn upcalls(&self) -> &Upcalls {
        &self.upcalls
    }
}

impl<P: Platform> Drop for Host<P> {
    fn drop(&mut self) {
        // Primero la red: después nadie más puede traer nada.
        self.endpoint = None;
        self.captures.stop();
        self.sounds.stop();
        self.video = None;
        self.audio.close();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.upcalls.close();
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(work)
}

fn point(x: i32, y: i32) -> Point {
    let side = |value: i32| value.clamp(0, u16::MAX as i32) as u16;
    Point { x: side(x), y: side(y) }
}

fn act_on_video(action: Action, pointing: &Mutex<Pointing>, link: &Link, upcalls: &Upcalls) {
    let Some(peer) = pointing.lock().active else { return };
    match action {
        Action::RequestKeyframe => {
            link.send(Command::RequestKeyframe { peer, stream: StreamKind::PcScreen });
        }
        Action::Report(report) => link.send(Command::Report { peer, report }),
        Action::FirstFrame => upcalls.event(EventJson::FirstFrame { peer }),
        Action::Problem { text, fatal } => upcalls.event(EventJson::VideoProblem { peer, text, fatal }),
    }
}

// ---------------------------------------------------------------- La pantalla del celular

struct Capture {
    peer: DeviceId,
    spec: CaptureSpec,
    orders: Sender<EncoderOrder>,
    thread: JoinHandle<()>,
}

/// La captura en marcha, si la hay. Solo se codifica para un equipo a la vez.
struct Captures {
    link: Link,
    upcalls: Upcalls,
    current: Mutex<Option<Capture>>,
    /// Quién mira este celular. Al cambiar de tamaño no deja de mirar, aunque durante un momento
    /// no haya captura.
    viewer: Mutex<Option<DeviceId>>,
    /// Lo que admite la red hacia cada equipo, para empezar ya con la tasa buena.
    targets: Mutex<HashMap<DeviceId, u32>>,
    /// Empezar y parar tardan: así no se cruzan sin hacer esperar a la red.
    changing: Mutex<()>,
}

impl Captures {
    fn new(link: Link, upcalls: Upcalls) -> Self {
        let (current, viewer, targets, changing) = Default::default();
        Self { link, upcalls, current, viewer, targets, changing }
    }

    fn start<P: Platform>(&self, platform: Arc<P>, peer: DeviceId, spec: CaptureSpec) -> Option<P::Surface> {
        let _turn = self.changing.lock();
        self.close();
        let (orders, orders_rx) = unbounded();
        let (ready, is_ready) = bounded(1);
        let (link, upcalls) = (self.link.clone(), self.upcalls.clone());
        let thread = spawn("mirror-captura", move || {
            platform.prioritize();
            let mut opened = Err(anyhow::anyhow!("sin ajustes que probar"));
            for settings in settings::encoder(&spec) {
                // Un canal por intento: los avisos de uno fallido no deben parar al bueno.
                let (events, events_rx) = unbounded();
                opened = platform.encoder(spec.codec, &settings, events).map(|open| (open, events_rx));
                match &opened {
                    Ok(_) => break,
                    Err(error) => log::warn!("no se pudo abrir el codificador: {error:#}"),
                }
            }
            let (encoder, events_rx) = match opened {
                Ok(((encoder, surface), events_rx)) => {
                    let _ = ready.send(Ok(surface));
                    (encoder, events_rx)
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            encoder::run(encoder, spec.codec, events_rx, orders_rx, |emitted| match emitted {
                Emitted::Frame(packet) => {
                    link.send(Command::Video { peer, stream: StreamKind::PhoneScreen, packet });
                }
                Emitted::Refresh => upcalls.push(Upcall::CaptureRefresh),
                Emitted::Failed(text) => {
                    log::error!("falló el codificador: {text}");
                    upcalls.event(EventJson::CaptureFailed { text });
                }
            });
        });
        let opened = thread.map_err(anyhow::Error::from).and_then(|thread| {
            let surface = is_ready.recv().unwrap_or_else(|_| Err(anyhow::anyhow!("fallo interno")))?;
            Ok((thread, surface))
        });
        match opened {
            Ok((thread, surface)) => {
                self.link.ctl(peer, CtlMsg::StreamInfo(spec.info()));
                *self.current.lock() = Some(Capture { peer, spec, orders, thread });
                *self.viewer.lock() = Some(peer);
                Some(surface)
            }
            Err(error) => {
                log::error!("no se pudo abrir el codificador {spec:?}: {error:#}");
                None
            }
        }
    }

    fn stop(&self) {
        let _turn = self.changing.lock();
        *self.viewer.lock() = None;
        self.close();
    }

    /// Solo maneja el celular quien lo está viendo.
    fn is_viewer(&self, peer: DeviceId) -> bool {
        *self.viewer.lock() == Some(peer)
    }

    fn close(&self) {
        let capture = self.current.lock().take();
        if let Some(Capture { orders, thread, .. }) = capture {
            drop(orders);
            let _ = thread.join();
        }
    }

    fn target(&self, peer: DeviceId) -> Option<u32> {
        self.targets.lock().get(&peer).copied()
    }

    fn set_target(&self, peer: DeviceId, bps: u32) {
        self.targets.lock().insert(peer, bps);
        if let Some(capture) = &*self.current.lock() {
            if capture.peer == peer {
                let _ = capture.orders.send(EncoderOrder::Bitrate(capture.spec.limit(bps)));
            }
        }
    }

    fn order(&self, peer: DeviceId, order: EncoderOrder) {
        if let Some(capture) = self.current.lock().as_ref().filter(|capture| capture.peer == peer) {
            let _ = capture.orders.send(order);
        }
    }

    /// Quien acaba de llegar no sabe qué se le está enviando ni tiene ninguna imagen.
    fn introduce(&self, peer: DeviceId) {
        if let Some(capture) = self.current.lock().as_ref().filter(|capture| capture.peer == peer) {
            self.link.ctl(peer, CtlMsg::StreamInfo(capture.spec.info()));
            let _ = capture.orders.send(EncoderOrder::Key);
        }
    }

    /// La próxima vez puede llegar por otra red.
    fn forget(&self, peer: DeviceId) {
        self.targets.lock().remove(&peer);
    }
}

// ---------------------------------------------------------------- Del núcleo a la app

/// Reparte lo que llega. Corre en el hilo de red: nada de aquí espera.
struct Router {
    link: Link,
    cable: CableInvite,
    pointing: Arc<Mutex<Pointing>>,
    video: VideoSink,
    meter: Arc<VideoMeter>,
    audio: AudioSink,
    files: Files,
    sending: Sending,
    captures: Arc<Captures>,
    upcalls: Upcalls,
}

impl Router {
    fn route(&self, event: Event) {
        use EventJson as J;
        let json = match event {
            Event::Listening { port } => J::Listening { port },
            Event::Near { pcs } => J::Near { pcs },
            Event::JoinDigits { digits, left } => J::JoinDigits { digits, left },
            Event::JoinConfirm => J::JoinConfirm,
            Event::PairingFailed { reason } => J::PairingFailed { reason },
            Event::PeerUpdated { peer, newly_paired } => {
                let Ok(record) = serde_json::to_value(&peer) else { return };
                let from_it = |invite: &mut PairInvite| invite.is_from(peer.id);
                let by_cable = newly_paired && self.cable.lock().take_if(from_it).is_some();
                J::PeerUpdated { peer: peer_json(peer), record, newly_paired, by_cable }
            }
            Event::PeerGone { peer, via } => {
                self.pointing.lock().forget(peer);
                self.sending.gone(peer);
                J::PeerGone { peer, via }
            }
            Event::Connecting { peer, want, .. } => J::Connecting { peer, want },
            Event::Connected { peer, path } => {
                if self.accepts(peer) {
                    self.video.expect_image();
                }
                self.captures.introduce(peer);
                self.sending.connected(peer);
                J::Connected { peer, path }
            }
            Event::PathChanged { peer, path } => J::PathChanged { peer, path },
            Event::Interrupted { peer } => J::Interrupted { peer },
            Event::Disconnected { peer, reason } => {
                if self.accepts(peer) {
                    self.video.ended();
                }
                self.captures.forget(peer);
                self.upcalls.event(J::Disconnected { peer, reason });
                // Después: así la app ya sabe por qué no llegó lo que estaba a medias.
                self.sending.gone(peer);
                return self.files.gone(peer);
            }
            Event::Presence { peer, reachable, state } => J::Presence { peer, reachable, state },
            Event::Outdated { peer, which } => J::Outdated { peer, which },
            Event::Alerted { peer, key, ok } => J::AlertEnded { peer, key: key.to_string(), ok },
            Event::Cloud { online, members } => J::Cloud { online, members },
            Event::CloudRefused { group, why: Why::Revoked } => J::Forgotten { peer: group },
            Event::Signal { peer, msg_id, body } => match self.signal(peer, msg_id, body) {
                Some(json) => json,
                None => return,
            },
            Event::Ctl { peer, msg } => match self.ctl(peer, msg) {
                Some(json) => json,
                None => return,
            },
            Event::Stats { peer, stats } => J::Stats { peer, stats: self.stats(peer, stats) },

            Event::Video { peer, stream: StreamKind::PcScreen, packet, arrival } => {
                if self.accepts(peer) {
                    self.video.frame(Frame { packet, arrival });
                }
                return;
            }
            Event::Audio { peer, packet } => {
                if self.accepts(peer) {
                    self.audio.push(packet);
                }
                return;
            }
            Event::Cursor { peer, cursor } => {
                let pointing = self.pointing.lock();
                if pointing.accepts(peer) {
                    let CursorPos { pos, visible, shape, echo, .. } = cursor;
                    let echo = pointing.echo(echo);
                    self.upcalls.cursor(Cursor { x: pos.x, y: pos.y, visible, shape, echo });
                }
                return;
            }
            Event::Input { peer, events } if self.captures.is_viewer(peer) => {
                return self.upcalls.push(Upcall::Input(events.into_iter().map(InputJson::from).collect()));
            }
            Event::TouchMove { peer, touches } if self.captures.is_viewer(peer) => {
                return self.upcalls.push(Upcall::TouchMove(touches));
            }
            Event::Bulk { peer, msg } => {
                if let Some(msg) = self.sending.answer(peer, msg) {
                    self.files.receive(peer, msg);
                }
                return;
            }
            Event::KeyframeNeeded { peer, stream: StreamKind::PhoneScreen } => {
                return self.captures.order(peer, EncoderOrder::Key);
            }
            Event::FramesLost { peer, stream: StreamKind::PhoneScreen, last, .. } => {
                return self.captures.order(peer, EncoderOrder::Lost { last });
            }
            Event::BitrateTarget { peer, bps } => return self.captures.set_target(peer, bps),

            // Son cosas del PC, o de quien no mira, o no hacen falta aquí.
            Event::Input { .. }
            | Event::TouchMove { .. }
            | Event::Invite { .. }
            | Event::PairingAsk { .. }
            | Event::PairingApproval { .. }
            | Event::PairingEnded { .. }
            | Event::CloudRefused { .. }
            | Event::PortMapping { .. }
            | Event::Video { .. }
            | Event::Pointer { .. }
            | Event::Report { .. }
            | Event::KeyframeNeeded { .. }
            | Event::FramesLost { .. } => return,
        };
        self.upcalls.event(json);
    }

    fn accepts(&self, peer: DeviceId) -> bool {
        self.pointing.lock().accepts(peer)
    }

    fn stats(&self, peer: DeviceId, link: LinkStats) -> StatsJson {
        let video = if self.accepts(peer) { self.meter.take(Instant::now()) } else { Default::default() };
        StatsJson {
            rtt_us: link.rtt_us,
            target_bps: link.target_bps,
            received_bps: link.received_bps,
            loss_pct: link.loss_pct,
            fps: video.fps,
            decode_us: video.decode_us,
            total_us: video.total_us,
        }
    }

    fn signal(&self, peer: DeviceId, msg_id: u64, body: SignalBody) -> Option<EventJson> {
        use EventJson as J;
        Some(match body {
            SignalBody::Call { want } => J::Call { peer, want },
            SignalBody::PowerAck { result, .. } => J::PowerResult { peer, result },
            SignalBody::Wake { target, macs } => {
                J::WakeRequest { peer, request: msg_id.to_string(), target, macs }
            }
            SignalBody::WakeAck { sent, .. } => J::WakeResult { peer, sent },
            SignalBody::Farewell { reason } => J::Farewell { peer, reason },
            SignalBody::Power { .. } => {
                // Una app no puede apagar el celular; sin respuesta, el PC insistiría.
                let body = SignalBody::PowerAck { request: msg_id, result: PowerResult::Unsupported };
                self.link.send(Command::Signal { peer, body });
                return None;
            }
            _ => return None,
        })
    }

    fn ctl(&self, peer: DeviceId, msg: CtlMsg) -> Option<EventJson> {
        use EventJson as J;
        Some(match msg {
            CtlMsg::StartView(view) => {
                if view.stream == StreamKind::PhoneScreen {
                    self.captures.introduce(peer);
                }
                J::StartView { peer, view }
            }
            CtlMsg::StopView { stream } => J::StopView { peer, stream },
            CtlMsg::StreamInfo(info) => J::StreamInfo { peer, info },
            CtlMsg::StreamEnded { stream, reason } => {
                if (stream, reason) == (StreamKind::PcScreen, StreamEndReason::Failed) && self.accepts(peer) {
                    // Puede volver sola, y la app, que ya cuenta por qué no la hay, tiene que enterarse. Lo que
                    // quede de antes no vale: parecería que volvió.
                    self.video.ended();
                    self.video.expect_image();
                }
                J::StreamEnded { peer, stream, reason }
            }
            CtlMsg::CursorShape(shape) => {
                if self.accepts(peer) && is_drawable(&shape) {
                    self.upcalls.shape(shape);
                }
                return None;
            }
            CtlMsg::Clipboard { text } => J::Clipboard { peer, text },
            CtlMsg::TypeText { text } => J::TypeText { peer, text },
            CtlMsg::Monitors(monitors) => J::Monitors { peer, monitors },
            CtlMsg::Desktop(state) => J::Desktop { peer, state },
            CtlMsg::PowerCountdown { action, seconds } => J::PowerCountdown { peer, action, seconds },
            CtlMsg::CancelPower => J::CancelPower { peer },
            CtlMsg::NoPicture { why } => J::NoPicture { peer, why },
            CtlMsg::SetAudio { enabled } => J::SetAudio { peer, enabled },
            // Son para un PC, o asuntos entre los núcleos.
            CtlMsg::Phone(_)
            | CtlMsg::PhoneSound(_)
            | CtlMsg::SecureAttention
            | CtlMsg::Power { .. }
            | CtlMsg::Bye
            | CtlMsg::Remember { .. } => return None,
        })
    }
}

/// La app crea una imagen con estos datos: si no cuadran, fallaría allí.
fn is_drawable(shape: &CursorShape) -> bool {
    let sides = 1..=CursorShape::MAX_SIDE;
    sides.contains(&shape.width)
        && sides.contains(&shape.height)
        && shape.rgba.len() == shape.width as usize * shape.height as usize * 4
}

/// Lo que cuenta de los archivos que llegan el código que se comparte con el PC, como lo entiende la app.
impl From<FileEvent> for EventJson {
    fn from(event: FileEvent) -> Self {
        match event {
            FileEvent::Offered { peer, id, name, size } => Self::FileOffer { peer, id, name, size },
            FileEvent::AppOffered { peer, id, version, size } => Self::AppOffer { peer, id, version, size },
            FileEvent::Progress { peer, id, received, size } => {
                Self::FileProgress { peer, id, received, size }
            }
            FileEvent::Ended { peer, id, ok } => Self::FileEnded { peer, id, ok },
        }
    }
}

impl From<SendEvent> for EventJson {
    fn from(event: SendEvent) -> Self {
        match event {
            SendEvent::Progress { peer, id, sent, size } => Self::SendProgress { peer, id, sent, size },
            SendEvent::Ended { peer, id, how } => Self::SendEnded { peer, id, how },
        }
    }
}

fn peer_json(peer: PeerRecord) -> PeerJson {
    let PeerRecord { id, kind, name, macs, via, .. } = peer;
    PeerJson { id, kind, name, macs, via }
}

// ---------------------------------------------------------------- De la app al núcleo

/// `None` si la orden no es para el núcleo o no tiene sentido.
fn to_core(command: CommandJson) -> Option<Command> {
    use CommandJson as J;
    let ctl = |peer, msg| Command::Ctl { peer, msg };
    let signal = |peer, body| Command::Signal { peer, body };
    Some(match command {
        J::Seek { on } => Command::Seek { on },
        J::JoinNear { addr } => Command::JoinNear { addr },
        J::AcceptInvite { text, cable } => Command::AcceptInvite { text, cable },
        J::CancelJoin => Command::CancelJoin,
        J::Forget { peer } => Command::Forget { peer },
        J::Connect { peer, want, view } => Command::Connect { peer, want, view },
        J::Disconnect { peer } => Command::Disconnect { peer },
        J::Probe { peer } => Command::Probe { peer },
        J::NetworkChanged => Command::NetworkChanged,
        J::Awoke => Command::Awoke,
        J::SetState { state } => Command::SetHostState(state),
        J::SetLanOnly { value } => Command::SetLanOnly(value),
        J::Power { peer, action, force } => signal(peer, SignalBody::Power { action, force }),
        J::CancelPower { peer } => signal(peer, SignalBody::CancelPower),
        J::Wake { peer, target, macs } => signal(peer, SignalBody::Wake { target, macs }),
        J::WakeAck { peer, request, sent } => match request.parse() {
            Ok(request) => signal(peer, SignalBody::WakeAck { request, sent }),
            Err(_) => {
                log::warn!("respuesta a una petición de encendido que no existe");
                return None;
            }
        },
        J::Alert { peer, key, package, app, title, text } => {
            let alert = Alert { key: key.parse().ok()?, package, app, title, text };
            signal(peer, SignalBody::Alert(alert.fitting()))
        }
        J::AlertGone { peer, key } => signal(peer, SignalBody::AlertGone { key: key.parse().ok()? }),
        J::StartView { peer, view } => ctl(peer, CtlMsg::StartView(view)),
        J::StopView { peer, stream } => ctl(peer, CtlMsg::StopView { stream }),
        J::StreamEnded { peer, stream, reason } => ctl(peer, CtlMsg::StreamEnded { stream, reason }),
        J::Clipboard { peer, text } => ctl(peer, CtlMsg::Clipboard { text }),
        J::TypeText { peer, text } => ctl(peer, CtlMsg::TypeText { text }),
        J::SetAudio { peer, enabled } => ctl(peer, CtlMsg::SetAudio { enabled }),
        J::SecureAttention { peer } => ctl(peer, CtlMsg::SecureAttention),
        J::PhoneState { peer, state } => ctl(peer, CtlMsg::Phone(state)),
        J::PhoneSound { peer, state } => ctl(peer, CtlMsg::PhoneSound(state)),
        J::Input { peer, events } => {
            Command::Input { peer, events: events.into_iter().map(InputEvent::from).collect() }
        }
        J::BitrateLimits { peer, min_bps, max_bps } => Command::BitrateLimits { peer, min_bps, max_bps },
        J::WantApp { peer } => Command::Bulk { peer, msg: BulkMsg::WantApp },
        J::Farewell { .. }
        | J::RefuseFile { .. }
        | J::CancelFile { .. }
        | J::SendText { .. }
        | J::CancelSend { .. } => return None,
    })
}

/// Lo que recibe `create`. Un registro dañado no debe dejar sin los demás.
pub fn endpoint_config(config: Config, seed: [u8; 32], records: Vec<serde_json::Value>) -> EndpointConfig {
    let peers = records.into_iter().filter_map(|record| match serde_json::from_value(record) {
        Ok(peer) => Some(peer),
        Err(error) => {
            log::error!("se ignora un equipo guardado que no se entiende: {error}");
            None
        }
    });
    let peers = peers.collect();
    let Config { name, app_version, kind, port, lan_only } = config;
    EndpointConfig {
        kind: if kind == DeviceKind::Pc { DeviceKind::Phone } else { kind },
        seed: mirror_core::IdentitySeed(seed),
        name,
        app_version,
        peers,
        port,
        // Cada PC dice dónde está el suyo.
        cloud_url: None,
        upnp: false,
        lan_only,
        loopback_only: crate::device::LOOPBACK_ONLY,
    }
}

#[cfg(test)]
mod tests;
