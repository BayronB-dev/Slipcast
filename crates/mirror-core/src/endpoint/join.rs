//! Un celular que quiere unirse a un PC: busca los que hay cerca, elige uno o lee su código, e insiste
//! hasta que le contestan. Del acuerdo en sí se ocupa [`crate::pairing`].
//!
//! Solo escribe a vecinos y solo a ellos les hace caso: un código enviado por un chat no puede llevarlo
//! al PC de un desconocido. La excepción es la invitación que llega por el cable.
#![forbid(unsafe_code)]

use super::common::{is_reachable, Common, World};
use super::signals::{repeat_at, Wake};
use crate::api::{Event, NearPc, PairingError, PeerRecord};
use crate::crypto::random;
use crate::identity::Identity;
use crate::pairing::{clean_name, digest_of, Digits, Joiner, JoinerStep, Partner};
use mirror_proto::decode;
use mirror_proto::pairing::*;
use mirror_proto::PC_PORTS;
use std::collections::VecDeque;
use std::mem::replace;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

/// Cada cuánto pregunta quién hay, y lo que tarda en dar por ido a un PC que calla.
const SEEK_EVERY: Duration = Duration::from_secs(1);
const GONE_AFTER: Duration = Duration::from_millis(3_500);
/// Mientras no aparece ninguno se pregunta en todos los puertos en los que puede escuchar un PC. Después, solo en
/// los de quienes contestaron, y una de cada tantas veces en todos, por si llega otro.
const LOOK_AROUND: u32 = 5;
/// Una búsqueda, o un intento, que nadie termina.
const LONGEST: Duration = Duration::from_secs(600);
/// Los que caben en la lista. En una casa no hay más; si los hay, alguien se los inventa.
const MAX_NEAR: usize = 16;
/// Lo que se espera a un PC que no da señales. Menos que `door::SILENCE_ASKED`.
const PATIENCE: Duration = Duration::from_secs(10);
/// Lo mismo si el código es de otra red. No es inmediato porque el PC pudo cambiar de dirección, y
/// entonces oye lo que se envía a todos.
const PATIENCE_ELSEWHERE: Duration = Duration::from_secs(3);
/// Cada cuánto se insiste cuando el PC ya pidió esperar.
const CALM: Duration = Duration::from_secs(1);
const MAX_ADDRESSES: usize = 8;
/// Repeticiones de las que se recuerda cuándo salieron: más de las que hace en [`PATIENCE`].
const MAX_SENT: usize = 16;

#[derive(Default)]
pub(super) struct Join {
    search: Option<Search>,
    attempt: Option<Attempt>,
}

struct Search {
    tag: [u8; 8],
    asked: u32,
    next: Instant,
    until: Instant,
    found: Vec<Found>,
}

struct Found {
    door: PairSession,
    pc: NearPc,
    heard: Instant,
}

struct Attempt {
    joiner: Joiner,
    target: Target,
    /// Las que se le enseñan al usuario, si se une de cerca.
    digits: Option<Digits>,
    cable: bool,
    /// Las direcciones del código son de otra red.
    elsewhere: bool,
    started: Instant,
    /// Última noticia del PC.
    heard: Instant,
    /// Desde cuándo repite lo que repite ahora, y cuántas veces lo ha enviado.
    since: Instant,
    sent: u32,
    next: Instant,
    /// El PC pidió esperar.
    calm: bool,
    /// Lo último que se envió, y cuándo.
    recent: VecDeque<([u8; 8], Instant)>,
    /// Windows ya pregunta por este celular.
    confirmed: bool,
}

enum Target {
    /// Lo que dice el código. Si nada de eso sirve, queda preguntar a toda la red.
    Code { ips: Vec<Ipv4Addr>, port: u16 },
    /// El que se eligió en la lista, o el que ya demostró ser el del código.
    Pc(SocketAddr),
}

impl Join {
    pub fn seek<W: World>(&mut self, on: bool, now: Instant, common: &mut Common<W>) {
        if !on {
            self.search = None;
            return;
        }
        let new = || Search { tag: random(), asked: 0, next: now, until: now, found: Vec::new() };
        let search = self.search.get_or_insert_with(new);
        search.until = now + LONGEST;
        search.tell(common);
    }

    /// Pide unirse a un PC de la lista.
    pub fn near<W: World>(
        &mut self,
        addr: SocketAddr,
        now: Instant,
        identity: &Identity,
        common: &mut Common<W>,
    ) {
        self.attempt = None;
        common.refresh_interfaces();
        if !common.is_near(addr.ip()) {
            return self.fail(PairingError::OtherNetwork, common);
        }
        let digits = common.world.digits();
        let joiner = Joiner::with_digits(identity, common.kind, &common.name, &digits);
        common.world.emit(Event::JoinDigits { digits: digits.as_str().into(), left: DIGIT_TRIES });
        self.attempt =
            Some(Attempt { digits: Some(digits), ..Attempt::new(joiner, Target::Pc(addr), false, now) });
    }

    /// `cable`: llegó por el receptor que Android reserva a adb.
    pub fn invite<W: World>(
        &mut self,
        text: &str,
        cable: bool,
        now: Instant,
        identity: &Identity,
        common: &mut Common<W>,
    ) {
        self.attempt = None;
        let invite = match PairInvite::from_text(text) {
            Ok(invite) if invite.cable == cable => invite,
            // Con la del cable no se mira en qué red está el PC: leída con la cámara, es una trampa.
            Ok(_) => return self.fail(PairingError::NotAnInvite, common),
            Err(e) => return self.fail(e.into(), common),
        };
        let joiner = Joiner::with_invite(identity, common.kind, &common.name, &invite);
        let elsewhere = !cable && !invite.ips.is_empty();
        let target = Target::Code { ips: invite.ips, port: invite.port };
        self.attempt = Some(Attempt { elsewhere, ..Attempt::new(joiner, target, cable, now) });
    }

    pub fn cancel(&mut self) {
        self.attempt = None;
    }

    fn fail<W: World>(&mut self, reason: PairingError, common: &mut Common<W>) {
        self.attempt = None;
        common.world.emit(Event::PairingFailed { reason });
    }

    /// Si se espera algo de quien escribe con esa sesión. De fuera de la red, solo si se está uniendo
    /// por cable.
    pub fn admits(&self, session: PairSession, near: bool) -> bool {
        let mine = |attempt: &Attempt| attempt.joiner.session() == session && (near || attempt.cable);
        self.attempt.as_ref().is_some_and(mine) || near && self.search.is_some()
    }

    /// Atiende un datagrama que pasó por [`Self::admits`]. Devuelve al PC si con eso queda unido.
    pub fn receive<W: World>(
        &mut self,
        (packet, datagram): (PairPacket, &[u8]),
        from: SocketAddr,
        now: Instant,
        common: &mut Common<W>,
    ) -> Option<PeerRecord> {
        if packet.kind == PairKind::Here {
            if let (Some(search), Ok(here)) = (&mut self.search, decode(packet.body)) {
                search.answered(packet.session, here, from, now, common);
            }
            return None;
        }
        let attempt = self.attempt.as_mut()?;
        let step = attempt.joiner.handle(datagram);
        match &step {
            JoinerStep::Ignore => {}
            // «Espera» lo puede decir cualquiera, y el PC ya no lo dice.
            JoinerStep::Heard if attempt.confirmed => {}
            JoinerStep::Confirm { .. } => {}
            _ => attempt.heard = now,
        }
        match step {
            JoinerStep::Ignore => {}
            JoinerStep::Heard => attempt.calm_down(now),
            JoinerStep::StillWrong { reply } => common.world.send(None, from, &reply),
            JoinerStep::Wrong { reply, left } => {
                common.world.send(None, from, &reply);
                attempt.calm_down(now);
                if left == 0 {
                    // Otra copia: nadie quedará para repetirlo.
                    common.world.send(None, from, &reply);
                    self.fail(PairingError::WrongDigits, common);
                } else if let Some(digits) = &attempt.digits {
                    common.world.emit(Event::JoinDigits { digits: digits.as_str().into(), left });
                }
            }
            JoinerStep::Proven => {
                (attempt.target, attempt.elsewhere) = (Target::Pc(from), false);
                (attempt.since, attempt.sent, attempt.next, attempt.calm) = (now, 0, now, false);
            }
            JoinerStep::Confirm { proof } => {
                // Vale desde que salió aquello a lo que contesta, no desde que llega: alguien pudo guardárselo, y el
                // PC preguntar ya por otro. Lo que se oyera antes, como «espera», lo pudo decir cualquiera.
                let sent = attempt.recent.iter().find(|(digest, _)| *digest == proof).map(|(_, at)| *at);
                let sent = sent.filter(|at| now < *at + PATIENCE)?;
                attempt.calm_down(now);
                attempt.heard = if attempt.confirmed { attempt.heard.max(sent) } else { sent };
                if !replace(&mut attempt.confirmed, true) {
                    common.world.emit(Event::JoinConfirm);
                }
            }
            JoinerStep::Accepted { pc, told } => {
                self.attempt = None;
                return Some(record_of(&pc, told, from, common.world.unix_ms()));
            }
            JoinerStep::Refused(reason) => self.fail(reason, common),
        }
        None
    }

    pub fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) -> Wake {
        let mut wake = Wake::default();
        if let Some(search) = &mut self.search {
            wake.at(search.advance(now, common));
        }
        if self.search.as_ref().is_some_and(|search| now >= search.until) {
            self.search = None;
        }
        match self.attempt.as_mut().map(|attempt| attempt.advance(now, common)) {
            Some(Ok(at)) => wake.at(at),
            Some(Err(reason)) => self.fail(reason, common),
            None => {}
        }
        wake
    }
}

/// Lo que se guarda del PC. Lo primero, la dirección desde la que contestó, que se sabe que funciona.
fn record_of(pc: &Partner, told: Accept, from: SocketAddr, now_ms: u64) -> PeerRecord {
    let Accept { addrs, macs, cloud_url } = told;
    let others = addrs.into_iter().filter(|addr| *addr != from && is_reachable(*addr));
    let known_addrs = [from].into_iter().chain(others).take(MAX_ADDRESSES).collect();
    PeerRecord { known_addrs, macs, cloud_url, ..pc.record(now_ms) }
}

impl Search {
    fn answered<W: World>(
        &mut self,
        door: PairSession,
        here: Here,
        from: SocketAddr,
        now: Instant,
        common: &mut Common<W>,
    ) {
        if here.tag != self.tag {
            return;
        }
        let pc = NearPc { name: clean_name(&here.name, "PC"), addr: from };
        // La puerta cambia si el PC vuelve a abrir su pantalla; la dirección, si tiene dos en esta red.
        let same = |found: &&mut Found| found.door == door || found.pc.addr == from;
        let full = self.found.len() >= MAX_NEAR;
        let new = match self.found.iter_mut().find(same) {
            // Mientras conteste desde la primera, la segunda sobra.
            Some(found) if found.pc.addr != from => false,
            Some(found) => {
                (found.door, found.heard) = (door, now);
                replace(&mut found.pc, pc.clone()) != pc
            }
            None if full => false,
            None => {
                self.found.push(Found { door, pc, heard: now });
                true
            }
        };
        if new {
            self.tell(common);
        }
    }

    fn is_at(&self, port: u16) -> bool {
        self.found.iter().any(|found| found.pc.addr.port() == port)
    }

    fn tell<W: World>(&self, common: &mut Common<W>) {
        let pcs = self.found.iter().map(|found| found.pc.clone()).collect();
        common.world.emit(Event::Near { pcs });
    }

    /// Devuelve cuándo hay que volver.
    fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) -> Instant {
        if now >= self.next {
            self.next = now + SEEK_EVERY;
            common.refresh_interfaces();
            let question = pair_datagram(PairKind::Seek, [0; 8], &Seek { tag: self.tag });
            let all = self.found.is_empty() || self.asked.is_multiple_of(LOOK_AROUND);
            self.asked = self.asked.wrapping_add(1);
            for ip in to_everyone(common) {
                for port in PC_PORTS.into_iter().filter(|port| all || self.is_at(*port)) {
                    common.world.send(None, (ip, port).into(), &question);
                }
            }
        }
        let before = self.found.len();
        self.found.retain(|found| now < found.heard + GONE_AFTER && now < self.until);
        if self.found.len() != before {
            self.tell(common);
        }
        let gone = self.found.iter().map(|found| found.heard + GONE_AFTER);
        gone.chain([self.next, self.until]).min().unwrap_or(self.next)
    }
}

/// Las direcciones con las que se llega a todos los equipos de cada red.
fn to_everyone<W: World>(common: &Common<W>) -> Vec<Ipv4Addr> {
    common.interfaces.iter().filter_map(|i| i.broadcast).collect()
}

impl Attempt {
    fn new(joiner: Joiner, target: Target, cable: bool, now: Instant) -> Self {
        Self {
            joiner,
            target,
            digits: None,
            cable,
            elsewhere: false,
            started: now,
            heard: now,
            since: now,
            sent: 0,
            next: now,
            calm: false,
            recent: VecDeque::new(),
            confirmed: false,
        }
    }

    fn calm_down(&mut self, now: Instant) {
        (self.calm, self.next) = (true, now + CALM);
    }

    fn targets<W: World>(&self, common: &Common<W>) -> Vec<SocketAddr> {
        let allowed = |addr: &SocketAddr| is_reachable(*addr) && (self.cable || common.is_near(addr.ip()));
        match &self.target {
            Target::Pc(addr) => Some(*addr).filter(allowed).into_iter().collect(),
            Target::Code { ips, port } => {
                let written = ips.iter().map(|ip| (*ip, *port).into()).filter(allowed);
                written.chain(to_everyone(common).into_iter().map(|ip| (ip, *port).into())).collect()
            }
        }
    }

    /// Repite lo que toque. Devuelve cuándo hay que volver, o por qué se rinde.
    fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) -> Result<Instant, PairingError> {
        let patience = if self.elsewhere { PATIENCE_ELSEWHERE } else { PATIENCE };
        let end = (self.heard + patience).min(self.started + LONGEST);
        if now >= end {
            return Err(if self.elsewhere { PairingError::OtherNetwork } else { PairingError::NoAnswer });
        }
        if now >= self.next {
            // La Wi-Fi puede acabar de conectarse, o de cambiar.
            common.refresh_interfaces();
            if let Target::Code { ips, .. } = &self.target {
                self.elsewhere &= !ips.iter().any(|ip| common.is_near((*ip).into()));
            }
            self.joiner.renew();
            for target in self.targets(common) {
                common.world.send(None, target, self.joiner.message());
            }
            self.recent.truncate(MAX_SENT - 1);
            self.recent.push_front((digest_of(self.joiner.message()), now));
            self.sent += 1;
            self.next = if self.calm { now + CALM } else { repeat_at(self.since, self.sent) };
        }
        Ok(self.next.min(end))
    }
}
