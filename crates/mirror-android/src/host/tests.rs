//! El anfitrión completo contra un PC de verdad: dos núcleos en 127.0.0.1. Solo son de
//! mentira MediaCodec y el altavoz.

use super::*;
use crate::decoder::{CodecEvent, Decoder, Plan};
use crate::encoder::Output;
use crate::format::tests::keyframe;
use crate::format::StreamFormat;
use crate::settings::Value;
use crossbeam_channel::{Receiver, TryRecvError};
use mirror_core::clock::mono_us;
use mirror_core::identity::Identity;
use mirror_core::{DisconnectReason, NearPc, PairingError};
use mirror_proto::ipc::{AudioPacket, VideoPacket};
use mirror_proto::signal::{PowerAction, SessionWant};
use mirror_sound::playout::Playout;
use std::sync::atomic::{AtomicUsize, Ordering};

const PATIENCE: Duration = Duration::from_secs(8);

#[derive(Clone, Default)]
struct Fake(Arc<World>);

#[derive(Default)]
struct World {
    /// Superficies con un decodificador encima, y las que hubo.
    in_use: Mutex<Vec<u32>>,
    shown: AtomicUsize,
    speakers: AtomicUsize,
    keys: AtomicUsize,
    bitrate: Mutex<Option<u32>>,
    refuse_encoder: bool,
    /// Lo que tarda en cerrarse un decodificador.
    slow_close: Duration,
}

struct FakeDecoder {
    world: Arc<World>,
    surface: u32,
    number: u64,
    events: Sender<(u64, CodecEvent)>,
}

impl Platform for Fake {
    type Surface = u32;
    type Opener = FakeOpener;
    type Speaker = FakeSpeaker;
    type Encoder = FakeEncoder;

    fn opener(&self, events: Sender<(u64, CodecEvent)>) -> FakeOpener {
        FakeOpener(self.0.clone(), events)
    }

    fn speaker(&self, _: Sender<Notice>) -> FakeSpeaker {
        FakeSpeaker(self.0.clone())
    }

    fn encoder(
        &self,
        _: Codec,
        settings: &Settings,
        events: Sender<EncoderEvent>,
    ) -> anyhow::Result<(FakeEncoder, u32)> {
        anyhow::ensure!(!self.0.refuse_encoder, "no hay codificador");
        if settings.iter().any(|(key, _)| *key == "profile") {
            // Este no admite que le elijan el perfil, y además protesta tarde.
            events.send(EncoderEvent::Failed("aviso atrasado".into()))?;
            anyhow::bail!("perfil no admitido");
        }
        let bitrate = settings.iter().find(|(key, _)| *key == "bitrate");
        let Some((_, Value::Int(bitrate))) = bitrate else { anyhow::bail!("sin tasa") };
        *self.0.bitrate.lock() = Some(*bitrate as u32);
        let encoder = FakeEncoder(self.0.clone(), events);
        encoder.emit(true);
        Ok((encoder, 77))
    }
}

struct FakeOpener(Arc<World>, Sender<(u64, CodecEvent)>);

impl Opener for FakeOpener {
    type Surface = u32;
    type Decoder = FakeDecoder;

    fn open(
        &mut self,
        _: &Plan,
        _: &StreamFormat,
        surface: &u32,
        number: u64,
    ) -> anyhow::Result<FakeDecoder> {
        self.0.in_use.lock().push(*surface);
        for index in 0..4 {
            self.1.send((number, CodecEvent::Input(index)))?;
        }
        Ok(FakeDecoder { world: self.0.clone(), surface: *surface, number, events: self.1.clone() })
    }
}

/// Decodifica en el acto.
impl Decoder for FakeDecoder {
    fn queue(&mut self, input: usize, _: &[u8], pts_us: u64) -> anyhow::Result<()> {
        self.events.send((self.number, CodecEvent::Output { index: input, pts_us }))?;
        self.events.send((self.number, CodecEvent::Input(input)))?;
        Ok(())
    }

    fn release(&mut self, _: usize, show: bool) -> anyhow::Result<()> {
        self.world.shown.fetch_add(show as usize, Ordering::Relaxed);
        Ok(())
    }
}

impl Drop for FakeDecoder {
    fn drop(&mut self) {
        std::thread::sleep(self.world.slow_close);
        self.world.in_use.lock().retain(|surface| *surface != self.surface);
    }
}

struct FakeSpeaker(Arc<World>);

impl Speaker for FakeSpeaker {
    fn start(&mut self, _: Arc<Mutex<Playout>>) -> anyhow::Result<()> {
        self.0.speakers.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn stop(&mut self) {}
}

struct FakeEncoder(Arc<World>, Sender<EncoderEvent>);

impl FakeEncoder {
    fn emit(&self, key: bool) {
        let output =
            Output { index: 0, offset: 0, size: 0, pts_us: mono_us() as i64, keyframe: key, headers: false };
        let _ = self.1.send(EncoderEvent::Output(output));
    }
}

impl Encoder for FakeEncoder {
    fn take(&mut self, output: &Output, out: &mut Vec<u8>) -> anyhow::Result<()> {
        out.extend(if output.keyframe { keyframe(0, 2_000) } else { vec![0, 0, 0, 1, 0x41, 5] });
        Ok(())
    }

    fn request_key(&mut self) -> anyhow::Result<()> {
        self.0.keys.fetch_add(1, Ordering::Relaxed);
        self.emit(true);
        Ok(())
    }

    fn set_bitrate(&mut self, bps: u32) -> anyhow::Result<()> {
        *self.0.bitrate.lock() = Some(bps);
        Ok(())
    }
}

fn config(kind: DeviceKind, name: &str) -> EndpointConfig {
    EndpointConfig {
        kind,
        seed: Identity::generate_seed(),
        name: name.into(),
        app_version: "0.1.0".into(),
        peers: Vec::new(),
        port: 0,
        cloud_url: None,
        upnp: false,
        lan_only: false,
        loopback_only: true,
    }
}

struct Pc {
    endpoint: Endpoint,
    id: DeviceId,
    port: u16,
    events: Receiver<Event>,
}

struct Phone {
    host: Host<Fake>,
    id: DeviceId,
    world: Arc<World>,
    calls: Receiver<Upcall>,
}

impl Pc {
    fn new() -> Self {
        let config = config(DeviceKind::Pc, "PC de la sala");
        let id = Identity::from_seed(&config.seed).id();
        let (sender, events) = unbounded();
        let endpoint = Endpoint::start(config, move |event| drop(sender.send(event))).unwrap();
        let port = wait(&events, "el puerto", |e| match e {
            Event::Listening { port } => Some(port),
            _ => None,
        });
        Self { endpoint, id, port, events }
    }

    fn wait<T>(&self, what: &str, pick: impl FnMut(Event) -> Option<T>) -> T {
        wait(&self.events, what, pick)
    }

    /// Abre la pantalla de unir y devuelve el código que enseña.
    fn invite(&self, cable: bool) -> String {
        // El que saliera tras una petición fallida deja de valer.
        self.drain();
        self.endpoint.send(Command::BeginPairing { cable });
        self.wait("la invitación", |e| match e {
            Event::Invite { text, .. } => Some(text),
            _ => None,
        })
    }

    /// Lo que se contesta al aviso de Windows.
    fn decide(&self, yes: bool) {
        let token = self.wait("la pregunta de Windows", |e| match e {
            Event::PairingApproval { token, .. } => Some(token),
            _ => None,
        });
        self.endpoint.send(Command::ApprovePairing { token, yes });
    }

    /// Devuelve lo que la app sabe del PC al terminar.
    fn pair(&self, phone: &Phone) -> (PeerJson, serde_json::Value) {
        phone.host.command(CommandJson::AcceptInvite { text: self.invite(false), cable: false });
        self.decide(true);
        let (peer, record, by_cable) = phone.joined();
        assert!(!by_cable);
        (peer, record)
    }

    fn drain(&self) {
        self.events.try_iter().for_each(drop);
    }

    fn video(&self, peer: DeviceId, frame_id: u32, keyframe: bool, data: Vec<u8>) {
        let packet = VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe,
            recovery: false,
            capture_us: mono_us(),
            encoded_us: mono_us(),
            data,
        };
        self.endpoint.send(Command::Video { peer, stream: StreamKind::PcScreen, packet });
    }
}

impl Phone {
    fn new(world: World) -> Self {
        Self::start(world, config(DeviceKind::Phone, "moto g(60)"))
    }

    fn start(world: World, config: EndpointConfig) -> Self {
        let id = Identity::from_seed(&config.seed).id();
        let upcalls = Upcalls::default();
        let (sender, calls) = unbounded();
        let listener = upcalls.clone();
        std::thread::spawn(move || {
            while let Some(call) = listener.next() {
                let _ = sender.send(call);
            }
        });
        let fake = Fake(Arc::new(world));
        let world = fake.0.clone();
        Self { host: Host::start(fake, config, upcalls).unwrap(), id, world, calls }
    }

    fn wait<T>(&self, what: &str, mut pick: impl FnMut(EventJson) -> Option<T>) -> T {
        wait(&self.calls, what, |call| match call {
            Upcall::Event(event) => pick(event),
            _ => None,
        })
    }

    /// El PC con el que se acaba de unir, y si fue por cable.
    fn joined(&self) -> (PeerJson, serde_json::Value, bool) {
        self.wait("el PC emparejado", |e| match e {
            EventJson::PeerUpdated { peer, record, newly_paired: true, by_cable } => {
                Some((peer, record, by_cable))
            }
            _ => None,
        })
    }

    /// Las cifras que enseña y los intentos que quedan.
    fn digits(&self) -> (String, u8) {
        self.wait("las cifras", |e| match e {
            EventJson::JoinDigits { digits, left } => Some((digits, left)),
            _ => None,
        })
    }

    fn failure(&self) -> PairingError {
        self.wait("el motivo", |e| match e {
            EventJson::PairingFailed { reason } => Some(reason),
            _ => None,
        })
    }
}

fn wait<E, T>(events: &Receiver<E>, what: &str, mut pick: impl FnMut(E) -> Option<T>) -> T {
    let end = Instant::now() + PATIENCE;
    while let Ok(event) = events.recv_deadline(end) {
        if let Some(found) = pick(event) {
            return found;
        }
    }
    panic!("no llegó a tiempo: {what}");
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "no pasó a tiempo: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Un celular y un PC ya emparejados y conectados.
fn connected(world: World, want: SessionWant) -> (Pc, Phone) {
    let (pc, phone) = (Pc::new(), Phone::new(world));
    let (peer, record) = pc.pair(&phone);
    assert_eq!((peer.id, peer.kind, peer.name.as_str()), (pc.id, DeviceKind::Pc, "PC de la sala"));
    // Lo que la app guarda sirve para volver a empezar.
    let restored: PeerRecord = serde_json::from_value(record).unwrap();
    assert_eq!(restored.id, pc.id);

    phone.host.set_active_peer(Some(pc.id));
    let view = want.view_pc.then(|| ViewRequest::new(StreamKind::PcScreen));
    phone.host.command(CommandJson::Connect { peer: pc.id, want, view });
    phone.wait("la conexión", |e| matches!(e, EventJson::Connected { .. }).then_some(()));
    pc.wait("la conexión en el PC", |e| matches!(e, Event::Connected { .. }).then_some(()));
    (pc, phone)
}

const VIEW_PC: SessionWant = SessionWant { view_pc: true, view_phone: false };
const VIEW_PHONE: SessionWant = SessionWant { view_pc: false, view_phone: true };

#[test]
fn de_cerca_se_ensena_un_numero_hasta_que_se_escribe_bien() {
    let (pc, phone) = (Pc::new(), Phone::new(World::default()));
    pc.invite(false);
    phone.host.command(CommandJson::JoinNear { addr: ([127, 0, 0, 1], pc.port).into() });
    let (digits, left) = phone.digits();
    assert_eq!((digits.len(), left), (6, 3));
    let asked = |e| match e {
        Event::PairingAsk { name, left } => Some((name, left)),
        _ => None,
    };
    assert_eq!(pc.wait("que el PC pida el número", asked), ("moto g(60)".into(), 3));
    let mistaken = if digits == "111111" { "222222" } else { "111111" };
    pc.endpoint.send(Command::PairingNumber { digits: mistaken.into() });
    assert_eq!(phone.digits(), (digits.clone(), 2), "las mismas cifras y un intento menos");
    // Hasta que lo pide otra vez, el PC no atiende ningún número.
    assert_eq!(pc.wait("que lo vuelva a pedir", asked), ("moto g(60)".into(), 2));
    pc.endpoint.send(Command::PairingNumber { digits });
    phone.wait("que falte aceptar", |e| matches!(e, EventJson::JoinConfirm).then_some(()));
    pc.decide(true);
    let (peer, _, by_cable) = phone.joined();
    assert_eq!((peer.id, by_cable), (pc.id, false));
}

/// De esto depende que ese PC pueda manejar este celular sin preguntar.
#[test]
fn solo_viene_del_cable_el_pc_que_dio_la_invitacion() {
    let phone = Phone::new(World::default());
    let by_cable = Pc::new();
    let text = by_cable.invite(true);
    // Leída con la cámara es una trampa.
    phone.host.command(CommandJson::AcceptInvite { text: text.clone(), cable: false });
    assert_eq!(phone.failure(), PairingError::NotAnInvite);
    phone.host.command(CommandJson::AcceptInvite { text: text.clone(), cable: true });
    by_cable.decide(true);
    assert!(phone.joined().2);

    // La del cable no sirve para lo que venga después, ni con el mismo PC.
    phone.host.command(CommandJson::AcceptInvite { text: text.clone(), cable: true });
    phone.host.command(CommandJson::AcceptInvite { text: by_cable.invite(false), cable: false });
    let (peer, _, cable) = phone.joined();
    assert_eq!((peer.id, cable), (by_cable.id, false), "ya estaba unido: Windows no pregunta");

    phone.host.command(CommandJson::AcceptInvite { text: text.clone(), cable: true });
    by_cable.invite(false);
    phone.host.command(CommandJson::JoinNear { addr: ([127, 0, 0, 1], by_cable.port).into() });
    by_cable.wait("que pida el número", |e| matches!(e, Event::PairingAsk { .. }).then_some(()));
    by_cable.endpoint.send(Command::PairingNumber { digits: phone.digits().0 });
    assert!(!phone.joined().2, "se unió con las cifras");

    // Otro que se unía con su código termina justo cuando llega la invitación por el cable.
    let other = Pc::new();
    phone.host.command(CommandJson::AcceptInvite { text: other.invite(false), cable: false });
    phone.wait("que falte aceptar", |e| matches!(e, EventJson::JoinConfirm).then_some(()));
    *phone.host.cable.lock() = Some(PairInvite::from_text(&text).unwrap());
    other.decide(true);
    let (peer, _, cable) = phone.joined();
    assert_eq!((peer.id, cable), (other.id, false));
    assert!(phone.host.cable.lock().is_some(), "la del cable sigue esperando al suyo");
}

#[test]
fn si_no_se_acepta_en_windows_o_se_cancela_no_queda_nada() {
    let (pc, phone) = (Pc::new(), Phone::new(World::default()));
    phone.host.command(CommandJson::AcceptInvite { text: pc.invite(false), cable: false });
    pc.decide(false);
    assert_eq!(phone.failure(), PairingError::Declined);
    phone.host.command(CommandJson::AcceptInvite { text: "SLIPCAST3:abc".into(), cable: false });
    assert_eq!(phone.failure(), PairingError::Outdated);

    phone.host.command(CommandJson::AcceptInvite { text: pc.invite(false), cable: false });
    phone.wait("que falte aceptar", |e| matches!(e, EventJson::JoinConfirm).then_some(()));
    phone.host.command(CommandJson::CancelJoin);
    phone.host.command(CommandJson::Seek { on: true });
    // Lo siguiente que se cuenta ya es de la búsqueda.
    let next = phone.wait("la búsqueda", Some);
    assert_eq!(next, EventJson::Near { pcs: Vec::<NearPc>::new() });
    phone.host.command(CommandJson::Seek { on: false });
}

#[test]
fn ve_y_maneja_un_pc() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    let host = &phone.host;
    host.set_video_surface(Some(1));
    let info = StreamInfo {
        stream: StreamKind::PcScreen,
        codec: Codec::H264,
        width: 1920,
        height: 1080,
        fps: 60,
        source_width: 1920,
        source_height: 1080,
        monitor: 0,
    };
    let send = |msg| pc.endpoint.send(Command::Ctl { peer: phone.id, msg });
    send(CtlMsg::StreamInfo(info));
    send(CtlMsg::CursorShape(CursorShape {
        id: 9,
        width: 2,
        height: 1,
        hot_x: 0,
        hot_y: 0,
        rgba: vec![7; 8],
    }));
    // Un cursor que no cuadra rompería la app.
    send(CtlMsg::CursorShape(CursorShape {
        id: 10,
        width: 9,
        height: 9,
        hot_x: 0,
        hot_y: 0,
        rgba: vec![7; 8],
    }));
    send(CtlMsg::Desktop(DesktopState { secure: true, ..Default::default() }));
    pc.video(phone.id, 1, true, keyframe(0, 30_000));
    let seen = phone.wait("los datos de la imagen", |e| match e {
        EventJson::StreamInfo { info, .. } => Some(info),
        _ => None,
    });
    assert_eq!(seen, info);
    let mut frame_id = 1;
    until("la imagen", || {
        frame_id += 1;
        pc.video(phone.id, frame_id, false, vec![0, 0, 0, 1, 0x41, 9]);
        std::thread::sleep(Duration::from_millis(10));
        phone.world.shown.load(Ordering::Relaxed) >= 20
    });

    // Lo que hace el usuario llega en orden, y su cursor sabe hasta dónde llegó el PC.
    host.pointer(100, 200);
    host.pointer(-5, 70_000);
    host.button(0, true, 32_768, 1);
    host.wheel(0, -120);
    host.key(0xE053, true);
    host.key(-1, true);
    host.text("ñandú 🙂".into());
    let mut events = Vec::new();
    let mut last_pointer = None;
    pc.wait("la entrada", |event| {
        match event {
            Event::Input { events: more, .. } => events.extend(more),
            Event::Pointer { pointer, .. } => last_pointer = Some(pointer),
            _ => {}
        }
        (events.len() == 4 && last_pointer.is_some_and(|p| p.seq == 2)).then_some(())
    });
    assert_eq!(last_pointer.unwrap().pos, Point { x: 0, y: u16::MAX });
    assert_eq!(
        events,
        [
            InputEvent::Button { button: MouseButton::Left, down: true, pos: Point { x: 32_768, y: 1 } },
            InputEvent::Wheel { dx: 0, dy: -120 },
            InputEvent::Key { code: KeyCode(0xE053), down: true },
            InputEvent::Text("ñandú 🙂".into()),
        ]
    );
    let cursor = CursorPos { seq: 1, pos: Point { x: 3, y: 4 }, visible: true, shape: 9, echo: 2 };
    pc.endpoint.send(Command::Cursor { peer: phone.id, cursor });
    let (mut first_frame, mut shapes, mut stats, mut desktop) = (0, Vec::new(), None, false);
    let mut seen_cursor = None;
    wait(&phone.calls, "todo lo demás", |call| {
        match call {
            Upcall::Shape(shape) => shapes.push(shape.id),
            Upcall::Cursor(cursor) => seen_cursor = Some(cursor),
            Upcall::Event(EventJson::FirstFrame { peer }) => first_frame += (peer == pc.id) as u32,
            Upcall::Event(EventJson::Stats { stats: seen, .. }) if seen.fps > 0.0 => stats = Some(seen),
            Upcall::Event(EventJson::Desktop { state, .. }) => desktop = state.secure,
            _ => {}
        }
        (stats.is_some() && desktop && seen_cursor.is_some() && first_frame > 0).then_some(())
    });
    assert_eq!((first_frame, shapes), (1, vec![9]));
    assert_eq!(seen_cursor, Some(Cursor { x: 3, y: 4, visible: true, shape: 9, echo: 2 }));
    let stats = stats.unwrap();
    assert!(stats.total_us > 0 && stats.total_us < 200_000, "{stats:?}");
    let reported = |e| match e {
        Event::Report { report, .. } => (report.frames_shown > 0).then_some(()),
        _ => None,
    };
    pc.drain();
    pc.video(phone.id, frame_id + 1, false, vec![0, 0, 0, 1, 0x41, 9]);
    pc.wait("el informe de lo que se ve", reported);

    // Al volver a entrar, la cuenta de posiciones empieza de nuevo.
    host.set_active_peer(None);
    host.pointer(1, 1);
    host.set_active_peer(Some(pc.id));
    host.pointer(2, 2);
    pc.endpoint.send(Command::Cursor { peer: phone.id, cursor: CursorPos { echo: 3, ..cursor } });
    let echo = wait(&phone.calls, "el cursor", |call| match call {
        Upcall::Cursor(cursor) => Some(cursor.echo),
        _ => None,
    });
    assert_eq!(echo, 1);
}

/// Otro celular se quedó con el PC y aquí se vuelve a pedir: ni la conexión ni la superficie
/// cambian, pero la app espera que se le avise de que ya hay imagen.
#[test]
fn volver_a_pedir_la_imagen_vuelve_a_avisar_cuando_llega() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    phone.host.set_video_surface(Some(1));
    pc.video(phone.id, 1, true, keyframe(0, 5_000));
    let first = |e| matches!(e, EventJson::FirstFrame { .. }).then_some(());
    phone.wait("la imagen", first);
    let view = Some(ViewRequest::new(StreamKind::PcScreen));
    phone.host.command(CommandJson::Connect { peer: pc.id, want: VIEW_PC, view });
    pc.wait("la petición", |e| matches!(e, Event::Ctl { msg: CtlMsg::StartView(_), .. }).then_some(()));
    pc.video(phone.id, 2, true, keyframe(0, 5_000));
    phone.wait("la imagen, otra vez", first);
}

/// El PC avisa de que no hay imagen y sigue intentándolo. La app ya está contando por qué no la hay: si vuelve
/// sola, tiene que enterarse, y solo si es nueva.
#[test]
fn si_la_imagen_vuelve_despues_del_aviso_se_vuelve_a_contar() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    phone.host.set_video_surface(Some(1));
    pc.video(phone.id, 1, true, keyframe(0, 5_000));
    phone.wait("la imagen", |e| matches!(e, EventJson::FirstFrame { .. }).then_some(()));

    let tell = |msg| pc.endpoint.send(Command::Ctl { peer: phone.id, msg });
    tell(CtlMsg::NoPicture { why: NoPicture::Broken });
    tell(CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::Failed });
    let mut told = Vec::new();
    phone.wait("el aviso", |event| {
        let last = matches!(event, EventJson::StreamEnded { .. });
        told.push(event);
        last.then_some(())
    });
    let why = told.iter().rev().nth(1);
    assert_eq!(why, Some(&EventJson::NoPicture { peer: pc.id, why: NoPicture::Broken }), "primero el motivo");
    until("que suelte el decodificador", || phone.world.in_use.lock().is_empty());

    // Algo que venía de camino no es una imagen nueva.
    pc.drain();
    pc.video(phone.id, 2, false, vec![0, 0, 0, 1, 0x41, 9]);
    pc.wait("la petición de una clave", |e| {
        matches!(e, Event::KeyframeNeeded { stream: StreamKind::PcScreen, .. }).then_some(())
    });
    assert!(phone.world.in_use.lock().is_empty());
    pc.video(phone.id, 3, true, keyframe(0, 5_000));
    phone.wait("la imagen, otra vez", |e| matches!(e, EventJson::FirstFrame { .. }).then_some(()));
}

#[test]
fn si_falta_la_primera_imagen_se_pide_otra() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    pc.video(phone.id, 1, true, keyframe(0, 5_000));
    pc.video(phone.id, 2, false, vec![0, 0, 0, 1, 0x41, 9]);
    std::thread::sleep(Duration::from_millis(200));
    // La app llega tarde con su superficie: la clave ya pasó.
    phone.host.set_video_surface(Some(1));
    pc.wait("la petición de una clave", |e| {
        matches!(e, Event::KeyframeNeeded { stream: StreamKind::PcScreen, .. }).then_some(())
    });
    pc.video(phone.id, 3, true, keyframe(0, 5_000));
    phone.wait("la imagen", |e| matches!(e, EventJson::FirstFrame { .. }).then_some(()));
}

#[test]
fn quitar_la_superficie_espera_a_que_nadie_la_use() {
    let world = World { slow_close: Duration::from_millis(150), ..World::default() };
    let (pc, phone) = connected(world, VIEW_PC);
    phone.host.set_video_surface(Some(5));
    pc.video(phone.id, 1, true, keyframe(0, 5_000));
    until("el decodificador", || phone.world.in_use.lock().contains(&5));
    phone.host.set_video_surface(None);
    assert!(phone.world.in_use.lock().is_empty(), "aún la estaba usando");
    let start = Instant::now();
    phone.host.set_video_surface(None);
    phone.host.set_video_surface(Some(6));
    assert!(start.elapsed() < Duration::from_millis(50), "no había nada que esperar");
}

#[test]
fn la_pantalla_del_celular_llega_al_pc() {
    let (pc, phone) = connected(World::default(), VIEW_PHONE);
    let size = (1081, 2460, 60, 93);
    let surface = phone.host.start_capture(pc.id, size, Codec::H264);
    assert_eq!(surface, Some(77));
    let (mut info, mut frame) = (None, None);
    pc.wait("la pantalla", |event| {
        match event {
            Event::Ctl { msg: CtlMsg::StreamInfo(seen), .. } => info = Some(seen),
            Event::Video { stream: StreamKind::PhoneScreen, packet, .. } => frame = Some(packet),
            _ => {}
        }
        (info.is_some() && frame.is_some()).then_some(())
    });
    let info = info.unwrap();
    assert_eq!((info.width, info.height, info.fps), (1080, 2460, 60), "siempre pares");
    assert_eq!(info.stream, StreamKind::PhoneScreen);
    assert!(frame.unwrap().keyframe);

    // El visor del PC empieza de nuevo.
    let keys = phone.world.keys.load(Ordering::Relaxed);
    pc.endpoint.send(Command::RequestKeyframe { peer: phone.id, stream: StreamKind::PhoneScreen });
    until("la clave pedida", || phone.world.keys.load(Ordering::Relaxed) > keys);
    pc.wait("otra clave", |e| matches!(e, Event::Video { packet, .. } if packet.keyframe).then_some(()));

    // Si vuelve a pedir la pantalla, se le presenta otra vez.
    let view = ViewRequest::new(StreamKind::PhoneScreen);
    pc.endpoint.send(Command::Ctl { peer: phone.id, msg: CtlMsg::StartView(view) });
    pc.wait("otra presentación", |e| {
        matches!(e, Event::Ctl { msg: CtlMsg::StreamInfo(_), .. }).then_some(())
    });
    phone.wait("el aviso a la app", |e| matches!(e, EventJson::StartView { .. }).then_some(()));

    // Tras un corte la captura sigue: el PC recibe todo sin que la app haga nada.
    phone.host.command(CommandJson::Disconnect { peer: pc.id });
    pc.wait("el corte", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    phone.host.command(CommandJson::Connect { peer: pc.id, want: VIEW_PHONE, view: None });
    let (mut presented, mut key) = (false, false);
    pc.wait("la pantalla otra vez", |event| {
        presented |= matches!(event, Event::Ctl { msg: CtlMsg::StreamInfo(_), .. });
        key |= matches!(&event, Event::Video { packet, .. } if packet.keyframe);
        (presented && key).then_some(())
    });
    phone.host.stop_capture();
    let refused = Phone::new(World { refuse_encoder: true, ..World::default() });
    assert_eq!(refused.host.start_capture(pc.id, size, Codec::H264), None);
    assert_eq!(phone.host.start_capture(pc.id, (0, -4, 60, 60), Codec::H264), None);
}

/// Con dos PC conectados, solo maneja el celular el que lo está viendo.
#[test]
fn solo_maneja_quien_mira() {
    let (pc, phone) = connected(World::default(), VIEW_PHONE);
    let size = (720, 1640, 60, 120);
    let touch = |x| {
        let events = vec![InputEvent::Text(format!("{x}"))];
        pc.endpoint.send(Command::Input { peer: phone.id, events });
        let touches = vec![TouchPoint { id: 0, pos: Point { x, y: 0 } }];
        pc.endpoint.send(Command::TouchMove { peer: phone.id, touches });
    };
    let received = |time| {
        let end = Instant::now() + time;
        let calls = std::iter::from_fn(|| phone.calls.recv_deadline(end).ok());
        calls.filter(|call| matches!(call, Upcall::Input(_) | Upcall::TouchMove(_))).count()
    };
    touch(1);
    assert_eq!(received(Duration::from_millis(200)), 0, "nadie mira");
    phone.host.start_capture(DeviceId([9; 16]), size, Codec::H264).unwrap();
    touch(2);
    assert_eq!(received(Duration::from_millis(200)), 0, "mira otro");
    phone.host.start_capture(pc.id, size, Codec::H264).unwrap();
    touch(3);
    assert_eq!(received(Duration::from_millis(400)), 2);
    // Un intento fallido de cambiar de tamaño no le quita el mando a mitad de un gesto.
    assert_eq!(phone.host.start_capture(pc.id, (0, 0, 60, 60), Codec::H264), None);
    touch(4);
    assert_eq!(received(Duration::from_millis(400)), 2);
    phone.host.stop_capture();
    touch(5);
    assert_eq!(received(Duration::from_millis(200)), 0, "ya no mira");
}

#[test]
fn la_tasa_sigue_a_la_red_sin_pasarse_de_lo_util() {
    let spec = CaptureSpec::new((1080, 2460, 60, 60), Codec::H264, None).unwrap();
    assert_eq!(spec.bitrate_bps, START_BPS);
    assert_eq!(spec.limit(50_000_000), 15_940_800);
    assert_eq!(spec.limit(10), MIN_BPS);
    assert_eq!(
        CaptureSpec::new((8000, 8000, 999, 0), Codec::Hevc, Some(u32::MAX)).unwrap().limit(u32::MAX),
        20_000_000
    );

    let phone = Phone::new(World::default());
    let pc = DeviceId([9; 16]);
    phone.host.captures.set_target(pc, 3_000_000);
    phone.host.start_capture(pc, (720, 1640, 60, 120), Codec::H264).unwrap();
    assert_eq!(*phone.world.bitrate.lock(), Some(3_000_000), "empieza ya con lo que admite la red");
    phone.host.captures.set_target(DeviceId([8; 16]), 1_000_000);
    phone.host.captures.set_target(pc, 5_000_000);
    until("la tasa nueva", || *phone.world.bitrate.lock() == Some(5_000_000));
}

#[test]
fn un_archivo_del_pc_se_guarda_y_se_confirma() {
    #[derive(Clone, Default)]
    struct Disk(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Disk {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let (pc, phone) = connected(World::default(), VIEW_PHONE);
    let content: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    let send = |msg| pc.endpoint.send(Command::Bulk { peer: phone.id, msg });
    send(BulkMsg::Offer { id: 4, name: "../foto año.jpg".into(), size: content.len() as u64 });
    let name = phone.wait("la oferta", |e| match e {
        EventJson::FileOffer { id: 4, name, .. } => Some(name),
        _ => None,
    });
    assert_eq!(name, "foto año.jpg");
    let disk = Disk::default();
    phone.host.accept_file(pc.id, 4, Box::new(disk.clone()));
    let bulk = |e| match e {
        Event::Bulk { msg, .. } => Some(msg),
        _ => None,
    };
    assert_eq!(pc.wait("el permiso", bulk), BulkMsg::Accept { id: 4 });
    for (i, data) in content.chunks(30_000).enumerate() {
        send(BulkMsg::Chunk { id: 4, offset: i as u64 * 30_000, data: data.to_vec() });
    }
    send(BulkMsg::Done { id: 4 });
    pc.wait("la confirmación de todo", |e| {
        (bulk(e)? == BulkMsg::Progress { id: 4, received: content.len() as u64 }).then_some(())
    });
    assert!(phone.wait("el final", |e| match e {
        EventJson::FileEnded { id: 4, ok, .. } => Some(ok),
        _ => None,
    }));
    assert_eq!(*disk.0.lock(), content);

    // Lo que esté a medias al desconectar ya no va a llegar, y antes se sabe por qué.
    send(BulkMsg::Offer { id: 5, name: "b".into(), size: 10 });
    phone.wait("otra oferta", |e| matches!(e, EventJson::FileOffer { id: 5, .. }).then_some(()));
    phone.host.command(CommandJson::Disconnect { peer: pc.id });
    let first = phone.wait("el motivo", |e| match e {
        EventJson::Disconnected { reason, .. } => Some(Some(reason)),
        EventJson::FileEnded { .. } => Some(None),
        _ => None,
    });
    assert_eq!(first, Some(DisconnectReason::Local));
    assert!(!phone.wait("el final sin archivo", |e| match e {
        EventJson::FileEnded { id: 5, ok, .. } => Some(ok),
        _ => None,
    }));
}

/// Lo que envía este celular y lo que envía el PC van por el mismo canal, a la vez y con sus propios números.
#[test]
fn lo_que_se_comparte_llega_al_pc_entero_y_no_estorba_a_lo_que_llega() {
    let (pc, phone) = connected(World::default(), SessionWant::default());
    let send = |msg| pc.endpoint.send(Command::Bulk { peer: phone.id, msg });
    let bulk = |e| match e {
        Event::Bulk { msg, .. } => Some(msg),
        _ => None,
    };
    let content: Arc<Vec<u8>> = Arc::new((0..3_000_000u32).map(|i| (i * 7 % 253) as u8).collect());
    let share = |id| {
        let content = content.clone();
        let size = content.len() as u64;
        let source: mirror_core::sending::Source = Box::new(move |data, offset| {
            data.copy_from_slice(&content[offset as usize..][..data.len()]);
            Ok(())
        });
        phone.host.send_file(pc.id, id, Outgoing { name: "video ñ.mp4".into(), size, source });
    };
    // Guarda y confirma lo que llega, hasta tener tantos bytes.
    let receive = |id: u32, until: usize| {
        let mut received = Vec::new();
        while received.len() < until {
            let msg = pc.wait("otro trozo", bulk);
            let BulkMsg::Chunk { id: offer, offset, data } = msg else { panic!("{msg:?}") };
            assert_eq!((offer, offset), (id, received.len() as u64));
            received.extend(data);
            send(BulkMsg::Progress { id, received: received.len() as u64 });
        }
        received
    };
    let ended = |wanted: u32| {
        phone.wait("el final", |e| match e {
            EventJson::SendEnded { id, how, .. } if id == wanted => Some(how),
            _ => None,
        })
    };

    share(1);
    let first = pc.wait("la oferta", bulk);
    let BulkMsg::Offer { id, name, size } = first else { panic!("{first:?}") };
    assert_eq!((&name[..], size), ("video ñ.mp4", 3_000_000));
    // Uno del PC con el mismo número, sin contar el bit que los distingue.
    let theirs = id & !PHONE_TRANSFER;
    send(BulkMsg::Offer { id: theirs, name: "del PC".into(), size: 3 });
    phone.wait("lo del PC", |e| matches!(e, EventJson::FileOffer { .. }).then_some(()));
    send(BulkMsg::Accept { id });
    assert_eq!(receive(id, 3_000_000), *content);
    assert_eq!(pc.wait("que era todo", bulk), BulkMsg::Done { id });
    assert_eq!(ended(1), SendEnd::Sent);
    phone.host.command(CommandJson::RefuseFile { peer: pc.id, id: theirs });
    assert_eq!(pc.wait("lo del PC seguía ahí", bulk), BulkMsg::Refuse { id: theirs });

    // Un texto, y lo que dice un PC donde no hay nadie.
    let text = "¿Vienes? 🙂".to_owned();
    phone.host.command(CommandJson::SendText { peer: pc.id, id: 2, text: text.clone() });
    let shared = pc.wait("el texto", bulk);
    let BulkMsg::Text { id, text: received } = shared else { panic!("{shared:?}") };
    assert_eq!(received, text);
    send(BulkMsg::Declined { id, why: Declined::NobodyThere });
    assert_eq!(ended(2), SendEnd::NobodyThere);

    // Se cancela a mitad: el PC se entera.
    share(3);
    let BulkMsg::Offer { id, .. } = pc.wait("otra oferta", bulk) else { panic!("no es una oferta") };
    send(BulkMsg::Accept { id });
    receive(id, 200_000);
    phone.host.command(CommandJson::CancelSend { id: 3 });
    assert_eq!(ended(3), SendEnd::Cancelled);
    pc.wait("la cancelación", |e| (bulk(e)? == BulkMsg::Cancel { id }).then_some(()));

    // Y si termina la conexión, antes se sabe por qué. Sin ella, lo siguiente ni se intenta.
    share(4);
    pc.wait("la última oferta", |e| matches!(bulk(e)?, BulkMsg::Offer { .. }).then_some(()));
    phone.host.command(CommandJson::Disconnect { peer: pc.id });
    let first = phone.wait("el motivo", |e| match e {
        EventJson::Disconnected { reason, .. } => Some(Some(reason)),
        EventJson::SendEnded { .. } => Some(None),
        _ => None,
    });
    assert_eq!(first, Some(DisconnectReason::Local));
    assert_eq!(ended(4), SendEnd::Gone);
    share(5);
    assert_eq!(ended(5), SendEnd::Gone);
}

/// Desde pedirla hasta tener que instalarla: el resto es de la app.
#[test]
fn la_app_del_pc_llega_solo_si_se_pidio() {
    let (pc, phone) = connected(World::default(), SessionWant::default());
    let send = |msg| pc.endpoint.send(Command::Bulk { peer: phone.id, msg });
    let bulk = |e| match e {
        Event::Bulk { msg, .. } => Some(msg),
        _ => None,
    };
    let offer = |id| BulkMsg::OfferApp { id, version: "0.5.0".into(), size: 4 };
    send(offer(1));
    assert_eq!(pc.wait("la negativa", bulk), BulkMsg::Refuse { id: 1 });

    phone.host.command(CommandJson::WantApp { peer: pc.id });
    assert_eq!(pc.wait("la petición", bulk), BulkMsg::WantApp);
    send(offer(2));
    let next = |event: EventJson| matches!(event, EventJson::AppOffer { .. }).then_some(event);
    let offered = EventJson::AppOffer { peer: pc.id, id: 2, version: "0.5.0".into(), size: 4 };
    assert_eq!(phone.wait("la oferta", next), offered);
    phone.host.accept_file(pc.id, 2, Box::new(std::io::sink()));
    assert_eq!(pc.wait("el permiso", bulk), BulkMsg::Accept { id: 2 });
    send(BulkMsg::Chunk { id: 2, offset: 0, data: vec![1, 2, 3, 4] });
    send(BulkMsg::Done { id: 2 });
    assert!(phone.wait("el final", |e| match e {
        EventJson::FileEnded { id: 2, ok, .. } => Some(ok),
        _ => None,
    }));
}

#[test]
fn el_sonido_enciende_el_altavoz_solo_si_se_quiere() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    phone.host.set_audio_enabled(false);
    let packet = |seq| AudioPacket { seq, capture_us: mono_us(), data: vec![0xFC, 0xFF, 0xFE] };
    pc.endpoint.send(Command::Audio { peer: phone.id, packet: packet(0) });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(phone.world.speakers.load(Ordering::Relaxed), 0);
    phone.host.set_audio_enabled(true);
    pc.endpoint.send(Command::Audio { peer: phone.id, packet: packet(1) });
    until("el altavoz", || phone.world.speakers.load(Ordering::Relaxed) == 1);
}

/// Lo que suena en el celular, solo si el PC lo quiere y mientras lo mira.
#[test]
fn el_sonido_del_celular_llega_al_pc_que_lo_mira() {
    let (pc, phone) = connected(World::default(), VIEW_PHONE);
    let (host, size) = (&phone.host, (720, 1640, 60, 120));
    pc.endpoint.send(Command::Ctl { peer: phone.id, msg: CtlMsg::SetAudio { enabled: true } });
    phone.wait("que lo pida", |e| {
        matches!(e, EventJson::SetAudio { peer, enabled: true } if peer == pc.id).then_some(())
    });
    host.command(CommandJson::PhoneSound { peer: pc.id, state: PhoneSound::On });
    pc.wait("la respuesta", |e| {
        matches!(e, Event::Ctl { msg: CtlMsg::PhoneSound(PhoneSound::On), .. }).then_some(())
    });
    // Android entrega 10 ms cada vez.
    let play = |times: usize| {
        for _ in 0..times {
            host.sound((0..960).map(|i| (i as f32 * 0.05).sin() * 0.5));
            std::thread::sleep(Duration::from_millis(3));
        }
    };
    let heard = || {
        std::thread::sleep(Duration::from_millis(200));
        pc.events.try_iter().filter(|event| matches!(event, Event::Audio { .. })).count()
    };
    play(5);
    host.start_sound(pc.id).unwrap();
    play(5);
    assert_eq!(heard(), 0, "todavía no mira");
    host.start_capture(pc.id, size, Codec::H264).unwrap();
    play(10);
    assert_eq!(heard(), 10);
    host.stop_sound();
    play(5);
    assert_eq!(heard(), 1, "solo el final de lo que sonaba");

    host.start_sound(pc.id).unwrap();
    host.stop_capture();
    play(5);
    assert_eq!(heard(), 0, "ya no mira");
    host.start_capture(DeviceId([9; 16]), size, Codec::H264).unwrap();
    play(5);
    assert_eq!(heard(), 0, "mira otro");
}

#[test]
fn la_energia_tiene_respuesta_en_los_dos_sentidos() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    let power = CommandJson::Power { peer: pc.id, action: PowerAction::Suspend, force: false };
    phone.host.command(power);
    let request = pc.wait("la petición", |e| match e {
        Event::Signal { msg_id, body: SignalBody::Power { action: PowerAction::Suspend, .. }, .. } => {
            Some(msg_id)
        }
        _ => None,
    });
    let body = SignalBody::PowerAck { request, result: PowerResult::Scheduled };
    pc.endpoint.send(Command::Signal { peer: phone.id, body });
    phone.wait("la respuesta", |e| {
        matches!(e, EventJson::PowerResult { result: PowerResult::Scheduled, .. }).then_some(())
    });

    // Al revés no se puede, y el PC debe saberlo.
    let body = SignalBody::Power { action: PowerAction::Shutdown, force: true };
    pc.endpoint.send(Command::Signal { peer: phone.id, body });
    let result = pc.wait("la negativa", |e| match e {
        Event::Signal { body: SignalBody::PowerAck { result, .. }, .. } => Some(result),
        _ => None,
    });
    assert_eq!(result, PowerResult::Unsupported);

    // La despedida sale sin hacer esperar a la app.
    let start = Instant::now();
    let reason = mirror_proto::signal::FarewellReason::Shutdown;
    phone.host.command(CommandJson::Farewell { reason });
    assert!(start.elapsed() < Duration::from_millis(50));
    pc.wait("la despedida", |e| {
        matches!(e, Event::Signal { body: SignalBody::Farewell { .. }, .. }).then_some(())
    });
}

#[test]
fn cancelar_el_apagado_no_necesita_sesion() {
    let (pc, phone) = (Pc::new(), Phone::new(World::default()));
    pc.pair(&phone);
    phone.host.command(CommandJson::CancelPower { peer: pc.id });
    let request = pc.wait("la petición", |e| match e {
        Event::Signal { msg_id, body: SignalBody::CancelPower, .. } => Some(msg_id),
        _ => None,
    });
    let body = SignalBody::PowerAck { request, result: PowerResult::Cancelled };
    pc.endpoint.send(Command::Signal { peer: phone.id, body });
    phone.wait("la respuesta", |e| {
        matches!(e, EventJson::PowerResult { result: PowerResult::Cancelled, .. }).then_some(())
    });
    // Con sesión, también por ella: ahí da igual que un equipo tenga mal la hora.
    let (pc, phone) = connected(World::default(), VIEW_PC);
    phone.host.command(CommandJson::CancelPower { peer: pc.id });
    pc.wait("la orden por la sesión", |e| {
        matches!(e, Event::Ctl { msg: CtlMsg::CancelPower, .. }).then_some(())
    });
}

#[test]
fn una_notificacion_llega_al_pc_sin_sesion_y_recortada() {
    let (pc, phone) = (Pc::new(), Phone::new(World::default()));
    pc.pair(&phone);
    let key = u64::MAX.to_string();
    let (package, app, title) = ("com.ejemplo".into(), "Mensajes".into(), "Ana".into());
    let text = "ñ".repeat(5_000);
    phone.host.command(CommandJson::Alert { peer: pc.id, key: key.clone(), package, app, title, text });
    let alert = pc.wait("la notificación", |e| match e {
        Event::Signal { body: SignalBody::Alert(alert), .. } => Some(alert),
        _ => None,
    });
    assert_eq!((alert.key, &alert.app[..], &alert.title[..]), (u64::MAX, "Mensajes", "Ana"));
    assert!(alert.text.ends_with('…') && alert.text.len() <= Alert::MAX_TEXT, "{}", alert.text.len());
    let ended = |e| matches!(e, EventJson::AlertEnded { key, ok: true, .. } if key == u64::MAX.to_string());
    phone.wait("que se recibió", |e| ended(e).then_some(()));

    phone.host.command(CommandJson::AlertGone { peer: pc.id, key });
    pc.wait("la retirada", |e| {
        matches!(e, Event::Signal { body: SignalBody::AlertGone { key: u64::MAX }, .. }).then_some(())
    });
    phone.wait("que se recibió", |e| ended(e).then_some(()));
}

/// Los tres equipos de verdad: el televisor que se queda en casa atiende al celular con el PC ya
/// apagado.
#[test]
fn el_ayudante_atiende_al_celular_sin_el_pc() {
    let pc = Pc::new();
    let phone = Phone::new(World::default());
    let helper = Phone::start(World::default(), config(DeviceKind::Watcher, "Televisor"));
    pc.pair(&phone);
    pc.pair(&helper);
    let introduced = |e| match e {
        EventJson::PeerUpdated { peer, record, newly_paired: false, .. } if peer.via.is_some() => {
            Some((peer, record))
        }
        _ => None,
    };
    let (peer, record) = phone.wait("el ayudante", introduced);
    assert_eq!((peer.id, peer.kind, peer.via), (helper.id, DeviceKind::Watcher, Some(pc.id)));
    let saved: PeerRecord = serde_json::from_value(record).unwrap();
    assert_eq!((saved.id, saved.via), (helper.id, Some(pc.id)), "con esto se vuelve a empezar");
    assert_eq!(helper.wait("el celular", introduced).0.id, phone.id);

    let target = pc.id;
    drop(pc);
    let macs = vec![[1, 2, 3, 4, 5, 6]];
    phone.host.command(CommandJson::Wake { peer: helper.id, target, macs: macs.clone() });
    let request = helper.wait("la petición", |e| match e {
        EventJson::WakeRequest { peer, request, target: asked, macs: theirs } => {
            assert_eq!((peer, asked, theirs), (phone.id, target, macs.clone()));
            Some(request)
        }
        _ => None,
    });
    helper.host.command(CommandJson::WakeAck { peer: phone.id, request, sent: true });
    phone.wait("la respuesta", |e| {
        matches!(e, EventJson::WakeResult { peer, sent: true } if peer == helper.id).then_some(())
    });
}

/// El núcleo cuenta desde que conoce al PC; la pantalla de la sesión, desde que se abre.
#[test]
fn la_cuenta_de_posiciones_empieza_al_elegir_equipo() {
    let (a, b) = (DeviceId([1; 16]), DeviceId([2; 16]));
    let mut pointing = Pointing::default();
    assert!(pointing.accepts(a) && pointing.accepts(b), "sin elegir, vale cualquiera");
    assert!(pointing.activate(Some(a)));
    pointing.sent.insert(a, 40);
    assert_eq!(pointing.echo(30), 30);
    assert!(!pointing.activate(Some(a)), "repetirlo no reinicia la cuenta");
    assert_eq!(pointing.echo(30), 30);
    assert!(!pointing.accepts(b));
    pointing.activate(None);
    pointing.activate(Some(a));
    assert_eq!(pointing.echo(43), 3);
    assert_eq!(pointing.echo(39), 0, "un eco de antes de volver");
    pointing.forget(a);
    assert_eq!(pointing.echo(2), 2, "emparejado de nuevo, el núcleo empieza otra cuenta");
}

#[test]
fn todas_las_ordenes_del_contrato_llegan_a_algun_sitio() {
    let examples = include_str!("../../../../android/app/src/test/resources/contrato.json");
    let all: serde_json::Value = serde_json::from_str(examples).unwrap();
    for example in all["commands"].as_array().unwrap() {
        let command: CommandJson = serde_json::from_value(example.clone()).unwrap();
        // Las que atiende el propio anfitrión.
        let own = ["farewell", "refuse_file", "cancel_file", "send_text", "cancel_send"]
            .contains(&example["t"].as_str().unwrap());
        assert_eq!(to_core(command).is_none(), own, "{example}");
    }
    let bad = CommandJson::WakeAck { peer: DeviceId([1; 16]), request: "x".into(), sent: true };
    assert!(to_core(bad).is_none());
    assert!(to_core(CommandJson::AlertGone { peer: DeviceId([1; 16]), key: "x".into() }).is_none());
}

#[test]
fn un_registro_danado_no_deja_sin_los_demas() {
    let good = PeerRecord {
        id: DeviceId([3; 16]),
        kind: DeviceKind::Pc,
        name: "PC".into(),
        public_key: [1; 32],
        pair_key: [2; 32],
        paired_at_ms: 5,
        known_addrs: vec!["192.168.1.10:47820".parse().unwrap()],
        macs: vec![[1, 2, 3, 4, 5, 6]],
        cloud_url: None,
        cloud_pass: None,
        via: None,
    };
    let saved = serde_json::to_value(&good).unwrap();
    let config = Config {
        name: "moto g60".into(),
        app_version: "0.1.0".into(),
        kind: DeviceKind::Phone,
        port: 47821,
        lan_only: true,
    };
    let records = vec![serde_json::json!({"id": "nada"}), saved, serde_json::Value::Null];
    let config = endpoint_config(config, [0; 32], records);
    assert_eq!(config.peers.len(), 1);
    assert_eq!((config.peers[0].id, config.peers[0].pair_key), (good.id, good.pair_key));
    assert!(config.lan_only && !config.upnp);
}

#[test]
fn al_soltarlo_termina_todo_enseguida() {
    let (pc, phone) = connected(World::default(), VIEW_PC);
    phone.host.set_video_surface(Some(1));
    pc.video(phone.id, 1, true, keyframe(0, 5_000));
    phone.host.start_capture(pc.id, (720, 1280, 30, 60), Codec::H264).unwrap();
    until("el decodificador", || !phone.world.in_use.lock().is_empty());
    let Phone { host, world, calls, .. } = phone;
    let start = Instant::now();
    drop(host);
    assert!(start.elapsed() < Duration::from_millis(1_500), "{:?}", start.elapsed());
    assert!(world.in_use.lock().is_empty());
    // El hilo de avisos también terminó: su canal se cerró.
    while calls.recv_timeout(Duration::from_secs(1)).is_ok() {}
    assert_eq!(calls.try_recv().unwrap_err(), TryRecvError::Disconnected);
    pc.wait("el cierre", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
}
