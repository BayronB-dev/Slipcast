//! La lógica del punto de conexión, sin sockets ni hilos: recibe órdenes, datagramas y
//! avisos junto con la hora, y habla con el exterior a través de [`World`].

use super::common::{new_id, Common, World};
use super::door::{Door, Place};
use super::friends::{
    counterpart, first_telling, introduction, record_of, who_i_am, Friends, Reason, Telling,
};
use super::join::Join;
use super::peer::{in_order, Peer};
use super::signals::{alert_reach, repeat_at, Limiter, Request, Route, Wake};
use crate::api::*;
use crate::cloud::{CloudAccess, CloudEvent};
use crate::crypto::{addresses, open, random, OpenError, ReplayGuard};
use crate::identity::{is_pass, pair_tag, Identity};
use crate::net::interfaces::is_private;
use crate::pairing::Partner;
use crate::stun;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mirror_proto::cloud::{CloudDown, CloudUp, MemberPresence};
use mirror_proto::ipc::{Outdated, PortProblem};
use mirror_proto::pairing::{PairPacket, PAIR_MAGIC};
use mirror_proto::session::RtMsg;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind, PROTOCOL_VERSION};
use std::collections::{BTreeMap, VecDeque};
use std::mem::discriminant;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// Lo que se espera a que el celular atienda una llamada y conecte.
const CALL_TIME: Duration = Duration::from_secs(12);
const ORDER_TIME: Duration = Duration::from_secs(5);
/// Un aviso sin respuesta: salen cuatro copias.
const NOTICE_TIME: Duration = Duration::from_secs(1);
/// Lo que se insiste con una notificación. Da tiempo a que el celular, recién despierto, rehaga su conexión con la nube.
const ALERT_TIME: Duration = Duration::from_secs(10);
/// Y con las siguientes si esa se perdió: el PC estará apagado, y cada copia enciende la radio.
const LOST_ALERT_TIME: Duration = Duration::from_secs(2);
/// Con lo que cabe en [`ALERT_TIME`] de las notificaciones de dos celulares, sin echar las respuestas de lo demás.
const MAX_ANSWERS: usize = 64;
/// Notificaciones de las que se recuerda la hora.
const MAX_ALERTED: usize = 64;
/// Mantiene abierta la puerta del router y detecta cambios de dirección.
const STUN_INTERVAL: Duration = Duration::from_secs(25);
const STUN_RETRY: Duration = Duration::from_millis(500);
const STUN_TRIES: u32 = 3;

/// Lo que se contestó a una petición, por si se pierde y la repiten.
struct Answer {
    to: DeviceId,
    request: u64,
    msg_id: u64,
    body: SignalBody,
}

/// Averigua cómo nos ve internet.
struct Stun {
    servers: Vec<SocketAddr>,
    tx: [u8; 12],
    /// Preguntas seguidas sin respuesta.
    tries: u32,
    next: Instant,
}

pub(super) struct Hub<W> {
    pub common: Common<W>,
    identity: Identity,
    peers: BTreeMap<DeviceId, Peer>,
    friends: Friends,
    guard: ReplayGuard,
    limiter: Limiter,
    /// Unirse: en un PC, por dónde entran los demás; en un celular, cómo entra él.
    door: Door,
    join: Join,
    requests: Vec<Request>,
    answers: VecDeque<Answer>,
    /// De las últimas notificaciones: de quién era cada una, su clave y cuándo se envió.
    alerted: VecDeque<(DeviceId, u64, u64)>,
    stun: Stun,
    upnp: bool,
}

impl<W: World> Hub<W> {
    pub fn new(config: EndpointConfig, port: u16, world: W, now: Instant) -> Self {
        let identity = Identity::from_seed(&config.seed);
        let guard = ReplayGuard::new(world.unix_ms());
        let common = Common {
            me: identity.id(),
            kind: config.kind,
            name: config.name,
            app_version: config.app_version,
            port,
            loopback_only: config.loopback_only,
            lan_only: config.lan_only,
            cloud_url: config.cloud_url,
            state: None,
            interfaces: Vec::new(),
            moved: false,
            reflexive: None,
            mapped: None,
            left_clouds: Vec::new(),
            clouds: BTreeMap::new(),
            records_changed: false,
            world,
        };
        let (introduced, paired): (Vec<_>, Vec<_>) =
            config.peers.into_iter().partition(|record| record.via.is_some());
        let mut hub = Self {
            common,
            identity,
            peers: paired.into_iter().map(|record| (record.id, Peer::new(record, now))).collect(),
            friends: Friends::default(),
            guard,
            limiter: Limiter::default(),
            door: Door::default(),
            join: Join::default(),
            requests: Vec::new(),
            answers: VecDeque::new(),
            alerted: VecDeque::new(),
            stun: Stun { servers: Vec::new(), tx: random(), tries: 0, next: now },
            upnp: config.upnp && config.kind == DeviceKind::Pc,
        };
        hub.common.refresh_interfaces();
        hub.common.moved = false;
        hub.follow_clouds();
        hub.map_port();
        let introducers: Vec<_> = introduced.iter().filter_map(|record| record.via).collect();
        for peer in hub.peers.values_mut() {
            let introduced = introducers.contains(&peer.record.id);
            peer.telling = first_telling(&hub.common, peer.record.kind, introduced);
        }
        for record in introduced {
            if hub.is_acceptable(&record) {
                hub.friends.set(record);
            } else {
                hub.common.world.emit(Event::PeerGone { peer: record.id, via: record.via });
            }
        }
        hub.tell_everyone(now);
        hub
    }

    #[cfg(test)]
    pub fn records(&self) -> Vec<PeerRecord> {
        self.peers.values().map(|peer| &peer.record).chain(self.friends.records()).cloned().collect()
    }

    #[cfg(test)]
    pub fn has_lost_alerts(&self) -> bool {
        self.peers.values().any(|peer| peer.lost_alert)
    }

    /// Hay alguna conexión, en marcha o en camino.
    pub fn is_busy(&self) -> bool {
        self.peers.values().any(|peer| !peer.is_idle())
    }

    // --- Órdenes

    pub fn command(&mut self, command: Command, now: Instant) {
        use Command::*;
        let common = &mut self.common;
        match command {
            BeginPairing { .. } | PairingNumber { .. } | ApprovePairing { .. } if !common.is_pc() => {
                log::warn!("a un celular no se le une nadie: se une él");
            }
            BeginPairing { cable } => self.door.open(cable, now, common),
            PairingNumber { digits } => self.door.number(&digits, now, &self.identity, common),
            ApprovePairing { token, yes } => {
                if let Some(record) = self.door.decide(token, yes, now, common) {
                    self.paired(record, now);
                }
            }
            CancelPairing => self.door.close(common),
            Seek { .. } | JoinNear { .. } | AcceptInvite { .. } if common.is_pc() => {
                log::warn!("un PC no se une a otro");
            }
            Seek { on } => self.join.seek(on, now, common),
            JoinNear { addr } => self.join.near(addr, now, &self.identity, common),
            AcceptInvite { text, cable } => self.join.invite(&text, cable, now, &self.identity, common),
            CancelJoin => self.join.cancel(),
            Forget { peer } => self.forget(peer, now),
            Connect { peer: id, want, view } => match self.peers.get_mut(&id) {
                _ if common.is_pc() => log::warn!("el PC no conecta: llama al celular"),
                Some(peer) => peer.connect(want, view, now, common),
                None => {
                    let reason = DisconnectReason::Forgotten;
                    common.world.emit(Event::Disconnected { peer: id, reason });
                }
            },
            Call { peer, .. } if self.peers.get(&peer).is_some_and(is_helper) => {
                let reason = DisconnectReason::Rejected;
                common.world.emit(Event::Disconnected { peer, reason });
            }
            Call { peer, want } => self.request(peer, SignalBody::Call { want }, CALL_TIME, now),
            NetworkChanged => self.network_changed(false, now),
            Awoke => common.world.check_clouds(),
            SetHostState(state) => {
                let renamed = !state.name.is_empty() && state.name != common.name;
                if renamed {
                    common.name.clone_from(&state.name);
                }
                let before = common.macs();
                common.state = Some(state);
                if renamed || before != common.macs() {
                    self.remind(now);
                }
                if renamed {
                    self.tell_everyone(now);
                }
            }
            Signal { peer, body } => self.signal(peer, body, now),
            Farewell { reason, .. } => self.farewell(reason, now),
            SetCloudUrl(url) => {
                common.cloud_url = url;
                self.follow_clouds();
                self.remind(now);
                let ids: Vec<_> = self.peers.keys().copied().collect();
                ids.into_iter().for_each(|id| self.hand_pass(id, Reason::Change, now));
            }
            SetLanOnly(lan_only) => {
                common.lan_only = lan_only;
                (common.mapped, common.reflexive) = (None, None);
                self.stun.next = now;
                self.follow_clouds();
                self.map_port();
            }
            Disconnect { peer } => {
                self.requests.retain(|r| r.to.id != peer || !matches!(r.body, SignalBody::Call { .. }));
                if let Some(peer) = self.peers.get_mut(&peer) {
                    peer.finish(DisconnectReason::Local, now, common);
                }
            }
            Probe { peer } if self.friends.with_id(peer).next().is_some() => self.friends.probe(peer, now),
            Probe { peer } => self.with(peer, |peer, _| peer.probe(now)),
            Video { peer, stream, packet } => self.with(peer, |p, _| p.send_video(stream, &packet, now)),
            Audio { peer, packet } => self.with(peer, |p, _| p.send_audio(&packet, now)),
            Ctl { peer, msg } => self.with(peer, |p, common| p.send_own_ctl(msg, now, common)),
            Bulk { peer, msg } => self.with(peer, |p, _| p.send_bulk(msg, now)),
            Input { peer, events } => self.with(peer, |p, _| p.send_input(events, now)),
            Pointer { peer, pos } => self.with(peer, |p, _| p.send_pointer(pos, now)),
            TouchMove { peer, touches } => self.with(peer, |p, _| p.send_touches(touches, now)),
            Cursor { peer, cursor } => self.with(peer, |p, _| p.send_cursor(cursor, now)),
            Report { peer, report } => self.with(peer, |p, _| p.send_rt(RtMsg::Report(report), now)),
            RequestKeyframe { peer, stream } => self.with(peer, |p, _| p.request_keyframe(stream, now)),
            BitrateLimits { peer, min_bps, max_bps } => {
                self.with(peer, |p, _| p.set_bitrate_limits(min_bps, max_bps, now));
            }
        }
    }

    fn with(&mut self, id: DeviceId, act: impl FnOnce(&mut Peer, &mut Common<W>)) {
        match self.peers.get_mut(&id) {
            Some(peer) => act(peer, &mut self.common),
            None => log::debug!("orden para un equipo que no está emparejado"),
        }
    }

    /// Vuelve a contar a los equipos conectados lo que les conviene recordar de este.
    fn remind(&mut self, now: Instant) {
        let msg = self.common.remember();
        self.peers.values_mut().filter(|p| p.is_connected()).for_each(|p| p.send_ctl(msg.clone(), now));
    }

    fn signal(&mut self, to: DeviceId, body: SignalBody, now: Instant) {
        let msg_id = new_id();
        match body {
            SignalBody::Power { .. } | SignalBody::CancelPower | SignalBody::Wake { .. } => {
                return self.request(to, body, ORDER_TIME, now);
            }
            SignalBody::Alert(_) | SignalBody::AlertGone { .. } => {
                let lost = self.peers.get(&to).is_some_and(|peer| peer.lost_alert);
                return self.request(to, body, if lost { LOST_ALERT_TIME } else { ALERT_TIME }, now);
            }
            SignalBody::PowerAck { request, .. } | SignalBody::WakeAck { request, .. } => {
                self.remember_answer(Answer { to, request, msg_id, body: body.clone() });
            }
            _ => {}
        }
        if let Some(peer) = self.peers.get(&to) {
            self.common.send_everywhere(&peer.record, peer.whereabouts(now), msg_id, &body);
        } else if matches!(body, SignalBody::WakeAck { .. }) {
            // Quien lo pidió lo reconocerá por el número, venga de donde venga.
            for friend in self.friends.with_id(to) {
                self.common.send_everywhere(&friend.record, friend.heard_from, msg_id, &body);
            }
        }
    }

    /// Empieza a repetir un mensaje hasta que lo confirmen.
    fn request(&mut self, to: DeviceId, body: SignalBody, time: Duration, now: Instant) {
        let record = match (self.peers.get(&to), &body) {
            (Some(peer), _) => Some(&peer.record),
            // Un ayudante solo enciende el PC que lo presentó.
            (None, SignalBody::Wake { target, .. }) => self.friends.get(*target, to).map(|f| &f.record),
            _ => None,
        };
        let Some(record) = record.cloned() else {
            return log::debug!("petición a un equipo que no la puede atender");
        };
        self.requests.retain(|r| r.to.id != to || !replaces(&body, &r.body));
        self.requests.push(Request {
            to: record,
            msg_id: new_id(),
            body,
            started: now,
            until: now + time,
            sent: 0,
            answered: false,
        });
    }

    fn remember_answer(&mut self, answer: Answer) {
        if self.answers.len() == MAX_ANSWERS {
            self.answers.pop_front();
        }
        self.answers.push_back(answer);
    }

    /// Contesta por donde llegó y lo recuerda, por si la respuesta se pierde y lo repiten.
    fn acknowledge(&mut self, to: DeviceId, request: u64, body: SignalBody, route: Route) {
        let Some(peer) = self.peers.get(&to) else { return };
        let msg_id = new_id();
        self.common.send(&peer.record, route, msg_id, &body);
        self.remember_answer(Answer { to, request, msg_id, body });
    }

    /// Se despide de todos: el equipo se apaga o se duerme.
    fn farewell(&mut self, reason: FarewellReason, now: Instant) {
        let (body, msg_id) = (SignalBody::Farewell { reason }, new_id());
        for peer in self.peers.values_mut() {
            // Dos copias: nadie quedará para repetirlo.
            for _ in 0..2 {
                self.common.send_everywhere(&peer.record, peer.whereabouts(now), msg_id, &body);
            }
            peer.finish(DisconnectReason::Local, now, &mut self.common);
        }
        for group in self.common.clouds.keys() {
            self.common.world.cloud_send(*group, CloudUp::Farewell { reason });
        }
    }

    /// Cierra todas las conexiones.
    pub fn finish_all(&mut self, reason: DisconnectReason, now: Instant) {
        self.peers.values_mut().for_each(|peer| peer.finish(reason, now, &mut self.common));
    }

    // --- Unión

    /// Solo entre vecinos y solo si se espera algo: a lo demás no se le contesta.
    fn pairing_datagram(&mut self, from: SocketAddr, local: IpAddr, data: &[u8], now: Instant) {
        let Some(packet) = PairPacket::read(data) else { return };
        let near = self.common.is_near(from.ip());
        let expected = self.door.admits(packet.session, near, now) || self.join.admits(packet.session, near);
        if !expected || !self.limiter.allows(from.ip(), now) {
            return;
        }
        let common = &mut self.common;
        let joined = if common.is_pc() {
            let place = Place { remote: from, local: common.own(Some(local)) };
            // Quien ahora dice servir para otra cosa pide un permiso que no tenía.
            let known = |phone: &Partner| {
                let same = |peer: &Peer| {
                    (peer.record.public_key, peer.record.kind) == (phone.public_key, phone.kind)
                };
                self.peers.get(&phone.id()).is_some_and(same)
            };
            self.door.receive((packet, data), place, now, &self.identity, known, common)
        } else {
            self.join.receive((packet, data), from, now, common)
        };
        if let Some(record) = joined {
            self.paired(record, now);
        }
    }

    fn paired(&mut self, record: PeerRecord, now: Instant) {
        if self.common.is_pc() {
            self.admit(&record);
        } else {
            self.common.follow_cloud(&record);
        }
        // Si ya lo estaba, cambia la clave pero su sesión sigue.
        let peer = self.peers.entry(record.id).or_insert_with(|| Peer::new(record.clone(), now));
        peer.record = record.clone();
        let introduced = self.friends.from(record.id).next().is_some();
        peer.telling = first_telling(&self.common, record.kind, introduced);
        peer.passing = Telling::default();
        let id = record.id;
        self.common.world.emit(Event::PeerUpdated { peer: record, newly_paired: true });
        if self.common.is_pc() {
            self.common.world.emit(Event::PairingEnded { paired: Some(id), reason: None });
            self.hand_pass(id, Reason::Change, now);
        }
        self.tell_everyone(now);
    }

    fn forget(&mut self, id: DeviceId, now: Instant) {
        self.request(id, SignalBody::Unpair, NOTICE_TIME, now);
        // La primera copia tiene que salir antes de cerrar la nube.
        self.repeat_requests(now);
        self.remove(id, now);
    }

    fn remove(&mut self, id: DeviceId, now: Instant) {
        let Some(mut peer) = self.peers.remove(&id) else { return };
        peer.finish(DisconnectReason::Forgotten, now, &mut self.common);
        self.requests.retain(|r| r.to.id != id || r.body == SignalBody::Unpair);
        if self.common.is_pc() {
            self.expel(id, Some(&peer.record.pair_key));
        } else {
            self.common.set_cloud(id, None);
        }
        let introduced: Vec<_> = self.friends.from(id).map(|friend| friend.id).collect();
        introduced.into_iter().for_each(|friend| self.friend_gone(id, friend));
        self.tell_everyone(now);
    }

    /// Este PC le da a un equipo con qué entrar en su grupo de la nube, y le dice dónde está.
    fn hand_pass(&mut self, to: DeviceId, reason: Reason, now: Instant) {
        if !self.common.is_pc() {
            return;
        }
        let cloud_url = self.common.cloud_url.clone();
        let news = SignalBody::Pass { cloud_url, pass: self.identity.cloud_pass(to) };
        if self.peers.get_mut(&to).is_some_and(|peer| peer.passing.is_due(&news, reason, now)) {
            self.request(to, news, ORDER_TIME, now);
        }
    }

    // --- Presentaciones

    /// Le cuenta a un equipo emparejado lo que le falte por saber: el PC, a quién le presenta; los
    /// demás, quiénes son.
    fn tell(&mut self, id: DeviceId, reason: Reason, now: Instant) {
        let Some(peer) = self.peers.get(&id) else { return };
        let news = if self.common.is_pc() {
            let all = self.peers.values().map(|peer| &peer.record);
            SignalBody::Introduce { friends: introduction(&peer.record, all, &self.identity) }
        } else {
            who_i_am(&self.common)
        };
        if self.peers.get_mut(&id).is_some_and(|peer| peer.telling.is_due(&news, reason, now)) {
            self.request(id, news, ORDER_TIME, now);
        }
    }

    fn tell_everyone(&mut self, now: Instant) {
        let ids: Vec<_> = self.peers.keys().copied().collect();
        ids.into_iter().for_each(|id| self.tell(id, Reason::Change, now));
    }

    /// Los celulares dan señales de vida y entonces se les cuenta. Un ayudante puede callar para
    /// siempre, y hasta que no se entere sigue atendiendo a quien ya se olvidó.
    fn insist(&mut self, now: Instant) -> Wake {
        let mut wake = Wake::default();
        if self.common.is_pc() {
            let waiting = |peer: &Peer| peer.telling.again_at.filter(|_| is_helper(peer));
            let due = |(id, peer): (&DeviceId, &Peer)| waiting(peer).filter(|at| *at <= now).map(|_| *id);
            let late: Vec<_> = self.peers.iter().filter_map(due).collect();
            late.into_iter().for_each(|id| self.tell(id, Reason::Late, now));
            self.peers.values().for_each(|peer| wake.at(waiting(peer)));
        }
        wake
    }

    /// Un equipo le cuenta al PC quién es ahora.
    fn is_here(
        &mut self,
        id: DeviceId,
        (kind, name, addrs): (DeviceKind, String, Vec<SocketAddr>),
        now: Instant,
    ) {
        let Some(peer) = self.peers.get_mut(&id) else { return };
        if is_helper(peer) && kind != DeviceKind::Watcher {
            // Manejar el PC es mucho más que encenderlo, y para eso no basta con decirlo: así un
            // ayudante en malas manos no puede hacerse pasar por celular.
            log::info!("«{}» ya no es ayudante: hay que emparejarlo de nuevo", peer.record.name);
            self.forget(id, now);
            return self.common.world.emit(Event::PeerGone { peer: id, via: None });
        }
        let kind = if kind == DeviceKind::Watcher { kind } else { peer.record.kind };
        let changed = kind != peer.record.kind;
        peer.is_now(kind, &name, addrs, now, &mut self.common);
        // Quizá no guardó lo que se le contó la última vez.
        peer.telling.repeat();
        let record = peer.record.clone();
        if changed {
            self.admit(&record);
        }
        self.tell(id, Reason::Change, now);
    }

    /// Un PC dice a quién conoce este equipo a través de él: la lista sustituye a la anterior.
    fn introduced(&mut self, via: DeviceId, friends: Vec<Friend>) {
        let now_ms = self.common.world.unix_ms();
        let records = friends.into_iter().take(MAX_FRIENDS).map(|friend| record_of(friend, via, now_ms));
        let records: Vec<_> = records.filter(|record| self.is_acceptable(record)).collect();
        let missing = self.friends.from(via).filter(|known| records.iter().all(|r| r.id != known.id));
        let missing: Vec<_> = missing.map(|known| known.id).collect();
        missing.into_iter().for_each(|id| self.friend_gone(via, id));
        for record in records {
            // Lo que ya se le estaba pidiendo va también a su dirección nueva.
            let to_it = |r: &&mut Request| (r.to.id, r.to.via) == (record.id, record.via);
            self.requests.iter_mut().filter(to_it).for_each(|r| r.to = record.clone());
            if self.friends.set(record.clone()) {
                self.common.world.emit(Event::PeerUpdated { peer: record, newly_paired: false });
            }
        }
    }

    /// Un PC solo puede presentar a quien sirva para encenderlo, y nunca poner a nadie en el lugar
    /// de un equipo emparejado.
    fn is_acceptable(&self, record: &PeerRecord) -> bool {
        let is_pc = |peer: &Peer| peer.record.kind == DeviceKind::Pc;
        record.via.and_then(|via| self.peers.get(&via)).is_some_and(is_pc)
            && Some(record.kind) == counterpart(self.common.kind)
            && record.id == DeviceId::from_public_key(&record.public_key)
            && record.id != self.common.me
            && !self.peers.contains_key(&record.id)
    }

    fn friend_gone(&mut self, via: DeviceId, id: DeviceId) {
        self.friends.remove(via, id);
        self.requests.retain(|r| (r.to.id, r.to.via) != (id, Some(via)));
        self.common.world.emit(Event::PeerGone { peer: id, via: Some(via) });
    }

    /// La nube sabe a quién expulsó el PC aunque él esté ya apagado: quien falta en su grupo es
    /// que fue olvidado cuando este equipo no podía enterarse.
    fn drop_expelled(&mut self, group: DeviceId, members: &[MemberPresence], now: Instant) {
        let Some(pc) = members.iter().find(|member| member.id == group) else { return };
        // Si el PC no ha pasado por la nube desde que lo presentó, ella aún no lo conoce.
        let expelled = |friend: &&PeerRecord| {
            friend.paired_at_ms < pc.last_seen_ms && members.iter().all(|member| member.id != friend.id)
        };
        let expelled: Vec<_> = self.friends.from(group).filter(expelled).map(|friend| friend.id).collect();
        if expelled.is_empty() {
            return;
        }
        expelled.into_iter().for_each(|id| self.friend_gone(group, id));
        // La lista de la nube también puede ir atrasada. Si el PC está, contestará con la buena.
        if let Some(peer) = self.peers.get_mut(&group) {
            peer.telling.repeat();
        }
        self.tell(group, Reason::Change, now);
    }

    // --- Red

    /// `awoke` si el equipo estuvo suspendido.
    pub fn network_changed(&mut self, awoke: bool, now: Instant) {
        self.common.refresh_interfaces();
        if awoke && !self.common.moved {
            // La conexión con la nube aguanta que un celular duerma, y él duerme y despierta todo el día.
            self.common.world.check_clouds();
        } else {
            self.common.world.rejoin_clouds();
        }
        self.stun.next = now;
        self.follow_network(now);
        self.peers.values_mut().for_each(|peer| peer.network_changed(awoke, now, &mut self.common));
        if self.common.kind == DeviceKind::Watcher {
            // Sin red pudo perderse una lista nueva, y al contestar a esto el PC la manda otra vez.
            self.peers.values_mut().for_each(|peer| peer.telling.repeat());
        }
        self.tell_everyone(now);
    }

    /// Reacciona si cambiaron las direcciones, lo haya avisado el sistema o no.
    fn follow_network(&mut self, now: Instant) {
        if !std::mem::take(&mut self.common.moved) {
            return;
        }
        log::info!("cambiaron las direcciones de este equipo");
        (self.common.reflexive, self.common.mapped) = (None, None);
        (self.stun.next, self.stun.tries) = (now, 0);
        self.map_port();
        self.door.moved(now, &mut self.common);
        self.peers.values_mut().for_each(|peer| peer.network_changed(false, now, &mut self.common));
        self.tell_everyone(now);
    }

    fn map_port(&mut self) {
        if self.upnp {
            self.common.world.map_port(!self.common.stays_home());
        }
    }

    pub fn port_mapped(&mut self, result: Result<SocketAddr, PortProblem>, now: Instant) {
        if self.common.stays_home() {
            return;
        }
        let (external, error) = match result {
            Ok(addr) => (Some(addr), None),
            Err(e) => (None, Some(e)),
        };
        self.common.world.emit(Event::PortMapping { external, error });
        if self.common.mapped != external {
            self.common.mapped = external;
            self.announce(CandidateKind::Mapped, now);
        }
    }

    pub fn stun_found(&mut self, servers: Vec<SocketAddr>, now: Instant) {
        self.stun.servers = servers;
        self.stun.next = if self.stun.servers.is_empty() { now + STUN_INTERVAL } else { now };
    }

    fn stun_answered(&mut self, addr: SocketAddr, local: IpAddr, now: Instant) {
        (self.stun.tx, self.stun.tries) = (random(), 0);
        self.stun.next = now + STUN_INTERVAL;
        if self.common.reflexive != Some((addr, local)) {
            self.common.reflexive = Some((addr, local));
            self.announce(CandidateKind::Reflexive, now);
        }
    }

    /// Cuenta una dirección pública recién descubierta a quien esté conectado.
    fn announce(&mut self, kind: CandidateKind, now: Instant) {
        let found = self.common.candidates().into_iter().find(|(candidate, _)| candidate.kind == kind);
        let Some(candidate) = found else { return };
        self.peers.values_mut().for_each(|peer| peer.local_candidate(candidate, now, &mut self.common));
    }

    /// En el celular solo se pregunta mientras se usa: cada consulta despierta la radio.
    fn advance_stun(&mut self, now: Instant) -> Option<Instant> {
        if self.common.stays_home() || !(self.common.is_pc() || self.is_busy()) {
            return None;
        }
        if now < self.stun.next {
            return Some(self.stun.next);
        }
        self.common.refresh_interfaces();
        let Some(server) = self.stun.servers.get(self.stun.tries as usize % self.stun.servers.len().max(1))
        else {
            self.stun.next = now + STUN_INTERVAL;
            self.common.world.find_stun();
            return Some(self.stun.next);
        };
        self.common.world.send(None, *server, &stun::binding_request(&self.stun.tx));
        self.stun.tries += 1;
        self.stun.next = now + STUN_RETRY;
        if self.stun.tries >= STUN_TRIES {
            // Quizá el nombre ya apunta a otro sitio.
            (self.stun.tries, self.stun.next) = (0, now + STUN_INTERVAL);
            self.stun.servers.clear();
        }
        Some(self.stun.next)
    }

    // --- Nube

    fn follow_clouds(&mut self) {
        let common = &mut self.common;
        if common.is_pc() {
            let access = common.cloud_url.clone().map(|url| CloudAccess { url, pass: None });
            common.set_cloud(common.me, access);
        } else {
            self.peers.values().for_each(|peer| common.follow_cloud(&peer.record));
        }
    }

    pub fn cloud(&mut self, group: DeviceId, event: CloudEvent, now: Instant) {
        match event {
            CloudEvent::Online => {
                self.common.clouds.insert(group, Vec::new());
                let peers: Vec<_> = self.peers.values().map(|peer| peer.record.clone()).collect();
                if self.common.is_pc() {
                    // Lo que estaba pendiente se perdió si el programa se reinició.
                    peers.iter().for_each(|record| self.admit(record));
                }
                self.tell_cloud();
            }
            CloudEvent::Offline => self.left_cloud(group),
            CloudEvent::Refused(why) => self.common.world.emit(Event::CloudRefused { group, why }),
            CloudEvent::Down(CloudDown::Presence { members }) => {
                if self.common.is_pc() {
                    let known = |id| id == self.common.me || self.peers.contains_key(&id);
                    let ids = members.iter().map(|member| member.id);
                    let strangers: Vec<_> = ids.filter(|id| !known(*id)).collect();
                    strangers.into_iter().for_each(|id| self.expel(id, None));
                } else {
                    self.drop_expelled(group, &members, now);
                }
                let online = |list: &[MemberPresence]| -> Vec<DeviceId> {
                    list.iter().filter(|member| member.online).map(|member| member.id).collect()
                };
                let fresh = online(&members);
                let before = online(&self.common.clouds.insert(group, members).unwrap_or_default());
                for id in fresh.into_iter().filter(|id| !before.contains(id)) {
                    if let Some(peer) = self.peers.get_mut(&id) {
                        peer.lost_alert = false;
                    }
                    self.tell(id, Reason::Change, now);
                }
                self.tell_cloud();
            }
            CloudEvent::Down(CloudDown::Msg { d, .. }) => match URL_SAFE_NO_PAD.decode(d) {
                Ok(envelope) => self.envelope(&envelope, Route::Cloud, now),
                Err(e) => log::debug!("mensaje ilegible de la nube: {e}"),
            },
            CloudEvent::Down(CloudDown::Gone { id, pair, sig }) => self.was_forgotten(id, &pair, &sig, now),
            CloudEvent::Down(CloudDown::Offline { .. } | CloudDown::Erased) => {}
            CloudEvent::Down(CloudDown::Error { code }) => log::warn!("la nube rechazó un mensaje: {code:?}"),
        }
    }

    /// La nube recuerda que este PC ya había olvidado a un equipo que ahora tiene por unido: es que se restauró de
    /// una copia. Solo se la cree si trae la firma de este mismo PC, y para esa unión.
    fn was_forgotten(&mut self, id: DeviceId, pair: &str, sig: &str, now: Instant) {
        let same = self.peers.get(&id).is_some_and(|peer| pair_tag(&peer.record.pair_key) == pair);
        if self.common.is_pc() && same && self.identity.cloud_gone(id, pair) == sig {
            log::info!("este PC ya había olvidado a un equipo de su copia: se quita");
            self.remove(id, now);
            self.common.world.emit(Event::PeerGone { peer: id, via: None });
        }
    }

    fn left_cloud(&mut self, group: DeviceId) {
        if self.common.clouds.remove(&group).is_some() {
            self.tell_cloud();
        }
    }

    /// Los miembros de todos los grupos en una sola lista.
    fn tell_cloud(&mut self) {
        let mut members: Vec<MemberPresence> = Vec::new();
        for member in self.common.clouds.values().flatten() {
            if members.iter().all(|m| m.id != member.id) {
                members.push(member.clone());
            }
        }
        self.common.world.emit(Event::Cloud { online: !self.common.clouds.is_empty(), members });
    }

    fn admit(&mut self, record: &PeerRecord) {
        let pk = URL_SAFE_NO_PAD.encode(record.public_key);
        let pair = pair_tag(&record.pair_key);
        let allow = CloudUp::Allow { id: record.id, pk, kind: record.kind, pair };
        self.common.world.cloud_send(self.common.me, allow);
    }

    /// Lo quita del grupo. `pair_key`: la de la unión que se olvida, si la había; queda constancia firmada, por si
    /// este PC se restaura de una copia que aún la tenga.
    fn expel(&mut self, id: DeviceId, pair_key: Option<&[u8; 32]>) {
        let pair = pair_key.map(pair_tag);
        let sig = pair.as_ref().map(|pair| self.identity.cloud_gone(id, pair));
        self.common.world.cloud_send(self.common.me, CloudUp::Revoke { id, pair, sig });
    }

    // --- Recepción

    /// `local` es la dirección de este equipo a la que llegó.
    pub fn datagram(&mut self, from: SocketAddr, local: IpAddr, data: &[u8], now: Instant) {
        if self.common.lan_only && !is_private(from.ip()) {
            return;
        }
        match data.first() {
            None => {}
            Some(&ENVELOPE_MAGIC) => {
                self.envelope(data, Route::Udp { local: Some(local), remote: from }, now)
            }
            Some(&PAIR_MAGIC) => self.pairing_datagram(from, local, data, now),
            Some(_) => {
                let to = SocketAddr::new(local, self.common.port);
                if self.peers.values_mut().any(|peer| peer.receive(from, to, data, now)) {
                    return;
                }
                if let Some(addr) = stun::parse_binding_response(data, &self.stun.tx) {
                    self.stun_answered(addr, local, now);
                }
            }
        }
    }

    /// Todo lo que no sea de un equipo emparejado se descarta sin responder.
    fn envelope(&mut self, data: &[u8], route: Route, now: Instant) {
        let Some((from, to)) = addresses(data) else { return };
        let known = self.peers.contains_key(&from) || self.friends.with_id(from).next().is_some();
        if to != self.common.me || !known {
            return;
        }
        if matches!(route, Route::Udp { remote, .. } if !self.limiter.allows(remote.ip(), now)) {
            return;
        }
        let Some(peer) = self.peers.get_mut(&from) else { return self.friend_envelope(from, data, route) };
        let signal = match open(&peer.record.pair_key, data) {
            Ok(signal) => signal,
            Err(OpenError::Version { version, ts_ms }) => {
                let now_ms = self.common.world.unix_ms();
                if !ts_ms.is_some_and(|ts_ms| self.guard.is_recent(ts_ms, now_ms)) {
                    // Pudo grabarlo cualquiera antes de que se actualizara.
                    return log::debug!("sobre descartado: es viejo y de otra versión");
                }
                // Solo contesta el PC: si lo hicieran los dos, no acabarían nunca.
                if self.common.is_pc() {
                    // Tampoco sabrá leerlo, pero verá que es auténtico y de otra versión.
                    let body = SignalBody::Reject { session: 0, reason: RejectReason::VersionMismatch };
                    self.common.reply(&peer.record, route, &body);
                }
                let which = if version > PROTOCOL_VERSION { Outdated::This } else { Outdated::Other };
                return peer.incompatible(which, now, &mut self.common);
            }
            Err(e) => return log::debug!("sobre descartado: {e}"),
        };
        if self.guard.accept(from, &signal, self.common.world.unix_ms()) {
            if let Route::Udp { remote, .. } = route {
                peer.heard_from = Some((remote, now));
            }
            peer.lost_alert = false;
            peer.understood(route, &mut self.common);
            self.signal_received(from, signal, route, now);
            // Está ahí: si algo quedó sin contarle, es buen momento. Por su cuenta, el PC no le da el pase:
            // despertaría a un celular dormido en cada arranque.
            self.hand_pass(from, Reason::Heard, now);
            return self.tell(from, Reason::Heard, now);
        }
        let record = &peer.record;
        // Si repite algo que ya se atendió, es que se perdió la respuesta.
        if let Some(Answer { msg_id, body, .. }) = answer_to(&self.answers, from, signal.msg_id) {
            self.common.send(record, route, *msg_id, body);
        }
    }

    fn friend_envelope(&mut self, from: DeviceId, data: &[u8], route: Route) {
        let Some((via, signal)) = self.friends.open(from, data) else {
            return log::debug!("sobre descartado de un equipo presentado");
        };
        if self.guard.accept(from, &signal, self.common.world.unix_ms()) {
            return self.friend_signal(via, from, signal, route);
        }
        let friend = self.friends.get(via, from);
        let answer = answer_to(&self.answers, from, signal.msg_id);
        if let (Some(friend), Some(Answer { msg_id, body, .. })) = (friend, answer) {
            self.common.send(&friend.record, route, *msg_id, body);
        }
    }

    /// De un presentado solo se atiende lo que hace falta para encender el PC que lo presentó, y
    /// en un solo sentido: el celular pregunta y pide, y el ayudante contesta.
    fn friend_signal(&mut self, via: DeviceId, from: DeviceId, signal: Signal, route: Route) {
        let Some(friend) = self.friends.get_mut(via, from) else { return };
        if let Route::Udp { remote, .. } = route {
            friend.heard_from = Some(remote);
        }
        let Signal { ts_ms, msg_id, body } = signal;
        let helper = self.common.kind == DeviceKind::Watcher;
        match body {
            SignalBody::Probe if helper => {
                let state = self.common.host_state();
                self.common.reply(&friend.record, route, &SignalBody::ProbeAck { probe: msg_id, state });
            }
            SignalBody::Wake { target, .. } if helper && target == via => self.pass_on(from, msg_id, body),
            SignalBody::ProbeAck { probe, mut state } if !helper => {
                // Con las horas tan distintas, rechazará lo que se le pida.
                state.wake_ready &= ts_ms.abs_diff(self.common.world.unix_ms()) <= MAX_CLOCK_SKEW_MS;
                self.friends.probe_answered(from, probe, state, route, &mut self.common);
            }
            SignalBody::WakeAck { request, .. } if !helper => {
                self.answered(from, request);
                self.pass_on(from, msg_id, body);
            }
            _ => log::debug!("un equipo presentado no puede pedir eso"),
        }
    }

    fn signal_received(&mut self, from: DeviceId, signal: Signal, route: Route, now: Instant) {
        let Some(peer) = self.peers.get_mut(&from) else { return };
        let common = &mut self.common;
        let Signal { ts_ms, msg_id, body } = signal;
        if common.is_pc() && is_helper(peer) && !is_for_helpers(&body) {
            if let SignalBody::Hello(SessionOffer { session, .. }) = body {
                let reason = RejectReason::Disabled;
                common.reply(&peer.record, route, &SignalBody::Reject { session, reason });
            }
            return log::debug!("un ayudante no puede pedir eso");
        }
        match body {
            SignalBody::Probe => {
                let state = common.host_state();
                common.reply(&peer.record, route, &SignalBody::ProbeAck { probe: msg_id, state });
            }
            SignalBody::ProbeAck { probe, state } => peer.probe_answered(probe, state, route, common),
            SignalBody::Hello(offer) if common.is_pc() => {
                let new = peer.greeted(offer, ts_ms, route, now, common);
                self.requests.retain(|r| r.to.id != from || !matches!(r.body, SignalBody::Call { .. }));
                if new {
                    // Si la nube no lo dejaba entrar, sabrá que este PC sí cuenta con él.
                    peer.passing.repeat();
                    self.hand_pass(from, Reason::Change, now);
                }
            }
            SignalBody::Hello(_) => {}
            SignalBody::Welcome(answer) => peer.welcomed(answer, route, now, common),
            SignalBody::Reject { session, reason } => peer.rejected(session, reason, now, common),
            SignalBody::Candidate { session, candidate } => {
                peer.remote_candidate(session, candidate, now, common);
            }
            SignalBody::Call { .. } => {
                self.acknowledge(from, msg_id, SignalBody::CallAck { call: msg_id }, route);
                self.pass_on(from, msg_id, body);
            }
            SignalBody::CallAck { call } => self.answered(from, call),
            SignalBody::PowerAck { request, .. } | SignalBody::WakeAck { request, .. } => {
                self.answered(from, request);
                self.pass_on(from, msg_id, body);
            }
            SignalBody::Power { .. } | SignalBody::CancelPower => {
                if peer.is_last_order(ts_ms) {
                    self.pass_on(from, msg_id, body);
                }
            }
            SignalBody::Wake { .. } => self.pass_on(from, msg_id, body),
            SignalBody::Introduce { friends } if !common.is_pc() => {
                if peer.telling.is_fresh(ts_ms) {
                    self.acknowledge(from, msg_id, SignalBody::IntroduceAck { request: msg_id }, route);
                    self.introduced(from, friends);
                }
            }
            SignalBody::Here { kind, name, addrs } if common.is_pc() => {
                if peer.telling.is_fresh(ts_ms) {
                    self.acknowledge(from, msg_id, SignalBody::IntroduceAck { request: msg_id }, route);
                    self.is_here(from, (kind, name, addrs), now);
                }
            }
            SignalBody::Pass { cloud_url, pass } if peer.record.kind == DeviceKind::Pc => {
                if !is_pass(&peer.record.public_key, common.me, &pass) {
                    return log::warn!("llegó un pase para la nube que no firmó ese PC");
                }
                let recent = self.guard.is_recent(ts_ms, common.world.unix_ms());
                peer.may_enter(&pass, cloud_url, (ts_ms, recent), common);
                self.acknowledge(from, msg_id, SignalBody::IntroduceAck { request: msg_id }, route);
            }
            SignalBody::Alert(Alert { key, .. }) | SignalBody::AlertGone { key } if common.is_pc() => {
                self.acknowledge(from, msg_id, SignalBody::IntroduceAck { request: msg_id }, route);
                if self.is_last_alert(from, key, ts_ms) {
                    self.pass_on(from, msg_id, body);
                }
            }
            SignalBody::Introduce { .. } | SignalBody::Here { .. } | SignalBody::Pass { .. } => {}
            SignalBody::Alert(_) | SignalBody::AlertGone { .. } => {}
            SignalBody::IntroduceAck { request } => {
                let asked = |r: &&Request| (r.to.id, r.msg_id) == (from, request) && !r.answered;
                match self.requests.iter().find(asked).map(|r| r.body.clone()) {
                    Some(news @ (SignalBody::Introduce { .. } | SignalBody::Here { .. })) => {
                        peer.telling.confirmed(news);
                    }
                    Some(news @ SignalBody::Pass { .. }) => peer.passing.confirmed(news),
                    Some(SignalBody::Alert(Alert { key, .. }) | SignalBody::AlertGone { key }) => {
                        common.world.emit(Event::Alerted { peer: from, key, ok: true });
                    }
                    _ => {}
                }
                self.answered(from, request);
            }
            SignalBody::Farewell { .. } => {
                common.world.emit(Event::Signal { peer: from, msg_id, body });
                peer.finish(DisconnectReason::Remote, now, common);
            }
            SignalBody::Unpair => {
                self.remove(from, now);
                self.common.world.emit(Event::PeerGone { peer: from, via: None });
            }
        }
    }

    fn pass_on(&mut self, peer: DeviceId, msg_id: u64, body: SignalBody) {
        self.common.world.emit(Event::Signal { peer, msg_id, body });
    }

    /// Falso si se quedó por el camino mientras llegaba otra posterior con la misma clave: enseñaría algo que en el
    /// celular ya no está, o que ya dice otra cosa.
    fn is_last_alert(&mut self, from: DeviceId, key: u64, sent_ms: u64) -> bool {
        if let Some((.., last_ms)) =
            self.alerted.iter_mut().find(|(id, known, _)| (*id, *known) == (from, key))
        {
            return in_order(last_ms, sent_ms);
        }
        if self.alerted.len() == MAX_ALERTED {
            self.alerted.pop_front();
        }
        self.alerted.push_back((from, key, sent_ms));
        true
    }

    fn answered(&mut self, from: DeviceId, request: u64) {
        let mine = self.requests.iter_mut().filter(|r| (r.to.id, r.msg_id) == (from, request));
        mine.for_each(|r| r.answered = true);
    }

    // --- Tiempo

    /// Hace lo que toque y devuelve cuándo hay que volver, si es que hay algo pendiente.
    pub fn advance(&mut self, now: Instant) -> Option<Instant> {
        self.follow_network(now);
        for group in std::mem::take(&mut self.common.left_clouds) {
            self.left_cloud(group);
        }
        if std::mem::take(&mut self.common.records_changed) {
            self.tell_everyone(now);
        }
        let mut wake = self.insist(now);
        for peer in self.peers.values_mut() {
            wake.at(peer.advance(now, &mut self.common).0);
        }
        wake.at(self.friends.advance(now, &mut self.common).0);
        wake.at(self.repeat_requests(now).0);
        wake.at(self.door.advance(now, &mut self.common).0);
        wake.at(self.join.advance(now, &mut self.common).0);
        wake.at(self.advance_stun(now));
        if self.common.moved || self.common.records_changed || !self.common.left_clouds.is_empty() {
            wake.at(now);
        }
        wake.0
    }

    fn repeat_requests(&mut self, now: Instant) -> Wake {
        let mut wake = Wake::default();
        for request in &mut self.requests {
            if !request.answered && now >= repeat_at(request.started, request.sent) {
                let (id, via) = (request.to.id, request.to.via);
                let at: Vec<_> = match via.and_then(|via| self.friends.get(via, id)) {
                    Some(friend) => friend.heard_from.into_iter().collect(),
                    None => self.peers.get(&id).map(|peer| peer.whereabouts(now)).unwrap_or_default(),
                };
                let Request { to, msg_id, body, .. } = &*request;
                if alert_key(body).is_some() {
                    let near = at.iter().chain(&to.known_addrs).any(|addr| self.common.is_near(addr.ip()));
                    self.common.send_by(to, at, alert_reach(request.sent, near), *msg_id, body);
                } else {
                    self.common.send_everywhere(to, at, *msg_id, body);
                }
                request.sent += 1;
            }
            wake.at(request.until);
            if !request.answered {
                wake.at(repeat_at(request.started, request.sent));
            }
        }
        self.requests.retain(|request| {
            let expired = now >= request.until;
            let idle = self.peers.get(&request.to.id).is_some_and(Peer::is_idle);
            if expired && idle && matches!(request.body, SignalBody::Call { .. }) {
                let reason = DisconnectReason::Unreachable;
                self.common.world.emit(Event::Disconnected { peer: request.to.id, reason });
            }
            if let (true, false, Some(key)) = (expired, request.answered, alert_key(&request.body)) {
                self.common.world.emit(Event::Alerted { peer: request.to.id, key, ok: false });
                if let Some(peer) = self.peers.get_mut(&request.to.id) {
                    peer.lost_alert = true;
                }
            }
            // Una llamada atendida sigue en espera hasta que el celular conecte.
            !expired && (!request.answered || matches!(request.body, SignalBody::Call { .. }))
        });
        wake
    }
}

fn answer_to(answers: &VecDeque<Answer>, to: DeviceId, request: u64) -> Option<&Answer> {
    answers.iter().find(|answer| (answer.to, answer.request) == (to, request))
}

/// Si el nuevo deja sin sentido a otro que aún se está repitiendo.
fn replaces(new: &SignalBody, old: &SignalBody) -> bool {
    use SignalBody::*;
    match new {
        Call { .. } | Introduce { .. } | Here { .. } | Pass { .. } => discriminant(new) == discriminant(old),
        Power { .. } | CancelPower => matches!(old, Power { .. } | CancelPower),
        // De cada notificación solo importa lo último: lo que dice ahora, o que ya no está.
        Alert(_) | AlertGone { .. } => alert_key(new) == alert_key(old),
        _ => false,
    }
}

/// La clave, si se trata de una notificación del celular.
fn alert_key(body: &SignalBody) -> Option<u64> {
    match body {
        SignalBody::Alert(Alert { key, .. }) | SignalBody::AlertGone { key } => Some(*key),
        _ => None,
    }
}

fn is_helper(peer: &Peer) -> bool {
    peer.record.kind == DeviceKind::Watcher
}

/// Lo único que un PC atiende de un ayudante. Es un equipo que se deja encendido y a la vista de
/// cualquiera: si cae en malas manos, no debe servir para manejar el PC.
fn is_for_helpers(body: &SignalBody) -> bool {
    use SignalBody::*;
    matches!(
        body,
        Probe
            | ProbeAck { .. }
            | WakeAck { .. }
            | Farewell { .. }
            | Unpair
            | IntroduceAck { .. }
            | Here { .. }
    )
}
