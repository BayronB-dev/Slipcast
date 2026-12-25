//! Unirse a un PC de punta a punta: cada vía, cada regla de la puerta, una red que pierde, repite y
//! desordena, y un intruso en medio.

use super::*;
use crate::identity::Identity;
use crate::pairing::{Agreement, Digits, Joiner, JoinerStep, Secret};
use mirror_proto::pairing::*;
use std::cell::RefCell;
use std::rc::Rc;

/// Otro celular en la misma Wi-Fi, que se presenta con el mismo nombre.
const INTRUDER: usize = 2;
const PC_ADDR: [u8; 4] = [192, 168, 1, 5];
/// Un vecino cualquiera.
const NEIGHBOR: [u8; 4] = [192, 168, 1, 77];

fn pc_addr() -> SocketAddr {
    at(PC_ADDR, PC_PORT)
}

fn someone() -> Identity {
    Identity::from_seed(&Identity::generate_seed())
}

fn kind_of(data: &[u8]) -> Option<PairKind> {
    PairPacket::read(data).map(|packet| packet.kind)
}

fn card(ip: [u8; 4], broadcast: Option<[u8; 4]>) -> Interface {
    Interface { ip: ip.into(), prefix: 24, broadcast: broadcast.map(Into::into), mac: None, index: 9 }
}

/// Un número que no es ese.
fn mistaken(digits: &str) -> String {
    let last = digits.as_bytes()[5] - b'0';
    format!("{}{}", &digits[..5], (last + 1) % 10)
}

impl Lab {
    /// Lo que va viendo quien usa ese equipo.
    fn seen_by(&self, who: usize) -> Vec<String> {
        let word = |(_, event): &(Instant, Event)| {
            Some(match event {
                Event::Invite { ended: None, .. } => "código".into(),
                Event::Invite { ended: Some(why), .. } => format!("código: {why:?}"),
                Event::PairingAsk { name, left } => format!("número de {name}, quedan {left}"),
                Event::PairingApproval { name, .. } => format!("¿aceptas a {name}?"),
                Event::PairingEnded { paired: Some(_), .. } => "unido".into(),
                Event::PairingEnded { reason, .. } => format!("cerrada: {:?}", reason.unwrap()),
                Event::Near { pcs } => {
                    let names: Vec<_> = pcs.iter().map(|pc| pc.name.as_str()).collect();
                    format!("cerca: {}", names.join(", "))
                }
                Event::JoinDigits { left, .. } => format!("cifras, quedan {left}"),
                Event::JoinConfirm => "falta aceptar".into(),
                Event::PairingFailed { reason } => format!("falla: {reason:?}"),
                Event::PeerUpdated { peer, newly_paired: true } => format!("guarda {}", peer.name),
                _ => return None,
            })
        };
        self.devices[who].events.iter().filter_map(word).collect()
    }

    fn last_seen_by(&self, who: usize) -> String {
        self.seen_by(who).pop().unwrap_or_default()
    }

    fn read_code(&mut self, phone: usize, text: &str) {
        self.command(phone, Command::AcceptInvite { text: text.into(), cable: false });
    }

    fn choose_pc(&mut self, phone: usize) {
        self.command(phone, Command::JoinNear { addr: pc_addr() });
    }

    /// Las cifras que enseña ese celular.
    fn digits(&self, phone: usize) -> String {
        let events = self.devices[phone].events.iter().rev();
        let digits = events.into_iter().find_map(|(_, event)| match event {
            Event::JoinDigits { digits, .. } => Some(digits.clone()),
            _ => None,
        });
        digits.unwrap_or_default()
    }

    fn write(&mut self, digits: &str) {
        self.command(PC, Command::PairingNumber { digits: digits.into() });
    }

    /// Lo último que preguntó Windows.
    fn token(&self) -> u32 {
        let events = self.devices[PC].events.iter().rev();
        let token = events.into_iter().find_map(|(_, event)| match event {
            Event::PairingApproval { token, .. } => Some(*token),
            _ => None,
        });
        token.expect("Windows no ha preguntado nada")
    }

    fn decline(&mut self) {
        let token = self.token();
        self.command(PC, Command::ApprovePairing { token, yes: false });
    }

    /// Un usuario atento delante del PC: escribe el número que ve en `phone` y acepta lo que se le
    /// pregunte.
    fn attend(&mut self, phone: usize, time: Duration) {
        let (end, mut done) = (self.now + time, 0);
        while self.now < end {
            self.run(ms(50));
            while let Some((_, event)) = self.devices[PC].events.get(done).cloned() {
                done += 1;
                match event {
                    Event::PairingAsk { .. } => self.write(&self.digits(phone)),
                    Event::PairingApproval { token, .. } => {
                        self.command(PC, Command::ApprovePairing { token, yes: true });
                    }
                    _ => {}
                }
            }
        }
    }

    fn records_of(&self, who: usize) -> Vec<PeerRecord> {
        self.devices[who].hub.records()
    }

    /// Los dos se guardaron, una sola vez y con la misma clave.
    fn assert_united(&self, phone: usize, what: &str) {
        let known = |who: usize, other: usize| {
            let id = self.id(other);
            let saved = self.devices[who].events.iter().filter(
                |(_, e)| matches!(e, Event::PeerUpdated { peer, newly_paired: true } if peer.id == id),
            );
            assert_eq!(saved.count(), 1, "{what}: {:?} y {:?}", self.seen_by(PC), self.seen_by(phone));
            self.records_of(who).into_iter().find(|record| record.id == id).unwrap()
        };
        assert_eq!(known(PC, phone).pair_key, known(phone, PC).pair_key, "{what}");
    }

    /// Alguien le escribe a un equipo desde esa dirección.
    fn knock(&mut self, who: usize, from: SocketAddr, data: &[u8]) {
        let local = self.devices[who].hub.common.world.interfaces[0].ip;
        self.act(who, |hub, now| hub.datagram(from, local, data, now));
    }

    /// Cuántos datagramas ha enviado un equipo para unirse.
    fn said(&self, who: usize) -> usize {
        self.devices[who].pairing.len()
    }

    /// Un celular que no usa Slipcast demuestra que tiene ese código. Devuelve con qué lo demuestra, sin
    /// enviarlo todavía.
    fn proof_from(&mut self, from: SocketAddr, text: &str) -> Vec<u8> {
        let invite = PairInvite::from_text(text).unwrap();
        let mut joiner = Joiner::with_invite(&someone(), DeviceKind::Phone, "moto g(60)", &invite);
        self.knock(PC, from, joiner.message());
        let reply = self.devices[PC].pairing.last().unwrap().data.clone();
        assert!(matches!(joiner.handle(&reply), JoinerStep::Proven));
        joiner.message().to_vec()
    }
}

/// Lo que puede enviar un celular para llamar a la puerta: buscando, con el código y sin él.
fn knocks(text: &str) -> Vec<Vec<u8>> {
    let invite = PairInvite::from_text(text).unwrap();
    let (phone, kind) = (someone(), DeviceKind::Phone);
    vec![
        pair_datagram(PairKind::Seek, [0; 8], &Seek { tag: [7; 8] }),
        Joiner::with_invite(&phone, kind, "otro", &invite).message().to_vec(),
        Joiner::with_digits(&phone, kind, "otro", &Digits::random()).message().to_vec(),
    ]
}

// ---------------------------------------------------------------- Las tres vías

#[test]
fn con_el_codigo_basta_leerlo_y_aceptar_en_windows() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    let text = lab.open_door(PC, false);
    let since = lab.now;
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    let asked = lab.when(PC, since, |e| matches!(e, Event::PairingApproval { kind: DeviceKind::Phone, .. }));
    assert_eq!(asked, Some(ms(6)), "un viaje de ida y vuelta, y otro de ida");
    assert!(lab.records_of(PC).is_empty() && lab.records_of(PHONE).is_empty(), "aún no aceptó nadie");
    lab.accept(PC);
    lab.run(ms(20));
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?", "guarda moto g(60)", "unido"]);
    assert_eq!(lab.seen_by(PHONE), ["falta aceptar", "guarda PC de la sala"]);
    lab.assert_united(PHONE, "con el código");

    let (at_pc, at_phone) = (lab.records_of(PC).remove(0), lab.records_of(PHONE).remove(0));
    assert_eq!(
        (at_pc.kind, &at_pc.known_addrs[..]),
        (DeviceKind::Phone, &[at([192, 168, 1, 20], PHONE_PORT)][..])
    );
    assert_eq!((at_phone.kind, &at_phone.known_addrs[..]), (DeviceKind::Pc, &[pc_addr()][..]));
    assert_eq!((at_phone.macs, at_phone.cloud_url.as_deref()), (vec![[0xA; 6]], Some(URL)));
    lab.run(SECOND);
    lab.forget_events();
    lab.connect();
}

#[test]
fn de_cerca_se_elige_el_pc_y_se_escribe_su_numero() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.command(PHONE, Command::Seek { on: true });
    lab.run(ms(10));
    let near = lab.devices[PHONE].events.iter().rev().find_map(|(_, event)| match event {
        Event::Near { pcs } => Some(pcs.clone()),
        _ => None,
    });
    assert_eq!(near, Some(vec![NearPc { name: "PC de la sala".into(), addr: pc_addr() }]));
    lab.command(PHONE, Command::Seek { on: false });
    lab.choose_pc(PHONE);
    // El usuario tarda en encontrar las casillas, y se equivoca una vez.
    lab.run(100 * SECOND);
    let digits = lab.digits(PHONE);
    for typed in [mistaken(&digits), digits] {
        lab.write(&typed);
        lab.run(ms(20));
    }
    assert!(lab.records_of(PC).is_empty() && lab.records_of(PHONE).is_empty(), "aún no aceptó nadie");
    lab.accept(PC);
    lab.run(ms(20));
    let at_pc = lab.seen_by(PC);
    assert_eq!(at_pc[0], "código");
    assert_eq!(
        at_pc[at_pc.len() - 5..],
        [
            "número de moto g(60), quedan 3",
            "número de moto g(60), quedan 2",
            "¿aceptas a moto g(60)?",
            "guarda moto g(60)",
            "unido"
        ]
    );
    assert_eq!(at_pc.len(), 6, "{at_pc:?}");
    assert_eq!(
        lab.seen_by(PHONE)[2..],
        ["cifras, quedan 3", "cifras, quedan 2", "falta aceptar", "guarda PC de la sala"]
    );
    lab.assert_united(PHONE, "de cerca");
    lab.forget_events();
    lab.connect();
}

/// El celular está con los datos móviles, y el router de casa abrió el puerto.
#[test]
fn por_cable_se_une_aunque_esten_en_redes_distintas() {
    let mut lab = Lab::strangers();
    lab.open_port();
    lab.leave_home();
    let text = lab.open_door(PC, true);
    lab.command(PHONE, Command::AcceptInvite { text, cable: true });
    lab.run(ms(200));
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?"]);
    // La última respuesta se pierde: a quien se unió se le repite aunque no sea vecino.
    lab.muted[PC] = true;
    lab.accept(PC);
    lab.run(ms(200));
    lab.muted[PC] = false;
    lab.run(2 * SECOND);
    assert_eq!(lab.seen_by(PHONE), ["falta aceptar", "guarda PC de la sala"]);
    lab.assert_united(PHONE, "por cable");
    let known = lab.records_of(PHONE).remove(0).known_addrs;
    assert_eq!(known, [at_text(HOME, PC_PORT), pc_addr()], "la que funcionó, la primera");
    assert!(lab.records_of(PC)[0].known_addrs.is_empty(), "la de la red móvil no sirve para nada");
    lab.forget_events();
    lab.connect();
}

// ---------------------------------------------------------------- Solo en la misma red

#[test]
fn a_quien_no_es_vecino_no_se_le_contesta() {
    let mut lab = Lab::strangers();
    lab.open_port();
    let text = lab.open_door(PC, false);
    let mut messages = knocks(&text);
    messages.push(lab.proof_from(at(NEIGHBOR, PHONE_PORT), &text));
    lab.forget_events();
    let said = lab.said(PC);
    for far in ["203.0.113.50", "198.51.100.9", "10.0.0.7", "192.168.2.20", "100.64.1.2", "169.254.1.1"] {
        messages.iter().for_each(|message| lab.knock(PC, at_text(far, PHONE_PORT), message));
    }
    assert_eq!((lab.said(PC), lab.seen_by(PC)), (said, vec![]));
    // Lo mismo, desde la red de casa, sí tiene respuesta.
    messages.iter().for_each(|message| lab.knock(PC, at(NEIGHBOR, PHONE_PORT), message));
    assert_eq!(lab.said(PC), said + messages.len());
}

/// A quien acaba de unirse se le repite que ya está dentro, por si se perdió. A quien lo grabó y lo repite
/// desde fuera, no: así sabría que aquí hay un PC.
#[test]
fn lo_que_dijo_quien_se_unio_no_sirve_desde_fuera() {
    let mut lab = Lab::strangers();
    lab.open_port();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.attend(PHONE, SECOND);
    let proof = lab.devices[PHONE].pairing.last().unwrap().data.clone();
    assert_eq!(kind_of(&proof), Some(PairKind::PhoneProof));
    let said = lab.said(PC);
    lab.knock(PC, at_text("203.0.113.50", PHONE_PORT), &proof);
    assert_eq!(lab.said(PC), said);
    lab.knock(PC, at(NEIGHBOR, PHONE_PORT), &proof);
    assert_eq!(lab.said(PC), said + 1, "dentro de casa, sí");
}

#[test]
fn el_celular_solo_escribe_a_sus_vecinos() {
    let mut lab = Lab::strangers();
    lab.devices[PC].hub.common.world.interfaces =
        [[10, 0, 0, 5], [172, 16, 0, 5]].map(|ip| card(ip, None)).to_vec();
    let text = lab.open_door(PC, false);
    let since = lab.now;
    lab.read_code(PHONE, &text);
    lab.run(10 * SECOND);
    let written: BTreeSet<_> = lab.devices[PHONE].pairing.iter().map(|letter| letter.to).collect();
    assert_eq!(written, [at([192, 168, 1, 255], PC_PORT)].into(), "solo a su propia red");
    assert_eq!(lab.seen_by(PHONE), ["falla: OtherNetwork"]);
    let failed = lab.when(PHONE, since, |e| matches!(e, Event::PairingFailed { .. }));
    assert!(failed.is_some_and(|time| time <= ms(3_100)), "{failed:?}");

    // Un PC lejano que se coló en la lista, y un celular sin Wi-Fi.
    let said = lab.said(PHONE);
    lab.forget_events();
    for far in [at([10, 0, 0, 5], PC_PORT), at_text(HOME, PC_PORT)] {
        lab.command(PHONE, Command::JoinNear { addr: far });
    }
    lab.devices[PHONE].hub.common.world.interfaces = mobile();
    lab.read_code(PHONE, &text);
    lab.run(5 * SECOND);
    assert_eq!((lab.said(PHONE), lab.seen_by(PHONE)), (said, vec!["falla: OtherNetwork".into(); 3]));
}

/// Quien contesta desde lejos tampoco existe, aunque sepa el código.
#[test]
fn el_celular_no_hace_caso_a_quien_no_es_vecino() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(3));
    let answer = lab.devices[PC].pairing[0].data.clone();
    assert_eq!(kind_of(&answer), Some(PairKind::PcProof));
    lab.flying.clear();
    let said = lab.said(PHONE);
    lab.knock(PHONE, at_text(HOME, PC_PORT), &answer);
    assert_eq!(lab.said(PHONE), said);
    lab.knock(PHONE, pc_addr(), &answer);
    assert_eq!(lab.said(PHONE), said + 1, "del PC de casa, sí");
}

/// El código se leyó justo cuando el PC cambiaba de dirección: aún oye lo que se envía a todos.
#[test]
fn un_codigo_con_direcciones_viejas_tambien_sirve() {
    let mut lab = Lab::strangers();
    lab.devices[PC].hub.common.world.interfaces = vec![card([10, 0, 0, 5], None)];
    let text = lab.open_door(PC, false);
    lab.devices[PC].hub.common.world.interfaces = wifi(5);
    lab.command(PC, Command::NetworkChanged);
    let renewed = lab.code(PC).unwrap();
    let ips = |text: &str| PairInvite::from_text(text).unwrap().ips;
    assert_eq!((ips(&text), ips(&renewed)), (vec![[10, 0, 0, 5].into()], vec![PC_ADDR.into()]));
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    lab.accept(PC);
    lab.run(ms(20));
    lab.assert_united(PHONE, "por la dirección de todos");
}

/// Con la del cable no se mira en qué red está el PC. En un código de la calle sería una trampa.
#[test]
fn la_invitacion_del_cable_solo_vale_por_el_cable() {
    let mut lab = Lab::strangers();
    lab.open_port();
    for cable in [true, false] {
        let text = lab.open_door(PC, cable);
        lab.command(PHONE, Command::AcceptInvite { text, cable: !cable });
        lab.run(2 * SECOND);
        assert_eq!((lab.said(PHONE), lab.last_seen_by(PHONE)), (0, "falla: NotAnInvite".into()));
    }
}

#[test]
fn mientras_se_prepara_por_cable_no_entra_nadie_mas() {
    let mut lab = Lab::strangers();
    let normal = lab.open_door(PC, false);
    let text = lab.open_door(PC, true);
    lab.forget_events();
    let mut others = knocks(&normal);
    others.push(pair_datagram(PairKind::Ask, [3; 8], &Seek { tag: [3; 8] }));
    for from in [at(NEIGHBOR, PHONE_PORT), at_text(MOBILE, 50_000)] {
        others.iter().for_each(|message| lab.knock(PC, from, message));
    }
    assert_eq!((lab.said(PC), lab.seen_by(PC)), (0, vec![]));
    lab.command(PHONE, Command::AcceptInvite { text, cable: true });
    lab.run(ms(20));
    lab.decline();
    lab.run(ms(20));
    // La invitación es una sola: si no sale bien, se pide otra.
    assert_eq!(lab.seen_by(PC), ["¿aceptas a moto g(60)?", "cerrada: Declined"]);
    assert_eq!(lab.seen_by(PHONE), ["falta aceptar", "falla: Declined"]);
}

// ---------------------------------------------------------------- Solo con la puerta abierta

#[test]
fn cerrada_no_contesta_nada() {
    type Close = fn(&mut Lab);
    let ways: [(&str, Close); 6] = [
        ("el usuario dejó la pantalla", |lab| lab.command(PC, Command::CancelPairing)),
        ("pasaron diez minutos", |lab| lab.run(601 * SECOND)),
        ("alguien se unió", |lab| {
            let text = lab.code(PC).unwrap();
            lab.read_code(PHONE, &text);
            lab.attend(PHONE, ms(200));
            assert_eq!(lab.last_seen_by(PC), "unido");
        }),
        ("hubo cinco fallos", |lab| {
            for _ in 0..5 {
                let text = lab.code(PC).unwrap();
                lab.read_code(PHONE, &text);
                lab.run(ms(20));
                lab.decline();
                lab.run(ms(20));
            }
            assert_eq!(lab.last_seen_by(PC), "cerrada: TooManyAttempts");
        }),
        ("se cerró a mitad de una pregunta", |lab| {
            let text = lab.code(PC).unwrap();
            lab.read_code(PHONE, &text);
            lab.run(ms(20));
            lab.command(PC, Command::CancelPairing);
            lab.run(ms(20));
            assert_eq!(lab.last_seen_by(PHONE), "falla: Expired");
        }),
        ("se cerró mientras pedía un número", |lab| {
            lab.choose_pc(PHONE);
            lab.run(ms(20));
            lab.command(PC, Command::CancelPairing);
        }),
    ];
    for (why, close) in ways {
        let mut lab = Lab::strangers();
        let text = lab.open_door(PC, false);
        let mut messages = knocks(&text);
        messages.push(lab.proof_from(at(NEIGHBOR, PHONE_PORT), &text));
        close(&mut lab);
        lab.forget_events();
        let said = lab.said(PC);
        // También a lo que se dijeron mientras estaba abierta, menos a quien se unió.
        let before = lab.devices[PHONE].pairing.iter().map(|letter| letter.data.clone());
        messages.extend(
            before.filter(|data| why != "alguien se unió" || kind_of(data) != Some(PairKind::PhoneProof)),
        );
        messages.iter().for_each(|message| lab.knock(PC, at(NEIGHBOR, PHONE_PORT), message));
        lab.command(PHONE, Command::Seek { on: true });
        lab.run(15 * SECOND);
        assert_eq!((lab.said(PC), lab.seen_by(PC)), (said, vec![]), "{why}");
    }
    // Y si nadie la ha abierto.
    let text = Lab::strangers().open_door(PC, false);
    let mut lab = Lab::strangers();
    knocks(&text).iter().for_each(|message| lab.knock(PC, at(NEIGHBOR, PHONE_PORT), message));
    assert_eq!(lab.said(PC), 0);
}

#[test]
fn el_pc_no_habla_si_no_le_preguntan() {
    for cable in [false, true] {
        let mut lab = Lab::strangers();
        lab.open_door(PC, cable);
        lab.run(700 * SECOND);
        assert_eq!(lab.said(PC), 0);
    }
}

#[test]
fn el_codigo_se_renueva_y_el_anterior_vale_diez_segundos_mas() {
    for (seconds, works) in [(1, true), (119, true), (121, true), (129, true), (131, false), (250, false)] {
        let mut lab = Lab::strangers();
        let text = lab.open_door(PC, false);
        lab.run(seconds * SECOND);
        assert_eq!(lab.code(PC).as_ref() == Some(&text), seconds < 120, "a los {seconds} s");
        lab.read_code(PHONE, &text);
        lab.run(ms(20));
        assert_eq!(lab.last_seen_by(PHONE) == "falta aceptar", works, "a los {seconds} s");
        // El que se enseña ahora vale siempre.
        let text = lab.code(PC).unwrap();
        lab.forget_events();
        lab.read_code(PHONE, &text);
        lab.run(ms(20));
        assert_eq!(lab.last_seen_by(PHONE), "falta aceptar", "a los {seconds} s");
    }
}

/// El PC se durmió con la pantalla abierta. Lo primero que oye al volver llega antes de que la puerta
/// haya podido mirar la hora.
#[test]
fn tras_dormir_el_pc_no_vale_lo_de_antes() {
    // Si se contesta a quien busca, a quien trae el código y a quien llama desde cerca.
    for (seconds, answers) in [(125, [true, true, true]), (131, [true, false, true]), (601, [false; 3])] {
        for (i, answered) in answers.into_iter().enumerate() {
            let mut lab = Lab::strangers();
            let text = lab.open_door(PC, false);
            lab.now += seconds * SECOND;
            lab.knock(PC, at(NEIGHBOR, PHONE_PORT), &knocks(&text)[i]);
            assert_eq!(lab.said(PC) == 1, answered, "mensaje {i} tras {seconds} s");
        }
    }
    // Ni entra quien demuestra tarde que tiene el último código, que aún valdría unos segundos.
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.run(595 * SECOND);
    let text = lab.code(PC).unwrap();
    let proof = lab.proof_from(at(NEIGHBOR, PHONE_PORT), &text);
    let said = lab.said(PC);
    lab.now += 6 * SECOND;
    lab.knock(PC, at(NEIGHBOR, PHONE_PORT), &proof);
    assert_eq!((lab.said(PC), lab.last_seen_by(PC)), (said, "cerrada: Expired".into()));
}

#[test]
fn a_los_diez_minutos_se_cierra_sola() {
    let mut lab = Lab::strangers();
    let since = lab.now;
    lab.open_door(PC, false);
    lab.run(900 * SECOND);
    let codes = lab.devices[PC].events.iter().filter_map(|(at, event)| match event {
        Event::Invite { text, ttl, ended: None } => {
            Some(((*at - since).as_secs(), ttl.as_secs(), text.clone()))
        }
        _ => None,
    });
    let codes: Vec<_> = codes.collect();
    let times: Vec<_> = codes.iter().map(|(at, ttl, _)| (*at, *ttl)).collect();
    assert_eq!(times, [(0, 120), (120, 120), (240, 120), (360, 120), (480, 120)]);
    assert_eq!(codes.iter().map(|(.., text)| text).collect::<BTreeSet<_>>().len(), 5, "todos distintos");
    let ended =
        |e: &Event| matches!(e, Event::PairingEnded { paired: None, reason: Some(PairingError::Expired) });
    assert_eq!(lab.when(PC, since, ended), Some(600 * SECOND));
    // La del cable es una sola y dura dos minutos.
    lab.forget_events();
    let since = lab.now;
    lab.open_door(PC, true);
    lab.run(900 * SECOND);
    assert_eq!((lab.when(PC, since, ended), lab.seen_by(PC).len()), (Some(120 * SECOND), 2));
}

/// Quien ya solo espera el sí del usuario no se queda a medias porque se cumplan los diez minutos.
#[test]
fn a_los_diez_minutos_no_se_corta_a_quien_espera_el_si() {
    for (yes, end) in [(true, "unido"), (false, "cerrada: Declined")] {
        let mut lab = Lab::strangers();
        lab.open_door(PC, false);
        lab.run(595 * SECOND);
        let text = lab.code(PC).unwrap();
        lab.read_code(PHONE, &text);
        lab.run(30 * SECOND);
        let said = lab.said(PC);
        knocks(&text).iter().for_each(|message| lab.knock(PC, at(NEIGHBOR, PHONE_PORT), message));
        assert_eq!(lab.said(PC), said, "a los demás ya no se les atiende");
        let token = lab.token();
        lab.command(PC, Command::ApprovePairing { token, yes });
        lab.run(ms(20));
        assert_eq!(lab.last_seen_by(PC), end);
    }
}

/// Un rechazo cambia el código, y desde entonces ya no vencen a las horas en punto: uno puede hacerlo justo
/// antes del cierre, con alguien esperando el sí. Al servicio no le queda nada que hacer hasta que contesten.
#[test]
fn esperar_el_si_pasados_los_diez_minutos_no_hace_girar_al_servicio() {
    for asleep in [false, true] {
        let mut lab = Lab::strangers();
        lab.open_door(PC, false);
        lab.run(if asleep { 594 } else { 597 } * SECOND - 120 * SECOND);
        let text = lab.code(PC).unwrap();
        lab.read_code(PHONE, &text);
        lab.run(ms(20));
        lab.decline();
        lab.run(if asleep { 118 } else { 121 } * SECOND);
        let text = lab.code(PC).unwrap();
        lab.read_code(PHONE, &text);
        lab.run(ms(20));
        if asleep {
            // Se durmió antes de que venciera el código y despertó después del cierre: lo primero que oye es
            // al celular, que sigue ahí.
            let proof = lab.devices[PHONE].pairing.last().unwrap().clone();
            lab.now += 9 * SECOND;
            lab.knock(PC, proof.from, &proof.data);
        }
        // Si alguno girara en vacío, el laboratorio lo diría.
        lab.run(40 * SECOND);
        assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?", "{:?}", lab.seen_by(PC));
        lab.accept(PC);
        lab.run(ms(20));
        lab.assert_united(PHONE, "pasados los diez minutos");
    }
}

// ---------------------------------------------------------------- Windows pregunta

#[test]
fn decir_que_no_deja_fuera_al_celular_y_cambia_el_codigo() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    lab.decline();
    lab.run(ms(20));
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?", "código: Declined"]);
    assert_eq!(lab.seen_by(PHONE), ["falta aceptar", "falla: Declined"]);
    assert!(lab.records_of(PC).is_empty() && lab.records_of(PHONE).is_empty());
    // Quien lo leyó lo sigue sabiendo: no vale ni los diez segundos de los que se renuevan.
    assert_ne!(lab.code(PC).unwrap(), text);
    lab.read_code(PHONE, &text);
    lab.run(11 * SECOND);
    assert_eq!(lab.last_seen_by(PHONE), "falla: NoAnswer");
    let text = lab.code(PC).unwrap();
    lab.read_code(PHONE, &text);
    lab.attend(PHONE, SECOND);
    lab.assert_united(PHONE, "con el código nuevo");
}

#[test]
fn si_nadie_contesta_a_windows_caduca() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    let since = lab.now;
    lab.read_code(PHONE, &text);
    lab.run(80 * SECOND);
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?", "código: Expired"]);
    assert_eq!(lab.seen_by(PHONE), ["falta aceptar", "falla: Expired"]);
    let expired = lab.when(PC, since, |e| matches!(e, Event::Invite { ended: Some(_), .. })).unwrap();
    assert!((65 * SECOND..66 * SECOND).contains(&expired), "{expired:?}");
    // El usuario pulsa «Sí» en un aviso que ya no vale para nadie.
    lab.accept(PC);
    lab.run(SECOND);
    assert!(lab.records_of(PC).is_empty());
}

#[test]
fn un_si_solo_vale_para_lo_que_se_pregunto() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    let old = lab.token();
    lab.decline();
    lab.run(ms(20));
    let text = lab.code(PC).unwrap();
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    let token = lab.token();
    assert_ne!(old, token);
    for wrong in [old, token.wrapping_add(1)] {
        for yes in [true, false] {
            lab.command(PC, Command::ApprovePairing { token: wrong, yes });
        }
    }
    lab.run(ms(20));
    assert_eq!((lab.records_of(PC).len(), lab.last_seen_by(PHONE)), (0, "falta aceptar".into()));
    lab.command(PC, Command::ApprovePairing { token, yes: true });
    lab.run(ms(20));
    lab.assert_united(PHONE, "con su propia respuesta");
}

/// Borró los datos de la app, o quiere cambiar la clave: demuestra ser el mismo.
#[test]
fn por_quien_ya_estaba_unido_no_se_pregunta() {
    let mut lab = Lab::connected();
    let before = lab.records_of(PC).remove(0);
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    assert_eq!(lab.seen_by(PC), ["código", "guarda moto g(60)", "unido"]);
    assert_eq!(lab.seen_by(PHONE), ["guarda PC de la sala"]);
    lab.assert_united(PHONE, "otra vez");
    assert_ne!(lab.records_of(PC)[0].pair_key, before.pair_key);
    // Y sin cortar lo que estuviera haciendo.
    lab.press(5);
    lab.run(ms(100));
    assert_eq!(lab.input(PC), [key(5)]);

    lab.forget_events();
    lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.attend(PHONE, SECOND);
    assert_eq!(lab.seen_by(PC)[1..], ["número de moto g(60), quedan 3", "guarda moto g(60)", "unido"]);
}

/// Un televisor que se queda en casa puede caer en otras manos. Manejar el PC es mucho más que
/// encenderlo, y para eso hay que preguntar aunque se le conozca.
#[test]
fn por_un_ayudante_que_vuelve_como_celular_si_se_pregunta() {
    let mut lab = Lab::strangers();
    let helper = lab.add(config(DeviceKind::Watcher, "Televisor"), PHONE_PORT, wifi(30));
    lab.pair(helper);
    lab.devices[helper].config.kind = DeviceKind::Phone;
    lab.restart(helper);
    lab.forget_events();
    let text = lab.open_door(PC, false);
    lab.read_code(helper, &text);
    lab.run(ms(20));
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a Televisor?"]);
}

// ---------------------------------------------------------------- Intentos

#[test]
fn tres_numeros_equivocados_cierran_la_peticion() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(ms(20));
    let wrong = mistaken(&lab.digits(PHONE));
    for _ in 0..3 {
        lab.write(&wrong);
        lab.run(ms(20));
    }
    let ask = |left: u8| format!("número de moto g(60), quedan {left}");
    assert_eq!(lab.seen_by(PC), ["código".into(), ask(3), ask(2), ask(1), "código: WrongDigits".into()]);
    assert_eq!(
        lab.seen_by(PHONE),
        ["cifras, quedan 3", "cifras, quedan 2", "cifras, quedan 1", "falla: WrongDigits"]
    );
    // El bueno llega tarde.
    let digits = lab.digits(PHONE);
    lab.write(&digits);
    lab.run(5 * SECOND);
    assert!(lab.records_of(PC).is_empty() && lab.seen_by(PC).len() == 5);
}

#[test]
fn escribir_algo_que_no_son_seis_cifras_no_gasta_un_intento() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(ms(20));
    for typed in ["", "12345", "1234567", "12a456"] {
        lab.write(typed);
        lab.run(ms(20));
        assert_eq!(lab.last_seen_by(PC), "número de moto g(60), quedan 3");
    }
    assert_eq!(lab.seen_by(PHONE), ["cifras, quedan 3"]);
    // Pulsar dos veces tampoco.
    let digits = lab.digits(PHONE);
    let wrong = mistaken(&digits);
    lab.write(&wrong);
    lab.write(&wrong);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PC), "número de moto g(60), quedan 2");
    lab.write(&digits);
    lab.write(&digits);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?");
}

#[test]
fn cinco_peticiones_fallidas_cierran_la_puerta() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    for failure in 1..=5 {
        if failure % 2 == 0 {
            lab.choose_pc(PHONE);
            lab.run(ms(20));
            let wrong = mistaken(&lab.digits(PHONE));
            for _ in 0..3 {
                lab.write(&wrong);
                lab.run(ms(20));
            }
        } else {
            let text = lab.code(PC).unwrap();
            lab.read_code(PHONE, &text);
            lab.run(ms(20));
            lab.decline();
            lab.run(ms(20));
        }
        let expected = match failure {
            5 => "cerrada: TooManyAttempts",
            2 | 4 => "código: WrongDigits",
            _ => "código: Declined",
        };
        assert_eq!(lab.last_seen_by(PC), expected, "fallo {failure}");
    }
    assert_eq!(lab.last_seen_by(PHONE), "falla: Declined");
}

/// Un código que ya no vale no puede acabar pidiéndole un número al usuario: el celular no enseña ninguno.
#[test]
fn un_codigo_vencido_no_se_toma_por_una_peticion_de_cerca() {
    let mut lab = Lab::strangers();
    let old = lab.open_door(PC, false);
    lab.open_door(PC, false);
    lab.read_code(PHONE, &old);
    lab.run(11 * SECOND);
    assert_eq!(lab.seen_by(PC), ["código", "código"]);
    assert_eq!(lab.seen_by(PHONE), ["falla: NoAnswer"]);
}

/// Cualquiera en la Wi-Fi puede hacer que el PC pida un número. No debe servirle para tapar el código.
#[test]
fn mientras_se_pide_un_numero_el_codigo_sigue_sirviendo() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "curioso"), PHONE_PORT, wifi(66));
    let first = lab.open_door(PC, false);
    lab.choose_pc(INTRUDER);
    lab.run(140 * SECOND);
    assert_eq!(lab.seen_by(PC), ["código", "número de curioso, quedan 3", "código"], "y se renueva");
    let text = lab.code(PC).unwrap();
    assert_ne!(text, first);
    let since = lab.now;
    lab.read_code(PHONE, &text);
    lab.run(50 * SECOND);
    let asked = lab.when(PC, since, |e| matches!(e, Event::PairingApproval { .. })).unwrap();
    assert!((45 * SECOND..47 * SECOND).contains(&asked), "{asked:?}");
    lab.accept(PC);
    lab.run(ms(20));
    lab.assert_united(PHONE, "con el código");
}

#[test]
fn quien_pide_numeros_sin_parar_deja_de_ser_atendido() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "molesto"), PHONE_PORT, wifi(66));
    let text = lab.open_door(PC, false);
    for _ in 0..50 {
        lab.choose_pc(INTRUDER);
        lab.run(ms(500));
    }
    let asked = lab.seen_by(PC).iter().filter(|seen| seen.starts_with("número")).count();
    assert_eq!(asked, 10);
    lab.command(INTRUDER, Command::Seek { on: true });
    lab.run(SECOND);
    assert_eq!(lab.last_seen_by(INTRUDER), "cerca: ", "tampoco le dice que está ahí");
    lab.read_code(PHONE, &text);
    lab.attend(PHONE, SECOND);
    lab.assert_united(PHONE, "con el código");
}

/// Un curioso que prueba suerte se va sin esperar a que le digan que no.
#[test]
fn irse_cuando_ya_se_escribio_un_numero_tambien_cuenta() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    for left in (0..5).rev() {
        lab.choose_pc(PHONE);
        lab.run(ms(20));
        let wrong = mistaken(&lab.digits(PHONE));
        lab.write(&wrong);
        lab.command(PHONE, Command::CancelJoin);
        lab.run(12 * SECOND);
        let expected = if left == 0 { "cerrada: TooManyAttempts" } else { "código: NoAnswer" };
        assert_eq!(lab.last_seen_by(PC), expected);
    }
}

#[test]
fn si_el_celular_se_arrepiente_el_pc_vuelve_al_codigo() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    for _ in 0..7 {
        lab.choose_pc(PHONE);
        lab.run(ms(20));
        let since = lab.now;
        lab.command(PHONE, Command::CancelJoin);
        lab.run(12 * SECOND);
        assert_eq!(lab.last_seen_by(PC), "código: NoAnswer", "sin número escrito no cuenta como fallo");
        let back = lab.when(PC, since, |e| matches!(e, Event::Invite { .. })).unwrap();
        assert!(back <= 10 * SECOND, "{back:?}");
    }
    assert_eq!(lab.code(PC), Some(text), "y el código sigue siendo el mismo");
    assert_eq!(lab.seen_by(PHONE).len(), 7, "al celular no hay que contarle lo que ya sabe");
}

/// El usuario ya no quiere, pero el aviso sigue en la pantalla del PC. Aceptarlo entonces dejaría al PC
/// unido a un celular que no lo sabe.
#[test]
fn si_el_celular_se_va_mientras_windows_pregunta_no_queda_a_medias() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    lab.command(PHONE, Command::CancelJoin);
    lab.run(14 * SECOND);
    assert_eq!(lab.last_seen_by(PC), "código: NoAnswer");
    lab.accept(PC);
    lab.run(SECOND);
    assert!(lab.records_of(PC).is_empty());
}

// ---------------------------------------------------------------- Uno a la vez

#[test]
fn el_segundo_celular_espera_su_turno() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "otro"), PHONE_PORT, wifi(66));
    lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(ms(20));
    lab.choose_pc(INTRUDER);
    lab.run(30 * SECOND);
    assert_eq!(lab.seen_by(PC), ["código", "número de moto g(60), quedan 3"]);
    assert_eq!(lab.seen_by(INTRUDER), ["cifras, quedan 3"], "sigue esperando, no se rinde");
    // Las cifras del que espera no valen para el que está a la vista.
    let other = lab.digits(INTRUDER);
    lab.write(&other);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PC), "número de moto g(60), quedan 2");
    let digits = lab.digits(PHONE);
    lab.write(&digits);
    lab.run(5 * SECOND);
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?", "tampoco interrumpe la pregunta");
    lab.decline();
    lab.run(2 * SECOND);
    assert_eq!(lab.last_seen_by(PC), "número de otro, quedan 3", "ahora le toca");
    lab.attend(INTRUDER, SECOND);
    lab.assert_united(INTRUDER, "el que esperaba");
    assert_eq!(lab.last_seen_by(PHONE), "falla: Declined");
}

/// Cualquiera en la Wi-Fi puede pedir un número. Quien leyó el código ya demostró algo.
#[test]
fn quien_trae_el_codigo_pasa_delante_si_nadie_escribe_el_numero() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "curioso"), PHONE_PORT, wifi(66));
    let text = lab.open_door(PC, false);
    lab.choose_pc(INTRUDER);
    lab.run(5 * SECOND);
    lab.read_code(PHONE, &text);
    lab.run(44 * SECOND);
    assert_eq!(lab.seen_by(PC), ["código", "número de curioso, quedan 3"]);
    assert!(lab.seen_by(PHONE).is_empty(), "espera, no se rinde");
    lab.run(3 * SECOND);
    assert_eq!(lab.seen_by(PC)[2..], ["código: NoAnswer", "¿aceptas a moto g(60)?"]);
    // Mientras tanto, lo que se escriba no va para nadie.
    let digits = lab.digits(INTRUDER);
    lab.write(&digits);
    lab.accept(PC);
    lab.run(ms(20));
    lab.assert_united(PHONE, "con el código");
    lab.run(12 * SECOND);
    assert_eq!(lab.last_seen_by(INTRUDER), "falla: NoAnswer");
    assert_eq!(lab.records_of(PC).len(), 1);
}

/// Eligió el PC en la lista y, en vez de escribir el número, leyó el código.
#[test]
fn quien_cambia_de_idea_y_lee_el_codigo_no_espera() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(3 * SECOND);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?");
}

/// Con el número de uno ya comprobado, el usuario sabe a quién acepta: el del código espera.
#[test]
fn quien_trae_el_codigo_espera_si_windows_ya_pregunta_por_otro() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "otro"), PHONE_PORT, wifi(66));
    let text = lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(ms(20));
    let digits = lab.digits(PHONE);
    lab.write(&digits);
    lab.run(ms(20));
    lab.read_code(INTRUDER, &text);
    lab.run(15 * SECOND);
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?");
    assert!(lab.seen_by(INTRUDER).is_empty());
    lab.decline();
    lab.run(14 * SECOND);
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a otro?");
}

/// El usuario vuelve a leer el código con la cámara mientras Windows pregunta.
#[test]
fn el_mismo_celular_puede_empezar_de_nuevo() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(3 * SECOND);
    lab.read_code(PHONE, &text);
    lab.run(3 * SECOND);
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?"], "la pregunta es la misma");
    assert_eq!(lab.seen_by(PHONE), ["falta aceptar", "falta aceptar"]);
    lab.accept(PC);
    lab.run(ms(20));
    lab.assert_united(PHONE, "a la segunda");

    // De cerca, con otras cifras: nadie va a escribir ya las de antes.
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(3 * SECOND);
    lab.choose_pc(PHONE);
    lab.attend(PHONE, SECOND);
    lab.assert_united(PHONE, "de cerca, a la segunda");
}

// ---------------------------------------------------------------- Una red mala

#[test]
fn con_perdidas_copias_y_desorden_se_unen_una_sola_vez() {
    for seed in 1..=40 {
        for way in ["código", "cerca", "cable"] {
            let mut lab = Lab::strangers();
            lab.count = seed * 1_000;
            lab.lost = |count| dice(count) < 30;
            lab.twice = |count| dice(count ^ 0x5555) < 30;
            lab.late = |count| ms(dice(count ^ 0xAAAA) * 3);
            let text = lab.open_door(PC, way == "cable");
            match way {
                "cerca" => lab.choose_pc(PHONE),
                _ => lab.command(PHONE, Command::AcceptInvite { text, cable: way == "cable" }),
            }
            lab.attend(PHONE, 40 * SECOND);
            lab.assert_united(PHONE, &format!("{way}, semilla {seed}"));
            assert_eq!(lab.last_seen_by(PC), "unido");
            let (at_pc, at_phone) = (lab.seen_by(PC), lab.seen_by(PHONE));
            assert_eq!(at_pc.iter().filter(|seen| seen.starts_with('¿')).count(), 1, "{at_pc:?}");
            assert!(!at_phone.iter().any(|seen| seen.starts_with("falla") || seen.contains("quedan 2")));
        }
    }
}

/// Lo último que dice el PC es lo que lo deja unido. Si se pierde, él ya lo guardó y el celular no.
#[test]
fn si_se_pierde_la_ultima_respuesta_se_repite() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    let said = lab.said(PC);
    lab.muted[PC] = true;
    lab.accept(PC);
    // El usuario ve que se unió y cierra la ventana.
    lab.command(PC, Command::CancelPairing);
    lab.run(5 * SECOND);
    assert_eq!((lab.records_of(PC).len(), lab.records_of(PHONE).len()), (1, 0));
    lab.muted[PC] = false;
    lab.run(2 * SECOND);
    lab.assert_united(PHONE, "con la repetida");
    let replies = &lab.devices[PC].pairing[said..];
    assert!(replies.len() >= 5 && replies.iter().all(|letter| letter.data == replies[0].data));
    assert_eq!(kind_of(&replies[0].data), Some(PairKind::Accept));
}

#[test]
fn a_lo_repetido_se_contesta_lo_mismo() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    let from = at(NEIGHBOR, PHONE_PORT);
    let by_code = knocks(&text).remove(1);
    let proof = lab.proof_from(from, &text);
    let same = |lab: &mut Lab, message: &[u8], kind: PairKind| {
        let said = lab.said(PC);
        (0..3).for_each(|_| lab.knock(PC, from, message));
        let replies: Vec<_> =
            lab.devices[PC].pairing[said..].iter().map(|l| (l.to, l.data.clone())).collect();
        assert_eq!(replies.len(), 3);
        assert!(replies.iter().all(|reply| kind_of(&reply.1) == Some(kind)));
        // Este se cifra cada vez, porque dice a qué contesta.
        assert!(kind == PairKind::Confirm || replies.iter().all(|reply| *reply == replies[0]), "{kind:?}");
    };
    same(&mut lab, &by_code, PairKind::PcProof);
    same(&mut lab, &proof, PairKind::Confirm);
    same(&mut lab, &by_code, PairKind::PcProof);
    lab.decline();
    same(&mut lab, &proof, PairKind::Refuse);
    assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?", "código: Declined"]);

    // De cerca: primero «espera», y con el número escrito, siempre la misma respuesta.
    let near = knocks(&text).remove(2);
    same(&mut lab, &near, PairKind::Prompt);
    lab.write("123456");
    same(&mut lab, &near, PairKind::PcProof);
}

#[test]
fn el_celular_insiste_menos_cuando_el_pc_pide_esperar() {
    for (heard, times) in [(false, 4), (true, 1)] {
        let mut lab = Lab::strangers();
        lab.open_door(PC, false);
        lab.muted[PC] = !heard;
        lab.choose_pc(PHONE);
        lab.run(SECOND);
        assert_eq!(lab.said(PHONE), times, "hasta que le contestan, con prisa");
        lab.muted[PC] = false;
        lab.run(SECOND);
        let said = lab.said(PHONE);
        assert_eq!(said, times + 1, "sin recuperar los que se ahorró");
        lab.run(10 * SECOND);
        assert_eq!(lab.said(PHONE) - said, 10, "después, cada segundo");
    }
}

/// Tras el tercer fallo el celular ya no está para repetir que ese tampoco era. Si se perdiera el único aviso, el
/// PC culparía a la red en vez de decir que no coincidió.
#[test]
fn el_ultimo_aviso_llega_aunque_se_pierda_uno() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    let mut warnings = 0;
    lab.meddler = Some(Box::new(move |letter| {
        warnings += usize::from(kind_of(&letter.data) == Some(PairKind::Wrong));
        let lost = warnings == 3 && kind_of(&letter.data) == Some(PairKind::Wrong);
        if lost {
            vec![]
        } else {
            vec![letter]
        }
    }));
    lab.choose_pc(PHONE);
    lab.run(ms(20));
    let wrong = mistaken(&lab.digits(PHONE));
    for _ in 0..3 {
        lab.write(&wrong);
        lab.run(ms(20));
    }
    assert_eq!(lab.last_seen_by(PC), "código: WrongDigits");
}

/// Una copia del aviso de que un número no era llega cuando ya se escribió el siguiente.
#[test]
fn un_aviso_atrasado_no_gasta_el_numero_siguiente() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.choose_pc(PHONE);
    lab.run(ms(20));
    let digits = lab.digits(PHONE);
    let wrong = mistaken(&digits);
    lab.write(&wrong);
    lab.run(ms(20));
    let old = lab.devices[PHONE].pairing.iter().rev().find(|l| kind_of(&l.data) == Some(PairKind::Wrong));
    let old = old.unwrap().clone();
    lab.muted = [true; 3];
    lab.write(&digits);
    for _ in 0..3 {
        lab.knock(PC, old.from, &old.data);
    }
    lab.muted = [false; 3];
    lab.run(2 * SECOND);
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?", "{:?}", lab.seen_by(PC));
}

// ---------------------------------------------------------------- Un intruso

/// Pasa todo lo que se dicen por alguien que cambia un byte del cuerpo de los mensajes de un tipo:
/// el que está a `eighths` octavos de su principio.
fn altering(kind: PairKind, eighths: usize, only_first: bool) -> Meddler {
    let mut done = false;
    Box::new(move |mut letter| {
        if kind_of(&letter.data) == Some(kind) && !(only_first && done) {
            done = true;
            let place = PAIR_HEADER_LEN + (letter.data.len() - PAIR_HEADER_LEN) * eighths / 8;
            if let Some(byte) = letter.data.get_mut(place) {
                *byte ^= 0x10;
            }
        }
        vec![letter]
    })
}

#[test]
fn cambiar_un_mensaje_por_el_camino_no_engana_a_nadie() {
    let every =
        |(near, kind)| (0..8).flat_map(move |place| [(near, kind, place, true), (near, kind, place, false)]);
    let ways = [false, true].into_iter().flat_map(|near| PairKind::ALL.map(|kind| (near, kind)));
    for (near, kind, eighths, only_first) in ways.flat_map(every) {
        let mut lab = Lab::strangers();
        let text = lab.open_door(PC, false);
        lab.meddler = Some(altering(kind, eighths, only_first));
        if near {
            lab.choose_pc(PHONE);
        } else {
            lab.read_code(PHONE, &text);
        }
        // Lo que tarda el usuario en buscar las casillas y escribir.
        lab.run(ms(1_500));
        lab.attend(PHONE, 30 * SECOND);
        let times = if only_first { "una vez" } else { "siempre" };
        let what = format!("de cerca {near}, {kind:?} en {eighths}/8 {times}");
        let (at_pc, at_phone) = (lab.records_of(PC), lab.records_of(PHONE));
        assert!(at_pc.iter().all(|record| record.id == lab.id(PHONE)), "{what}");
        assert!(at_phone.iter().all(|record| record.id == lab.id(PC)), "{what}");
        let needed = [PairKind::Ask, PairKind::PcProof, PairKind::PhoneProof, PairKind::Accept];
        if only_first || !needed.contains(&kind) {
            lab.assert_united(PHONE, &what);
        } else {
            assert!(at_phone.is_empty(), "{what}");
            assert_eq!(at_pc.len(), usize::from(kind == PairKind::Accept), "{what}");
        }
    }
}

/// Graba una unión entera y la repite, desde su dirección, en la misma puerta y en otra posterior.
#[test]
fn repetir_lo_que_otros_se_dijeron_no_sirve_de_nada() {
    for near in [false, true] {
        let mut lab = Lab::strangers();
        let text = lab.open_door(PC, false);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let tape = heard.clone();
        lab.meddler = Some(Box::new(move |letter| {
            tape.borrow_mut().push(letter.clone());
            vec![letter]
        }));
        if near {
            lab.choose_pc(PHONE);
        } else {
            lab.read_code(PHONE, &text);
        }
        lab.run(ms(20));
        let replay = |lab: &mut Lab| {
            let letters: Vec<_> = heard.borrow().iter().map(|l: &Letter| (l.to, l.data.clone())).collect();
            for (to, data) in letters {
                let who = if to.port() == PC_PORT { PC } else { PHONE };
                lab.knock(who, at(NEIGHBOR, to.port() + 1), &data);
            }
        };
        replay(&mut lab);
        lab.attend(PHONE, 3 * SECOND);
        lab.assert_united(PHONE, "a pesar de las repeticiones");
        lab.run(SECOND);
        let (key, events) = (lab.records_of(PC)[0].pair_key, lab.seen_by(PC).len());
        replay(&mut lab);
        lab.run(SECOND);
        assert_eq!((lab.records_of(PC)[0].pair_key, lab.seen_by(PC).len()), (key, events));

        lab.command(PHONE, Command::Forget { peer: lab.id(PC) });
        lab.run(2 * SECOND);
        lab.forget_events();
        lab.open_door(PC, false);
        replay(&mut lab);
        lab.write("123456");
        lab.run(15 * SECOND);
        assert!(lab.records_of(PC).is_empty());
        let asked = lab.seen_by(PC).iter().any(|seen| seen.starts_with('¿'));
        assert!(!asked, "Windows no llega a preguntar: {:?}", lab.seen_by(PC));
    }
}

/// Alguien fotografió el código y contesta al celular antes que el PC.
#[test]
fn contestar_por_el_pc_no_engana_al_celular() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    let invite = PairInvite::from_text(&text).unwrap();
    let (intruder, secret) = (someone(), Secret::of_code(false, &invite.secret));
    lab.meddler = Some(Box::new(move |letter| {
        let mut letters = Vec::new();
        if let Some(PairPacket { kind: PairKind::Ask, session, body }) = PairPacket::read(&letter.data) {
            let ask = mirror_proto::decode(body).unwrap();
            let fake = Agreement::new(&intruder, "PC de la sala", &secret, &[1; 32], session, &ask).unwrap();
            letters.push(Letter { from: pc_addr(), to: letter.from, data: fake.proof().to_vec() });
        }
        letters.push(letter);
        letters
    }));
    lab.read_code(PHONE, &text);
    lab.attend(PHONE, SECOND);
    lab.assert_united(PHONE, "con el PC de verdad");
}

/// Se adelanta al celular con el mismo nombre. El usuario vería la pregunta que espera, y diría que sí.
#[test]
fn adelantarse_con_el_codigo_a_la_vista_no_sirve() {
    for intruder_first in [true, false] {
        let mut lab = Lab::strangers();
        lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(66));
        let text = lab.open_door(PC, false);
        let order = if intruder_first { [INTRUDER, PHONE] } else { [PHONE, INTRUDER] };
        for phone in order {
            lab.read_code(phone, &text);
            lab.run(ms(5));
        }
        lab.run(ms(20));
        assert_eq!(lab.seen_by(PC), ["código", "¿aceptas a moto g(60)?", "código: Reused"]);
        lab.accept(PC);
        lab.run(SECOND);
        for phone in order {
            assert_eq!(lab.last_seen_by(phone), "falla: Expired");
        }
        assert!(lab.records_of(PC).is_empty(), "no entra ninguno: no hay forma de distinguirlos");
        // El código nuevo solo lo lee quien está delante. Si por quien se preguntó fue el intruso, espera a que calle.
        let text = lab.code(PC).unwrap();
        lab.read_code(PHONE, &text);
        lab.attend(PHONE, if intruder_first { 14 * SECOND } else { SECOND });
        lab.assert_united(PHONE, "con el código nuevo");
    }
}

/// El intruso, además de cortar, se guarda el primer aviso de que falta aceptar, y mientras tanto le dice al celular
/// que espere. Se lo entrega cuando el PC ya pregunta por él.
#[test]
fn guardarse_el_primer_aviso_tampoco_sirve() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(66));
    lab.meddler = Some(Box::new(|letter| {
        let kept = kind_of(&letter.data) == Some(PairKind::Confirm);
        (!kept).then_some(letter).into_iter().collect()
    }));
    let text = lab.open_door(PC, false);
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?");
    let mut sent = lab.devices[PC].pairing.iter();
    let kept = sent.find(|letter| kind_of(&letter.data) == Some(PairKind::Confirm)).unwrap().data.clone();
    let wait = pair_datagram(PairKind::Prompt, PairPacket::read(&kept).unwrap().session, &());
    let phone = at([192, 168, 1, 20], PHONE_PORT);
    let isolated = move |letter: &Letter| letter.from != phone && letter.to != phone;
    lab.meddler = Some(Box::new(move |letter| Some(letter).filter(isolated).into_iter().collect()));
    while lab.last_seen_by(PC) != "código: NoAnswer" {
        lab.run(ms(500));
        lab.knock(PHONE, pc_addr(), &wait);
    }
    let text = lab.code(PC).unwrap();
    lab.read_code(INTRUDER, &text);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?", "pregunta por el intruso");
    lab.knock(PHONE, pc_addr(), &kept);
    lab.run(ms(20));
    assert_eq!(lab.seen_by(PHONE), [""; 0], "el celular no puede decir que falta aceptar");
}

/// El intruso ve la pantalla del PC y además corta todo lo que se dicen él y el celular. El PC da a este por ido,
/// enseña otro código y acaba preguntando por el intruso, que lleva el mismo nombre. Lo que queda es mirar si el
/// celular dice que falta aceptar: para entonces ya no puede decirlo, le repitan lo que le repitan.
#[test]
fn aislar_al_celular_y_hablarle_por_el_pc_no_sirve() {
    for forged in [false, true] {
        let mut lab = Lab::strangers();
        lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(66));
        let text = lab.open_door(PC, false);
        lab.read_code(PHONE, &text);
        lab.run(3 * SECOND);
        assert_eq!(lab.last_seen_by(PHONE), "falta aceptar");
        let phone = at([192, 168, 1, 20], PHONE_PORT);
        let confirms = lab.devices[PC].pairing.iter().filter(|l| kind_of(&l.data) == Some(PairKind::Confirm));
        let mut recorded: Vec<_> = confirms.map(|letter| letter.data.clone()).collect();
        assert!(recorded.len() > 2, "la prueba no prueba nada: {}", recorded.len());
        if forged {
            // «Espera» no va firmado: lo puede decir cualquiera.
            let session = PairPacket::read(&recorded[0]).unwrap().session;
            recorded = vec![pair_datagram(PairKind::Prompt, session, &())];
        }
        let isolated = move |letter: &Letter| letter.from != phone && letter.to != phone;
        lab.meddler = Some(Box::new(move |letter| Some(letter).filter(isolated).into_iter().collect()));
        for message in recorded.iter().cycle() {
            lab.run(ms(500));
            lab.knock(PHONE, pc_addr(), message);
            if lab.last_seen_by(PC) == "código: NoAnswer" {
                break;
            }
            assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?");
        }
        let text = lab.code(PC).unwrap();
        lab.read_code(INTRUDER, &text);
        lab.run(ms(20));
        assert_eq!(lab.last_seen_by(PC), "¿aceptas a moto g(60)?", "pregunta por el intruso");
        assert_eq!(lab.last_seen_by(PHONE), "falla: NoAnswer", "con «espera» a secas: {forged}");
    }
}

/// Aislar al celular da diez segundos en los que él aún dice que falta aceptar. Si en ellos la pregunta termina por
/// otra cosa, Windows no puede hacer otra por el intruso, que ya leyó el código nuevo.
#[test]
fn terminar_la_pregunta_de_otra_forma_tampoco_sirve() {
    for ending in ["usar el mismo código", "no contestar a Windows", "decir que no", "volver a abrir"] {
        let mut lab = Lab::strangers();
        lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(66));
        let text = lab.open_door(PC, false);
        lab.read_code(PHONE, &text);
        lab.run(if ending == "no contestar a Windows" { ms(64_900) } else { ms(20) });
        assert_eq!(lab.last_seen_by(PHONE), "falta aceptar");
        let phone = at([192, 168, 1, 20], PHONE_PORT);
        let isolated = move |letter: &Letter| letter.from != phone && letter.to != phone;
        lab.meddler = Some(Box::new(move |letter| Some(letter).filter(isolated).into_iter().collect()));
        match ending {
            "usar el mismo código" => lab.read_code(INTRUDER, &text),
            "no contestar a Windows" => {}
            "decir que no" => lab.decline(),
            _ => _ = lab.open_door(PC, false),
        }
        lab.run(ms(200));
        let since = lab.devices[PC].events.len();
        let text = lab.code(PC).unwrap();
        lab.read_code(INTRUDER, &text);
        let asked = |lab: &Lab| {
            let asks = |(_, event): &(Instant, Event)| matches!(event, Event::PairingApproval { .. });
            lab.devices[PC].events[since..].iter().any(asks)
        };
        let started = lab.now;
        while !asked(&lab) {
            lab.run(ms(100));
            assert!(lab.now < started + 15 * SECOND, "{ending}: le tiene que tocar");
        }
        assert_eq!(lab.last_seen_by(PHONE), "falla: NoAnswer", "{ending}");
    }
}

/// De cerca, el intruso pide sitio antes y con el mismo nombre. El usuario escribe lo que ve en su
/// celular, y al intruso no le sirve.
#[test]
fn adelantarse_de_cerca_tampoco() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(66));
    lab.open_door(PC, false);
    lab.choose_pc(INTRUDER);
    lab.run(ms(5));
    lab.choose_pc(PHONE);
    lab.attend(PHONE, 10 * SECOND);
    assert_eq!(lab.last_seen_by(INTRUDER), "falla: WrongDigits");
    lab.assert_united(PHONE, "cuando le toca");
    assert_eq!(lab.records_of(PC).len(), 1);
}

/// El usuario se une de cerca, y otro ve en la pantalla del PC el código y el nombre de ese celular. Si
/// Windows preguntara por el intruso, sería justo cuando el usuario espera esa pregunta: diría que sí.
#[test]
fn adelantarse_con_el_codigo_a_quien_se_une_de_cerca_tampoco() {
    for wrong_first in [false, true] {
        let mut lab = Lab::strangers();
        lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(66));
        let text = lab.open_door(PC, false);
        lab.choose_pc(PHONE);
        lab.run(ms(20));
        lab.read_code(INTRUDER, &text);
        // El usuario tarda en escribirlo. Si se equivoca, ya se sabe que tiene ese celular delante.
        lab.run(40 * SECOND);
        let digits = lab.digits(PHONE);
        if wrong_first {
            lab.write(&mistaken(&digits));
            lab.run(60 * SECOND);
        }
        assert!(!lab.seen_by(PC).iter().any(|seen| seen.starts_with('¿')), "{:?}", lab.seen_by(PC));
        assert!(lab.seen_by(INTRUDER).is_empty(), "sigue intentándolo: si no, esto no prueba nada");
        lab.write(&digits);
        lab.run(ms(20));
        lab.accept(PC);
        lab.run(SECOND);
        lab.assert_united(PHONE, "el que enseñaba ese número");
        assert_eq!(lab.records_of(PC).len(), 1);
    }
}

/// Se hace pasar por el PC en la lista, y prueba números hasta donde le dejan.
#[test]
fn un_pc_impostor_solo_puede_probar_tres_numeros() {
    let mut lab = Lab::strangers();
    lab.add(config(DeviceKind::Pc, "PC de la sala"), PC_PORT, wifi(66));
    lab.open_door(INTRUDER, false);
    lab.command(PHONE, Command::JoinNear { addr: at([192, 168, 1, 66], PC_PORT) });
    lab.run(ms(20));
    let wrong = mistaken(&lab.digits(PHONE));
    for _ in 0..10 {
        lab.command(INTRUDER, Command::PairingNumber { digits: wrong.clone() });
        lab.run(ms(20));
    }
    let digits = lab.digits(PHONE);
    lab.command(INTRUDER, Command::PairingNumber { digits });
    lab.run(5 * SECOND);
    assert_eq!(lab.last_seen_by(PHONE), "falla: WrongDigits");
    assert!(lab.records_of(PHONE).is_empty() && lab.records_of(INTRUDER).is_empty());
}

/// Mensajes casi buenos, en cualquier momento y desde cualquier vecino: ni rompen nada ni cuelan a nadie.
#[test]
fn una_lluvia_de_mensajes_estropeados_no_rompe_nada() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut roll = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) as usize % limit
    };
    for near in [false, true] {
        let mut lab = Lab::strangers();
        let text = lab.open_door(PC, false);
        lab.command(PHONE, Command::Seek { on: true });
        if near {
            lab.choose_pc(PHONE);
        } else {
            lab.read_code(PHONE, &text);
        }
        for round in 0..6_000 {
            match round {
                2_000 if near => lab.write(&mistaken(&lab.digits(PHONE))),
                4_000 if near => lab.write(&lab.digits(PHONE)),
                _ if round % 20 == 0 => lab.run(ms(30)),
                _ => {}
            }
            // Algo que de verdad se dijeron, con algún byte cambiado o recortado, a cualquiera de los dos.
            let spoken = &lab.devices[roll(2)].pairing;
            let Some(letter) = spoken.get(roll(spoken.len().max(1))) else { continue };
            let mut data = letter.data.clone();
            for _ in 0..1 + roll(3) {
                match roll(4) {
                    0 => data[2] = 1 + roll(10) as u8,
                    1 => data.truncate(PAIR_HEADER_LEN + roll(data.len() - PAIR_HEADER_LEN + 1)),
                    2 => data.push(roll(256) as u8),
                    _ => {
                        let place = roll(data.len());
                        data[place] ^= 1 << roll(8);
                    }
                }
            }
            let from = [192, 168, 1, 100 + roll(150) as u8];
            let (who, port) = [(PC, PHONE_PORT), (PHONE, PC_PORT)][roll(2)];
            lab.knock(who, at(from, port), &data);
        }
        for (who, other) in [(PC, PHONE), (PHONE, PC)] {
            assert!(lab.records_of(who).iter().all(|record| record.id == lab.id(other)));
        }
        // Y todo sigue funcionando.
        lab.command(PHONE, Command::CancelJoin);
        lab.forget_events();
        let text = lab.open_door(PC, false);
        lab.read_code(PHONE, &text);
        lab.attend(PHONE, 2 * SECOND);
        lab.assert_united(PHONE, "después de la lluvia");
    }
}

#[test]
fn una_avalancha_no_agota_al_pc() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    let ask = knocks(&text).remove(1);
    (0..500).for_each(|_| lab.knock(PC, at(NEIGHBOR, PHONE_PORT), &ask));
    assert!(lab.said(PC) <= 40, "contestó {} veces en un instante", lab.said(PC));
    // Y no estorba a los demás.
    lab.read_code(PHONE, &text);
    lab.run(ms(20));
    assert_eq!(lab.last_seen_by(PHONE), "falta aceptar");
}

// ---------------------------------------------------------------- La búsqueda

#[test]
fn la_lista_de_pc_cercanos_sigue_lo_que_hay() {
    let mut lab = Lab::strangers();
    let office = lab.add(config(DeviceKind::Pc, "PC del estudio"), PC_PORT, wifi(6));
    lab.command(PHONE, Command::Seek { on: true });
    lab.run(3 * SECOND);
    assert_eq!(lab.seen_by(PHONE), ["cerca: "], "ninguno tiene abierta la pantalla de unir");
    lab.open_door(PC, false);
    lab.run(SECOND);
    lab.open_door(office, false);
    lab.run(30 * SECOND);
    let both = "cerca: PC de la sala, PC del estudio";
    assert_eq!(lab.seen_by(PHONE), ["cerca: ", "cerca: PC de la sala", both], "solo se avisa si cambia");
    // Cerrar y volver a abrir no lo duplica.
    lab.command(PC, Command::CancelPairing);
    lab.open_door(PC, false);
    lab.run(5 * SECOND);
    assert_eq!(lab.last_seen_by(PHONE), both);
    let since = lab.now;
    lab.command(PC, Command::CancelPairing);
    lab.run(5 * SECOND);
    assert_eq!(lab.last_seen_by(PHONE), "cerca: PC del estudio");
    let gone = lab.when(PHONE, since, |e| matches!(e, Event::Near { .. })).unwrap();
    assert!(gone <= 4 * SECOND, "{gone:?}");
    // Volver a pedirla la repite; apagarla la calla.
    lab.command(PHONE, Command::Seek { on: true });
    assert_eq!(lab.last_seen_by(PHONE), "cerca: PC del estudio");
    lab.command(PHONE, Command::Seek { on: false });
    let (said, seen) = (lab.said(PHONE), lab.seen_by(PHONE).len());
    lab.run(30 * SECOND);
    assert_eq!((lab.said(PHONE), lab.seen_by(PHONE).len()), (said, seen));
    assert_eq!(lab.devices[PHONE].wake, None);
}

#[test]
fn una_busqueda_olvidada_se_apaga_sola() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.command(PHONE, Command::Seek { on: true });
    lab.run(590 * SECOND);
    assert_eq!(lab.last_seen_by(PHONE), "cerca: PC de la sala");
    lab.run(30 * SECOND);
    assert_eq!(lab.last_seen_by(PHONE), "cerca: ");
    let said = lab.said(PHONE);
    lab.run(60 * SECOND);
    assert_eq!(lab.said(PHONE), said);
}

/// Un PC por cable y por Wi-Fi a la vez contesta desde las dos direcciones.
#[test]
fn el_mismo_pc_no_sale_dos_veces_en_la_lista() {
    let mut lab = Lab::strangers();
    lab.open_door(PC, false);
    lab.command(PHONE, Command::Seek { on: true });
    lab.run(ms(10));
    let mut answers: Vec<_> = lab.devices[PC].pairing.iter().map(|letter| letter.data.clone()).collect();
    let answer = answers.pop().unwrap();
    let seen = lab.seen_by(PHONE).len();
    lab.knock(PHONE, at([192, 168, 1, 8], PC_PORT), &answer);
    assert_eq!(lab.seen_by(PHONE).len(), seen);
    // La respuesta a otra búsqueda, o de alguien que no la oyó, no vale.
    let PairPacket { session, body, .. } = PairPacket::read(&answer).unwrap();
    let Here { mut tag, name } = mirror_proto::decode(body).unwrap();
    let here =
        |session, tag, name: &str| pair_datagram(PairKind::Here, session, &Here { tag, name: name.into() });
    tag[0] ^= 1;
    lab.knock(PHONE, at([192, 168, 1, 9], PC_PORT), &here([9; 8], tag, &name));
    assert_eq!(lab.seen_by(PHONE).len(), seen);
    // Ni la de quien no es vecino, aunque de algún modo oyera la pregunta.
    tag[0] ^= 1;
    lab.knock(PHONE, at_text(HOME, PC_PORT), &here([9; 8], tag, &name));
    assert_eq!(lab.seen_by(PHONE).len(), seen);
    // Quien inventa equipos no llena la memoria, y sus nombres llegan limpios.
    for i in 0..60u8 {
        lab.knock(PHONE, at([192, 168, 1, 100 + i], PC_PORT), &here([i; 8], tag, "\u{202E}PC\n"));
    }
    let near = lab.last_seen_by(PHONE);
    assert_eq!((near.split(", ").count(), near.ends_with(", PC")), (16, true), "{near:?}");
    assert_ne!(session, [0; 8]);
}

// ---------------------------------------------------------------- Otras versiones

#[test]
fn un_codigo_de_otra_version_dice_que_hay_que_actualizar() {
    let mut lab = Lab::strangers();
    for (text, reason) in [
        ("SLIPCAST7:AQEBAQEBAQECAgICAgICAg", "falla: Outdated"),
        ("https://otra.app", "falla: NotAnInvite"),
        ("SLIPCAST1:ABC", "falla: Corrupt"),
    ] {
        lab.read_code(PHONE, text);
        assert_eq!((lab.last_seen_by(PHONE).as_str(), lab.said(PHONE)), (reason, 0));
    }
}

#[test]
fn a_quien_se_une_con_otra_version_no_se_le_contesta() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    for mut message in knocks(&text) {
        for version in [1, 2, 4] {
            message[1] = version;
            lab.knock(PC, at(NEIGHBOR, PHONE_PORT), &message);
        }
    }
    assert_eq!((lab.said(PC), lab.seen_by(PC).len()), (0, 1));
}

/// Un celular no abre puertas, y un PC no llama a ninguna.
#[test]
fn cada_uno_hace_solo_su_papel() {
    let mut lab = Lab::strangers();
    let text = lab.open_door(PC, false);
    lab.command(PHONE, Command::BeginPairing { cable: false });
    lab.command(PHONE, Command::PairingNumber { digits: "123456".into() });
    lab.command(PHONE, Command::ApprovePairing { token: 1, yes: true });
    assert!(lab.seen_by(PHONE).is_empty(), "no enseña ningún código");
    lab.forget_events();
    lab.command(PC, Command::Seek { on: true });
    lab.command(PC, Command::JoinNear { addr: at([192, 168, 1, 20], PHONE_PORT) });
    lab.read_code(PC, &text);
    lab.run(SECOND);
    for who in [PC, PHONE] {
        assert_eq!((lab.said(who), lab.seen_by(who)), (0, vec![]));
    }
}
