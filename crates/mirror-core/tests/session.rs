//! Dos sesiones reales unidas por una red simulada.
//!
//! El tiempo también es simulado: nada espera de verdad, y la red repite siempre
//! las mismas pérdidas porque su azar parte de una semilla fija.

use mirror_core::proto::ipc::{AudioPacket, VideoPacket};
use mirror_core::proto::session::*;
use mirror_core::proto::signal::{CandidateKind, IceCandidate, IceParams};
use mirror_core::session::{Session, SessionEvent, SessionOutput};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

const PC: usize = 0;
const PHONE: usize = 1;
const SESSION: u64 = 0xC0FE;
const SECOND: Duration = Duration::from_secs(1);
/// Los relojes monótonos de dos equipos no tienen nada en común.
const CLOCKS: [u64; 2] = [9 * 24 * 3600 * 1_000_000, 2 * 24 * 3600 * 1_000_000];

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn chance(&mut self, probability: f64) -> bool {
        (self.below(1_000_000) as f64) < probability * 1e6
    }

    fn up_to(&mut self, limit: Duration) -> Duration {
        Duration::from_micros(self.below(limit.as_micros() as u64 + 1))
    }
}

// ---------------------------------------------------------------- Red

#[derive(Clone, Copy)]
struct Conditions {
    /// Retardo de ida.
    delay: Duration,
    jitter: Duration,
    loss: f64,
    duplicate: f64,
    /// Parte de los paquetes que se adelantan o atrasan hasta 8 ms.
    reorder: f64,
    bps: Option<u64>,
    /// Cola máxima del cuello de botella; lo que no cabe se pierde.
    buffer: Duration,
    down: bool,
}

impl Conditions {
    fn round_trip(rtt_ms: u64) -> Self {
        Self {
            delay: Duration::from_micros(rtt_ms * 500),
            jitter: Duration::ZERO,
            loss: 0.0,
            duplicate: 0.0,
            reorder: 0.0,
            bps: None,
            buffer: ms(500),
            down: false,
        }
    }
}

#[derive(Clone)]
struct Datagram {
    source: SocketAddr,
    destination: SocketAddr,
    data: Vec<u8>,
}

/// Si llega el paquete que hace este número.
type Pattern = fn(usize) -> bool;

struct Wire {
    conditions: Conditions,
    dice: Dice,
    free_at: Instant,
    last_arrival: Instant,
    counter: u64,
    flying: BTreeMap<(Instant, u64), Datagram>,
    /// Espera en la cola de cada paquete.
    waits: Vec<(Instant, Duration)>,
    bytes: u64,
    /// Lo que salga de esta dirección se pierde.
    blocked: Option<SocketAddr>,
    /// Decide qué paquetes llegan, por su orden de salida, en lugar del azar.
    pattern: Option<(usize, Pattern)>,
    /// De cada datagrama DTLS se pierde la primera copia; aquí, las que ya pasaron.
    dtls_once_lost: Option<HashSet<Vec<u8>>>,
}

impl Wire {
    fn send(&mut self, now: Instant, datagram: Datagram) {
        let c = self.conditions;
        if c.down || self.blocked == Some(datagram.source) {
            return;
        }
        self.bytes += datagram.data.len() as u64;
        let starts = self.free_at.max(now);
        let wait = starts - now;
        if wait > c.buffer {
            return;
        }
        self.waits.push((now, wait));
        let on_wire = c.bps.map_or(0, |bps| (datagram.data.len() as u64 + 28) * 8_000_000 / bps);
        self.free_at = starts + Duration::from_micros(on_wire);
        if let Some((index, arrives)) = &mut self.pattern {
            *index += 1;
            if !arrives(*index - 1) {
                return;
            }
        }
        let is_dtls = (20..64).contains(&datagram.data[0]);
        if is_dtls && self.dtls_once_lost.as_mut().is_some_and(|seen| seen.insert(datagram.data.clone())) {
            return;
        }
        if self.dice.chance(c.loss) {
            return;
        }
        let mut arrival = self.free_at + c.delay + self.dice.up_to(c.jitter);
        if self.dice.chance(c.reorder) {
            arrival += self.dice.up_to(ms(8));
        } else {
            arrival = arrival.max(self.last_arrival);
            self.last_arrival = arrival;
        }
        let copies = 1 + usize::from(self.dice.chance(c.duplicate));
        for _ in 0..copies {
            self.counter += 1;
            self.flying.insert((arrival, self.counter), datagram.clone());
            arrival += self.dice.up_to(ms(5));
        }
    }

    fn worst_wait(&self, since: Instant) -> Duration {
        self.waits.iter().filter(|(at, _)| *at >= since).map(|(_, wait)| *wait).max().unwrap_or_default()
    }
}

// ---------------------------------------------------------------- Equipos

struct Peer {
    session: Session,
    addresses: Vec<SocketAddr>,
    wake: Instant,
    events: Vec<(Instant, SessionEvent)>,
    /// La sesión anterior, si sigue viva, y lo que salió de ella.
    old: Option<Session>,
    old_events: Vec<(Instant, SessionEvent)>,
}

struct World {
    start: Instant,
    now: Instant,
    peers: [Peer; 2],
    /// Un cable por destino.
    wires: [Wire; 2],
    /// A cuál de las dos sesiones de un equipo se le ofrece antes lo que llega.
    newest_first: bool,
    /// La nueva releva a la vieja en cuanto conecta.
    relay: bool,
}

impl World {
    fn new(conditions: Conditions, start_bps: u32) -> Self {
        Self::with_addresses(
            conditions,
            start_bps,
            [vec!["192.168.1.10:47820".parse().unwrap()], vec!["192.168.1.20:47821".parse().unwrap()]],
        )
    }

    fn with_addresses(conditions: Conditions, start_bps: u32, addresses: [Vec<SocketAddr>; 2]) -> Self {
        let start = Instant::now();
        let peer = |who: usize, addresses: Vec<SocketAddr>| Peer {
            session: Session::with_clock(SESSION, who == PHONE, start_bps, start, CLOCKS[who]),
            addresses,
            wake: start,
            events: Vec::new(),
            old: None,
            old_events: Vec::new(),
        };
        let wire = |seed| Wire {
            conditions,
            dice: Dice(seed),
            free_at: start,
            last_arrival: start,
            counter: 0,
            flying: BTreeMap::new(),
            waits: Vec::new(),
            bytes: 0,
            blocked: None,
            pattern: None,
            dtls_once_lost: None,
        };
        let [pc, phone] = addresses;
        Self {
            start,
            now: start,
            peers: [peer(PC, pc), peer(PHONE, phone)],
            wires: [wire(0x1234_5678_9ABC), wire(0xFEDC_BA98_7654)],
            newest_first: false,
            relay: false,
        }
    }

    /// Los dos equipos abren otra sesión, por las mismas direcciones, sin cerrar la que
    /// ya tenían.
    fn reconnect(&mut self, id: u64) {
        for who in [PC, PHONE] {
            let session = Session::with_clock(id, who == PHONE, 10_000_000, self.now, self.clock(who));
            let peer = &mut self.peers[who];
            peer.old = Some(std::mem::replace(&mut peer.session, session));
            peer.old_events.append(&mut peer.events);
        }
        self.start_connecting();
    }

    fn set_conditions(&mut self, change: impl Fn(&mut Conditions)) {
        self.wires.iter_mut().for_each(|w| change(&mut w.conditions));
    }

    fn session(&mut self, who: usize) -> &mut Session {
        &mut self.peers[who].session
    }

    /// Hora del reloj monótono de un equipo.
    fn clock(&self, who: usize) -> u64 {
        CLOCKS[who] + (self.now - self.start).as_micros() as u64
    }

    fn captured_at(&self, packet: &VideoPacket) -> Instant {
        self.start + Duration::from_micros(packet.capture_us - CLOCKS[PC])
    }

    /// Saca todo lo que el equipo tenga pendiente y lo pone en la red.
    fn settle(&mut self, who: usize) {
        let old_wake = self.drain(who, true);
        let wake = self.drain(who, false).expect("siempre hay una sesión actual");
        self.peers[who].wake = old_wake.map_or(wake, |old| old.min(wake));
    }

    /// Vacía una de las sesiones del equipo y devuelve cuándo hay que volver.
    fn drain(&mut self, who: usize, old: bool) -> Option<Instant> {
        loop {
            let peer = &mut self.peers[who];
            let session = if old { peer.old.as_mut()? } else { &mut peer.session };
            match session.poll(self.now) {
                SessionOutput::Transmit { source, destination, data } => {
                    assert!(data.len() <= 1232, "datagrama de {} bytes", data.len());
                    if let Some(to) = self.peers.iter().position(|p| p.addresses.contains(&destination)) {
                        self.wires[to].send(self.now, Datagram { source, destination, data });
                    }
                }
                SessionOutput::Event(event) => {
                    if self.relay && !old && matches!(event, SessionEvent::Connected { .. }) {
                        if let Some(old) = &mut peer.old {
                            peer.session.take_over_input(old);
                        }
                    }
                    let events = if old { &mut peer.old_events } else { &mut peer.events };
                    events.push((self.now, event));
                }
                SessionOutput::Wait(at) => {
                    assert!(at > self.now, "una espera ya vencida haría girar el hilo en vacío");
                    return Some(at);
                }
            }
        }
    }

    fn advance(&mut self, time: Duration) {
        let end = self.now + time;
        self.settle(PC);
        self.settle(PHONE);
        loop {
            let arrivals = [0, 1].map(|who| self.wires[who].flying.keys().next().map(|(at, _)| *at));
            let wakes = [0, 1].map(|who| Some(self.peers[who].wake));
            let next = arrivals.into_iter().chain(wakes).flatten().min().unwrap();
            if next > end {
                break;
            }
            self.now = self.now.max(next);
            for who in [PC, PHONE] {
                while self.wires[who].flying.first_key_value().is_some_and(|((at, _), _)| *at <= self.now) {
                    let (_, d) = self.wires[who].flying.pop_first().unwrap();
                    let Peer { session, old, .. } = &mut self.peers[who];
                    let order = if self.newest_first {
                        [Some(session), old.as_mut()]
                    } else {
                        [old.as_mut(), Some(session)]
                    };
                    let accepts = |s: &&mut Session| s.accepts(d.source, d.destination, &d.data, self.now);
                    if let Some(session) = order.into_iter().flatten().find(accepts) {
                        session.receive(d.source, d.destination, &d.data, self.now);
                    }
                    self.settle(who);
                }
                if self.peers[who].wake <= self.now {
                    self.peers[who].session.tick(self.now);
                    self.settle(who);
                }
            }
        }
        self.now = end;
    }

    /// Señalización como en la realidad: el celular saluda, el PC contesta y
    /// empieza sin esperar a que su respuesta llegue.
    fn start_connecting(&mut self) {
        self.start_connecting_with(|_, _| {});
    }

    /// Permite alterar lo que cada uno sabe del otro: primero el PC y después el
    /// celular.
    fn start_connecting_with(&mut self, change: impl Fn(&mut IceParams, &mut IceParams)) {
        let host = |addresses: &[SocketAddr]| -> Vec<_> {
            addresses.iter().map(|a| (IceCandidate { addr: *a, kind: CandidateKind::Host }, *a)).collect()
        };
        let one_way = self.wires[PC].conditions.delay;
        let (pc, phone) = (host(&self.peers[PC].addresses), host(&self.peers[PHONE].addresses));
        let mut offer = self.session(PHONE).local_params(&phone);
        self.advance(one_way);
        let mut answer = self.session(PC).local_params(&pc);
        change(&mut answer, &mut offer);
        let now = self.now;
        self.session(PC).start(&offer, now).unwrap();
        self.advance(one_way);
        let now = self.now;
        self.session(PHONE).start(&answer, now).unwrap();
    }

    fn connected_at(&self, who: usize) -> Option<Duration> {
        self.peers[who]
            .events
            .iter()
            .find(|(_, e)| matches!(e, SessionEvent::Connected { .. }))
            .map(|(at, _)| *at - self.start)
    }

    fn connect(conditions: Conditions, start_bps: u32) -> Self {
        let mut world = Self::new(conditions, start_bps);
        world.start_connecting();
        world.wait_connected();
        world
    }

    fn wait_connected(&mut self) {
        for _ in 0..1000 {
            if self.connected_at(PC).is_some() && self.connected_at(PHONE).is_some() {
                return;
            }
            self.advance(ms(10));
        }
        panic!("no conectó en 10 s simulados");
    }

    fn take(&mut self, who: usize) -> Vec<(Instant, SessionEvent)> {
        std::mem::take(&mut self.peers[who].events)
    }
}

// ---------------------------------------------------------------- Video

/// Codificador que respeta las órdenes del receptor como lo hace NVENC: tras una
/// pérdida invalida todo lo posterior y se apoya en el último cuadro bueno, si
/// aún lo conserva.
struct Encoder {
    sent: Vec<VideoPacket>,
    by_capture: HashMap<u32, u32>,
    reference: Vec<Option<u32>>,
    invalid_from: Option<u32>,
    key_wanted: bool,
    bps: u32,
    targets: Vec<(Instant, u32)>,
    keys: usize,
    dice: Dice,
    /// Cuadros de referencia que conserva.
    memory: u32,
}

impl Encoder {
    fn new(bps: u32) -> Self {
        Self {
            sent: Vec::new(),
            by_capture: HashMap::new(),
            reference: Vec::new(),
            invalid_from: None,
            key_wanted: true,
            bps,
            targets: Vec::new(),
            keys: 0,
            dice: Dice(0x5EED),
            memory: 16,
        }
    }

    fn encode(&mut self, len: usize, capture_us: u64) -> VideoPacket {
        let id = self.sent.len() as u32;
        let good = self.invalid_from.take().map(|first| first.checked_sub(1));
        let reference = match good {
            _ if self.key_wanted => None,
            Some(Some(good)) if id - good <= self.memory => Some(good),
            Some(_) => None,
            None => Some(id - 1),
        };
        self.key_wanted = false;
        self.keys += usize::from(reference.is_none());
        let packet = VideoPacket {
            frame_id: id,
            codec: Codec::H264,
            keyframe: reference.is_none(),
            recovery: reference.is_some_and(|r| r + 1 != id),
            capture_us,
            encoded_us: capture_us,
            data: (0..len.max(1)).map(|_| self.dice.next() as u8).collect(),
        };
        self.sent.push(packet.clone());
        self.by_capture.insert(capture_us as u32, id);
        self.reference.push(reference);
        packet
    }

    fn obey(&mut self, events: &[(Instant, SessionEvent)]) {
        for (at, event) in events {
            match event {
                SessionEvent::KeyframeNeeded(_) => self.key_wanted = true,
                SessionEvent::FramesLost { first, .. } => {
                    self.invalid_from = Some(self.invalid_from.map_or(*first, |f| f.min(*first)))
                }
                SessionEvent::BitrateTarget(bps) => {
                    self.bps = *bps;
                    self.targets.push((*at, *bps));
                }
                _ => {}
            }
        }
    }

    /// Bytes de un cuadro a la tasa actual, con la variación propia de la imagen.
    fn frame_len(&mut self, fps: u32) -> usize {
        let average = self.bps as u64 / 8 / fps as u64;
        (average * (80 + self.dice.below(41)) / 100) as usize
    }
}

/// Lo que ve quien recibe. Falla si algo llega alterado, fuera de orden o sin el
/// cuadro del que depende.
#[derive(Default)]
struct Viewer {
    shown: Vec<u32>,
    seen_at: Vec<Instant>,
    last_wire_id: Option<u32>,
    latencies: Vec<Duration>,
    clock_errors: Vec<u64>,
}

impl Viewer {
    fn watch(&mut self, world: &World, encoder: &Encoder, events: &[(Instant, SessionEvent)]) {
        for (at, event) in events {
            let SessionEvent::Video { stream, packet, arrival } = event else { continue };
            assert_eq!(*stream, StreamKind::PcScreen);
            // En la red la numeración es otra: los cuadros omitidos no cuentan.
            let id = encoder.by_capture[&(packet.capture_us as u32)];
            let original = &encoder.sent[id as usize];
            assert!(self.last_wire_id.is_none_or(|last| packet.frame_id > last));
            self.last_wire_id = Some(packet.frame_id);
            assert!(packet.data == original.data, "cuadro {id} alterado");
            assert_eq!(packet.keyframe, original.keyframe);
            // Si la recuperación respondía a una pausa propia, el receptor no la nota.
            assert!(!packet.recovery || original.recovery);
            assert!(self.shown.last().is_none_or(|last| *last < id), "cuadro {id} fuera de orden");
            if let Some(needed) = encoder.reference[id as usize] {
                assert!(self.shown.contains(&needed), "el cuadro {id} depende de {needed}, que no llegó");
            }
            self.shown.push(id);
            self.seen_at.push(*at);
            let captured = world.captured_at(original);
            self.latencies.push(*at - captured);
            // Un cuadro completo puede esperar a que se repare el anterior.
            let shown_us = CLOCKS[PHONE] + (*at - world.start).as_micros() as u64;
            assert!(arrival.first_packet_us <= arrival.complete_us && arrival.complete_us <= shown_us);
            if let Some(local) = arrival.captured_local_us {
                let truth = CLOCKS[PHONE] + (captured - world.start).as_micros() as u64;
                self.clock_errors.push(local.abs_diff(truth));
                assert_eq!(packet.capture_us, original.capture_us);
            }
        }
    }
}

fn percentile(values: &[Duration], p: usize) -> Duration {
    let mut sorted = values.to_vec();
    sorted.sort();
    sorted.get(sorted.len() * p / 100).or(sorted.last()).copied().unwrap_or_default()
}

/// Transmite a 60 cuadros por segundo siguiendo la tasa que pide la sesión.
fn stream(world: &mut World, encoder: &mut Encoder, viewer: &mut Viewer, time: Duration) {
    let end = world.now + time;
    while world.now < end {
        let len = encoder.frame_len(60);
        let packet = encoder.encode(len, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(Duration::from_micros(16_667));
        let events = world.take(PC);
        encoder.obey(&events);
        let events = world.take(PHONE);
        viewer.watch(world, encoder, &events);
    }
}

// ---------------------------------------------------------------- Pruebas

#[test]
fn conecta_en_pocos_viajes() {
    let mut world = World::new(Conditions::round_trip(50), 10_000_000);
    world.start_connecting();
    world.advance(ms(400));
    let (pc, phone) = (world.connected_at(PC), world.connected_at(PHONE));
    println!("desde el saludo: PC {pc:?}, celular {phone:?}");
    assert!(pc.is_some_and(|t| t <= ms(300)), "PC: {pc:?}");
    assert!(phone.is_some_and(|t| t <= ms(300)), "celular: {phone:?}");
    let expected = [world.peers[PHONE].addresses[0], world.peers[PC].addresses[0]];
    for who in [PC, PHONE] {
        let connected: Vec<_> = world
            .take(who)
            .into_iter()
            .filter_map(|(_, e)| match e {
                SessionEvent::Connected { remote, local } => Some((remote, local)),
                _ => None,
            })
            .collect();
        assert_eq!(connected, [(expected[who], expected[1 - who])]);
    }
}

#[test]
fn video_integro_sin_perdidas() {
    let mut world = World::connect(Conditions::round_trip(10), 60_000_000);
    world.session(PC).set_bitrate_limits(1_000_000, 80_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(0), Viewer::default());
    let mut dice = Dice(99);
    for i in 0..300 {
        // De 1 a 200 000 bytes, con los extremos siempre incluidos.
        let len = match i {
            0 => 200_000,
            1 => 1,
            _ => {
                let magnitude = 3 + dice.below(15);
                1 + dice.below(1 << magnitude).min(199_999) as usize
            }
        };
        let packet = encoder.encode(len, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(ms(5 + len as u64 / 5_000));
        let events = world.take(PC);
        encoder.obey(&events);
        let events = world.take(PHONE);
        viewer.watch(&world, &encoder, &events);
    }
    world.advance(ms(200));
    let events = world.take(PHONE);
    viewer.watch(&world, &encoder, &events);
    assert_eq!(viewer.shown, (0..300).collect::<Vec<_>>());
}

/// [`Viewer`] comprueba en cada cuadro que llegue íntegro, en orden y con su
/// referencia. Aquí, además, que tras un salto siga una clave o una recuperación.
fn check_jumps(encoder: &Encoder, viewer: &Viewer) -> usize {
    let jumps = viewer.shown.windows(2).filter(|pair| pair[1] != pair[0] + 1);
    let after: Vec<_> = jumps.map(|pair| &encoder.sent[pair[1] as usize]).collect();
    assert!(after.iter().all(|next| next.keyframe || next.recovery));
    after.len()
}

#[test]
fn video_con_perdida_del_3_por_ciento() {
    let mut conditions = Conditions::round_trip(50);
    conditions.jitter = ms(3);
    conditions.reorder = 0.01;
    conditions.duplicate = 0.01;
    let mut world = World::connect(conditions, 8_000_000);
    world.session(PC).set_bitrate_limits(1_000_000, 8_000_000);
    world.set_conditions(|c| c.loss = 0.03);
    let (mut encoder, mut viewer) = (Encoder::new(6_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 20 * SECOND);
    let jumps = check_jumps(&encoder, &viewer);
    let ratio = viewer.shown.len() as f64 / encoder.sent.len() as f64;
    println!(
        "mostrados {:.1} %, saltos {jumps}, claves {}, latencia p50 {:?} p95 {:?}",
        ratio * 100.0,
        encoder.keys,
        percentile(&viewer.latencies, 50),
        percentile(&viewer.latencies, 95)
    );
    assert!(ratio > 0.95, "solo se mostró el {:.0} %", ratio * 100.0);

    // Con cortes de 150 ms ya no hay reenvío que lo repare todo. Lo que se nota es
    // cuánto tarda en verse algo posterior al corte.
    let mut frozen = Vec::new();
    for _ in 0..40 {
        world.set_conditions(|c| c.down = true);
        stream(&mut world, &mut encoder, &mut viewer, ms(150));
        world.set_conditions(|c| c.down = false);
        let (back_at, shown) = (world.now, viewer.shown.len());
        stream(&mut world, &mut encoder, &mut viewer, ms(850));
        let fresh = |i: &usize| world.captured_at(&encoder.sent[viewer.shown[*i] as usize]) >= back_at;
        let first = (shown..viewer.shown.len()).find(fresh).expect("la imagen no volvió");
        frozen.push(viewer.seen_at[first] - back_at);
    }
    let jumps = check_jumps(&encoder, &viewer) - jumps;
    let (p50, p95) = (percentile(&frozen, 50), percentile(&frozen, 95));
    println!(
        "tras 40 cortes: imagen nueva a los p50 {p50:?}, p95 {p95:?}; saltos {jumps}, claves {}",
        encoder.keys
    );
    assert!(jumps >= 30, "la prueba no llegó a ejercitar las pérdidas");
    assert!(p50 <= ms(130) && p95 <= ms(250), "p50 {p50:?}, p95 {p95:?}");
}

#[test]
fn clics_con_30_por_ciento_de_perdida() {
    let rtt = 50;
    let mut world = World::connect(Conditions::round_trip(rtt), 5_000_000);
    world.set_conditions(|c| c.loss = 0.3);
    world.take(PC);
    let mut dice = Dice(3);
    let mut sent = Vec::new();
    for i in 0..1000u16 {
        let event = match i % 4 {
            0 => {
                InputEvent::Button { button: MouseButton::Left, down: i % 8 == 0, pos: Point { x: i, y: i } }
            }
            1 => InputEvent::Key { code: KeyCode(i), down: true },
            2 => InputEvent::Text(format!("ñ{i}")),
            _ => InputEvent::Wheel { dx: 0, dy: i as i16 },
        };
        sent.push((world.now, event.clone()));
        world.session(PHONE).send_input(vec![event]);
        world.advance(dice.up_to(ms(30)));
    }
    world.advance(SECOND);
    let received: Vec<_> = world
        .take(PC)
        .into_iter()
        .filter_map(|(at, e)| match e {
            SessionEvent::Input(events) => Some(events.into_iter().map(move |e| (at, e))),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(received.len(), 1000);
    assert!(received.iter().zip(&sent).all(|(r, s)| r.1 == s.1), "orden alterado");
    let delays: Vec<_> = received.iter().zip(&sent).map(|(r, s)| r.0 - s.0).collect();
    let (p50, p95) = (percentile(&delays, 50), percentile(&delays, 95));
    println!(
        "clics con 30 % de pérdida: p50 {p50:?}, p95 {p95:?}, máximo {:?}",
        delays.iter().max().unwrap()
    );
    assert!(p95 <= ms(3 * rtt), "p95 de {p95:?}");
}

#[test]
fn tasa_baja_con_cuello_de_botella() {
    let mut conditions = Conditions::round_trip(40);
    conditions.bps = Some(3_000_000);
    let mut world = World::connect(conditions, 10_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(8_500_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 10 * SECOND);
    let since = world.now;
    stream(&mut world, &mut encoder, &mut viewer, 10 * SECOND);
    let worst = world.wires[PHONE].worst_wait(since);
    let late: Vec<_> = encoder.targets.iter().filter(|(at, _)| *at >= since).map(|(_, bps)| *bps).collect();
    println!(
        "a 3 Mbps: objetivo {} al final, entre {:?} y {:?}; cola máxima {worst:?}; latencia p50 {:?} p95 {:?}",
        encoder.bps,
        late.iter().min(),
        late.iter().max(),
        percentile(&viewer.latencies[viewer.latencies.len() / 2..], 50),
        percentile(&viewer.latencies[viewer.latencies.len() / 2..], 95),
    );
    assert!(encoder.bps < 3_000_000 && late.iter().all(|bps| *bps < 3_000_000));
    assert!(encoder.bps > 1_200_000, "se desaprovecha la red: {}", encoder.bps);
    assert!(worst <= ms(200), "cola de {worst:?}");
}

#[test]
fn tasa_sube_en_red_local() {
    let mut conditions = Conditions::round_trip(4);
    conditions.bps = Some(200_000_000);
    let mut world = World::connect(conditions, 10_000_000);
    let connected = world.now;
    let (mut encoder, mut viewer) = (Encoder::new(8_500_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 5 * SECOND);
    let reached = encoder.targets.iter().find(|(_, bps)| *bps > 25_000_000).map(|(at, _)| *at - connected);
    println!("25 Mbps en {reached:?}; al final {} bps", encoder.bps);
    assert!(reached.is_some_and(|t| t <= 5 * SECOND));
    assert!(encoder.bps > 25_000_000);
}

#[test]
fn reloj_sincronizado() {
    let mut world = World::connect(Conditions::round_trip(40), 10_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(4_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 3 * SECOND);
    assert!(viewer.clock_errors.len() > 150, "{} cuadros con hora", viewer.clock_errors.len());
    let worst = viewer.clock_errors.iter().max().unwrap();
    println!("error máximo del reloj: {worst} us");
    assert!(*worst <= 2_000, "{worst} us");
}

/// Un mensaje bien formado con números que no tienen sentido, o que casi lo tienen.
fn absurd(dice: &mut Dice, near: u32) -> RtMsg {
    let number = |dice: &mut Dice| match dice.below(6) {
        0 => 0,
        1 => u32::MAX,
        2 => dice.next() as u32,
        3 => near.wrapping_add(1 << 31),
        _ => near.wrapping_add(dice.below(12) as u32).wrapping_sub(6),
    };
    let time = |dice: &mut Dice| [0, u64::MAX, dice.next(), 1 << 40][dice.below(4) as usize];
    let stream = if dice.chance(0.5) { StreamKind::PcScreen } else { StreamKind::PhoneScreen };
    let pos = Point { x: dice.next() as u16, y: dice.next() as u16 };
    match dice.below(11) {
        0 => {
            let events = (0..dice.below(60)).map(|i| key(i as u16)).collect();
            RtMsg::Input { first_seq: number(dice), events }
        }
        1 => RtMsg::InputAck { next_seq: number(dice) },
        2 => RtMsg::Pointer(PointerState { seq: number(dice), pos }),
        3 => {
            let touches = (0..dice.below(100)).map(|id| TouchPoint { id: id as u8, pos }).collect();
            RtMsg::TouchMove { seq: number(dice), touches }
        }
        4 => {
            let (seq, shape, echo) = (number(dice), number(dice), number(dice));
            RtMsg::Cursor(CursorPos { seq, pos, visible: true, shape, echo })
        }
        5 | 6 => RtMsg::Lost { stream, first: number(dice), last: number(dice) },
        7 => RtMsg::ClockPing { t0_us: time(dice) },
        8 => {
            let (t0_us, t1_us, t2_us) = (time(dice), time(dice), time(dice));
            RtMsg::ClockPong { t0_us, t1_us, t2_us, received_bytes: number(dice) }
        }
        9 => RtMsg::Report(RxReport { last_frame: number(dice), total_us: u32::MAX, ..Default::default() }),
        _ => {
            let chunk = |dice: &mut Dice| MissingChunks {
                frame_id: number(dice),
                first: [0, 1, u16::MAX][dice.below(3) as usize],
                count: [0, 1, u16::MAX][dice.below(3) as usize],
            };
            RtMsg::Resend { stream, chunks: (0..dice.below(120)).map(|_| chunk(dice)).collect() }
        }
    }
}

/// Un equipo emparejado, pero averiado o robado: lo que manda va bien cifrado y se lee sin
/// error. Al otro lado nada puede caerse, girar en vacío ni inundar la red.
#[test]
fn un_equipo_emparejado_que_manda_disparates_no_rompe_la_sesion() {
    let mut world = World::connect(Conditions::round_trip(10), 10_000_000);
    let (mut encoder, mut dice) = (Encoder::new(4_000_000), Dice(0xBAD_F00D));
    let before = world.wires.each_ref().map(|wire| wire.bytes);
    let mut frames = 0;
    for round in 0..600 {
        let packet = encoder.encode(8_000, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        for who in [PC, PHONE] {
            for _ in 0..20 {
                let msg = absurd(&mut dice, round);
                world.session(who).send_rt(&msg);
            }
        }
        world.advance(Duration::from_micros(16_667));
        let events = world.take(PC);
        assert!(events.len() < 400, "{} avisos en un solo cuadro", events.len());
        assert!(!events.iter().any(|(_, e)| matches!(e, SessionEvent::Closed)), "la sesión se cerró");
        encoder.obey(&events);
        let events = world.take(PHONE);
        frames += events.iter().filter(|(_, e)| matches!(e, SessionEvent::Video { .. })).count();
    }
    // Diez segundos de video a 4 Mbps y los propios disparates: lo demás serían reenvíos.
    let sent = world.wires[PHONE].bytes - before[PHONE];
    println!("{frames} cuadros de 600; hacia el celular, {} KB", sent / 1024);
    assert!(sent < 20_000_000, "{sent} bytes");

    // En cuanto se porta bien, todo vuelve a funcionar.
    world.take(PHONE);
    for _ in 0..180 {
        let packet = encoder.encode(8_000, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(Duration::from_micros(16_667));
        let events = world.take(PC);
        encoder.obey(&events);
    }
    let shown =
        world.take(PHONE).into_iter().filter(|(_, e)| matches!(e, SessionEvent::Video { .. })).count();
    assert!(shown > 150, "{shown} cuadros de 180");
}

#[test]
fn basura_no_rompe_la_sesion() {
    let mut world = World::connect(Conditions::round_trip(10), 10_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(4_000_000), Viewer::default());
    let mut dice = Dice(0xBAD);
    let (mut accepted, mut sent, mut from_phone) = (0, 0, Vec::new());
    // Lo último de verdad que se envió a cada equipo.
    let mut genuine: [Vec<Vec<u8>>; 2] = Default::default();
    for _ in 0..200 {
        for who in [PC, PHONE] {
            genuine[who].extend(world.wires[who].flying.values().map(|d| d.data.clone()));
            let excess = genuine[who].len().saturating_sub(40);
            genuine[who].drain(..excess);
        }
        for _ in 0..50 {
            let who = dice.below(2) as usize;
            let junk = if dice.chance(0.6) && !genuine[who].is_empty() {
                // Un datagrama bueno, estropeado: es el peor caso, porque lleva la marca de
                // la sesión y pasa el primer filtro.
                let mut data = genuine[who][dice.below(genuine[who].len() as u64) as usize].clone();
                match dice.below(4) {
                    0 => data.truncate(dice.below(data.len() as u64) as usize),
                    1 => data.extend((0..dice.below(40)).map(|_| dice.next() as u8)),
                    _ => {}
                }
                for _ in 0..1 + dice.below(4) {
                    if let Some(i) = dice.below(data.len() as u64 + 1).checked_sub(1) {
                        data[i as usize] ^= 1 + dice.below(255) as u8;
                    }
                }
                data
            } else {
                (0..dice.below(1_300)).map(|_| dice.next() as u8).collect()
            };
            let local = world.peers[who].addresses[0];
            let source = if dice.chance(0.8) {
                world.peers[1 - who].addresses[0]
            } else {
                "203.0.113.9:9".parse().unwrap()
            };
            let now = world.now;
            let session = world.session(who);
            accepted += usize::from(session.accepts(source, local, &junk, now));
            session.receive(source, local, &junk, now);
            world.settle(who);
        }
        world.session(PHONE).send_input(vec![key(sent)]);
        world.session(PHONE).send_ctl(&CtlMsg::SecureAttention);
        sent += 1;
        let len = encoder.frame_len(60);
        let packet = encoder.encode(len, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(ms(16));
        let events = world.take(PC);
        encoder.obey(&events);
        from_phone.extend(events);
        let events = world.take(PHONE);
        viewer.watch(&world, &encoder, &events);
    }
    assert!(accepted > 1_000, "la basura no llegó a entrar: {accepted}");
    world.advance(ms(200));
    let events = world.take(PHONE);
    viewer.watch(&world, &encoder, &events);
    assert_eq!(viewer.shown.len(), encoder.sent.len(), "la basura no debe costar ni un cuadro");
    from_phone.extend(world.take(PC));
    assert_eq!(input_of(&from_phone), (0..sent).map(key).collect::<Vec<_>>());
    assert_eq!(ctl_of(from_phone).len(), sent as usize);
    let silence = world.peers[PC].session.silence(world.now);
    assert!(silence < ms(600), "{silence:?}");
}

/// Los puertos son fijos y falsificar el origen de un datagrama es fácil. Mientras dura
/// el saludo, un solo mensaje de DTLS inventado bastaba para echarlo a perder.
#[test]
fn quien_no_ve_el_trafico_no_puede_estropear_el_saludo() {
    let record = |kind: u8, body: &[u8]| {
        let mut out = vec![kind, 0xFE, 0xFD, 0, 0, 0, 0, 0, 0, 0, 77, 0, body.len() as u8];
        out.extend_from_slice(body);
        out
    };
    let alerts = [record(21, &[1, 0]), record(21, &[2, 40])];
    let hello = record(22, &[&[1, 0, 0, 40, 0, 0, 0, 0, 0, 0, 0, 40][..], &[7; 40]].concat());
    for fake in alerts.into_iter().chain([hello]) {
        for victim in [PC, PHONE] {
            let mut world = World::new(Conditions::round_trip(40), 5_000_000);
            world.start_connecting();
            let (source, local) = (world.peers[1 - victim].addresses[0], world.peers[victim].addresses[0]);
            for _ in 0..40 {
                let now = world.now;
                world.session(victim).receive(source, local, &fake, now);
                world.settle(victim);
                world.advance(ms(5));
            }
            assert!(world.connected_at(PC).is_some() && world.connected_at(PHONE).is_some());
        }
    }
}

fn input_of(events: &[(Instant, SessionEvent)]) -> Vec<InputEvent> {
    let inputs = events.iter().filter_map(|(_, e)| match e {
        SessionEvent::Input(events) => Some(events.clone()),
        _ => None,
    });
    inputs.flatten().collect()
}

fn key(code: u16) -> InputEvent {
    InputEvent::Key { code: KeyCode(code), down: true }
}

/// El celular vuelve a conectar mientras la sesión anterior sigue viva, por el mismo
/// puerto. Lo de cada una tiene que llegar a la suya, se pregunte por el orden que sea.
#[test]
fn una_sesion_nueva_conecta_sin_estorbar_a_la_vieja() {
    for newest_first in [false, true] {
        let mut world = World::connect(Conditions::round_trip(40), 5_000_000);
        world.newest_first = newest_first;
        let (mut encoder, mut viewer) = (Encoder::new(3_000_000), Viewer::default());
        world.session(PC).set_bitrate_limits(500_000, 3_000_000);
        stream(&mut world, &mut encoder, &mut viewer, SECOND);

        world.reconnect(SESSION + 1);
        let since = world.now;
        let mut sent = 0;
        while world.connected_at(PC).is_none() || world.connected_at(PHONE).is_none() {
            assert!(world.now < since + ms(300), "la nueva no conecta");
            // La vieja sigue sirviendo hasta entonces.
            let len = encoder.frame_len(60);
            let packet = encoder.encode(len, world.clock(PC));
            let now = world.now;
            world.peers[PC].old.as_mut().unwrap().send_video(StreamKind::PcScreen, &packet, now);
            let phone = world.peers[PHONE].old.as_mut().unwrap();
            phone.send_input(vec![key(sent)]);
            phone.send_ctl(&CtlMsg::SecureAttention);
            sent += 1;
            world.advance(Duration::from_micros(16_667));
        }
        world.advance(ms(100));
        let events = std::mem::take(&mut world.peers[PHONE].old_events);
        viewer.watch(&world, &encoder, &events);
        assert_eq!(viewer.shown.len(), encoder.sent.len(), "a la vieja no le puede faltar nada");
        let events = std::mem::take(&mut world.peers[PC].old_events);
        assert_eq!(input_of(&events), (0..sent).map(key).collect::<Vec<_>>());
        assert_eq!(ctl_of(events).len(), sent as usize);
    }
}

/// La app del celular murió sin despedirse y vuelve a abrirse. Lo que llega para la
/// sesión nueva no es señal de vida de la vieja, y su entrada no es la de antes repetida.
#[test]
fn si_la_app_se_reinicia_la_sesion_vieja_no_revive() {
    let mut world = World::connect(Conditions::round_trip(40), 5_000_000);
    for i in 0..20 {
        world.session(PHONE).send_input(vec![key(i)]);
        world.advance(ms(10));
    }
    world.advance(ms(300));
    assert_eq!(input_of(&world.take(PC)).len(), 20);
    world.reconnect(SESSION + 1);
    world.peers[PHONE].old = None;
    let died = world.now;
    world.wait_connected();
    world.advance(SECOND);
    let old = world.peers[PC].old.as_mut().unwrap();
    assert!(old.silence(world.now) >= world.now - died - ms(20), "{:?}", old.silence(world.now));
    world.peers[PC].session.take_over_input(old);
    for i in 100..120 {
        world.session(PHONE).send_input(vec![key(i)]);
        world.advance(ms(10));
    }
    world.advance(ms(300));
    assert_eq!(input_of(&world.take(PC)), (100..120).map(key).collect::<Vec<_>>());
}

/// Al cambiar de red, lo que venía por la vieja puede llegar cuando la sesión nueva ya
/// tomó el relevo: repetirlo sería un clic de más.
#[test]
fn el_relevo_no_repite_ni_pierde_entrada_aunque_llegue_tarde() {
    for seed in 1..=40 {
        let mut conditions = Conditions::round_trip(40);
        conditions.reorder = 0.2;
        conditions.loss = 0.05;
        let mut world = World::connect(conditions, 5_000_000);
        world.wires[PC].dice = Dice(seed * 7919);
        world.wires[PHONE].dice = Dice(seed * 104_729);
        world.advance(SECOND);
        world.relay = true;
        world.reconnect(SESSION + seed);
        let mut sent = 0;
        let since = world.now;
        while world.now < since + SECOND {
            // El usuario no deja de pulsar mientras tanto.
            let relayed = world.connected_at(PHONE).is_some();
            let peer = &mut world.peers[PHONE];
            let active = peer.old.as_mut().filter(|_| !relayed).unwrap_or(&mut peer.session);
            active.send_input(vec![key(sent)]);
            sent += 1;
            world.advance(ms(3));
        }
        world.advance(SECOND);
        assert!(world.connected_at(PC).is_some() && world.connected_at(PHONE).is_some());
        let mut events = std::mem::take(&mut world.peers[PC].old_events);
        events.extend(world.take(PC));
        events.sort_by_key(|(at, _)| *at);
        let received = input_of(&events);
        assert_eq!(received.len(), sent as usize, "semilla {seed}");
        assert!(received == (0..sent).map(key).collect::<Vec<_>>(), "semilla {seed}: orden alterado");
    }
}

/// DTLS y SCTP esperan un segundo antes de repetir algo; la conexión no puede
/// depender de que ningún paquete del saludo se pierda.
#[test]
fn conecta_pronto_aunque_se_pierdan_paquetes() {
    let mut times = Vec::new();
    for seed in 1..=40 {
        let mut conditions = Conditions::round_trip(50);
        conditions.loss = 0.15;
        let mut world = World::new(conditions, 10_000_000);
        world.wires[PC].dice = Dice(seed * 7919);
        world.wires[PHONE].dice = Dice(seed * 104_729);
        world.start_connecting();
        world.wait_connected();
        times.push(world.connected_at(PC).max(world.connected_at(PHONE)).unwrap());
    }
    let (p50, p95) = (percentile(&times, 50), percentile(&times, 95));
    println!("con 15 % de pérdida conecta en: p50 {p50:?}, p95 {p95:?}, máximo {:?}", times.iter().max());
    assert!(p50 <= ms(400), "p50 de {p50:?}");
    assert!(p95 <= ms(900), "p95 de {p95:?}");
}

/// Con la pantalla quieta, str0m sondea la red con miles de paquetes diminutos. Si llenan
/// el informe de recepción y se pierde alguno, a veces falla al montarlo: 0.26, twcc.rs,
/// `assert!(interims.is_empty())`. Solo debe costar ese informe.
#[test]
fn un_fallo_pasajero_de_str0m_no_cierra_la_sesion() {
    let mut world = World::connect(Conditions::round_trip(20), 10_000_000);
    world.advance(SECOND);
    let mut seq = 0;
    let mut send = |world: &mut World, count: usize| {
        for _ in 0..count {
            seq += 1;
            let cursor = CursorPos { seq, pos: Point::default(), visible: true, shape: 0, echo: 0 };
            world.session(PC).send_rt(&RtMsg::Cursor(cursor));
        }
        world.settle(PC);
    };
    for _ in 0..3 {
        // El primero cierra el informe anterior; el siguiente empieza en la ráfaga.
        send(&mut world, 1);
        world.advance(ms(15));
        // De cada 14 se pierde el último, y al principio también el penúltimo. Así, al
        // informe le quedan 19 bytes justo antes de un grupo de 13 recibidos.
        world.wires[PHONE].pattern = Some((0, |i| i % 14 < if i / 14 < 9 { 12 } else { 13 }));
        send(&mut world, 1_100);
        world.advance(ms(30));
        world.wires[PHONE].pattern = None;
        world.advance(ms(500));
    }
    world.session(PHONE).send_input(vec![key(1)]);
    world.session(PC).send_ctl(&CtlMsg::SecureAttention);
    world.advance(SECOND);
    assert_eq!(input_of(&world.take(PC)), [key(1)], "la sesión se cerró");
    assert_eq!(ctl_of(world.take(PHONE)).len(), 1);
}

/// Si se pierde la confirmación del saludo, el celular lo repite cada vez más tarde y a
/// los 30 s da por rota la conexión, aunque todo lo demás funcione.
#[test]
fn que_se_pierda_la_confirmacion_del_saludo_no_cierra_la_sesion() {
    let mut world = World::new(Conditions::round_trip(50), 5_000_000);
    world.wires[PHONE].dtls_once_lost = Some(HashSet::new());
    world.start_connecting();
    world.wait_connected();
    world.advance(40 * SECOND);
    for who in [PC, PHONE] {
        let closed = world.take(who).into_iter().find(|(_, e)| matches!(e, SessionEvent::Closed));
        assert_eq!(closed.map(|(at, _)| at - world.start), None, "se cerró sola");
    }
}

fn ctl_of(events: Vec<(Instant, SessionEvent)>) -> Vec<(Instant, CtlMsg)> {
    events
        .into_iter()
        .filter_map(|(at, e)| match e {
            SessionEvent::Ctl(msg) => Some((at, msg)),
            _ => None,
        })
        .collect()
}

#[test]
fn los_mensajes_de_control_llegan_enteros_y_en_orden() {
    let mut world = World::new(Conditions::round_trip(20), 10_000_000);
    let shape = CursorShape { id: 7, width: 128, height: 128, hot_x: 3, hot_y: 4, rgba: vec![0xA5; 65_536] };
    let text: String = (0..60_000).map(|i| char::from_u32(0x61 + i % 26).unwrap()).collect();
    let messages = [
        CtlMsg::StartView(ViewRequest::new(StreamKind::PcScreen)),
        CtlMsg::CursorShape(shape),
        CtlMsg::Clipboard { text: text.repeat(16) },
        CtlMsg::SecureAttention,
        CtlMsg::Bye,
    ];
    // Los primeros se piden antes de conectar.
    messages[..2].iter().for_each(|m| world.session(PHONE).send_ctl(m));
    world.start_connecting();
    world.wait_connected();
    messages[2..].iter().for_each(|m| world.session(PHONE).send_ctl(m));
    world.advance(3 * SECOND);
    let received: Vec<_> = ctl_of(world.take(PC)).into_iter().map(|(_, msg)| msg).collect();
    assert_eq!(received.len(), messages.len());
    assert!(received == messages, "algún mensaje cambió por el camino");
}

/// Un archivo grande no debe notarse en el video ni en los clics.
#[test]
fn un_archivo_no_estorba_al_video_ni_a_los_clics() {
    let mut conditions = Conditions::round_trip(30);
    conditions.bps = Some(20_000_000);
    let mut world = World::connect(conditions, 8_000_000);
    world.session(PC).set_bitrate_limits(500_000, 8_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(6_800_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 2 * SECOND);
    viewer.latencies.clear();
    let chunk = |offset: u64| BulkMsg::Chunk { id: 1, offset, data: vec![offset as u8; 32_000] };
    let (mut offset, mut clicks, mut acks) = (0u64, Vec::new(), Vec::new());
    let mut received = 0u64;
    let since = world.now;
    while world.now < since + 8 * SECOND {
        while world.session(PC).send_bulk(&chunk(offset)) {
            offset += 32_000;
            assert!(offset < 100_000_000, "acepta más de lo que cabe por la red");
        }
        if clicks.len() < 80 && world.now > since + ms(100 * clicks.len() as u32 as u64) {
            clicks.push(world.now);
            world.session(PHONE).send_input(vec![InputEvent::ReleaseAll]);
        }
        let len = encoder.frame_len(60);
        let packet = encoder.encode(len, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(Duration::from_micros(16_667));
        let events = world.take(PC);
        acks.extend(events.iter().filter(|(_, e)| matches!(e, SessionEvent::Input(_))).map(|(at, _)| *at));
        encoder.obey(&events);
        let events = world.take(PHONE);
        for (_, event) in &events {
            if let SessionEvent::Bulk(BulkMsg::Chunk { offset, data, .. }) = event {
                assert_eq!(*offset, received, "un trozo fuera de orden");
                received += data.len() as u64;
            }
        }
        viewer.watch(&world, &encoder, &events);
    }
    let click_delays: Vec<_> = acks.iter().zip(&clicks).map(|(got, sent)| *got - *sent).collect();
    let (video, click) = (percentile(&viewer.latencies, 95), percentile(&click_delays, 95));
    let rate = received as f64 * 8.0 / 8.0 / 1e6;
    println!(
        "archivo a {rate:.1} Mbps junto al video ({} bps): cuadros p95 {video:?}, clics p95 {click:?}",
        encoder.bps
    );
    assert_eq!(click_delays.len(), clicks.len());
    assert!(rate > 4.0, "el archivo apenas avanza: {rate:.1} Mbps");
    assert!(encoder.bps > 5_000_000, "el archivo le quitó la red al video: {}", encoder.bps);
    assert!(video <= ms(80), "video a {video:?}");
    assert!(click <= ms(80), "clics a {click:?}");
}

/// Al volver a moverse la imagen tras un rato quieta, ni la tasa puede haberse
/// hundido ni el primer cuadro grande salir con cuentagotas.
#[test]
fn el_reposo_no_hunde_la_tasa() {
    let mut conditions = Conditions::round_trip(30);
    conditions.jitter = ms(12);
    conditions.bps = Some(25_000_000);
    let mut world = World::connect(conditions, 15_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(12_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 4 * SECOND);
    let before = encoder.bps;
    for _ in 0..60 {
        let packet = encoder.encode(1_500, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(ms(500));
        let events = world.take(PC);
        encoder.obey(&events);
        let events = world.take(PHONE);
        viewer.watch(&world, &encoder, &events);
    }
    let idle = encoder.bps;
    viewer.latencies.clear();
    stream(&mut world, &mut encoder, &mut viewer, 2 * SECOND);
    let first = viewer.latencies[0];
    println!("antes {before}, tras 30 s quieto {idle}, 2 s después {}; primer cuadro {first:?}", encoder.bps);
    assert!(idle > 15_000_000 && encoder.bps > 12_000_000);
    assert!(first <= ms(60), "primer cuadro a {first:?}");
}

/// Con el escritorio quieto, cada cuadro suelto es la respuesta a algo que hizo el
/// usuario: que se pierda un ping no puede retenerlo.
#[test]
fn un_cuadro_suelto_sale_enseguida_aunque_haya_perdidas() {
    let mut world = World::connect(Conditions::round_trip(20), 20_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(10_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 2 * SECOND);
    world.set_conditions(|c| c.loss = 0.05);
    viewer.latencies.clear();
    for _ in 0..200 {
        world.advance(ms(700));
        let events = world.take(PC);
        encoder.obey(&events);
        let packet = encoder.encode(3_000, world.clock(PC));
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(ms(100));
        let events = world.take(PHONE);
        viewer.watch(&world, &encoder, &events);
    }
    let (p50, p95) = (percentile(&viewer.latencies, 50), percentile(&viewer.latencies, 95));
    println!(
        "cuadros sueltos con 5 % de pérdida: {} de 200, p50 {p50:?}, p95 {p95:?}",
        viewer.latencies.len()
    );
    assert!(viewer.latencies.len() >= 195, "{} de 200", viewer.latencies.len());
    assert!(p50 <= ms(11) && p95 <= ms(80), "p50 {p50:?}, p95 {p95:?}");
}

/// Un cambio pequeño cabe en un paquete. Si se pierde y no cambia nada más, ningún
/// otro paquete delata el hueco: la pantalla se quedaría con la imagen anterior.
#[test]
fn la_ultima_imagen_siempre_llega() {
    let mut world = World::connect(Conditions::round_trip(40), 10_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(5_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, SECOND);
    world.set_conditions(|c| c.loss = 0.1);
    viewer.latencies.clear();
    for i in 0..200 {
        let mut last = None;
        for step in 0..12 {
            // Un aviso se atiende enseguida, aunque la pantalla siga quieta: si se pierden
            // varios pings seguidos, el cambio puede haberse quedado sin salir.
            if step == 0 || encoder.key_wanted || encoder.invalid_from.is_some() {
                let packet = encoder.encode(400, world.clock(PC));
                let now = world.now;
                world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
                last = Some(packet.frame_id);
            }
            world.advance(ms(50));
            let events = world.take(PC);
            encoder.obey(&events);
        }
        let events = world.take(PHONE);
        viewer.watch(&world, &encoder, &events);
        assert_eq!(viewer.shown.last().copied(), last, "cambio {i}: se quedó la imagen vieja");
    }
    let p95 = percentile(&viewer.latencies, 95);
    println!(
        "cambios sueltos de un paquete con 10 % de pérdida: p95 {p95:?}, máximo {:?}",
        viewer.latencies.iter().max()
    );
    assert!(p95 <= ms(60), "p95 de {p95:?}");
}

/// Al parar el dedo ya no hay otro mensaje que corrija la pérdida del último.
#[test]
fn la_ultima_posicion_del_puntero_siempre_llega() {
    let mut world = World::connect(Conditions::round_trip(40), 5_000_000);
    world.set_conditions(|c| {
        c.loss = 0.2;
        c.reorder = 0.2;
    });
    let mut seq = 0;
    for stop in 0..100u16 {
        for step in 0..5 {
            seq += 1;
            let pos = Point { x: stop, y: step };
            world.session(PHONE).send_rt(&RtMsg::Pointer(PointerState { seq, pos }));
            world.advance(ms(8));
        }
        world.advance(ms(300));
        let pointers: Vec<_> = world
            .take(PC)
            .into_iter()
            .filter_map(|(_, e)| match e {
                SessionEvent::Pointer(p) => Some(p),
                _ => None,
            })
            .collect();
        assert!(pointers.windows(2).all(|w| w[0].seq < w[1].seq), "retrocede o se repite: {pointers:?}");
        assert_eq!(pointers.last().map(|p| p.pos), Some(Point { x: stop, y: 4 }));
    }
}

/// El celular cambió de red: otra sesión releva a la que se quedó sin salida.
#[test]
fn la_entrada_sobrevive_al_relevo_de_la_sesion() {
    let mut old = World::connect(Conditions::round_trip(40), 5_000_000);
    let event = key;
    let inputs = |world: &mut World| input_of(&world.take(PC));
    for i in 0..10 {
        old.session(PHONE).send_input(vec![event(i)]);
        old.advance(ms(5));
    }
    // Los últimos llegaron, pero su confirmación se pierde.
    old.wires[PHONE].conditions.down = true;
    old.advance(ms(25));
    old.set_conditions(|c| c.down = true);
    for i in 10..20 {
        old.session(PHONE).send_input(vec![event(i)]);
        old.advance(ms(5));
    }
    let mut received = inputs(&mut old);
    assert!(!received.is_empty() && received.len() < 20);

    let mut new = World::connect(Conditions::round_trip(40), 5_000_000);
    new.session(PHONE).send_input(vec![event(20)]);
    for who in [PC, PHONE] {
        new.peers[who].session.take_over_input(&mut old.peers[who].session);
    }
    new.session(PHONE).send_input(vec![event(21)]);
    new.advance(ms(500));
    received.extend(inputs(&mut new));
    assert_eq!(received, (0..22).map(event).collect::<Vec<_>>());
}

#[test]
fn el_cierre_avisa_al_otro_lado() {
    for loss in [0.0, 0.3] {
        let mut world = World::connect(Conditions::round_trip(40), 5_000_000);
        world.set_conditions(|c| c.loss = loss);
        world.session(PHONE).close();
        world.advance(ms(100));
        let closed = |events: &[(Instant, SessionEvent)]| {
            matches!(events.last(), Some((_, SessionEvent::Closed)))
                && events.iter().filter(|(_, e)| matches!(e, SessionEvent::Closed)).count() == 1
        };
        let (phone, pc) = (world.take(PHONE), world.take(PC));
        assert!(closed(&phone), "quien cierra termina enseguida");
        assert!(closed(&pc), "con pérdida {loss}: el otro lado no se enteró");
        // Una sesión cerrada no da señales de vida ni falla si la siguen usando.
        let sent = world.wires[PC].bytes;
        world.session(PHONE).send_ctl(&CtlMsg::Bye);
        world.session(PHONE).send_input(vec![InputEvent::ReleaseAll]);
        world.session(PHONE).close();
        world.advance(3 * SECOND);
        assert_eq!(world.wires[PC].bytes, sent);
        assert!(world.take(PHONE).is_empty() && world.take(PC).is_empty());
    }
}

/// El sonido no espera en la cola del video.
#[test]
fn el_sonido_no_espera_al_video() {
    let mut conditions = Conditions::round_trip(20);
    conditions.bps = Some(50_000_000);
    let mut world = World::connect(conditions, 5_000_000);
    world.session(PC).set_bitrate_limits(500_000, 5_000_000);
    let mut encoder = Encoder::new(4_000_000);
    let (mut sent, mut received) = (Vec::new(), Vec::new());
    for i in 0..300u32 {
        // Un cuadro enorme tarda más de 100 ms en salir a este ritmo.
        if i % 50 == 0 {
            let packet = encoder.encode(90_000, world.clock(PC));
            let now = world.now;
            world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        }
        // El capturador se reinicia a mitad y pierde una trama antes de eso.
        let seq = if i < 150 { 1_000 + i + u32::from(i > 100) } else { i - 150 };
        let packet = AudioPacket { seq, capture_us: world.clock(PC), data: vec![i as u8; 160] };
        let now = world.now;
        world.session(PC).send_audio(&packet, now);
        sent.push((world.now, packet));
        world.advance(ms(10));
        for (at, event) in world.take(PHONE) {
            if let SessionEvent::Audio(packet) = event {
                received.push((at, packet));
            }
        }
    }
    world.advance(ms(100));
    let rest = world.take(PHONE).into_iter().filter_map(|(at, e)| match e {
        SessionEvent::Audio(packet) => Some((at, packet)),
        _ => None,
    });
    received.extend(rest);
    assert_eq!(received.len(), sent.len());
    let seqs: Vec<_> = received.iter().map(|(_, p)| p.seq).collect();
    let steps: Vec<_> = seqs.windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(steps.iter().filter(|s| **s != 1).collect::<Vec<_>>(), [&2], "solo se nota la trama perdida");
    for ((got_at, got), (sent_at, original)) in received.iter().zip(&sent) {
        assert_eq!((got.capture_us, &got.data), (original.capture_us, &original.data));
        assert!(*got_at - *sent_at <= ms(16), "una trama tardó {:?}", *got_at - *sent_at);
    }
}

/// El Wi-Fi del celular se cae, sigue por la otra dirección sin cortar nada y
/// vuelve cuando el Wi-Fi regresa.
#[test]
fn cambia_de_via_sin_cortar_la_sesion() {
    let pc = vec!["192.168.1.10:47820".parse().unwrap()];
    let wifi: SocketAddr = "192.168.1.20:47821".parse().unwrap();
    let mobile: SocketAddr = "10.40.7.9:47821".parse().unwrap();
    // La segunda vez, el PC no conoce la dirección del Wi-Fi: la descubre ICE.
    for announced in [vec![wifi, mobile], vec![mobile]] {
        let hidden = !announced.contains(&wifi);
        let mut world =
            World::with_addresses(Conditions::round_trip(20), 5_000_000, [pc.clone(), vec![wifi, mobile]]);
        world.start_connecting_with(|_, phone| phone.candidates.retain(|c| announced.contains(&c.addr)));
        world.wait_connected();
        world.advance(SECOND);
        let used = |events: &[(Instant, SessionEvent)]| {
            let mut paths = events.iter().filter_map(|(_, e)| match e {
                SessionEvent::Connected { remote, .. } | SessionEvent::PathChanged { remote, .. } => {
                    Some(*remote)
                }
                _ => None,
            });
            paths.next_back()
        };
        let first = used(&world.take(PC)).unwrap();
        assert!(hidden || first == wifi, "la primera dirección es la preferida");
        let (mut encoder, mut viewer) = (Encoder::new(2_000_000), Viewer::default());
        world.session(PC).set_bitrate_limits(500_000, 2_000_000);
        stream(&mut world, &mut encoder, &mut viewer, SECOND);

        // La dirección en uso deja de existir.
        let other = if first == wifi { mobile } else { wifi };
        world.peers[PHONE].addresses = vec![other];
        world.wires[PC].blocked = Some(first);
        let mut switch_to = |world: &mut World, expected: SocketAddr| {
            let since = world.now;
            while world.now < since + 15 * SECOND {
                let packet = encoder.encode(4_000, world.clock(PC));
                let now = world.now;
                world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
                world.advance(Duration::from_micros(16_667));
                let events = world.take(PC);
                encoder.obey(&events);
                let path = used(&events);
                let events = world.take(PHONE);
                viewer.watch(world, &encoder, &events);
                if path == Some(expected) {
                    let shown = viewer.shown.len();
                    let time = world.now - since;
                    stream(world, &mut encoder, &mut viewer, SECOND);
                    assert!(viewer.shown.len() > shown + 40, "el video no volvió");
                    return time;
                }
            }
            panic!("no cambió a {expected}");
        };
        let time = switch_to(&mut world, other);
        println!("dirección oculta {hidden}: cambió de vía en {time:?}");
        assert!(time <= ms(2_000), "{time:?}");
        world.peers[PHONE].addresses = vec![wifi, mobile];
        world.wires[PC].blocked = None;
        if !hidden {
            println!("volvió en {:?}", switch_to(&mut world, first));
        }
    }
}

/// Quien mira abre otra superficie: el decodificador empieza de cero.
#[test]
fn pedir_una_clave_la_consigue_aunque_haya_perdidas() {
    let mut world = World::connect(Conditions::round_trip(40), 5_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(3_000_000), Viewer::default());
    world.session(PC).set_bitrate_limits(500_000, 3_000_000);
    stream(&mut world, &mut encoder, &mut viewer, SECOND);
    world.set_conditions(|c| c.loss = 0.2);
    for _ in 0..10 {
        stream(&mut world, &mut encoder, &mut viewer, ms(300));
        world.session(PHONE).request_keyframe(StreamKind::PcScreen);
        let (asked_at, before) = (world.now, viewer.shown.len());
        while viewer.shown.len() == before {
            assert!(world.now < asked_at + SECOND, "un segundo sin imagen");
            stream(&mut world, &mut encoder, &mut viewer, ms(16));
        }
        let first = viewer.shown[before] as usize;
        assert!(encoder.sent[first].keyframe, "tras reiniciar solo sirve una clave");
    }
    assert!(encoder.keys <= 20, "{} claves para 10 peticiones", encoder.keys);
}

/// El PC empieza a capturar mientras el celular aún conecta.
#[test]
fn el_video_anterior_a_la_conexion_no_deja_la_pantalla_en_negro() {
    let mut world = World::new(Conditions::round_trip(40), 5_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(3_000_000), Viewer::default());
    let first = encoder.encode(20_000, world.clock(PC));
    let now = world.now;
    world.session(PC).send_video(StreamKind::PcScreen, &first, now);
    world.start_connecting();
    world.wait_connected();
    let events = world.take(PC);
    encoder.obey(&events);
    assert!(encoder.key_wanted, "la primera clave no salió: hay que pedir otra");
    let connected = world.now;
    stream(&mut world, &mut encoder, &mut viewer, ms(100));
    assert!(!viewer.shown.is_empty(), "sin imagen {:?} después de conectar", world.now - connected);
}

/// El agente que captura se relanza, y la cola entre procesos tira su primera clave. Lo
/// que sigue depende de ella: hay que pedir otra, no una recuperación que la use.
#[test]
fn si_la_primera_clave_de_otro_codificador_no_sale_se_pide_otra() {
    let mut world = World::connect(Conditions::round_trip(40), 5_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(3_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, SECOND);
    world.advance(ms(200));
    world.take(PHONE);
    let mut encoder = Encoder::new(3_000_000);
    const OFFSET: u32 = 5_000_000;
    encoder.encode(20_000, world.clock(PC));
    let mut shown = Vec::new();
    for _ in 0..30 {
        let mut packet = encoder.encode(4_000, world.clock(PC));
        packet.frame_id += OFFSET;
        let now = world.now;
        world.session(PC).send_video(StreamKind::PcScreen, &packet, now);
        world.advance(Duration::from_micros(16_667));
        let mut events = world.take(PC);
        for (_, event) in &mut events {
            if let SessionEvent::FramesLost { first, last, .. } = event {
                (*first, *last) = (*first - OFFSET, *last - OFFSET);
            }
        }
        encoder.obey(&events);
        for (_, event) in world.take(PHONE) {
            let SessionEvent::Video { packet, .. } = event else { continue };
            let id = encoder.by_capture[&(packet.capture_us as u32)];
            if let Some(needed) = encoder.reference[id as usize] {
                assert!(shown.contains(&needed), "el cuadro {id} depende de {needed}, que no llegó");
            }
            shown.push(id);
        }
    }
    assert!(shown.len() >= 25, "solo {} de 30", shown.len());
}

#[test]
fn las_estadisticas_reflejan_la_conexion() {
    let mut world = World::connect(Conditions::round_trip(60), 8_000_000);
    world.session(PC).set_bitrate_limits(1_000_000, 4_000_000);
    let (mut encoder, mut viewer) = (Encoder::new(4_000_000), Viewer::default());
    stream(&mut world, &mut encoder, &mut viewer, 3 * SECOND);
    let (pc, phone) = (world.peers[PC].session.stats(), world.peers[PHONE].session.stats());
    println!("PC {pc:?}\ncelular {phone:?}");
    assert!((55_000..70_000).contains(&pc.rtt_us) && (55_000..70_000).contains(&phone.rtt_us));
    assert_eq!(pc.target_bps, 4_000_000);
    assert!((3_500_000..5_500_000).contains(&pc.sent_bps));
    assert!(phone.received_bps.abs_diff(pc.sent_bps) < pc.sent_bps / 5);
    assert_eq!((phone.frames_received as usize, phone.frames_lost), (viewer.shown.len(), 0));
    world.set_conditions(|c| c.loss = 0.1);
    stream(&mut world, &mut encoder, &mut viewer, 3 * SECOND);
    let (pc, phone) = (world.peers[PC].session.stats(), world.peers[PHONE].session.stats());
    assert!((4.0..20.0).contains(&pc.loss_pct), "{pc:?}");
    assert!(phone.loss_pct > 3.0, "{phone:?}");
    assert_eq!(phone.frames_received as usize, viewer.shown.len());
}
