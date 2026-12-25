//! La puerta por la que un celular se une a este PC: cuándo está abierta, qué código enseña, a quién
//! atiende y cuándo pregunta al usuario. Del acuerdo en sí se ocupa [`crate::pairing`].
//!
//! Reglas que la guían:
//! - Cerrada no contesta a nadie. Solo repite su respuesta a quien acaba de unirse, por si se perdió.
//! - Solo atiende a vecinos. La invitación del cable es la excepción: quien la trae tuvo los dos
//!   equipos delante.
//! - El celular pregunta y repite; ella contesta lo mismo a lo repetido. De quien solo preguntó no
//!   guarda nada, salvo de aquel cuyo número está pidiendo.
//! - El usuario ve un solo celular a la vez. Los demás oyen «espera» y les toca cuando ese termina.
//! - Windows no pregunta por uno mientras el usuario atiende a otro. Quien ve el código en la pantalla ve
//!   también el nombre del celular cuyo número se pide, y con ese nombre recibiría el sí que era para él.
//!   Pero si nadie escribe ese número, quien trae el código pasa delante: si no, cualquiera en la Wi-Fi
//!   podría impedir que se use.
//! - Un código es para un celular. Si dos distintos lo demuestran, alguien más lo leyó: no entra
//!   ninguno y se cambia, porque el usuario no podría distinguirlos por el nombre.
#![forbid(unsafe_code)]

use super::common::{Common, World};
use super::signals::Wake;
use crate::api::{Event, PairingError, PeerRecord};
use crate::crypto::random;
use crate::identity::Identity;
use crate::pairing::{clean_name, digest_of, Agreement, Digits, Partner, Secret};
use mirror_proto::pairing::*;
use mirror_proto::{decode, DeviceKind};
use std::mem::replace;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Lo más que puede estar abierta.
const OPEN_TIME: Duration = Duration::from_secs(600);
/// Lo que se enseña cada código, y lo que vale después: quizá lo estaban leyendo.
const CODE_TIME: Duration = Duration::from_secs(120);
const CODE_GRACE: Duration = Duration::from_secs(10);
/// Windows espera 60 segundos a que el usuario conteste. Con margen, para no adelantarse a él.
const DECISION_TIME: Duration = Duration::from_secs(65);
/// Un celular insiste cada segundo: si calla todo esto, ya no está.
const SILENCE: Duration = Duration::from_secs(10);
/// Lo mismo mientras Windows pregunta por él, y lo que se espera después para preguntar por otro que trae el código. Más
/// de lo que él aguanta sin oír a este PC (`join::PATIENCE`): el otro puede llevar el mismo nombre, y para entonces el
/// primero tiene que haber dejado de decir que falta aceptar.
const SILENCE_ASKED: Duration = Duration::from_secs(13);
/// Lo que se le da al usuario para escribir el número de un celular cuando otro espera con el código. Si no
/// escribe ninguno, es que ese celular no es suyo.
const NUMBER_TIME: Duration = Duration::from_secs(45);
/// Durante cuánto se le repite a quien se unió que ya está dentro.
const JOINED_TIME: Duration = Duration::from_secs(60);
/// Peticiones fallidas que la cierran.
const MAX_FAILURES: u32 = 5;
/// Peticiones de cerca que se dejan a medias. Con más, alguien está molestando: solo queda el código.
const MAX_ABANDONED: u32 = 10;
/// Direcciones de este PC que se le cuentan a quien se une.
const MAX_HOSTS: usize = 3;

/// Dónde está un celular, y desde qué dirección de este PC se le contesta.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub remote: SocketAddr,
    pub local: Option<IpAddr>,
}

#[derive(Default)]
pub(super) struct Door {
    open: Option<Open>,
    joined: Option<Joined>,
    /// El último por el que preguntó Windows, y cuándo se le oyó. Puede no saber que ya terminó: alguien pudo cortar el
    /// aviso.
    asked: Option<(Partner, Instant)>,
}

/// Lo último que se le dijo a quien se unió, y a qué contestaba. Si se pierde y no se repite, el PC lo
/// tendría por unido y él no lo sabría.
struct Joined {
    session: PairSession,
    agreement: Agreement,
    reply: Vec<u8>,
    /// Llegó de otra red, con la invitación del cable.
    from_afar: bool,
    until: Instant,
}

struct Open {
    /// Distingue a este PC entre los que contesten a una búsqueda.
    id: PairSession,
    /// No cambia mientras esté abierta: va dentro de respuestas que tienen que repetirse iguales.
    name: String,
    cable: bool,
    closes: Instant,
    code: Code,
    previous: Option<Code>,
    view: View,
    failures: u32,
    abandoned: u32,
    /// A quiénes se les dijo que no, y qué se le dijo a cada uno.
    refused: Vec<(Agreement, Vec<u8>)>,
    /// Hay que cerrarla, y por qué.
    over: Option<PairingError>,
}

/// Un secreto que se enseña y lo que depende de él.
struct Code {
    bytes: Zeroizing<[u8; 16]>,
    secret: Secret,
    session: PairSession,
    /// De aquí sale la respuesta a cada petición, siempre la misma.
    seed: Zeroizing<[u8; 32]>,
    until: Instant,
}

/// Lo que ve el usuario.
enum View {
    Code,
    /// Un celular cercano, mientras se escribe su número.
    Asking(Asking),
    /// Uno que demostró saber el secreto, mientras se acepta en Windows.
    Deciding(Deciding),
}

struct Asking {
    session: PairSession,
    ask: Ask,
    place: Place,
    heard: Instant,
    left: u8,
    /// La respuesta hecha con el número escrito, hasta que el celular diga si era ese.
    answer: Option<Agreement>,
    /// El usuario ya escribió alguno: tiene delante ese celular.
    typed: bool,
    /// Desde cuándo espera detrás otro que trae el código.
    behind: Option<Instant>,
}

struct Deciding {
    token: u32,
    until: Instant,
    candidate: Candidate,
}

/// Un celular que demostró quién es y que sabe el secreto.
struct Candidate {
    phone: Partner,
    agreement: Agreement,
    /// [`digest_of`] del último datagrama con el que lo demostró. Mientras espera, lo repite cifrado de nuevo.
    proof: [u8; 8],
    session: PairSession,
    by_code: bool,
    place: Place,
    heard: Instant,
}

impl Door {
    /// La abre, o empieza de cero si ya lo estaba.
    pub fn open<W: World>(&mut self, cable: bool, now: Instant, common: &mut Common<W>) {
        self.close(common);
        common.refresh_interfaces();
        let code = Code::new(cable, now);
        let open = Open {
            id: random(),
            name: clean_name(&common.name, "PC"),
            cable,
            closes: if cable { code.until } else { now + OPEN_TIME },
            code,
            previous: None,
            view: View::Code,
            failures: 0,
            abandoned: 0,
            refused: Vec::new(),
            over: None,
        };
        open.show_code(None, now, common);
        self.open = Some(open);
    }

    /// El usuario ya no quiere unir a nadie.
    pub fn close<W: World>(&mut self, common: &mut Common<W>) {
        if let Some(Open { view: View::Deciding(deciding), .. }) = self.open.take() {
            deciding.candidate.dismiss(Refusal::Expired, common);
        }
    }

    /// Si hay algo que decirle a quien escribe con esa sesión. De fuera de la red, solo a quien trae la
    /// invitación del cable.
    pub fn admits(&self, session: PairSession, near: bool, now: Instant) -> bool {
        let joined = self.joined.as_ref().filter(|joined| now < joined.until && joined.session == session);
        if near {
            return self.open.is_some() || joined.is_some();
        }
        joined.is_some_and(|joined| joined.from_afar)
            || self.open.as_ref().is_some_and(|open| open.cable && open.code.is(session))
    }

    /// El usuario escribió el número que ve en el celular.
    pub fn number<W: World>(
        &mut self,
        digits: &str,
        now: Instant,
        identity: &Identity,
        common: &mut Common<W>,
    ) {
        if let Some(open) = &mut self.open {
            open.number(digits, now, identity, common);
        }
        self.settle(common);
    }

    /// El usuario contestó en Windows. Devuelve al celular si con eso queda unido.
    pub fn decide<W: World>(
        &mut self,
        token: u32,
        yes: bool,
        now: Instant,
        common: &mut Common<W>,
    ) -> Option<PeerRecord> {
        let open = self.open.as_mut()?;
        let Some(candidate) = open.view.take_candidate(token) else {
            log::info!("la respuesta de Windows llegó cuando ya no hacía falta");
            return None;
        };
        if yes {
            return Some(self.welcome(candidate, now, common));
        }
        open.turn_down(candidate, PairingError::Declined, now, common);
        self.settle(common);
        None
    }

    /// Atiende un datagrama que pasó por [`Self::admits`]. `known`: si ese celular ya estaba unido.
    /// Devuelve al celular si con eso queda unido.
    pub fn receive<W: World>(
        &mut self,
        (packet, datagram): (PairPacket, &[u8]),
        place: Place,
        now: Instant,
        identity: &Identity,
        known: impl Fn(&Partner) -> bool,
        common: &mut Common<W>,
    ) -> Option<PeerRecord> {
        let repeated = |joined: &&Joined| now < joined.until && joined.agreement.check(datagram).is_some();
        if let Some(joined) = self.joined.as_ref().filter(repeated) {
            place.send(&joined.reply, common);
            return None;
        }
        let open = self.open.as_mut()?;
        match packet.kind {
            PairKind::Seek => open.sought(packet, place, now, common),
            PairKind::Ask => open.asked(packet, place, now, identity, common),
            PairKind::Wrong => open.not_that_number(packet, now, common),
            PairKind::PhoneProof => {
                if let Some(candidate) = open.proved((packet, datagram), place, now, identity, common) {
                    if known(&candidate.phone) {
                        return Some(self.welcome(candidate, now, common));
                    }
                    let deciding = matches!(open.view, View::Deciding(_));
                    let recent = self.asked.as_ref().filter(|(_, heard)| now < *heard + SILENCE_ASKED);
                    let confusing = recent.is_some_and(|(last, _)| !last.is(&candidate.phone));
                    // De cerca no hay duda: el usuario acaba de escribir su número.
                    if !deciding && candidate.by_code && confusing {
                        candidate.wait(common);
                    } else {
                        open.consider(candidate, now, common);
                    }
                }
            }
            // Las demás las envía un PC.
            _ => {}
        }
        if let View::Deciding(Deciding { candidate, .. }) = &open.view {
            self.asked = Some((candidate.phone.clone(), candidate.heard));
        }
        self.settle(common);
        None
    }

    /// Deja entrar a un celular y cierra la puerta.
    fn welcome<W: World>(
        &mut self,
        candidate: Candidate,
        now: Instant,
        common: &mut Common<W>,
    ) -> PeerRecord {
        self.close(common);
        self.asked = None;
        let hosts = common.interfaces.iter().map(|i| i.ip).filter(IpAddr::is_ipv4).take(MAX_HOSTS);
        let hosts = hosts.map(|ip| SocketAddr::new(ip, common.port));
        let told = Accept {
            addrs: hosts.chain(common.mapped).collect(),
            macs: common.macs(),
            cloud_url: common.cloud_url.clone(),
        };
        let Candidate { phone, agreement, session, place, .. } = candidate;
        let reply = agreement.accept(&told);
        place.send(&reply, common);
        let near = common.is_near(place.remote.ip());
        self.joined = Some(Joined { session, agreement, reply, from_afar: !near, until: now + JOINED_TIME });
        PeerRecord {
            known_addrs: near.then_some(place.remote).into_iter().collect(),
            cloud_url: common.cloud_url.clone(),
            ..phone.record(common.world.unix_ms())
        }
    }

    /// La cierra si lo que acaba de pasar la deja sin nada que hacer.
    fn settle<W: World>(&mut self, common: &mut Common<W>) {
        if let Some(reason) = self.open.as_ref().and_then(|open| open.over) {
            self.open = None;
            common.world.emit(Event::PairingEnded { paired: None, reason: Some(reason) });
        }
    }

    /// Cambiaron las direcciones de este PC, y el código las lleva dentro.
    pub fn moved<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        if let Some(open) = &self.open {
            open.show_code(None, now, common);
        }
    }

    pub fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) -> Wake {
        if let Some(open) = &mut self.open {
            open.advance(now, common);
        }
        self.settle(common);
        self.open.as_ref().map(|open| open.wake(now)).unwrap_or_default()
    }
}

impl Open {
    // --- Lo que llega

    /// Si se atiende a quien no trae código. Quien prepara un celular por cable no espera a ningún otro.
    fn takes_near(&self) -> bool {
        !self.cable && self.abandoned < MAX_ABANDONED
    }

    fn sought<W: World>(&self, packet: PairPacket, place: Place, now: Instant, common: &mut Common<W>) {
        if !self.takes_near() || now >= self.closes || packet.session != [0; 8] {
            return;
        }
        if let Ok(Seek { tag }) = decode(packet.body) {
            let here = Here { tag, name: self.name.clone() };
            place.send(&pair_datagram(PairKind::Here, self.id, &here), common);
        }
    }

    fn asked<W: World>(
        &mut self,
        packet: PairPacket,
        place: Place,
        now: Instant,
        identity: &Identity,
        common: &mut Common<W>,
    ) {
        let session = packet.session;
        let Some(ask) = decode::<Ask>(packet.body).ok().filter(|ask| ask.kind != DeviceKind::Pc) else {
            return;
        };
        if now >= self.closes {
            return;
        }
        if !ask.near {
            let code = self.code_of(session, now);
            if let Some(agreement) = code.and_then(|code| code.answer(&ask, &self.name, identity)) {
                place.send(agreement.proof(), common);
            }
            return;
        }
        if !self.takes_near() {
            return;
        }
        let wait = pair_datagram(PairKind::Prompt, session, &());
        if let View::Asking(asking) = &mut self.view {
            if (asking.session, &asking.ask) == (session, &ask) {
                (asking.heard, asking.place) = (now, place);
                let reply = asking.answer.as_ref().map_or(&wait[..], Agreement::proof);
                return place.send(reply, common);
            }
            if asking.place.remote == place.remote {
                // El mismo celular empezó de nuevo: el número que se pedía ya no lo enseña nadie.
                self.gone(now, common);
            }
        }
        if self.over.is_some() || !self.takes_near() {
            return;
        }
        if matches!(self.view, View::Code) {
            let asking = Asking {
                session,
                ask,
                place,
                heard: now,
                left: DIGIT_TRIES,
                answer: None,
                typed: false,
                behind: None,
            };
            asking.tell(common);
            self.view = View::Asking(asking);
        }
        place.send(&wait, common);
    }

    fn number<W: World>(&mut self, digits: &str, now: Instant, identity: &Identity, common: &mut Common<W>) {
        let View::Asking(asking) = &mut self.view else { return };
        if asking.answer.is_some() {
            return log::info!("el celular aún no contestó al número anterior");
        }
        let Some(digits) = Digits::parse(digits) else { return asking.tell(common) };
        asking.typed = true;
        let (secret, seed) = (Secret::of_digits(&digits), Zeroizing::new(random()));
        match Agreement::new(identity, &self.name, &secret, &seed, asking.session, &asking.ask) {
            Some(answer) => {
                asking.place.send(answer.proof(), common);
                asking.answer = Some(answer);
            }
            // Lo que pidió no lo pudo enviar Slipcast.
            None => self.fail(PairingError::NoAnswer, now, common),
        }
    }

    fn not_that_number<W: World>(&mut self, packet: PairPacket, now: Instant, common: &mut Common<W>) {
        let (View::Asking(asking), Ok(Wrong { proof })) = (&mut self.view, decode(packet.body)) else {
            return;
        };
        let this_one = |answer: &Agreement| digest_of(answer.proof()) == proof;
        if asking.session != packet.session || !asking.answer.as_ref().is_some_and(this_one) {
            return;
        }
        asking.answer = None;
        asking.heard = now;
        asking.left -= 1;
        if asking.left > 0 {
            return asking.tell(common);
        }
        self.fail(PairingError::WrongDigits, now, common);
    }

    /// Un celular dice quién es. Si lo demuestra y es algo nuevo, lo devuelve.
    fn proved<W: World>(
        &mut self,
        (packet, datagram): (PairPacket, &[u8]),
        place: Place,
        now: Instant,
        identity: &Identity,
        common: &mut Common<W>,
    ) -> Option<Candidate> {
        if let View::Deciding(Deciding { candidate, .. }) = &mut self.view {
            if candidate.agreement.check(datagram).is_some() {
                (candidate.heard, candidate.place, candidate.proof) = (now, place, digest_of(datagram));
                candidate.confirm(common);
                return None;
            }
        }
        if let Some((_, reply)) = self.refused.iter().find(|(said, _)| said.check(datagram).is_some()) {
            place.send(reply, common);
            return None;
        }
        if now >= self.closes {
            return None;
        }
        let (session, (ask, _)) = (packet.session, Ask::take(packet.body)?);
        let by_code = !ask.near;
        let (agreement, phone) = if by_code {
            // No se guardó lo que se le contestó, pero sale otra vez de lo que pidió, que viene repetido.
            let agreement = self.code_of(session, now)?.answer(&ask, &self.name, identity)?;
            let phone = agreement.check(datagram)?;
            (agreement, phone)
        } else {
            let View::Asking(asking) = &mut self.view else { return None };
            // Una falsa no debe estropear la respuesta que espera a la buena.
            let phone = asking.answer.as_ref()?.check(datagram)?;
            (asking.answer.take()?, phone)
        };
        let proof = digest_of(datagram);
        Some(Candidate { phone, agreement, proof, session, by_code, place, heard: now })
    }

    // --- Lo que se decide

    /// Pregunta al usuario por un celular, o lo hace esperar.
    fn consider<W: World>(&mut self, candidate: Candidate, now: Instant, common: &mut Common<W>) {
        if let View::Asking(asking) = &mut self.view {
            // Desde el mismo sitio es el mismo celular, que cambió de idea y leyó el código.
            if candidate.by_code && candidate.place.remote != asking.place.remote {
                let since = *asking.behind.get_or_insert(now);
                if asking.typed || now < since + NUMBER_TIME {
                    return candidate.wait(common);
                }
                self.gone(now, common);
            }
        }
        let View::Deciding(current) = &mut self.view else {
            candidate.confirm(common);
            let (name, kind) = (candidate.phone.name.clone(), candidate.phone.kind);
            let token = u32::from_le_bytes(random());
            common.world.emit(Event::PairingApproval { token, name, kind });
            self.view = View::Deciding(Deciding { token, until: now + DECISION_TIME, candidate });
            return;
        };
        if current.candidate.phone.is(&candidate.phone) {
            // El mismo empezó de nuevo, y la pregunta que hay en pantalla sigue siendo la suya.
            candidate.confirm(common);
            current.candidate = candidate;
        } else if current.candidate.by_code && candidate.by_code {
            log::warn!("dos celulares usaron el mismo código: alguien más lo leyó");
            self.fail(PairingError::Reused, now, common);
            self.refuse(candidate, PairingError::Reused, common);
        } else {
            candidate.wait(common);
        }
    }

    /// El celular cuyo número se pedía ya no está, o no es de nadie que esté delante. Si no se llegó a escribir
    /// ninguno, no hubo intento.
    fn gone<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        if matches!(&self.view, View::Asking(asking) if !asking.typed) {
            self.abandoned += 1;
            self.view = View::Code;
            return self.show_code(Some(PairingError::NoAnswer), now, common);
        }
        self.fail(PairingError::NoAnswer, now, common);
    }

    /// Lo que está a la vista terminó sin unir a nadie.
    fn fail<W: World>(&mut self, reason: PairingError, now: Instant, common: &mut Common<W>) {
        match replace(&mut self.view, View::Code) {
            View::Deciding(Deciding { candidate, .. }) => self.turn_down(candidate, reason, now, common),
            _ => self.count_failure(reason, now, common),
        }
    }

    fn turn_down<W: World>(
        &mut self,
        candidate: Candidate,
        reason: PairingError,
        now: Instant,
        common: &mut Common<W>,
    ) {
        if candidate.by_code {
            // Quien lo usó lo sigue sabiendo.
            (self.code, self.previous) = (Code::new(self.cable, now), None);
        }
        self.count_failure(reason, now, common);
        self.refuse(candidate, reason, common);
    }

    /// Tras un fallo se vuelve a enseñar el código, salvo que toque cerrar.
    fn count_failure<W: World>(&mut self, reason: PairingError, now: Instant, common: &mut Common<W>) {
        self.failures += 1;
        self.over = if self.failures >= MAX_FAILURES {
            Some(PairingError::TooManyAttempts)
        } else {
            (self.cable || now >= self.closes).then_some(reason)
        };
        if self.over.is_none() {
            self.show_code(Some(reason), now, common);
        }
    }

    fn refuse<W: World>(&mut self, candidate: Candidate, reason: PairingError, common: &mut Common<W>) {
        let why = match reason {
            PairingError::Declined => Refusal::Declined,
            _ if self.over == Some(PairingError::TooManyAttempts) => Refusal::TooMany,
            _ => Refusal::Expired,
        };
        if self.over.is_some() {
            return candidate.dismiss(why, common);
        }
        let reply = candidate.agreement.refuse(why);
        candidate.place.send(&reply, common);
        self.refused.push((candidate.agreement, reply));
    }

    // --- El código

    /// El código al que pertenece una sesión, si aún vale.
    fn code_of(&self, session: PairSession, now: Instant) -> Option<&Code> {
        let mut codes = [Some(&self.code), self.previous.as_ref()].into_iter().flatten();
        codes.find(|code| code.is(session) && now < code.until + CODE_GRACE)
    }

    /// `ended`: cómo acabó la petición que estaba a la vista, si acaba de terminar.
    fn show_code<W: World>(&self, ended: Option<PairingError>, now: Instant, common: &mut Common<W>) {
        let v4 = |ip| if let IpAddr::V4(ip) = ip { Some(ip) } else { None };
        let mut ips: Vec<_> = common.interfaces.iter().filter_map(|i| v4(i.ip)).take(INVITE_IPS).collect();
        let mapped = common.mapped.filter(|addr| self.cable && addr.port() == common.port);
        if let Some(ip) = mapped.and_then(|addr| v4(addr.ip())) {
            // Por cable pueden estar en redes distintas, y entonces solo sirve la que abrió el router.
            ips.truncate(INVITE_IPS - 1);
            ips.push(ip);
        }
        let invite = PairInvite {
            cable: self.cable,
            secret: *self.code.bytes,
            pc: std::array::from_fn(|i| common.me.0[i]),
            ips,
            port: common.port,
        };
        let ttl = self.code.until.min(self.closes).saturating_duration_since(now);
        common.world.emit(Event::Invite { text: invite.to_text(), ttl, ended });
    }

    // --- Tiempo

    fn advance<W: World>(&mut self, now: Instant, common: &mut Common<W>) {
        match &self.view {
            View::Asking(asking) if now >= asking.heard + SILENCE => self.gone(now, common),
            View::Deciding(deciding) if now >= deciding.candidate.heard + SILENCE_ASKED => {
                self.fail(PairingError::NoAnswer, now, common);
            }
            View::Deciding(deciding) if now >= deciding.until => {
                self.fail(PairingError::Expired, now, common);
            }
            _ => {}
        }
        if self.over.is_some() {
            return;
        }
        if now >= self.closes {
            // A quien ya solo le falta el sí del usuario se le espera.
            let deciding = matches!(self.view, View::Deciding(_));
            self.over = (!deciding).then_some(PairingError::Expired);
            return;
        }
        self.previous.take_if(|code| now >= code.until + CODE_GRACE);
        if now >= self.code.until {
            self.previous = Some(replace(&mut self.code, Code::new(self.cable, now)));
            self.show_code(None, now, common);
        }
    }

    fn wake(&self, now: Instant) -> Wake {
        let mut wake = Wake::default();
        match &self.view {
            View::Code => wake.at(self.closes),
            View::Asking(asking) => wake.at(self.closes.min(asking.heard + SILENCE)),
            View::Deciding(deciding) => {
                wake.at(deciding.until.min(deciding.candidate.heard + SILENCE_ASKED));
            }
        }
        // Después solo se espera un sí: los códigos ya no cambian, y mirar el reloj por ellos sería no
        // parar de mirarlo.
        if now < self.closes {
            wake.at(self.previous.as_ref().map(|code| code.until + CODE_GRACE));
            wake.at(Some(self.code.until).filter(|until| *until < self.closes));
        }
        wake
    }
}

impl View {
    fn take_candidate(&mut self, token: u32) -> Option<Candidate> {
        match replace(self, Self::Code) {
            Self::Deciding(deciding) if deciding.token == token => Some(deciding.candidate),
            other => {
                *self = other;
                None
            }
        }
    }
}

impl Asking {
    /// Pide al usuario el número.
    fn tell<W: World>(&self, common: &mut Common<W>) {
        let name = clean_name(&self.ask.name, "Celular");
        common.world.emit(Event::PairingAsk { name, left: self.left });
    }
}

impl Code {
    fn new(cable: bool, now: Instant) -> Self {
        let bytes = Zeroizing::new(random());
        let secret = Secret::of_code(cable, &bytes);
        let session = secret.session();
        Self { bytes, secret, session, seed: Zeroizing::new(random()), until: now + CODE_TIME }
    }

    fn is(&self, session: PairSession) -> bool {
        self.session.ct_eq(&session).into()
    }

    /// Lo que se le contesta a una petición. No se guarda: si la repite, sale otra vez igual.
    fn answer(&self, ask: &Ask, name: &str, identity: &Identity) -> Option<Agreement> {
        Agreement::new(identity, name, &self.secret, &self.seed, self.session, ask)
    }
}

impl Candidate {
    /// Le cuenta que falta que el usuario acepte.
    fn confirm<W: World>(&self, common: &mut Common<W>) {
        self.place.send(&self.agreement.confirm(self.proof), common);
    }

    /// Le toca cuando termine el que está a la vista.
    fn wait<W: World>(self, common: &mut Common<W>) {
        self.place.send(&pair_datagram(PairKind::Prompt, self.session, &()), common);
    }

    /// Le dice que no cuando ya nadie va a repetírselo.
    fn dismiss<W: World>(self, why: Refusal, common: &mut Common<W>) {
        let reply = self.agreement.refuse(why);
        (0..2).for_each(|_| self.place.send(&reply, common));
    }
}

impl Place {
    fn send<W: World>(self, datagram: &[u8], common: &mut Common<W>) {
        common.world.send(self.local, self.remote, datagram);
    }
}
