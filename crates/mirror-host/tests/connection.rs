//! El servicio entero con el núcleo de verdad y un celular que es otro núcleo, todo por
//! 127.0.0.1. Como en `service.rs`, nada toca el equipo.
#![cfg(windows)]

mod service_util;

use mirror_core::*;
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use service_util::*;
use std::time::{Duration, Instant};

/// Con el equipo libre todo esto tarda menos de medio segundo; ocupado, bastante más.
const PROMPT: Duration = Duration::from_secs(3);

#[test]
fn empareja_mira_y_sigue_mirando_pase_lo_que_pase() {
    let mut pc = Pc::start();
    let (phone, record, seed) = Phone::paired(&pc);
    let asked = Instant::now();
    phone.watch(record.id);
    phone.frame(true);
    println!("primer cuadro a los {:?}", asked.elapsed());
    assert!(asked.elapsed() < PROMPT);
    (0..30).for_each(|_| _ = phone.frame(false));

    // El agente se cae: la conexión ni se entera.
    let [agent] = agents()[..] else { panic!("{:?}", agents()) };
    phone.events.try_iter().for_each(drop);
    kill(agent);
    let killed = Instant::now();
    phone.find(|event| match event {
        Event::Interrupted { .. } | Event::Disconnected { .. } => panic!("se notó: {event:?}"),
        Event::Video { packet, .. } => packet.keyframe.then_some(()),
        _ => None,
    });
    println!("tras matar al agente, imagen a los {:?}", killed.elapsed());

    // Se corta la red dos segundos y medio.
    phone.endpoint.simulate_cut(true);
    phone.find(|event| matches!(event, Event::Interrupted { .. }).then_some(()));
    std::thread::sleep(Duration::from_millis(1500));
    phone.endpoint.simulate_cut(false);
    let back = Instant::now();
    phone.frame(true);
    println!("al volver la red, imagen a los {:?}", back.elapsed());
    assert!(back.elapsed() < PROMPT);

    // La app se cierra de golpe y se vuelve a abrir: la sesión vieja sigue pareciendo viva.
    phone.endpoint.simulate_cut(true);
    let again = Phone::open(&seed, vec![record.clone()]);
    let reopened = Instant::now();
    again.watch(record.id);
    again.frame(true);
    println!("al reabrir la app, imagen a los {:?}", reopened.elapsed());
    assert!(reopened.elapsed() < PROMPT);

    pc.stop();
    let reason = again.find(|event| match event {
        Event::Disconnected { reason, .. } => Some(reason),
        _ => None,
    });
    assert_eq!(reason, DisconnectReason::Remote, "el PC se despide");
}

#[test]
fn el_pc_llama_al_celular_y_ve_su_pantalla() {
    let pc = Pc::start();
    let (phone, record, _) = Phone::paired(&pc);
    let ui = pc.place.ui();
    ui.ask(UiRequest::Subscribe);
    let id = ui.find(|event| match event {
        UiEvent::State(state) => state.devices.first().map(|device| device.id),
        _ => None,
    });
    ui.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });

    // Lo que hace la app: atender la llamada, conectar y mandar lo que le pidan.
    let want = phone.find(|event| match event {
        Event::Signal { body: SignalBody::Call { want }, .. } => Some(want),
        _ => None,
    });
    assert!(want.view_phone && !want.view_pc);
    phone.endpoint.send(Command::Connect { peer: record.id, want, view: None });
    let view = phone.find(|event| match event {
        Event::Ctl { msg: CtlMsg::StartView(view), .. } => Some(view),
        _ => None,
    });
    assert_eq!(view.stream, StreamKind::PhoneScreen);
    let peer = record.id;
    let stream = StreamKind::PhoneScreen;
    for frame_id in 0..20 {
        let now = mirror_core::clock::mono_us();
        let packet = VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe: frame_id == 0,
            recovery: false,
            capture_us: now,
            encoded_us: now,
            data: vec![frame_id as u8; 30_000],
        };
        phone.endpoint.send(Command::Video { peer, stream, packet });
        let frame = ui.find(|event| match event {
            UiEvent::PhoneFrame { frame, .. } => Some(frame),
            _ => None,
        });
        assert_eq!(frame.data, vec![frame_id as u8; 30_000]);
        // Aquí los dos relojes son el mismo, así que se puede comprobar la traducción.
        assert!(frame.capture_us.abs_diff(now) < 5_000, "{} y {now}", frame.capture_us);
        assert!(frame.encoded_us >= frame.capture_us);
    }

    ui.ask(UiRequest::PhoneInput { id, events: vec![InputEvent::Text("ñ".into())] });
    phone.find(|event| match event {
        Event::Input { events, .. } => (events == [InputEvent::Text("ñ".into())]).then_some(()),
        _ => None,
    });
    // Cerrar la ventana suelta todo y, como nadie más la necesita, termina la conexión.
    ui.ask(UiRequest::ClosePhone { id });
    let reason = phone.find(|event| match event {
        Event::Disconnected { reason, .. } => Some(reason),
        _ => None,
    });
    assert_eq!(reason, DisconnectReason::Remote);
}
