//! Entrada que no se puede perder: clics, teclas y texto.
//!
//! Cada mensaje repite todo lo que el otro lado aún no confirmó, así que perder
//! uno cuesta media ida y vuelta y no el segundo entero de un reenvío de SCTP.

use mirror_proto::session::{InputEvent, RtMsg};
use std::collections::VecDeque;

/// Con la cabecera del mensaje, el total queda por debajo de 1000 bytes.
const MAX_EVENTS_LEN: usize = 985;
const MAX_TEXT_LEN: usize = 900;
/// Tope de mensajes por ronda, para no inundar la red con un atraso largo.
const MAX_ROUND: usize = 8;
/// Agrupa las ráfagas: un ratón de 1000 Hz no necesita 1000 mensajes por segundo.
const MIN_SPACING_US: u64 = 2_000;
const MIN_REPEAT_US: u32 = 8_000;
const MAX_REPEAT_US: u32 = 60_000;
/// Un salto mayor que cualquier atraso posible es otra numeración.
const MAX_BACKLOG: u32 = 1 << 20;

#[derive(Debug)]
struct Round {
    next: usize,
    messages_left: usize,
}

#[derive(Debug)]
pub struct InputSender {
    /// Número del primer evento sin confirmar.
    first: u32,
    /// Eventos sin confirmar, con su tamaño en el mensaje.
    pending: VecDeque<(InputEvent, usize)>,
    round: Option<Round>,
    /// Cuántos de los pendientes ya salieron alguna vez.
    sent: usize,
    /// Cuántos pudo recibir ya el otro lado, aunque no conste. A diferencia de `sent`,
    /// no vuelve a cero en un relevo.
    exposed: usize,
    /// La última ronda no pudo incluirlo todo: lo demás espera una confirmación.
    full: bool,
    last_round_us: Option<u64>,
    repeat_us: u64,
    /// El otro lado ya confirmó algo, así que sabe dónde empieza la numeración.
    anchored: bool,
    /// Se envió algo que quizá haya que soltar.
    used: bool,
}

impl InputSender {
    /// `first_seq` conviene que sea distinto en cada emisor: así el receptor
    /// nota que la app se reinició y no toma lo nuevo por repetido.
    pub fn new(first_seq: u32) -> Self {
        Self {
            first: first_seq,
            pending: VecDeque::new(),
            round: None,
            sent: 0,
            exposed: 0,
            full: false,
            last_round_us: None,
            repeat_us: 0,
            anchored: false,
            used: false,
        }
    }

    /// No queda nada por confirmar.
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn push(&mut self, event: InputEvent) {
        match event {
            InputEvent::Text(text) if text.len() > MAX_TEXT_LEN => {
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let (part, tail) = rest.split_at(rest.floor_char_boundary(MAX_TEXT_LEN));
                    self.push_one(InputEvent::Text(part.to_owned()));
                    rest = tail;
                }
            }
            event => self.push_one(event),
        }
    }

    fn push_one(&mut self, event: InputEvent) {
        let size = mirror_proto::encode(&event).len();
        self.pending.push_back((event, size));
        self.used = true;
    }

    /// El otro lado ya tiene todo lo anterior a `next`. Devuelve si eso es algo nuevo.
    pub fn ack(&mut self, next: u32) -> bool {
        let confirmed = next.wrapping_sub(self.first) as usize;
        if confirmed > self.pending.len() {
            return false;
        }
        self.pending.drain(..confirmed);
        self.first = next;
        self.anchored = true;
        self.sent = self.sent.saturating_sub(confirmed);
        self.exposed = self.exposed.saturating_sub(confirmed);
        self.full = false;
        if let Some(round) = &mut self.round {
            round.next = round.next.saturating_sub(confirmed);
        }
        if self.pending.is_empty() {
            self.round = None;
        }
        confirmed > 0
    }

    /// Mensaje que toca enviar ahora. Llamar hasta que devuelva `None`.
    pub fn due(&mut self, now_us: u64, rtt_us: u32) -> Option<RtMsg> {
        if self.deadline_us()? > now_us {
            return None;
        }
        let round = self.round.get_or_insert_with(|| {
            self.last_round_us = Some(now_us);
            self.repeat_us = now_us + (rtt_us / 2).clamp(MIN_REPEAT_US, MAX_REPEAT_US) as u64;
            // Mientras no haya confirmación, solo el principio: si se perdiera el
            // primer mensaje, el receptor tomaría el segundo por el comienzo.
            Round { next: 0, messages_left: if self.anchored { MAX_ROUND } else { 1 } }
        });
        let start = round.next;
        let mut size = 0;
        let events: Vec<_> = self
            .pending
            .range(start..)
            .take_while(|(_, len)| {
                size += len;
                size <= MAX_EVENTS_LEN
            })
            .map(|(event, _)| event.clone())
            .collect();
        round.next += events.len();
        round.messages_left -= 1;
        self.sent = self.sent.max(round.next);
        self.exposed = self.exposed.max(round.next);
        let complete = round.next == self.pending.len();
        if complete || round.messages_left == 0 {
            self.full = !complete;
            self.round = None;
        }
        Some(RtMsg::Input { first_seq: self.first.wrapping_add(start as u32), events })
    }

    /// Cuándo hay que volver a llamar a [`Self::due`].
    pub fn deadline_us(&self) -> Option<u64> {
        if self.pending.is_empty() {
            return None;
        }
        let last = self.last_round_us.unwrap_or(0);
        if self.round.is_some() {
            return Some(last);
        }
        let unsent = self.sent < self.pending.len() && !self.full;
        Some(match self.last_round_us {
            None => 0,
            Some(last) if unsent => self.repeat_us.min(last + MIN_SPACING_US),
            Some(_) => self.repeat_us,
        })
    }

    /// Todo lo pendiente sale ya, sin esperar a que se agrupe ni a que toque repetirlo.
    pub fn hurry(&mut self) {
        self.round = None;
        self.last_round_us = None;
    }

    /// Prepara el relevo a una sesión nueva: conserva la numeración y lo no
    /// confirmado, y lo reenvía desde el principio.
    pub fn restart(&mut self) {
        self.round = None;
        self.sent = 0;
        self.full = false;
        self.last_round_us = None;
        self.anchored = false;
    }

    /// Olvida lo que no se confirmó y deja en su lugar la orden de soltarlo todo.
    ///
    /// Parte de lo olvidado pudo llegar sin que conste, y el receptor se salta los
    /// números que ya conoce. Por eso cada hueco se rellena con esa misma orden, más una
    /// que seguro es nueva; el receptor las entrega como una sola.
    pub fn discard(&mut self) {
        if !std::mem::take(&mut self.used) {
            return;
        }
        self.pending.clear();
        (0..=self.exposed).for_each(|_| self.push(InputEvent::ReleaseAll));
        self.restart();
    }

    /// Saca lo que aún no confirmó el otro lado, sin perder la numeración.
    pub fn take_pending(&mut self) -> impl Iterator<Item = InputEvent> + '_ {
        self.restart();
        self.pending.drain(..).map(|(event, _)| event)
    }
}

/// Entrega cada evento una sola vez y en orden.
#[derive(Debug, Default)]
pub struct InputReceiver {
    /// Próximo evento esperado; `None` hasta el primer mensaje.
    next: Option<u32>,
}

impl InputReceiver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Devuelve los eventos que aún no se habían entregado.
    pub fn receive(&mut self, first: u32, events: Vec<InputEvent>) -> Vec<InputEvent> {
        let expected = match self.next {
            Some(next) if next.wrapping_sub(first) <= MAX_BACKLOG => next,
            // Falta algo anterior: llegará en la próxima repetición.
            Some(next) if first.wrapping_sub(next) <= MAX_BACKLOG => return Vec::new(),
            _ => first,
        };
        let known = expected.wrapping_sub(first) as usize;
        let mut fresh: Vec<_> = events.into_iter().skip(known).collect();
        self.next = Some(expected.wrapping_add(fresh.len() as u32));
        // Tras un corte vienen varias seguidas: ver `InputSender::discard`.
        fresh.dedup_by(|a, b| (&*a, &*b) == (&InputEvent::ReleaseAll, &InputEvent::ReleaseAll));
        fresh
    }

    /// Confirmación de lo entregado; se envía tras cada mensaje recibido.
    pub fn ack(&self) -> RtMsg {
        RtMsg::InputAck { next_seq: self.next.unwrap_or(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::{KeyCode, MouseButton, Point};

    const RTT: u32 = 40_000;

    fn wheel(n: usize) -> InputEvent {
        InputEvent::Wheel { dx: (n / 1000) as i16, dy: (n % 1000) as i16 }
    }

    fn click(down: bool) -> InputEvent {
        InputEvent::Button { button: MouseButton::Left, down, pos: Point { x: 9, y: 9 } }
    }

    fn unpack(msg: RtMsg) -> (u32, Vec<InputEvent>) {
        let size = mirror_proto::encode(&msg).len();
        assert!(size <= 1000, "{size} bytes");
        match msg {
            RtMsg::Input { first_seq, events } => (first_seq, events),
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }

    fn drain(sender: &mut InputSender, now: u64) -> Vec<(u32, Vec<InputEvent>)> {
        std::iter::from_fn(|| sender.due(now, RTT).map(unpack)).collect()
    }

    fn next_of(ack: RtMsg) -> u32 {
        match ack {
            RtMsg::InputAck { next_seq } => next_seq,
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }

    #[test]
    fn envia_de_inmediato_y_repite_hasta_confirmar() {
        let mut sender = InputSender::new(700);
        assert!(sender.deadline_us().is_none() && sender.due(0, RTT).is_none());

        sender.push(click(true));
        assert!(sender.deadline_us().unwrap() <= 1_000);
        assert_eq!(drain(&mut sender, 1_000), [(700, vec![click(true)])]);
        assert_eq!(sender.deadline_us(), Some(21_000), "repite a la mitad de la ida y vuelta");
        assert!(drain(&mut sender, 20_999).is_empty());

        sender.push(click(false));
        assert_eq!(drain(&mut sender, 9_000), [(700, vec![click(true), click(false)])]);
        assert_eq!(drain(&mut sender, 29_000), [(700, vec![click(true), click(false)])]);

        sender.ack(701);
        assert_eq!(drain(&mut sender, 49_000), [(701, vec![click(false)])]);
        sender.ack(702);
        assert!(sender.deadline_us().is_none());
        assert!(drain(&mut sender, 1_000_000).is_empty());
    }

    #[test]
    fn con_prisa_sale_todo_sin_esperar() {
        let mut sender = InputSender::new(0);
        sender.push(click(true));
        assert_eq!(drain(&mut sender, 1_000).len(), 1);
        sender.push(click(false));
        assert!(drain(&mut sender, 1_100).is_empty(), "espera por si llega más");
        sender.hurry();
        assert_eq!(drain(&mut sender, 1_100), [(0, vec![click(true), click(false)])]);
    }

    #[test]
    fn el_intervalo_de_repeticion_tiene_limites() {
        for (rtt, interval) in [(1_000, 8_000), (40_000, 20_000), (900_000, 60_000)] {
            let mut sender = InputSender::new(0);
            sender.push(click(true));
            assert!(sender.due(5_000, rtt).is_some());
            assert!(sender.due(5_000, rtt).is_none());
            assert_eq!(sender.deadline_us(), Some(5_000 + interval));
        }
    }

    #[test]
    fn una_rafaga_no_inunda_la_red() {
        let mut sender = InputSender::new(0);
        let mut sent = Vec::new();
        for i in 0..1000u64 {
            sender.push(wheel(i as usize));
            let now = 1_000_000 + i * 100;
            if !drain(&mut sender, now).is_empty() {
                sent.push(now);
            }
        }
        assert!(sent.len() <= 51, "{} envíos en 100 ms", sent.len());
        assert_eq!(sent[0], 1_000_000, "el primero no espera");
    }

    #[test]
    fn el_texto_largo_se_parte_sin_romper_caracteres() {
        let text = "ñandú 🙂 «ágil» ".repeat(200);
        let mut sender = InputSender::new(0);
        let mut receiver = InputReceiver::new();
        sender.push(InputEvent::Text(text.clone()));
        let mut out = String::new();
        for round in 0..50 {
            for (first, events) in drain(&mut sender, round * 60_000) {
                for event in receiver.receive(first, events) {
                    let InputEvent::Text(part) = event else { panic!("solo se envió texto") };
                    out.push_str(&part);
                }
            }
            sender.ack(next_of(receiver.ack()));
        }
        assert_eq!(out, text);
        assert!(sender.deadline_us().is_none());
    }

    /// Una red que pierde, duplica y desordena.
    #[test]
    fn cada_evento_llega_una_vez_y_en_orden() {
        let mut random = 0x9E37_79B9_7F4A_7C15u64;
        let mut roll = move |n: u64| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random % n
        };
        let mut sender = InputSender::new(u32::MAX - 500);
        let mut receiver = InputReceiver::new();
        type Delivery = (u64, Result<(u32, Vec<InputEvent>), u32>);
        let mut network: Vec<Delivery> = Vec::new();
        let mut delivered = Vec::new();
        let mut pushed = 0;
        for now in (0..20_000_000u64).step_by(1_000) {
            if pushed < 3000 && roll(3) == 0 {
                sender.push(wheel(pushed));
                pushed += 1;
            }
            while let Some(msg) = sender.due(now, RTT) {
                for _ in 0..=roll(2) {
                    if roll(10) >= 4 {
                        network.push((now + 10_000 + roll(30_000), Ok(unpack(msg.clone()))));
                    }
                }
            }
            network.sort_by_key(|(at, _)| *at);
            while network.first().is_some_and(|(at, _)| *at <= now) {
                match network.remove(0).1 {
                    Ok((first, events)) => {
                        delivered.extend(receiver.receive(first, events));
                        if roll(10) >= 4 {
                            network.push((now + 10_000 + roll(30_000), Err(next_of(receiver.ack()))));
                        }
                    }
                    Err(ack) => _ = sender.ack(ack),
                }
            }
        }
        let expected: Vec<_> = (0..3000).map(wheel).collect();
        assert_eq!(delivered.len(), expected.len());
        assert!(delivered == expected, "orden alterado");
        assert!(sender.deadline_us().is_none());
    }

    #[test]
    fn confirmaciones_viejas_o_absurdas_se_ignoran() {
        let mut sender = InputSender::new(100);
        sender.push(click(true));
        sender.push(click(false));
        drain(&mut sender, 0);
        for bogus in [99, 103, 0, u32::MAX, 100 + (1 << 31)] {
            sender.ack(bogus);
        }
        assert_eq!(drain(&mut sender, 60_000), [(100, vec![click(true), click(false)])]);
    }

    /// Si se perdiera el primer mensaje, el receptor tomaría el segundo por el
    /// principio y los eventos anteriores desaparecerían.
    #[test]
    fn hasta_la_primera_confirmacion_solo_sale_el_principio() {
        let mut sender = InputSender::new(0);
        for i in 0..1000 {
            sender.push(wheel(i));
        }
        let first_round = drain(&mut sender, 0);
        assert_eq!(first_round.len(), 1);
        assert_eq!(first_round[0].0, 0);
        let got = first_round[0].1.len() as u32;
        sender.ack(got);
        let second_round = drain(&mut sender, 60_000);
        assert!(second_round.len() > 1);
        assert_eq!(second_round[0].0, got);
    }

    #[test]
    fn un_hueco_espera_a_que_se_repita_lo_anterior() {
        let mut receiver = InputReceiver::new();
        assert_eq!(receiver.receive(10, vec![wheel(0)]).len(), 1);
        assert!(receiver.receive(12, vec![wheel(2)]).is_empty());
        assert_eq!(next_of(receiver.ack()), 11);
        assert_eq!(receiver.receive(10, vec![wheel(0), wheel(1), wheel(2)]), [wheel(1), wheel(2)]);
        assert!(receiver.receive(10, vec![wheel(0), wheel(1)]).is_empty());
        assert_eq!(next_of(receiver.ack()), 13);
    }

    /// La app del otro lado se reinició: su numeración empieza en otro sitio.
    #[test]
    fn un_emisor_nuevo_no_se_toma_por_repetido() {
        let mut receiver = InputReceiver::new();
        receiver.receive(5_000_000, vec![InputEvent::Key { code: KeyCode::CTRL, down: true }]);
        for first in [77, 3_000_000_000] {
            assert_eq!(receiver.receive(first, vec![click(true)]), [click(true)]);
            assert_eq!(next_of(receiver.ack()), first + 1);
        }
    }

    /// Lo pulsado mientras no había red no debe ejecutarse al volver, haya llegado o no
    /// lo último que salió.
    #[test]
    fn descartar_deja_solo_la_orden_de_soltar() {
        // Cuántos mensajes de antes del corte llegaron, y cuántos cortes seguidos hay.
        for (arrived, cuts) in [(0, 1), (1, 1), (2, 1), (2, 3)] {
            let (mut sender, mut receiver) = (InputSender::new(u32::MAX - 1), InputReceiver::new());
            let mut delivered = Vec::new();
            for i in 0..3 {
                sender.push(wheel(i));
                for (first, events) in drain(&mut sender, 100_000 * i as u64) {
                    if i < arrived {
                        // Llegó, pero la confirmación se perdió.
                        delivered.extend(receiver.receive(first, events));
                    }
                }
            }
            assert_eq!(delivered, (0..arrived).map(wheel).collect::<Vec<_>>());
            for cut in 0..cuts {
                sender.push(click(true));
                sender.discard();
                // Sale otra vez, y también se pierde.
                assert_eq!(drain(&mut sender, 1_000_000 * (cut + 1)).len(), 1);
            }
            sender.push(wheel(7));
            delivered.clear();
            for round in 0..5 {
                for (first, events) in drain(&mut sender, 10_000_000 + round * 100_000) {
                    delivered.extend(receiver.receive(first, events));
                }
                sender.ack(next_of(receiver.ack()));
            }
            assert_eq!(delivered, [InputEvent::ReleaseAll, wheel(7)], "llegaron {arrived}, {cuts} cortes");
            assert!(sender.is_idle());
        }
    }

    #[test]
    fn quien_nunca_envio_nada_no_tiene_nada_que_soltar() {
        let mut sender = InputSender::new(5);
        sender.discard();
        assert!(sender.is_idle() && sender.due(0, RTT).is_none());
    }

    #[test]
    fn numeros_al_limite_no_rompen() {
        let mut receiver = InputReceiver::new();
        assert_eq!(receiver.receive(u32::MAX, vec![wheel(0), wheel(1)]).len(), 2);
        assert_eq!(next_of(receiver.ack()), 1);
        assert_eq!(receiver.receive(u32::MAX, vec![wheel(0), wheel(1), wheel(2)]), [wheel(2)]);
        assert!(receiver.receive(2, Vec::new()).is_empty());
    }
}
