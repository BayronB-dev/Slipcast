//! El celular simulado contra un PC de mentira que codifica con openh264.

use mirror_core::identity::Identity;
use mirror_core::proto::ipc::{PathKind, VideoPacket};
use mirror_core::proto::pairing::PairInvite;
use mirror_core::proto::session::*;
use mirror_core::proto::signal::SessionWant;
use mirror_core::proto::{DeviceId, DeviceKind};
use mirror_core::*;
use mirror_sim::middle::Conditions;
use mirror_sim::{script, Phone, Plan};
use openh264::encoder::Encoder;
use openh264::formats::YUVBuffer;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WIDTH: usize = 320;
const HEIGHT: usize = 240;

/// Lo que recibió del celular, para comprobarlo al final.
#[derive(Default)]
struct Seen {
    peer: Option<DeviceId>,
    input: Vec<InputEvent>,
    pointers: usize,
    reports: usize,
}

struct FakePc {
    endpoint: Endpoint,
    seen: Arc<Mutex<Seen>>,
    invite: Receiver<String>,
    /// Lo que escribe quien está delante del PC cada vez que le pide un número.
    typed: Sender<String>,
    /// Lo que contesta cuando Windows pregunta.
    accepts: Arc<AtomicBool>,
}

impl FakePc {
    /// `spoil` altera los datos de un cuadro antes de enviarlo.
    fn start(spoil: impl Fn(u32, &mut Vec<u8>) + Send + 'static) -> Self {
        let (sender, events) = channel();
        let config = EndpointConfig {
            kind: DeviceKind::Pc,
            seed: Identity::generate_seed(),
            name: "PC de mentira".into(),
            app_version: "0.1.0".into(),
            peers: Vec::new(),
            port: 0,
            cloud_url: None,
            upnp: false,
            lan_only: true,
            loopback_only: true,
        };
        let endpoint = Endpoint::start(config, move |event| drop(sender.send(event))).unwrap();
        let (invites, invite) = channel();
        let (typed, numbers) = channel::<String>();
        let accepts = Arc::new(AtomicBool::new(true));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (control, shared, says_yes) = (endpoint.clone(), seen.clone(), accepts.clone());
        std::thread::spawn(move || {
            let mut screen = None;
            let mut next = Instant::now();
            loop {
                match events.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(event) => match event {
                        Event::Invite { text, .. } => _ = invites.send(text),
                        Event::PairingAsk { .. } => {
                            let digits = numbers.recv_timeout(Duration::from_secs(5)).unwrap();
                            control.send(Command::PairingNumber { digits });
                        }
                        Event::PairingApproval { token, .. } => {
                            control.send(Command::ApprovePairing { token, yes: says_yes.load(Relaxed) });
                        }
                        Event::Connecting { peer, view: Some(_), .. } => {
                            screen = Some(Screen::new(peer));
                            let msg = CtlMsg::StreamInfo(screen.as_ref().unwrap().info());
                            control.send(Command::Ctl { peer, msg });
                        }
                        Event::KeyframeNeeded { .. } | Event::FramesLost { .. } => {
                            screen.iter_mut().for_each(|s| s.encoder.force_intra_frame());
                        }
                        Event::Disconnected { .. } => screen = None,
                        Event::Connected { peer, .. } => shared.lock().unwrap().peer = Some(peer),
                        Event::Bulk { peer, msg: BulkMsg::Accept { id } } => {
                            for (n, data) in file().chunks(60_000).enumerate() {
                                let msg =
                                    BulkMsg::Chunk { id, offset: n as u64 * 60_000, data: data.to_vec() };
                                control.send(Command::Bulk { peer, msg });
                            }
                            control.send(Command::Bulk { peer, msg: BulkMsg::Done { id } });
                        }
                        Event::Input { events, .. } => shared.lock().unwrap().input.extend(events),
                        Event::Pointer { .. } => shared.lock().unwrap().pointers += 1,
                        Event::Report { .. } => shared.lock().unwrap().reports += 1,
                        _ => {}
                    },
                    Err(RecvTimeoutError::Timeout) => {
                        next += Duration::from_millis(20);
                        if let Some(screen) = &mut screen {
                            let mut packet = screen.capture();
                            spoil(screen.frame, &mut packet.data);
                            let stream = StreamKind::PcScreen;
                            control.send(Command::Video { peer: screen.peer, stream, packet });
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Self { endpoint, seen, invite, typed, accepts }
    }

    fn invite(&self) -> String {
        self.open_door(false)
    }

    fn open_door(&self, cable: bool) -> String {
        self.endpoint.send(Command::BeginPairing { cable });
        self.invite.recv_timeout(Duration::from_secs(5)).unwrap()
    }
}

/// El que manda a quien lo acepte.
fn file() -> Vec<u8> {
    (0..150_000u32).map(|i| (i * 7 % 251) as u8).collect()
}

struct Screen {
    peer: DeviceId,
    encoder: Encoder,
    frame: u32,
}

impl Screen {
    fn new(peer: DeviceId) -> Self {
        Self { peer, encoder: Encoder::new().unwrap(), frame: 0 }
    }

    fn info(&self) -> StreamInfo {
        let (width, height) = (WIDTH as u16, HEIGHT as u16);
        let (source_width, source_height) = (width, height);
        let codec = Codec::H264;
        let stream = StreamKind::PcScreen;
        StreamInfo { stream, codec, width, height, fps: 50, source_width, source_height, monitor: 0 }
    }

    fn capture(&mut self) -> VideoPacket {
        self.frame += 1;
        let capture_us = mirror_core::clock::mono_us();
        let shift = self.frame as usize * 2;
        let luma = (0..WIDTH * HEIGHT).map(|i| ((i % WIDTH + shift) ^ (i / WIDTH)) as u8);
        let yuv = luma.chain(std::iter::repeat_n(128, WIDTH * HEIGHT / 2)).collect();
        let data = self.encoder.encode(&YUVBuffer::from_vec(yuv, WIDTH, HEIGHT)).unwrap().to_vec();
        let keyframe = data.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 5);
        let frame_id = self.frame;
        let encoded_us = mirror_core::clock::mono_us();
        VideoPacket { frame_id, codec: Codec::H264, keyframe, recovery: false, capture_us, encoded_us, data }
    }
}

#[test]
fn mira_el_pc_y_mide() {
    let pc = FakePc::start(|_, _| {});
    let data = std::env::temp_dir().join(format!("mirror-sim-{}", std::process::id()));
    let mut phone = Phone::open(Some(&data), true).unwrap();
    let id = phone.pair(&pc.invite()).unwrap();
    let mut plan = Plan::seconds(2);
    plan.save = Some(data.join("video.h264"));
    plan.script = script::parse("esperar 100\npuntero 0.5 0.5\nclic izquierdo\ntexto ñ").unwrap();
    let report = phone.watch(id, &plan).unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert_eq!((report.path, report.ended), (Some(PathKind::Local), None));
    assert_eq!(report.pc_name, "PC de mentira");
    assert!(report.first_frame_ms.unwrap() < 1_000.0);
    assert!(report.frames >= 80 && (40.0..60.0).contains(&report.fps));
    assert_eq!((report.pictures, report.decode_errors), (report.frames, 0));
    assert_eq!(report.picture_size, (WIDTH, HEIGHT));
    assert_eq!(report.info.map(|info| info.width), Some(WIDTH as u16));
    let latency = report.latency_us.unwrap();
    assert!(latency.p50 > 0 && latency.p50 <= latency.p95 && latency.p95 < 50_000, "{latency:?}");
    let video = std::fs::read(data.join("video.h264")).unwrap();
    assert!((video.len() as u64 * 8).abs_diff(report.bitrate_bps * 2) < report.bitrate_bps / 2);
    {
        let seen = pc.seen.lock().unwrap();
        let pos = Point { x: 32_768, y: 32_768 };
        let click = |down| InputEvent::Button { button: MouseButton::Left, down, pos };
        assert_eq!(seen.input, [click(true), click(false), InputEvent::Text("ñ".into())]);
        assert!(seen.pointers >= 1 && seen.reports >= 10);
    }

    // Reabierto, reconoce al PC sin volver a emparejar.
    drop(phone);
    let mut phone = Phone::open(Some(&data), true).unwrap();
    assert_eq!(phone.pcs(), [id]);
    assert_eq!(phone.pair(&pc.invite()).unwrap(), id);
    assert!(phone.watch(id, &Plan::seconds(1)).unwrap().pictures > 20);
    std::fs::remove_dir_all(&data).unwrap();
}

#[test]
fn se_une_de_cerca_y_por_cable() {
    let pc = FakePc::start(|_, _| {});
    let near = |pc: &FakePc| -> SocketAddr {
        let invite = PairInvite::from_text(&pc.open_door(false)).unwrap();
        (invite.ips[0], invite.port).into()
    };
    // Quien prueba el servicio puede elegir las cifras, y así no tiene que leerlas.
    let mut phone = Phone::open(None, true).unwrap();
    phone.use_digits("012345").unwrap();
    let mut shown = Vec::new();
    let id = phone
        .pair_near(near(&pc), |digits, left| {
            shown.push((digits.to_owned(), left));
            pc.typed.send(if left == 3 { "999999" } else { digits }.to_owned()).unwrap();
        })
        .unwrap();
    assert_eq!(shown, [("012345".to_owned(), 3), ("012345".to_owned(), 2)]);
    assert_eq!(phone.pcs(), [id]);
    assert!(phone.use_digits("12345").is_err());

    let mut phone = Phone::open(None, true).unwrap();
    let text = pc.open_door(true);
    assert!(phone.pair(&text).is_err(), "la del cable no vale leída con la cámara");
    assert_eq!(phone.pair_by_cable(&text).unwrap(), id);
    assert!(phone.watch(id, &Plan::seconds(1)).unwrap().pictures > 20);
}

#[test]
fn dice_por_que_no_se_unio() {
    let pc = FakePc::start(|_, _| {});
    pc.accepts.store(false, Relaxed);
    let mut phone = Phone::open(None, true).unwrap();
    let error = phone.pair(&pc.invite()).unwrap_err().to_string();
    assert!(error.contains("no se aceptó"), "{error}");
    assert!(phone.pcs().is_empty());
    assert!(phone.pair("SLIPCAST7:abc").unwrap_err().to_string().contains("actualizar"));
}

/// Si la imagen llegara estropeada, tiene que notarse.
#[test]
fn una_imagen_estropeada_se_detecta() {
    let pc = FakePc::start(|frame, data| {
        if frame == 40 {
            let middle = data.len() / 2;
            data.truncate(middle);
            data[middle / 2..].iter_mut().for_each(|b| *b ^= 0x5A);
        }
    });
    let mut phone = Phone::open(None, true).unwrap();
    let id = phone.pair(&pc.invite()).unwrap();
    let report = phone.watch(id, &Plan::seconds(2)).unwrap();
    assert!(report.decode_errors >= 1, "{report:?}");
    assert!(report.pictures > 60, "tras el error pide una clave y sigue: {report:?}");
}

#[test]
fn un_corte_en_el_guion_se_refleja_en_el_informe() {
    let pc = FakePc::start(|_, _| {});
    let mut phone = Phone::open(None, true).unwrap();
    let id = phone.pair(&pc.invite()).unwrap();
    let mut plan = Plan::seconds(4);
    plan.script = script::parse("esperar 1000\ncortar 1500").unwrap();
    let report = phone.watch(id, &plan).unwrap();
    assert_eq!((report.interruptions, report.ended), (1, None));
    assert!((1_400.0..2_600.0).contains(&report.longest_gap_ms), "{} ms", report.longest_gap_ms);
    assert_eq!(report.decode_errors, 0);
}

/// Un PC que quiere ver el celular: llama, pide la imagen, la toca y cuelga.
#[test]
fn atiende_al_pc_y_le_manda_su_pantalla() {
    let (sender, events) = channel();
    let config = EndpointConfig {
        kind: DeviceKind::Pc,
        seed: Identity::generate_seed(),
        name: "PC".into(),
        app_version: "0.1.0".into(),
        peers: Vec::new(),
        port: 0,
        cloud_url: None,
        upnp: false,
        lan_only: true,
        loopback_only: true,
    };
    let pc = Endpoint::start(config, move |event| drop(sender.send(event))).unwrap();
    let next = |pick: &dyn Fn(&Event) -> bool| {
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            let event = events.recv_timeout(limit.saturating_duration_since(Instant::now())).unwrap();
            if pick(&event) {
                return event;
            }
        }
    };
    let mut phone = Phone::open(None, true).unwrap();
    pc.send(Command::BeginPairing { cable: false });
    let Event::Invite { text, .. } = next(&|e| matches!(e, Event::Invite { .. })) else { panic!() };
    let joining = std::thread::spawn(move || phone.pair(&text).map(|_| phone).unwrap());
    let Event::PairingApproval { token, .. } = next(&|e| matches!(e, Event::PairingApproval { .. })) else {
        panic!()
    };
    pc.send(Command::ApprovePairing { token, yes: true });
    let mut phone = joining.join().unwrap();
    let Event::PeerUpdated { peer, .. } = next(&|e| matches!(e, Event::PeerUpdated { .. })) else { panic!() };
    let peer = peer.id;

    let showing = std::thread::spawn(move || phone.show(Duration::from_secs(20)).unwrap());
    pc.send(Command::Call { peer, want: SessionWant { view_pc: false, view_phone: true } });
    next(&|e| matches!(e, Event::Ctl { msg: CtlMsg::Phone(state), .. } if state.can_control));
    let stream = StreamKind::PhoneScreen;
    pc.send(Command::Ctl { peer, msg: CtlMsg::StartView(ViewRequest::new(stream)) });
    let mut decoder = openh264::decoder::Decoder::new().unwrap();
    let mut keyframes = 0;
    for i in 0..60 {
        if i == 30 {
            pc.send(Command::RequestKeyframe { peer, stream });
            pc.send(Command::Input { peer, events: vec![InputEvent::Global(GlobalAction::Home)] });
        }
        let Event::Video { packet, .. } = next(&|e| matches!(e, Event::Video { .. })) else { panic!() };
        keyframes += u32::from(packet.keyframe);
        assert!(decoder.decode(&packet.data).unwrap().is_some(), "cuadro {i}");
    }
    // Mientras la que se pidió está en camino se puede volver a pedir.
    assert!((2..=4).contains(&keyframes), "{keyframes} claves");
    pc.send(Command::Disconnect { peer });
    let shown = showing.join().unwrap();
    assert_eq!(shown.ended, Some(DisconnectReason::Remote));
    assert!(shown.frames >= 60 && shown.connect_ms.unwrap() < 1_000.0, "{shown:?}");
    assert_eq!(shown.input, [InputEvent::Global(GlobalAction::Home)]);
}

/// Lo que un PC sin imagen le dice a quien lo mira, y dos archivos que llegan mientras tanto.
#[test]
fn cuenta_por_que_no_hay_imagen_y_guarda_los_archivos() {
    let pc = FakePc::start(|_, _| {});
    let data = std::env::temp_dir().join(format!("mirror-sim-archivos-{}", std::process::id()));
    let mut phone = Phone::open(None, true).unwrap();
    let id = phone.pair(&pc.invite()).unwrap();
    phone.save_files_in(&data.join("recibidos"));
    let watching = std::thread::spawn(move || phone.watch(id, &Plan::seconds(2)).unwrap());
    let limit = Instant::now() + Duration::from_secs(5);
    let peer = loop {
        assert!(Instant::now() < limit, "no conectó");
        if let Some(peer) = pc.seen.lock().unwrap().peer {
            break peer;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let ended = |reason| CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason };
    let dark = CtlMsg::NoPicture { why: NoPicture::NoEncoder };
    for msg in [dark, ended(StreamEndReason::Failed), ended(StreamEndReason::StoppedLocally)] {
        pc.endpoint.send(Command::Ctl { peer, msg });
    }
    for (id, name) in [(1, "foto ñ.bin"), (2, "../fuera.bin")] {
        let msg = BulkMsg::Offer { id, name: name.into(), size: file().len() as u64 };
        pc.endpoint.send(Command::Bulk { peer, msg });
    }
    let report = watching.join().unwrap();
    let first = (Some(NoPicture::NoEncoder), Some(StreamEndReason::Failed));
    assert_eq!((report.no_picture, report.stream_ended), first, "vale lo primero que se dice");
    assert_eq!(report.files, ["foto ñ.bin", "fuera.bin"]);
    for name in &report.files {
        assert!(std::fs::read(data.join("recibidos").join(name)).unwrap() == file(), "{name}");
    }
    assert!(!data.join("fuera.bin").exists(), "el nombre no puede salir de la carpeta");
    std::fs::remove_dir_all(&data).unwrap();
}

/// Encender el PC desde fuera, de punta a punta: el PC presenta a los otros dos y, ya apagado,
/// el celular pide y el ayudante contesta.
#[test]
fn el_ayudante_anota_lo_que_le_piden_y_contesta() {
    let pc = FakePc::start(|_, _| {});
    let data = std::env::temp_dir().join(format!("mirror-sim-ayudante-{}", std::process::id()));
    let (at_home, in_pocket) = (data.join("ayudante"), data.join("celular"));
    let mut helper = Phone::open_helper(Some(&at_home), true).unwrap();
    let mut phone = Phone::open(Some(&in_pocket), true).unwrap();
    let id = helper.pair(&pc.invite()).unwrap();
    assert_eq!(phone.pair(&pc.invite()).unwrap(), id);
    let helping = std::thread::spawn(move || helper.help(Duration::from_secs(4)).unwrap());
    assert_eq!(phone.wake(id).unwrap(), ["Ayudante simulado"]);

    pc.endpoint.simulate_cut(true);
    drop(phone);
    let mut phone = Phone::open(Some(&in_pocket), true).unwrap();
    assert_eq!(phone.pcs(), [id], "el ayudante que recuerda no es un PC");
    assert_eq!(phone.wake(id).unwrap(), ["Ayudante simulado"]);
    let orders = helping.join().unwrap();
    assert_eq!(orders.len(), 2);
    assert!(orders.iter().all(|order| order.target == id && order.from == "Celular simulado"), "{orders:?}");
    std::fs::remove_dir_all(&data).unwrap();
}

/// Con el retardo de unos datos móviles, la imagen tarda lo que tiene que tardar: si no,
/// las medidas a través del intermediario no valdrían.
#[test]
fn a_traves_de_una_red_mala_se_nota() {
    let pc = FakePc::start(|_, _| {});
    let mut phone = Phone::open(None, true).unwrap();
    let id = phone.pair(&pc.invite()).unwrap();
    let conditions = Conditions { rtt: Duration::from_millis(80), loss: 0.01, ..Conditions::default() };
    phone.through(id, conditions).unwrap();
    let report = phone.watch(id, &Plan::seconds(3)).unwrap();
    let [up, down] = phone.through(id, conditions).unwrap().traffic();
    println!("{report:?}\n{up:?}\n{down:?}");
    assert_eq!((report.ended, report.decode_errors), (None, 0));
    let latency = report.latency_us.unwrap();
    assert!((40_000..75_000).contains(&latency.p50), "{latency:?}");
    assert!((80_000..110_000).contains(&report.rtt_us), "{} us", report.rtt_us);
    assert!(down.lost > 0 && up.datagrams > 0);
    assert_eq!(report.by_second.iter().map(|second| second.frames).sum::<u32>(), report.frames);
}
