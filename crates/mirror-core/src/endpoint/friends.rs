//! Los equipos que un PC presenta entre sí: un celular y el ayudante que se queda en casa para
//! encenderlo. Con la clave que les da se hablan aunque el PC esté apagado.
//!
//! No están emparejados y no tienen sesiones. Van aparte de los que sí lo están para que nunca se
//! les atienda como a ellos.

use super::common::{is_reachable, Common, Reach, World};
use super::signals::{Probe, Route, Wake};
use crate::api::{Event, PeerRecord, Reachability};
use crate::crypto::open;
use crate::identity::Identity;
use crate::net::interfaces::is_private;
use crate::pairing::clean_name;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind};
use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// Lo que se espera a volver a contarle algo a quien no contestó; se duplica cada vez.
const FIRST_WAIT: Duration = Duration::from_secs(60);
const MAX_DOUBLINGS: u32 = 6;

/// A quién se le presenta cada uno. Dos celulares, o dos ayudantes, no tienen nada que pedirse.
pub(super) fn counterpart(kind: DeviceKind) -> Option<DeviceKind> {
    match kind {
        DeviceKind::Phone => Some(DeviceKind::Watcher),
        DeviceKind::Watcher => Some(DeviceKind::Phone),
        DeviceKind::Pc => None,
    }
}

/// Lo que el PC de `identity` le cuenta a `to` de los demás emparejados.
pub(super) fn introduction<'a>(
    to: &PeerRecord,
    all: impl Iterator<Item = &'a PeerRecord> + Clone,
    identity: &Identity,
) -> Vec<Friend> {
    let recent = |kind| {
        let mut found: Vec<_> = all.clone().filter(|record| record.kind == kind).collect();
        found.sort_by_key(|record| (Reverse(record.paired_at_ms), record.id));
        found.truncate(MAX_FRIENDS);
        found
    };
    let Some(kind) = counterpart(to.kind) else { return Vec::new() };
    // Quien no cabe en la lista de los otros tampoco los ve a ellos: contaría con un ayudante
    // que no le va a hacer caso.
    if recent(to.kind).iter().all(|record| record.id != to.id) {
        return Vec::new();
    }
    let friend = |record: &PeerRecord| {
        // Un celular se presenta sin direcciones: el ayudante contesta por donde le hablen.
        let is_helper = record.kind == DeviceKind::Watcher;
        Friend {
            id: record.id,
            kind: record.kind,
            name: record.name[..record.name.floor_char_boundary(MAX_FRIEND_NAME_LEN)].to_owned(),
            public_key: record.public_key,
            pair_key: identity.friend_key(to.id, record.id),
            addrs: at_home(record.known_addrs.iter().copied().filter(|_| is_helper)),
        }
    };
    recent(kind).into_iter().map(friend).collect()
}

/// Lo que un celular o un ayudante le cuenta de sí mismo al PC.
pub(super) fn who_i_am<W>(common: &Common<W>) -> SignalBody {
    // Las de IPv6 cambian solas, y en una casa siempre hay de las otras.
    let ips = common.interfaces.iter().map(|i| i.ip).filter(|ip| ip.is_ipv4() && is_private(*ip));
    let is_helper = common.kind == DeviceKind::Watcher;
    SignalBody::Here {
        kind: common.kind,
        name: clean_name(&common.name, "Celular"),
        addrs: at_home(ips.filter(|_| is_helper).map(|ip| SocketAddr::new(ip, common.port))),
    }
}

/// Direcciones que sirven dentro de casa, las que caben en una presentación.
pub(super) fn at_home(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let useful = addrs.into_iter().filter(|addr| is_reachable(*addr) && is_private(addr.ip()));
    useful.take(MAX_FRIEND_ADDRS).collect()
}

/// Lo que se guarda de quien presentó `via`.
pub(super) fn record_of(friend: Friend, via: DeviceId, now_ms: u64) -> PeerRecord {
    let Friend { id, kind, name, public_key, pair_key, addrs } = friend;
    PeerRecord {
        id,
        kind,
        name: clean_name(&name, if kind == DeviceKind::Watcher { "Ayudante" } else { "Celular" }),
        public_key,
        pair_key,
        paired_at_ms: now_ms,
        known_addrs: at_home(addrs),
        macs: Vec::new(),
        cloud_url: None,
        cloud_pass: None,
        via: Some(via),
    }
}

pub(super) struct Introduced {
    pub record: PeerRecord,
    /// Desde dónde habló la última vez.
    pub heard_from: Option<SocketAddr>,
}

/// Los presentados que conoce este equipo.
#[derive(Default)]
pub(super) struct Friends {
    /// Por quién los presentó y quiénes son.
    all: BTreeMap<(DeviceId, DeviceId), Introduced>,
    probes: BTreeMap<DeviceId, Probe>,
}

impl Friends {
    pub fn get(&self, via: DeviceId, id: DeviceId) -> Option<&Introduced> {
        self.all.get(&(via, id))
    }

    pub fn get_mut(&mut self, via: DeviceId, id: DeviceId) -> Option<&mut Introduced> {
        self.all.get_mut(&(via, id))
    }

    /// El mismo equipo, una vez por cada PC que lo presentó.
    pub fn with_id(&self, id: DeviceId) -> impl Iterator<Item = &Introduced> {
        self.all.values().filter(move |friend| friend.record.id == id)
    }

    pub fn records(&self) -> impl Iterator<Item = &PeerRecord> {
        self.all.values().map(|friend| &friend.record)
    }

    /// Los que presentó un PC.
    pub fn from(&self, via: DeviceId) -> impl Iterator<Item = &PeerRecord> {
        self.records().filter(move |record| record.via == Some(via))
    }

    /// Devuelve si cambió algo que haya que guardar.
    pub fn set(&mut self, record: PeerRecord) -> bool {
        let Some(via) = record.via else { return false };
        match self.all.entry((via, record.id)) {
            Entry::Vacant(place) => {
                place.insert(Introduced { record, heard_from: None });
                true
            }
            Entry::Occupied(mut place) => {
                let known = &mut place.get_mut().record;
                let record = PeerRecord { paired_at_ms: known.paired_at_ms, ..record };
                let facts = |r: &PeerRecord| (r.name.clone(), r.pair_key, r.known_addrs.clone());
                let changed = facts(known) != facts(&record);
                *known = record;
                changed
            }
        }
    }

    pub fn remove(&mut self, via: DeviceId, id: DeviceId) {
        self.all.remove(&(via, id));
    }

    /// Descifra un sobre que dice venir de `from`, y cuenta qué PC lo presentó.
    pub fn open(&self, from: DeviceId, envelope: &[u8]) -> Option<(DeviceId, Signal)> {
        self.with_id(from).find_map(|friend| {
            let signal = open(&friend.record.pair_key, envelope).ok()?;
            Some((friend.record.via?, signal))
        })
    }

    // --- Preguntar si está

    pub fn probe(&mut self, id: DeviceId, now: Instant) {
        self.probes.entry(id).or_insert(Probe::new(now));
    }

    pub fn probe_answered<W: World>(
        &mut self,
        id: DeviceId,
        probe: u64,
        state: HostState,
        route: Route,
        common: &mut Common<W>,
    ) {
        if self.probes.get(&id).is_some_and(|asked| asked.is_answer(probe)) {
            self.probes.remove(&id);
            let reachable = common.reachability(route);
            common.world.emit(Event::Presence { peer: id, reachable, state: Some(state) });
        }
    }

    pub fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) -> Wake {
        let mut wake = Wake::default();
        let Self { all, probes } = self;
        probes.retain(|id, probe| {
            if probe.is_over(now) {
                let reachable = Reachability::None;
                common.world.emit(Event::Presence { peer: *id, reachable, state: None });
                return false;
            }
            if probe.is_due(now) {
                let reach = Reach { cloud: true, every_port: false };
                let ask = |friend: &Introduced| {
                    common.ask_everywhere(&friend.record, friend.heard_from, reach, &SignalBody::Probe)
                };
                let same = all.values().filter(|friend| friend.record.id == *id);
                probe.asked(same.flat_map(ask).collect::<Vec<_>>());
            }
            wake.at(probe.wake());
            true
        });
        wake
    }
}

/// Por dónde se empieza con un equipo de tipo `kind`. Entre un PC y un celular sin ayudantes no hay nada
/// que contar, y los dos lo dan por sabido: decirlo en cada arranque y en cada cambio de red despertaría
/// a un celular dormido, o lo tendría buscando a un PC apagado. Si a este celular ya le presentaron a
/// alguien (`introduced`), sí se presenta él: quizá lo olvidaron mientras no estaba, y el PC contesta con
/// la lista de ahora.
pub(super) fn first_telling<W>(common: &Common<W>, kind: DeviceKind, introduced: bool) -> Telling {
    let known = match (common.kind, kind) {
        (DeviceKind::Pc, DeviceKind::Phone) => Some(SignalBody::Introduce { friends: Vec::new() }),
        (DeviceKind::Phone, _) if !introduced => Some(who_i_am(common)),
        _ => None,
    };
    Telling { known, ..Telling::default() }
}

/// Por qué contarle algo ahora a un equipo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    /// Cambió algo, o quizá ahora sí se le alcance.
    Change,
    /// Llegó algo suyo.
    Heard,
    /// Pasó el tiempo y sigue sin confirmarlo.
    Late,
}

/// Lo que hay que contarle a un equipo emparejado hasta que lo confirme: el PC, a quién presenta y el pase
/// para su nube; los demás, quiénes son ellos. No se guarda en disco: al arrancar se cuenta otra vez, salvo
/// que no haya ayudantes ([`first_telling`]).
#[derive(Default)]
pub(super) struct Telling {
    /// Lo último que confirmó.
    known: Option<SignalBody>,
    /// Cuándo insistir si no contesta; vacío si ya lo sabe.
    pub again_at: Option<Instant>,
    tries: u32,
    /// Dio señales de vida desde el último intento a ciegas. Si aun así no lo confirma, será que
    /// no lo entiende: insistir enseguida no sirve.
    alive: bool,
    /// Hora, en su reloj, de lo último que contó él.
    heard_ms: u64,
}

impl Telling {
    /// Si toca contárselo ya. Cuando lo es, cuenta como un intento.
    pub fn is_due(&mut self, news: &SignalBody, reason: Reason, now: Instant) -> bool {
        if self.known.as_ref() == Some(news) {
            return false;
        }
        let appeared = reason == Reason::Heard && !std::mem::replace(&mut self.alive, true);
        let hurry = reason == Reason::Change || appeared;
        if !hurry && self.again_at.is_some_and(|at| now < at) {
            return false;
        }
        self.alive &= reason == Reason::Heard;
        if hurry {
            self.tries = 0;
        }
        // Mientras no conteste, no se sabe con qué se quedó.
        self.known = None;
        self.again_at = Some(now + FIRST_WAIT * 2u32.pow(self.tries.min(MAX_DOUBLINGS)));
        self.tries += 1;
        true
    }

    pub fn confirmed(&mut self, news: SignalBody) {
        (self.known, self.again_at, self.tries) = (Some(news), None, 0);
    }

    /// Hay que volver a contárselo aunque no haya cambiado.
    pub fn repeat(&mut self) {
        self.known = None;
    }

    /// Si lo que cuenta él es más reciente que lo anterior: lo que se retrasa por el camino no
    /// debe deshacer lo que llegó después.
    pub fn is_fresh(&mut self, sent_ms: u64) -> bool {
        let fresh = sent_ms >= self.heard_ms;
        self.heard_ms = self.heard_ms.max(sent_ms);
        fresh
    }
}
