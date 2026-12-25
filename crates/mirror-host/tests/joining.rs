//! Unirse a este PC: el servicio entero con el núcleo de verdad y celulares que son otros núcleos, todo por
//! 127.0.0.1. A la persona a la que pregunta Windows la hace cada prueba: ninguna abre un aviso.
#![cfg(windows)]

mod service_util;

use mirror_core::identity::Identity;
use mirror_core::*;
use mirror_host::service::consent::{Answer, Consent, Newcomer};
use mirror_proto::ipc::*;
use mirror_proto::pairing::*;
use mirror_proto::session::Codec;
use mirror_proto::DeviceKind;
use parking_lot::{Condvar, Mutex};
use service_util::*;
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Quien está delante del PC: contesta lo que se le diga y recuerda por quién le preguntaron.
#[derive(Clone)]
struct Person(Arc<(Mutex<Mind>, Condvar)>);

struct Mind {
    /// `None`: se lo está pensando.
    answer: Option<Answer>,
    asked: Vec<Newcomer>,
}

impl Person {
    fn new(answer: Option<Answer>) -> Self {
        Self(Arc::new((Mutex::new(Mind { answer, asked: Vec::new() }), Condvar::new())))
    }

    fn consent(&self) -> Consent {
        let me = self.clone();
        Consent::Someone(Arc::new(move |newcomer| {
            let (mind, decided) = &*me.0;
            let mut mind = mind.lock();
            mind.asked.push(newcomer.clone());
            loop {
                if let Some(answer) = mind.answer {
                    return answer;
                }
                decided.wait(&mut mind);
            }
        }))
    }

    fn decide(&self, answer: Answer) {
        self.0 .0.lock().answer = Some(answer);
        self.0 .1.notify_all();
    }

    fn asked(&self) -> Vec<Newcomer> {
        self.0 .0.lock().asked.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Code,
    Near,
    Cable,
}

fn new_phone() -> Phone {
    Phone::open(&Identity::generate_seed(), Vec::new())
}

/// Hace lo que harían las dos personas hasta que solo falta aceptar en Windows. Devuelve el código.
fn ask_to_join(phone: &Phone, ui: &Ui, way: Way) -> String {
    let text = ui.open_door(way == Way::Cable);
    if way != Way::Near {
        phone.endpoint.send(Command::AcceptInvite { text: text.clone(), cable: way == Way::Cable });
        return text;
    }
    let port = PairInvite::from_text(&text).unwrap().port;
    phone.endpoint.send(Command::JoinNear { addr: ([127, 0, 0, 1], port).into() });
    let digits = phone.find(|event| match event {
        Event::JoinDigits { digits, left: 3 } => Some(digits),
        _ => None,
    });
    assert_eq!(ui.find(asks), 3);
    ui.ask(UiRequest::PairingNumber { digits });
    text
}

/// Los intentos que quedan, cuando el PC pide el número.
fn asks(event: UiEvent) -> Option<u8> {
    match event {
        UiEvent::PairingAsk { name, left } => {
            assert_eq!(name, "Celular");
            Some(left)
        }
        _ => None,
    }
}

fn outcome(event: Event) -> Option<Result<PeerRecord, PairingError>> {
    match event {
        Event::PeerUpdated { peer, newly_paired: true } => Some(Ok(peer)),
        Event::PairingFailed { reason } => Some(Err(reason)),
        _ => None,
    }
}

#[test]
fn por_ninguna_via_se_entra_sin_el_si_de_la_persona() {
    let person = Person::new(None);
    let pc = Pc::asking(person.consent());
    let ui = pc.place.ui();
    for (joined, way) in [Way::Code, Way::Near, Way::Cable].into_iter().enumerate() {
        for (answer, problem) in [
            (Answer::No, PairingProblem::Declined),
            (Answer::Nobody, PairingProblem::Unattended),
            (Answer::NotAdmin, PairingProblem::Unattended),
        ] {
            person.decide(answer);
            let phone = new_phone();
            let code = ask_to_join(&phone, &ui, way);
            assert_eq!(phone.find(outcome).unwrap_err(), PairingError::Declined, "{way:?}");
            let (told, next) = ui.find(|event| match event {
                UiEvent::Invite { ended: Some(why), text, .. } => Some((why, Some(text))),
                UiEvent::PairingEnded { reason: Some(why), .. } => Some((why, None)),
                _ => None,
            });
            assert_eq!(told, problem, "{way:?}");
            // Por cable la invitación era una sola. Si no, otro código: quien usó ese lo sigue sabiendo.
            assert_eq!(next.is_none(), way == Way::Cable);
            assert!(way == Way::Near || next.as_ref() != Some(&code), "{way:?}");
            assert_eq!(ui.state().devices.len(), joined);
        }
        person.decide(Answer::Yes);
        let phone = new_phone();
        ask_to_join(&phone, &ui, way);
        assert!(phone.find(outcome).is_ok(), "{way:?}");
        let confirm = |event| matches!(&event, UiEvent::PairingConfirm { name } if name == "Celular");
        ui.find(|event| confirm(event).then_some(()));
        let ended = ui.find(|event| match event {
            UiEvent::PairingEnded { paired, reason } => Some((paired, reason)),
            _ => None,
        });
        assert_eq!(ended, (Some("Celular".into()), None));
        assert_eq!(ui.state().devices.len(), joined + 1);
    }
    let asked = person.asked();
    assert_eq!(asked.len(), 12, "una vez por cada uno");
    let by_cable = asked.iter().filter(|newcomer| newcomer.by_cable).count();
    assert!(by_cable == 4 && asked.iter().all(|newcomer| newcomer.kind == DeviceKind::Phone));
}

/// Se dice antes de enseñar un código que no va a servir, o de tocar el celular por el cable.
#[test]
fn en_una_cuenta_corriente_no_llega_a_haber_codigo() {
    let pc = Pc::asking(Consent::Always(Answer::NotAdmin));
    let ui = pc.place.ui();
    // Ni a ofrecerlo.
    ui.ask(UiRequest::Subscribe);
    let account = |event| if let UiEvent::Account { admin } = event { Some(admin) } else { None };
    assert!(!ui.find(account));
    for cable in [false, true] {
        ui.ask(UiRequest::BeginPairing { cable });
        let (code, ended) = ui.find(|event| match event {
            UiEvent::Invite { text, .. } => Some((Some(text), None)),
            UiEvent::PairingEnded { paired: None, reason } => Some((None, reason)),
            _ => None,
        });
        assert_eq!((code, ended), (None, Some(PairingProblem::NotAdmin)));
    }
    // Lo demás sigue como estaba.
    assert!(ui.state().devices.is_empty());
}

#[test]
fn tres_numeros_equivocados_no_llegan_ni_a_preguntar() {
    let person = Person::new(Some(Answer::Yes));
    let pc = Pc::asking(person.consent());
    let (ui, phone) = (pc.place.ui(), new_phone());
    let port = PairInvite::from_text(&ui.open_door(false)).unwrap().port;
    phone.endpoint.send(Command::JoinNear { addr: ([127, 0, 0, 1], port).into() });
    let shown = |left| {
        phone.find(|event| match event {
            Event::JoinDigits { digits, left: now } => (now == left).then_some(digits),
            _ => None,
        })
    };
    let digits = shown(3);
    let last = digits.chars().last().and_then(|c| c.to_digit(10)).unwrap();
    let wrong = |by: u32| format!("{}{}", &digits[..5], (last + by) % 10);
    assert_eq!(ui.find(asks), 3);
    // Lo que no son seis cifras no gasta intento.
    ui.ask(UiRequest::PairingNumber { digits: "12a".into() });
    assert_eq!(ui.find(asks), 3);
    for left in [2, 1] {
        ui.ask(UiRequest::PairingNumber { digits: wrong(left) });
        assert_eq!(ui.find(asks), u8::try_from(left).unwrap());
        assert_eq!(shown(left as u8), digits, "enseña siempre las mismas");
    }
    ui.ask(UiRequest::PairingNumber { digits: wrong(3) });
    assert_eq!(phone.find(outcome).unwrap_err(), PairingError::WrongDigits);
    let ended = ui.find(|event| match event {
        UiEvent::Invite { ended, .. } => ended,
        _ => None,
    });
    assert_eq!(ended, PairingProblem::WrongDigits);
    assert!(person.asked().is_empty() && ui.state().devices.is_empty());
}

/// Alguien de la misma red que pregunta como es debido.
#[test]
fn con_la_puerta_cerrada_no_se_contesta_a_nadie() {
    let pc = Pc::start();
    let ui = pc.place.ui();
    let port = PairInvite::from_text(&ui.open_door(false)).unwrap().port;
    let ask = Ask { spake: [9; 32], near: true, kind: DeviceKind::Phone, name: "Curioso".into() };
    let questions = [
        pair_datagram(PairKind::Seek, [0; 8], &Seek { tag: [7; 8] }),
        pair_datagram(PairKind::Ask, [3; 8], &ask),
    ];
    let answers = || {
        // Cada vez desde otro sitio: lo que llegue tarde de antes no cuenta.
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        for question in &questions {
            socket.send_to(question, ("127.0.0.1", port)).unwrap();
        }
        let mut buffer = [0; MAX_PAIR_LEN];
        std::iter::from_fn(|| socket.recv(&mut buffer).ok().map(|len| buffer[..len].to_vec())).count()
    };
    let close = || {
        ui.ask(UiRequest::CancelPairing);
        ui.state();
        // El núcleo la cierra en su propio hilo.
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(answers(), 2, "abierta sí");
    close();
    assert_eq!(answers(), 0);
    // Para el cable tampoco se atiende a nadie más.
    ui.open_door(true);
    assert_eq!(answers(), 0);
    ui.open_door(false);
    assert_eq!(answers(), 2);
    // Se cierra sola con la ventana que la enseñaba.
    drop(ui);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(answers(), 0);
}

#[test]
fn a_quien_ya_estaba_unido_no_se_le_pregunta_otra_vez() {
    let person = Person::new(Some(Answer::Yes));
    let pc = Pc::asking(person.consent());
    let (phone, record, seed) = Phone::paired(&pc);
    drop(phone);
    person.decide(Answer::No);
    let ui = pc.place.ui();
    for way in [Way::Code, Way::Near, Way::Cable] {
        let phone = Phone::open(&seed, vec![record.clone()]);
        ask_to_join(&phone, &ui, way);
        assert!(phone.find(outcome).is_ok(), "{way:?}");
    }
    assert_eq!(person.asked().len(), 1, "solo la primera vez");
    assert_eq!(ui.state().devices.len(), 1);
    // Que ya hubiera uno no abre la puerta a los demás.
    let stranger = new_phone();
    ask_to_join(&stranger, &ui, Way::Code);
    assert_eq!(stranger.find(outcome).unwrap_err(), PairingError::Declined);
}

/// La persona puede tardar un minuto en contestar, o no contestar nunca.
#[test]
fn una_pregunta_abierta_no_para_ni_una_sesion_ni_el_servicio() {
    let person = Person::new(Some(Answer::Yes));
    let mut pc = Pc::asking(person.consent());
    let (watching, record, _) = Phone::paired(&pc);
    watching.watch(record.id);
    watching.frame(true);

    person.0 .0.lock().answer = None;
    let (ui, phone) = (pc.place.ui(), new_phone());
    ask_to_join(&phone, &ui, Way::Code);
    phone.find(|event| matches!(event, Event::JoinConfirm).then_some(()));
    let start = Instant::now();
    let mut frames = 0;
    watching.forget();
    while start.elapsed() < Duration::from_secs(1) {
        assert_eq!(watching.frame(false).codec, Codec::H264);
        frames += 1;
    }
    assert!(frames > 40, "{frames} cuadros en un segundo");
    let asked = Instant::now();
    assert_eq!(ui.state().devices.len(), 1, "la ventana sigue recibiendo respuesta");
    assert!(asked.elapsed() < Duration::from_millis(200), "{:?}", asked.elapsed());
    assert_eq!(person.asked().len(), 2);

    // Parar el servicio, o apagar el PC, no espera a nadie.
    let stopping = Instant::now();
    pc.stop();
    assert!(stopping.elapsed() < Duration::from_secs(3), "{:?}", stopping.elapsed());
    person.decide(Answer::Yes);
}
