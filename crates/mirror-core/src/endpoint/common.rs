//! Lo que todos los equipos emparejados comparten: quién es este equipo, qué
//! direcciones tiene y cómo se habla con el exterior.

use super::signals::Route;
use crate::api::{Event, PathInfo, PeerRecord, Reachability};
use crate::cloud::CloudAccess;
use crate::crypto::{random, seal};
use crate::net::interfaces::{is_private, Interface};
use crate::pairing::Digits;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mirror_proto::cloud::{CloudUp, MemberPresence};
use mirror_proto::ipc::PathKind;
use mirror_proto::session::CtlMsg;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind, PC_PORT, PC_PORTS, PHONE_PORT};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

/// Candidatos de cada familia que caben en un saludo.
const MAX_CANDIDATES: usize = 8;

/// El exterior. En las pruebas es una red simulada con su propio reloj.
pub(super) trait World {
    fn send(&mut self, from: Option<IpAddr>, to: SocketAddr, data: &[u8]);
    fn emit(&mut self, event: Event);
    fn unix_ms(&self) -> u64;
    /// Direcciones de este equipo, la preferida primero.
    fn interfaces(&mut self) -> Vec<Interface>;
    /// Abre, cambia o cierra el enlace con el grupo de un PC en la nube. Devuelve si cerró
    /// el que había.
    fn set_cloud(&mut self, group: DeviceId, access: Option<CloudAccess>) -> bool;
    /// No hace nada si no hay enlace con ese grupo.
    fn cloud_send(&mut self, group: DeviceId, up: CloudUp);
    /// Rehace los enlaces con la nube: cambió la red.
    fn rejoin_clouds(&mut self);
    /// Comprueba que los enlaces siguen vivos y pregunta quién hay, sin rehacer los que contesten.
    fn check_clouds(&mut self);
    /// El PC de ese grupo cuenta con este equipo: si la nube no lo dejaba entrar, que lo intente ya.
    fn welcomed_to(&mut self, group: DeviceId);
    /// Pide el puerto al router, otra vez si ya lo tenía, o lo devuelve.
    fn map_port(&mut self, open: bool);
    /// Averigua las direcciones de los servidores STUN. Responde más tarde.
    fn find_stun(&mut self);
    /// Las cifras con las que un celular se une de cerca.
    fn digits(&mut self) -> Digits {
        Digits::random()
    }
}

pub(super) struct Common<W> {
    pub world: W,
    pub me: DeviceId,
    pub kind: DeviceKind,
    pub name: String,
    pub app_version: String,
    pub port: u16,
    pub loopback_only: bool,
    pub lan_only: bool,
    pub cloud_url: Option<String>,
    pub state: Option<HostState>,
    pub interfaces: Vec<Interface>,
    /// Las direcciones cambiaron y aún no se ha hecho nada al respecto.
    pub moved: bool,
    /// Cómo nos ve internet, y a través de qué dirección propia.
    pub reflexive: Option<(SocketAddr, IpAddr)>,
    /// Puerto abierto en el router.
    pub mapped: Option<SocketAddr>,
    /// Grupos de la nube cuyo enlace se cerró, y aún no se ha contado.
    pub left_clouds: Vec<DeviceId>,
    /// Grupos de la nube con conexión y quién hay en cada uno.
    pub clouds: BTreeMap<DeviceId, Vec<MemberPresence>>,
    /// Cambió lo que se sabe de algún equipo: quizá haya que presentarlo de nuevo.
    pub records_changed: bool,
}

/// Por dónde se pregunta, además de por las direcciones que se conocen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Reach {
    /// Por la nube. Preguntar se repite cada pocos segundos, y allí cada mensaje se paga.
    pub cloud: bool,
    /// En casa, por todos los puertos en los que puede escuchar un PC, y no solo por el que se le conoce.
    pub every_port: bool,
}

impl<W: World> Common<W> {
    pub fn is_pc(&self) -> bool {
        self.kind == DeviceKind::Pc
    }

    /// Sin nube, STUN ni router: por elección del usuario o en pruebas.
    pub fn stays_home(&self) -> bool {
        self.lan_only || self.loopback_only
    }

    // --- Mensajes

    pub fn send(&mut self, to: &PeerRecord, route: Route, msg_id: u64, body: &SignalBody) {
        let signal = Signal { ts_ms: self.world.unix_ms(), msg_id, body: body.clone() };
        let envelope = seal(&to.pair_key, self.me, to.id, &signal);
        match route {
            Route::Udp { local, remote } => self.world.send(self.own(local), remote, &envelope),
            Route::Cloud => {
                let up = CloudUp::Send { to: to.id, d: URL_SAFE_NO_PAD.encode(envelope) };
                self.world.cloud_send(self.group_of(to), up);
            }
        }
    }

    /// Por qué grupo de la nube se le habla. Cada PC es uno: el propio, el del PC con el que se habla o el del
    /// que presentó al otro equipo.
    fn group_of(&self, to: &PeerRecord) -> DeviceId {
        if self.is_pc() {
            self.me
        } else {
            to.via.unwrap_or(to.id)
        }
    }

    pub fn reply(&mut self, to: &PeerRecord, route: Route, body: &SignalBody) {
        self.send(to, route, new_id(), body);
    }

    /// Envía por todas las vías con el mismo número: quien lo reciba varias veces lo
    /// atiende una sola. `at`: dónde está ahora, si se sabe.
    pub fn send_everywhere(
        &mut self,
        to: &PeerRecord,
        at: impl IntoIterator<Item = SocketAddr>,
        msg_id: u64,
        body: &SignalBody,
    ) {
        self.send_by(to, at, Reach { cloud: true, every_port: false }, msg_id, body);
    }

    /// Lo mismo, solo por donde diga `reach`.
    pub fn send_by(
        &mut self,
        to: &PeerRecord,
        at: impl IntoIterator<Item = SocketAddr>,
        reach: Reach,
        msg_id: u64,
        body: &SignalBody,
    ) {
        let routes = self.routes(to, at, reach);
        routes.into_iter().for_each(|route| self.send(to, route, msg_id, body));
    }

    /// Pregunta por todas las vías, con un número distinto en cada una para que contesten
    /// a todas: no se sabe cuál funciona de vuelta. Devuelve los números.
    pub fn ask_everywhere(
        &mut self,
        to: &PeerRecord,
        at: impl IntoIterator<Item = SocketAddr>,
        reach: Reach,
        body: &SignalBody,
    ) -> Vec<u64> {
        let routes = self.routes(to, at, reach);
        let ask = |route| {
            let msg_id = new_id();
            self.send(to, route, msg_id, body);
            msg_id
        };
        routes.into_iter().map(ask).collect()
    }

    fn routes(&self, to: &PeerRecord, at: impl IntoIterator<Item = SocketAddr>, reach: Reach) -> Vec<Route> {
        let mut remotes: Vec<SocketAddr> = Vec::new();
        for addr in at.into_iter().chain(to.known_addrs.iter().copied()) {
            let allowed = is_reachable(addr) && (!self.lan_only || is_private(addr.ip()));
            if allowed && !remotes.contains(&addr) {
                remotes.push(addr);
            }
        }
        // El puerto en el que escucha: el de siempre o el último que tuvo en esta red.
        let is_pc = to.kind == DeviceKind::Pc;
        let last = remotes.iter().find(|addr| is_private(addr.ip())).map(|addr| addr.port());
        let others = PC_PORTS.into_iter().filter(|_| is_pc && reach.every_port);
        let mut ports = vec![if is_pc { PC_PORT } else { PHONE_PORT }];
        for port in last.into_iter().chain(others) {
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
        let known = remotes.into_iter().map(|remote| Route::Udp { local: None, remote });
        let to_all = self.interfaces.iter().filter_map(|i| Some((i.ip, i.broadcast?)));
        let broadcasts = to_all.flat_map(|(ip, all)| {
            let to = move |port: &u16| SocketAddr::new(all.into(), *port);
            ports.iter().map(move |port| Route::Udp { local: Some(ip), remote: to(port) })
        });
        // A quien la nube da por ausente no le entregaría nada, y avisa en cuanto vuelve.
        let mut members = self.clouds.get(&self.group_of(to)).into_iter().flatten();
        let absent = members.any(|member| member.id == to.id && !member.online);
        known.chain(broadcasts).chain((reach.cloud && !absent).then_some(Route::Cloud)).collect()
    }

    // --- Direcciones

    /// La dirección local por la que responder, o `None` para que elija el sistema: lo
    /// enviado a toda la red llega a una que no es de nadie.
    pub fn own(&self, ip: Option<IpAddr>) -> Option<IpAddr> {
        ip.filter(|ip| self.interfaces.iter().any(|i| i.ip == *ip))
    }

    /// Vuelve a leer las direcciones del equipo.
    pub fn refresh_interfaces(&mut self) {
        let fresh = self.world.interfaces();
        // Las de IPv6 cambian solas cada cierto tiempo, y no son las que abre el router.
        let v4 = |all: &[Interface]| {
            let mut ips: Vec<_> = all.iter().map(|i| i.ip).filter(IpAddr::is_ipv4).collect();
            ips.sort();
            ips
        };
        self.moved |= v4(&fresh) != v4(&self.interfaces);
        self.interfaces = fresh;
    }

    /// Direcciones propias que se anuncian al otro equipo, con la dirección local de la
    /// que parte cada una.
    pub fn candidates(&self) -> Vec<(IceCandidate, SocketAddr)> {
        let mut all = Vec::new();
        for v4 in [true, false] {
            let own = self.interfaces.iter().filter(|i| i.ip.is_ipv4() == v4).take(MAX_CANDIDATES - 2);
            all.extend(own.map(|i| self.host(i.ip)));
        }
        let first = self.interfaces.iter().map(|i| i.ip).find(IpAddr::is_ipv4);
        let exit = self.reflexive.map(|(_, exit)| exit).or(first);
        if let (Some(addr), Some(exit)) = (self.mapped, exit) {
            all.push(self.public(addr, CandidateKind::Mapped, exit));
        }
        if let Some((addr, exit)) = self.reflexive.filter(|(addr, _)| Some(*addr) != self.mapped) {
            all.push(self.public(addr, CandidateKind::Reflexive, exit));
        }
        all
    }

    pub fn host(&self, ip: IpAddr) -> (IceCandidate, SocketAddr) {
        let addr = SocketAddr::new(ip, self.port);
        (IceCandidate { addr, kind: CandidateKind::Host }, addr)
    }

    pub fn public(&self, addr: SocketAddr, kind: CandidateKind, exit: IpAddr) -> (IceCandidate, SocketAddr) {
        (IceCandidate { addr, kind }, SocketAddr::new(exit, self.port))
    }

    /// Si está en nuestra misma red o en este equipo.
    pub fn is_near(&self, ip: IpAddr) -> bool {
        ip.is_loopback() || self.interfaces.iter().any(|i| i.is_neighbor(ip))
    }

    /// Por dónde se llega a quien contestó por `route`.
    pub fn reachability(&self, route: Route) -> Reachability {
        match route {
            Route::Udp { remote, .. } if self.is_near(remote.ip()) => Reachability::Local,
            _ => Reachability::Cloud,
        }
    }

    pub fn path(&self, local: SocketAddr, remote: SocketAddr) -> PathInfo {
        let kind = if self.is_near(remote.ip()) { PathKind::Local } else { PathKind::Direct };
        PathInfo { kind, remote, local_ip: Some(local.ip()) }
    }

    // --- Presentación

    pub fn macs(&self) -> Vec<[u8; 6]> {
        // Una lista vacía también dice algo: que apagado no se le podría despertar por la red.
        self.state.as_ref().map(|state| state.macs.clone()).unwrap_or_else(|| {
            let mut macs: Vec<_> = self.interfaces.iter().filter_map(|i| i.mac).collect();
            macs.dedup();
            macs
        })
    }

    pub fn host_state(&self) -> HostState {
        self.state.clone().unwrap_or_else(|| HostState {
            kind: self.kind,
            name: self.name.clone(),
            app_version: self.app_version.clone(),
            user_session: false,
            locked: false,
            busy: false,
            macs: self.macs(),
            wake_ready: false,
            remote_ready: false,
            codecs: Vec::new(),
        })
    }

    pub fn remember(&self) -> CtlMsg {
        CtlMsg::Remember { name: self.name.clone(), macs: self.macs(), cloud_url: self.cloud_url.clone() }
    }

    /// El celular mantiene un enlace por cada PC que tenga dirección de nube.
    pub fn follow_cloud(&mut self, record: &PeerRecord) {
        if !self.is_pc() && record.kind == DeviceKind::Pc {
            let pass = record.cloud_pass.clone().map(|pass| (record.public_key, pass));
            self.set_cloud(record.id, record.cloud_url.clone().map(|url| CloudAccess { url, pass }));
        }
    }

    pub fn set_cloud(&mut self, group: DeviceId, access: Option<CloudAccess>) {
        if self.world.set_cloud(group, access.filter(|_| !self.lan_only)) {
            self.left_clouds.push(group);
        }
    }
}

pub(super) fn new_id() -> u64 {
    u64::from_le_bytes(random())
}

/// Descarta direcciones que no llevan a ningún equipo.
pub(super) fn is_reachable(addr: SocketAddr) -> bool {
    addr.port() != 0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast()
}
