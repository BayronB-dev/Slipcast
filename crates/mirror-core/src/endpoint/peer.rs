//! La conexión con un equipo emparejado: la sesión en uso, la que quizá la releve y lo
//! que se le cuenta a quien usa el núcleo.
//!
//! Siempre llama el celular. Si ya hay una sesión, la nueva se prepara en paralelo y la
//! sustituye en cuanto conecta; hasta entonces la de antes sigue sirviendo.

use super::common::{is_reachable, new_id, Common, Reach, World};
use super::friends::{at_home, Telling};
use super::signals::{repeat_at, tries_every_port, Probe, Route, Wake};
use crate::api::*;
use crate::net::interfaces::{is_private, Interface};
use crate::pairing::clean_name;
use crate::session::{Session, SessionEvent, SessionOutput};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mirror_proto::ipc::{Outdated, PathKind, VideoPacket};
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::DeviceKind;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// Lo que se insiste en conectar, y en recuperar una conexión perdida.
const CONNECT_TIME: Duration = Duration::from_secs(10);
const RECONNECT_TIME: Duration = Duration::from_secs(30);
/// Lo que puede tardar una sesión desde que los dos equipos la conocen.
const HANDSHAKE_TIME: Duration = Duration::from_secs(5);
/// Silencio que delata un corte, con video y sin él.
const SILENCE_WITH_VIDEO: Duration = Duration::from_secs(1);
const SILENCE: Duration = Duration::from_secs(3);
/// Con la pantalla quieta llegan dos cuadros por segundo.
const VIDEO_IS_RECENT: Duration = Duration::from_secs(1);
/// Entrada sin confirmar que delata un corte en un solo sentido. Se repite cada 60 ms
/// como mucho, así que ni con la mitad de los paquetes perdidos se llega a esto.
const INPUT_STUCK: Duration = Duration::from_millis(1_500);
/// Con la conexión viva llega algo al menos cada 300 ms.
const ALIVE: Duration = Duration::from_millis(500);
/// Tras un corte, lo que se quedó por el camino llega de golpe en este tiempo.
const LATE_INPUT: Duration = Duration::from_millis(300);
/// Un saludo o una orden algo más viejos que los últimos es que se retrasaron; mucho más
/// viejos, que el celular corrigió su reloj.
const REORDERED_MS: u64 = 15_000;
const STATS_INTERVAL: Duration = Duration::from_secs(1);
/// Lo que vale la dirección desde la que habló un equipo sin tener sesión. Más tarde, la de una red
/// móvil puede ser ya de otra persona.
const STILL_THERE: Duration = Duration::from_secs(30);
/// A quien habló en la red local hace menos de esto se le pregunta primero ahí.
const STILL_NEAR: Duration = Duration::from_secs(20);

/// Tasa con la que empieza el video. En la red local, una prudente retrasaría la
/// primera imagen; fuera, la retrasa una optimista.
const LOCAL_BPS: u32 = 20_000_000;
const REMOTE_BPS: u32 = 5_000_000;
const MIN_START_BPS: u32 = 1_000_000;

const MAX_ENDED: usize = 16;
const MAX_ADDRESSES: usize = 8;
const MAX_HELD: usize = 64;
/// Trozos de archivo en espera; con los de 32 KB son 32 MB.
const MAX_FILES: usize = 1_024;
/// Datagramas que salen seguidos.
const MAX_SENDS: usize = 8;

/// Lo último que sabe quien usa el núcleo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Idle,
    Connecting,
    Connected,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Current,
    Next,
}

enum Side {
    /// El celular: saluda hasta que le contestan.
    Caller { offer: Box<SessionOffer>, sent: u32, since: Instant, answered: bool },
    /// El PC: a cada saludo de la misma sesión, la misma respuesta.
    Callee { answer: Box<SessionAnswer> },
}

struct Link {
    session: Session,
    side: Side,
    /// Cuándo hay que volver a atender a la sesión.
    wake: Instant,
    /// Hasta cuándo se espera a que conecte.
    deadline: Instant,
    path: Option<PathInfo>,
    video_at: Option<Instant>,
}

impl Link {
    fn new(session: Session, side: Side, now: Instant) -> Self {
        Self { session, side, wake: now, deadline: now + CONNECT_TIME, path: None, video_at: None }
    }

    /// Los dos equipos conocen esta sesión, así que el otro puede estar ya usándola.
    fn is_agreed(&self) -> bool {
        !matches!(self.side, Side::Caller { answered: false, .. })
    }

    /// Cuándo toca repetir el saludo, si aún no hubo respuesta.
    fn greets_at(&self) -> Option<Instant> {
        match self.side {
            Side::Caller { since, sent, answered: false, .. } => Some(repeat_at(since, sent)),
            _ => None,
        }
    }

    /// Silencio que se tolera antes de dar la conexión por cortada.
    fn patience(&self, now: Instant) -> Duration {
        let heard = now.checked_sub(self.session.silence(now)).unwrap_or(now);
        let with_video = self.video_at.is_some_and(|at| at + VIDEO_IS_RECENT >= heard);
        if with_video {
            SILENCE_WITH_VIDEO
        } else {
            SILENCE
        }
    }
}

pub(super) struct Peer {
    pub record: PeerRecord,
    pub telling: Telling,
    /// Lo mismo, con el pase para la nube de este PC.
    pub passing: Telling,
    /// Desde dónde llegó su último mensaje, y cuándo.
    pub heard_from: Option<(SocketAddr, Instant)>,
    /// No contestó a la última notificación, y desde entonces no se sabe nada de él.
    pub lost_alert: bool,
    status: Status,
    /// Lo que quiere ver el celular.
    want: SessionWant,
    view: Option<ViewRequest>,
    /// Cambió lo que se quiere ver durante un corte: qué quería antes.
    untold: Option<SessionWant>,
    bitrate_limits: Option<(u32, u32)>,
    /// Lo que admitieron la última vez la red de fuera y la local.
    capacity: [Option<u32>; 2],
    current: Option<Link>,
    next: Option<Link>,
    /// Direcciones que tenía el celular en su último intento.
    dialed_from: Vec<Interface>,
    /// Sesiones terminadas: un saludo suyo que llegue tarde no debe revivirlas.
    ended: VecDeque<SessionId>,
    /// Hora del último saludo y de la última orden de energía, en el reloj del celular; y la del último pase, en
    /// el del PC.
    greeted_ms: u64,
    ordered_ms: u64,
    passed_ms: u64,
    /// Hasta cuándo se intenta conectar o recuperar la conexión.
    give_up_at: Instant,
    /// Hubo un corte: la entrada que llegue es de antes, hasta que venga la orden de
    /// soltarlo todo o llegue la hora.
    muted: bool,
    unmute_at: Option<Instant>,
    /// El otro equipo conectó de cero y aún no ha pulsado nada.
    untouched: bool,
    /// Mensajes de control a la espera de saber qué sesión se queda.
    held: VecDeque<CtlMsg>,
    files: VecDeque<BulkMsg>,
    pointer_seq: u32,
    touch_seq: u32,
    cursor_seq: u32,
    probe: Option<Probe>,
    /// Lo último que llegó suyo era de una versión que no se entiende.
    outdated: bool,
    stats_at: Instant,
}

impl Peer {
    pub fn new(record: PeerRecord, now: Instant) -> Self {
        Self {
            record,
            telling: Telling::default(),
            passing: Telling::default(),
            heard_from: None,
            lost_alert: false,
            status: Status::Idle,
            want: SessionWant::default(),
            view: None,
            untold: None,
            bitrate_limits: None,
            capacity: [None; 2],
            current: None,
            next: None,
            dialed_from: Vec::new(),
            ended: VecDeque::new(),
            greeted_ms: 0,
            ordered_ms: 0,
            passed_ms: 0,
            give_up_at: now,
            muted: false,
            unmute_at: None,
            untouched: false,
            held: VecDeque::new(),
            files: VecDeque::new(),
            pointer_seq: 0,
            touch_seq: 0,
            cursor_seq: 0,
            probe: None,
            outdated: false,
            stats_at: now,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.status == Status::Idle
    }

    pub fn is_connected(&self) -> bool {
        self.status == Status::Connected
    }

    /// Dirección de la sesión en uso.
    fn address(&self) -> Option<SocketAddr> {
        Some(self.current.as_ref()?.path?.remote)
    }

    /// Dónde puede estar ahora, además de en las direcciones guardadas. Si la app se acaba de abrir
    /// en otra red, la sesión que quedó a medias tampoco lo sabe.
    pub fn whereabouts(&self, now: Instant) -> Vec<SocketAddr> {
        let heard = self.heard_from.filter(|(_, at)| now < *at + STILL_THERE);
        self.address().into_iter().chain(heard.map(|(addr, _)| addr)).collect()
    }

    // --- Conectar, desde el celular

    pub fn connect<W: World>(
        &mut self,
        want: SessionWant,
        view: Option<ViewRequest>,
        now: Instant,
        common: &mut Common<W>,
    ) {
        let before = std::mem::replace(&mut self.want, want);
        self.view = view;
        match self.status {
            Status::Idle => {
                self.status = Status::Connecting;
                self.give_up_at = now + CONNECT_TIME;
                let (peer, view) = (self.record.id, self.view.clone());
                common.world.emit(Event::Connecting { peer, want, view, asked: true });
                self.dial(now, common);
            }
            Status::Connected => self.tell_view(before, now),
            // Se cuenta al conectar o al volver.
            Status::Connecting | Status::Interrupted => _ = self.untold.get_or_insert(before),
        }
    }

    /// Cuenta por la sesión abierta lo que ahora se quiere ver.
    fn tell_view(&mut self, before: SessionWant, now: Instant) {
        if let Some(view) = self.view.clone() {
            self.send_ctl(CtlMsg::StartView(view), now);
        } else if before.view_pc && !self.want.view_pc {
            self.send_ctl(CtlMsg::StopView { stream: StreamKind::PcScreen }, now);
        }
    }

    /// Empieza otro intento con las direcciones que tenga ahora el equipo.
    fn dial<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        // El saludo nuevo ya le dice al PC que olvide el anterior.
        self.drop_next(false, now, common);
        common.refresh_interfaces();
        self.dialed_from.clone_from(&common.interfaces);
        let id = new_id();
        let mut session = self.new_session(id, true, LOCAL_BPS, now);
        let offer = SessionOffer {
            session: id,
            want: self.want,
            ice: session.local_params(&common.candidates()),
            view: self.view.clone(),
            app_version: common.app_version.clone(),
            // Hasta que conecte por primera vez, sigue siendo lo que pidió el usuario.
            asked: self.status == Status::Connecting,
        };
        let side = Side::Caller { offer: Box::new(offer), sent: 0, since: now, answered: false };
        self.next = Some(Link::new(session, side, now));
        self.greet(now, common);
    }

    fn new_session(&self, id: SessionId, controlling: bool, start_bps: u32, now: Instant) -> Session {
        let mut session = Session::new(id, controlling, start_bps, now);
        if let Some((min_bps, max_bps)) = self.bitrate_limits {
            session.set_bitrate_limits(min_bps, max_bps);
        }
        session
    }

    /// Envía el saludo por todas las vías, si toca.
    fn greet<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        let due = self.next.as_ref().and_then(Link::greets_at).is_some_and(|at| at <= now);
        if !due {
            return;
        }
        // El sistema puede no avisar de un cambio de red. Si lo hubo, se llamará de nuevo.
        common.refresh_interfaces();
        if common.moved {
            return;
        }
        let in_use = self.address();
        if let Some(Link { side: Side::Caller { offer, sent, .. }, .. }) = &mut self.next {
            let reach = Reach { cloud: true, every_port: tries_every_port(*sent) };
            *sent += 1;
            common.ask_everywhere(&self.record, in_use, reach, &SignalBody::Hello((**offer).clone()));
        }
    }

    /// El PC contestó. Vale la primera respuesta.
    pub fn welcomed<W: World>(
        &mut self,
        answer: SessionAnswer,
        route: Route,
        now: Instant,
        common: &mut Common<W>,
    ) {
        let Some(link) = self.next.as_mut().filter(|link| link.session.id() == answer.session) else {
            return;
        };
        let Side::Caller { answered: answered @ false, .. } = &mut link.side else { return };
        *answered = true;
        if let Err(e) = link.session.start(&answer.ice, now) {
            log::warn!("el PC contestó algo que no se entiende: {e}");
            link.deadline = now;
            return;
        }
        // Un PC que abrió su puerto a mano no lo sabe, pero contesta desde ahí.
        link.accept_route(route, &answer.ice, common);
        link.deadline = now + HANDSHAKE_TIME;
        link.wake = now;
        let mapped = answer.ice.candidates.iter().find(|c| c.kind == CandidateKind::Mapped);
        if mapped.is_some_and(|c| self.know(c.addr, false)) {
            self.updated(common);
        }
    }

    // --- Atender la llamada, desde el PC

    /// Devuelve si es una llamada nueva, y no la repetición de una que ya se conocía.
    pub fn greeted<W: World>(
        &mut self,
        offer: SessionOffer,
        sent_ms: u64,
        route: Route,
        now: Instant,
        common: &mut Common<W>,
    ) -> bool {
        let known = [&mut self.next, &mut self.current].into_iter().flatten();
        if let Some(link) = known.into_iter().find(|link| link.session.id() == offer.session) {
            if let Side::Callee { answer } = &link.side {
                link.deadline = now + CONNECT_TIME;
                common.reply(&self.record, route, &SignalBody::Welcome((**answer).clone()));
            }
            return false;
        }
        // Con una conexión que funciona, o que está empezando, un saludo de antes que el suyo lo grabó alguien y lo
        // repite. Y si es que el celular corrigió su reloj, insistirá hasta que esa calle.
        let works = |link: &Link| link.session.is_connected() && link.session.silence(now) < ALIVE;
        let busy = self.next.is_some() || self.current.as_ref().is_some_and(works);
        let recorded = busy && sent_ms < self.greeted_ms;
        if recorded || self.ended.contains(&offer.session) || !in_order(&mut self.greeted_ms, sent_ms) {
            return false;
        }
        self.drop_next(false, now, common);
        common.refresh_interfaces();
        let near = matches!(route, Route::Udp { remote, .. } if common.is_near(remote.ip()));
        let usual = if near { LOCAL_BPS } else { REMOTE_BPS };
        // Muy por encima de lo que da la red, se llenaría su cola y el primer segundo iría a
        // tirones. Eso solo es inevitable la primera vez.
        let start_bps = self.capacity[usize::from(near)].map_or(usual, |bps| bps.clamp(MIN_START_BPS, usual));
        let mut session = self.new_session(offer.session, false, start_bps, now);
        let ice = session.local_params(&common.candidates());
        if let Err(e) = session.start(&offer.ice, now) {
            log::warn!("saludo con parámetros que no se entienden: {e}");
            self.end(offer.session);
            return false;
        }
        let answer = SessionAnswer { session: offer.session, ice, app_version: common.app_version.clone() };
        common.reply(&self.record, route, &SignalBody::Welcome(answer.clone()));
        let mut link = Link::new(session, Side::Callee { answer: Box::new(answer) }, now);
        link.accept_route(route, &offer.ice, common);
        self.next = Some(link);
        if self.status == Status::Idle {
            self.status = Status::Connecting;
        }
        (self.want, self.view) = (offer.want, offer.view);
        self.announce_view(offer.asked, common);
        true
    }

    /// Cuenta qué quiere ver el celular: con eso el PC empieza a capturar.
    fn announce_view<W: World>(&self, asked: bool, common: &mut Common<W>) {
        let (peer, want, view) = (self.record.id, self.want, self.view.clone());
        common.world.emit(Event::Connecting { peer, want, view, asked });
    }

    /// Falso si una orden de energía se quedó por el camino mientras llegaba otra posterior.
    /// Apagar después de que el usuario lo cancelara le haría perder lo que tuviera abierto.
    pub fn is_last_order(&mut self, sent_ms: u64) -> bool {
        in_order(&mut self.ordered_ms, sent_ms)
    }

    // --- Avisos sobre una sesión que está naciendo

    pub fn rejected<W: World>(
        &mut self,
        session: SessionId,
        reason: RejectReason,
        now: Instant,
        common: &mut Common<W>,
    ) {
        let is = |link: &Option<Link>| link.as_ref().is_some_and(|link| link.session.id() == session);
        if is(&self.current) {
            self.finish(DisconnectReason::Remote, now, common);
        } else if is(&self.next) {
            log::info!("el otro equipo no sigue con la sesión: {reason:?}");
            if common.is_pc() {
                // El celular la canceló. Si la anterior sirve, sigue como estaba.
                self.drop_next(false, now, common);
                self.release_held(now);
                if !self.current.as_ref().is_some_and(|link| link.session.is_connected()) {
                    self.finish(DisconnectReason::Remote, now, common);
                }
            } else {
                self.finish(DisconnectReason::Rejected, now, common);
            }
        }
    }

    /// Está ahí, pero las versiones no se entienden: no tiene sentido insistir.
    pub fn incompatible<W: World>(&mut self, which: Outdated, now: Instant, common: &mut Common<W>) {
        if !std::mem::replace(&mut self.outdated, true) {
            log::warn!("«{}» usa otra versión de Slipcast: hay que actualizar ({which:?})", self.record.name);
        }
        self.probe = None;
        common.world.emit(Event::Outdated { peer: self.record.id, which });
        if !common.is_pc() && self.next.as_ref().is_some_and(|link| !link.is_agreed()) {
            self.finish(DisconnectReason::Rejected, now, common);
        }
    }

    /// Llegó algo suyo que se entiende: si antes no era así, ya lo actualizaron.
    pub fn understood<W: World>(&mut self, route: Route, common: &mut Common<W>) {
        if std::mem::take(&mut self.outdated) {
            let reachable = common.reachability(route);
            common.world.emit(Event::Presence { peer: self.record.id, reachable, state: None });
        }
    }

    pub fn remote_candidate<W: World>(
        &mut self,
        session: SessionId,
        candidate: IceCandidate,
        now: Instant,
        common: &mut Common<W>,
    ) {
        for link in [&mut self.current, &mut self.next].into_iter().flatten() {
            if link.session.id() == session && is_reachable(candidate.addr) {
                link.session.add_remote_candidate(candidate);
                link.wake = now;
            }
        }
        let remember = !common.is_pc() && candidate.kind == CandidateKind::Mapped;
        if remember && self.know(candidate.addr, false) {
            self.updated(common);
        }
    }

    /// Este equipo descubrió otra dirección propia.
    pub fn local_candidate<W: World>(
        &mut self,
        candidate: (IceCandidate, SocketAddr),
        now: Instant,
        common: &mut Common<W>,
    ) {
        let in_use = self.address();
        for link in [&mut self.current, &mut self.next].into_iter().flatten() {
            link.session.local_params(&[candidate]);
            link.wake = now;
            let body = SignalBody::Candidate { session: link.session.id(), candidate: candidate.0 };
            common.send_everywhere(&self.record, in_use, new_id(), &body);
        }
    }

    /// Puede haber cambiado la red de este equipo. `awoke` si además estuvo suspendido:
    /// entonces la sesión parece reciente, pero el PC pudo cansarse de esperar.
    pub fn network_changed<W: World>(&mut self, awoke: bool, now: Instant, common: &mut Common<W>) {
        if self.status == Status::Idle {
            return;
        }
        if common.is_pc() {
            // El celular descubrirá las nuevas en cuanto se pruebe desde ellas.
            for link in [&mut self.current, &mut self.next].into_iter().flatten() {
                link.session.local_params(&common.candidates());
                link.wake = now;
            }
            return;
        }
        // La dirección preferida ya no es la que era al llamar: se perdió, o apareció una
        // mejor. Lo que cambie en las demás no merece rehacer nada.
        let preferred = |all: &[Interface]| all.first().map(|i| i.ip);
        let misplaced = preferred(&self.dialed_from) != preferred(&common.interfaces);
        match &mut self.next {
            _ if misplaced => self.dial(now, common),
            // Estos avisos llegan en ráfaga: el intento en curso sigue valiendo.
            Some(Link { side: Side::Caller { sent, since, .. }, .. }) => (*sent, *since) = (0, now),
            _ => {
                let has = |ip| common.interfaces.iter().any(|i| Some(i.ip) == ip);
                let works = |link: &Link| {
                    link.session.silence(now) < ALIVE && link.path.is_some_and(|path| has(path.local_ip))
                };
                if awoke || !self.current.as_ref().is_some_and(works) {
                    self.dial(now, common);
                }
            }
        }
    }

    // --- Relevo y final

    /// La sesión nueva conectó: ocupa el lugar de la anterior.
    fn promote<W: World>(
        &mut self,
        local: SocketAddr,
        remote: SocketAddr,
        now: Instant,
        common: &mut Common<W>,
    ) {
        let Some(mut link) = self.next.take() else { return };
        self.untouched = self.current.is_none();
        if let Some(mut old) = self.current.take() {
            link.session.take_over_input(&mut old.session);
            self.retire(old, now, common);
        } else if !common.is_pc() {
            // Quizá esta app murió con algo pulsado y volvió antes de que el PC lo notara.
            link.session.send_input(vec![InputEvent::ReleaseAll]);
        }
        let path = common.path(local, remote);
        link.path = Some(path);
        link.session.send_ctl(&common.remember());
        let offered = match &link.side {
            Side::Caller { offer, .. } => Some((offer.want, offer.view.clone())),
            Side::Callee { .. } => None,
        };
        self.current = Some(link);
        self.status = Status::Connected;
        self.muted = false;
        self.untold = None;
        self.stats_at = now + STATS_INTERVAL;
        // Lo que iba a medias por la otra sesión se perdió.
        self.files.clear();
        self.release_held(now);
        if let Some((want, _)) = offered.filter(|offered| *offered != (self.want, self.view.clone())) {
            self.tell_view(want, now);
        }
        // Un celular fuera de casa llega desde una dirección que no volverá a servir.
        if (!common.is_pc() || path.kind == PathKind::Local) && self.know(remote, true) {
            self.updated(common);
        }
        common.world.emit(Event::Connected { peer: self.record.id, path });
    }

    /// Cierra una sesión y deja salir lo que le quede por enviar.
    fn retire<W: World>(&mut self, mut link: Link, now: Instant, common: &mut Common<W>) {
        self.end(link.session.id());
        link.session.close();
        flush(&mut link.session, now, common);
    }

    /// Dice por fuera de una sesión que ya no sigue, por si por ella no llega.
    fn renounce<W: World>(&self, session: SessionId, in_use: Option<SocketAddr>, common: &mut Common<W>) {
        let body = SignalBody::Reject { session, reason: RejectReason::Disabled };
        common.send_everywhere(&self.record, in_use, new_id(), &body);
    }

    fn end(&mut self, session: SessionId) {
        if self.ended.len() == MAX_ENDED {
            self.ended.pop_front();
        }
        self.ended.push_back(session);
    }

    /// Abandona el intento en curso.
    fn drop_next<W: World>(&mut self, tell: bool, now: Instant, common: &mut Common<W>) {
        if let Some(link) = self.next.take() {
            if tell {
                self.renounce(link.session.id(), self.address(), common);
            }
            self.retire(link, now, common);
        }
    }

    /// Termina la conexión, si la hay.
    pub fn finish<W: World>(&mut self, reason: DisconnectReason, now: Instant, common: &mut Common<W>) {
        if self.status == Status::Idle {
            return;
        }
        let tell = match reason {
            DisconnectReason::Local | DisconnectReason::Forgotten => true,
            DisconnectReason::Remote | DisconnectReason::Rejected => false,
            // Si el celular sí llegó a conectar, notará el silencio y volverá a llamar.
            DisconnectReason::Unreachable | DisconnectReason::Lost => !common.is_pc(),
        };
        let in_use = self.address();
        for mut link in [self.current.take(), self.next.take()].into_iter().flatten() {
            if tell {
                // Antes que la despedida, lo último que se pulsó.
                link.session.hurry_input();
                flush(&mut link.session, now, common);
                link.session.send_ctl(&CtlMsg::Bye);
                flush(&mut link.session, now, common);
            }
            self.retire(link, now, common);
        }
        if tell {
            // Si una acababa de relevar a otra, el otro lado quizá siga en la anterior.
            let last: Vec<_> = self.ended.iter().rev().take(2).copied().collect();
            last.into_iter().for_each(|session| self.renounce(session, in_use, common));
        }
        self.status = Status::Idle;
        (self.want, self.view, self.untold) = (SessionWant::default(), None, None);
        self.muted = false;
        self.held.clear();
        self.files.clear();
        common.world.emit(Event::Disconnected { peer: self.record.id, reason });
    }

    // --- Cortes

    fn interrupt<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        let Some(link) = &mut self.current else { return };
        link.session.discard_input();
        link.wake = now;
        self.status = Status::Interrupted;
        self.give_up_at = now + RECONNECT_TIME;
        (self.muted, self.unmute_at) = (true, None);
        common.world.emit(Event::Interrupted { peer: self.record.id });
        if !common.is_pc() && self.next.is_none() {
            self.dial(now, common);
        }
    }

    /// La sesión de siempre volvió a dar señales antes de que otra la relevara.
    fn revive<W: World>(&mut self, path: PathInfo, now: Instant, common: &mut Common<W>) {
        // El PC no dice nada: el celular puede no saber aún que la de siempre volvió.
        self.drop_next(!common.is_pc(), now, common);
        self.status = Status::Connected;
        self.unmute_at = Some(now + LATE_INPUT);
        if common.is_pc() {
            // Quien captura quizá paró con el corte.
            self.announce_view(false, common);
        }
        common.world.emit(Event::Connected { peer: self.record.id, path });
        self.release_held(now);
        if let Some(before) = self.untold.take() {
            self.tell_view(before, now);
        }
    }

    fn check_silence<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        let Some(link) = &self.current else { return };
        let silence = link.session.silence(now);
        let waiting = link.session.input_waiting(now);
        match self.status {
            Status::Connected if silence >= link.patience(now) || waiting >= INPUT_STUCK => {
                self.interrupt(now, common);
            }
            Status::Interrupted => {
                // Con el relevo en marcha, el otro lado puede haber dejado ya esta sesión.
                let relieved = self.next.as_ref().is_some_and(|n| n.is_agreed() && !n.session.lost_path());
                let alive = silence < ALIVE && waiting.is_zero() && link.session.is_connected();
                if let Some(path) = link.path.filter(|_| alive && !relieved) {
                    self.revive(path, now, common);
                } else if now >= self.give_up_at {
                    self.finish(DisconnectReason::Lost, now, common);
                }
            }
            _ => {}
        }
    }

    fn check_attempt<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        self.greet(now, common);
        // El PC no llama: si no conecta, espera a que el celular lo intente otra vez.
        let calls = !common.is_pc();
        let failed = |link: &Link| now >= link.deadline || (calls && link.session.lost_path());
        if !self.next.as_ref().is_some_and(failed) {
            return;
        }
        match self.status {
            Status::Connecting | Status::Interrupted if calls && now < self.give_up_at => {
                self.dial(now, common)
            }
            Status::Connecting => self.finish(DisconnectReason::Unreachable, now, common),
            _ => {
                self.drop_next(!common.is_pc(), now, common);
                self.release_held(now);
            }
        }
    }

    // --- Tiempo

    /// Hace lo que toque y devuelve cuándo hay que volver.
    pub fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) -> Wake {
        self.pump(Slot::Current, now, common);
        self.pump(Slot::Next, now, common);
        self.check_silence(now, common);
        self.check_attempt(now, common);
        self.check_probe(now, common);
        if let Some(link) = self.current.as_ref().filter(|_| self.status == Status::Connected) {
            if now >= self.stats_at {
                self.stats_at = now + STATS_INTERVAL;
                if let Some(path) = link.path.filter(|_| link.video_at.is_some()) {
                    // Baja poco a poco: justo antes de un corte la medida se hunde, y eso no
                    // dice nada de lo que dará la red al volver.
                    let known = &mut self.capacity[usize::from(path.kind == PathKind::Local)];
                    let measured = link.session.capacity();
                    *known = Some(known.map_or(measured, |known| measured.max(known - known / 4)));
                }
                common.world.emit(Event::Stats { peer: self.record.id, stats: link.session.stats() });
            }
        }
        self.wake(now)
    }

    fn wake(&self, now: Instant) -> Wake {
        let mut wake = Wake::default();
        for link in [&self.current, &self.next].into_iter().flatten() {
            wake.at(link.wake);
        }
        if let Some(link) = &self.current {
            if self.status == Status::Interrupted {
                wake.at(self.give_up_at);
            } else {
                wake.at(now + link.patience(now).saturating_sub(link.session.silence(now)));
                wake.at(now + INPUT_STUCK.saturating_sub(link.session.input_waiting(now)));
                wake.at(self.stats_at);
            }
        }
        if let Some(link) = &self.next {
            wake.at(link.deadline);
            wake.at(link.greets_at());
        }
        wake.at(self.probe.as_ref().map(Probe::wake));
        wake
    }

    /// Entrega un datagrama a la sesión que lo reconozca.
    pub fn receive(&mut self, from: SocketAddr, to: SocketAddr, data: &[u8], now: Instant) -> bool {
        for link in [&mut self.current, &mut self.next].into_iter().flatten() {
            if link.session.accepts(from, to, data, now) {
                link.session.receive(from, to, data, now);
                link.wake = now;
                return true;
            }
        }
        false
    }

    /// Saca lo que tenga pendiente una sesión, por tandas: entre una y otra, el hilo atiende
    /// lo que haya llegado mientras tanto.
    fn pump<W: World>(&mut self, mut slot: Slot, now: Instant, common: &mut Common<W>) {
        let mut sends = 0;
        while sends < MAX_SENDS {
            let link = match slot {
                Slot::Current => &mut self.current,
                Slot::Next => &mut self.next,
            };
            let Some(link) = link.as_mut().filter(|link| link.wake <= now) else { return };
            match link.session.poll(now) {
                SessionOutput::Transmit { source, destination, data } => {
                    common.world.send(Some(source.ip()), destination, &data);
                    sends += 1;
                }
                SessionOutput::Event(SessionEvent::Connected { remote, local }) if slot == Slot::Next => {
                    self.promote(local, remote, now, common);
                    slot = Slot::Current;
                }
                SessionOutput::Event(event) => self.session_event(slot, event, now, common),
                SessionOutput::Wait(at) => {
                    link.wake = at;
                    if slot == Slot::Current {
                        self.feed_files(now);
                    }
                }
            }
        }
    }

    fn session_event<W: World>(
        &mut self,
        slot: Slot,
        event: SessionEvent,
        now: Instant,
        common: &mut Common<W>,
    ) {
        let peer = self.record.id;
        let event = match event {
            SessionEvent::Closed => return self.closed(slot, now, common),
            SessionEvent::PathChanged { remote, local } => {
                let path = common.path(local, remote);
                match &mut self.current {
                    Some(link) if slot == Slot::Current => link.path = Some(path),
                    _ => return,
                }
                Event::PathChanged { peer, path }
            }
            SessionEvent::Video { stream, packet, arrival } => {
                if let Some(link) = &mut self.current {
                    link.video_at = Some(now);
                }
                Event::Video { peer, stream, packet, arrival }
            }
            SessionEvent::Ctl(msg) => match msg {
                CtlMsg::Remember { name, macs, cloud_url } => {
                    return self.learn(name, macs, cloud_url, common);
                }
                CtlMsg::Bye => return self.finish(DisconnectReason::Remote, now, common),
                msg => {
                    if common.is_pc() {
                        self.follow_view(&msg);
                    }
                    Event::Ctl { peer, msg }
                }
            },
            SessionEvent::Input(events) => {
                let events = self.unmute(events, now);
                if events.is_empty() {
                    return;
                }
                Event::Input { peer, events }
            }
            SessionEvent::Audio(packet) => Event::Audio { peer, packet },
            SessionEvent::Bulk(msg) => Event::Bulk { peer, msg },
            SessionEvent::Pointer(pointer) => Event::Pointer { peer, pointer },
            SessionEvent::TouchMove(touches) => Event::TouchMove { peer, touches },
            SessionEvent::Cursor(cursor) => Event::Cursor { peer, cursor },
            SessionEvent::Report(report) => Event::Report { peer, report },
            SessionEvent::KeyframeNeeded(stream) => Event::KeyframeNeeded { peer, stream },
            SessionEvent::FramesLost { stream, first, last } => {
                Event::FramesLost { peer, stream, first, last }
            }
            SessionEvent::BitrateTarget(bps) => Event::BitrateTarget { peer, bps },
            SessionEvent::Connected { .. } => return,
        };
        common.world.emit(event);
    }

    fn closed<W: World>(&mut self, slot: Slot, now: Instant, common: &mut Common<W>) {
        match (slot, &mut self.next) {
            (Slot::Next, Some(next)) => next.deadline = now,
            // Suele ser que la que la releva ya conectó en el otro lado.
            (Slot::Current, Some(next)) if next.is_agreed() => {}
            _ => self.finish(DisconnectReason::Remote, now, common),
        }
    }

    /// Quita la entrada que se quedó por el camino durante un corte, y la orden de soltar
    /// con la que empieza quien conecta de cero si no puede haber nada pulsado.
    fn unmute(&mut self, mut events: Vec<InputEvent>, now: Instant) -> Vec<InputEvent> {
        if std::mem::take(&mut self.untouched) && events.first() == Some(&InputEvent::ReleaseAll) {
            events.remove(0);
        }
        self.muted &= self.unmute_at.is_none_or(|at| now < at);
        if self.muted {
            let release = events.iter().position(|event| *event == InputEvent::ReleaseAll);
            events.drain(..release.unwrap_or(events.len()));
            self.muted = release.is_none();
        }
        events
    }

    // --- Lo que se recuerda del otro equipo

    /// Anota una dirección. `works` si acaba de funcionar; si no, solo se la contaron.
    fn know(&mut self, addr: SocketAddr, works: bool) -> bool {
        let addrs = &mut self.record.known_addrs;
        let at = addrs.iter().position(|known| *known == addr);
        if !is_reachable(addr) || at == Some(0) || (at.is_some() && !works) {
            return false;
        }
        // En la red de casa un equipo escucha en un solo puerto: si hoy es este, los demás sobran.
        let moved = |known: &SocketAddr| works && is_private(addr.ip()) && known.ip() == addr.ip();
        addrs.retain(|known| *known != addr && !moved(known));
        addrs.insert(if works { 0 } else { addrs.len().min(1) }, addr);
        addrs.truncate(MAX_ADDRESSES);
        true
    }

    fn learn<W: World>(
        &mut self,
        name: String,
        mut macs: Vec<[u8; 6]>,
        cloud_url: Option<String>,
        common: &mut Common<W>,
    ) {
        let name = clean_name(&name, &self.record.name);
        macs.truncate(MAX_ADDRESSES);
        if macs.is_empty() {
            // Android no deja leerlas, y sin ellas no se podría encender el PC.
            macs.clone_from(&self.record.macs);
        }
        // La nube es siempre la del PC.
        let is_pc = self.record.kind == DeviceKind::Pc;
        let cloud_url = if is_pc { cloud_url } else { self.record.cloud_url.clone() };
        let before = (&self.record.name, &self.record.macs, &self.record.cloud_url);
        if before == (&name, &macs, &cloud_url) {
            return;
        }
        (self.record.name, self.record.macs, self.record.cloud_url) = (name, macs, cloud_url);
        common.follow_cloud(&self.record);
        self.updated(common);
    }

    /// Su PC le dio con qué entrar en la nube, y le dijo dónde está. El pase vale siempre; la dirección, solo si el
    /// mensaje es de ahora: uno grabado, o que se quedó por el camino mientras llegaba otro, puede traer la de antes.
    pub fn may_enter<W: World>(
        &mut self,
        pass: &[u8; 64],
        cloud_url: Option<String>,
        (sent_ms, recent): (u64, bool),
        common: &mut Common<W>,
    ) {
        let recent = recent && in_order(&mut self.passed_ms, sent_ms);
        let cloud_url = if recent { cloud_url } else { self.record.cloud_url.clone() };
        let cloud_pass = Some(URL_SAFE_NO_PAD.encode(pass));
        if (&self.record.cloud_url, &self.record.cloud_pass) != (&cloud_url, &cloud_pass) {
            (self.record.cloud_url, self.record.cloud_pass) = (cloud_url, cloud_pass);
            common.follow_cloud(&self.record);
            self.updated(common);
        } else if recent {
            common.world.welcomed_to(self.record.id);
        }
    }

    fn updated<W: World>(&self, common: &mut Common<W>) {
        common.records_changed = true;
        common.world.emit(Event::PeerUpdated { peer: self.record.clone(), newly_paired: false });
    }

    /// Lo que cuenta de sí mismo. Un ayudante no tiene sesiones: si había una, termina.
    pub fn is_now<W: World>(
        &mut self,
        kind: DeviceKind,
        name: &str,
        addrs: Vec<SocketAddr>,
        now: Instant,
        common: &mut Common<W>,
    ) {
        let name = clean_name(name, &self.record.name);
        let mut addrs = at_home(addrs);
        if kind != DeviceKind::Watcher || addrs.is_empty() {
            addrs.clone_from(&self.record.known_addrs);
        }
        let before = (self.record.kind, &self.record.name, &self.record.known_addrs);
        if before == (kind, &name, &addrs) {
            return;
        }
        if self.record.kind != kind {
            self.finish(DisconnectReason::Remote, now, common);
        }
        (self.record.kind, self.record.name, self.record.known_addrs) = (kind, name, addrs);
        self.updated(common);
    }

    /// Anota lo que quiere ver el celular si cambia con la sesión abierta, para que al
    /// reconectar se siga viendo lo mismo.
    fn follow_view(&mut self, msg: &CtlMsg) {
        match msg {
            CtlMsg::StartView(view) if view.stream == StreamKind::PcScreen => {
                self.want.view_pc = true;
                self.view = Some(view.clone());
            }
            CtlMsg::StopView { stream: StreamKind::PcScreen } => {
                self.want.view_pc = false;
                self.view = None;
            }
            _ => {}
        }
    }

    // --- Preguntar si está

    pub fn probe(&mut self, now: Instant) {
        self.probe.get_or_insert(Probe::new(now));
    }

    fn check_probe<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        let in_use = self.address();
        let connected = self.current.as_ref().filter(|_| self.status == Status::Connected);
        let reachable = match connected.and_then(|link| link.path) {
            Some(PathInfo { kind: PathKind::Local, .. }) => Reachability::Local,
            Some(_) => Reachability::Cloud,
            None => Reachability::None,
        };
        let Some(probe) = &mut self.probe else { return };
        if probe.is_over(now) {
            self.probe = None;
            common.world.emit(Event::Presence { peer: self.record.id, reachable, state: None });
        } else if probe.is_due(now) {
            // El sistema puede no avisar de que se salió de casa.
            common.refresh_interfaces();
            let near = |(addr, at): (SocketAddr, Instant)| now < at + STILL_NEAR && common.is_near(addr.ip());
            let reach = probe.reach(self.heard_from.is_some_and(near));
            probe.asked(common.ask_everywhere(&self.record, in_use, reach, &SignalBody::Probe));
        }
    }

    pub fn probe_answered<W: World>(
        &mut self,
        probe: u64,
        state: HostState,
        route: Route,
        common: &mut Common<W>,
    ) {
        if self.probe.as_ref().is_some_and(|asked| asked.is_answer(probe)) {
            self.probe = None;
            let reachable = common.reachability(route);
            common.world.emit(Event::Presence { peer: self.record.id, reachable, state: Some(state) });
            // Le dieron otra dirección, o hoy escucha en otro puerto. La próxima vez no habrá que buscarlo.
            let Route::Udp { remote, .. } = route else { return };
            let new = reachable == Reachability::Local && !self.record.known_addrs.contains(&remote);
            if new && self.know(remote, true) {
                self.updated(common);
            }
        }
    }

    // --- Enviar

    /// La sesión que sirve ahora mismo.
    fn active(&mut self, now: Instant) -> Option<&mut Session> {
        let link = self.current.as_mut().filter(|_| self.status == Status::Connected)?;
        link.wake = now;
        link.session.tick(now);
        Some(&mut link.session)
    }

    pub fn send_video(&mut self, stream: StreamKind, packet: &VideoPacket, now: Instant) {
        if let Some(session) = self.active(now) {
            session.send_video(stream, packet, now);
        }
        if let Some(link) = &mut self.current {
            link.video_at = Some(now);
        }
        if let Some(link) = &mut self.next {
            // No sale, pero así pedirá una clave en cuanto conecte.
            link.session.send_video(stream, packet, now);
        }
    }

    pub fn send_audio(&mut self, packet: &mirror_proto::ipc::AudioPacket, now: Instant) {
        if let Some(session) = self.active(now) {
            session.send_audio(packet, now);
        }
    }

    pub fn send_ctl(&mut self, msg: CtlMsg, now: Instant) {
        // Si la otra sesión ya está acordada, por esta podría perderse.
        let relieved = self.next.as_ref().is_some_and(Link::is_agreed);
        match self.status {
            Status::Connected if !relieved => {
                if let Some(session) = self.active(now) {
                    session.send_ctl(&msg);
                }
            }
            Status::Idle => log::debug!("mensaje de control sin conexión"),
            Status::Interrupted if is_action(&msg) => log::debug!("orden descartada durante un corte"),
            _ if self.held.len() < MAX_HELD => self.held.push_back(msg),
            _ => log::warn!("mensaje de control descartado: hay demasiados en espera"),
        }
    }

    fn release_held(&mut self, now: Instant) {
        if self.status == Status::Connected {
            for msg in std::mem::take(&mut self.held) {
                self.send_ctl(msg, now);
            }
        }
    }

    /// Mensaje de quien usa el núcleo.
    pub fn send_own_ctl<W: World>(&mut self, msg: CtlMsg, now: Instant, common: &Common<W>) {
        if !common.is_pc() {
            self.follow_view(&msg);
        }
        self.send_ctl(msg, now);
    }

    pub fn send_bulk(&mut self, msg: BulkMsg, now: Instant) {
        if let BulkMsg::Cancel { id: cancelled } = msg {
            // Con una subida lenta, lo que espera tardaría en salir, y si es pequeño llegaría entero.
            let theirs = |msg: &BulkMsg| match msg {
                BulkMsg::Chunk { id, .. } | BulkMsg::Done { id } => *id == cancelled,
                _ => false,
            };
            self.files.retain(|msg| !theirs(msg));
        }
        if self.active(now).is_none() {
            log::debug!("trozo de archivo sin conexión");
        } else if self.files.len() == MAX_FILES {
            log::error!("trozo de archivo descartado: hay demasiados en espera");
        } else {
            self.files.push_back(msg);
        }
    }

    /// Pasa a la sesión los trozos de archivo que quepan.
    fn feed_files(&mut self, now: Instant) {
        let Some(link) = &mut self.current else { return };
        while self.files.front().is_some_and(|msg| link.session.send_bulk(msg)) {
            self.files.pop_front();
            link.wake = now;
        }
    }

    pub fn send_input(&mut self, events: Vec<InputEvent>, now: Instant) {
        if let Some(session) = self.active(now) {
            session.send_input(events);
        }
    }

    /// Cada posición lleva el número siguiente, se envíe o no: quien la pide puede
    /// contarlas y saber a cuál se refiere [`CursorPos::echo`].
    pub fn send_pointer(&mut self, pos: Point, now: Instant) {
        self.pointer_seq = self.pointer_seq.wrapping_add(1);
        let seq = self.pointer_seq;
        self.send_rt(RtMsg::Pointer(PointerState { seq, pos }), now);
    }

    pub fn send_touches(&mut self, touches: Vec<TouchPoint>, now: Instant) {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        let seq = self.touch_seq;
        self.send_rt(RtMsg::TouchMove { seq, touches }, now);
    }

    /// Se renumera: si el agente que lo captura se reinicia, su cuenta vuelve a empezar.
    pub fn send_cursor(&mut self, cursor: CursorPos, now: Instant) {
        self.cursor_seq = self.cursor_seq.wrapping_add(1);
        let seq = self.cursor_seq;
        self.send_rt(RtMsg::Cursor(CursorPos { seq, ..cursor }), now);
    }

    pub fn send_rt(&mut self, msg: RtMsg, now: Instant) {
        if let Some(session) = self.active(now) {
            session.send_rt(&msg);
        }
    }

    pub fn request_keyframe(&mut self, stream: StreamKind, now: Instant) {
        if let Some(session) = self.active(now) {
            session.request_keyframe(stream);
        }
    }

    pub fn set_bitrate_limits(&mut self, min_bps: u32, max_bps: u32, now: Instant) {
        self.bitrate_limits = Some((min_bps, max_bps));
        for link in [&mut self.current, &mut self.next].into_iter().flatten() {
            link.session.set_bitrate_limits(min_bps, max_bps);
            link.wake = now;
        }
    }
}

impl Link {
    /// La dirección desde la que habló el otro equipo funciona en los dos sentidos,
    /// aunque él no la conozca; y la nuestra, aunque no la hayamos anunciado.
    fn accept_route<W: World>(&mut self, route: Route, theirs: &IceParams, common: &Common<W>) {
        let Route::Udp { local, remote } = route else { return };
        if theirs.candidates.iter().all(|c| c.addr != remote) {
            let near = common.is_near(remote.ip());
            let kind = if near { CandidateKind::Host } else { CandidateKind::Reflexive };
            self.session.add_remote_candidate(IceCandidate { addr: remote, kind });
        }
        let is_broadcast = |ip| common.interfaces.iter().any(|i| i.broadcast.map(Into::into) == Some(ip));
        if let Some(ip) = local.filter(|ip| !ip.is_unspecified() && !is_broadcast(*ip)) {
            if common.interfaces.iter().all(|i| i.ip != ip) {
                self.session.local_params(&[common.host(ip)]);
            }
        }
    }
}

/// Anota la hora de un mensaje. Falso si es algo más viejo que el último: se quedó por el camino.
pub(super) fn in_order(last_ms: &mut u64, sent_ms: u64) -> bool {
    let late = last_ms.checked_sub(sent_ms).is_some_and(|ms| (1..REORDERED_MS).contains(&ms));
    if !late {
        *last_ms = sent_ms;
    }
    !late
}

/// Órdenes que, como un clic, no deben ejecutarse tarde.
fn is_action(msg: &CtlMsg) -> bool {
    use CtlMsg::*;
    matches!(msg, TypeText { .. } | SecureAttention | Power { .. } | CancelPower)
}

/// Deja salir lo que una sesión tenga por enviar, sin atender lo que cuente.
fn flush<W: World>(session: &mut Session, now: Instant, common: &mut Common<W>) {
    loop {
        match session.poll(now) {
            SessionOutput::Transmit { source, destination, data } => {
                common.world.send(Some(source.ip()), destination, &data);
            }
            SessionOutput::Event(_) => {}
            SessionOutput::Wait(_) => return,
        }
    }
}
