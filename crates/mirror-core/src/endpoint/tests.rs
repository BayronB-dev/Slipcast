//! Puntos de conexión enteros unidos por una red simulada, con routers y nube. El tiempo
//! también es simulado: rendirse a los 30 segundos no cuesta 30 segundos.

mod alerts;
mod cloud;
mod friends;
mod pairing;

use super::common::World;
use super::hub::Hub;
use crate::api::*;
use crate::cloud::{CloudAccess, CloudEvent};
use crate::crypto::random;
use crate::net::interfaces::Interface;
use mirror_proto::cloud::{CloudDown, CloudUp, MemberPresence};
use mirror_proto::ipc::{Outdated, PathKind, VideoPacket};
use mirror_proto::pairing::PAIR_MAGIC;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind, PC_PORT, PC_PORTS, PHONE_PORT, PROTOCOL_VERSION};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

const PC: usize = 0;
const PHONE: usize = 1;
const HOUR_MS: u64 = 3_600_000;
const SECOND: Duration = Duration::from_secs(1);
const URL: &str = "https://nube.ejemplo";
/// La dirección pública de cada casa y la del celular en la red móvil.
const HOME: &str = "203.0.113.7";
const MOBILE: &str = "198.51.100.9";
const STUN: &str = "192.0.2.1";
/// Dos equipos que se contestan sin fin no dan ningún error: solo llenan la memoria, hasta colgar
/// el PC en el que corre la prueba. La que más usa no pasa de la cuarta parte de estos topes.
const MAX_PER_INSTANT: usize = 5_000;
const MAX_PER_TEST: usize = 50_000;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// ---------------------------------------------------------------- El mundo

enum Out {
    Datagram { from: Option<IpAddr>, to: SocketAddr, data: Vec<u8> },
    Cloud { group: DeviceId, up: CloudUp },
}

#[derive(Default)]
struct Fake {
    out: Vec<Out>,
    events: Vec<Event>,
    interfaces: Vec<Interface>,
    unix_ms: u64,
    clouds: BTreeMap<DeviceId, CloudAccess>,
    /// Lo que se le pidió a la nube, en orden.
    asked_of_clouds: Vec<Asked>,
    mapping: Option<bool>,
    stun_wanted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Rejoin,
    Check,
    Welcomed(DeviceId),
}

impl Fake {
    fn put(&mut self, out: Out) {
        assert!(self.out.len() < MAX_PER_INSTANT, "un equipo envía sin parar en el mismo instante");
        self.out.push(out);
    }
}

impl World for Fake {
    fn send(&mut self, from: Option<IpAddr>, to: SocketAddr, data: &[u8]) {
        assert!(data.len() <= 1_232, "datagrama de {} bytes", data.len());
        self.put(Out::Datagram { from, to, data: data.to_vec() });
    }

    fn emit(&mut self, event: Event) {
        self.events.push(event);
    }

    fn unix_ms(&self) -> u64 {
        self.unix_ms
    }

    fn interfaces(&mut self) -> Vec<Interface> {
        self.interfaces.clone()
    }

    fn set_cloud(&mut self, group: DeviceId, access: Option<CloudAccess>) -> bool {
        let before = self.clouds.get(&group).cloned();
        match &access {
            Some(access) => _ = self.clouds.insert(group, access.clone()),
            None => _ = self.clouds.remove(&group),
        }
        before.is_some() && before != access
    }

    fn cloud_send(&mut self, group: DeviceId, up: CloudUp) {
        if self.clouds.contains_key(&group) {
            self.put(Out::Cloud { group, up });
        }
    }

    fn rejoin_clouds(&mut self) {
        self.asked_of_clouds.push(Asked::Rejoin);
    }

    fn check_clouds(&mut self) {
        self.asked_of_clouds.push(Asked::Check);
    }

    fn welcomed_to(&mut self, group: DeviceId) {
        self.asked_of_clouds.push(Asked::Welcomed(group));
    }

    fn map_port(&mut self, open: bool) {
        self.mapping = Some(open);
    }

    fn find_stun(&mut self) {
        self.stun_wanted = true;
    }
}

/// Un datagrama entre equipos de la misma casa.
#[derive(Clone)]
struct Letter {
    from: SocketAddr,
    to: SocketAddr,
    data: Vec<u8>,
}

/// Alguien por quien pasa todo lo que se dicen en casa: decide qué sigue, cómo y cuántas veces.
type Meddler = Box<dyn FnMut(Letter) -> Vec<Letter>>;

enum Parcel {
    Datagram { from: SocketAddr, to: SocketAddr, data: Vec<u8> },
    Cloud { group: DeviceId, event: CloudEvent },
    StunServers,
}

struct Device {
    hub: Hub<Fake>,
    id: DeviceId,
    config: EndpointConfig,
    port: u16,
    off: bool,
    /// Se quedó sin luz, y la nube todavía no lo ha notado.
    dark_since: Option<Instant>,
    /// Adelanto o atraso de su reloj.
    skew_ms: i64,
    wake: Option<Instant>,
    events: Vec<(Instant, Event)>,
    /// Lo que envió, por UDP y por la nube.
    sent: usize,
    /// De eso, los sobres: lo que despierta a quien duerme.
    envelopes: usize,
    /// Y lo que envió para unirse.
    pairing: Vec<Letter>,
    ups: Vec<CloudUp>,
}

struct Lab {
    start: Instant,
    now: Instant,
    devices: Vec<Device>,
    flying: BTreeMap<(Instant, u64), (usize, Parcel)>,
    count: u64,
    /// Mensajes y avisos del instante actual, y de toda la prueba.
    at_once: (Instant, usize),
    in_all: usize,
    /// Puertos que los routers traducen: dentro y fuera.
    nat: Vec<(SocketAddr, SocketAddr)>,
    /// Los routers solo dejan entrar respuestas: a quién escribió cada equipo.
    strict: Option<BTreeSet<(SocketAddr, SocketAddr)>>,
    /// Puertos de fuera por los que entra cualquiera, y quién entró por ellos.
    open_ports: Vec<SocketAddr>,
    entered: BTreeMap<(SocketAddr, SocketAddr), SocketAddr>,
    stun_works: bool,
    cloud_works: bool,
    /// Los grupos de la nube, con las mismas reglas que `cloud/src/room.ts`: solo entran el PC y a
    /// quien él admite, y con eso basta para hablarse aunque el PC no esté.
    rooms: BTreeMap<DeviceId, BTreeMap<DeviceId, MemberPresence>>,
    /// Lo que sale de estos equipos se pierde.
    muted: [bool; 3],
    /// Lo que sale se queda por el camino hasta entonces.
    stalled_until: Option<Instant>,
    /// Qué datagramas se pierden, por su número.
    lost: fn(u64) -> bool,
    /// En casa: cuánto se retrasa cada uno, y cuáles llegan dos veces.
    late: fn(u64) -> Duration,
    twice: fn(u64) -> bool,
    meddler: Option<Meddler>,
}

fn wifi(last: u8) -> Vec<Interface> {
    vec![Interface {
        ip: [192, 168, 1, last].into(),
        prefix: 24,
        broadcast: Some([192, 168, 1, 255].into()),
        mac: Some([0xA; 6]),
        index: 3,
    }]
}

fn mobile() -> Vec<Interface> {
    vec![Interface { ip: [10, 40, 7, 9].into(), prefix: 32, broadcast: None, mac: None, index: 7 }]
}

fn config(kind: DeviceKind, name: &str) -> EndpointConfig {
    EndpointConfig {
        kind,
        seed: IdentitySeed(random()),
        name: name.into(),
        app_version: "0.1.0".into(),
        peers: Vec::new(),
        port: 0,
        cloud_url: None,
        upnp: false,
        lan_only: false,
        loopback_only: false,
    }
}

impl Lab {
    /// Un PC y un celular en la misma Wi-Fi, sin emparejar.
    fn strangers() -> Self {
        let start = Instant::now();
        let mut lab = Self {
            start,
            now: start,
            devices: Vec::new(),
            flying: BTreeMap::new(),
            count: 0,
            at_once: (start, 0),
            in_all: 0,
            nat: vec![(at([10, 40, 7, 9], PHONE_PORT), at_text(MOBILE, 50_000))],
            strict: None,
            open_ports: Vec::new(),
            entered: BTreeMap::new(),
            stun_works: true,
            cloud_works: true,
            rooms: BTreeMap::new(),
            muted: [false; 3],
            stalled_until: None,
            lost: |_| false,
            late: |_| Duration::ZERO,
            twice: |_| false,
            meddler: None,
        };
        lab.add(config(DeviceKind::Pc, "PC de la sala"), PC_PORT, wifi(5));
        lab.add(config(DeviceKind::Phone, "moto g(60)"), PHONE_PORT, wifi(20));
        lab
    }

    fn new() -> Self {
        let mut lab = Self::strangers();
        lab.pair(PHONE);
        lab
    }

    fn connected() -> Self {
        let mut lab = Self::new();
        lab.connect();
        lab
    }

    fn add(&mut self, config: EndpointConfig, port: u16, interfaces: Vec<Interface>) -> usize {
        let world = Fake { interfaces, unix_ms: self.unix_ms(0), ..Fake::default() };
        let hub = Hub::new(config.clone(), port, world, self.now);
        let id = hub.common.me;
        self.devices.push(Device {
            hub,
            id,
            config,
            port,
            off: false,
            dark_since: None,
            skew_ms: 0,
            wake: Some(self.now),
            events: Vec::new(),
            sent: 0,
            envelopes: 0,
            pairing: Vec::new(),
            ups: Vec::new(),
        });
        self.join_clouds(self.devices.len() - 1);
        self.devices.len() - 1
    }

    /// El programa se cierra de golpe y vuelve a abrirse con lo que tenía guardado.
    fn restart(&mut self, who: usize) {
        self.restart_with(who, |_| {});
    }

    fn restart_with(&mut self, who: usize, change: impl FnMut(&mut PeerRecord)) {
        let mut records = self.devices[who].hub.records();
        records.iter_mut().for_each(change);
        self.reopen(who, records);
    }

    fn reopen(&mut self, who: usize, records: Vec<PeerRecord>) {
        let unix_ms = self.unix_ms(self.devices[who].skew_ms);
        let device = &mut self.devices[who];
        let common = &device.hub.common;
        (device.config.name, device.config.cloud_url) = (common.name.clone(), common.cloud_url.clone());
        (device.config.lan_only, device.config.peers) = (common.lan_only, records);
        let interfaces = device.hub.common.world.interfaces.clone();
        let world = Fake { interfaces, unix_ms, ..Fake::default() };
        device.hub = Hub::new(device.config.clone(), device.port, world, self.now);
        device.wake = Some(self.now);
        device.events.clear();
        self.join_clouds(who);
    }

    /// Sin despedirse: se fue la luz.
    fn switch_off(&mut self, who: usize) {
        let device = &mut self.devices[who];
        (device.off, device.wake) = (true, None);
        for group in device.hub.common.world.clouds.clone().into_keys() {
            self.leave(who, group);
        }
    }

    /// Lo mismo, pero nadie se entera: el servidor no nota que calla hasta que lo repasa.
    fn cut_power(&mut self, who: usize) {
        let now = self.now;
        let device = &mut self.devices[who];
        (device.off, device.wake, device.dark_since) = (true, None, Some(now));
    }

    fn switch_on(&mut self, who: usize) {
        (self.devices[who].off, self.devices[who].dark_since) = (false, None);
        self.restart(who);
    }

    fn unix_ms(&self, skew_ms: i64) -> u64 {
        (1_798_000_000_000 + (self.now - self.start).as_millis() as u64).saturating_add_signed(skew_ms)
    }

    fn id(&self, who: usize) -> DeviceId {
        self.devices[who].id
    }

    // --- Red

    fn act<R>(&mut self, who: usize, act: impl FnOnce(&mut Hub<Fake>, Instant) -> R) -> R {
        let unix_ms = self.unix_ms(self.devices[who].skew_ms);
        let device = &mut self.devices[who];
        assert!(!device.off, "ese equipo está apagado");
        device.hub.common.world.unix_ms = unix_ms;
        let world = &device.hub.common.world;
        let (clouds, asked) = (world.clouds.clone(), world.asked_of_clouds.len());
        let result = act(&mut device.hub, self.now);
        device.wake = device.hub.advance(self.now);
        let world = &mut device.hub.common.world;
        let links = world.clouds.clone();
        let checks = world.asked_of_clouds[asked..].contains(&Asked::Check);
        let stun_wanted = std::mem::take(&mut world.stun_wanted);
        let (events, out) = (std::mem::take(&mut world.events), std::mem::take(&mut world.out));
        self.tally(1 + events.len() + out.len());
        self.devices[who].events.extend(events.into_iter().map(|event| (self.now, event)));
        for out in out {
            self.route(who, out);
        }
        for group in clouds.keys().filter(|group| links.get(group) != clouds.get(group)) {
            self.leave(who, *group);
        }
        for group in links.keys().filter(|group| links.get(group) != clouds.get(group)) {
            self.enter(who, *group);
        }
        for group in links.keys().filter(|_| checks) {
            self.review(who, *group);
        }
        if stun_wanted {
            self.fly(who, ms(30), Parcel::StunServers);
        }
        result
    }

    fn tally(&mut self, new: usize) {
        if self.at_once.0 != self.now {
            self.at_once = (self.now, 0);
        }
        self.at_once.1 += new;
        self.in_all += new;
        let senders = || self.devices.iter().map(|d| format!("«{}» envió {}", d.config.name, d.sent));
        let who = || senders().collect::<Vec<_>>().join(", ");
        assert!(self.at_once.1 <= MAX_PER_INSTANT, "se contestan sin que avance el tiempo: {}", who());
        assert!(self.in_all <= MAX_PER_TEST, "se contestan sin fin: {}", who());
    }

    fn command(&mut self, who: usize, command: Command) {
        self.act(who, |hub, now| hub.command(command, now));
    }

    fn fly(&mut self, to: usize, delay: Duration, parcel: Parcel) {
        self.count += 1;
        let arrival = self.stalled_until.map_or(self.now, |until| until.max(self.now)) + delay;
        self.flying.insert((arrival, self.count), (to, parcel));
    }

    fn route(&mut self, who: usize, out: Out) {
        let device = &mut self.devices[who];
        device.sent += 1;
        device.envelopes += usize::from(match &out {
            Out::Cloud { up, .. } => matches!(up, CloudUp::Send { .. }),
            Out::Datagram { data, .. } => data.first() == Some(&ENVELOPE_MAGIC),
        });
        match out {
            Out::Cloud { group, up } => {
                device.ups.push(up.clone());
                if self.cloud_works {
                    self.meet(who, group, up);
                }
            }
            Out::Datagram { from, to, data } => {
                self.count += 1;
                let own = &device.hub.common.world.interfaces;
                let source = own.iter().find(|i| from.is_none_or(|ip| ip == i.ip)).cloned();
                if let Some(source) = source.as_ref().filter(|_| data.first() == Some(&PAIR_MAGIC)) {
                    let from = SocketAddr::new(source.ip, device.port);
                    device.pairing.push(Letter { from, to, data: data.clone() });
                }
                let muted = self.muted.get(who) == Some(&true);
                if let Some(source) = source.filter(|_| !muted && !(self.lost)(self.count)) {
                    self.route_datagram(who, source, to, data);
                }
            }
        }
    }

    fn route_datagram(&mut self, who: usize, source: Interface, to: SocketAddr, data: Vec<u8>) {
        let from = SocketAddr::new(source.ip, self.devices[who].port);
        if source.is_neighbor(to.ip()) {
            let letter = Letter { from, to, data };
            let letters = match &mut self.meddler {
                Some(meddler) => meddler(letter),
                None => vec![letter],
            };
            letters.into_iter().for_each(|letter| self.hand(letter));
            return;
        }
        // Hacia internet: el router cambia el origen y, al otro lado, el destino.
        let Some((_, usual)) = self.nat.iter().find(|(inside, _)| *inside == from).copied() else { return };
        let seen = self.entered.get(&(from, to)).copied().unwrap_or(usual);
        if let Some(contacts) = &mut self.strict {
            contacts.insert((from, to));
        }
        if to == at_text(STUN, 3478) {
            if self.stun_works {
                let answer = Parcel::Datagram { from: to, to: from, data: stun_answer(&data, seen) };
                self.fly(who, ms(20), answer);
            }
            return;
        }
        let Some((inside, _)) = self.nat.iter().find(|(_, outside)| *outside == to).copied() else { return };
        if self.open_ports.contains(&to) {
            self.entered.insert((inside, seen), to);
        } else if self.strict.as_ref().is_some_and(|contacts| !contacts.contains(&(inside, seen))) {
            return;
        }
        let owns = |d: &Device| {
            d.port == inside.port() && d.hub.common.world.interfaces.iter().any(|i| i.ip == inside.ip())
        };
        if let Some(i) = self.devices.iter().position(owns) {
            self.fly(i, ms(25), Parcel::Datagram { from: seen, to: inside, data });
        }
    }

    /// Entrega algo a quien lo oiga en casa, que no es quien lo envió.
    fn hand(&mut self, Letter { from, to, data }: Letter) {
        let hears = |i: &Interface| i.ip == to.ip() || i.broadcast.map(IpAddr::from) == Some(to.ip());
        for i in 0..self.devices.len() {
            let other = &self.devices[i];
            let own = &other.hub.common.world.interfaces;
            if other.port != to.port() || !own.iter().any(hears) || own.iter().any(|i| i.ip == from.ip()) {
                continue;
            }
            for _ in 0..if (self.twice)(self.count) { 2 } else { 1 } {
                let delay = ms(2) + (self.late)(self.count);
                self.fly(i, delay, Parcel::Datagram { from, to, data: data.clone() });
            }
        }
    }

    // --- Nube

    fn join_clouds(&mut self, who: usize) {
        for group in self.devices[who].hub.common.world.clouds.clone().into_keys() {
            self.enter(who, group);
        }
    }

    /// Quien aún no está admitido se queda fuera, y entra en cuanto lo admiten. Y quien no es el PC necesita
    /// además su pase.
    fn enter(&mut self, who: usize, group: DeviceId) {
        let (id, kind, last_seen_ms) = (self.id(who), self.devices[who].config.kind, self.unix_ms(0));
        let access = &self.devices[who].hub.common.world.clouds[&group];
        if id != group && access.pass.is_none() {
            return;
        }
        let room = self.rooms.entry(group).or_default();
        if id == group {
            let owner = MemberPresence { id, kind, online: false, last_seen_ms, farewell: None };
            room.entry(id).or_insert(owner);
        }
        let Some(member) = room.get_mut(&id).filter(|_| self.cloud_works) else { return };
        (member.online, member.farewell) = (true, None);
        self.fly(who, ms(50), Parcel::Cloud { group, event: CloudEvent::Online });
        self.tell_room(group);
    }

    fn leave(&mut self, who: usize, group: DeviceId) {
        let (id, now_ms) = (self.id(who), self.unix_ms(0));
        let member = self.rooms.get_mut(&group).and_then(|room| room.get_mut(&id));
        if let Some(member) = member.filter(|member| member.online) {
            (member.online, member.last_seen_ms) = (false, now_ms);
            self.tell_room(group);
        }
    }

    /// Alguien pregunta quién hay, y la nube repasa a quién lleva demasiado sin oír.
    fn review(&mut self, who: usize, group: DeviceId) {
        let silent = |d: &Device| d.dark_since.is_some_and(|since| self.now >= since + 130 * SECOND);
        let gone: Vec<_> = (0..self.devices.len()).filter(|i| silent(&self.devices[*i])).collect();
        gone.into_iter().for_each(|i| self.leave(i, group));
        let room = self.rooms.entry(group).or_default();
        if room.get(&self.devices[who].id).is_some_and(|member| member.online) {
            let members = room.values().cloned().collect();
            self.cloud_says(self.id(who), group, CloudDown::Presence { members });
        }
    }

    fn tell_room(&mut self, group: DeviceId) {
        let now_ms = self.unix_ms(0);
        let room = self.rooms.entry(group).or_default();
        room.values_mut().filter(|member| member.online).for_each(|member| member.last_seen_ms = now_ms);
        let members: Vec<_> = room.values().cloned().collect();
        for member in members.iter().filter(|member| member.online) {
            self.cloud_says(member.id, group, CloudDown::Presence { members: members.clone() });
        }
    }

    fn cloud_says(&mut self, to: DeviceId, group: DeviceId, down: CloudDown) {
        if let Some(to) = self.devices.iter().position(|device| device.id == to) {
            self.fly(to, ms(40), Parcel::Cloud { group, event: CloudEvent::Down(down) });
        }
    }

    fn meet(&mut self, who: usize, group: DeviceId, up: CloudUp) {
        let (from, now_ms) = (self.id(who), self.unix_ms(0));
        let room = self.rooms.entry(group).or_default();
        let inside = |id: DeviceId| room.get(&id).is_some_and(|member| member.online);
        match up {
            CloudUp::Send { to, d } if inside(from) => {
                if inside(to) {
                    self.cloud_says(to, group, CloudDown::Msg { from, d });
                } else {
                    self.cloud_says(from, group, CloudDown::Offline { id: to });
                }
            }
            CloudUp::Allow { id, kind, .. } if from == group => {
                let new = MemberPresence { id, kind, online: false, last_seen_ms: 0, farewell: None };
                let member = room.entry(id).or_insert(new);
                if std::mem::replace(&mut member.kind, kind) != kind {
                    self.tell_room(group);
                }
                let waits =
                    |device: &Device| device.id == id && device.hub.common.world.clouds.contains_key(&group);
                let waiting = self.devices.iter().position(|device| waits(device) && !device.off);
                if let Some(who) = waiting.filter(|_| !self.rooms[&group][&id].online) {
                    self.enter(who, group);
                }
            }
            CloudUp::Revoke { id, .. } if from == group => {
                let Some(member) = room.remove(&id) else { return };
                if let Some(who) = self.devices.iter().position(|d| d.id == id).filter(|_| member.online) {
                    self.fly(who, ms(40), Parcel::Cloud { group, event: CloudEvent::Offline });
                }
                self.tell_room(group);
            }
            CloudUp::Farewell { reason } => {
                let Some(member) = room.get_mut(&from) else { return };
                (member.online, member.last_seen_ms, member.farewell) = (false, now_ms, Some(reason));
                self.tell_room(group);
            }
            _ => {}
        }
    }

    fn run(&mut self, time: Duration) {
        let end = self.now + time;
        let mut idle_turns = 0;
        loop {
            let arrival = self.flying.keys().next().map(|(at, _)| *at);
            let wakes = self.devices.iter().filter_map(|d| d.wake);
            let Some(next) = wakes.chain(arrival).min().filter(|at| *at <= end) else { break };
            idle_turns = if next > self.now { 0 } else { idle_turns + 1 };
            assert!(idle_turns < 1_000, "el hilo de alguno gira en vacío");
            self.now = self.now.max(next);
            while self.flying.first_key_value().is_some_and(|((at, _), _)| *at <= self.now) {
                let Some((_, (to, parcel))) = self.flying.pop_first() else { break };
                if self.devices[to].off {
                    continue;
                }
                match parcel {
                    Parcel::Datagram { from, to: local, data } => {
                        self.act(to, |hub, now| hub.datagram(from, local.ip(), &data, now));
                    }
                    Parcel::Cloud { group, event } => self.act(to, |hub, now| hub.cloud(group, event, now)),
                    Parcel::StunServers => {
                        self.act(to, |hub, now| hub.stun_found(vec![at_text(STUN, 3478)], now));
                    }
                }
            }
            for who in 0..self.devices.len() {
                if self.devices[who].wake.is_some_and(|at| at <= self.now) {
                    self.act(who, |_, _| ());
                }
            }
        }
        self.now = end;
    }

    /// Avanza a pasos hasta que pase algo. Lo que no pasa en diez segundos de los suyos ya no va a pasar.
    fn run_until<T>(&mut self, step: Duration, happened: impl Fn(&Self) -> Option<T>) -> T {
        let end = self.now + 10 * SECOND;
        loop {
            if let Some(found) = happened(self) {
                return found;
            }
            assert!(self.now < end, "diez segundos esperando algo que no pasa");
            self.run(step);
        }
    }

    // --- Pasos comunes

    fn pair(&mut self, phone: usize) {
        self.pair_with(PC, phone);
    }

    /// Con el código, y aceptando en Windows si lo pregunta.
    fn pair_with(&mut self, pc: usize, phone: usize) {
        let text = self.open_door(pc, false);
        self.command(phone, Command::AcceptInvite { text, cable: false });
        self.run(ms(25));
        self.accept(pc);
        self.run(ms(25));
        assert!(self.knows(pc, phone) && self.knows(phone, pc), "no se emparejaron");
    }

    fn open_door(&mut self, pc: usize, cable: bool) -> String {
        self.command(pc, Command::BeginPairing { cable });
        self.code(pc).expect("no hay código")
    }

    /// El código que enseña ese PC.
    fn code(&self, pc: usize) -> Option<String> {
        let events = self.devices[pc].events.iter().rev();
        events.into_iter().find_map(|(_, event)| match event {
            Event::Invite { text, .. } => Some(text.clone()),
            _ => None,
        })
    }

    /// Acepta lo último que preguntó Windows, si preguntó algo.
    fn accept(&mut self, pc: usize) {
        let asked = self.devices[pc].events.iter().rev().find_map(|(_, event)| match event {
            Event::PairingApproval { token, .. } => Some(*token),
            _ => None,
        });
        if let Some(token) = asked {
            self.command(pc, Command::ApprovePairing { token, yes: true });
        }
    }

    fn knows(&self, who: usize, other: usize) -> bool {
        let id = self.id(other);
        let paired = |event: &Event| matches!(event, Event::PeerUpdated { peer, .. } if peer.id == id);
        self.devices[who].events.iter().any(|(_, event)| paired(event))
    }

    fn watch(&mut self, phone: usize) {
        let want = SessionWant { view_pc: true, view_phone: false };
        let view = Some(ViewRequest::new(StreamKind::PcScreen));
        self.command(phone, Command::Connect { peer: self.id(PC), want, view });
    }

    fn connect(&mut self) {
        self.watch(PHONE);
        self.run(ms(300));
        assert_eq!(self.story(PHONE), ["llama", "conecta"]);
        assert_eq!(self.story(PC), ["llama", "conecta"]);
        self.forget_events();
    }

    fn forget_events(&mut self) {
        self.devices.iter_mut().for_each(|d| d.events.clear());
    }

    /// Un sobre auténtico del otro equipo para `who`, de otra versión del protocolo.
    fn other_version(&self, who: usize, version: u8) -> Vec<u8> {
        let other = if who == PC { PHONE } else { PC };
        let header = [&[ENVELOPE_MAGIC, version][..], &self.id(other).0, &self.id(who).0].concat();
        let content = mirror_proto::encode(&(self.unix_ms(0), "otro formato"));
        crate::crypto::encrypt(&record(self).pair_key, &header, &content)
    }

    fn hear(&mut self, who: usize, envelope: &[u8]) {
        let (pc, phone) = (at([192, 168, 1, 5], PC_PORT), at([192, 168, 1, 20], PHONE_PORT));
        let (from, local) = if who == PC { (phone, pc) } else { (pc, phone) };
        self.act(who, |hub, now| hub.datagram(from, local.ip(), envelope, now));
    }

    fn hear_other_version(&mut self, who: usize, version: u8) {
        let envelope = self.other_version(who, version);
        self.hear(who, &envelope);
    }

    fn outdated(&self, who: usize) -> Vec<Outdated> {
        let events = self.devices[who].events.iter();
        events
            .filter_map(|(_, e)| if let Event::Outdated { which, .. } = e { Some(*which) } else { None })
            .collect()
    }

    fn seen(&self, who: usize) -> Vec<Reachability> {
        let events = self.devices[who].events.iter();
        events
            .filter_map(
                |(_, e)| if let Event::Presence { reachable, .. } = e { Some(*reachable) } else { None },
            )
            .collect()
    }

    fn find<T>(&self, who: usize, pick: impl Fn(&Event) -> Option<T>) -> Option<T> {
        self.devices[who].events.iter().find_map(|(_, event)| pick(event))
    }

    /// Cuándo ocurrió algo, contado desde `since`.
    fn when(&self, who: usize, since: Instant, is: impl Fn(&Event) -> bool) -> Option<Duration> {
        let found = self.devices[who].events.iter().find(|(at, event)| *at >= since && is(event));
        found.map(|(at, _)| *at - since)
    }

    /// Los avisos de conexión, en orden.
    fn story(&self, who: usize) -> Vec<&'static str> {
        let word = |(_, event): &(Instant, Event)| match event {
            Event::Connecting { .. } => Some("llama"),
            Event::Connected { .. } => Some("conecta"),
            Event::Interrupted { .. } => Some("se corta"),
            Event::Disconnected { reason, .. } => Some(match reason {
                DisconnectReason::Local => "termina",
                DisconnectReason::Remote => "termina el otro",
                DisconnectReason::Rejected => "rechazado",
                DisconnectReason::Unreachable => "nadie contesta",
                DisconnectReason::Lost => "se pierde",
                DisconnectReason::Forgotten => "olvidado",
            }),
            _ => None,
        };
        self.devices[who].events.iter().filter_map(word).collect()
    }

    /// Entrada que recibió un equipo.
    fn input(&self, who: usize) -> Vec<InputEvent> {
        let events = self.devices[who].events.iter().filter_map(|(_, event)| match event {
            Event::Input { events, .. } => Some(events.clone()),
            _ => None,
        });
        events.flatten().collect()
    }

    fn ctl(&self, who: usize) -> Vec<CtlMsg> {
        let messages = self.devices[who].events.iter().filter_map(|(_, event)| match event {
            Event::Ctl { msg, .. } => Some(msg.clone()),
            _ => None,
        });
        messages.collect()
    }

    fn press(&mut self, code: u16) {
        self.command(PHONE, Command::Input { peer: self.id(PC), events: vec![key(code)] });
    }

    /// El PC transmite a 50 cuadros por segundo mientras el celular pulsa teclas.
    fn stream(&mut self, time: Duration, mut keys: impl Iterator<Item = u16>) {
        let end = self.now + time;
        while self.now < end {
            let frame_id = (self.now - self.start).as_millis() as u32;
            let packet = VideoPacket {
                frame_id,
                codec: Codec::H264,
                keyframe: true,
                recovery: false,
                capture_us: crate::clock::mono_us(),
                encoded_us: 0,
                data: vec![7; 5_000],
            };
            let peer = self.id(PHONE);
            self.command(PC, Command::Video { peer, stream: StreamKind::PcScreen, packet });
            if let Some(code) = keys.next() {
                self.press(code);
            }
            self.run(ms(20));
        }
    }

    fn frames(&self, since: Instant) -> usize {
        let is_frame = |(at, event): &&(Instant, Event)| *at >= since && matches!(event, Event::Video { .. });
        self.devices[PHONE].events.iter().filter(is_frame).count()
    }

    /// Un mensaje que el PC descarta.
    fn say_something(&mut self) {
        let to = at([192, 168, 1, 5], PC_PORT);
        self.act(PHONE, |hub, _| hub.common.world.send(None, to, &[1]));
    }

    /// El celular sale de casa: de la Wi-Fi a la red móvil.
    fn leave_home(&mut self) {
        self.devices[PHONE].hub.common.world.interfaces = mobile();
    }

    /// El router de casa deja entrar por el puerto del PC.
    fn open_port(&mut self) {
        self.nat.push((at([192, 168, 1, 5], PC_PORT), at_text(HOME, PC_PORT)));
        self.open_ports.push(at_text(HOME, PC_PORT));
        self.act(PC, |hub, now| hub.port_mapped(Ok(at_text(HOME, PC_PORT)), now));
    }
}

fn at(ip: [u8; 4], port: u16) -> SocketAddr {
    SocketAddr::from((ip, port))
}

fn at_text(ip: &str, port: u16) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), port)
}

/// Lo que contesta un servidor STUN que ve llegar la pregunta desde `seen`.
fn stun_answer(question: &[u8], seen: SocketAddr) -> Vec<u8> {
    let IpAddr::V4(ip) = seen.ip() else { panic!("solo IPv4") };
    let port = seen.port().to_be_bytes();
    let mapped_address = [&[0, 1, 0, 8, 0, 1][..], &port, &ip.octets()].concat();
    [&[1, 1, 0, 12], &question[4..20], &mapped_address].concat()
}

fn key(code: u16) -> InputEvent {
    InputEvent::Key { code: KeyCode(code), down: true }
}

fn nothing() -> impl Iterator<Item = u16> {
    std::iter::empty()
}

// ---------------------------------------------------------------- Pruebas

#[test]
#[should_panic(expected = "sin que avance el tiempo: «PC de la sala» envió 0, «moto g(60)» envió 2")]
fn una_conversacion_que_no_deja_pasar_el_tiempo_se_corta() {
    let mut lab = Lab::strangers();
    (0..MAX_PER_INSTANT).for_each(|_| lab.say_something());
}

#[test]
#[should_panic(expected = "se contestan sin fin")]
fn una_conversacion_sin_fin_se_corta() {
    let mut lab = Lab::strangers();
    for _ in 0..MAX_PER_TEST {
        lab.say_something();
        lab.run(ms(5));
    }
}

#[test]
#[should_panic(expected = "un equipo envía sin parar en el mismo instante")]
fn un_equipo_que_no_para_de_enviar_se_corta() {
    let mut world = Fake::default();
    (0..=MAX_PER_INSTANT).for_each(|_| world.send(None, at([192, 168, 1, 5], PC_PORT), &[1]));
}

#[test]
fn conecta_en_casa_aunque_el_pc_cambie_de_direccion() {
    let mut lab = Lab::new();
    // El PC recibe otra dirección. No hay nube que lo cuente.
    lab.devices[PC].hub.common.world.interfaces = wifi(9);
    lab.forget_events();
    lab.watch(PHONE);
    lab.run(ms(300));
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
    let path = lab.find(PHONE, |event| match event {
        Event::Connected { path, .. } => Some(*path),
        _ => None,
    });
    let path = path.unwrap();
    assert_eq!((path.kind, path.remote), (PathKind::Local, at([192, 168, 1, 9], PC_PORT)));
    let known = lab.find(PHONE, |event| match event {
        Event::PeerUpdated { peer, .. } => Some(peer.known_addrs.clone()),
        _ => None,
    });
    assert_eq!(known.unwrap()[0], path.remote, "la que funcionó pasa a ser la primera");
}

#[test]
fn el_pc_sabe_que_quiere_ver_antes_de_conectar() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.watch(PHONE);
    lab.run(ms(300));
    let events = &lab.devices[PC].events;
    let Some((_, Event::Connecting { peer, want, view, asked })) = events.first() else {
        panic!("lo primero debe ser la llamada");
    };
    assert_eq!((*peer, want.view_pc, *asked), (lab.id(PHONE), true, true));
    assert_eq!(view.as_ref().unwrap().stream, StreamKind::PcScreen);
}

/// Con dos celulares, el PC necesita saber si uno vuelve solo o si el usuario lo acaba de
/// abrir para mirar: en un caso no debe quitarle la imagen al otro, y en el otro sí.
#[test]
fn el_pc_distingue_a_quien_vuelve_solo_de_quien_acaba_de_entrar() {
    let asked = |lab: &mut Lab| {
        let calls = lab.devices[PC].events.drain(..).filter_map(|(_, event)| match event {
            Event::Connecting { asked, .. } => Some(asked),
            _ => None,
        });
        calls.collect::<Vec<_>>()
    };
    let mut lab = Lab::connected();
    lab.muted = [true; 3];
    lab.stream(5 * SECOND, nothing());
    lab.muted = [false; 3];
    lab.stream(SECOND, nothing());
    let calls = asked(&mut lab);
    assert!(!calls.is_empty() && !calls.contains(&true), "tras un corte vuelve solo: {calls:?}");
    lab.devices[PHONE].hub.common.world.interfaces = wifi(21);
    lab.command(PHONE, Command::NetworkChanged);
    lab.stream(SECOND, nothing());
    assert_eq!(asked(&mut lab), [false], "tras un cambio de red, también");
    lab.restart(PHONE);
    lab.watch(PHONE);
    lab.stream(SECOND, nothing());
    assert_eq!(asked(&mut lab), [true], "la app se acaba de abrir");
}

/// Pulsar dos veces el botón de conectar, o cambiar de idea mientras tanto.
#[test]
fn conectar_varias_veces_abre_una_sola_sesion() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.watch(PHONE);
    lab.watch(PHONE);
    let mut view = ViewRequest::new(StreamKind::PcScreen);
    view.max_fps = 120;
    let want = SessionWant { view_pc: true, view_phone: false };
    let (pc, phone) = (lab.id(PC), lab.id(PHONE));
    lab.command(PHONE, Command::Connect { peer: pc, want, view: Some(view.clone()) });
    lab.run(ms(300));
    // Ya abierta, solo cambia lo que se quiere ver.
    view.max_fps = 30;
    lab.command(PHONE, Command::Connect { peer: pc, want, view: Some(view.clone()) });
    lab.command(PHONE, Command::Connect { peer: pc, want: SessionWant::default(), view: None });
    lab.run(ms(300));
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
    assert_eq!(lab.story(PC), ["llama", "conecta"]);
    let fast = ViewRequest { max_fps: 120, ..view.clone() };
    let stop = CtlMsg::StopView { stream: StreamKind::PcScreen };
    assert_eq!(lab.ctl(PC), [CtlMsg::StartView(fast), CtlMsg::StartView(view), stop]);

    lab.command(PC, Command::Disconnect { peer: phone });
    lab.run(ms(300));
    assert_eq!(lab.story(PC), ["llama", "conecta", "termina"]);
    assert_eq!(lab.story(PHONE), ["llama", "conecta", "termina el otro"]);
}

#[test]
fn si_nadie_contesta_se_rinde_a_los_diez_segundos() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.muted[PC] = true;
    let since = lab.now;
    lab.watch(PHONE);
    lab.run(40 * SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "nadie contesta"]);
    let gave_up = lab.when(PHONE, since, |e| matches!(e, Event::Disconnected { .. })).unwrap();
    assert!((10 * SECOND..11 * SECOND).contains(&gave_up), "{gave_up:?}");
    // El PC sí oyó los saludos: tampoco puede quedarse esperando.
    assert_eq!(lab.story(PC), ["llama", "termina el otro"]);
}

/// Un corte total de dos segundos en mitad de la transmisión y con teclas pulsadas.
#[test]
fn lo_pulsado_durante_un_corte_no_se_ejecuta_despues() {
    let mut lab = Lab::connected();
    lab.stream(SECOND, 0..10);
    let held = InputEvent::Button { button: MouseButton::Left, down: true, pos: Point::default() };
    lab.command(PHONE, Command::Input { peer: lab.id(PC), events: vec![held.clone()] });
    lab.stream(ms(200), nothing());
    let before: Vec<_> = (0..10).map(key).chain([held]).collect();
    assert_eq!(lab.input(PC), before);

    let cut = lab.now;
    lab.muted = [true; 3];
    lab.stream(2 * SECOND, 100..);
    for who in [PC, PHONE] {
        let noticed = lab.when(who, cut, |e| matches!(e, Event::Interrupted { .. })).unwrap();
        assert!((ms(900)..ms(1_200)).contains(&noticed), "se notó a los {noticed:?}");
    }
    let back = lab.now;
    lab.muted = [false; 3];
    lab.stream(SECOND, nothing());
    for who in [PC, PHONE] {
        let time = lab.when(who, back, |e| matches!(e, Event::Connected { .. })).unwrap();
        assert!(time <= ms(500), "volvió a los {time:?}");
    }
    assert!(lab.frames(back) > 20, "la imagen no volvió");
    assert_eq!(lab.input(PC)[before.len()..], [InputEvent::ReleaseAll], "suelta todo y nada más");
    lab.stream(ms(200), 500..505);
    assert_eq!(lab.input(PC)[before.len() + 1..], (500..505).map(key).collect::<Vec<_>>());
    // El PC paró de capturar con el corte: hay que decirle qué se veía.
    assert_eq!(lab.story(PC), ["se corta", "llama", "conecta"]);
    assert_eq!(lab.story(PHONE), ["se corta", "conecta"]);
}

/// Pulsar y colgar enseguida: la entrada sale agrupada, y colgar no puede adelantarse a la
/// que espera su turno.
#[test]
fn lo_ultimo_que_se_pulsa_antes_de_colgar_tambien_llega() {
    for (from, to) in [(PHONE, PC), (PC, PHONE)] {
        let mut lab = Lab::connected();
        for code in 0..4 {
            lab.command(from, Command::Input { peer: lab.id(to), events: vec![key(code)] });
        }
        lab.command(from, Command::Disconnect { peer: lab.id(to) });
        lab.run(ms(100));
        assert_eq!(lab.input(to), (0..4).map(key).collect::<Vec<_>>());
        assert_eq!(lab.story(to), ["termina el otro"]);
    }
}

/// La red no pierde los paquetes: los guarda dos segundos y los suelta de golpe.
#[test]
fn lo_que_se_quedo_por_el_camino_tampoco_se_ejecuta() {
    let mut lab = Lab::connected();
    lab.stream(SECOND, 0..10);
    lab.stalled_until = Some(lab.now + 2 * SECOND);
    lab.stream(3 * SECOND, 100..130);
    lab.stream(SECOND, 500..510);
    let late: Vec<_> = lab.input(PC).split_off(10);
    let allowed: Vec<_> = [InputEvent::ReleaseAll].into_iter().chain((500..510).map(key)).collect();
    assert_eq!(late, allowed);
}

/// La tecla llega al hilo de red cuando un cuadro grande ya está saliendo.
#[test]
fn una_tecla_adelanta_a_lo_que_queda_de_un_cuadro_grande() {
    let mut lab = Lab::connected();
    lab.stream(SECOND, nothing());
    lab.forget_events();
    let (peer, stream) = (lab.id(PHONE), StreamKind::PcScreen);
    let packet = VideoPacket {
        frame_id: 5_000,
        codec: Codec::H264,
        keyframe: true,
        recovery: false,
        capture_us: crate::clock::mono_us(),
        encoded_us: 0,
        data: vec![7; 50_000],
    };
    lab.command(PC, Command::Video { peer, stream, packet });
    lab.command(PC, Command::Input { peer, events: vec![key(1)] });
    lab.run(ms(200));
    let arrivals = lab.devices[PHONE].events.iter().filter_map(|(_, event)| match event {
        Event::Input { .. } => Some("tecla"),
        Event::Video { .. } => Some("cuadro"),
        _ => None,
    });
    assert_eq!(arrivals.collect::<Vec<_>>(), ["tecla", "cuadro"]);
}

/// Con una subida lenta, lo que cabe en la cola tarda: quien cancela uno pequeño no quiere que llegue igual.
#[test]
fn cancelar_un_archivo_quita_de_la_cola_lo_que_faltaba_por_salir() {
    let mut lab = Lab::connected();
    let peer = lab.id(PC);
    let chunk = |id, offset| BulkMsg::Chunk { id, offset, data: vec![7; 64 * 1024] };
    // Los dos a la vez y en el mismo instante: aún no ha salido nada.
    let mut queue: Vec<_> = (0..20).flat_map(|n| [1, 2].map(|id| chunk(id, n * 64 * 1024))).collect();
    queue.extend([BulkMsg::Done { id: 1 }, BulkMsg::Done { id: 2 }]);
    // Aunque ya no quepa nada más, eso tiene que salir.
    queue.extend((0..2_000).map(|_| BulkMsg::Progress { id: 9, received: 1 }));
    queue.push(BulkMsg::Cancel { id: 1 });
    lab.act(PHONE, |hub, now| {
        queue.into_iter().for_each(|msg| hub.command(Command::Bulk { peer, msg }, now));
    });
    lab.run(5 * SECOND);
    let (mut bytes, mut ends) = ([0; 3], Vec::new());
    for (_, event) in &lab.devices[PC].events {
        match event {
            Event::Bulk { msg: BulkMsg::Chunk { id, data, .. }, .. } => bytes[*id as usize] += data.len(),
            Event::Bulk { msg: BulkMsg::Progress { .. }, .. } | Event::Stats { .. } => {}
            Event::Bulk { msg, .. } => ends.push(msg.clone()),
            _ => {}
        }
    }
    assert_eq!(bytes, [0, 0, 20 * 64 * 1024], "el otro llega entero");
    assert_eq!(ends, [BulkMsg::Done { id: 2 }, BulkMsg::Cancel { id: 1 }]);
}

#[test]
fn lo_que_se_pide_ver_durante_un_corte_se_cuenta_al_volver() {
    let mut lab = Lab::connected();
    lab.stream(ms(200), nothing());
    lab.muted = [true; 3];
    lab.stream(ms(1_500), nothing());
    let view = ViewRequest { max_fps: 30, ..ViewRequest::new(StreamKind::PcScreen) };
    let want = SessionWant { view_pc: true, view_phone: false };
    lab.command(PHONE, Command::Connect { peer: lab.id(PC), want, view: Some(view.clone()) });
    // Lo que no es una orden espera; lo demás, no.
    let text = String::from("copiado");
    for msg in [CtlMsg::Clipboard { text: text.clone() }, CtlMsg::SecureAttention] {
        lab.command(PHONE, Command::Ctl { peer: lab.id(PC), msg });
    }
    lab.muted = [false; 3];
    lab.run(SECOND);
    assert_eq!(lab.story(PHONE), ["se corta", "conecta"]);
    assert_eq!(lab.ctl(PC), [CtlMsg::Clipboard { text }, CtlMsg::StartView(view)]);
}

/// Lo que sale del celular no llega, pero él sigue viendo la pantalla.
#[test]
fn un_corte_en_un_solo_sentido_tambien_se_nota() {
    let mut lab = Lab::connected();
    // Sin video: el silencio tardaría tres segundos en delatarlo.
    lab.press(1);
    lab.run(ms(100));
    let cut = lab.now;
    lab.muted[PHONE] = true;
    lab.press(2);
    lab.run(2 * SECOND);
    lab.press(3);
    let noticed = lab.when(PHONE, cut, |e| matches!(e, Event::Interrupted { .. }));
    assert!(noticed.is_some_and(|time| time <= ms(1_600)), "{noticed:?}");
    lab.muted[PHONE] = false;
    lab.run(2 * SECOND);
    assert_eq!(lab.story(PHONE), ["se corta", "conecta"]);
    lab.press(4);
    lab.run(ms(100));
    assert_eq!(lab.input(PC), [key(1), InputEvent::ReleaseAll, key(4)]);
}

#[test]
fn a_los_treinta_segundos_sin_red_se_da_por_perdida() {
    let mut lab = Lab::connected();
    let cut = lab.now;
    lab.muted = [true; 3];
    lab.run(29 * SECOND);
    assert_eq!((lab.story(PC), lab.story(PHONE)), (vec!["se corta"], vec!["se corta"]));
    lab.run(10 * SECOND);
    for who in [PC, PHONE] {
        assert_eq!(lab.story(who), ["se corta", "se pierde"]);
        let lost = lab.when(who, cut, |e| matches!(e, Event::Disconnected { .. })).unwrap();
        assert!((32 * SECOND..35 * SECOND).contains(&lost), "{lost:?}");
        assert!(!lab.devices[who].hub.is_busy());
    }
    // Y se puede volver a empezar.
    lab.muted = [false; 3];
    lab.forget_events();
    lab.connect();
}

/// El celular cambia de red en mitad de la sesión: no hay que esperar al silencio.
#[test]
fn al_salir_de_casa_sigue_por_la_red_movil() {
    for told in [true, false] {
        let mut lab = Lab::new();
        lab.open_port();
        lab.connect();
        lab.press(1_000);
        lab.stream(SECOND, nothing());
        lab.devices[PC].events.clear();
        let moved = lab.now;
        lab.leave_home();
        if told {
            lab.command(PHONE, Command::NetworkChanged);
        }
        lab.stream(3 * SECOND, 0..100);
        let direct = |e: &Event| matches!(e, Event::Connected { path, .. } if path.kind == PathKind::Direct);
        let time = lab.when(PHONE, moved, direct).expect("no volvió a conectar");
        println!("con aviso {told}: {time:?}");
        if told {
            assert!(time <= ms(300), "{time:?}");
            assert_eq!(lab.story(PHONE), ["conecta"], "sin que se note el corte");
            assert_eq!(
                lab.input(PC),
                (0..100).map(key).collect::<Vec<_>>(),
                "ni una tecla de más o de menos"
            );
        } else {
            assert!(time <= ms(1_500), "{time:?}");
        }
        assert!(lab.frames(moved + time + ms(200)) > 20, "la imagen no volvió");
    }
}

/// Encender los datos móviles con la Wi-Fi puesta no cambia por dónde se va.
#[test]
fn una_direccion_secundaria_no_rehace_la_sesion() {
    let mut lab = Lab::connected();
    let both = [wifi(20), mobile()].concat();
    for interfaces in [both, wifi(20)] {
        lab.devices[PHONE].hub.common.world.interfaces = interfaces;
        lab.command(PHONE, Command::NetworkChanged);
        lab.run(2 * SECOND);
    }
    assert!(lab.story(PHONE).is_empty() && lab.story(PC).is_empty(), "{:?}", lab.story(PC));
    // Si además la conexión calla, conviene llamar ya: puede ser otra red igual.
    lab.muted = [true; 3];
    lab.run(ms(700));
    let sent = lab.devices[PHONE].ups.len();
    lab.command(PHONE, Command::NetworkChanged);
    lab.muted = [false; 3];
    lab.run(ms(200));
    assert_eq!((sent, lab.story(PHONE)), (0, vec!["conecta"]));
    lab.forget_events();
    // Que falte la que se usa, sí.
    lab.devices[PHONE].hub.common.world.interfaces = wifi(21);
    lab.command(PHONE, Command::NetworkChanged);
    lab.run(SECOND);
    assert_eq!(lab.story(PHONE), ["conecta"]);
}

/// Fuera de casa la primera vez no hay más que la nube; después basta la dirección que
/// se aprendió.
#[test]
fn fuera_de_casa_conecta_por_la_nube_y_luego_directo() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    let allow = |up: &CloudUp| matches!(up, CloudUp::Allow { id, .. } if *id == lab.id(PHONE));
    assert!(lab.devices[PC].ups.iter().any(allow), "el PC debe admitir al celular en su grupo");
    lab.open_port();
    lab.leave_home();
    lab.forget_events();
    lab.watch(PHONE);
    lab.run(SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
    let known = lab.find(PHONE, |event| match event {
        Event::PeerUpdated { peer, .. } => Some(peer.known_addrs.clone()),
        _ => None,
    });
    assert!(known.unwrap().contains(&at_text(HOME, PC_PORT)));
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(ms(200));

    lab.cloud_works = false;
    lab.forget_events();
    lab.watch(PHONE);
    lab.run(ms(400));
    assert_eq!(lab.story(PHONE), ["llama", "conecta"], "sin nube, por el puerto abierto");
    let known = &lab.devices[PC].hub.records()[0].known_addrs;
    assert_eq!(known[..], [at([192, 168, 1, 20], PHONE_PORT)], "la de la red móvil no sirve para nada");
}

/// El usuario abrió el puerto a mano, así que el PC no lo sabe, y nada de fuera se lo dice.
#[test]
fn un_puerto_abierto_a_mano_tambien_sirve() {
    let mut lab = Lab::strangers();
    lab.stun_works = false;
    lab.nat.push((at([192, 168, 1, 5], PC_PORT), at_text(HOME, 61_000)));
    lab.nat.push((at([192, 168, 1, 5], PC_PORT), at_text(HOME, 5_555)));
    lab.open_ports.push(at_text(HOME, 5_555));
    lab.strict = Some(BTreeSet::new());
    lab.pair(PHONE);
    lab.leave_home();
    lab.restart_with(PHONE, |peer| peer.known_addrs = vec![at_text(HOME, 5_555)]);
    lab.forget_events();
    lab.watch(PHONE);
    lab.run(SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
    lab.press(1);
    lab.run(ms(200));
    assert_eq!(lab.input(PC), [key(1)]);
}

/// El celular llama sin red y la consigue mientras tanto, sin que el sistema avise.
#[test]
fn la_red_que_aparece_a_mitad_de_la_llamada_se_aprovecha() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.devices[PHONE].hub.common.world.interfaces = Vec::new();
    lab.watch(PHONE);
    lab.run(2 * SECOND);
    assert_eq!(lab.story(PHONE), ["llama"]);
    let since = lab.now;
    lab.devices[PHONE].hub.common.world.interfaces = wifi(20);
    lab.run(2 * SECOND);
    let time = lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. }));
    assert!(time.is_some_and(|time| time <= ms(1_300)), "{time:?}");
}

/// La red ya funciona, pero la próxima repetición del saludo está lejos.
#[test]
fn un_aviso_del_sistema_adelanta_el_saludo() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.muted = [true; 3];
    lab.watch(PHONE);
    lab.run(ms(800));
    lab.muted = [false; 3];
    let since = lab.now;
    lab.command(PHONE, Command::NetworkChanged);
    lab.run(SECOND);
    let time = lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. }));
    assert!(time.is_some_and(|time| time <= ms(200)), "{time:?}");
}

/// El servicio del PC se reinicia y tarda más de lo que dura un intento.
#[test]
fn si_el_pc_se_reinicia_el_celular_vuelve_solo() {
    let mut lab = Lab::connected();
    lab.muted[PC] = true;
    lab.run(16 * SECOND);
    lab.restart(PC);
    lab.muted[PC] = false;
    let since = lab.now;
    lab.run(3 * SECOND);
    let time = lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. }));
    assert!(time.is_some_and(|time| time <= ms(1_300)), "{time:?}");
    assert_eq!(lab.story(PHONE), ["se corta", "conecta"]);
    assert_eq!(lab.story(PC), ["llama", "conecta"]);
}

/// Durante el corte solo funciona la nube: el relevo se acuerda por ella, pero cada
/// sesión nueva se cansa de probar direcciones a los dos segundos.
#[test]
fn tras_un_corte_largo_con_nube_vuelve_enseguida() {
    for seconds in [4, 5, 7, 9, 14, 21, 27] {
        let mut lab = Lab::strangers();
        lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
        lab.pair(PHONE);
        lab.run(SECOND);
        lab.forget_events();
        lab.connect();
        lab.muted = [true; 3];
        lab.run(seconds * SECOND);
        lab.muted = [false; 3];
        let back = lab.now;
        lab.run(3 * SECOND);
        for who in [PC, PHONE] {
            let time = lab.when(who, back, |e| matches!(e, Event::Connected { .. }));
            assert!(time.is_some_and(|time| time <= ms(700)), "corte de {seconds} s: {time:?}");
            assert!(!lab.story(who).iter().any(|word| word.contains("termina") || *word == "rechazado"));
        }
    }
}

/// Una red que solo deja pasar la nube: se avisa a tiempo, no se insiste sin fin.
#[test]
fn si_solo_pasa_la_nube_tambien_se_rinde() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    lab.forget_events();
    lab.muted = [true; 3];
    let since = lab.now;
    lab.watch(PHONE);
    lab.run(30 * SECOND);
    let gave_up = lab.when(PHONE, since, |e| matches!(e, Event::Disconnected { .. })).unwrap();
    assert!((10 * SECOND..13 * SECOND).contains(&gave_up), "{gave_up:?}");
    assert_eq!(lab.story(PHONE), ["llama", "nadie contesta"]);
    assert_eq!(lab.story(PC).last(), Some(&"termina el otro"));
    assert_eq!(lab.story(PC).iter().filter(|word| **word != "llama").count(), 1, "{:?}", lab.story(PC));
}

/// El celular ya pasó a la sesión nueva, y al PC le llega algo rezagado de la anterior.
/// Darla por viva sería rechazar la que el celular está usando.
#[test]
fn un_paquete_rezagado_no_resucita_a_la_relevada() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    lab.forget_events();
    lab.connect();
    let to_pc = |parcel: &(usize, Parcel)| match parcel {
        (PC, Parcel::Datagram { from, to, data }) if data[0] < 4 => Some((*from, *to, data.clone())),
        _ => None,
    };
    let (from, to, data) = lab.run_until(ms(1), |lab| lab.flying.values().find_map(to_pc));
    // La nube sigue: el relevo se acuerda por ella durante el corte.
    lab.muted = [true; 3];
    lab.run(5 * SECOND);
    let before = lab.story(PC);
    assert!(before.contains(&"llama") && before.contains(&"se corta"), "{before:?}");
    lab.muted = [false; 3];
    let is_back = |lab: &Lab| (lab.story(PHONE) == ["se corta", "conecta"]).then_some(());
    lab.run_until(Duration::from_micros(200), is_back);
    lab.flying.clear();
    lab.fly(PC, ms(1), Parcel::Datagram { from, to, data });
    lab.run(3 * SECOND);
    assert_eq!(lab.story(PHONE), ["se corta", "conecta"]);
    assert_eq!(lab.story(PC)[before.len()..], ["conecta"]);
}

/// Al volver la red, la sesión de antes y la que la releva despiertan a la vez. Gane la
/// que gane, para el usuario solo hay una vuelta.
#[test]
fn volver_nunca_termina_en_despedida() {
    // Con nube, el relevo se acuerda por ella durante el corte.
    for (cut, cloud) in (1_050..2_200).step_by(70).flat_map(|cut| [(cut, false), (cut, true)]) {
        let mut lab = Lab::strangers();
        lab.command(PC, Command::SetCloudUrl(cloud.then(|| URL.into())));
        lab.pair(PHONE);
        lab.run(SECOND);
        lab.forget_events();
        lab.connect();
        lab.stream(ms(300), nothing());
        lab.muted = [true; 3];
        lab.stream(ms(cut), nothing());
        lab.muted = [false; 3];
        lab.stream(3 * SECOND, nothing());
        for who in [PC, PHONE] {
            let story = lab.story(who);
            assert_eq!(story.last(), Some(&"conecta"), "corte de {cut} ms: {story:?}");
            assert!(
                story.iter().all(|word| ["se corta", "llama", "conecta"].contains(word)),
                "{cut}: {story:?}"
            );
        }
        lab.press(1);
        lab.run(ms(100));
        assert_eq!(lab.input(PC).last(), Some(&key(1)), "corte de {cut} ms");
    }
}

/// Sin UPnP, y con routers que solo dejan entrar a quien antes se le escribió.
#[test]
fn sin_puerto_abierto_se_abre_paso_entre_los_dos_routers() {
    let mut lab = Lab::strangers();
    lab.nat.push((at([192, 168, 1, 5], PC_PORT), at_text(HOME, 61_000)));
    lab.strict = Some(BTreeSet::new());
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    lab.leave_home();
    lab.forget_events();
    let since = lab.now;
    lab.watch(PHONE);
    lab.run(2 * SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
    let time = lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. })).unwrap();
    println!("a través de dos routers: {time:?}");
    assert!(time <= SECOND, "{time:?}");
}

/// El celular estuvo suspendido: su reloj no se movió, así que la sesión le parece viva.
#[test]
fn al_despertar_no_se_fia_de_la_sesion_que_tenia() {
    let mut lab = Lab::connected();
    // El PC ya la dio por perdida, y el aviso no llegó.
    lab.command(PC, Command::Disconnect { peer: lab.id(PHONE) });
    lab.flying.clear();
    lab.forget_events();
    let since = lab.now;
    lab.act(PHONE, |hub, now| hub.network_changed(true, now));
    lab.run(ms(500));
    let time = lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. }));
    assert!(time.is_some_and(|time| time <= ms(300)), "{time:?}");
    assert_eq!(lab.story(PHONE), ["conecta"]);
}

/// Al PC le dan otra dirección: lo que había abierto en el router ya no lleva a él.
#[test]
fn al_cambiar_de_direccion_el_pc_vuelve_a_pedir_el_puerto() {
    let mut lab = Lab::strangers();
    let upnp = EndpointConfig { upnp: true, ..config(DeviceKind::Pc, "PC") };
    let pc = lab.add(upnp, PC_PORT, wifi(6));
    assert_eq!(lab.devices[pc].hub.common.world.mapping.take(), Some(true));
    lab.act(pc, |hub, now| hub.port_mapped(Ok(at_text(HOME, PC_PORT)), now));
    // Sin aviso del sistema: se nota al preguntar por la dirección pública.
    lab.devices[pc].hub.common.world.interfaces = wifi(7);
    lab.run(30 * SECOND);
    assert_eq!(lab.devices[pc].hub.common.world.mapping.take(), Some(true));
    assert_eq!(lab.devices[pc].hub.common.mapped, None);
    lab.command(pc, Command::SetLanOnly(true));
    assert_eq!(lab.devices[pc].hub.common.world.mapping.take(), Some(false));
}

/// Se descubre la dirección pública con la sesión ya abierta en casa.
#[test]
fn el_celular_apunta_el_puerto_abierto_en_cuanto_se_abre() {
    let mut lab = Lab::connected();
    lab.open_port();
    lab.run(ms(100));
    let known = lab.find(PHONE, |event| match event {
        Event::PeerUpdated { peer, .. } => Some(peer.known_addrs.clone()),
        _ => None,
    });
    let expected = [at([192, 168, 1, 5], PC_PORT), at_text(HOME, PC_PORT)];
    assert_eq!(known.unwrap(), expected, "sin quitarle el primer puesto a la que funciona");
    assert!(lab
        .find(PC, |e| matches!(e, Event::PortMapping { external: Some(_), .. }).then_some(()))
        .is_some());
}

/// Tres días de diferencia. Conectar, sí; apagar el PC con una orden que pudo grabar
/// cualquiera, no.
#[test]
fn la_hora_mal_puesta_no_impide_conectar() {
    for days in [3i64, -3] {
        let mut lab = Lab::strangers();
        lab.devices[PHONE].skew_ms = days * 24 * HOUR_MS as i64;
        lab.pair(PHONE);
        lab.forget_events();
        lab.connect();
        lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
        lab.run(ms(200));
        // Y si el celular corrige su reloj, también.
        lab.devices[PHONE].skew_ms = 0;
        lab.forget_events();
        lab.connect();
    }
}

/// Al salir de casa, el celular toma la hora de la red móvil. Sus saludos son entonces de antes que el de la conexión que
/// tenía, como los que repetiría un intruso, y no por eso se queda sin ver el PC.
#[test]
fn corregir_la_hora_al_cambiar_de_red_no_corta_la_sesion() {
    for wrong_ms in [5_000, 20_000, HOUR_MS as i64] {
        let mut lab = Lab::strangers();
        lab.devices[PHONE].skew_ms = wrong_ms;
        lab.pair(PHONE);
        lab.open_port();
        lab.connect();
        lab.press(1_000);
        lab.stream(SECOND, nothing());
        lab.forget_events();
        lab.devices[PHONE].skew_ms = 0;
        lab.leave_home();
        lab.command(PHONE, Command::NetworkChanged);
        lab.stream(2 * SECOND, nothing());
        let since = lab.now;
        lab.stream(5 * SECOND, 0..100);
        assert!(lab.frames(since) >= 240, "{wrong_ms}: {} cuadros", lab.frames(since));
        assert_eq!(lab.input(PC).len(), 100, "{wrong_ms}");
        let story = lab.story(PHONE);
        assert!(story.iter().all(|seen| *seen == "conecta"), "{wrong_ms}: {story:?}");
    }
}

#[test]
fn sin_conexiones_el_hilo_no_tiene_que_despertar() {
    let mut lab = Lab::connected();
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(5 * SECOND);
    assert_eq!(lab.devices[PHONE].wake, None);
    // El PC mantiene viva su dirección pública.
    let next = lab.devices[PC].wake.unwrap() - lab.now;
    assert!(next >= 15 * SECOND, "el PC despierta en {next:?}");
    lab.command(PC, Command::CancelPairing);
    lab.command(PC, Command::SetLanOnly(true));
    lab.run(ms(10));
    assert_eq!(lab.devices[PC].wake, None);
}

#[test]
fn una_llamada_se_atiende_una_vez_aunque_se_repita() {
    let mut lab = Lab::new();
    lab.forget_events();
    // La confirmación se pierde: el PC repite la llamada por todas las vías.
    lab.muted[PHONE] = true;
    let want = SessionWant { view_pc: false, view_phone: true };
    lab.command(PC, Command::Call { peer: lab.id(PHONE), want });
    lab.run(2 * SECOND);
    let calls = |lab: &Lab| {
        let is_call = |e: &Event| matches!(e, Event::Signal { body: SignalBody::Call { .. }, .. });
        lab.devices[PHONE].events.iter().filter(|(_, e)| is_call(e)).count()
    };
    assert_eq!(calls(&lab), 1);
    lab.muted[PHONE] = false;
    lab.run(SECOND);
    let sent = lab.devices[PC].sent;
    lab.run(2 * SECOND);
    assert_eq!(lab.devices[PC].sent, sent, "confirmada, deja de llamar");
    lab.command(PHONE, Command::Connect { peer: lab.id(PC), want, view: None });
    lab.run(ms(300));
    assert_eq!(lab.story(PC), ["llama", "conecta"]);
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(20 * SECOND);
    assert_eq!(lab.story(PC), ["llama", "conecta", "termina el otro"]);
    assert_eq!(calls(&lab), 1);
}

#[test]
fn una_llamada_sin_respuesta_termina() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.muted = [true; 3];
    let want = SessionWant { view_pc: false, view_phone: true };
    lab.command(PC, Command::Call { peer: lab.id(PHONE), want });
    lab.run(20 * SECOND);
    assert_eq!(lab.story(PC), ["nadie contesta"]);
}

#[test]
fn una_orden_de_energia_se_cumple_una_vez_y_su_respuesta_no_se_pierde() {
    power_order(SignalBody::Power { action: PowerAction::Suspend, force: false }, PowerResult::Scheduled);
}

#[test]
fn cancelar_el_apagado_tampoco_necesita_sesion() {
    power_order(SignalBody::CancelPower, PowerResult::Cancelled);
}

fn power_order(order: SignalBody, result: PowerResult) {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.command(PHONE, Command::Signal { peer: lab.id(PC), body: order.clone() });
    lab.run(ms(20));
    let orders = |lab: &Lab| -> Vec<u64> {
        let events = lab.devices[PC].events.iter().filter_map(|(_, e)| match e {
            Event::Signal { msg_id, body, .. } if *body == order => Some(*msg_id),
            _ => None,
        });
        events.collect()
    };
    let received = orders(&lab);
    assert_eq!(received.len(), 1);
    lab.muted[PC] = true;
    let body = SignalBody::PowerAck { request: received[0], result };
    lab.command(PC, Command::Signal { peer: lab.id(PHONE), body: body.clone() });
    lab.run(ms(20));
    lab.muted[PC] = false;
    lab.run(3 * SECOND);
    assert_eq!(orders(&lab).len(), 1);
    let acks = lab.devices[PHONE]
        .events
        .iter()
        .filter(|(_, e)| matches!(e, Event::Signal { body: b, .. } if *b == body));
    assert_eq!(acks.count(), 1, "la respuesta se repite con la orden, pero solo se cuenta una vez");
}

/// Nada puede apagar el PC si nadie lo pidió, o si se lo pidieron a otro. La Wi-Fi la oye cualquiera.
#[test]
fn una_orden_grabada_o_ajena_no_apaga_nada() {
    let off = SignalBody::Power { action: PowerAction::Shutdown, force: false };
    let orders = |lab: &Lab, pc: usize| {
        let is_order = |e: &Event| matches!(e, Event::Signal { body: SignalBody::Power { .. }, .. });
        lab.devices[pc].events.iter().filter(|(_, e)| is_order(e)).count()
    };
    let mut lab = Lab::new();
    let office = lab.add(config(DeviceKind::Pc, "PC del estudio"), PC_PORT, wifi(6));
    lab.pair_with(office, PHONE);
    lab.forget_events();
    lab.command(PHONE, Command::Signal { peer: lab.id(office), body: off.clone() });
    // Va a toda la red: a este también le llega.
    assert!(!on_the_air(&lab, PC).is_empty());
    lab.run(6 * SECOND);
    assert_eq!((orders(&lab, PC), orders(&lab, office)), (0, 1));

    lab.command(PHONE, Command::Signal { peer: lab.id(PC), body: off });
    let recorded = on_the_air(&lab, PC);
    lab.run(6 * SECOND);
    recorded.iter().for_each(|envelope| lab.hear(PC, envelope));
    assert_eq!(orders(&lab, PC), 1);
    // Al volver a encenderse no recuerda haberla atendido.
    lab.switch_off(PC);
    lab.run(40 * SECOND);
    lab.switch_on(PC);
    recorded.iter().for_each(|envelope| lab.hear(PC, envelope));
    // Y el celular que se olvida pudo guardar la suya.
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    recorded.iter().for_each(|envelope| lab.hear(PC, envelope));
    assert_eq!(orders(&lab, PC), 0);
}

/// La despedida va a toda la Wi-Fi, y a quien no estaba en casa no le llega. Repetida otro día no puede cortarle la
/// conexión ni hacerle creer que el otro equipo se apagó.
#[test]
fn una_despedida_grabada_no_corta_nada() {
    let bye = || Command::Farewell { reason: FarewellReason::Shutdown, wait: Duration::ZERO };
    for (who, other) in [(PHONE, PC), (PC, PHONE)] {
        let mut lab = Lab::new();
        lab.command(other, bye());
        let recorded = on_the_air(&lab, who);
        assert!(!recorded.is_empty());
        lab.flying.clear();
        lab.run(60 * SECOND);
        // El que la oirá se reinicia: tampoco recuerda nada de antes.
        lab.restart(who);
        lab.forget_events();
        lab.connect();
        recorded.iter().for_each(|envelope| lab.hear(who, envelope));
        lab.run(SECOND);
        let believed = |lab: &Lab| {
            let is_bye = |e: &Event| matches!(e, Event::Signal { body: SignalBody::Farewell { .. }, .. });
            lab.devices[who].events.iter().any(|(_, event)| is_bye(event))
        };
        assert!(!believed(&lab) && lab.story(who).is_empty(), "equipo {who}: {:?}", lab.story(who));
        lab.command(other, bye());
        lab.run(SECOND);
        assert!(believed(&lab), "la de ahora, sí");
        assert_eq!(lab.story(who), ["termina el otro"]);
    }
}

/// Lo mismo con un saludo. El PC se reinició, así que no recuerda haberlo atendido, y mientras lo atiende todo lo
/// que tenga que decirle al celular se queda esperando.
#[test]
fn un_saludo_grabado_no_estorba_a_la_conexion_de_ahora() {
    let mut lab = Lab::new();
    lab.watch(PHONE);
    let recorded = on_the_air(&lab, PC);
    lab.run(ms(300));
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(60 * SECOND);
    lab.restart(PC);
    lab.run(SECOND);
    lab.forget_events();
    lab.connect();
    recorded.iter().for_each(|envelope| lab.hear(PC, envelope));
    lab.command(PC, Command::Ctl { peer: lab.id(PHONE), msg: CtlMsg::Clipboard { text: "hola".into() } });
    lab.run(ms(100));
    let copied = |e: &Event| matches!(e, Event::Ctl { msg: CtlMsg::Clipboard { .. }, .. }).then_some(());
    assert!(lab.find(PHONE, copied).is_some(), "lo que dice el PC no llega");
    lab.run(15 * SECOND);
    assert!(lab.story(PC).is_empty() && lab.story(PHONE).is_empty(), "{:?}", lab.story(PC));
}

/// Ni echan al que está conectando: quien guarde unos cuantos, como el punto de encuentro, dejaría fuera a un celular
/// cuando quisiera, también en casa.
#[test]
fn unos_saludos_grabados_no_dejan_fuera_al_celular() {
    let mut lab = Lab::new();
    let mut recorded = Vec::new();
    for _ in 0..12 {
        lab.watch(PHONE);
        recorded.extend(on_the_air(&lab, PC).into_iter().next());
        lab.run(ms(300));
        lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
        lab.run(20 * SECOND);
    }
    assert_eq!(recorded.len(), 12);
    lab.restart(PC);
    lab.run(SECOND);
    lab.forget_events();
    lab.watch(PHONE);
    for envelope in &recorded {
        lab.run(ms(5));
        lab.hear(PC, envelope);
    }
    lab.run(SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
}

/// Los datagramas que van de camino a un equipo.
fn on_the_air(lab: &Lab, who: usize) -> Vec<Vec<u8>> {
    let datagrams = lab.flying.values().filter_map(|(to, parcel)| match parcel {
        Parcel::Datagram { data, .. } if *to == who => Some(data.clone()),
        _ => None,
    });
    datagrams.collect()
}

/// El usuario se arrepiente enseguida, con mala red: lo primero que llega puede ser lo último que
/// pidió, y un apagado que creía cancelado le haría perder lo que tuviera abierto.
#[test]
fn una_orden_rezagada_no_deshace_la_siguiente() {
    let off = SignalBody::Power { action: PowerAction::Shutdown, force: false };
    for (first, second) in [(off.clone(), SignalBody::CancelPower), (SignalBody::CancelPower, off)] {
        // La primera todavía se estaba repitiendo, o una copia se quedó por el camino.
        for still_repeating in [true, false] {
            let mut lab = Lab::new();
            lab.forget_events();
            let pc = lab.id(PC);
            lab.command(PHONE, Command::Signal { peer: pc, body: first.clone() });
            let late = std::mem::take(&mut lab.flying);
            lab.muted[PHONE] = still_repeating;
            lab.run(ms(50));
            lab.command(PHONE, Command::Signal { peer: pc, body: second.clone() });
            lab.muted[PHONE] = false;
            lab.run(ms(50));
            for (to, parcel) in late.into_values().filter(|_| !still_repeating) {
                lab.fly(to, ms(1), parcel);
            }
            lab.run(6 * SECOND);
            let orders = lab.devices[PC].events.iter().filter_map(|(_, event)| match event {
                Event::Signal { body, .. } => Some(body.clone()),
                _ => None,
            });
            let orders: Vec<_> = orders.collect();
            assert_eq!(orders, std::slice::from_ref(&second), "repitiéndose: {still_repeating}");
        }
    }
}

#[test]
fn preguntar_si_esta_responde_con_su_estado_o_dice_que_no() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    let state = HostState {
        kind: DeviceKind::Pc,
        name: "PC de la sala".into(),
        app_version: "0.1.0".into(),
        user_session: true,
        locked: true,
        busy: false,
        macs: vec![[1, 2, 3, 4, 5, 6]],
        wake_ready: true,
        remote_ready: true,
        codecs: vec![Codec::Hevc],
    };
    lab.command(PC, Command::SetHostState(state.clone()));
    lab.pair(PHONE);
    lab.run(SECOND);
    let ask = |lab: &mut Lab, expected: (Reachability, Option<HostState>), limit: Duration| {
        lab.forget_events();
        let since = lab.now;
        lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
        lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
        lab.run(5 * SECOND);
        let answers: Vec<_> = lab.devices[PHONE]
            .events
            .iter()
            .filter_map(|(at, e)| match e {
                Event::Presence { reachable, state, .. } => Some((*at - since, (*reachable, state.clone()))),
                _ => None,
            })
            .collect();
        assert_eq!(answers.len(), 1, "una sola respuesta");
        assert_eq!(answers[0].1, expected);
        assert!(answers[0].0 <= limit, "tardó {:?}", answers[0].0);
    };
    ask(&mut lab, (Reachability::Local, Some(state.clone())), ms(10));
    lab.leave_home();
    ask(&mut lab, (Reachability::Cloud, Some(state)), ms(100));
    lab.cloud_works = false;
    ask(&mut lab, (Reachability::None, None), ms(2_600));
}

#[test]
fn olvidar_a_un_equipo_lo_deja_fuera() {
    let mut lab = Lab::connected();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.run(SECOND);
    lab.devices[PC].ups.clear();
    let id = lab.id(PHONE);
    lab.command(PC, Command::Forget { peer: id });
    lab.run(ms(100));
    // Antes de expulsarlo de la nube, se lo dice por ella.
    let revoked = lab.devices[PC]
        .ups
        .iter()
        .position(|up| matches!(up, CloudUp::Revoke { id: gone, .. } if *gone == id));
    assert!(revoked.is_some_and(|at| at > 0), "{revoked:?}");
    assert_eq!(lab.story(PC), ["olvidado"]);
    assert_eq!(lab.story(PHONE), ["olvidado"]);
    assert!(lab.find(PHONE, |e| matches!(e, Event::PeerGone { .. }).then_some(())).is_some());

    // Uno que no se enteró, o que hace como que no.
    let mut lab = Lab::connected();
    lab.muted[PC] = true;
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(5 * SECOND);
    lab.muted[PC] = false;
    let sent = lab.devices[PC].sent;
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.watch(PHONE);
    lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
    lab.run(15 * SECOND);
    assert_eq!(lab.devices[PC].sent, sent, "ni siquiera se entera de que el PC existe");
    assert_eq!(lab.story(PHONE).last(), Some(&"nadie contesta"));
}

/// La app se cierra de golpe y se vuelve a abrir mientras el PC cree que sigue ahí.
#[test]
fn una_app_reabierta_releva_a_la_sesion_que_dejo() {
    let mut lab = Lab::connected();
    lab.stream(ms(500), 0..5);
    lab.restart(PHONE);
    lab.devices[PC].events.clear();
    let since = lab.now;
    lab.watch(PHONE);
    // El PC cuenta qué transmite mientras aún conecta: tiene que llegarle a la nueva.
    lab.run(ms(10));
    assert_eq!(lab.story(PC), ["llama"]);
    let info = CtlMsg::StreamInfo(StreamInfo {
        stream: StreamKind::PcScreen,
        codec: Codec::H264,
        width: 1920,
        height: 1080,
        fps: 60,
        source_width: 1920,
        source_height: 1080,
        monitor: 0,
    });
    lab.command(PC, Command::Ctl { peer: lab.id(PHONE), msg: info.clone() });
    lab.stream(ms(500), nothing());
    assert_eq!(lab.story(PC), ["llama", "conecta"]);
    assert!(lab.when(PC, since, |e| matches!(e, Event::Connected { .. })).unwrap() <= ms(300));
    assert_eq!(lab.ctl(PHONE), [info]);
    assert!(lab.frames(since) > 10);
    lab.press(70);
    lab.run(ms(100));
    assert_eq!(lab.input(PC), [InputEvent::ReleaseAll, key(70)]);
}

/// La app muere en mitad de un arrastre y vuelve antes de que el PC note el silencio. El PC
/// no tiene cómo saber que nadie va a soltar ese botón.
#[test]
fn una_app_que_murio_con_algo_pulsado_lo_suelta_al_volver() {
    let mut lab = Lab::connected();
    let held = InputEvent::Button { button: MouseButton::Left, down: true, pos: Point::default() };
    lab.command(PHONE, Command::Input { peer: lab.id(PC), events: vec![held.clone()] });
    lab.stream(ms(200), nothing());
    lab.restart(PHONE);
    lab.watch(PHONE);
    lab.stream(ms(300), nothing());
    assert_eq!(lab.story(PC), ["llama", "conecta"], "no llegó a notarse ningún corte");
    assert_eq!(lab.input(PC), [held, InputEvent::ReleaseAll]);
    // Cambiar de red con algo pulsado no lo suelta: es la misma app, y sigue el arrastre.
    lab.devices[PC].events.clear();
    lab.devices[PHONE].hub.common.world.interfaces = wifi(21);
    lab.command(PHONE, Command::NetworkChanged);
    lab.stream(ms(500), nothing());
    assert_eq!((lab.story(PC), lab.input(PC)), (vec!["llama", "conecta"], vec![]));
}

fn record(lab: &Lab) -> PeerRecord {
    lab.devices[PHONE].hub.records().remove(0)
}

/// El usuario se arrepiente justo mientras una sesión releva a otra.
#[test]
fn irse_en_pleno_relevo_no_deja_al_pc_esperando() {
    let mut lab = Lab::connected();
    lab.stream(ms(200), nothing());
    lab.devices[PHONE].hub.common.world.interfaces = wifi(21);
    lab.command(PHONE, Command::NetworkChanged);
    let since = lab.now;
    // El celular pasa a la nueva, pero lo que eso le dice al PC se pierde.
    let connected = |lab: &Lab| lab.when(PHONE, since, |e| matches!(e, Event::Connected { .. }));
    lab.run_until(Duration::from_micros(200), connected);
    lab.flying.clear();
    assert_eq!(lab.story(PC), ["llama"]);
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(ms(100));
    assert_eq!(lab.story(PC), ["llama", "termina el otro"]);
}

/// Copias del saludo que se quedan dando vueltas por una vía lenta.
#[test]
fn un_saludo_atrasado_no_revive_lo_terminado() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.watch(PHONE);
    // El primer saludo salió por dos vías a la vez, con la misma hora. Una se atasca.
    let to_pc = |parcel: &(usize, Parcel)| parcel.0 == PC;
    let copies: Vec<_> = lab.flying.iter().filter(|(_, p)| to_pc(p)).map(|(at, _)| *at).collect();
    assert_eq!(copies.len(), 2);
    let late = lab.flying.remove(&copies[1]).unwrap();
    lab.run(ms(500));
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(ms(200));
    assert_eq!(lab.story(PC), ["llama", "conecta", "termina el otro"]);
    lab.fly(late.0, ms(1), late.1);
    lab.run(5 * SECOND);
    assert_eq!(lab.story(PC).len(), 3, "{:?}", lab.story(PC));
}

/// El celular cambió de red mientras llamaba: el PC conoce antes la segunda llamada que
/// la primera, y la primera no puede quitarle el sitio.
#[test]
fn una_llamada_vieja_no_sustituye_a_la_nueva() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.watch(PHONE);
    let late: Vec<_> = std::mem::take(&mut lab.flying).into_values().collect();
    lab.run(ms(20));
    lab.devices[PHONE].hub.common.world.interfaces = wifi(21);
    lab.command(PHONE, Command::NetworkChanged);
    lab.run(ms(300));
    assert_eq!(lab.story(PC), ["llama", "conecta"]);
    for (to, parcel) in late {
        lab.fly(to, ms(1), parcel);
    }
    lab.run(5 * SECOND);
    assert_eq!(lab.story(PC), ["llama", "conecta"]);
    assert_eq!(lab.story(PHONE), ["llama", "conecta"]);
}

#[test]
fn una_version_distinta_se_rechaza_sin_esperar() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.muted[PC] = true;
    lab.watch(PHONE);
    lab.run(ms(50));
    lab.hear_other_version(PHONE, PROTOCOL_VERSION + 1);
    assert_eq!(lab.story(PHONE), ["llama", "rechazado"]);
}

#[test]
fn con_versiones_distintas_cada_uno_sabe_cual_actualizar() {
    let mut lab = Lab::new();
    for (version, which) in [(PROTOCOL_VERSION + 1, Outdated::This), (PROTOCOL_VERSION - 1, Outdated::Other)]
    {
        for who in [PC, PHONE] {
            lab.forget_events();
            let sent = lab.devices[who].sent;
            lab.hear_other_version(who, version);
            assert_eq!(lab.outdated(who), [which], "versión {version}, equipo {who}");
            let answers = lab.devices[who].sent - sent;
            assert_eq!(answers, usize::from(who == PC), "solo contesta el PC, para no acabar en un bucle");
        }
    }
}

/// Antes de actualizarse, cualquiera de la misma red pudo grabar lo que se decían. Repetirlo no puede
/// hacer creer que aún queda uno por actualizar, ni cortar una llamada.
#[test]
fn lo_grabado_de_otra_version_no_cuenta() {
    for who in [PC, PHONE] {
        let mut lab = Lab::new();
        let old = lab.other_version(who, PROTOCOL_VERSION - 1);
        lab.run(660 * SECOND);
        let recent = lab.other_version(who, PROTOCOL_VERSION - 1);
        lab.run(SECOND);
        // Actualizarlo lo reinicia.
        lab.restart(who);
        lab.forget_events();
        lab.muted[PC] = true;
        lab.watch(PHONE);
        lab.run(SECOND);
        let sent = lab.devices[PC].sent;
        for envelope in [old, recent] {
            lab.hear(who, &envelope);
        }
        assert_eq!((lab.outdated(who), lab.story(PHONE)), (vec![], vec!["llama"]), "equipo {who}");
        assert_eq!(lab.devices[PC].sent, sent, "ni se le contesta");
        lab.hear_other_version(who, PROTOCOL_VERSION - 1);
        assert_eq!(lab.outdated(who), [Outdated::Other], "lo de ahora, sí");
    }
}

/// Contestó, aunque no se le entienda: no puede contarse como apagado.
#[test]
fn preguntar_a_un_equipo_de_otra_version_no_acaba_en_silencio() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.muted[PC] = true;
    lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
    lab.run(ms(100));
    lab.hear_other_version(PHONE, PROTOCOL_VERSION + 1);
    lab.run(5 * SECOND);
    assert_eq!((lab.outdated(PHONE), lab.seen(PHONE)), (vec![Outdated::This], vec![]));
}

/// Lo que se anota en este hilo, si alguien lo está mirando.
struct Notes;

thread_local! {
    static NOTED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

impl log::Log for Notes {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        NOTED.with_borrow_mut(|noted| noted.iter_mut().for_each(|all| all.push(record.args().to_string())));
    }

    fn flush(&self) {}
}

/// Así los encuentra el informe. De un equipo que ya se olvidó, quien lo escribe no sabe el nombre: quita todo lo que
/// vaya entre comillas.
#[test]
fn los_nombres_salen_en_el_registro_entre_comillas() {
    // Solo falla si ya lo puso esta misma prueba.
    let _ = log::set_logger(&Notes);
    log::set_max_level(log::LevelFilter::Trace);
    NOTED.set(Some(Vec::new()));
    let mut lab = Lab::connected();
    for who in [PC, PHONE] {
        lab.hear_other_version(who, PROTOCOL_VERSION + 1);
    }
    lab.command(PC, Command::Forget { peer: lab.id(PHONE) });
    lab.run(SECOND);
    let noted = NOTED.take().unwrap();
    assert!(noted.iter().any(|line| line.contains("«moto g(60)»")), "{noted:#?}");
    for line in noted {
        let outside = line.split('«').map(|part| part.split_once('»').map_or(part, |(_, rest)| rest));
        let outside: String = outside.collect();
        assert!(!outside.contains("PC de la sala") && !outside.contains("moto"), "{line}");
    }
}

#[test]
fn en_cuanto_se_actualiza_el_otro_se_nota_una_vez() {
    let mut lab = Lab::new();
    lab.hear_other_version(PC, PROTOCOL_VERSION - 1);
    lab.forget_events();
    lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
    lab.run(SECOND);
    assert_eq!(lab.seen(PC), [Reachability::Local]);
    lab.forget_events();
    lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
    lab.run(SECOND);
    assert_eq!(lab.seen(PC), []);
}

#[test]
fn solo_red_local_es_solo_red_local() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.open_port();
    lab.run(SECOND);
    lab.command(PC, Command::SetLanOnly(true));
    assert!(lab.devices[PC].hub.common.world.clouds.is_empty());
    lab.leave_home();
    lab.restart_with(PHONE, |peer| peer.known_addrs.push(at_text(HOME, PC_PORT)));
    lab.forget_events();
    lab.watch(PHONE);
    let sent = lab.devices[PC].sent;
    lab.run(15 * SECOND);
    assert_eq!(lab.story(PHONE), ["llama", "nadie contesta"]);
    assert_eq!(lab.devices[PC].sent, sent);
}

/// Los miembros que cuenta la nube llegan tal cual, y el PC expulsa a los desconocidos.
#[test]
fn la_presencia_de_la_nube_llega_a_quien_usa_el_nucleo() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    let (pc, stranger) = (lab.id(PC), DeviceId([9; 16]));
    let member = |id, farewell: Option<FarewellReason>| MemberPresence {
        id,
        kind: DeviceKind::Phone,
        online: farewell.is_none(),
        last_seen_ms: 5,
        farewell,
    };
    let members = vec![member(pc, Some(FarewellReason::Shutdown)), member(stranger, None)];
    lab.forget_events();
    // Cada vez que entra, el PC vuelve a admitir a los suyos: la nube pudo olvidarlos.
    lab.devices[PC].ups.clear();
    lab.act(PC, |hub, now| hub.cloud(pc, CloudEvent::Online, now));
    let phone = lab.id(PHONE);
    assert!(matches!(&lab.devices[PC].ups[..], [CloudUp::Allow { id, .. }] if *id == phone));
    lab.forget_events();
    for who in [PC, PHONE] {
        let event = CloudEvent::Down(CloudDown::Presence { members: members.clone() });
        lab.act(who, |hub, now| hub.cloud(pc, event, now));
        lab.act(who, |hub, now| hub.cloud(pc, CloudEvent::Offline, now));
        let told: Vec<_> = lab.devices[who]
            .events
            .iter()
            .filter_map(|(_, e)| match e {
                Event::Cloud { online, members } => Some((*online, members.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(told, [(true, members.clone()), (false, vec![])]);
    }
    // Cambiar de punto de encuentro, o quedarse sin él, también es salir.
    for who in [PC, PHONE] {
        lab.act(who, |hub, now| hub.cloud(pc, CloudEvent::Online, now));
    }
    lab.forget_events();
    lab.command(PC, Command::SetCloudUrl(Some("https://otra.nube".into())));
    lab.command(PHONE, Command::SetLanOnly(true));
    for who in [PC, PHONE] {
        let last = lab.devices[who].events.iter().rev().find_map(|(_, e)| match e {
            Event::Cloud { online, members } => Some((*online, members.len())),
            _ => None,
        });
        assert_eq!(last, Some((false, 0)), "equipo {who}");
    }
    let revoked = |who: usize| {
        let ups = lab.devices[who].ups.iter();
        ups.filter_map(|up| if let CloudUp::Revoke { id, .. } = up { Some(*id) } else { None })
            .collect::<Vec<_>>()
    };
    assert_eq!(revoked(PC), [stranger]);
    assert_eq!(revoked(PHONE), []);
}

#[test]
fn la_despedida_dice_por_que_y_cierra() {
    let mut lab = Lab::strangers();
    lab.command(PC, Command::SetCloudUrl(Some(URL.into())));
    lab.pair(PHONE);
    lab.run(SECOND);
    lab.forget_events();
    lab.connect();
    let reason = FarewellReason::Suspend;
    lab.command(PC, Command::Farewell { reason, wait: SECOND });
    lab.run(ms(100));
    let is_farewell = |e: &Event| matches!(e, Event::Signal { body: SignalBody::Farewell { reason: r }, .. } if *r == reason);
    let times = lab.devices[PHONE].events.iter().filter(|(_, e)| is_farewell(e)).count();
    assert_eq!(times, 1, "salen varias copias, pero se cuenta una vez");
    assert_eq!(lab.story(PHONE), ["termina el otro"]);
    assert_eq!(lab.devices[PC].ups.last(), Some(&CloudUp::Farewell { reason }));
}

#[test]
fn dos_celulares_a_la_vez_no_se_mezclan() {
    let mut lab = Lab::new();
    let other = lab.add(config(DeviceKind::Phone, "otro"), PHONE_PORT, wifi(21));
    lab.pair(other);
    lab.forget_events();
    lab.watch(PHONE);
    lab.watch(other);
    lab.run(ms(400));
    for (who, code) in [(PHONE, 1), (other, 2)] {
        assert_eq!(lab.story(who), ["llama", "conecta"]);
        lab.command(who, Command::Input { peer: lab.id(PC), events: vec![key(code)] });
        let text = format!("para {who}");
        lab.command(PC, Command::Ctl { peer: lab.id(who), msg: CtlMsg::Clipboard { text } });
    }
    lab.run(ms(100));
    let inputs: BTreeMap<_, _> = lab.devices[PC]
        .events
        .iter()
        .filter_map(|(_, e)| match e {
            Event::Input { peer, events } => Some((*peer, events.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(inputs[&lab.id(PHONE)], [key(1)]);
    assert_eq!(inputs[&lab.id(other)], [key(2)]);
    for who in [PHONE, other] {
        assert_eq!(lab.ctl(who), [CtlMsg::Clipboard { text: format!("para {who}") }]);
    }
    // Que uno se vaya no afecta al otro.
    lab.command(PHONE, Command::Disconnect { peer: lab.id(PC) });
    lab.run(5 * SECOND);
    assert_eq!(lab.story(other), ["llama", "conecta"]);
}

/// Un número de 0 a 99, siempre el mismo para cada `n`.
fn dice(n: u64) -> u64 {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (x ^ (x >> 31)) % 100
}

/// Con pérdidas en todos los sentidos: nada puede quedarse a medias.
#[test]
fn con_un_tercio_de_perdidas_tambien_conecta_y_vuelve() {
    for seed in 1..=8u64 {
        let mut lab = Lab::new();
        lab.forget_events();
        lab.count = seed * 1_000;
        lab.lost = |count| dice(count) < 33;
        lab.watch(PHONE);
        lab.run(5 * SECOND);
        assert_eq!(lab.story(PHONE), ["llama", "conecta"], "semilla {seed}");
        assert_eq!(lab.story(PC), ["llama", "conecta"], "semilla {seed}");
        (0..30).for_each(|code| lab.press(code));
        lab.run(2 * SECOND);
        assert_eq!(lab.input(PC), (0..30).map(key).collect::<Vec<_>>(), "semilla {seed}");

        lab.forget_events();
        lab.muted = [true; 3];
        lab.run(5 * SECOND);
        lab.muted = [false; 3];
        lab.run(5 * SECOND);
        for who in [PC, PHONE] {
            let story = lab.story(who);
            assert_eq!(
                (story[0], story[story.len() - 1]),
                ("se corta", "conecta"),
                "semilla {seed}: {story:?}"
            );
        }
        lab.press(77);
        lab.run(SECOND);
        assert_eq!(lab.input(PC), [InputEvent::ReleaseAll, key(77)], "semilla {seed}");
    }
}
