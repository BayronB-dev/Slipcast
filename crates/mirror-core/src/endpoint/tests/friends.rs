//! Encender el PC con la ayuda de un equipo que se queda en casa. El celular y él no están
//! emparejados: los presenta el PC.

use super::*;
use crate::crypto::seal;
use crate::identity::Identity;
use mirror_proto::DeviceKind::{Pc, Phone, Watcher};

const HELPER: usize = 2;
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const HOUR: Duration = Duration::from_secs(3_600);

impl Lab {
    /// Un PC, un celular y un televisor que hace de ayudante, los tres en casa y con nube.
    fn house() -> Self {
        let mut lab = Self::strangers();
        lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
        lab.add(config(Watcher, "Televisor"), PHONE_PORT, wifi(30));
        lab.pair(PHONE);
        lab.pair(HELPER);
        lab.run(SECOND);
        lab
    }

    /// Otro PC en la misma casa, emparejado con el celular y con el ayudante.
    fn add_office(&mut self) -> usize {
        let office = self.add(config(Pc, "PC del estudio"), PC_PORT, wifi(6));
        self.command(office, Command::SetCloudUrl(Some(URL.into())));
        self.pair_with(office, PHONE);
        self.pair_with(office, HELPER);
        self.run(SECOND);
        office
    }

    fn add_phone(&mut self, name: &str, last: u8) -> usize {
        let phone = self.add(config(Phone, name), PHONE_PORT, wifi(last));
        self.pair(phone);
        self.run(SECOND);
        phone
    }

    /// El usuario cambia en los ajustes para qué sirve ese equipo, y la app se vuelve a abrir.
    fn convert(&mut self, who: usize, kind: DeviceKind) {
        self.devices[who].config.kind = kind;
        self.restart(who);
    }

    /// Una red que no reparte lo que se envía a todos.
    fn stop_broadcasts(&mut self) {
        let worlds = self.devices.iter_mut().map(|device| &mut device.hub.common.world);
        worlds.flat_map(|world| &mut world.interfaces).for_each(|i| i.broadcast = None);
    }

    fn records(&self, who: usize) -> Vec<PeerRecord> {
        self.devices[who].hub.records()
    }

    /// Lo que sabe un equipo de otro, emparejado o presentado por `via`.
    fn known(&self, who: usize, other: usize, via: Option<usize>) -> PeerRecord {
        let key = (self.id(other), via.map(|pc| self.id(pc)));
        self.records(who).into_iter().find(|r| (r.id, r.via) == key).expect("no lo conoce")
    }

    /// A quién le presentaron, y qué PC.
    fn friends(&self, who: usize) -> BTreeSet<(usize, usize)> {
        let place = |id| self.devices.iter().position(|device| device.id == id).unwrap();
        self.records(who).iter().filter_map(|r| Some((place(r.id), place(r.via?)))).collect()
    }

    fn told_gone(&self, who: usize, other: usize, via: Option<usize>) -> bool {
        let gone = (self.id(other), via.map(|pc| self.id(pc)));
        let is = |e: &Event| matches!(e, Event::PeerGone { peer, via } if (*peer, *via) == gone);
        self.find(who, |e| is(e).then_some(())).is_some()
    }

    /// Peticiones de encendido que le llegaron a quien usa el núcleo del ayudante.
    fn asked(&self, helper: usize) -> Vec<(u64, DeviceId, DeviceId)> {
        let asked = self.devices[helper].events.iter().filter_map(|(_, event)| match event {
            Event::Signal { peer, msg_id, body: SignalBody::Wake { target, macs } } => {
                assert_eq!(macs[..], [MAC]);
                Some((*msg_id, *peer, *target))
            }
            _ => None,
        });
        asked.collect()
    }

    /// El celular pide encender un PC y el ayudante contesta: lo que tarda en saberlo, o nada si
    /// no lo consigue.
    fn wake(&mut self, phone: usize, helper: usize, pc: usize) -> Option<Duration> {
        self.forget_events();
        let (since, target) = (self.now, self.id(pc));
        let body = SignalBody::Wake { target, macs: vec![MAC] };
        self.command(phone, Command::Signal { peer: self.id(helper), body });
        let is_answer =
            |e: &Event| matches!(e, Event::Signal { body: SignalBody::WakeAck { sent: true, .. }, .. });
        let mut served = false;
        while self.now < since + 10 * SECOND {
            self.run(ms(10));
            if let Some((request, peer, asked)) = self.asked(helper).first().copied().filter(|_| !served) {
                assert_eq!((peer, asked), (self.id(phone), target));
                let body = SignalBody::WakeAck { request, sent: true };
                self.command(helper, Command::Signal { peer, body });
                served = true;
            }
        }
        assert_eq!(self.asked(helper).len(), usize::from(served), "se atiende una vez aunque se repita");
        let answers = self.devices[phone].events.iter().filter(|(_, event)| is_answer(event)).count();
        assert!(answers <= 1, "y se contesta una vez");
        self.when(phone, since, is_answer)
    }

    /// Entrega un mensaje bien cifrado que el núcleo del emisor nunca enviaría.
    fn whisper(&mut self, from: usize, to: usize, key: &[u8; 32], body: SignalBody) {
        let msg_id = u64::from_le_bytes(random());
        let signal = Signal { ts_ms: self.unix_ms(0), msg_id, body };
        let envelope = seal(key, self.id(from), self.id(to), &signal);
        let ip = |who: usize| self.devices[who].hub.common.world.interfaces[0].ip;
        let (source, local) = (SocketAddr::new(ip(from), self.devices[from].port), ip(to));
        self.act(to, |hub, now| hub.datagram(source, local, &envelope, now));
    }

    /// Lo que va por el aire hacia un equipo.
    fn on_the_way(&self, who: usize) -> Vec<(SocketAddr, SocketAddr, Vec<u8>)> {
        let datagrams = self.flying.values().filter_map(|(to, parcel)| match parcel {
            Parcel::Datagram { from, to: local, data } if *to == who => Some((*from, *local, data.clone())),
            _ => None,
        });
        datagrams.collect()
    }

    fn replay(&mut self, who: usize, recorded: &[(SocketAddr, SocketAddr, Vec<u8>)]) {
        for (from, to, data) in recorded.iter().cloned() {
            self.fly(who, ms(1), Parcel::Datagram { from, to, data });
        }
        self.run(SECOND);
    }
}

fn state(kind: DeviceKind, name: &str) -> HostState {
    HostState {
        kind,
        name: name.into(),
        app_version: "0.1.0".into(),
        user_session: true,
        locked: false,
        busy: false,
        macs: Vec::new(),
        wake_ready: false,
        remote_ready: false,
        codecs: Vec::new(),
    }
}

// ---------------------------------------------------------------- Presentar

#[test]
fn el_pc_presenta_a_los_celulares_y_al_ayudante() {
    const OTHER: usize = 3;
    // Dé igual a quién se empareje antes.
    for order in [[PHONE, HELPER, OTHER], [HELPER, OTHER, PHONE]] {
        let mut lab = Lab::strangers();
        lab.add(config(Watcher, "Televisor"), PHONE_PORT, wifi(30));
        lab.add(config(Phone, "otro"), PHONE_PORT, wifi(21));
        order.into_iter().for_each(|who| lab.pair(who));
        lab.run(ms(200));
        assert_eq!(lab.friends(HELPER), [(PHONE, PC), (OTHER, PC)].into());
        assert_eq!(lab.friends(PHONE), [(HELPER, PC)].into(), "a los celulares, entre sí, no");
        assert_eq!(lab.friends(OTHER), [(HELPER, PC)].into());
        assert!(lab.friends(PC).is_empty());

        let (helper, phone) = (lab.known(PHONE, HELPER, Some(PC)), lab.known(HELPER, PHONE, Some(PC)));
        assert_eq!(helper.pair_key, phone.pair_key);
        assert_ne!(helper.pair_key, lab.known(OTHER, HELPER, Some(PC)).pair_key, "cada pareja, la suya");
        assert_eq!((helper.kind, helper.name.as_str()), (Watcher, "Televisor"));
        assert_eq!((phone.kind, phone.name.as_str()), (Phone, "moto g(60)"));
        assert_eq!(helper.known_addrs, [at([192, 168, 1, 30], PHONE_PORT)]);
        assert!(
            phone.known_addrs.is_empty(),
            "el ayudante solo contesta: no necesita saber dónde está nadie"
        );
        // Para guardarlo, pero sin celebrar un emparejamiento que nadie hizo.
        let told = lab.find(PHONE, |event| match event {
            Event::PeerUpdated { peer, newly_paired } if peer.via.is_some() => Some(*newly_paired),
            _ => None,
        });
        assert_eq!(told, Some(false));
    }
}

#[test]
fn lo_presentado_queda_guardado_y_no_se_vuelve_a_contar() {
    let mut lab = Lab::house();
    lab.forget_events();
    for who in [PHONE, HELPER, PC] {
        lab.restart(who);
        lab.run(SECOND);
    }
    let told = |e: &Event| matches!(e, Event::PeerUpdated { .. } | Event::PeerGone { .. });
    for who in [PC, PHONE, HELPER] {
        assert!(lab.find(who, |e| told(e).then(|| e.clone())).is_none(), "no cambió nada");
    }
    assert_eq!((lab.friends(PHONE), lab.friends(HELPER)), ([(HELPER, PC)].into(), [(PHONE, PC)].into()));
    // Y ya está todo dicho.
    let sent: Vec<_> = lab.devices.iter().map(|device| device.sent).collect();
    lab.run(20 * SECOND);
    assert_eq!([lab.devices[PHONE].wake, lab.devices[HELPER].wake], [None, None]);
    assert_eq!([lab.devices[PHONE].sent, lab.devices[HELPER].sent], [sent[PHONE], sent[HELPER]]);
}

/// Casi todas las casas: un PC, un celular y nadie más. No hay a quién presentar, y cada mensaje de
/// más despierta a un celular que duerme o que busca en vano a un PC apagado.
#[test]
fn sin_ayudantes_no_hay_nada_que_contar() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(60 * SECOND);
    // Al unirse, el pase para la nube y que lo recibió. Entonces está despierto.
    let before = [PC, PHONE].map(|who| lab.devices[who].envelopes);
    for who in [PC, PHONE, PC] {
        lab.restart(who);
        lab.run(60 * SECOND);
    }
    // El celular sale, vuelve y se duerme, primero con el PC en marcha y luego apagado.
    for pc_is_on in [true, false] {
        if !pc_is_on {
            lab.switch_off(PC);
        }
        for network in [mobile(), wifi(20), wifi(21)] {
            lab.devices[PHONE].hub.common.world.interfaces = network;
            lab.act(PHONE, |hub, now| hub.network_changed(true, now));
            lab.run(60 * SECOND);
        }
    }
    lab.switch_off(PHONE);
    lab.switch_on(PC);
    lab.run(60 * SECOND);
    lab.switch_on(PHONE);
    lab.run(60 * SECOND);
    assert_eq!([PC, PHONE].map(|who| lab.devices[who].envelopes), before);

    // El día que haya uno, se enteran.
    lab.add(config(Watcher, "Televisor"), PHONE_PORT, wifi(30));
    lab.pair(HELPER);
    lab.run(SECOND);
    assert_eq!((lab.friends(PHONE), lab.friends(HELPER)), ([(HELPER, PC)].into(), [(PHONE, PC)].into()));
}

#[test]
fn el_ayudante_cuenta_su_nombre_y_su_direccion_aunque_no_abra_sesiones() {
    let mut lab = Lab::house();
    lab.command(HELPER, Command::SetHostState(state(Watcher, "Tele de la sala")));
    lab.run(ms(200));
    for (who, via) in [(PC, None), (PHONE, Some(PC))] {
        assert_eq!(lab.known(who, HELPER, via).name, "Tele de la sala");
        let saved =
            |e: &Event| matches!(e, Event::PeerUpdated { peer, .. } if peer.name == "Tele de la sala");
        assert!(lab.find(who, |e| saved(e).then_some(())).is_some(), "hay que guardarlo");
    }
    // Sin nube y sin envíos a todos, solo sirve saber exactamente dónde está.
    lab.cloud_works = false;
    lab.stop_broadcasts();
    lab.devices[HELPER].hub.common.world.interfaces[0].ip = [192, 168, 1, 31].into();
    lab.command(HELPER, Command::NetworkChanged);
    lab.run(SECOND);
    lab.switch_off(PC);
    assert!(lab.wake(PHONE, HELPER, PC).is_some());
}

/// Sin nube y en una red que no reparte lo que va a todos, el PC no sabe dónde está el celular y lo
/// buscó en vano al arrancar. Pero al abrir la app, el celular le pregunta si está.
#[test]
fn se_presenta_a_quien_habla_desde_una_direccion_desconocida() {
    for outside in [false, true] {
        let mut lab = Lab::house();
        lab.open_port();
        lab.watch(PHONE);
        lab.run(SECOND);
        lab.cloud_works = false;
        lab.switch_off(PHONE);
        lab.devices[PHONE].hub.common.world.interfaces = if outside { mobile() } else { wifi(77) };
        lab.stop_broadcasts();
        lab.restart(PC);
        lab.run(10 * SECOND);
        lab.devices[PHONE].off = false;
        let paired = lab.records(PHONE).into_iter().filter(|r| r.via.is_none()).collect();
        lab.reopen(PHONE, paired);
        lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
        lab.run(SECOND);
        assert_eq!(lab.friends(PHONE), [(HELPER, PC)].into(), "fuera de casa: {outside}");
        // Más tarde, esa dirección de la red móvil ya puede ser de otra persona.
        lab.run(60 * SECOND);
        let want = SessionWant { view_pc: false, view_phone: true };
        lab.command(PC, Command::Call { peer: lab.id(PHONE), want });
        assert!(lab.on_the_way(PHONE).is_empty());
    }
}

#[test]
fn con_un_tercio_de_perdidas_tambien_se_presentan_y_se_enciende() {
    for seed in 1..=8u64 {
        let mut lab = Lab::strangers();
        lab.add(config(Watcher, "Televisor"), PHONE_PORT, wifi(30));
        lab.pair(PHONE);
        lab.pair(HELPER);
        // Como si acabaran de emparejarse y el PC aún no hubiera dicho nada.
        for who in [PC, PHONE, HELPER] {
            let paired = lab.records(who).into_iter().filter(|r| r.via.is_none()).collect();
            lab.reopen(who, paired);
        }
        lab.count = seed * 1_000;
        lab.lost = |count| dice(count) < 33;
        lab.run(5 * SECOND);
        assert_eq!(lab.friends(PHONE), [(HELPER, PC)].into(), "semilla {seed}");
        assert_eq!(lab.friends(HELPER), [(PHONE, PC)].into(), "semilla {seed}");
        lab.switch_off(PC);
        let time = lab.wake(PHONE, HELPER, PC);
        assert!(time.is_some_and(|time| time <= 3 * SECOND), "semilla {seed}: {time:?}");
    }
}

/// Un celular que no confirma nunca la presentación. Tiene la app abierta: pregunta por el PC cada tres segundos.
#[test]
fn a_quien_no_contesta_no_se_le_insiste_sin_fin() {
    let mut lab = Lab::house();
    lab.command(PC, Command::SetLanOnly(true));
    let key = lab.known(PC, PHONE, None).pair_key;
    lab.restart(PC);
    lab.switch_off(PHONE);
    lab.run(ms(10));
    let before = lab.devices[PC].sent;
    for _ in 0..1_200 {
        lab.whisper(PHONE, PC, &key, SignalBody::Probe);
        lab.run(3 * SECOND);
    }
    let sent = lab.devices[PC].sent - before - 1_200;
    assert!((10..400).contains(&sent), "{sent} envíos en una hora");
    // A un ayudante desenchufado se le busca aunque calle, cada vez menos.
    lab.switch_off(HELPER);
    lab.restart(PC);
    let before = lab.devices[PC].sent;
    lab.run(24 * HOUR);
    let sent = lab.devices[PC].sent - before;
    assert!((100..1_500).contains(&sent), "{sent} envíos en un día");
}

/// Los nombres más largos posibles y más celulares de los que caben: la red simulada no admite
/// nada que no quepa en un datagrama.
#[test]
fn si_sobran_celulares_valen_los_ultimos_y_los_demas_lo_saben() {
    let mut lab = Lab::house();
    let long = "🙂".repeat(200);
    lab.command(PHONE, Command::SetHostState(state(Phone, &long)));
    let mut phones = vec![PHONE];
    phones.extend((0..7).map(|i| lab.add_phone(&long, 50 + i)));
    // Para la prueba, un minuto entre uno y otro; el ayudante no cuenta.
    let order: Vec<_> = phones.iter().map(|phone| lab.id(*phone)).collect();
    lab.restart_with(PC, |record| {
        record.paired_at_ms = order.iter().position(|id| *id == record.id).map_or(0, |i| i as u64 * 60_000);
    });
    lab.run(2 * SECOND);
    let (old, recent) = phones.split_at(phones.len() - MAX_FRIENDS);
    assert_eq!(lab.friends(HELPER), recent.iter().map(|phone| (*phone, PC)).collect());
    for phone in recent {
        assert_eq!(lab.friends(*phone), [(HELPER, PC)].into());
    }
    for phone in old {
        assert!(lab.friends(*phone).is_empty(), "contaría con un ayudante que no le hace caso");
    }
    let name = lab.known(HELPER, recent[0], Some(PC)).name;
    assert!(name.len() <= MAX_FRIEND_NAME_LEN && long.starts_with(&name) && name.len() > 50, "{name}");
}

// ---------------------------------------------------------------- Encender

#[test]
fn se_enciende_desde_fuera_con_el_pc_apagado() {
    let mut lab = Lab::house();
    lab.leave_home();
    lab.command(PHONE, Command::NetworkChanged);
    lab.command(PC, Command::Farewell { reason: FarewellReason::Shutdown, wait: SECOND });
    lab.run(SECOND);
    lab.switch_off(PC);
    lab.run(HOUR);
    let time = lab.wake(PHONE, HELPER, PC).expect("no se encendió");
    println!("desde fuera, por la nube: {time:?}");
    assert!(time <= ms(200), "{time:?}");
    // Aunque las dos apps se hayan cerrado y abierto mientras tanto.
    lab.restart(PHONE);
    lab.restart(HELPER);
    lab.run(SECOND);
    assert!(lab.wake(PHONE, HELPER, PC).is_some());
}

#[test]
fn en_casa_se_enciende_aunque_no_haya_internet() {
    let mut lab = Lab::house();
    lab.switch_off(PC);
    lab.cloud_works = false;
    let time = lab.wake(PHONE, HELPER, PC).expect("no se encendió");
    assert!(time <= ms(30), "{time:?}");
    lab.stop_broadcasts();
    assert!(lab.wake(PHONE, HELPER, PC).is_some(), "también si la red no reparte lo que va a todos");
}

/// El router le acaba de dar otra dirección al ayudante. El PC la cuenta mientras el celular ya está
/// pidiendo.
#[test]
fn una_peticion_en_marcha_va_a_la_direccion_nueva() {
    let mut lab = Lab::house();
    lab.cloud_works = false;
    lab.stop_broadcasts();
    lab.devices[HELPER].hub.common.world.interfaces[0].ip = [192, 168, 1, 31].into();
    let body = SignalBody::Wake { target: lab.id(PC), macs: vec![MAC] };
    lab.command(PHONE, Command::Signal { peer: lab.id(HELPER), body });
    lab.run(SECOND);
    assert!(lab.asked(HELPER).is_empty(), "aún no lo sabe nadie");
    lab.command(HELPER, Command::NetworkChanged);
    lab.run(3 * SECOND);
    assert_eq!(lab.asked(HELPER).len(), 1);
}

#[test]
fn se_puede_preguntar_si_el_ayudante_esta() {
    let mut lab = Lab::house();
    // Con dos PC lo conoce por los dos, pero la respuesta es una.
    lab.add_office();
    let ask = |lab: &mut Lab| {
        lab.forget_events();
        lab.command(PHONE, Command::Probe { peer: lab.id(HELPER) });
        lab.run(5 * SECOND);
        let answers = lab.devices[PHONE].events.iter().filter_map(|(_, event)| match event {
            Event::Presence { peer, reachable, state } if *peer == lab.id(HELPER) => {
                Some((*reachable, state.as_ref().map(|state| state.kind)))
            }
            _ => None,
        });
        answers.collect::<Vec<_>>()
    };
    assert_eq!(ask(&mut lab), [(Reachability::Local, Some(Watcher))]);
    lab.leave_home();
    assert_eq!(ask(&mut lab), [(Reachability::Cloud, Some(Watcher))]);
    lab.switch_off(HELPER);
    assert_eq!(ask(&mut lab), [(Reachability::None, None)]);
}

/// Las órdenes con una hora muy distinta se rechazan: podrían ser viejas. Pero no puede ser que el
/// usuario cuente con un ayudante que no le va a hacer caso.
#[test]
fn con_la_hora_mal_puesta_no_se_promete_lo_que_no_se_hara() {
    let ready = |lab: &mut Lab| {
        lab.forget_events();
        lab.command(PHONE, Command::Probe { peer: lab.id(HELPER) });
        lab.run(3 * SECOND);
        lab.find(PHONE, |event| match event {
            Event::Presence { state, .. } => Some(state.as_ref().is_some_and(|state| state.wake_ready)),
            _ => None,
        })
    };
    let mut lab = Lab::house();
    lab.command(HELPER, Command::SetHostState(HostState { wake_ready: true, ..state(Watcher, "Televisor") }));
    assert_eq!(ready(&mut lab), Some(true));
    lab.devices[HELPER].skew_ms = 2 * HOUR_MS as i64;
    assert_eq!(ready(&mut lab), Some(false));
    assert_eq!(lab.wake(PHONE, HELPER, PC), None);

    // Si la que está mal es la del PC, nadie acepta su lista. Al corregirla se arregla solo.
    let mut lab = Lab::strangers();
    lab.add(config(Watcher, "Televisor"), PHONE_PORT, wifi(30));
    lab.devices[PC].skew_ms = 2 * HOUR_MS as i64;
    lab.pair(PHONE);
    lab.pair(HELPER);
    lab.run(10 * SECOND);
    assert!(lab.friends(PHONE).is_empty() && lab.friends(HELPER).is_empty());
    lab.devices[PC].skew_ms = 0;
    lab.run(300 * SECOND);
    lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
    lab.run(SECOND);
    assert_eq!((lab.friends(PHONE), lab.friends(HELPER)), ([(HELPER, PC)].into(), [(PHONE, PC)].into()));
}

// ---------------------------------------------------------------- Olvidar

/// El celular lo tiene ahora otra persona, que no deja que la app se entere de que la olvidaron.
fn steal(lab: &mut Lab, records: Vec<PeerRecord>) {
    lab.reopen(PHONE, records);
    lab.run(ms(100));
}

#[test]
fn un_celular_olvidado_ya_no_puede_pedir_nada_al_ayudante() {
    let mut lab = Lab::house();
    let stolen = lab.records(PHONE);
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(ms(100));
    lab.switch_off(PC);
    assert!(lab.friends(HELPER).is_empty() && lab.told_gone(HELPER, PHONE, Some(PC)));
    // El que sí se entera olvida también al ayudante.
    assert!(lab.records(PHONE).is_empty() && lab.told_gone(PHONE, HELPER, Some(PC)));
    steal(&mut lab, stolen);
    let sent = lab.devices[HELPER].sent;
    assert_eq!(lab.wake(PHONE, HELPER, PC), None);
    assert_eq!(lab.devices[HELPER].sent, sent, "ni siquiera le contesta");
}

/// El televisor estaba desenchufado, y el PC se apagó antes de que volviera.
#[test]
fn si_el_ayudante_no_estaba_se_entera_por_la_nube() {
    let mut lab = Lab::house();
    let stolen = lab.records(PHONE);
    lab.switch_off(HELPER);
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(SECOND);
    lab.switch_off(PC);
    lab.run(HOUR);
    lab.switch_on(HELPER);
    lab.run(ms(200));
    assert!(lab.friends(HELPER).is_empty() && lab.told_gone(HELPER, PHONE, Some(PC)));
    steal(&mut lab, stolen);
    assert_eq!(lab.wake(PHONE, HELPER, PC), None);
}

/// Lo único que no se puede evitar: ni el PC ni la nube tuvieron cómo decírselo. Se arregla en
/// cuanto el PC se enciende.
#[test]
fn sin_nube_el_ayudante_se_entera_cuando_vuelve_el_pc() {
    let mut lab = Lab::house();
    let stolen = lab.records(PHONE);
    lab.cloud_works = false;
    lab.switch_off(HELPER);
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(SECOND);
    lab.switch_off(PC);
    lab.switch_on(HELPER);
    steal(&mut lab, stolen);
    assert!(lab.wake(PHONE, HELPER, PC).is_some());
    lab.switch_on(PC);
    lab.run(ms(200));
    assert!(lab.friends(HELPER).is_empty());
    assert_eq!(lab.wake(PHONE, HELPER, PC), None);
}

/// El ayudante no contesta cuando el PC se lo dice, y nada avisa de que ya volvió.
#[test]
fn el_pc_insiste_hasta_que_el_ayudante_se_entera() {
    let mut lab = Lab::house();
    lab.cloud_works = false;
    lab.muted[HELPER] = true;
    lab.stop_broadcasts();
    lab.devices[HELPER].hub.common.world.interfaces.clear();
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(10 * SECOND);
    lab.devices[HELPER].hub.common.world.interfaces = wifi(30);
    lab.muted[HELPER] = false;
    lab.run(180 * SECOND);
    assert!(lab.friends(HELPER).is_empty());
}

/// Al ayudante se le fue la Wi-Fi mientras el PC olvidaba al celular. Sin nube nadie le cuenta al PC
/// que ya volvió, y a esas alturas él solo insiste de hora en hora.
#[test]
fn al_volver_la_red_el_ayudante_pregunta_que_se_perdio() {
    let mut lab = Lab::house();
    lab.cloud_works = false;
    lab.devices[HELPER].hub.common.world.interfaces.clear();
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(3 * HOUR);
    assert_eq!(lab.friends(HELPER), [(PHONE, PC)].into(), "no pudo enterarse");
    lab.devices[HELPER].hub.common.world.interfaces = wifi(30);
    lab.command(HELPER, Command::NetworkChanged);
    lab.run(ms(100));
    assert!(lab.friends(HELPER).is_empty());
}

#[test]
fn olvidar_deshace_lo_presentado() {
    let mut lab = Lab::house();
    lab.command(PC, Command::Forget { peer: lab.id(HELPER) });
    lab.run(ms(200));
    assert!(lab.friends(PHONE).is_empty() && lab.told_gone(PHONE, HELPER, Some(PC)));
    assert!(lab.records(HELPER).is_empty() && lab.told_gone(HELPER, PHONE, Some(PC)));

    // Ahora es el celular quien olvida al PC.
    let mut lab = Lab::house();
    lab.command(PHONE, Command::Forget { peer: lab.id(PC) });
    lab.run(ms(200));
    assert!(lab.records(PHONE).is_empty() && lab.told_gone(PHONE, HELPER, Some(PC)));
    assert!(lab.friends(HELPER).is_empty() && lab.told_gone(HELPER, PHONE, Some(PC)));
}

/// La app guardó al ayudante pero no llegó a guardar el PC, o lo borró.
#[test]
fn al_arrancar_se_descarta_a_quien_presento_un_pc_que_ya_no_esta() {
    let mut lab = Lab::house();
    let orphans = lab.records(PHONE).into_iter().filter(|r| r.via.is_some()).collect();
    lab.reopen(PHONE, orphans);
    lab.run(ms(10));
    assert!(lab.records(PHONE).is_empty() && lab.told_gone(PHONE, HELPER, Some(PC)));
}

/// Una lista de miembros que salió de la nube justo antes de que el PC admitiera al celular.
#[test]
fn una_lista_atrasada_de_la_nube_no_deja_sin_ayudante() {
    let mut lab = Lab::house();
    let (pc, phone) = (lab.id(PC), lab.id(PHONE));
    let without_phone = |lab: &Lab, last_seen_ms: u64| {
        let members = lab.rooms[&pc].values().filter(|m| m.id != phone).cloned();
        let members = members.map(|m| MemberPresence { last_seen_ms, ..m }).collect();
        CloudEvent::Down(CloudDown::Presence { members })
    };
    let event = without_phone(&lab, lab.unix_ms(0));
    lab.act(HELPER, |hub, now| hub.cloud(pc, event, now));
    assert!(lab.friends(HELPER).is_empty(), "por si acaso, no se fía");
    lab.run(ms(300));
    assert_eq!(lab.friends(HELPER), [(PHONE, PC)].into(), "pero el PC está y lo aclara");
    // Si el PC lleva tiempo sin pasar por la nube, su lista no dice nada de los de ahora.
    let event = without_phone(&lab, lab.known(HELPER, PHONE, Some(PC)).paired_at_ms - 1);
    lab.act(HELPER, |hub, now| hub.cloud(pc, event, now));
    assert_eq!(lab.friends(HELPER), [(PHONE, PC)].into());
}

// ---------------------------------------------------------------- Varios PC

#[test]
fn cada_pc_presenta_solo_para_que_lo_enciendan_a_el() {
    let mut lab = Lab::house();
    let office = lab.add_office();
    let guest = lab.add(config(Phone, "invitado"), PHONE_PORT, wifi(21));
    lab.pair_with(office, guest);
    lab.run(SECOND);
    assert_eq!(lab.friends(HELPER), [(PHONE, PC), (PHONE, office), (guest, office)].into());
    let keys = [PC, office].map(|pc| lab.known(HELPER, PHONE, Some(pc)).pair_key);
    assert_ne!(keys[0], keys[1]);
    for pc in [PC, office] {
        assert!(lab.wake(PHONE, HELPER, pc).is_some());
    }
    assert!(lab.wake(guest, HELPER, office).is_some());
    assert_eq!(lab.wake(guest, HELPER, PC), None, "ese PC no lo conoce");
    // Aunque haga trampa y use lo que le dio el otro.
    let key = lab.known(guest, HELPER, Some(office)).pair_key;
    lab.whisper(guest, HELPER, &key, SignalBody::Wake { target: lab.id(PC), macs: vec![MAC] });
    assert!(lab.asked(HELPER).is_empty());

    // Olvidado en uno, sigue en el otro.
    let stolen = lab.records(PHONE);
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(ms(200));
    assert_eq!(lab.friends(HELPER), [(PHONE, office), (guest, office)].into());
    assert_eq!(lab.friends(PHONE), [(HELPER, office)].into());
    steal(&mut lab, stolen);
    assert_eq!(lab.wake(PHONE, HELPER, PC), None);
    assert!(lab.wake(PHONE, HELPER, office).is_some());
}

// ---------------------------------------------------------------- Cambiar de papel

#[test]
fn un_celular_que_se_queda_de_ayudante_deja_de_manejar_el_pc() {
    for (pc_was_off, cloud) in [(false, true), (true, true), (true, false)] {
        let mut lab = Lab::house();
        lab.cloud_works = cloud;
        let old = lab.add_phone("celular viejo", 40);
        assert_eq!(lab.friends(old), [(HELPER, PC)].into());
        lab.forget_events();
        lab.watch(old);
        lab.run(ms(300));
        assert_eq!(lab.story(PC), ["llama", "conecta"]);
        if pc_was_off {
            lab.switch_off(PC);
        }
        lab.convert(old, Watcher);
        lab.run(20 * SECOND);
        if pc_was_off {
            lab.switch_on(PC);
            lab.run(ms(300));
        } else {
            assert_eq!(lab.story(PC).last(), Some(&"termina el otro"));
        }
        let told = lab.devices[PC].events.iter().rev().find_map(|(_, event)| match event {
            Event::PeerUpdated { peer, newly_paired: false } if peer.id == lab.id(old) => Some(peer.kind),
            _ => None,
        });
        assert_eq!(told, Some(Watcher), "hay que guardarlo y mostrarlo");
        if cloud {
            assert_eq!(lab.rooms[&lab.id(PC)][&lab.id(old)].kind, Watcher, "la nube también lo sabe");
        }
        assert_eq!(lab.friends(old), [(PHONE, PC)].into());
        assert_eq!(lab.friends(HELPER), [(PHONE, PC)].into());
        assert_eq!(lab.friends(PHONE), [(HELPER, PC), (old, PC)].into());
        lab.forget_events();
        lab.watch(old);
        lab.run(SECOND);
        assert_eq!((lab.story(old), lab.story(PC)), (vec!["llama", "rechazado"], vec![]));
        lab.switch_off(PC);
        assert!(lab.wake(PHONE, old, PC).is_some());
    }
}

/// Si bastara con decirlo, un ayudante en malas manos podría manejar el PC.
#[test]
fn un_ayudante_no_vuelve_a_ser_celular_sin_emparejarse() {
    for (pc_was_off, cloud) in [(false, true), (true, true), (true, false)] {
        let mut lab = Lab::house();
        lab.cloud_works = cloud;
        if pc_was_off {
            lab.switch_off(PC);
        }
        lab.convert(HELPER, Phone);
        lab.run(20 * SECOND);
        if pc_was_off {
            assert!(lab.friends(HELPER).is_empty(), "ya no le toca atender a nadie");
            lab.switch_on(PC);
            lab.run(ms(300));
        }
        assert!(lab.records(HELPER).is_empty() && lab.told_gone(HELPER, PC, None));
        assert!(lab.told_gone(PC, HELPER, None), "el PC lo quita de su lista");
        assert!(lab.friends(PHONE).is_empty(), "y los celulares dejan de contar con él");
        lab.forget_events();
        lab.pair(HELPER);
        lab.run(SECOND);
        assert_eq!(lab.known(PC, HELPER, None).kind, Phone);
        lab.forget_events();
        lab.watch(HELPER);
        lab.run(ms(300));
        assert_eq!(lab.story(HELPER), ["llama", "conecta"]);
    }
}

// ---------------------------------------------------------------- Malas intenciones

/// Uno de cada clase de mensaje.
fn everything(lab: &Lab) -> Vec<SignalBody> {
    let ice = IceParams {
        ufrag: "usuario".into(),
        pwd: "clave".into(),
        fingerprint: [3; 32],
        sctp_init: vec![1, 2, 3],
        candidates: Vec::new(),
    };
    let want = SessionWant { view_pc: true, view_phone: true };
    let app_version = String::from("0.1.0");
    let friend = Friend {
        id: DeviceId::from_public_key(&[5; 32]),
        kind: Phone,
        name: "intruso".into(),
        public_key: [5; 32],
        pair_key: [6; 32],
        addrs: Vec::new(),
    };
    let helper = Friend { kind: Watcher, ..friend.clone() };
    let candidate = IceCandidate { addr: at([1, 2, 3, 4], 5), kind: CandidateKind::Host };
    let text = String::from("x");
    let alert =
        Alert { key: 1, package: text.clone(), app: text.clone(), title: text.clone(), text: text.clone() };
    vec![
        SignalBody::Probe,
        SignalBody::ProbeAck { probe: 1, state: state(Phone, "x") },
        SignalBody::Hello(SessionOffer {
            session: 1,
            want,
            ice: ice.clone(),
            view: None,
            app_version: app_version.clone(),
            asked: true,
        }),
        SignalBody::Welcome(SessionAnswer { session: 1, ice, app_version }),
        SignalBody::Reject { session: 1, reason: RejectReason::Busy },
        SignalBody::Candidate { session: 1, candidate },
        SignalBody::Call { want },
        SignalBody::CallAck { call: 1 },
        SignalBody::Farewell { reason: FarewellReason::Shutdown },
        SignalBody::Power { action: PowerAction::Shutdown, force: true },
        SignalBody::PowerAck { request: 1, result: PowerResult::Done },
        SignalBody::Wake { target: lab.id(PC), macs: vec![MAC] },
        SignalBody::WakeAck { request: 1, sent: true },
        SignalBody::Unpair,
        SignalBody::Introduce { friends: vec![friend, helper] },
        SignalBody::IntroduceAck { request: 1 },
        SignalBody::CancelPower,
        SignalBody::Here { kind: Watcher, name: "x".into(), addrs: vec![at([1, 2, 3, 4], 5)] },
        SignalBody::Alert(alert),
        SignalBody::AlertGone { key: 1 },
    ]
}

#[test]
fn de_un_presentado_solo_se_atiende_lo_del_encendido() {
    let mut lab = Lab::house();
    let key = lab.known(HELPER, PHONE, Some(PC)).pair_key;
    let saved = |lab: &Lab| [PHONE, HELPER].map(|who| serde_json::to_value(lab.records(who)).unwrap());
    let before = saved(&lab);
    for (from, to) in [(PHONE, HELPER), (HELPER, PHONE)] {
        for body in everything(&lab) {
            lab.forget_events();
            let sent = lab.devices[to].sent;
            lab.whisper(from, to, &key, body.clone());
            let answered = lab.devices[to].sent > sent;
            // El celular no le cuenta nada al ayudante, ni aunque pregunte.
            assert_eq!(answered, to == HELPER && body == SignalBody::Probe, "{body:?}");
            let expected = match to {
                HELPER => matches!(body, SignalBody::Wake { .. }),
                _ => matches!(body, SignalBody::WakeAck { .. }),
            };
            assert_eq!(lab.devices[to].events.len(), usize::from(expected), "{body:?}");
        }
    }
    assert_eq!(saved(&lab), before);
}

#[test]
fn un_ayudante_en_malas_manos_no_puede_manejar_el_pc() {
    let mut lab = Lab::house();
    let key = lab.known(PC, HELPER, None).pair_key;
    lab.forget_events();
    for body in everything(&lab) {
        // Despedirse y desemparejarse sí puede; y ya es ayudante.
        if !matches!(body, SignalBody::Farewell { .. } | SignalBody::Unpair | SignalBody::Here { .. }) {
            lab.whisper(HELPER, PC, &key, body);
        }
    }
    let strange = |event: &Event| !matches!(event, Event::Signal { body: SignalBody::WakeAck { .. }, .. });
    assert_eq!(lab.find(PC, |event| strange(event).then(|| format!("{event:?}"))), None);
    assert!(lab.friends(PC).is_empty());
    // Ni con la app entera modificada para conectar.
    lab.watch(HELPER);
    lab.run(SECOND);
    assert_eq!((lab.story(HELPER), lab.story(PC)), (vec!["llama", "rechazado"], vec![]));
    // El PC tampoco lo intenta, y lo dice enseguida.
    let want = SessionWant { view_pc: false, view_phone: true };
    lab.command(PC, Command::Call { peer: lab.id(HELPER), want });
    assert_eq!(lab.story(PC), ["rechazado"]);
}

#[test]
fn solo_presenta_un_pc_y_solo_a_quien_le_corresponde() {
    let mut lab = Lab::house();
    let office = lab.add_office();
    let public_key = |who: usize| Identity::from_seed(&lab.devices[who].config.seed).public_key();
    let friend = |who: usize, kind| Friend {
        id: lab.id(who),
        kind,
        name: "x".into(),
        public_key: public_key(who),
        pair_key: [9; 32],
        addrs: Vec::new(),
    };
    let stranger =
        Friend { id: DeviceId::from_public_key(&[5; 32]), public_key: [5; 32], ..friend(PHONE, Phone) };
    let good = stranger.clone();
    let bad = [
        ("un identificador que no es de esa clave", Friend { id: lab.id(PHONE), ..stranger.clone() }),
        ("otro PC, para hacerse pasar por él", friend(PC, Phone)),
        ("a sí mismo", friend(HELPER, Phone)),
        ("otro ayudante", Friend { kind: Watcher, ..stranger.clone() }),
        ("un PC", Friend { kind: Pc, ..stranger }),
    ];
    let key = lab.known(HELPER, office, None).pair_key;
    for (what, friend) in bad {
        lab.whisper(office, HELPER, &key, SignalBody::Introduce { friends: vec![friend] });
        assert_eq!(lab.friends(HELPER), [(PHONE, PC)].into(), "{what}");
    }
    // De los buenos, solo los que caben, y sin direcciones que no sean de casa.
    let many = (1..=40).map(|n| {
        let addrs = vec![at([8, 8, 8, 8], 53), at([192, 168, 1, n], 7), at([10, 0, 0, n], 0)];
        Friend { id: DeviceId::from_public_key(&[n; 32]), public_key: [n; 32], addrs, ..good.clone() }
    });
    lab.whisper(office, HELPER, &key, SignalBody::Introduce { friends: many.collect() });
    let accepted = lab.records(HELPER);
    let accepted: Vec<_> = accepted.iter().filter(|r| r.via == Some(lab.id(office))).collect();
    assert_eq!(accepted.len(), MAX_FRIENDS);
    assert!(accepted.iter().all(|r| r.known_addrs.len() == 1 && r.known_addrs[0].port() == 7));

    // Un celular no le presenta nadie al PC.
    let key = lab.known(PC, PHONE, None).pair_key;
    for body in everything(&lab).into_iter().filter(|b| matches!(b, SignalBody::Introduce { .. })) {
        lab.whisper(PHONE, PC, &key, body);
    }
    assert!(lab.friends(PC).is_empty());
}

/// La presentación viaja por la Wi-Fi: el celular que se olvida después pudo grabarla.
#[test]
fn una_presentacion_grabada_no_devuelve_el_permiso() {
    let mut lab = Lab::house();
    lab.cloud_works = false;
    lab.restart(PC);
    lab.run(ms(1));
    let recorded = lab.on_the_way(HELPER);
    assert!(!recorded.is_empty());
    lab.run(SECOND);
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(SECOND);
    lab.switch_off(PC);
    lab.replay(HELPER, &recorded);
    assert!(lab.friends(HELPER).is_empty());
    // Al cerrarse, el ayudante pierde la memoria de lo que ya recibió.
    lab.restart(HELPER);
    lab.replay(HELPER, &recorded);
    assert!(lab.friends(HELPER).is_empty());
}

/// Llega tarde y por primera vez, cuando ya se atendió otra posterior.
#[test]
fn una_presentacion_atrasada_no_deshace_la_siguiente() {
    let mut lab = Lab::house();
    lab.cloud_works = false;
    lab.restart(PC);
    lab.run(ms(1));
    let late = lab.on_the_way(HELPER);
    assert!(!late.is_empty());
    lab.flying.clear();
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(SECOND);
    assert!(lab.friends(HELPER).is_empty());
    lab.replay(HELPER, &late);
    assert!(lab.friends(HELPER).is_empty());
}

#[test]
fn una_peticion_grabada_no_enciende_dos_veces() {
    let mut lab = Lab::house();
    lab.switch_off(PC);
    let body = SignalBody::Wake { target: lab.id(PC), macs: vec![MAC] };
    lab.command(PHONE, Command::Signal { peer: lab.id(HELPER), body });
    let recorded = lab.on_the_way(HELPER);
    assert!(!recorded.is_empty());
    lab.run(10 * SECOND);
    assert_eq!(lab.asked(HELPER).len(), 1);
    lab.replay(HELPER, &recorded);
    assert_eq!(lab.asked(HELPER).len(), 1);
    lab.restart(HELPER);
    lab.replay(HELPER, &recorded);
    assert!(lab.asked(HELPER).is_empty());
}
