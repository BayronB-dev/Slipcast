//! Empaquetado y reconstrucción de los cuadros de video.
//!
//! El receptor entrega en orden y nunca un cuadro que dependa de otro que falta.
//! Un hueco tiene tres salidas: se repara reenviando solo los trozos perdidos; si
//! vence el plazo, se avisa a quien codifica para que el próximo cuadro no use
//! los perdidos como referencia; o llega antes un cuadro clave.

use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::{MissingChunks, StreamKind};
use mirror_proto::video::{
    ChunkHeader, CHUNK_HEADER_LEN, CHUNK_PAYLOAD_LEN, FLAG_FEC, FLAG_KEYFRAME, FLAG_RECOVERY,
    MAX_RECOVERY_REACH, RECOVERY_REACH_SHIFT,
};
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::ops::Range;

/// Cuadros a medio armar. A 120 por segundo aún supera el plazo máximo de un hueco.
const MAX_FRAMES: usize = 32;
/// Muy por encima de una clave de 4K; protege la memoria de una cabecera corrupta.
const MAX_FRAME_LEN: usize = 8 * 1024 * 1024;
/// Plazo de un hueco antes de darlo por perdido.
const MIN_LIMIT_US: u64 = 12_000;
const MAX_LIMIT_US: u64 = 150_000;
/// Sin nada detrás que delate el hueco, se espera más que las pausas de 40 ms
/// que el espaciador de str0m puede hacer dentro de un mismo cuadro.
const TAIL_US: u64 = 60_000;
const MIN_REPEAT_US: u64 = 30_000;
const MAX_REPEAT_US: u64 = 250_000;
/// Para que la petición quepa en un mensaje de 1000 bytes.
const MAX_PARTS: usize = 90;
/// Si faltan tantos cuadros enteros hubo un corte: repararlos costaría más que pedir
/// uno nuevo que no dependa de ellos.
const OUTAGE_FRAMES: usize = 4;
/// Más tiempo que este sin recibir nada, con video en marcha, es un corte.
const QUIET_US: u64 = 60_000;
/// Con más retardo que este no hay tiempo de repetir lo que se pierda: se duplica.
pub(crate) const SLOW_RTT_US: u32 = 10_000;

/// Separación entre las dos copias de algo que no se puede perder.
pub(crate) fn double_gap_us(rtt_us: u32) -> u64 {
    (rtt_us / 8).clamp(2_000, 10_000) as u64
}

/// Parte un cuadro en trozos de tamaño casi igual, con su cabecera. Devuelve
/// una lista vacía si el cuadro no tiene datos o es absurdamente grande.
pub fn packetize(stream: StreamKind, packet: &VideoPacket) -> Vec<Vec<u8>> {
    split(stream, packet, packet.frame_id, MAX_RECOVERY_REACH).collect()
}

/// Como [`packetize`], con el número de cuadro que verá el receptor. Si es de
/// recuperación, solo depende de los anteriores a `frame_id - reach`.
pub(crate) fn split<T: From<Vec<u8>>>(
    stream: StreamKind,
    packet: &VideoPacket,
    frame_id: u32,
    reach: u32,
) -> impl Iterator<Item = T> + '_ {
    let len = packet.data.len();
    let count = if len > MAX_FRAME_LEN { 0 } else { len.div_ceil(CHUNK_PAYLOAD_LEN) };
    let mut header = ChunkHeader {
        flags: if packet.keyframe { FLAG_KEYFRAME } else { 0 }
            | if packet.recovery && reach > 0 { recovery_flags(reach) } else { 0 },
        stream,
        codec: packet.codec,
        fec_count: 0,
        frame_id,
        capture_us: packet.capture_us as u32,
        index: 0,
        count: count as u16,
        frame_len: len as u32,
    };
    (0..count).map(move |index| {
        header.index = index as u16;
        let mut head = [0; CHUNK_HEADER_LEN];
        header.write(&mut head);
        T::from([&head[..], &packet.data[span(len, count, index)]].concat())
    })
}

fn recovery_flags(reach: u32) -> u8 {
    FLAG_RECOVERY | (reach.min(MAX_RECOVERY_REACH) as u8) << RECOVERY_REACH_SHIFT
}

/// Lugar de un trozo en el cuadro: los primeros llevan un byte más si el reparto
/// no es exacto.
fn span(len: usize, count: usize, index: usize) -> Range<usize> {
    let (base, extra) = (len / count, len % count);
    let start = index * base + index.min(extra);
    start..start + base + usize::from(index < extra)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Assembled {
    /// La hora de captura solo trae sus 32 bits bajos.
    Frame { packet: VideoPacket, first_us: u64, complete_us: u64 },
    /// No llegaron a tiempo: el próximo cuadro no debe depender de ellos.
    Lost { first: u32, last: u32 },
    /// Sin un cuadro clave no se puede mostrar nada.
    KeyframeNeeded,
}

#[derive(Clone, Copy, Debug)]
enum Chunk {
    /// Nada indica todavía que debiera haber llegado.
    Expected,
    Missing(Hole),
    Received,
}

#[derive(Clone, Copy, Debug)]
struct Hole {
    noticed_us: u64,
    /// Cuándo pedir el reenvío.
    ask_us: u64,
    asked: u8,
}

impl Hole {
    /// Si toca pedir el reenvío, y programa la siguiente vez.
    ///
    /// Con una red lenta solo hay tiempo para un intento antes de que venza el
    /// plazo, así que la petición va dos veces, separadas por si las pérdidas
    /// vienen en ráfaga. Quien reenvía reconoce la repetida.
    fn ask(&mut self, now_us: u64, rtt_us: u32) -> bool {
        if self.ask_us > now_us {
            return false;
        }
        let retry_us = rtt_us as u64 + (rtt_us as u64 / 4).max(5_000);
        let double_us = if rtt_us > SLOW_RTT_US { double_gap_us(rtt_us) } else { 0 };
        self.asked = self.asked.wrapping_add(1);
        let first_of_two = double_us > 0 && self.asked % 2 == 1;
        self.ask_us = now_us + if first_of_two { double_us } else { retry_us - double_us };
        true
    }
}

#[derive(Debug)]
struct Frame {
    header: ChunkHeader,
    data: Vec<u8>,
    chunks: Vec<Chunk>,
    /// Trozos que aún no llegan.
    left: usize,
    /// De esos, los que ya se dan por perdidos.
    missing: usize,
    /// Por debajo de este índice ya se anotaron todos los huecos.
    seen: usize,
    first_us: u64,
    last_us: u64,
}

impl Frame {
    fn new(header: ChunkHeader, now_us: u64) -> Self {
        let count = header.count as usize;
        Self {
            header,
            data: vec![0; header.frame_len as usize],
            chunks: vec![Chunk::Expected; count],
            left: count,
            missing: 0,
            seen: 0,
            first_us: now_us,
            last_us: now_us,
        }
    }

    /// Un trozo posterior a `end` ya llegó: lo que falta antes se perdió o viene
    /// desordenado.
    fn notice(&mut self, end: usize, hole: Hole) {
        for chunk in self.chunks.iter_mut().take(end).skip(self.seen) {
            if matches!(chunk, Chunk::Expected) {
                *chunk = Chunk::Missing(hole);
                self.missing += 1;
            }
        }
        self.seen = self.seen.max(end);
    }

    fn store(&mut self, index: usize, data: &[u8], now_us: u64) {
        let range = span(self.data.len(), self.chunks.len(), index);
        let (Some(chunk), Some(target)) = (self.chunks.get_mut(index), self.data.get_mut(range)) else {
            return;
        };
        if matches!(chunk, Chunk::Received) || target.len() != data.len() {
            return;
        }
        self.missing -= usize::from(matches!(chunk, Chunk::Missing(_)));
        self.left -= 1;
        *chunk = Chunk::Received;
        target.copy_from_slice(data);
        self.last_us = now_us;
    }

    fn holes(&self) -> impl Iterator<Item = Hole> + '_ {
        let scanned = if self.missing > 0 { self.chunks.as_slice() } else { &[] };
        scanned.iter().filter_map(|chunk| match chunk {
            Chunk::Missing(hole) => Some(*hole),
            _ => None,
        })
    }

    fn has_unseen_tail(&self) -> bool {
        self.left > 0 && self.seen < self.chunks.len()
    }
}

#[derive(Debug)]
enum Slot {
    /// No llegó ningún trozo, pero sí de un cuadro posterior.
    Absent(Hole),
    Known(Frame),
}

impl Slot {
    /// Desde cuándo falta algo de este cuadro.
    fn since(&self) -> Option<u64> {
        match self {
            Self::Absent(hole) => Some(hole.noticed_us),
            Self::Known(frame) => frame.holes().map(|h| h.noticed_us).min(),
        }
    }

    fn ask_us(&self) -> Option<u64> {
        match self {
            Self::Absent(hole) => Some(hole.ask_us),
            Self::Known(frame) => frame.holes().map(|h| h.ask_us).min(),
        }
    }

    fn known(&self) -> Option<&Frame> {
        match self {
            Self::Absent(_) => None,
            Self::Known(frame) => Some(frame),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    /// Se entrega el cuadro `next` en cuanto esté completo.
    Flowing,
    /// `next` se perdió: solo sirve un cuadro que no dependa de él.
    Recovering(Request),
    /// El decodificador está vacío: solo sirve una clave.
    NeedKey(Option<Request>),
}

/// Aviso enviado que sigue sin respuesta.
#[derive(Clone, Copy, Debug)]
struct Request {
    sent_us: u64,
    wait_us: u64,
}

/// Reconstruye un flujo de video a partir de sus trozos.
#[derive(Debug)]
pub struct Assembler {
    /// Mientras el video fluye hay una entrada por cada cuadro desde `next` hasta
    /// `newest`; si no, la primera es siempre un cuadro del que se puede arrancar.
    slots: BTreeMap<u64, Slot>,
    /// Los números de cuadro se extienden a 64 bits para olvidarse del desborde.
    next: u64,
    newest: Option<u64>,
    phase: Phase,
    /// Se acumuló más de lo que cabe: no tiene sentido agotar el plazo.
    overflow: bool,
    /// La app pidió una clave, aunque todavía no haya llegado nada.
    key_requested: bool,
    last_arrival_us: u64,
    rtt_us: u32,
}

impl Default for Assembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Assembler {
    pub fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            next: 0,
            newest: None,
            phase: Phase::NeedKey(None),
            overflow: false,
            key_requested: false,
            last_arrival_us: 0,
            rtt_us: 0,
        }
    }

    /// Trozo recibido por primera vez, en el orden en que se envió salvo desorden
    /// de la red: lo que falte antes de él se considera perdido.
    pub fn push(&mut self, payload: &[u8], now_us: u64) {
        if let Some((id, index)) = self.accept(payload, now_us) {
            let hole = self.hole(now_us);
            if let Some(Slot::Known(frame)) = self.slots.get_mut(&id) {
                frame.notice(index, hole);
                frame.seen = frame.seen.max(index + 1);
            }
        }
    }

    /// Trozo reenviado a petición de [`Self::missing`]; no dice nada de los demás.
    pub fn push_resent(&mut self, payload: &[u8], now_us: u64) {
        self.accept(payload, now_us);
    }

    fn accept(&mut self, payload: &[u8], now_us: u64) -> Option<(u64, usize)> {
        let (header, data) = ChunkHeader::read(payload)?;
        let (len, count, index) = (header.frame_len as usize, header.count as usize, header.index as usize);
        // Los trozos de corrección aún no se usan; un emisor futuro podría enviarlos.
        if header.flags & FLAG_FEC != 0 || index >= count || len > MAX_FRAME_LEN || len < count {
            return None;
        }
        if now_us > std::mem::replace(&mut self.last_arrival_us, now_us) + QUIET_US {
            // La red estuvo callada: el último aviso se perdió con todo lo demás.
            if let Phase::Recovering(request) | Phase::NeedKey(Some(request)) = &mut self.phase {
                request.wait_us = 0;
            }
        }
        let id = self.extend(header.frame_id);
        if self.newest.is_none_or(|newest| id > newest) {
            self.advance(id, now_us);
        }
        if !self.is_useful(id, header.flags) {
            return None;
        }
        let late = self.newest.is_some_and(|newest| id < newest);
        let hole = self.hole(now_us);
        let slot = match self.slots.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let mut frame = Frame::new(header, now_us);
                if late {
                    frame.notice(count, hole);
                }
                entry.insert(Slot::Known(frame))
            }
        };
        if let Slot::Absent(hole) = *slot {
            let mut frame = Frame::new(header, now_us);
            frame.notice(count, hole);
            *slot = Slot::Known(frame);
        }
        if let Slot::Known(frame) = slot {
            if (ChunkHeader { index: frame.header.index, ..header }) != frame.header {
                return None;
            }
            frame.store(index, data, now_us);
        }
        self.limit_backlog();
        Some((id, index))
    }

    fn extend(&self, id: u32) -> u64 {
        let reference = self.newest.unwrap_or((1 << 32) | id as u64);
        reference.wrapping_add_signed(id.wrapping_sub(reference as u32) as i32 as i64)
    }

    fn hole(&self, now_us: u64) -> Hole {
        Hole { noticed_us: now_us, ask_us: now_us + self.respite_us(), asked: 0 }
    }

    /// Un respiro por si solo es desorden.
    fn respite_us(&self) -> u64 {
        (self.rtt_us / 8).clamp(1_000, 5_000) as u64
    }

    /// Apareció el primer trozo de un cuadro nuevo: los anteriores ya se enviaron.
    fn advance(&mut self, id: u64, now_us: u64) {
        let hole = self.hole(now_us);
        for slot in self.slots.values_mut() {
            if let Slot::Known(frame) = slot {
                frame.notice(frame.chunks.len(), hole);
            }
        }
        let previous = self.newest.replace(id);
        if matches!(self.phase, Phase::Flowing) || !self.slots.is_empty() {
            self.fill(previous.map_or(id, |p| p + 1), id, hole);
        }
    }

    /// Anota como ausentes los cuadros de `from` a `to` (sin incluirlo) de los que
    /// no hay nada.
    fn fill(&mut self, from: u64, to: u64, hole: Hole) {
        if to.saturating_sub(from) > MAX_FRAMES as u64 {
            self.overflow = true;
            return;
        }
        for id in from..to {
            self.slots.entry(id).or_insert(Slot::Absent(hole));
        }
        self.limit_backlog();
    }

    fn limit_backlog(&mut self) {
        while self.slots.len() > MAX_FRAMES {
            self.slots.pop_first();
            match self.phase {
                Phase::Flowing => self.overflow = true,
                _ => self.drop_useless(),
            }
        }
    }

    /// Si un cuadro se puede mostrar aunque falten los inmediatamente anteriores.
    fn can_restart_at(&self, id: u64, flags: u8) -> bool {
        let independent_from = id.saturating_sub((flags >> RECOVERY_REACH_SHIFT) as u64);
        let recovers = flags & FLAG_RECOVERY != 0
            && !matches!(self.phase, Phase::NeedKey(_))
            && independent_from <= self.next;
        flags & FLAG_KEYFRAME != 0 || recovers
    }

    fn is_useful(&self, id: u64, flags: u8) -> bool {
        id >= self.next
            && match self.phase {
                Phase::Flowing => true,
                _ => {
                    self.can_restart_at(id, flags)
                        || self.slots.first_key_value().is_some_and(|(first, _)| id > *first)
                }
            }
    }

    /// Tras un corte, lo anterior al primer cuadro del que se puede arrancar sobra.
    fn drop_useless(&mut self) {
        let anchor = self
            .slots
            .iter()
            .find(|(id, slot)| slot.known().is_some_and(|f| self.can_restart_at(**id, f.header.flags)))
            .map(|(id, _)| *id);
        self.slots = anchor.map_or_else(BTreeMap::new, |id| self.slots.split_off(&id));
    }

    /// El decodificador empezó de cero: hasta la próxima clave no le sirve nada.
    pub fn restart(&mut self) {
        self.phase = Phase::NeedKey(None);
        self.key_requested = true;
        self.overflow = false;
        self.drop_useless();
    }

    /// Lo próximo que hay que hacer; llamar hasta que devuelva `None`.
    pub fn poll(&mut self, now_us: u64, rtt_us: u32) -> Option<Assembled> {
        self.rtt_us = rtt_us;
        self.notice_tail(now_us);
        if let Some(id) = self.ready() {
            return self.deliver(id, now_us);
        }
        if self.action_us()? > now_us {
            return None;
        }
        let request = |previous: Option<Request>| {
            let first_wait = (rtt_us as u64 * 5 / 4).clamp(MIN_REPEAT_US, MAX_REPEAT_US);
            let wait_us = previous.map_or(first_wait, |p| (p.wait_us * 2).clamp(first_wait, MAX_REPEAT_US));
            Request { sent_us: now_us, wait_us }
        };
        match self.phase {
            Phase::NeedKey(previous) => {
                self.phase = Phase::NeedKey(Some(request(previous)));
                return Some(Assembled::KeyframeNeeded);
            }
            Phase::Recovering(previous) => self.phase = Phase::Recovering(request(Some(previous))),
            Phase::Flowing => {
                self.phase = Phase::Recovering(request(None));
                self.overflow = false;
                self.drop_useless();
            }
        }
        Some(Assembled::Lost { first: self.next as u32, last: self.newest.unwrap_or(self.next) as u32 })
    }

    fn notice_tail(&mut self, now_us: u64) {
        let hole = self.hole(now_us);
        if let Some((_, Slot::Known(frame))) = self.slots.last_key_value() {
            if frame.has_unseen_tail() && now_us >= frame.last_us + TAIL_US {
                if let Some(Slot::Known(frame)) = self.slots.values_mut().next_back() {
                    frame.notice(frame.chunks.len(), hole);
                }
            }
        }
    }

    /// El cuadro que toca o, si falta, uno que permita seguir sin él.
    fn ready(&self) -> Option<u64> {
        let complete = |slot: &Slot| slot.known().is_some_and(|f| f.left == 0);
        if matches!(self.phase, Phase::Flowing) && self.slots.get(&self.next).is_some_and(complete) {
            return Some(self.next);
        }
        let mut restarts = self.slots.iter().filter_map(|(id, slot)| {
            let frame = slot.known().filter(|f| f.left == 0 && self.can_restart_at(*id, f.header.flags))?;
            Some((*id, frame.header.flags & FLAG_KEYFRAME != 0))
        });
        // Con varias opciones, la última clave: lo anterior a ella ya no aporta.
        let latest_key = restarts.clone().rfind(|(_, key)| *key);
        latest_key.or_else(|| restarts.next()).map(|(id, _)| id)
    }

    fn deliver(&mut self, id: u64, now_us: u64) -> Option<Assembled> {
        let later = self.slots.split_off(&(id + 1));
        let frame = match std::mem::replace(&mut self.slots, later).remove(&id)? {
            Slot::Known(frame) => frame,
            Slot::Absent(_) => return None,
        };
        self.next = id + 1;
        self.phase = Phase::Flowing;
        self.overflow = false;
        self.key_requested = false;
        self.fill(self.next, self.newest.map_or(self.next, |newest| newest + 1), self.hole(now_us));
        let header = frame.header;
        Some(Assembled::Frame {
            packet: VideoPacket {
                frame_id: header.frame_id,
                codec: header.codec,
                keyframe: header.flags & FLAG_KEYFRAME != 0,
                recovery: header.flags & FLAG_RECOVERY != 0,
                capture_us: header.capture_us as u64,
                encoded_us: header.capture_us as u64,
                data: frame.data,
            },
            first_us: frame.first_us,
            complete_us: frame.last_us,
        })
    }

    fn limit_us(&self) -> u64 {
        (self.rtt_us as u64 * 3 / 2).clamp(MIN_LIMIT_US, MAX_LIMIT_US)
    }

    /// Cuándo toca avisar de la pérdida, repetir el aviso o pedir una clave.
    fn action_us(&self) -> Option<u64> {
        let repeat = |request: Request| {
            // Si lo pedido ya está llegando, se le da su propio plazo.
            let arriving = self.slots.values().next().and_then(Slot::known);
            let hold = arriving.map_or(0, |frame| {
                let since = frame.holes().map(|h| h.noticed_us).min().unwrap_or(frame.last_us);
                since + self.limit_us()
            });
            Some(hold.max(request.sent_us + request.wait_us))
        };
        match self.phase {
            Phase::Flowing if self.overflow => Some(0),
            Phase::Flowing => {
                let absent = self.slots.values().filter(|slot| slot.known().is_none()).count();
                let patience = if absent >= OUTAGE_FRAMES { self.respite_us() } else { self.limit_us() };
                Some(self.slots.get(&self.next)?.since()? + patience)
            }
            Phase::Recovering(request) | Phase::NeedKey(Some(request)) => repeat(request),
            // Con la clave en camino no hay que pedir otra.
            Phase::NeedKey(None) if !self.slots.is_empty() => repeat(Request { sent_us: 0, wait_us: 0 }),
            Phase::NeedKey(None) => (self.key_requested || self.newest.is_some()).then_some(0),
        }
    }

    /// Trozos cuyo reenvío toca pedir ahora; llamar hasta que no devuelva nada.
    pub fn missing(&mut self, now_us: u64, rtt_us: u32) -> Vec<MissingChunks> {
        self.rtt_us = rtt_us;
        self.notice_tail(now_us);
        let mut parts: Vec<MissingChunks> = Vec::new();
        for (id, slot) in &mut self.slots {
            let frame_id = *id as u32;
            match slot {
                Slot::Absent(hole) => {
                    if hole.ask(now_us, rtt_us) {
                        parts.push(MissingChunks { frame_id, first: 0, count: 0 });
                    }
                }
                Slot::Known(frame) if frame.missing > 0 => {
                    for (index, chunk) in frame.chunks.iter_mut().enumerate() {
                        let Chunk::Missing(hole) = chunk else { continue };
                        if parts.len() >= MAX_PARTS || !hole.ask(now_us, rtt_us) {
                            continue;
                        }
                        match parts.last_mut() {
                            Some(p) if p.frame_id == frame_id && (p.first + p.count) as usize == index => {
                                p.count += 1
                            }
                            _ => parts.push(MissingChunks { frame_id, first: index as u16, count: 1 }),
                        }
                    }
                }
                _ => {}
            }
            if parts.len() >= MAX_PARTS {
                break;
            }
        }
        parts
    }

    /// Próximo momento en que [`Self::poll`] o [`Self::missing`] tendrán algo,
    /// aunque no llegue nada más.
    pub fn deadline_us(&self) -> Option<u64> {
        let asks = self.slots.values().filter_map(Slot::ask_us).min();
        let tail = self.slots.values().next_back().and_then(Slot::known);
        let tail = tail.filter(|f| f.has_unseen_tail()).map(|f| f.last_us + TAIL_US);
        [asks, tail, self.action_us()].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::Codec;

    const MS: u64 = 1_000;
    const RTT: u32 = 40_000;
    /// Plazo de un hueco con esa ida y vuelta: 1,5 veces.
    const LIMIT: u64 = 60 * MS;

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Key,
        Delta,
        Recovery,
    }
    use Kind::*;

    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    fn frame(id: u32, kind: Kind, len: usize) -> VideoPacket {
        let mut dice = Dice(id as u64 * 7919 + 13);
        VideoPacket {
            frame_id: id,
            codec: Codec::H264,
            keyframe: kind == Key,
            recovery: kind == Recovery,
            capture_us: 1_000 + id as u64 * 16_667,
            encoded_us: 1_000 + id as u64 * 16_667,
            data: (0..len).map(|_| dice.roll(256) as u8).collect(),
        }
    }

    fn chunks(packet: &VideoPacket) -> Vec<Vec<u8>> {
        packetize(StreamKind::PcScreen, packet)
    }

    fn send(a: &mut Assembler, packet: &VideoPacket, now: u64) {
        for chunk in chunks(packet) {
            a.push(&chunk, now);
        }
    }

    /// Envía el cuadro sin los trozos indicados.
    fn send_without(a: &mut Assembler, packet: &VideoPacket, lost: &[usize], now: u64) {
        for (i, chunk) in chunks(packet).iter().enumerate() {
            if !lost.contains(&i) {
                a.push(chunk, now);
            }
        }
    }

    fn poll_all(a: &mut Assembler, now: u64) -> Vec<Assembled> {
        std::iter::from_fn(|| a.poll(now, RTT)).collect()
    }

    fn ids(items: &[Assembled]) -> Vec<u32> {
        items
            .iter()
            .map(|item| match item {
                Assembled::Frame { packet, .. } => packet.frame_id,
                other => panic!("se esperaba un cuadro y salió {other:?}"),
            })
            .collect()
    }

    fn part(frame_id: u32, first: u16, count: u16) -> MissingChunks {
        MissingChunks { frame_id, first, count }
    }

    #[test]
    fn parte_en_trozos_casi_iguales() {
        for len in [1, 1119, 1120, 1121, 2240, 2241, 5000, 200_000] {
            let packet = frame(3, Key, len);
            let parts = chunks(&packet);
            assert_eq!(parts.len(), len.div_ceil(CHUNK_PAYLOAD_LEN));
            let sizes: Vec<_> = parts.iter().map(|p| p.len() - CHUNK_HEADER_LEN).collect();
            assert!(sizes.iter().max().unwrap() - sizes.iter().min().unwrap() <= 1, "{sizes:?}");
            let mut joined = Vec::new();
            for (i, part) in parts.iter().enumerate() {
                let (header, data) = ChunkHeader::read(part).expect("cabecera coherente");
                assert_eq!((header.index as usize, header.count as usize), (i, parts.len()));
                assert_eq!((header.flags, header.frame_id), (FLAG_KEYFRAME, 3));
                assert_eq!(header.capture_us, packet.capture_us as u32);
                joined.extend_from_slice(data);
            }
            assert_eq!(joined, packet.data);
        }
        assert!(chunks(&frame(0, Key, 0)).is_empty(), "un cuadro vacío no ocupa la red");
    }

    #[test]
    fn arma_cuadros_desordenados_y_repetidos() {
        let mut a = Assembler::new();
        let packet = frame(0, Key, 30_000);
        let mut parts = chunks(&packet);
        parts.reverse();
        parts.extend_from_within(..5);
        for (i, part) in parts.iter().enumerate() {
            a.push(part, 100 + i as u64);
        }
        let out = poll_all(&mut a, 1_000);
        assert_eq!(out, [Assembled::Frame { packet: packet.clone(), first_us: 100, complete_us: 126 }]);
        for part in chunks(&packet) {
            a.push(&part, 2_000);
        }
        assert!(poll_all(&mut a, 2_000).is_empty(), "un cuadro entregado no vuelve a salir");
    }

    #[test]
    fn entrega_en_orden_aunque_se_completen_al_reves() {
        let mut a = Assembler::new();
        send(&mut a, &frame(10, Key, 500), 0);
        assert_eq!(ids(&poll_all(&mut a, 0)), [10]);
        let (first, second) = (frame(11, Delta, 3_000), frame(12, Delta, 900));
        send_without(&mut a, &first, &[1], 10 * MS);
        send(&mut a, &second, 11 * MS);
        assert!(poll_all(&mut a, 11 * MS).is_empty());
        a.push(&chunks(&first)[1], 12 * MS);
        assert_eq!(ids(&poll_all(&mut a, 12 * MS)), [11, 12]);
    }

    #[test]
    fn un_hueco_vencido_se_da_por_perdido_y_espera_recuperacion() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send_without(&mut a, &frame(1, Delta, 5_000), &[2], 16 * MS);
        send(&mut a, &frame(2, Delta, 5_000), 33 * MS);
        assert!(poll_all(&mut a, 16 * MS + LIMIT - 1).is_empty());
        assert_eq!(poll_all(&mut a, 16 * MS + LIMIT), [Assembled::Lost { first: 1, last: 2 }]);

        // Lo que depende del cuadro perdido no debe llegar al decodificador.
        send(&mut a, &frame(3, Delta, 5_000), 80 * MS);
        a.push_resent(&chunks(&frame(1, Delta, 5_000))[2], 81 * MS);
        assert!(poll_all(&mut a, 82 * MS).is_empty());

        send(&mut a, &frame(4, Recovery, 5_000), 100 * MS);
        send(&mut a, &frame(5, Delta, 5_000), 101 * MS);
        assert_eq!(ids(&poll_all(&mut a, 101 * MS)), [4, 5]);
        assert!(poll_all(&mut a, 900 * MS).is_empty());
        assert_eq!(a.deadline_us(), None);
    }

    /// Un cuadro independiente de una pérdida posterior aún puede apoyarse en el que
    /// falta aquí; mostrarlo rompería la imagen hasta la próxima clave.
    #[test]
    fn una_recuperacion_que_se_apoya_en_lo_que_falta_no_sirve() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send(&mut a, &frame(2, Delta, 500), 10 * MS);
        let recovery = |id: u32, reach: u32| -> Vec<Vec<u8>> {
            split(StreamKind::PcScreen, &frame(id, Recovery, 500), id, reach).collect()
        };
        // Independiente solo desde el cuadro 3: usa el 2, que depende del 1.
        recovery(5, 2).iter().for_each(|c| a.push(c, 12 * MS));
        assert!(poll_all(&mut a, 12 * MS).is_empty());
        assert_eq!(poll_all(&mut a, 10 * MS + LIMIT), [Assembled::Lost { first: 1, last: 5 }]);
        recovery(6, 3).iter().for_each(|c| a.push(c, 71 * MS));
        assert!(poll_all(&mut a, 71 * MS).is_empty());
        recovery(7, 6).iter().for_each(|c| a.push(c, 90 * MS));
        assert_eq!(ids(&poll_all(&mut a, 90 * MS)), [7]);
        // Sin nada perdido, el alcance no importa.
        recovery(8, 1).iter().for_each(|c| a.push(c, 100 * MS));
        assert_eq!(ids(&poll_all(&mut a, 100 * MS)), [8]);
    }

    /// Si faltan varios cuadros enteros hubo un corte. Repararlo todo cuesta más que
    /// un cuadro nuevo, y mientras tanto la imagen sigue congelada.
    #[test]
    fn un_corte_se_avisa_enseguida() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send(&mut a, &frame(5, Delta, 500), 90 * MS);
        assert!(poll_all(&mut a, 90 * MS).is_empty(), "podría ser desorden");
        assert_eq!(poll_all(&mut a, 95 * MS), [Assembled::Lost { first: 1, last: 5 }]);
        assert!(a.missing(95 * MS, RTT).is_empty(), "lo perdido ya no se pide");
        send(&mut a, &frame(6, Recovery, 500), 150 * MS);
        assert_eq!(ids(&poll_all(&mut a, 150 * MS)), [6]);
        // Con menos cuadros merece la pena repararlo.
        send(&mut a, &frame(9, Delta, 500), 200 * MS);
        assert!(poll_all(&mut a, 240 * MS).is_empty());
        send(&mut a, &frame(7, Delta, 500), 245 * MS);
        send(&mut a, &frame(8, Delta, 500), 245 * MS);
        assert_eq!(ids(&poll_all(&mut a, 245 * MS)), [7, 8, 9]);
    }

    /// Los avisos enviados durante un corte se pierden con él. En cuanto vuelve a llegar
    /// algo hay que repetirlo, sin esperar el siguiente turno.
    #[test]
    fn al_volver_la_red_repite_el_aviso_perdido() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send(&mut a, &frame(2, Delta, 500), 10 * MS);
        let sent = |a: &mut Assembler, until: u64| -> Vec<u64> {
            (10..until).filter(|ms| !poll_all(a, ms * MS).is_empty()).collect()
        };
        assert_eq!(sent(&mut a, 160), [70, 120], "ya con espera creciente: el próximo, a los 220");
        send(&mut a, &frame(9, Delta, 500), 170 * MS);
        assert_eq!(poll_all(&mut a, 170 * MS), [Assembled::Lost { first: 1, last: 9 }]);
        send(&mut a, &frame(10, Delta, 500), 186 * MS);
        assert!(poll_all(&mut a, 186 * MS).is_empty(), "una sola vez");
        assert_eq!(poll_all(&mut a, 220 * MS), [Assembled::Lost { first: 1, last: 10 }]);
    }

    #[test]
    fn el_plazo_sigue_al_retardo_de_la_red() {
        for (rtt, limit) in [(0, 12), (2_000, 12), (40_000, 60), (90_000, 135), (900_000, 150)] {
            let mut a = Assembler::new();
            send(&mut a, &frame(0, Key, 10), 0);
            a.poll(0, rtt);
            send(&mut a, &frame(2, Delta, 10), 1_000_000);
            assert_eq!(a.poll(1_000_000 + limit * MS - 1, rtt), None, "ida y vuelta de {rtt}");
            assert!(matches!(
                a.poll(1_000_000 + limit * MS, rtt),
                Some(Assembled::Lost { first: 1, last: 2 })
            ));
        }
    }

    #[test]
    fn insiste_mientras_no_llegue_la_recuperacion() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send(&mut a, &frame(2, Delta, 500), 10 * MS);
        let mut reports = Vec::new();
        for ms in 0..400u64 {
            if ms % 16 == 0 {
                send(&mut a, &frame(3 + ms as u32 / 16, Delta, 500), ms * MS + 20 * MS);
            }
            for item in poll_all(&mut a, ms * MS + 20 * MS) {
                let Assembled::Lost { first, last } = item else { panic!("{item:?}") };
                assert_eq!(first, 1);
                reports.push((ms + 20, last));
            }
        }
        assert!((3..=9).contains(&reports.len()), "{reports:?}");
        assert!(reports.windows(2).all(|w| w[1].0 - w[0].0 >= RTT as u64 / 1000 && w[1].1 > w[0].1));
        send(&mut a, &frame(40, Key, 500), 500 * MS);
        assert_eq!(ids(&poll_all(&mut a, 500 * MS)), [40]);
    }

    #[test]
    fn una_clave_completa_salta_el_hueco_sin_esperar() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send(&mut a, &frame(2, Delta, 500), 10 * MS);
        send(&mut a, &frame(3, Key, 9_000), 12 * MS);
        send(&mut a, &frame(4, Delta, 500), 13 * MS);
        assert_eq!(ids(&poll_all(&mut a, 13 * MS)), [3, 4]);
    }

    #[test]
    fn pide_solo_lo_que_falta_y_reintenta() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        let packet = frame(1, Delta, 10 * CHUNK_PAYLOAD_LEN);
        send_without(&mut a, &packet, &[2, 3, 4, 7], 10 * MS);
        assert!(a.missing(10 * MS, RTT).is_empty(), "puede ser solo un desorden");
        let asked_at = a.deadline_us().unwrap();
        assert!((11 * MS..=15 * MS).contains(&asked_at), "{asked_at}");
        assert_eq!(a.missing(asked_at, RTT), [part(1, 2, 3), part(1, 7, 1)]);
        assert!(a.missing(asked_at, RTT).is_empty());
        let doubled = a.missing(asked_at + 5 * MS, RTT);
        assert_eq!(doubled, [part(1, 2, 3), part(1, 7, 1)], "la petición también se puede perder");
        assert!(a.missing(asked_at + 49 * MS, RTT).is_empty());

        for i in [2, 3, 7] {
            a.push_resent(&chunks(&packet)[i], asked_at + 40 * MS);
        }
        assert!(poll_all(&mut a, asked_at + 40 * MS).is_empty());
        let retry = a.missing(asked_at + 55 * MS, RTT);
        assert_eq!(retry, [part(1, 4, 1)], "solo lo que sigue faltando");
        a.push_resent(&chunks(&packet)[4], 10 * MS + LIMIT - 1);
        assert_eq!(ids(&poll_all(&mut a, 10 * MS + LIMIT - 1)), [1]);
    }

    #[test]
    fn pide_enteros_los_cuadros_de_los_que_no_llego_nada() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send(&mut a, &frame(3, Delta, 500), 10 * MS);
        assert_eq!(a.missing(15 * MS, RTT), [part(1, 0, 0), part(2, 0, 0)]);
        assert_eq!(a.missing(20 * MS, RTT), [part(1, 0, 0), part(2, 0, 0)]);
        // Del cuadro 1 solo llega una parte de lo reenviado.
        a.push_resent(&chunks(&frame(1, Delta, 3_000))[0], 50 * MS);
        send_resent(&mut a, &frame(2, Delta, 700), 50 * MS);
        assert_eq!(a.missing(69 * MS, RTT), [part(1, 1, 2)]);
        for chunk in &chunks(&frame(1, Delta, 3_000))[1..] {
            a.push_resent(chunk, 69 * MS);
        }
        assert_eq!(ids(&poll_all(&mut a, 69 * MS)), [1, 2, 3]);
    }

    fn send_resent(a: &mut Assembler, packet: &VideoPacket, now: u64) {
        for chunk in chunks(packet) {
            a.push_resent(&chunk, now);
        }
    }

    /// En la red local los reintentos caben de sobra dentro del plazo.
    #[test]
    fn en_red_local_reintenta_en_vez_de_duplicar() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        a.poll(0, 3_000);
        send_without(&mut a, &frame(1, Delta, 5_000), &[1], 10 * MS);
        let mut asked = Vec::new();
        for us in (10 * MS..22 * MS).step_by(250) {
            if !a.missing(us, 3_000).is_empty() {
                asked.push(us);
            }
        }
        assert_eq!(asked, [11 * MS, 19 * MS]);
    }

    /// El final del último cuadro no tiene nada detrás que delate el hueco.
    #[test]
    fn el_final_perdido_de_un_cuadro_se_pide_aunque_no_llegue_otro() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        send_without(&mut a, &frame(1, Delta, 5_000), &[4], 10 * MS);
        assert!(a.missing(40 * MS, RTT).is_empty(), "quizá aún se está enviando");
        let at = a.deadline_us().unwrap();
        assert!(at <= 90 * MS, "{at}");
        assert_eq!(a.missing(at, RTT), []);
        let at = a.deadline_us().unwrap();
        assert_eq!(a.missing(at, RTT), [part(1, 4, 1)]);
    }

    #[test]
    fn sin_clave_inicial_la_pide_y_no_entrega_nada() {
        let mut a = Assembler::new();
        assert_eq!(a.poll(0, RTT), None, "sin video no hay nada que pedir");
        assert_eq!(a.deadline_us(), None);
        send(&mut a, &frame(7, Delta, 3_000), 5 * MS);
        assert_eq!(poll_all(&mut a, 5 * MS), [Assembled::KeyframeNeeded]);
        assert!(a.missing(30 * MS, RTT).is_empty(), "no sirve de nada repararlo");
        send(&mut a, &frame(8, Recovery, 3_000), 20 * MS);
        assert!(poll_all(&mut a, 20 * MS).is_empty(), "una recuperación necesita cuadros previos");
        let again = a.deadline_us().unwrap();
        assert!((45 * MS..=120 * MS).contains(&again), "{again}");
        assert_eq!(poll_all(&mut a, again), [Assembled::KeyframeNeeded]);

        // La clave llega incompleta: se repara en vez de pedir otra.
        let key = frame(9, Key, 9_000);
        send_without(&mut a, &key, &[0, 5], again + 40 * MS);
        send(&mut a, &frame(10, Delta, 900), again + 41 * MS);
        assert!(poll_all(&mut a, again + 41 * MS).is_empty());
        assert_eq!(a.missing(again + 46 * MS, RTT), [part(9, 0, 1), part(9, 5, 1)]);
        a.push_resent(&chunks(&key)[0], again + 86 * MS);
        a.push_resent(&chunks(&key)[5], again + 86 * MS);
        assert_eq!(ids(&poll_all(&mut a, again + 86 * MS)), [9, 10]);
    }

    /// El decodificador se reinició: solo le sirve una clave.
    #[test]
    fn al_reiniciar_solo_vale_una_clave() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        send(&mut a, &frame(1, Delta, 500), 0);
        assert_eq!(ids(&poll_all(&mut a, 0)), [0, 1]);
        a.restart();
        assert_eq!(poll_all(&mut a, 1), [Assembled::KeyframeNeeded]);
        send(&mut a, &frame(2, Delta, 500), 2);
        send(&mut a, &frame(3, Recovery, 500), 3);
        assert!(poll_all(&mut a, 3).is_empty());
        send(&mut a, &frame(4, Key, 500), 4);
        assert_eq!(ids(&poll_all(&mut a, 4)), [4]);
    }

    #[test]
    fn un_atasco_largo_no_acumula_ni_bloquea() {
        let mut a = Assembler::new();
        send(&mut a, &frame(0, Key, 500), 0);
        poll_all(&mut a, 0);
        // Tras un corte llegan 100 cuadros de golpe, sin el primero.
        for id in 2..100 {
            send(&mut a, &frame(id, Delta, 500), 10 * MS);
        }
        let out = poll_all(&mut a, 10 * MS);
        assert_eq!(out, [Assembled::Lost { first: 1, last: 99 }]);
        // Tan atrás ningún codificador conserva referencias: solo vale una clave.
        send(&mut a, &frame(100, Recovery, 500), 50 * MS);
        send(&mut a, &frame(101, Key, 500), 60 * MS);
        assert_eq!(ids(&poll_all(&mut a, 60 * MS)), [101]);
    }

    #[test]
    fn cabeceras_contradictorias_o_enormes_no_rompen() {
        let mut a = Assembler::new();
        let good = frame(0, Key, 3_000);
        let raw = |h: ChunkHeader, len: usize| {
            let mut head = [0; CHUNK_HEADER_LEN];
            h.write(&mut head);
            head.into_iter().chain(std::iter::repeat_n(1u8, len)).collect::<Vec<u8>>()
        };
        let (header, _) = ChunkHeader::read(&chunks(&good)[0]).unwrap();
        a.push(&chunks(&good)[0], 0);
        a.push(&raw(ChunkHeader { index: 1, count: 9, frame_len: 9_000, ..header }, 1_000), 0);
        a.push(&raw(ChunkHeader { index: 1, ..header }, 7), 0);
        a.push(&raw(ChunkHeader { index: 1, codec: Codec::Hevc, ..header }, 1_000), 0);
        a.push(&raw(ChunkHeader { flags: FLAG_FEC, fec_count: 1, index: 3, ..header }, 1_000), 0);
        a.push(&raw(ChunkHeader { frame_id: 5, count: u16::MAX, frame_len: 70_000_000, ..header }, 1_000), 0);
        a.push(&raw(ChunkHeader { frame_id: u32::MAX, ..header }, 1_000), 0);
        a.push(&[], 0);
        for chunk in &chunks(&good)[1..] {
            a.push(chunk, 1);
        }
        let out = poll_all(&mut a, 1);
        let intact = matches!(&out[..], [Assembled::Frame { packet, .. }] if packet.data == good.data);
        assert!(intact, "un cuadro no se mezcla con cabeceras ajenas");
    }

    #[test]
    fn la_numeracion_puede_dar_la_vuelta() {
        let mut a = Assembler::new();
        for (i, id) in [u32::MAX - 1, u32::MAX, 0, 1].into_iter().enumerate() {
            send(&mut a, &frame(id, if i == 0 { Key } else { Delta }, 2_000), i as u64);
        }
        assert_eq!(ids(&poll_all(&mut a, 4)), [u32::MAX - 1, u32::MAX, 0, 1]);
        send(&mut a, &frame(3, Delta, 10), 5);
        assert_eq!(poll_all(&mut a, 5 + LIMIT), [Assembled::Lost { first: 2, last: 3 }]);
    }

    /// Red con pérdidas, desorden y duplicados frente a un codificador que
    /// atiende los avisos. Comprueba que nada llegue roto ni sin su referencia.
    #[test]
    fn nunca_entrega_un_cuadro_que_dependa_de_otro_que_falta() {
        for seed in 1..=20u64 {
            let mut dice = Dice(seed * 0x9E37_79B9);
            let mut a = Assembler::new();
            let mut wire: Vec<(u64, bool, Vec<u8>)> = Vec::new();
            let mut orders: Vec<(u64, Assembled)> = Vec::new();
            let mut resend: Vec<(u64, MissingChunks)> = Vec::new();
            let mut sent: Vec<VideoPacket> = Vec::new();
            let mut reference: Vec<Option<u32>> = Vec::new();
            let mut invalid_from: Option<u32> = None;
            let mut key_wanted = true;
            let mut decoded: Vec<u32> = Vec::new();
            let mut after_loss = false;
            for now in (0..6_000 * MS).step_by(500) {
                orders.retain(|(at, order)| {
                    if *at <= now {
                        match order {
                            Assembled::Lost { first, .. } => {
                                invalid_from = Some(invalid_from.map_or(*first, |f| f.min(*first)))
                            }
                            _ => key_wanted = true,
                        }
                    }
                    *at > now
                });
                if now % (16 * MS) == 0 {
                    let id = sent.len() as u32;
                    let good = invalid_from.take().map(|first| first.checked_sub(1));
                    let (kind, depends_on) = match good {
                        _ if key_wanted => (Key, None),
                        Some(Some(good)) => (Recovery, Some(good)),
                        Some(None) => (Key, None),
                        None => (Delta, Some(id - 1)),
                    };
                    key_wanted = false;
                    let packet = frame(id, kind, 1 + dice.roll(12_000) as usize);
                    for (i, chunk) in chunks(&packet).into_iter().enumerate() {
                        if dice.roll(100) >= 6 {
                            let jitter = if dice.roll(50) == 0 { dice.roll(9 * MS) } else { 0 };
                            wire.push((now + 20 * MS + i as u64 * 50 + jitter, false, chunk.clone()));
                            if dice.roll(40) == 0 {
                                wire.push((now + 22 * MS, false, chunk));
                            }
                        }
                    }
                    sent.push(packet);
                    reference.push(depends_on);
                }
                resend.retain(|(at, part)| {
                    if *at <= now {
                        let parts = chunks(&sent[part.frame_id as usize]);
                        let end =
                            if part.count == 0 { parts.len() } else { (part.first + part.count) as usize };
                        for chunk in &parts[part.first as usize..end] {
                            if dice.roll(100) >= 6 {
                                wire.push((now + 20 * MS, true, chunk.clone()));
                            }
                        }
                    }
                    *at > now
                });
                wire.sort_by_key(|(at, ..)| *at);
                while wire.first().is_some_and(|(at, ..)| *at <= now) {
                    let (_, resent, chunk) = wire.remove(0);
                    if resent {
                        a.push_resent(&chunk, now);
                    } else {
                        a.push(&chunk, now);
                    }
                }
                for item in poll_all(&mut a, now) {
                    match item {
                        Assembled::Frame { packet, .. } => {
                            let id = packet.frame_id as usize;
                            assert_eq!(packet, sent[id], "semilla {seed}: cuadro alterado");
                            assert!(decoded.last().is_none_or(|last| *last < packet.frame_id));
                            if let Some(needed) = reference[id] {
                                assert!(
                                    decoded.contains(&needed),
                                    "semilla {seed}: {id} depende de {needed}"
                                );
                            }
                            assert!(!after_loss || packet.keyframe || packet.recovery);
                            after_loss = false;
                            decoded.push(packet.frame_id);
                        }
                        order => {
                            after_loss = true;
                            if dice.roll(100) >= 6 {
                                orders.push((now + 20 * MS, order));
                            }
                        }
                    }
                }
                for part in a.missing(now, RTT) {
                    resend.push((now + 20 * MS, part));
                }
            }
            // Con 5,4 trozos por cuadro, el 2 % pierde dos veces el mismo trozo y
            // cada vez se saltan unos 9 cuadros: lo normal es entregar 320 de 375.
            assert!(decoded.len() > 250, "semilla {seed}: solo {} de {}", decoded.len(), sent.len());
        }
    }

    #[test]
    fn bytes_al_azar_no_provocan_panico() {
        let mut dice = Dice(77);
        let mut a = Assembler::new();
        let good = chunks(&frame(0, Key, 4_000));
        for now in 0..60_000u64 {
            let mut junk = if dice.roll(2) == 0 {
                good[dice.roll(good.len() as u64) as usize].clone()
            } else {
                vec![0; dice.roll(1_300) as usize]
            };
            for _ in 0..dice.roll(8) {
                if !junk.is_empty() {
                    let i = dice.roll(junk.len() as u64) as usize;
                    junk[i] = dice.roll(256) as u8;
                }
            }
            if dice.roll(2) == 0 {
                a.push(&junk, now * 100);
            } else {
                a.push_resent(&junk, now * 100);
            }
            for _ in 0..40 {
                if a.poll(now * 100, dice.roll(1 << 32) as u32).is_none() {
                    break;
                }
            }
            a.missing(now * 100, RTT);
            a.deadline_us();
        }
    }
}
