//! Dos equipos completos en este mismo PC, con sockets de verdad en 127.0.0.1. Lo que
//! tarda mucho o necesita redes distintas se prueba con una red simulada en
//! `src/endpoint/tests.rs`.

use crossbeam_channel::{unbounded, Receiver};
use mirror_core::identity::Identity;
use mirror_core::proto::cloud::{CloudAuth, CloudDown, CloudUp, MemberPresence, AUTH_HEADER, PING, PONG};
use mirror_core::proto::ipc::VideoPacket;
use mirror_core::proto::pairing::PairInvite;
use mirror_core::proto::session::*;
use mirror_core::proto::signal::*;
use mirror_core::proto::{DeviceId, DeviceKind};
use mirror_core::*;
use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(10);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

struct Device {
    endpoint: Endpoint,
    events: Receiver<(Instant, Event)>,
    id: DeviceId,
    port: u16,
    config: EndpointConfig,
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

impl Device {
    fn start(config: EndpointConfig) -> Self {
        let (sender, events) = unbounded();
        let sink = move |event| drop(sender.send((Instant::now(), event)));
        let endpoint = Endpoint::start(config.clone(), sink).unwrap();
        let id = Identity::from_seed(&config.seed).id();
        let mut device = Self { endpoint, events, id, port: 0, config };
        let Ok((_, Event::Listening { port })) = device.events.recv_timeout(PATIENCE) else {
            panic!("lo primero debe ser el puerto");
        };
        device.port = port;
        device
    }

    fn send(&self, command: Command) {
        self.endpoint.send(command);
    }

    /// Espera el primer aviso que interese; los demás se pierden.
    fn wait<T>(&self, limit: Duration, what: &str, pick: impl Fn(&Event) -> Option<T>) -> (Instant, T) {
        let end = Instant::now() + limit;
        while let Ok((at, event)) = self.events.recv_deadline(end) {
            if let Some(found) = pick(&event) {
                return (at, found);
            }
        }
        panic!("no llegó a tiempo: {what}");
    }

    fn wait_connected(&self) -> PathInfo {
        let connected = |e: &Event| match e {
            Event::Connected { path, .. } => Some(*path),
            _ => None,
        };
        self.wait(PATIENCE, "la conexión", connected).1
    }

    fn drain(&self) -> Vec<(Instant, Event)> {
        self.events.try_iter().collect()
    }

    /// Lo que envía el otro equipo como entrada durante un tiempo.
    fn input_for(&self, time: Duration) -> Vec<InputEvent> {
        std::thread::sleep(time);
        let events = self.drain().into_iter().filter_map(|(_, event)| match event {
            Event::Input { events, .. } => Some(events),
            _ => None,
        });
        events.flatten().collect()
    }

    /// Vuelve a abrirse con los equipos que conocía.
    fn reopen(self, peers: Vec<PeerRecord>) -> Self {
        let config = EndpointConfig { peers, ..self.config.clone() };
        drop(self);
        Self::start(config)
    }
}

/// Abre la puerta del PC y devuelve el código que enseña.
fn open_door(pc: &Device, cable: bool) -> String {
    pc.send(Command::BeginPairing { cable });
    let invite = |e: &Event| match e {
        Event::Invite { text, .. } => Some(text.clone()),
        _ => None,
    };
    pc.wait(PATIENCE, "el código", invite).1
}

/// Acepta en Windows al celular que está llamando, y devuelve lo que cada uno sabe del otro: primero lo
/// que guarda el PC.
fn accept(pc: &Device, phone: &Device) -> (PeerRecord, PeerRecord) {
    let asked = |e: &Event| match e {
        Event::PairingApproval { token, .. } => Some(*token),
        _ => None,
    };
    let token = pc.wait(PATIENCE, "la pregunta de Windows", asked).1;
    pc.send(Command::ApprovePairing { token, yes: true });
    let paired = |e: &Event| match e {
        Event::PeerUpdated { peer, newly_paired: true } => Some(peer.clone()),
        _ => None,
    };
    let at_phone = phone.wait(PATIENCE, "el PC unido", paired).1;
    (pc.wait(PATIENCE, "el celular unido", paired).1, at_phone)
}

fn pair(pc: &Device, phone: &Device) -> (PeerRecord, PeerRecord) {
    let text = open_door(pc, false);
    phone.send(Command::AcceptInvite { text, cable: false });
    accept(pc, phone)
}

/// Lo que sabe el celular del PC cuando ya recibió su pase para la nube.
fn with_pass(phone: &Device) -> PeerRecord {
    let passed = |e: &Event| match e {
        Event::PeerUpdated { peer, .. } => peer.cloud_pass.is_some().then(|| peer.clone()),
        _ => None,
    };
    phone.wait(PATIENCE, "el pase", passed).1
}

fn duo() -> (Device, Device, PeerRecord) {
    let pc = Device::start(config(DeviceKind::Pc, "PC de la sala"));
    let phone = Device::start(config(DeviceKind::Phone, "moto g(60)"));
    let (_, at_phone) = pair(&pc, &phone);
    (pc, phone, at_phone)
}

fn watch(pc: &Device, phone: &Device) {
    let want = SessionWant { view_pc: true, view_phone: false };
    let view = Some(ViewRequest::new(StreamKind::PcScreen));
    phone.send(Command::Connect { peer: pc.id, want, view });
}

fn connected() -> (Device, Device) {
    let (pc, phone, _) = duo();
    watch(&pc, &phone);
    phone.wait_connected();
    pc.wait_connected();
    (pc, phone)
}

fn frame(frame_id: u32, len: usize) -> VideoPacket {
    let now = mirror_core::clock::mono_us();
    VideoPacket {
        frame_id,
        codec: Codec::H264,
        keyframe: true,
        recovery: false,
        capture_us: now,
        encoded_us: now,
        data: (0..len).map(|i| (i as u32).wrapping_mul(frame_id + 7) as u8).collect(),
    }
}

fn send_frame(pc: &Device, to: DeviceId, packet: VideoPacket) {
    pc.send(Command::Video { peer: to, stream: StreamKind::PcScreen, packet });
}

fn key(code: u16) -> InputEvent {
    InputEvent::Key { code: KeyCode(code), down: true }
}

fn after_release(codes: impl IntoIterator<Item = u16>) -> Vec<InputEvent> {
    [InputEvent::ReleaseAll].into_iter().chain(codes.into_iter().map(key)).collect()
}

fn press(pc: &Device, phone: &Device, codes: impl IntoIterator<Item = u16>) {
    for code in codes {
        phone.send(Command::Input { peer: pc.id, events: vec![key(code)] });
    }
}

fn percentile(values: &mut [Duration], p: usize) -> Duration {
    values.sort();
    values[(values.len() * p / 100).min(values.len() - 1)]
}

// ---------------------------------------------------------------- Pruebas

#[test]
fn empareja_conecta_y_transmite() {
    let (pc, phone, _) = duo();
    let asked = Instant::now();
    watch(&pc, &phone);
    // El PC empieza a capturar con la llamada, sin esperar a que conecte.
    let calling = |e: &Event| matches!(e, Event::Connecting { view: Some(_), .. }).then_some(());
    pc.wait(PATIENCE, "la llamada", calling);
    let sent: Vec<_> = (1..=60).map(|i| frame(i, 2_000 * i as usize)).collect();
    let feeder = {
        let (endpoint, to, sent) = (pc.endpoint.clone(), phone.id, sent.clone());
        std::thread::spawn(move || {
            for packet in sent {
                endpoint.send(Command::Video { peer: to, stream: StreamKind::PcScreen, packet });
                std::thread::sleep(ms(16));
            }
        })
    };
    let mut got = Vec::new();
    let mut first = None;
    while got.len() < 40 {
        let video = |e: &Event| match e {
            Event::Video { packet, arrival, .. } => Some((packet.clone(), *arrival)),
            _ => None,
        };
        let (at, (packet, arrival)) = phone.wait(PATIENCE, "la imagen", video);
        first.get_or_insert(at - asked);
        assert!(arrival.complete_us >= arrival.first_packet_us);
        got.push(packet);
    }
    feeder.join().unwrap();
    let first = first.unwrap();
    println!("primer cuadro a los {first:?}");
    assert!(first <= ms(1_000), "{first:?}");
    for packet in &got {
        assert!(sent.iter().any(|original| original.data == packet.data), "un cuadro llegó alterado");
    }
}

#[test]
fn la_via_es_local_y_se_recuerdan_direcciones_y_nube() {
    // La nube es la del PC. Con «solo red local» no se usa, pero se cuenta.
    let url = "https://nube.ejemplo".to_string();
    let pc = Device::start(EndpointConfig {
        cloud_url: Some(url.clone()),
        lan_only: true,
        ..config(DeviceKind::Pc, "PC")
    });
    let phone = Device::start(EndpointConfig { lan_only: true, ..config(DeviceKind::Phone, "celular") });
    pair(&pc, &phone);
    pc.send(Command::SetCloudUrl(None));
    let state = HostState {
        kind: DeviceKind::Pc,
        name: "PC del estudio".into(),
        app_version: "0.1.0".into(),
        user_session: true,
        locked: false,
        busy: false,
        macs: vec![[1, 2, 3, 4, 5, 6]],
        wake_ready: true,
        remote_ready: true,
        codecs: vec![Codec::H264],
    };
    pc.send(Command::SetHostState(state));
    watch(&pc, &phone);
    let path = phone.wait_connected();
    assert_eq!(path.kind, mirror_core::proto::ipc::PathKind::Local);
    assert_eq!(path.remote, SocketAddr::from(([127, 0, 0, 1], pc.port)));
    let updated = |e: &Event| match e {
        Event::PeerUpdated { peer, newly_paired: false } => Some(peer.clone()),
        _ => None,
    };
    let record = phone.wait(PATIENCE, "el registro al día", updated).1;
    assert_eq!((record.name.as_str(), &record.cloud_url), ("PC del estudio", &None));
    assert_eq!(record.macs, [[1, 2, 3, 4, 5, 6]]);
    assert_eq!(record.known_addrs[0], path.remote);
    // Un cambio con la sesión abierta también llega.
    pc.send(Command::SetCloudUrl(Some(url.clone())));
    assert_eq!(phone.wait(PATIENCE, "la nube nueva", updated).1.cloud_url, Some(url));
    // Y nada de esto se le enseña a quien usa el núcleo como mensaje de control.
    let remember = |(_, e): &(Instant, Event)| matches!(e, Event::Ctl { .. });
    assert!(!phone.drain().iter().any(remember) && !pc.drain().iter().any(remember));
}

#[test]
fn desconocido_no_recibe_respuesta() {
    let (pc, phone, _) = duo();
    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    stranger.set_read_timeout(Some(ms(400))).unwrap();
    let to = ("127.0.0.1", pc.port);
    // Un sobre con el formato correcto pero de alguien que no está emparejado.
    let id = DeviceId([7; 16]);
    let signal = Signal { ts_ms: 1, msg_id: 2, body: SignalBody::Probe };
    let envelope = mirror_core::crypto::seal(&[7; 32], id, pc.id, &signal);
    let forged = mirror_core::crypto::seal(&[7; 32], phone.id, pc.id, &signal);
    let mut junk = vec![envelope, forged, mirror_core::stun::binding_request(&[9; 12]).to_vec()];
    junk.extend((0..=255u8).map(|first| [&[first][..], &[0x5A; 90]].concat()));
    for datagram in junk {
        stranger.send_to(&datagram, to).unwrap();
    }
    let answer = stranger.recv_from(&mut [0; 2_000]);
    assert!(answer.is_err(), "contestó a un desconocido: {answer:?}");
}

#[test]
fn olvidado_no_puede_volver() {
    let (pc, phone, known) = duo();
    watch(&pc, &phone);
    phone.wait_connected();
    pc.send(Command::Forget { peer: phone.id });
    let gone = |e: &Event| matches!(e, Event::PeerGone { .. }).then_some(());
    let ended = |e: &Event| match e {
        Event::Disconnected { reason, .. } => Some(*reason),
        _ => None,
    };
    assert_eq!(phone.wait(PATIENCE, "el final", ended).1, DisconnectReason::Forgotten);
    phone.wait(PATIENCE, "el olvido", gone);
    // Aunque conserve la clave.
    let phone = phone.reopen(vec![known]);
    pc.drain();
    watch(&pc, &phone);
    std::thread::sleep(ms(1_500));
    assert!(pc.drain().is_empty(), "el PC le hizo caso");
    assert!(!phone.drain().iter().any(|(_, e)| matches!(e, Event::Connected { .. })));
}

/// El tráfico se corta dos segundos en mitad de la transmisión.
#[test]
fn reconecta_sin_perder_entrada() {
    let (pc, phone) = connected();
    let streaming = Arc::new(Mutex::new(true));
    let feeder = {
        let (endpoint, to, streaming) = (pc.endpoint.clone(), phone.id, streaming.clone());
        std::thread::spawn(move || {
            for i in 1.. {
                if !*streaming.lock().unwrap() {
                    return;
                }
                let packet = frame(i, 8_000);
                endpoint.send(Command::Video { peer: to, stream: StreamKind::PcScreen, packet });
                std::thread::sleep(ms(16));
            }
        })
    };
    press(&pc, &phone, 0..20);
    assert_eq!(pc.input_for(ms(300)), (0..20).map(key).collect::<Vec<_>>());

    phone.endpoint.simulate_cut(true);
    let cut = Instant::now();
    let interrupted = |e: &Event| matches!(e, Event::Interrupted { .. }).then_some(());
    press(&pc, &phone, 100..110);
    let noticed = phone.wait(PATIENCE, "el corte", interrupted).0 - cut;
    let noticed_by_pc = pc.wait(PATIENCE, "el corte en el PC", interrupted).0 - cut;
    press(&pc, &phone, 200..210);
    std::thread::sleep(ms(2_000).saturating_sub(cut.elapsed()));
    phone.endpoint.simulate_cut(false);
    let back = Instant::now();
    let video = |e: &Event| matches!(e, Event::Video { .. }).then_some(());
    phone.wait_connected();
    let seen = phone.wait(PATIENCE, "la imagen", video).0 - back;
    println!("corte notado a los {noticed:?} y {noticed_by_pc:?}; imagen de vuelta a los {seen:?}");
    assert!(noticed <= ms(1_300) && noticed_by_pc <= ms(1_300));
    assert!(seen <= ms(1_500));
    press(&pc, &phone, 300..320);
    assert_eq!(pc.input_for(ms(400)), after_release(300..320), "ni de más ni de menos");
    *streaming.lock().unwrap() = false;
    feeder.join().unwrap();
}

#[test]
fn sesion_nueva_sustituye_a_la_vieja() {
    let (pc, phone, known) = duo();
    watch(&pc, &phone);
    phone.wait_connected();
    pc.wait_connected();
    // La app muere sin despedirse: nada de lo que envíe al cerrarse llega.
    phone.endpoint.simulate_cut(true);
    let phone = phone.reopen(vec![known]);
    let asked = Instant::now();
    watch(&pc, &phone);
    phone.wait_connected();
    pc.wait_connected();
    let time = asked.elapsed();
    assert!(time <= ms(1_000), "no debe esperar a que caduque la vieja: {time:?}");
    press(&pc, &phone, 1..4);
    // La app nueva no sabe si la que murió dejó algo pulsado.
    assert_eq!(pc.input_for(ms(300)), after_release(1..4));
    let ended = pc.drain().into_iter().any(|(_, e)| matches!(e, Event::Disconnected { .. }));
    assert!(!ended, "para quien usa el PC, el celular nunca se fue");
}

#[test]
fn llamada_del_pc_hace_conectar_al_celular() {
    let (pc, phone, _) = duo();
    let want = SessionWant { view_pc: false, view_phone: true };
    pc.send(Command::Call { peer: phone.id, want });
    let call = |e: &Event| match e {
        Event::Signal { peer, body: SignalBody::Call { want }, .. } => Some((*peer, *want)),
        _ => None,
    };
    let (_, (peer, asked)) = phone.wait(PATIENCE, "la llamada", call);
    assert_eq!((peer, asked), (pc.id, want));
    phone.send(Command::Connect { peer, want, view: None });
    pc.wait_connected();
    let view = ViewRequest::new(StreamKind::PhoneScreen);
    pc.send(Command::Ctl { peer: phone.id, msg: CtlMsg::StartView(view.clone()) });
    let start = |e: &Event| match e {
        Event::Ctl { msg: CtlMsg::StartView(view), .. } => Some(view.clone()),
        _ => None,
    };
    assert_eq!(phone.wait(PATIENCE, "la petición de ver", start).1, view);
    phone.send(Command::Video { peer: pc.id, stream: StreamKind::PhoneScreen, packet: frame(1, 9_000) });
    let video = |e: &Event| match e {
        Event::Video { stream, packet, .. } => Some((*stream, packet.data.len())),
        _ => None,
    };
    assert_eq!(pc.wait(PATIENCE, "la pantalla del celular", video).1, (StreamKind::PhoneScreen, 9_000));
}

#[test]
fn parar_libera_el_puerto_y_no_se_hace_esperar() {
    let (pc, phone) = connected();
    for i in 0..30 {
        send_frame(&pc, phone.id, frame(i, 50_000));
    }
    let (port, config) = (pc.port, pc.config.clone());
    let start = Instant::now();
    drop(pc.endpoint);
    let time = start.elapsed();
    println!("parar con la sesión abierta: {time:?}");
    assert!(time < ms(1_000), "{time:?}");
    let ended = |e: &Event| match e {
        Event::Disconnected { reason, .. } => Some(*reason),
        _ => None,
    };
    let (at, reason) = phone.wait(PATIENCE, "el final", ended);
    assert_eq!(reason, DisconnectReason::Remote, "se despide al parar");
    assert!(at - start < ms(1_000));
    let again = Device::start(EndpointConfig { port, ..config });
    assert_eq!(again.port, port);
}

#[test]
fn dos_celulares_a_la_vez() {
    let pc = Device::start(config(DeviceKind::Pc, "PC"));
    let phones = ["uno", "dos"].map(|name| Device::start(config(DeviceKind::Phone, name)));
    for phone in &phones {
        pair(&pc, phone);
        watch(&pc, phone);
        phone.wait_connected();
        pc.wait_connected();
    }
    pc.drain();
    for i in 1..=30u32 {
        for (n, phone) in phones.iter().enumerate() {
            send_frame(&pc, phone.id, frame(i * 10 + n as u32, 3_000));
            press(&pc, phone, [i as u16 * 10 + n as u16]);
        }
        std::thread::sleep(ms(16));
    }
    std::thread::sleep(ms(200));
    let mut keys: HashMap<DeviceId, Vec<InputEvent>> = HashMap::new();
    for (_, event) in pc.drain() {
        if let Event::Input { peer, events } = event {
            keys.entry(peer).or_default().extend(events);
        }
    }
    for (n, phone) in phones.iter().enumerate() {
        let expected: Vec<_> = (1..=30u16).map(|i| key(i * 10 + n as u16)).collect();
        assert_eq!(keys[&phone.id], expected);
        let frames = phone.drain().into_iter().filter_map(|(_, e)| match e {
            Event::Video { packet, .. } => Some(packet.data),
            _ => None,
        });
        let own: Vec<_> = (1..=30u32).map(|i| frame(i * 10 + n as u32, 3_000).data).collect();
        let frames: Vec<_> = frames.collect();
        assert!(frames.len() >= 25 && frames.iter().all(|data| own.contains(data)), "se mezclaron");
    }
}

/// Un aluvión de datagramas inventados mientras se transmite y se pulsan teclas.
#[test]
fn un_aluvion_de_basura_no_frena_la_sesion() {
    let (pc, phone) = connected();
    let quiet = latencies(&pc, &phone, 60);
    let flooding = Arc::new(Mutex::new(true));
    let flood = {
        let (flooding, port, phone_id, pc_id) = (flooding.clone(), pc.port, phone.id, pc.id);
        std::thread::spawn(move || {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let signal = Signal { ts_ms: 1, msg_id: 2, body: SignalBody::Probe };
            // Lo más caro de descartar: un sobre que dice venir del celular.
            let forged = mirror_core::crypto::seal(&[7; 32], phone_id, pc_id, &signal);
            let junk = [forged, vec![0x80; 1_100], vec![0; 60], vec![22; 200]];
            let mut sent = 0u32;
            while *flooding.lock().unwrap() {
                for _ in 0..50 {
                    let _ = socket.send_to(&junk[sent as usize % junk.len()], ("127.0.0.1", port));
                    sent += 1;
                }
                std::thread::sleep(ms(1));
            }
            sent
        })
    };
    let start = Instant::now();
    let noisy = latencies(&pc, &phone, 120);
    let time = start.elapsed();
    *flooding.lock().unwrap() = false;
    let sent = flood.join().unwrap();
    let rate = sent as f64 / time.as_secs_f64();
    println!("con {rate:.0} datagramas de basura por segundo: {noisy:?}; sin ella: {quiet:?}");
    assert!(rate > 5_000.0, "la basura no fue un aluvión");
    assert!(noisy.video_p95 <= ms(30) && noisy.input_p95 <= ms(30));
}

/// Los cuadros grandes salen repartidos, y un clic no hace cola detrás de ellos.
#[test]
fn un_cuadro_grande_no_retrasa_la_entrada() {
    let (pc, phone) = connected();
    pc.send(Command::BitrateLimits { peer: phone.id, min_bps: 1_000_000, max_bps: 80_000_000 });
    let mut delays = Vec::new();
    for i in 1..=80u32 {
        send_frame(&pc, phone.id, frame(i, 150_000));
        // En el sentido del video, que es el que más compite, y en cualquier momento del
        // envío: al dormir despertaría siempre después.
        let moment = Instant::now() + Duration::from_micros(i as u64 * 79 % 600);
        while Instant::now() < moment {
            std::hint::spin_loop();
        }
        let pressed = Instant::now();
        pc.send(Command::Input { peer: phone.id, events: vec![key(i as u16)] });
        let is_mine = |e: &Event| match e {
            Event::Input { events, .. } => events.contains(&key(i as u16)).then_some(()),
            _ => None,
        };
        delays.push(phone.wait(PATIENCE, "la tecla", is_mine).0 - pressed);
        std::thread::sleep(ms(20));
    }
    let (p50, p95) = (percentile(&mut delays, 50), percentile(&mut delays, 95));
    println!("entrada junto a cuadros de 150 KB: p50 {p50:?}, p95 {p95:?}");
    assert!(p95 <= ms(10), "p95 de {p95:?}");
}

#[derive(Debug)]
#[allow(dead_code)]
struct Latencies {
    video_p50: Duration,
    video_p95: Duration,
    input_p50: Duration,
    input_p95: Duration,
}

/// Transmite y pulsa a la vez, y mide cuánto tarda en llegar cada cosa.
fn latencies(pc: &Device, phone: &Device, frames: u32) -> Latencies {
    pc.drain();
    phone.drain();
    let base = (mirror_core::clock::mono_us() / 4_000) as u32;
    let mut pressed = Vec::new();
    for i in 0..frames {
        send_frame(pc, phone.id, frame(base + i, 20_000));
        pressed.push(Instant::now());
        press(pc, phone, [i as u16]);
        std::thread::sleep(ms(16));
    }
    std::thread::sleep(ms(200));
    let mut video: Vec<_> = phone
        .drain()
        .into_iter()
        .filter_map(|(_, e)| match e {
            Event::Video { packet, arrival, .. } => {
                Some(Duration::from_micros(arrival.complete_us.saturating_sub(packet.capture_us)))
            }
            _ => None,
        })
        .collect();
    let mut input = Vec::new();
    for (at, event) in pc.drain() {
        let Event::Input { events, .. } = event else { continue };
        for event in events {
            let InputEvent::Key { code: KeyCode(code), .. } = event else { continue };
            input.push(at - pressed[code as usize]);
        }
    }
    assert_eq!(input.len(), frames as usize, "se perdió o se repitió entrada");
    assert!(video.len() + 5 >= frames as usize, "llegaron {} cuadros de {frames}", video.len());
    Latencies {
        video_p50: percentile(&mut video, 50),
        video_p95: percentile(&mut video, 95),
        input_p50: percentile(&mut input, 50),
        input_p95: percentile(&mut input, 95),
    }
}

// ---------------------------------------------------------------- Nube

/// Un punto de encuentro mínimo: reenvía sobres y cuenta quién está.
struct Meeting {
    url: String,
    ups: Receiver<(DeviceId, CloudUp)>,
    /// Lleva demasiado callado. Lo nota, y lo dice, cuando alguien pregunta quién hay.
    fallen: Fallen,
}

type Doors = Arc<Mutex<HashMap<DeviceId, crossbeam_channel::Sender<CloudDown>>>>;
type Fallen = Arc<Mutex<Option<DeviceId>>>;

impl Meeting {
    fn open() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (seen, ups) = unbounded();
        let (doors, fallen) = (Doors::default(), Fallen::default());
        let silent = fallen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (doors, seen, silent) = (doors.clone(), seen.clone(), silent.clone());
                std::thread::spawn(move || attend(stream, doors, seen, silent));
            }
        });
        Self { url, ups, fallen }
    }
}

fn attend(
    stream: std::net::TcpStream,
    doors: Doors,
    seen: crossbeam_channel::Sender<(DeviceId, CloudUp)>,
    fallen: Fallen,
) {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};
    use tungstenite::Message;
    let mut id = None;
    let check = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        assert_eq!(request.uri().path(), "/v2/ws");
        let header = URL_SAFE_NO_PAD.decode(request.headers()[AUTH_HEADER].as_bytes()).unwrap();
        let auth: CloudAuth = serde_json::from_slice(&header).unwrap();
        let key: [u8; 32] = URL_SAFE_NO_PAD.decode(auth.pk).unwrap().try_into().unwrap();
        id = Some((DeviceId::from_public_key(&key), auth.kind));
        Ok(response)
    };
    let Ok(mut socket) = tungstenite::accept_hdr(stream, check) else { return };
    let (id, kind) = id.unwrap();
    socket.get_ref().set_read_timeout(Some(ms(5))).unwrap();
    let (door, inbox) = unbounded();
    let member = |id, kind, online| MemberPresence { id, kind, online, last_seen_ms: 1, farewell: None };
    door.send(CloudDown::Presence { members: vec![member(id, kind, true)] }).unwrap();
    doors.lock().unwrap().insert(id, door.clone());
    loop {
        for down in inbox.try_iter() {
            let _ = socket.send(Message::text(serde_json::to_string(&down).unwrap()));
        }
        match socket.read() {
            Ok(Message::Text(text)) if text.as_str() == PING => drop(socket.send(Message::text(PONG))),
            Ok(Message::Text(text)) => {
                let up: CloudUp = serde_json::from_str(&text).unwrap();
                if let CloudUp::Send { to, d } = &up {
                    if let Some(door) = doors.lock().unwrap().get(to) {
                        let _ = door.send(CloudDown::Msg { from: id, d: d.clone() });
                    }
                }
                if let (CloudUp::Who, Some(pc)) = (&up, *fallen.lock().unwrap()) {
                    let members = vec![member(pc, DeviceKind::Pc, false), member(id, kind, true)];
                    let _ = door.send(CloudDown::Presence { members });
                }
                let _ = seen.send((id, up));
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() != std::io::ErrorKind::ConnectionReset => {}
            Err(_) => return,
        }
    }
}

/// La dirección que conoce el celular ya no sirve: solo queda la nube.
#[test]
fn se_encuentran_por_la_nube() {
    let meeting = Meeting::open();
    let url = Some(meeting.url.clone());
    let pc = Device::start(EndpointConfig { cloud_url: url, ..config(DeviceKind::Pc, "PC") });
    let phone = Device::start(config(DeviceKind::Phone, "celular"));
    pair(&pc, &phone);
    let mut at_phone = with_pass(&phone);
    let allowed = |(from, up): (DeviceId, CloudUp)| matches!(up, CloudUp::Allow { id, .. } if (from, id) == (pc.id, phone.id));
    assert!((0..10).any(|_| meeting.ups.recv_timeout(PATIENCE).is_ok_and(allowed)));

    let gone = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    at_phone.known_addrs = vec![gone];
    let phone = phone.reopen(vec![at_phone]);
    let online = |e: &Event| match e {
        Event::Cloud { online: true, members } if !members.is_empty() => Some(members[0].id),
        _ => None,
    };
    assert_eq!(phone.wait(PATIENCE, "la nube", online).1, phone.id);
    phone.send(Command::Probe { peer: pc.id });
    let presence = |e: &Event| match e {
        Event::Presence { reachable, state, .. } => Some((*reachable, state.clone().map(|s| s.name))),
        _ => None,
    };
    let answer = phone.wait(PATIENCE, "la presencia", presence).1;
    assert_eq!(answer, (Reachability::Cloud, Some("PC".to_string())));
    watch(&pc, &phone);
    // Una vez presentados, el video va directo.
    assert_eq!(phone.wait_connected().remote.port(), pc.port);

    // La despedida bloquea hasta que salió, pero nunca más de lo pedido.
    let start = Instant::now();
    pc.send(Command::Farewell { reason: FarewellReason::Shutdown, wait: ms(3_000) });
    let time = start.elapsed();
    println!("despedida confirmada por la nube en {time:?}");
    assert!(time < ms(2_000), "{time:?}");
    let farewells = meeting
        .ups
        .try_iter()
        .filter(|(from, up)| *from == pc.id && *up == CloudUp::Farewell { reason: FarewellReason::Shutdown });
    assert_eq!(farewells.count(), 1, "al volver, la nube ya lo sabe");
    let farewell =
        |e: &Event| matches!(e, Event::Signal { body: SignalBody::Farewell { .. }, .. }).then_some(());
    phone.wait(PATIENCE, "la despedida", farewell);
}

/// El PC se quedó sin luz y nadie lo ha notado. La persona enciende la pantalla del celular.
#[test]
fn al_mirar_el_celular_se_entera_de_que_el_pc_callo_en_menos_de_dos_segundos() {
    let meeting = Meeting::open();
    let url = Some(meeting.url.clone());
    let pc = Device::start(EndpointConfig { cloud_url: url, ..config(DeviceKind::Pc, "PC") });
    let phone = Device::start(config(DeviceKind::Phone, "celular"));
    pair(&pc, &phone);
    with_pass(&phone);
    let online =
        |e: &Event| matches!(e, Event::Cloud { online: true, members } if !members.is_empty()).then_some(());
    phone.wait(PATIENCE, "la nube", online);
    *meeting.fallen.lock().unwrap() = Some(pc.id);
    std::thread::sleep(ms(300));
    let heard = |(_, e): &(Instant, Event)| matches!(e, Event::Cloud { .. });
    assert!(!phone.drain().iter().any(heard), "nadie se lo dijo");

    let since = Instant::now();
    phone.send(Command::Awoke);
    let pc_is_off = |e: &Event| match e {
        Event::Cloud { members, .. } => members.iter().any(|m| m.id == pc.id && !m.online).then_some(()),
        _ => None,
    };
    let time = phone.wait(PATIENCE, "que el PC no está", pc_is_off).0 - since;
    println!("se entera en {time:?}");
    assert!(time < ms(2_000), "{time:?}");
}

/// Las tres vías, con sockets de verdad. El código lleva el puerto, porque aquí no es el de siempre.
#[test]
fn se_unen_por_las_tres_vias() {
    for cable in [false, true] {
        let pc = Device::start(config(DeviceKind::Pc, "PC"));
        let phone = Device::start(config(DeviceKind::Phone, "celular"));
        let text = open_door(&pc, cable);
        let invite = PairInvite::from_text(&text).unwrap();
        assert_eq!(
            (invite.cable, invite.port, &invite.ips[..]),
            (cable, pc.port, &[[127, 0, 0, 1].into()][..])
        );
        assert!(invite.is_from(pc.id));
        let since = Instant::now();
        phone.send(Command::AcceptInvite { text, cable });
        let (at_pc, at_phone) = accept(&pc, &phone);
        println!("unidos en {:?}", since.elapsed());
        assert_eq!((at_pc.id, at_phone.id, at_pc.pair_key), (phone.id, pc.id, at_phone.pair_key));
        assert_eq!(at_phone.known_addrs, [SocketAddr::from(([127, 0, 0, 1], pc.port))]);
        let ended = |e: &Event| match e {
            Event::PairingEnded { paired, reason } => Some((*paired, *reason)),
            _ => None,
        };
        assert_eq!(pc.wait(PATIENCE, "el final", ended).1, (Some(phone.id), None));
    }

    let pc = Device::start(config(DeviceKind::Pc, "PC"));
    let phone = Device::start(config(DeviceKind::Phone, "celular"));
    open_door(&pc, false);
    phone.send(Command::JoinNear { addr: ([127, 0, 0, 1], pc.port).into() });
    let digits = |e: &Event| match e {
        Event::JoinDigits { digits, .. } => Some(digits.clone()),
        _ => None,
    };
    let digits = phone.wait(PATIENCE, "las cifras", digits).1;
    let asked = |e: &Event| matches!(e, Event::PairingAsk { left: 3, .. }).then_some(());
    pc.wait(PATIENCE, "las casillas", asked);
    pc.send(Command::PairingNumber { digits });
    let (at_pc, at_phone) = accept(&pc, &phone);
    assert_eq!(at_pc.pair_key, at_phone.pair_key);
    watch(&pc, &phone);
    phone.wait_connected();
}

#[test]
fn los_codigos_malos_se_explican() {
    let phone = Device::start(config(DeviceKind::Phone, "celular"));
    let failure = |e: &Event| match e {
        Event::PairingFailed { reason } => Some(*reason),
        _ => None,
    };
    for (text, reason) in [
        ("https://otra.app", PairingError::NotAnInvite),
        ("SLIPCAST1:ABC", PairingError::Corrupt),
        ("SLIPCAST7:abc", PairingError::Outdated),
    ] {
        phone.send(Command::AcceptInvite { text: text.into(), cable: false });
        assert_eq!(phone.wait(PATIENCE, "el fallo", failure).1, reason);
    }
}
