//! Lo que le puede pasar al usuario un mal día, y lo que alguien puede intentar a propósito,
//! contra el servicio entero con el núcleo real y un agente en otro proceso. Nada toca el
//! teclado, el ratón, el portapapeles ni el escritorio: el agente solo anota.
#![cfg(windows)]

mod service_util;

use mirror_core::proto::pairing::PAIR_MAGIC;
use mirror_core::*;
use mirror_host::service::RECEIVED;
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind};
use service_util::*;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn button(down: bool) -> InputEvent {
    InputEvent::Button { button: MouseButton::Left, down, pos: Point { x: 7, y: 7 } }
}

fn key(down: bool) -> InputEvent {
    InputEvent::Key { code: KeyCode::CTRL, down }
}

/// Lo que el agente anotó que haría, sin la hora ni el detalle.
fn done(place: &Place) -> Vec<String> {
    let log = place.log("agente");
    let notes = log.lines().filter_map(|line| line.split("solo anotada: ").nth(1));
    notes.map(|note| note.split(" (tras").next().unwrap_or(note).to_owned()).collect()
}

/// Espera a que lo último que anotó el agente sea eso, y devuelve cuánto tardó.
fn wait_done(place: &Place, last: &str) -> Duration {
    let start = Instant::now();
    while done(place).last().map(String::as_str) != Some(last) {
        assert!(start.elapsed() < LONG, "se esperaba «{last}»: {:#?}", done(place));
        std::thread::sleep(ms(5));
    }
    start.elapsed()
}

/// Cuadros que llegan en un tiempo. Cualquier corte es un fallo.
fn frames_in(phone: &Phone, time: Duration) -> usize {
    phone.forget();
    std::thread::sleep(time);
    let events = phone.events.try_iter().inspect(|event| {
        let cut = matches!(event, Event::Interrupted { .. } | Event::Disconnected { .. });
        assert!(!cut, "{event:?}");
    });
    events.filter(|event| matches!(event, Event::Video { .. })).count()
}

/// Lo que hay en la carpeta donde quedan los archivos que envían los celulares.
fn received(place: &Place) -> Vec<String> {
    let files = std::fs::read_dir(place.folder.join(RECEIVED)).into_iter().flatten();
    files.map(|file| file.unwrap().file_name().into_string().unwrap()).collect()
}

/// Conecta sin pedir nada, como la app cuando solo tiene algo que enviar.
fn visit(phone: &Phone, pc: DeviceId) {
    phone.endpoint.send(Command::Connect { peer: pc, want: SessionWant::default(), view: None });
    phone.find(|event| matches!(event, Event::Connected { .. }).then_some(()));
}

fn send(phone: &Phone, peer: DeviceId, msg: BulkMsg) {
    phone.endpoint.send(Command::Bulk { peer, msg });
}

/// Lo siguiente que dice el PC de un archivo.
fn answer(phone: &Phone) -> BulkMsg {
    phone.find(|event| match event {
        Event::Bulk { msg, .. } => Some(msg),
        Event::Disconnected { .. } => panic!("{event:?}"),
        _ => None,
    })
}

/// Ofrece uno y lo deja a la mitad.
fn half(phone: &Phone, pc: DeviceId, id: u32) {
    send(phone, pc, BulkMsg::Offer { id, name: "video.mp4".into(), size: 200_000 });
    assert_eq!(answer(phone), BulkMsg::Accept { id });
    send(phone, pc, BulkMsg::Chunk { id, offset: 0, data: vec![7; 60_000] });
    assert_eq!(answer(phone), BulkMsg::Progress { id, received: 60_000 });
}

fn watching() -> (Pc, Phone, PeerRecord, IdentitySeed) {
    let pc = Pc::start();
    let (phone, record, seed) = Phone::paired(&pc);
    phone.watch(record.id);
    phone.frame(true);
    (pc, phone, record, seed)
}

// ---------------------------------------------------------------- Un mal día

/// La app muere en mitad de un arrastre y vuelve enseguida: el PC no llega a notar nada.
#[test]
fn si_la_app_muere_con_algo_pulsado_y_vuelve_no_queda_pulsado() {
    let (pc, phone, record, seed) = watching();
    phone.input(record.id, vec![key(true), button(true)]);
    wait_done(&pc.place, "pulsar Left en (7, 7)");
    // Nada de lo que envíe al morir llega.
    phone.endpoint.simulate_cut(true);
    drop(phone);
    let phone = Phone::open(&seed, vec![record.clone()]);
    phone.watch(record.id);
    phone.frame(true);
    wait_done(&pc.place, "soltar todo");
}

#[test]
fn un_corte_corto_y_uno_largo_sueltan_todo_y_no_ejecutan_nada_de_mas() {
    let (pc, phone, record, _) = watching();
    for seconds in [1, 5] {
        phone.input(record.id, vec![key(true), button(true)]);
        wait_done(&pc.place, "pulsar Left en (7, 7)");
        let before = done(&pc.place).len();
        phone.endpoint.simulate_cut(true);
        let cut = Instant::now();
        phone.input(record.id, vec![InputEvent::Text("perdido".into())]);
        if seconds > 1 {
            wait_done(&pc.place, "soltar todo");
            println!("corte de {seconds} s: suelta todo a los {:?}", cut.elapsed());
            assert!(cut.elapsed() < ms(2_000));
            phone.input(record.id, vec![InputEvent::Text("perdido".into())]);
        }
        std::thread::sleep(Duration::from_secs(seconds).saturating_sub(cut.elapsed()));
        phone.forget();
        phone.endpoint.simulate_cut(false);
        let back = Instant::now();
        phone.frame(false);
        println!("corte de {seconds} s: imagen a los {:?} de volver", back.elapsed());
        assert!(back.elapsed() < ms(3_000));
        // Al cabo de un segundo justo puede que ninguno haya llegado a notarlo.
        std::thread::sleep(ms(1_500));
        phone.input(record.id, vec![key(false), button(false), InputEvent::Text("ñ".into())]);
        wait_done(&pc.place, "texto de 1 caracteres");
        let after = done(&pc.place).split_off(before);
        assert!(
            after.iter().filter(|note| *note == "texto de 7 caracteres").count()
                < seconds.min(2) as usize + 1
        );
        if seconds > 1 {
            assert!(!after.iter().any(|note| note == "texto de 7 caracteres"), "{after:#?}");
        }
    }
}

/// Más de medio minuto sin red. Se da por perdida, y al pedirlo otra vez conecta al momento.
#[test]
#[ignore = "tarda 45 segundos"]
fn tras_cuarenta_segundos_sin_red_se_puede_volver() {
    let (pc, phone, record, _) = watching();
    phone.input(record.id, vec![button(true)]);
    wait_done(&pc.place, "pulsar Left en (7, 7)");
    phone.endpoint.simulate_cut(true);
    std::thread::sleep(Duration::from_secs(40));
    phone.endpoint.simulate_cut(false);
    let lost = |event| match event {
        Event::Disconnected { reason, .. } => Some(reason),
        _ => None,
    };
    assert_eq!(phone.find(lost), DisconnectReason::Lost);
    assert!(
        done(&pc.place).ends_with(&["soltar todo".into(), "soltar todo".into()]),
        "{:#?}",
        done(&pc.place)
    );
    phone.forget();
    let asked = Instant::now();
    phone.watch(record.id);
    phone.frame(true);
    println!("imagen a los {:?} de volver a pedirla", asked.elapsed());
    assert!(asked.elapsed() < ms(2_000));
}

/// Se actualiza Slipcast o se cae el servicio: el celular vuelve solo, sin tocar nada.
#[test]
fn si_el_servicio_se_reinicia_el_celular_vuelve_solo() {
    let place = Place::new();
    let port = free_port();
    let console = Console::start(&place, port, &["--sintetico"]);
    let seed = mirror_core::identity::Identity::generate_seed();
    let phone = Phone::open(&seed, Vec::new());
    // Si la interfaz que la pidió se va, la invitación se anula.
    let ui = place.ui();
    phone.endpoint.send(Command::AcceptInvite { text: ui.invite(), cable: false });
    let pc = phone.find(|event| match event {
        Event::PeerUpdated { peer, .. } => Some(peer.id),
        _ => None,
    });
    phone.watch(pc);
    phone.frame(true);
    phone.input(pc, vec![button(true)]);
    wait_done(&place, "pulsar Left en (7, 7)");
    let before = done(&place).len();
    // El emparejamiento se guarda en otro hilo.
    std::thread::sleep(ms(300));
    drop(console);
    let _console = Console::start(&place, port, &["--sintetico"]);
    phone.forget();
    let restarted = Instant::now();
    phone.find(|event| {
        assert!(!matches!(event, Event::Disconnected { .. }), "{event:?}");
        matches!(event, Event::Interrupted { .. }).then_some(())
    });
    phone.frame(true);
    println!("imagen a los {:?} de relanzarlo", restarted.elapsed());
    assert!(restarted.elapsed() < Duration::from_secs(8));
    assert_eq!(done(&place)[before..], ["soltar todo"], "el botón que quedó pulsado");
}

/// Medio video no sirve, y nadie sabría que es medio. Ni cancelando, ni yéndose, ni matando el servicio de golpe.
#[test]
fn de_un_archivo_a_medias_no_queda_nada() {
    let place = Place::new();
    let port = free_port();
    let console = Console::start(&place, port, &["--sintetico"]);
    let ui = place.ui();
    let phone = Phone::open(&identity::Identity::generate_seed(), Vec::new());
    phone.endpoint.send(Command::AcceptInvite { text: ui.invite(), cable: false });
    let pc = phone.find(|event| match event {
        Event::PeerUpdated { peer, newly_paired: true } => Some(peer.id),
        _ => None,
    });
    ui.joined();
    let gone = |how: &str| {
        let deadline = Instant::now() + LONG;
        while !received(&place).is_empty() {
            assert!(Instant::now() < deadline, "{how} deja {:?}", received(&place));
            std::thread::sleep(ms(10));
        }
    };
    visit(&phone, pc);
    half(&phone, pc, PHONE_TRANSFER | 1);
    assert_eq!(received(&place), ["video.mp4"]);
    send(&phone, pc, BulkMsg::Cancel { id: PHONE_TRANSFER | 1 });
    gone("cancelar");

    half(&phone, pc, PHONE_TRANSFER | 2);
    phone.endpoint.send(Command::Disconnect { peer: pc });
    gone("irse");
    phone.find(|event| matches!(event, Event::Disconnected { .. }).then_some(()));

    visit(&phone, pc);
    half(&phone, pc, PHONE_TRANSFER | 3);
    // El emparejamiento se guarda en otro hilo.
    std::thread::sleep(ms(300));
    drop(console);
    gone("matar el servicio");
}

/// El disco estropeó el archivo principal: los emparejamientos siguen ahí.
#[test]
fn con_el_almacen_danado_el_celular_sigue_entrando() {
    let place = Place::new();
    let port = free_port();
    let console = Console::start(&place, port, &["--sintetico"]);
    let mut phone = mirror_sim::Phone::open(None, true).unwrap();
    let pc = phone.pair(&place.ui().invite()).unwrap();
    let plan = mirror_sim::Plan::seconds(1);
    phone.watch(pc, &plan).unwrap();
    std::thread::sleep(ms(300));
    drop(console);
    let file = place.folder.join("slipcast.dat");
    let mut bytes = std::fs::read(&file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..].fill(0);
    std::fs::write(&file, bytes).unwrap();

    let _console = Console::start(&place, port, &["--sintetico"]);
    assert_eq!(place.ui().state().devices.len(), 1, "se perdió el emparejamiento");
    let report = phone.watch(pc, &plan).unwrap();
    assert!(report.pictures > 20 && report.decode_errors == 0, "{report:?}");
}

#[test]
fn dos_celulares_se_turnan_la_imagen() {
    let (pc, first, record, _) = watching();
    let (second, _, _) = Phone::paired(&pc);
    let ended = |event| match event {
        Event::Ctl { msg: CtlMsg::StreamEnded { reason, .. }, .. } => Some(reason),
        Event::Disconnected { .. } => panic!("{event:?}"),
        _ => None,
    };
    second.watch(record.id);
    second.frame(true);
    assert_eq!(first.find(ended), StreamEndReason::StoppedLocally);
    assert_eq!(frames_in(&first, ms(300)), 0, "solo lo ve el último que entró");
    assert!(frames_in(&second, ms(500)) > 20);

    // Quien no mira no maneja, aunque siga conectado.
    first.input(record.id, vec![InputEvent::Text("a".into())]);
    second.input(record.id, vec![InputEvent::Text("bb".into())]);
    wait_done(&pc.place, "texto de 2 caracteres");
    assert!(!done(&pc.place).contains(&"texto de 1 caracteres".to_owned()));

    // Se la quitan el uno al otro una y otra vez.
    let view = || CtlMsg::StartView(ViewRequest::new(StreamKind::PcScreen));
    for _ in 0..10 {
        first.ctl(record.id, view());
        second.ctl(record.id, view());
    }
    // Cada uno habla por su sesión: el último en llegar no es siempre el último en pedir.
    std::thread::sleep(ms(500));
    let seen = [&first, &second].map(|phone| frames_in(phone, ms(500)));
    assert!(seen.iter().filter(|frames| **frames > 20).count() == 1 && seen.contains(&0), "{seen:?}");

    // Al irse uno, el otro la recupera con solo pedirla.
    second.endpoint.send(Command::Disconnect { peer: record.id });
    std::thread::sleep(ms(200));
    first.ctl(record.id, view());
    assert!(frames_in(&first, ms(800)) > 20);
}

#[test]
fn cambiar_de_calidad_diez_veces_seguidas_acaba_en_la_ultima() {
    let (pc, phone, record, _) = watching();
    let agent = agents();
    let qualities = [Quality::Sharp, Quality::Speed, Quality::Auto];
    let view = |i: usize| ViewRequest {
        quality: qualities[i % 3],
        max_fps: [60, 120, 30][i % 3],
        max_width: 1920 - 128 * (i as u16 % 4),
        ..ViewRequest::new(StreamKind::PcScreen)
    };
    phone.forget();
    let asked = Instant::now();
    (0..10).for_each(|i| phone.ctl(record.id, CtlMsg::StartView(view(i))));
    // El último: calidad nítida, 60 cuadros y 1792 de ancho.
    let expected = (1792, 1008, 60);
    let mut size = None;
    let packet = phone.find(|event| match event {
        Event::Ctl { msg: CtlMsg::StreamInfo(info), .. } => {
            size = Some((info.width, info.height, info.fps));
            None
        }
        Event::Video { packet, .. } => (size == Some(expected) && packet.keyframe).then_some(packet),
        _ => None,
    });
    println!("la última calidad se ve a los {:?}", asked.elapsed());
    assert!(asked.elapsed() < ms(3_000));
    let mut decoder = openh264::decoder::Decoder::new().unwrap();
    let picture = decoder.decode(&packet.data).unwrap().map(|p| openh264::formats::YUVSource::dimensions(&p));
    assert_eq!(picture, Some((1792, 1008)));
    assert!(frames_in(&phone, ms(1_000)) > 50);
    assert_eq!(agents(), agent, "el agente se cayó por el camino");
    drop(pc);
}

/// La primera vez el PC no sabe qué da la red y la atasca un momento. Las siguientes, sí.
#[test]
fn una_red_lenta_solo_se_atasca_la_primera_vez() {
    let pc = Pc::start();
    let ui = pc.place.ui();
    let mut phone = mirror_sim::Phone::open(None, true).unwrap();
    let id = phone.pair(&ui.invite()).unwrap();
    let conditions =
        mirror_sim::middle::Conditions { rtt: ms(40), bps: Some(6_000_000), ..Default::default() };
    let mut dropped = Vec::new();
    for seconds in [8, 3] {
        let before = phone.through(id, conditions).unwrap().traffic()[1].dropped;
        let report = phone.watch(id, &mirror_sim::Plan::seconds(seconds)).unwrap();
        let after = phone.through(id, conditions).unwrap().traffic()[1].dropped;
        println!(
            "primer cuadro a los {:?} ms, hueco máximo {:.0} ms, {} datagramas que no cabían",
            report.first_frame_ms,
            report.longest_gap_ms,
            after - before
        );
        assert_eq!((report.decode_errors, report.interruptions), (0, 0));
        dropped.push(after - before);
        // Que se vacíe la cola.
        std::thread::sleep(ms(700));
    }
    assert!(dropped[1] <= dropped[0] / 4, "{dropped:?}");
}

/// Si muere el agente con un botón pulsado, el que lo sustituye lo suelta.
#[test]
fn si_muere_el_agente_el_siguiente_suelta_lo_pulsado() {
    let (pc, phone, record, _) = watching();
    phone.input(record.id, vec![button(true)]);
    wait_done(&pc.place, "pulsar Left en (7, 7)");
    for _ in 0..2 {
        let [agent] = agents()[..] else { panic!("{:?}", agents()) };
        let before = done(&pc.place).len();
        assert!(kill(agent));
        phone.forget();
        phone.frame(true);
        assert_eq!(done(&pc.place)[before..], ["soltar todo"]);
    }
}

// ---------------------------------------------------------------- A propósito

/// Alguien de la misma red sin emparejar, que ve pasar el tráfico: sabe los identificadores
/// de los dos equipos, que viajan a la vista.
#[test]
fn un_extrano_no_consigue_ni_una_respuesta_ni_estorbar() {
    let pc = Pc::start();
    let (phone, record, seed) = Phone::paired(&pc);
    let to = record.known_addrs[0];
    let me = identity::Identity::from_seed(&seed).id();
    phone.watch(record.id);
    phone.frame(true);
    // También con una invitación abierta.
    let ui = pc.place.ui();
    ui.invite();

    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    stranger.set_nonblocking(true).unwrap();
    let hello = |from: DeviceId, key: u8| {
        let signal = Signal { ts_ms: clock::unix_ms(), msg_id: u64::from(key), body: SignalBody::Probe };
        crypto::seal(&[key; 32], from, record.id, &signal)
    };
    let mut kinds: Vec<Vec<u8>> = vec![
        hello(me, 1),
        hello(DeviceId([9; 16]), 2),
        hello(record.id, 3),
        [&[PAIR_MAGIC, 1][..], &[0; 200]].concat(),
        stun::binding_request(&[7; 12]).to_vec(),
        vec![0xF5],
        vec![0xF6],
        vec![0x80; 1_400],
        vec![0; 60_000],
    ];
    kinds.extend((0..=255u8).map(|first| [&[first][..], &[0xA5; 70]].concat()));
    phone.forget();
    let start = Instant::now();
    let mut sent = 0;
    while start.elapsed() < Duration::from_secs(3) {
        for datagram in &kinds {
            sent += usize::from(stranger.send_to(datagram, to).is_ok());
        }
        std::thread::sleep(ms(1));
    }
    let answer = stranger.recv_from(&mut [0; 2_000]).map(|(len, _)| len);
    assert!(answer.is_err(), "contestó a un extraño con {answer:?} bytes");
    let mut frames = 0;
    for event in phone.events.try_iter() {
        assert!(!matches!(event, Event::Interrupted { .. } | Event::Disconnected { .. }), "{event:?}");
        frames += usize::from(matches!(event, Event::Video { .. }));
    }
    println!("{sent} datagramas hostiles; {frames} cuadros mientras tanto");
    assert!(sent > 10_000 && frames > 150);
    phone.input(record.id, vec![InputEvent::Text("ñ".into())]);
    wait_done(&pc.place, "texto de 1 caracteres");

    // La invitación sigue valiendo: la basura no gasta sus intentos.
    let other = Phone::open(&identity::Identity::generate_seed(), Vec::new());
    let text = ui.invite();
    (0..20).for_each(|_| _ = stranger.send_to(&kinds[3], to));
    other.endpoint.send(Command::AcceptInvite { text, cable: false });
    other.find(|event| match event {
        Event::PeerUpdated { newly_paired: true, .. } => Some(()),
        Event::PairingFailed { reason } => panic!("{reason}"),
        _ => None,
    });
}

/// Un celular emparejado, pero averiado o robado: nada de lo que mande puede tumbar el
/// servicio ni al agente.
#[test]
fn un_celular_emparejado_que_manda_disparates_no_rompe_nada() {
    let pc = Pc::start();
    let (phone, record, _) = Phone::paired(&pc);
    let (peer, agent) = (record.id, agents());
    let absurd = ViewRequest {
        codecs: Vec::new(),
        max_width: 0,
        max_height: 0,
        max_fps: 0,
        monitor: 255,
        ..ViewRequest::new(StreamKind::PcScreen)
    };
    let want = SessionWant { view_pc: true, view_phone: true };
    phone.endpoint.send(Command::Connect { peer, want, view: Some(absurd.clone()) });
    phone.frame(true);
    let long = |len: usize| "ñ".repeat(len);
    let shape =
        CursorShape { id: 0, width: u16::MAX, height: u16::MAX, hot_x: 9, hot_y: 9, rgba: vec![1; 3] };
    let monitor = MonitorInfo { index: 9, name: long(50), width: 0, height: 0, refresh_hz: 0, primary: true };
    let info = StreamInfo {
        stream: StreamKind::PhoneScreen,
        codec: Codec::Hevc,
        width: 0,
        height: 0,
        fps: 0,
        source_width: 0,
        source_height: 0,
        monitor: 200,
    };
    let state = PhoneState { battery: 255, ..Default::default() };
    let many_codecs = ViewRequest { codecs: vec![Codec::Hevc; 100_000], max_width: 1, ..absurd.clone() };
    let messages = [
        CtlMsg::StartView(ViewRequest { max_width: 65_535, max_height: 1, max_fps: 255, ..absurd.clone() }),
        CtlMsg::StartView(ViewRequest { stream: StreamKind::PhoneScreen, ..absurd.clone() }),
        CtlMsg::StopView { stream: StreamKind::PhoneScreen },
        CtlMsg::StreamInfo(info),
        CtlMsg::StreamInfo(StreamInfo { stream: StreamKind::PcScreen, ..info }),
        CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::Failed },
        CtlMsg::StreamEnded { stream: StreamKind::PhoneScreen, reason: StreamEndReason::Failed },
        CtlMsg::CursorShape(shape),
        CtlMsg::Clipboard { text: long(1_000_000) },
        CtlMsg::TypeText { text: "\u{0}\u{7}\r\n\t".repeat(1_000) },
        CtlMsg::Monitors(vec![monitor; 1_000]),
        CtlMsg::Desktop(DesktopState { secure: true, locked: true, user_session: false }),
        CtlMsg::SetAudio { enabled: true },
        CtlMsg::SecureAttention,
        CtlMsg::Power { action: PowerAction::Lock, force: true },
        CtlMsg::PowerCountdown { action: PowerAction::Shutdown, seconds: 0 },
        CtlMsg::CancelPower,
        CtlMsg::Remember { name: long(100_000), macs: vec![[0; 6]; 9_000], cloud_url: Some(long(9_000)) },
        CtlMsg::StartView(many_codecs),
    ];
    for msg in messages {
        phone.ctl(peer, msg);
    }
    (0..2_000).for_each(|_| phone.ctl(peer, CtlMsg::Phone(state)));
    let bulk = [
        BulkMsg::Offer { id: 0, name: r"..\..\Windows\x".into(), size: u64::MAX },
        BulkMsg::Accept { id: u32::MAX },
        BulkMsg::Chunk { id: 0, offset: u64::MAX, data: vec![1; 60_000] },
        BulkMsg::Progress { id: 0, received: u64::MAX },
        BulkMsg::Done { id: 0 },
        BulkMsg::Cancel { id: 0 },
        BulkMsg::Refuse { id: 7 },
        BulkMsg::Chunk { id: PHONE_TRANSFER, offset: u64::MAX, data: vec![1; 60_000] },
        BulkMsg::Progress { id: PHONE_TRANSFER, received: u64::MAX },
        BulkMsg::Declined { id: PHONE_TRANSFER, why: Declined::NoSpace },
        BulkMsg::Offer { id: u32::MAX, name: String::new(), size: u64::MAX },
        BulkMsg::Done { id: u32::MAX },
    ];
    bulk.into_iter().for_each(|msg| phone.endpoint.send(Command::Bulk { peer, msg }));
    let events = |i: u16| {
        vec![
            InputEvent::Key { code: KeyCode(i.wrapping_mul(257)), down: i.is_multiple_of(2) },
            InputEvent::Wheel { dx: i16::MIN, dy: i16::MAX },
            InputEvent::Touch { id: i as u8, phase: TouchPhase::Cancel, pos: Point { x: i, y: u16::MAX } },
            InputEvent::Text(long(i as usize % 40)),
            InputEvent::Global(GlobalAction::PowerMenu),
        ]
    };
    (0..1_000).for_each(|i| phone.input(peer, events(i)));
    for i in 0..5_000u16 {
        phone.endpoint.send(Command::Pointer { peer, pos: Point { x: i, y: i } });
    }
    let finger = TouchPoint { id: 255, pos: Point::default() };
    phone.endpoint.send(Command::TouchMove { peer, touches: Vec::new() });
    phone.endpoint.send(Command::TouchMove { peer, touches: vec![finger; 100] });
    let report =
        RxReport { last_frame: u32::MAX, network_us: u32::MAX, total_us: u32::MAX, ..Default::default() };
    phone.endpoint.send(Command::Report { peer, report });
    for frame_id in 0..30u32 {
        let packet = VideoPacket {
            frame_id: frame_id.wrapping_mul(0x4000_0001),
            codec: Codec::Hevc,
            keyframe: frame_id % 7 == 0,
            recovery: true,
            capture_us: u64::MAX,
            encoded_us: 0,
            data: vec![0; 40_000],
        };
        phone.endpoint.send(Command::Video { peer, stream: StreamKind::PhoneScreen, packet });
    }
    let candidate = IceCandidate { addr: "0.0.0.0:0".parse().unwrap(), kind: CandidateKind::Relay };
    let reason = RejectReason::Busy;
    for body in [
        SignalBody::Candidate { session: 1, candidate },
        SignalBody::Reject { session: 1, reason },
        SignalBody::CallAck { call: 1 },
        SignalBody::PowerAck { request: 1, result: PowerResult::Failed },
        SignalBody::WakeAck { request: 1, sent: true },
        SignalBody::Wake { target: record.id, macs: vec![[0; 6]; 20] },
        SignalBody::CancelPower,
        SignalBody::IntroduceAck { request: 1 },
        SignalBody::Introduce { friends: Vec::new() },
        SignalBody::Here { kind: DeviceKind::Pc, name: "x".repeat(500), addrs: vec![candidate.addr; 20] },
    ] {
        phone.endpoint.send(Command::Signal { peer, body });
    }

    // Después de todo eso, atiende con normalidad.
    phone.input(peer, vec![InputEvent::Text("x".repeat(77))]);
    wait_done(&pc.place, "texto de 77 caracteres");
    phone.ctl(peer, CtlMsg::StartView(ViewRequest::new(StreamKind::PcScreen)));
    let info = phone.find(|event| match event {
        Event::Ctl { msg: CtlMsg::StreamInfo(info), .. } => (info.width == 1920).then_some(info),
        Event::Disconnected { .. } => panic!("{event:?}"),
        _ => None,
    });
    assert_eq!((info.height, info.fps), (1080, 60));
    assert!(frames_in(&phone, ms(1_000)) > 50);
    assert_eq!(agents(), agent, "el agente se cayó");
    let state = pc.place.ui().state();
    assert!(state.devices[0].name.chars().count() <= 64 && state.devices[0].viewing_pc, "{state:?}");
    // Y al revés: el que se despide porque sí no deja nada a medias.
    phone.endpoint.send(Command::Signal { peer, body: SignalBody::Unpair });
    pc.place.ui().until(|state| state.devices.is_empty().then_some(()));
}

/// Lo que puede intentar con los archivos un celular averiado o robado. Sus archivos caben en la carpeta de la persona, y
/// nada más.
#[test]
fn un_celular_que_ofrece_disparates_no_llena_el_pc() {
    let pc = Pc::start();
    let (phone, record, _) = Phone::paired(&pc);
    let peer = record.id;
    visit(&phone, peer);
    let gift = |n: u32| PHONE_TRANSFER | n;
    let offer = |id, size| BulkMsg::Offer { id, name: r"..\..\Windows\x.dll".into(), size };

    // Con los números del PC no se sabría de cuál habla después.
    for msg in [offer(7, 1), BulkMsg::Text { id: 7, text: "a".into() }] {
        send(&phone, peer, msg);
        assert_eq!(answer(&phone), BulkMsg::Refuse { id: 7 });
    }
    send(&phone, peer, offer(gift(1), u64::MAX));
    assert_eq!(answer(&phone), BulkMsg::Declined { id: gift(1), why: Declined::NoSpace });
    // Datos de algo que nadie ofreció, y de algo que todavía no se ha aceptado.
    let data = |id| BulkMsg::Chunk { id, offset: 0, data: vec![1; 9] };
    send(&phone, peer, data(gift(99)));
    send(&phone, peer, BulkMsg::Offer { id: gift(2), name: "pronto.txt".into(), size: 9 });
    send(&phone, peer, data(gift(2)));
    let first = answer(&phone);
    // Si dio tiempo a abrirlo, llegó bien; si no, es que se adelantó.
    assert!([BulkMsg::Cancel { id: gift(2) }, BulkMsg::Accept { id: gift(2) }].contains(&first), "{first:?}");
    send(&phone, peer, BulkMsg::OfferApp { id: gift(3), version: "9.0.0".into(), size: 5 });
    phone.find(|event| {
        matches!(event, Event::Bulk { msg, .. } if msg == BulkMsg::Refuse { id: gift(3) }).then_some(())
    });
    let long = "ñ".repeat(MAX_SHARED_TEXT / 2 + 1);
    send(&phone, peer, BulkMsg::Text { id: gift(4), text: long });
    assert_eq!(answer(&phone), BulkMsg::Refuse { id: gift(4) });

    // Muchos a la vez: unos cuantos se aceptan, y a los demás se les dice por qué no.
    (100..500).for_each(|n| send(&phone, peer, offer(gift(n), 50)));
    let (mut accepted, mut declined) = (Vec::new(), 0);
    while accepted.len() + declined < 400 {
        match answer(&phone) {
            BulkMsg::Accept { id } => accepted.push(id),
            BulkMsg::Declined { why: Declined::TooMany, .. } => declined += 1,
            other => panic!("{other:?}"),
        }
    }
    println!("{} aceptados de golpe, {declined} no", accepted.len());
    assert!((1..=32).contains(&accepted.len()));
    // Ofrecer y arrepentirse sin parar.
    for n in 1_000..1_300 {
        send(&phone, peer, offer(gift(n), 50));
        send(&phone, peer, BulkMsg::Cancel { id: gift(n) });
    }
    accepted.into_iter().for_each(|id| send(&phone, peer, BulkMsg::Cancel { id }));

    // Después de todo eso, uno normal llega, y de los demás no queda nada.
    let last = gift(5_000);
    send(&phone, peer, BulkMsg::Offer { id: last, name: "bien.txt".into(), size: 9 });
    let about = |id| {
        phone.find(|event| match event {
            Event::Bulk {
                msg: BulkMsg::Accept { id: sent } | BulkMsg::Progress { id: sent, .. }, ..
            } if sent == id => Some(()),
            _ => None,
        })
    };
    about(last);
    send(&phone, peer, data(last));
    about(last);
    let deadline = Instant::now() + LONG;
    while !received(&pc.place).iter().all(|name| ["bien.txt", "pronto.txt"].contains(&name.as_str())) {
        assert!(Instant::now() < deadline, "{:?}", received(&pc.place));
        std::thread::sleep(ms(20));
    }
    assert!(received(&pc.place).contains(&"bien.txt".to_owned()));
    let outside = std::fs::read_dir(&pc.place.folder).unwrap().map(|file| file.unwrap().file_name());
    assert!(!outside.into_iter().any(|name| name.to_string_lossy().contains("x.dll")));
}

/// Un programa se conecta a la tubería de la interfaz, pide ver el celular y no lee nada.
#[test]
fn una_interfaz_que_no_lee_no_estorba_a_las_demas() {
    let place = Place::new();
    let console = Console::start(&place, 0, &["--sintetico"]);
    let ui = place.ui();
    let mut phone = mirror_sim::Phone::open(None, true).unwrap();
    phone.pair(&ui.invite()).unwrap();
    let id = ui.first_device();
    let stuck = place.ui();
    stuck.ask(UiRequest::Subscribe);
    stuck.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
    let showing = std::thread::spawn(move || (phone.show(Duration::from_secs(8)).unwrap(), phone));
    // Mientras, otras entran y salen, y algunas mandan basura.
    let before = private_bytes(console.pid());
    let start = Instant::now();
    let (mut slowest, mut rounds) = (Duration::ZERO, 0);
    while start.elapsed() < Duration::from_secs(5) {
        let asked = Instant::now();
        let other = place.ui();
        other.state();
        slowest = slowest.max(asked.elapsed());
        other.pipe.close();
        std::fs::OpenOptions::new().write(true).open(&place.ui_pipe).map(drop).unwrap_or_default();
        rounds += 1;
        std::thread::sleep(ms(20));
    }
    let after = private_bytes(console.pid());
    println!(
        "{rounds} interfaces, la más lenta {slowest:?}; memoria {} -> {} KB",
        before / 1024,
        after / 1024
    );
    assert!(rounds > 50 && slowest < ms(500), "{rounds} vueltas, la peor de {slowest:?}");
    assert!(after < before + 40 * 1024 * 1024, "{before} -> {after}");
    drop(stuck);
    let (shown, _) = showing.join().unwrap();
    println!("{} cuadros, {} claves", shown.frames, shown.keyframes);
    // La interfaz que lo pidió se fue, así que el PC lo despide.
    assert_eq!(shown.ended, Some(DisconnectReason::Remote));
}

/// Memoria en KB, hilos e identificadores abiertos.
fn usage(pid: u32) -> (usize, u32, u32) {
    (private_bytes(pid) / 1024, threads(pid), handles(pid))
}

/// Entrar, salir, abrir el celular desde el PC, mandarle algo y cerrar la ventana, una y otra vez. Con
/// `MIRROR_VUELTAS` dura más.
#[test]
#[ignore = "tarda minutos"]
fn cientos_de_visitas_no_dejan_nada_abierto() {
    let rounds = std::env::var("MIRROR_VUELTAS").ok().and_then(|rounds| rounds.parse().ok()).unwrap_or(300);
    let place = Place::new();
    let console = Console::start(&place, 0, &["--sintetico"]);
    let file = place.folder.join("archivo.bin");
    let mut ui = place.ui();
    std::fs::write(&file, vec![5; 200_000]).unwrap();
    let seed = identity::Identity::generate_seed();
    let phone = Phone::open(&seed, Vec::new());
    phone.endpoint.send(Command::AcceptInvite { text: ui.invite(), cable: false });
    let record = phone.find(|event| match event {
        Event::PeerUpdated { peer, newly_paired: true } => Some(peer),
        _ => None,
    });
    let id = ui.first_device();
    let mut app = App { phone, seed, record, showing: false, frame_id: 0, back_at: None };
    let agent = console.agent();
    let mut before = None;
    for round in 0..rounds {
        // Las primeras vueltas llenan lo que se guarda para siempre.
        if round == rounds / 5 {
            before = Some((usage(console.pid()), usage(agent)));
        }
        app.phone.watch(app.record.id);
        app.phone.frame(true);
        if round % 3 == 0 {
            ui.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
            ui.ask(UiRequest::SendFile { id, path: file.to_string_lossy().into_owned() });
            let seen = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let (mut frame, mut sent) = (false, false);
                    ui.find(|event| {
                        match event {
                            UiEvent::PhoneFrame { .. } => frame = true,
                            UiEvent::FileProgress { sent: done, size, failed, .. } => {
                                assert!(!failed, "vuelta {round}");
                                sent |= done == size;
                            }
                            _ => {}
                        }
                        (frame && sent).then_some(())
                    });
                    seen.store(true, std::sync::atomic::Ordering::Relaxed);
                });
                while !seen.load(std::sync::atomic::Ordering::Relaxed) {
                    app.live();
                    std::thread::sleep(ms(5));
                }
            });
            ui.ask(UiRequest::ClosePhone { id });
            ui.pipe.close();
            ui = place.ui();
        }
        app.send(|peer| Command::Disconnect { peer });
        app.phone.find(|event| matches!(event, Event::Disconnected { .. }).then_some(()));
        app.showing = false;
    }
    drop(app);
    std::thread::sleep(ms(1_500));
    let before = before.unwrap();
    let after = (usage(console.pid()), usage(agent));
    println!(
        "{rounds} vueltas; KB, hilos e identificadores del servicio y del agente:\n{before:?}\n{after:?}"
    );
    assert_eq!(console.agent(), agent, "el agente se cayó");
    for ((memory, threads, handles), after) in [(before.0, after.0), (before.1, after.1)] {
        assert!(after.0 < memory + 8 * 1024, "se queda con memoria");
        assert!(after.1 <= threads + 2, "se queda con hilos");
        assert!(after.2 <= handles + 15, "se queda con identificadores");
    }
}

// ---------------------------------------------------------------- Todo a la vez

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Un celular con la app abierta: contesta a las llamadas, manda su pantalla si se la piden y
/// acepta los archivos.
struct App {
    phone: Phone,
    seed: IdentitySeed,
    record: PeerRecord,
    showing: bool,
    frame_id: u32,
    back_at: Option<Instant>,
}

impl App {
    fn send(&self, command: impl FnOnce(DeviceId) -> Command) {
        self.phone.endpoint.send(command(self.record.id));
    }

    fn live(&mut self) {
        if self.back_at.is_some_and(|at| at <= Instant::now()) {
            self.back_at = None;
            self.phone.endpoint.simulate_cut(false);
        }
        for event in self.phone.events.try_iter() {
            let peer = self.record.id;
            let answer = match event {
                Event::Signal { body: SignalBody::Call { want }, .. } => {
                    Command::Connect { peer, want, view: None }
                }
                Event::Ctl { msg: CtlMsg::StartView(_), .. } => {
                    self.showing = true;
                    continue;
                }
                Event::Ctl { msg: CtlMsg::StopView { .. }, .. } | Event::Disconnected { .. } => {
                    self.showing = false;
                    continue;
                }
                Event::Bulk { msg: BulkMsg::Offer { id, .. }, .. } => {
                    Command::Bulk { peer, msg: BulkMsg::Accept { id } }
                }
                Event::Bulk { msg: BulkMsg::Chunk { id, offset, data }, .. } => {
                    let received = offset + data.len() as u64;
                    Command::Bulk { peer, msg: BulkMsg::Progress { id, received } }
                }
                _ => continue,
            };
            self.phone.endpoint.send(answer);
        }
        if self.showing {
            self.frame_id += 1;
            let now = clock::mono_us();
            let packet = VideoPacket {
                frame_id: self.frame_id,
                codec: Codec::H264,
                keyframe: true,
                recovery: false,
                capture_us: now,
                encoded_us: now,
                data: vec![7; 5_000],
            };
            self.send(|peer| Command::Video { peer, stream: StreamKind::PhoneScreen, packet });
        }
    }

    fn act(&mut self, dice: &mut Dice) {
        let view = ViewRequest {
            max_fps: [0, 30, 60, 120][dice.below(4) as usize],
            max_width: [640, 1280, 1920][dice.below(3) as usize],
            quality: [Quality::Auto, Quality::Speed, Quality::Sharp][dice.below(3) as usize],
            codecs: vec![[Codec::H264, Codec::Hevc][dice.below(2) as usize]],
            ..ViewRequest::new(StreamKind::PcScreen)
        };
        let down = dice.below(2) == 0;
        match dice.below(18) {
            16 => {
                let id = PHONE_TRANSFER | (1 + dice.below(4) as u32);
                let data = vec![5; [0, 9, 40_000][dice.below(3) as usize]];
                let size = data.len() as u64;
                for msg in [
                    BulkMsg::Offer { id, name: "de la app.bin".into(), size },
                    BulkMsg::Chunk { id, offset: 0, data },
                    BulkMsg::Done { id },
                ] {
                    self.send(|peer| Command::Bulk { peer, msg });
                    // A veces se adelanta a que lo acepten.
                    std::thread::sleep(ms(dice.below(15)));
                }
            }
            17 => {
                let msg = BulkMsg::Text { id: PHONE_TRANSFER | 9, text: "copiado".into() };
                self.send(|peer| Command::Bulk { peer, msg });
            }
            0..=2 => {
                let want = SessionWant { view_pc: true, view_phone: false };
                self.send(|peer| Command::Connect { peer, want, view: Some(view) });
            }
            3 => self.send(|peer| Command::Disconnect { peer }),
            4 => self.phone.ctl(self.record.id, CtlMsg::StartView(view)),
            5 => self.phone.ctl(self.record.id, CtlMsg::StopView { stream: StreamKind::PcScreen }),
            6 | 7 => self.phone.input(self.record.id, vec![button(down), key(!down)]),
            8 => (0..50).for_each(|x| self.send(|peer| Command::Pointer { peer, pos: Point { x, y: x } })),
            9 => {
                self.phone.endpoint.simulate_cut(true);
                self.back_at = Some(Instant::now() + ms(50 + dice.below(2_500)));
            }
            10 => {
                // La app muere, a veces sin que nada de lo que envíe llegue, y se vuelve a abrir.
                self.phone.endpoint.simulate_cut(down);
                self.phone = Phone::open(&self.seed, vec![self.record.clone()]);
                (self.showing, self.back_at) = (false, None);
            }
            11 => self.phone.ctl(self.record.id, CtlMsg::Clipboard { text: "copiado".repeat(500) }),
            12 => self.phone.ctl(self.record.id, CtlMsg::TypeText { text: "texto ".repeat(300) }),
            13 => self.phone.ctl(self.record.id, CtlMsg::SetAudio { enabled: down }),
            14 => {
                let msg = CtlMsg::Power { action: PowerAction::Lock, force: false };
                self.phone.ctl(self.record.id, if down { msg } else { CtlMsg::CancelPower });
            }
            _ => self.send(|peer| Command::RequestKeyframe { peer, stream: StreamKind::PcScreen }),
        }
    }
}

/// Dos celulares, dos interfaces y un agente que se muere, todos a la vez y sin orden. Con
/// `MIRROR_SEMILLA` se repite una partida; con `MIRROR_SEGUNDOS` dura más.
#[test]
#[ignore = "tarda un minuto"]
fn todo_a_la_vez_y_sin_orden() {
    let number = |name: &str| std::env::var(name).ok().and_then(|value| value.parse::<u64>().ok());
    let seed = number("MIRROR_SEMILLA").unwrap_or(0xE1);
    let lasting = Duration::from_secs(number("MIRROR_SEGUNDOS").unwrap_or(60));
    let place = Place::new();
    let mut console = Console::start(&place, 0, &["--sintetico"]);
    let file = place.folder.join("archivo.bin");
    let ui = place.ui();
    std::fs::write(&file, vec![5; 300_000]).unwrap();
    let mut apps: Vec<App> = (0..2)
        .map(|_| {
            let seed = identity::Identity::generate_seed();
            let phone = Phone::open(&seed, Vec::new());
            phone.endpoint.send(Command::AcceptInvite { text: ui.invite(), cable: false });
            let record = phone.find(|event| match event {
                Event::PeerUpdated { peer, newly_paired: true } => Some(peer),
                _ => None,
            });
            ui.joined();
            App { phone, seed, record, showing: false, frame_id: 0, back_at: None }
        })
        .collect();
    let ids: Vec<DeviceId> = ui.until(|state| {
        (state.devices.len() == 2).then(|| state.devices.iter().map(|device| device.id).collect())
    });
    let before = usage(console.pid());

    // Las interfaces leen en su propio hilo, y a veces se van sin despedirse.
    let open = || {
        let ui = place.ui();
        ui.ask(UiRequest::Subscribe);
        let pipe = ui.pipe.clone();
        std::thread::spawn(move || while pipe.read::<UiEvent>(&mut Vec::new()).is_ok() {});
        ui
    };
    let mut uis = [open(), open()];
    let mut dice = Dice(seed * 2 + 1);
    let start = Instant::now();
    let mut acts = 0;
    while start.elapsed() < lasting {
        acts += 1;
        let who = dice.below(2) as usize;
        let (which, id) = (dice.below(2) as usize, ids[who]);
        let down = dice.below(2) == 0;
        match dice.below(20) {
            0..=11 => apps[who].act(&mut dice),
            12 => {
                uis[which].ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
            }
            13 => uis[which].ask(UiRequest::ClosePhone { id }),
            14 => uis[which].ask(UiRequest::PhoneInput { id, events: vec![button(down)] }),
            15 => {
                let settings = Settings { allow_control: down, share_audio: !down, ..Default::default() };
                uis[which].ask(UiRequest::SetSettings(settings));
            }
            16 => uis[which].ask(UiRequest::EndSession { id }),
            17 => {
                uis[which].ask(UiRequest::SendFile { id, path: file.to_string_lossy().into_owned() });
                uis[which].ask(UiRequest::CancelFile { transfer: dice.below(40) as u32 });
            }
            18 => {
                let door = UiRequest::BeginPairing { cable: dice.below(2) == 0 };
                uis[which].ask(if down { door } else { UiRequest::Diagnostics });
                if dice.below(3) == 0 {
                    uis[which].pipe.close();
                    uis[which] = open();
                }
            }
            _ if dice.below(8) == 0 => children(console.pid()).into_iter().for_each(|agent| _ = kill(agent)),
            _ => {}
        }
        let until = Instant::now() + ms(dice.below(120));
        while Instant::now() < until {
            apps.iter_mut().for_each(App::live);
            std::thread::sleep(ms(8));
        }
    }

    // Después de la tormenta, cada uno puede ver y manejar, y la interfaz ve a los dos.
    assert!(console.is_running(), "el servicio se cayó");
    uis[0].ask(UiRequest::SetSettings(Settings::default()));
    for app in &mut apps {
        app.phone = Phone::open(&app.seed, vec![app.record.clone()]);
        let (phone, pc) = (&app.phone, app.record.id);
        phone.watch(pc);
        phone.frame(true);
        let text = format!("fin{}", "x".repeat(dice.below(900) as usize));
        let note = format!("texto de {} caracteres", text.len());
        phone.input(pc, vec![InputEvent::Text(text)]);
        place.wait_log("agente", &note);
        assert!(frames_in(phone, ms(500)) > 15);
        phone.endpoint.send(Command::Disconnect { peer: pc });
    }
    drop(apps);
    std::thread::sleep(ms(1_500));
    let after = usage(console.pid());
    println!("semilla {seed}: {acts} acciones; KB, hilos e identificadores de {before:?} a {after:?}");
    let log = place.log("servicio") + &place.log("agente");
    let bad: Vec<&str> =
        log.lines().filter(|line| line.contains("pánico") || line.contains("ERROR")).collect();
    assert!(bad.is_empty(), "{bad:#?}");
    assert!(after.0 < before.0 + 10 * 1024 && after.1 <= before.1 + 4, "{before:?} -> {after:?}");
    assert!(after.2 < before.2 + 60, "{before:?} -> {after:?}");
}
