//! La nube desde dentro de cada equipo: con qué entra, a quién se olvida, cuánto se la molesta. Y cómo se
//! encuentran sin ella cuando el PC no escucha donde siempre.

use super::*;
use crate::identity::{pair_tag, Identity};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mirror_proto::cloud::{gone_text, Why};

impl Lab {
    /// Un PC y un celular unidos y con nube, que ya se dijeron todo.
    pub(super) fn with_cloud() -> Self {
        let mut lab = Self::strangers();
        lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
        lab.pair(PHONE);
        lab.run(6 * SECOND);
        lab.quiet();
        lab
    }

    /// Lo de antes no cuenta.
    pub(super) fn quiet(&mut self) {
        self.forget_events();
        for device in &mut self.devices {
            device.ups.clear();
            device.hub.common.world.asked_of_clouds.clear();
        }
    }

    fn identity(&self, who: usize) -> Identity {
        Identity::from_seed(&self.devices[who].config.seed)
    }

    fn pass_for(&self, phone: usize) -> Option<String> {
        Some(URL_SAFE_NO_PAD.encode(self.identity(PC).cloud_pass(self.id(phone))))
    }

    /// Con qué entra ese celular en la nube de su PC.
    fn access(&self, phone: usize) -> Option<(String, Option<String>)> {
        let access = self.devices[phone].hub.common.world.clouds.get(&self.id(PC))?;
        Some((access.url.clone(), access.pass.clone().map(|(_, pass)| pass)))
    }

    fn asked_of_clouds(&self, who: usize) -> &[Asked] {
        &self.devices[who].hub.common.world.asked_of_clouds
    }

    /// Mensajes que le costó a la nube lo que se dijeron. Los paga quien los envía.
    pub(super) fn cloud_sends(&self, who: usize) -> usize {
        self.devices[who].ups.iter().filter(|up| matches!(up, CloudUp::Send { .. })).count()
    }

    /// Un mensaje con esa fecha, bien cifrado, de uno de los dos al otro.
    fn letter(&self, from: usize, ts_ms: u64, body: SignalBody) -> Vec<u8> {
        let signal = Signal { ts_ms, msg_id: u64::from_le_bytes(random()), body };
        crate::crypto::seal(&record(self).pair_key, self.id(from), self.id(PC + PHONE - from), &signal)
    }

    fn pass_letter(&self, ts_ms: u64, cloud_url: &str) -> Vec<u8> {
        let pass = self.identity(PC).cloud_pass(self.id(PHONE));
        self.letter(PC, ts_ms, SignalBody::Pass { cloud_url: Some(cloud_url.into()), pass })
    }

    /// Pregunta por el PC, y dice cuánto tardó la respuesta y por dónde llegó.
    fn ask(&mut self) -> (Duration, Reachability) {
        self.devices[PHONE].events.clear();
        let since = self.now;
        self.command(PHONE, Command::Probe { peer: self.id(PC) });
        let reachable = self.run_until(ms(1), |lab| lab.seen(PHONE).first().copied());
        (self.now - since, reachable)
    }

    /// El PC vuelve a abrirse en ese puerto, porque el de antes lo tiene otro programa.
    fn move_pc_to(&mut self, port: u16) {
        self.devices[PC].port = port;
        self.restart(PC);
    }
}

// ---------------------------------------------------------------- El pase

#[test]
fn el_pase_llega_al_unirse_y_con_el_se_entra() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(ms(200));
    let pass = lab.pass_for(PHONE);
    assert_eq!(record(&lab).cloud_pass, pass);
    assert_eq!(lab.access(PHONE), Some((URL.into(), pass.clone())));
    let saved =
        |e: &Event| matches!(e, Event::PeerUpdated { peer, newly_paired: false } if peer.cloud_pass == pass);
    assert!(lab.find(PHONE, |e| saved(e).then_some(())).is_some(), "hay que guardarlo");
    let both_in = |e: &Event| match e {
        Event::Cloud { online: true, members } => members.iter().filter(|m| m.online).count() == 2,
        _ => false,
    };
    assert!(lab.find(PHONE, |e| both_in(e).then_some(())).is_some(), "y ya está dentro");
    // Confirmado, no se repite.
    lab.quiet();
    lab.run(20 * SECOND);
    assert_eq!([PC, PHONE].map(|who| lab.cloud_sends(who)), [0, 0]);
}

/// Al arrancar, el PC no sabe si el celular lo tiene.
#[test]
fn el_pase_se_da_en_cuanto_el_celular_habla_y_no_se_le_despierta_para_eso() {
    let mut lab = Lab::with_cloud();
    lab.restart_with(PHONE, |peer| peer.cloud_pass = None);
    let sent = lab.devices[PC].envelopes;
    lab.restart(PC);
    lab.run(60 * SECOND);
    assert_eq!(lab.devices[PC].envelopes, sent, "el celular duerme");
    assert_eq!(lab.access(PHONE), Some((URL.into(), None)));
    assert_eq!(lab.ask().1, Reachability::Local);
    lab.run(SECOND);
    assert_eq!(lab.access(PHONE), Some((URL.into(), lab.pass_for(PHONE))));
    // Ya lo sabe: que hable más no lo repite.
    lab.run(5 * SECOND);
    let sent = lab.devices[PC].envelopes;
    lab.ask();
    lab.run(SECOND);
    assert!(lab.devices[PC].envelopes - sent <= 2, "solo contesta a la pregunta");
}

/// La app se cerró justo después de unirse, antes de recibirlo.
#[test]
fn si_el_pase_se_pierde_llega_con_lo_siguiente_que_diga() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    let text = lab.open_door(PC, false);
    lab.command(PHONE, Command::AcceptInvite { text, cable: false });
    lab.run(ms(25));
    lab.accept(PC);
    lab.flying
        .retain(|_, (_, parcel)| matches!(parcel, Parcel::Datagram { data, .. } if data[0] == PAIR_MAGIC));
    lab.run(ms(20));
    assert!(lab.knows(PHONE, PC) && record(&lab).cloud_pass.is_none());
    lab.switch_off(PHONE);
    lab.run(30 * SECOND);
    lab.switch_on(PHONE);
    lab.run(SECOND);
    assert_eq!(record(&lab).cloud_pass, None, "el PC no sabe que volvió");
    lab.ask();
    lab.run(ms(20));
    assert_eq!(record(&lab).cloud_pass, lab.pass_for(PHONE));
}

/// Un celular al que no le llega nada de lo que dice el PC, o que no lo entiende, no confirma nunca el pase.
#[test]
fn a_quien_no_confirma_el_pase_no_se_le_insiste_sin_fin() {
    let mut lab = Lab::with_cloud();
    lab.restart(PC);
    let question = lab.letter(PHONE, lab.unix_ms(0), SignalBody::Probe);
    lab.switch_off(PHONE);
    lab.hear(PC, &question);
    lab.run(6 * SECOND);
    let sent = lab.devices[PC].envelopes;
    lab.run(600 * SECOND);
    assert_eq!(lab.devices[PC].envelopes, sent);
    // Con su app abierta pregunta cada pocos segundos. El pase se repite cada vez más de tarde en tarde.
    for _ in 0..600 {
        let question = lab.letter(PHONE, lab.unix_ms(0), SignalBody::Probe);
        lab.hear(PC, &question);
        lab.run(3 * SECOND);
    }
    let answers = 600;
    let passes = lab.devices[PC].envelopes - sent - answers;
    assert!(passes <= 6 * 8 * 2, "{passes} en media hora");

    // Al entrar en el PC lo recibe: no espera a que toque.
    lab.switch_on(PHONE);
    lab.reopen(PHONE, vec![PeerRecord { cloud_pass: None, ..record(&lab) }]);
    lab.connect();
    assert_eq!(record(&lab).cloud_pass, lab.pass_for(PHONE));
}

#[test]
fn un_pase_que_no_firmo_ese_pc_se_descarta() {
    let mut lab = Lab::with_cloud();
    lab.restart_with(PHONE, |peer| peer.cloud_pass = None);
    lab.run(ms(10));
    let (me, pc) = (lab.id(PHONE), lab.identity(PC));
    let someone = Identity::from_seed(&Identity::generate_seed());
    let sent = lab.devices[PHONE].sent;
    for pass in
        [[0; 64], someone.cloud_pass(me), pc.cloud_pass(someone.id()), pc.sign(me.to_string().as_bytes())]
    {
        let body = SignalBody::Pass { cloud_url: Some("https://otra.nube".into()), pass };
        lab.hear(PHONE, &lab.letter(PC, lab.unix_ms(0), body));
    }
    lab.run(ms(10));
    assert_eq!((record(&lab).cloud_pass, record(&lab).cloud_url.as_deref()), (None, Some(URL)));
    assert_eq!(lab.devices[PHONE].sent, sent, "ni se confirma");
    lab.hear(PHONE, &lab.pass_letter(lab.unix_ms(0), URL));
    assert_eq!(record(&lab).cloud_pass, lab.pass_for(PHONE), "el bueno, sí");
}

/// La Wi-Fi la oye cualquiera. Lo que el PC dijo hace un mes, repetido hoy, no puede mandar al celular a un
/// servidor que ya no usa.
#[test]
fn la_direccion_solo_vale_si_el_mensaje_es_de_ahora() {
    let mut lab = Lab::with_cloud();
    let old = lab.pass_letter(lab.unix_ms(0), "https://vieja.nube");
    lab.run(60 * SECOND);
    // Al volver a abrirse la app no recuerda qué mensajes ya vio.
    lab.restart(PHONE);
    lab.run(SECOND);
    lab.quiet();
    lab.hear(PHONE, &old);
    assert_eq!(record(&lab).cloud_url.as_deref(), Some(URL));
    assert_eq!(lab.asked_of_clouds(PHONE), [], "ni sirve para que insista a la nube");

    // Dos cambios seguidos, y el primero llega el último.
    let now = lab.unix_ms(0);
    let (first, second) =
        (lab.pass_letter(now, "https://una.nube"), lab.pass_letter(now + 5, "https://otra.nube"));
    for letter in [second, first] {
        lab.hear(PHONE, &letter);
        assert_eq!(record(&lab).cloud_url.as_deref(), Some("https://otra.nube"));
    }
}

/// Con la hora mal puesta no se puede saber si es de ahora, pero el pase no caduca: sin él se quedaría fuera.
#[test]
fn con_la_hora_mal_puesta_el_pase_tambien_llega() {
    let mut lab = Lab::strangers();
    lab.devices[PHONE].skew_ms = 3 * 24 * HOUR_MS as i64;
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    assert_eq!(lab.access(PHONE), Some((URL.into(), lab.pass_for(PHONE))));
}

#[test]
fn al_cambiar_de_punto_de_encuentro_se_les_cuenta_a_todos() {
    let mut lab = Lab::with_cloud();
    let other = lab.add(config(DeviceKind::Phone, "otro"), PHONE_PORT, wifi(21));
    lab.pair(other);
    lab.run(SECOND);
    for url in [Some("https://otra.nube"), None, Some(URL)] {
        lab.command(PC, Command::SetCloudUrl(url.map(Into::into)));
        lab.run(SECOND);
        for phone in [PHONE, other] {
            let expected = url.map(|url| (url.to_owned(), lab.pass_for(phone)));
            assert_eq!(lab.access(phone), expected);
        }
    }
}

/// Cada vez que entra en el PC, el celular sabe que sigue contando con él. Si la nube le había dicho que esperase,
/// ya no hace falta.
#[test]
fn cada_sesion_nueva_recuerda_el_pase_una_vez() {
    let mut lab = Lab::with_cloud();
    let pc = lab.id(PC);
    for _ in 0..2 {
        lab.quiet();
        // El saludo sale repetido por todas las vías.
        lab.connect();
        lab.run(6 * SECOND);
        assert_eq!(lab.asked_of_clouds(PHONE), [Asked::Welcomed(pc)]);
        lab.command(PHONE, Command::Disconnect { peer: pc });
        lab.run(SECOND);
    }
}

// ---------------------------------------------------------------- Olvidar

#[test]
fn admitir_dice_que_union_es_y_olvidar_deja_constancia_firmada() {
    let mut lab = Lab::with_cloud();
    let (pc, phone, stranger) = (lab.id(PC), lab.id(PHONE), DeviceId([9; 16]));
    let tag = pair_tag(&record(&lab).pair_key);
    lab.act(PC, |hub, now| hub.cloud(pc, CloudEvent::Online, now));
    let admitted =
        |up: &CloudUp| matches!(up, CloudUp::Allow { id, pair, .. } if (*id, pair) == (phone, &tag));
    assert!(matches!(&lab.devices[PC].ups[..], [up] if admitted(up)), "{:?}", lab.devices[PC].ups);

    lab.quiet();
    let member = MemberPresence {
        id: stranger,
        kind: DeviceKind::Phone,
        online: true,
        last_seen_ms: 5,
        farewell: None,
    };
    let presence = CloudEvent::Down(CloudDown::Presence { members: vec![member] });
    lab.act(PC, |hub, now| hub.cloud(pc, presence, now));
    lab.command(PC, Command::Forget { peer: phone });
    let revoked: Vec<_> =
        lab.devices[PC].ups.iter().filter(|up| matches!(up, CloudUp::Revoke { .. })).collect();
    let sig = URL_SAFE_NO_PAD.encode(lab.identity(PC).sign(gone_text(pc, phone, &tag).as_bytes()));
    // De un desconocido no hay unión que nombrar.
    let expected = [
        CloudUp::Revoke { id: stranger, pair: None, sig: None },
        CloudUp::Revoke { id: phone, pair: Some(tag), sig: Some(sig) },
    ];
    assert_eq!(revoked, expected.iter().collect::<Vec<_>>());
}

/// El disco del PC volvió a como estaba antes de olvidar al celular, y la nube se lo recuerda.
#[test]
fn un_pc_restaurado_de_una_copia_quita_a_quien_ya_habia_olvidado() {
    let mut lab = Lab::with_cloud();
    let (pc, phone) = (lab.id(PC), lab.id(PHONE));
    let key = record(&lab).pair_key;
    let gone = |pair_key: &[u8; 32], signer: Identity| {
        let pair = pair_tag(pair_key);
        let sig = URL_SAFE_NO_PAD.encode(signer.sign(gone_text(pc, phone, &pair).as_bytes()));
        CloudEvent::Down(CloudDown::Gone { id: phone, pair, sig })
    };
    let told = |lab: &Lab, who: usize| lab.find(who, |e| matches!(e, Event::PeerGone { .. }).then_some(()));
    // Otra unión con el mismo celular, o una constancia que no firmó este PC.
    let someone = Identity::from_seed(&Identity::generate_seed());
    for event in [gone(&[7; 32], lab.identity(PC)), gone(&key, someone)] {
        lab.act(PC, |hub, now| hub.cloud(pc, event, now));
        assert!(told(&lab, PC).is_none() && lab.devices[PC].hub.records().len() == 1);
    }
    let real = gone(&key, lab.identity(PC));
    lab.act(PHONE, |hub, now| hub.cloud(pc, real.clone(), now));
    assert!(told(&lab, PHONE).is_none(), "eso solo se le dice a un PC");
    lab.act(PC, |hub, now| hub.cloud(pc, real, now));
    assert!(told(&lab, PC).is_some() && lab.devices[PC].hub.records().is_empty());
}

#[test]
fn por_que_no_deja_entrar_la_nube_llega_a_quien_usa_el_nucleo() {
    let mut lab = Lab::with_cloud();
    let pc = lab.id(PC);
    for (who, why) in [(PC, Why::Closed), (PHONE, Why::Revoked)] {
        lab.act(who, |hub, now| hub.cloud(pc, CloudEvent::Refused(why), now));
        let told = lab.find(who, |e| match e {
            Event::CloudRefused { group, why } => Some((*group, *why)),
            _ => None,
        });
        assert_eq!(told, Some((pc, why)));
    }
    assert_eq!(lab.devices[PHONE].hub.records().len(), 1, "no borra nada por su cuenta");
}

// ---------------------------------------------------------------- Cuánto se la molesta

/// Un celular se duerme y se despierta todo el día. Abrir otra conexión cada vez era casi todo lo que gastaba.
#[test]
fn despertar_solo_comprueba_la_conexion_salvo_que_cambie_la_red() {
    let mut lab = Lab::with_cloud();
    lab.command(PHONE, Command::Awoke);
    lab.act(PHONE, |hub, now| hub.network_changed(true, now));
    assert_eq!(lab.asked_of_clouds(PHONE), [Asked::Check, Asked::Check]);
    lab.quiet();
    // Durmió en casa y despertó en la calle.
    lab.leave_home();
    lab.act(PHONE, |hub, now| hub.network_changed(true, now));
    assert_eq!(lab.asked_of_clouds(PHONE), [Asked::Rejoin]);
    lab.quiet();
    // Lo dice el sistema: puede ser otra red con las mismas direcciones.
    lab.command(PHONE, Command::NetworkChanged);
    assert_eq!(lab.asked_of_clouds(PHONE), [Asked::Rejoin]);
}

/// El PC se quedó sin luz hace más de 130 segundos y nadie lo ha notado. La persona enciende el celular.
#[test]
fn al_mirar_el_celular_se_sabe_enseguida_que_el_pc_callo() {
    let pc_is_online = |lab: &Lab| {
        let pc = lab.id(PC);
        let last = lab.devices[PHONE].events.iter().rev().find_map(|(at, e)| match e {
            Event::Cloud { members, .. } => Some((*at, members.iter().any(|m| m.id == pc && m.online))),
            _ => None,
        });
        last
    };
    let mut lab = Lab::with_cloud();
    lab.cut_power(PC);
    lab.run(131 * SECOND);
    assert_eq!(pc_is_online(&lab), None, "nadie dijo nada");
    let since = lab.now;
    lab.command(PHONE, Command::Awoke);
    lab.run(2 * SECOND);
    let (at, online) = pc_is_online(&lab).expect("la nube tiene que contestar");
    assert!(!online && at - since < 2 * SECOND, "{:?}", at - since);
}

#[test]
fn a_quien_la_nube_da_por_ausente_no_se_le_busca_por_ella() {
    let mut lab = Lab::with_cloud();
    lab.leave_home();
    lab.command(PHONE, Command::NetworkChanged);
    lab.switch_off(PC);
    lab.run(SECOND);
    lab.quiet();
    assert_eq!(lab.ask().1, Reachability::None);
    lab.watch(PHONE);
    lab.run(11 * SECOND);
    assert_eq!((lab.story(PHONE), lab.cloud_sends(PHONE)), (vec!["llama", "nadie contesta"], 0));
    // En cuanto vuelve, la nube avisa.
    lab.switch_on(PC);
    lab.run(SECOND);
    assert_eq!(lab.ask().1, Reachability::Cloud);
    assert_eq!(lab.cloud_sends(PHONE), 2, "la pregunta, y que recibió el pase");
}

/// Con el PC a la vista, la app pregunta cada 5 s si sigue ahí, y cada 3 si calla (`PcStatus.kt`). Cada mensaje por
/// la nube lo paga el punto de encuentro, y antes eran 24 por minuto en casa y 55 con el PC apagado.
#[test]
fn tener_la_app_abierta_en_casa_no_le_cuesta_nada_a_la_nube() {
    let a_minute = |lab: &mut Lab| {
        lab.quiet();
        let end = lab.now + 60 * SECOND;
        while lab.now < end {
            let (_, reachable) = lab.ask();
            lab.run(if reachable == Reachability::None { 3 * SECOND } else { 5 * SECOND });
        }
        lab.cloud_sends(PC) + lab.cloud_sends(PHONE)
    };
    let mut home = Lab::with_cloud();
    let mut away = Lab::with_cloud();
    away.leave_home();
    away.command(PHONE, Command::NetworkChanged);
    away.run(SECOND);
    let (at_home, outside) = (a_minute(&mut home), a_minute(&mut away));
    for lab in [&mut home, &mut away] {
        lab.switch_off(PC);
        lab.run(SECOND);
    }
    let off = (a_minute(&mut home), a_minute(&mut away));
    println!("mensajes por minuto: en casa {at_home}, fuera {outside}, con el PC apagado {off:?}");
    // La primera pregunta va por todas las vías: aún no se sabe si está cerca.
    assert!(at_home <= 2, "{at_home}");
    assert!((20..=24).contains(&outside), "{outside}: una pregunta y una respuesta cada cinco segundos");
    assert_eq!(off, (0, 0));
}

// ---------------------------------------------------------------- Los puertos

/// Sin nube, y con el puerto de siempre en manos de otro programa.
#[test]
fn si_el_pc_escucha_en_otro_puerto_el_celular_lo_encuentra_y_lo_recuerda() {
    let mut lab = Lab::new();
    for port in [PC_PORTS[3], PC_PORTS[1], PC_PORTS[0], PC_PORTS[4]] {
        lab.move_pc_to(port);
        let (time, reachable) = lab.ask();
        // Si no contesta donde siempre, a los 300 ms se le pregunta en los demás.
        assert_eq!(reachable, Reachability::Local);
        assert!(time <= ms(310), "{port}: {time:?}");
        assert_eq!(record(&lab).known_addrs, [at([192, 168, 1, 5], port)]);
        assert!(lab.find(PHONE, |e| matches!(e, Event::PeerUpdated { .. }).then_some(())).is_some());
        // Ya se sabe cuál es: ni se tarda ni se pregunta en los demás.
        let sent = lab.devices[PHONE].sent;
        assert!(lab.ask().0 <= ms(5));
        assert!(lab.devices[PHONE].sent - sent <= 3, "{}", lab.devices[PHONE].sent - sent);
        assert!(lab.find(PHONE, |e| matches!(e, Event::PeerUpdated { .. }).then_some(())).is_none());
    }
    lab.forget_events();
    lab.connect();
}

#[test]
fn entrar_en_un_pc_que_cambio_de_puerto_no_exige_saberlo_antes() {
    let mut lab = Lab::new();
    lab.move_pc_to(PC_PORTS[2]);
    lab.forget_events();
    let since = lab.now;
    lab.watch(PHONE);
    lab.run(SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
    let time = lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. })).unwrap();
    assert!(time <= ms(400), "{time:?}");
}

/// Cada envío enciende la radio. Con el PC donde siempre, lo mismo que hasta ahora; apagado, una de cada tres
/// repeticiones va a todos los puertos.
#[test]
fn preguntar_en_todos_los_puertos_no_multiplica_el_gasto_de_radio() {
    let mut lab = Lab::new();
    let sent = |lab: &mut Lab| {
        let before = lab.devices[PHONE].sent;
        lab.ask();
        lab.devices[PHONE].sent - before
    };
    assert_eq!(sent(&mut lab), 2, "a su dirección y a todos, en el puerto de siempre");
    lab.switch_off(PC);
    // Cinco repeticiones de dos envíos, y en una los cuatro puertos que faltan.
    assert_eq!(sent(&mut lab), 5 * 2 + 4);
}

#[test]
fn la_busqueda_da_con_un_pc_en_cualquiera_de_sus_puertos() {
    for port in PC_PORTS {
        let mut lab = Lab::strangers();
        lab.move_pc_to(port);
        lab.open_door(PC, false);
        lab.command(PHONE, Command::Seek { on: true });
        lab.run(ms(10));
        let near = lab.devices[PHONE].events.iter().rev().find_map(|(_, event)| match event {
            Event::Near { pcs } => pcs.first().map(|pc| pc.addr),
            _ => None,
        });
        assert_eq!(near, Some(at([192, 168, 1, 5], port)));
        // Encontrado, solo se le pregunta a él; y de vez en cuando a todos, por si hay otro.
        let said = |lab: &Lab| lab.devices[PHONE].pairing.len();
        assert_eq!(said(&lab), PC_PORTS.len());
        lab.run(10 * SECOND);
        assert_eq!(said(&lab), PC_PORTS.len() + 8 + 2 * PC_PORTS.len());
        lab.command(PHONE, Command::JoinNear { addr: near.unwrap() });
        lab.run(ms(10));
        assert!(lab.find(PC, |e| matches!(e, Event::PairingAsk { .. }).then_some(())).is_some());
    }
}

/// Dos PC abren su pantalla de unir en puertos distintos, el segundo cuando ya se encontró al primero.
#[test]
fn la_busqueda_da_tambien_con_el_que_llega_despues_en_otro_puerto() {
    let mut lab = Lab::strangers();
    let office = lab.add(config(DeviceKind::Pc, "PC del estudio"), PC_PORTS[4], wifi(6));
    lab.open_door(PC, false);
    lab.command(PHONE, Command::Seek { on: true });
    lab.run(1_500 * ms(1));
    lab.open_door(office, false);
    lab.run(6 * SECOND);
    let near = lab.devices[PHONE].events.iter().rev().find_map(|(_, event)| match event {
        Event::Near { pcs } => Some(pcs.iter().map(|pc| pc.addr.port()).collect::<Vec<_>>()),
        _ => None,
    });
    assert_eq!(near, Some(vec![PC_PORTS[0], PC_PORTS[4]]));
}

// ---------------------------------------------------------------- Despertar

/// Con solo Wi-Fi, apagado no hay quien lo despierte. El celular no debe ofrecerlo.
#[test]
fn un_pc_que_no_se_puede_despertar_no_dice_sus_direcciones() {
    let mut lab = Lab::strangers();
    let state = |macs: Vec<[u8; 6]>| HostState {
        kind: DeviceKind::Pc,
        name: "PC de la sala".into(),
        app_version: "0.4.0".into(),
        user_session: true,
        locked: false,
        busy: false,
        macs,
        wake_ready: false,
        remote_ready: true,
        codecs: vec![Codec::H264],
    };
    lab.command(PC, Command::SetHostState(state(Vec::new())));
    lab.pair(PHONE);
    assert!(record(&lab).macs.is_empty(), "ni las que ve el núcleo por su cuenta");
    lab.ask();
    let macs = lab.find(PHONE, |e| match e {
        Event::Presence { state: Some(state), .. } => Some(state.macs.clone()),
        _ => None,
    });
    assert_eq!(macs, Some(Vec::new()));
    // El día que se le conecta el cable, sí.
    lab.command(PC, Command::SetHostState(state(vec![[1; 6]])));
    lab.forget_events();
    lab.connect();
    assert_eq!(record(&lab).macs, [[1; 6]]);
}
