//! Video que sale: numeración, cuadros omitidos por congestión, copias para
//! reenviar y avisos de pérdida al codificador.

use crate::video::split;
use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::{MissingChunks, StreamKind};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Más allá, el receptor ya dio el cuadro por perdido.
const KEEP: Duration = Duration::from_millis(600);
const MAX_KEPT: usize = 128;
/// Números que se recuerdan para traducir pérdidas, mucho más allá de las copias.
const MAX_IDS: usize = 1024;
const MAX_JUMPED: usize = 16;
const MIN_BURST: f64 = 24_000.0;
/// Lo que tarda el codificador en reaccionar a un aviso.
const REACTION: Duration = Duration::from_millis(30);
const SKIP_REMINDER: Duration = Duration::from_millis(100);
/// Un salto mayor en la cuenta del codificador no es un salto: es otra cuenta.
const MAX_STEP: u32 = 1_000;

#[derive(Debug)]
struct Sent {
    /// Número en la red.
    frame_id: u32,
    at: Instant,
    chunks: Vec<Arc<[u8]>>,
    resent: Vec<Option<Instant>>,
}

/// Cuadros del codificador que no salieron.
#[derive(Debug)]
struct Skipped {
    first: u32,
    last: u32,
    notified_at: Option<Instant>,
}

/// Avisos a los que ningún cuadro enviado ha respondido.
///
/// Cada aviso repite lo de los anteriores: el codificador puede creer que ya los
/// atendió con un cuadro que al final no salió.
#[derive(Debug)]
struct Unanswered {
    hole: Hole,
    /// Cuadro de la red a partir del cual cualquier respuesta es independiente. Es
    /// el del primer aviso: los siguientes solo pueden pedir más, y no se sabe a cuál
    /// está respondiendo.
    promised: u32,
}

/// Cuadros que el receptor no tiene, en la cuenta del codificador.
#[derive(Clone, Copy, Debug)]
struct Hole {
    first: u32,
    last: u32,
    /// Número de red del primero.
    wire: u32,
}

/// Hueco que el receptor salta con un cuadro de recuperación o una clave. Lo que
/// había en él ya no llegará a mostrarse.
#[derive(Debug)]
struct Jump {
    hole: Hole,
    /// En números de red: desde dónde es independiente el cuadro que lo salta, y cuál es.
    from: u32,
    to: u32,
    at: Instant,
}

impl Jump {
    fn covers(&self, frame_id: u32) -> bool {
        !before(frame_id, self.from) && before(frame_id, self.to)
    }
}

#[derive(Debug, Default)]
pub(super) struct Repairs {
    pub chunks: Vec<Arc<[u8]>>,
    /// Primer cuadro que ya no se puede reparar.
    pub hopeless: Option<u32>,
}

#[derive(Debug)]
pub(super) struct Outgoing {
    /// Número de red del primer cuadro y del último.
    range: Option<(u32, u32)>,
    /// Último número que dio el codificador, y cuántos codificadores van.
    encoder_id: Option<u32>,
    encoder: u32,
    /// Del codificador actual no ha salido ninguna clave: nada suyo sirve sin una.
    keyless: bool,
    skipped: Option<Skipped>,
    /// Número del codificador, y cuál era, de los últimos cuadros enviados.
    ids: VecDeque<(u32, u32)>,
    kept: VecDeque<Sent>,
    /// Bytes que aún se pueden gastar en reenvíos.
    allowance: f64,
    refilled_at: Instant,
    loss_notified: Option<(u32, Instant)>,
    key_notified: Option<Instant>,
    unanswered: Option<Unanswered>,
    jumped: VecDeque<Jump>,
}

/// `a` es anterior a `b`, contando con que la numeración da la vuelta.
fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

impl Outgoing {
    pub fn new(now: Instant) -> Self {
        Self {
            range: None,
            encoder_id: None,
            encoder: 0,
            keyless: true,
            skipped: None,
            ids: VecDeque::new(),
            kept: VecDeque::new(),
            allowance: f64::MAX,
            refilled_at: now,
            loss_notified: None,
            key_notified: None,
            unanswered: None,
            jumped: VecDeque::new(),
        }
    }

    /// Reparte un cuadro en paquetes y guarda copia por si hay que reenviarlos.
    /// Devuelve una lista vacía si no debe salir: porque la red está atascada
    /// (`held`) o porque depende de otro que no salió.
    ///
    /// En la red los números son consecutivos pase lo que pase aquí, para que el
    /// receptor solo vea huecos donde de verdad se perdió algo.
    pub fn prepare(
        &mut self,
        stream: StreamKind,
        packet: &VideoPacket,
        held: bool,
        now: Instant,
    ) -> Vec<Arc<[u8]>> {
        let id = packet.frame_id;
        let step = self.encoder_id.map_or(1, |last| id.wrapping_sub(last));
        self.encoder_id = Some(id);
        if !(1..=MAX_STEP).contains(&step) {
            self.encoder = self.encoder.wrapping_add(1);
            self.keyless = true;
            self.skipped = None;
            self.unanswered = None;
            self.jumped.clear();
        }
        let independent = packet.keyframe || (packet.recovery && !self.keyless);
        let orphan = step != 1 || self.skipped.is_some() || self.keyless;
        if held || (orphan && !independent) {
            let first = if (2..=MAX_STEP).contains(&step) { id.wrapping_sub(step - 1) } else { id };
            self.skipped.get_or_insert(Skipped { first, last: id, notified_at: None }).last = id;
            return Vec::new();
        }

        let (origin, frame_id) = self.range.map_or((id, id), |(origin, last)| (origin, last.wrapping_add(1)));
        let reach = self.unanswered.as_ref().map_or(0, |u| frame_id.wrapping_sub(u.promised));
        let chunks: Vec<Arc<[u8]>> = split(stream, packet, frame_id, reach).collect();
        if chunks.is_empty() {
            return chunks;
        }
        self.keyless = false;
        if let Some(skipped) = self.skipped.take() {
            self.ask_to_avoid(Hole { first: skipped.first, last: skipped.last, wire: frame_id });
        }
        if independent {
            if let Some(Unanswered { hole, promised }) = self.unanswered.take() {
                if self.jumped.len() == MAX_JUMPED {
                    self.jumped.pop_front();
                }
                let hole = Hole { last: id.wrapping_sub(1), ..hole };
                self.jumped.push_back(Jump { hole, from: promised, to: frame_id, at: now });
            }
        }
        self.range = Some((origin, frame_id));
        while self.kept.len() >= MAX_KEPT || self.kept.front().is_some_and(|s| now > s.at + KEEP) {
            self.kept.pop_front();
        }
        if self.ids.len() == MAX_IDS {
            self.ids.pop_front();
        }
        self.ids.push_back((id, self.encoder));
        self.kept.push_back(Sent {
            frame_id,
            at: now,
            chunks: chunks.clone(),
            resent: vec![None; chunks.len()],
        });
        chunks
    }

    /// Suma un aviso a los que siguen sin respuesta y devuelve lo que hay que decir.
    fn ask_to_avoid(&mut self, mut hole: Hole) -> (u32, u32) {
        // El codificador se apoyará en el cuadro anterior al primero que falta: ese
        // tampoco puede ser uno que el receptor saltó.
        for Jump { hole: old, .. } in self.jumped.iter().rev() {
            if !before(hole.first, old.first) && !before(old.last, hole.first.wrapping_sub(1)) {
                (hole.first, hole.wire) = (old.first, old.wire);
            }
        }
        let all = self.unanswered.get_or_insert(Unanswered { hole, promised: hole.wire });
        if before(hole.first, all.hole.first) {
            (all.hole.first, all.hole.wire) = (hole.first, hole.wire);
        }
        if before(all.hole.last, hole.last) {
            all.hole.last = hole.last;
        }
        (all.hole.first, all.hole.last)
    }

    /// Cuadros omitidos de los que el codificador debe dejar de depender. Llamar
    /// cuando la red ya admita video.
    pub fn skipped(&mut self, now: Instant) -> Option<(u32, u32)> {
        let skipped = self.skipped.as_mut()?;
        if skipped.notified_at.is_some_and(|at| now < at + SKIP_REMINDER) {
            return None;
        }
        skipped.notified_at = Some(now);
        let (first, last) = (skipped.first, skipped.last);
        // El próximo se apoyará en lo último que se envió, llegara o no.
        let wire = self.newest().map_or(0, |last| last.wrapping_add(1));
        Some(self.ask_to_avoid(Hole { first, last, wire }))
    }

    /// Si lo omitido incluye la primera clave del codificador. Decirle que no use lo que
    /// falta no basta: se apoyaría en ella, que es lo anterior.
    pub fn needs_key(&self) -> bool {
        self.keyless
    }

    /// Cuándo habría que repetir el aviso de [`Self::skipped`].
    pub fn skip_deadline(&self) -> Option<Instant> {
        self.skipped.as_ref()?.notified_at.map(|at| at + SKIP_REMINDER)
    }

    /// Número de red del último cuadro enviado.
    pub fn newest(&self) -> Option<u32> {
        self.range.map(|(_, last)| last)
    }

    pub fn to_encoder(&self, frame_id: u32) -> u32 {
        self.id_of(frame_id).unwrap_or(frame_id)
    }

    fn id_of(&self, frame_id: u32) -> Option<u32> {
        let back = self.newest()?.wrapping_sub(frame_id) as usize;
        let index = self.ids.len().checked_sub(1)?.checked_sub(back)?;
        self.ids.get(index).map(|(id, _)| *id)
    }

    /// Primer cuadro de red que se recuerda del codificador actual, y si envió otros
    /// antes que ya no constan.
    fn oldest_own(&self) -> Option<(u32, bool)> {
        let (origin, newest) = self.range?;
        let own = self.ids.iter().rev().take_while(|(_, encoder)| *encoder == self.encoder).count();
        let oldest = newest.wrapping_sub((own as u32).checked_sub(1)?);
        Some((oldest, own == self.ids.len() && oldest != origin))
    }

    /// Busca lo pedido, dentro de lo que la red puede cargar en reenvíos.
    pub fn resend(
        &mut self,
        wanted: &[MissingChunks],
        target_bps: u32,
        rtt: Duration,
        now: Instant,
    ) -> Repairs {
        // Antes no puede ser un reintento: es la misma petición, repetida.
        let too_soon = (rtt * 3 / 4).max(Duration::from_millis(4));
        let bytes_per_second = target_bps as f64 / 8.0;
        let earned = now.saturating_duration_since(self.refilled_at).as_secs_f64() * bytes_per_second / 4.0;
        self.refilled_at = self.refilled_at.max(now);
        self.allowance = (self.allowance + earned).min((bytes_per_second / 8.0).max(MIN_BURST));

        let mut repairs = Repairs::default();
        let Some((origin, newest)) = self.range else { return repairs };
        let was_sent = |id: u32| !before(newest, id) && !before(id, origin);
        let useful = |id: u32| was_sent(id) && !self.jumped.iter().any(|jump| jump.covers(id));
        for part in wanted.iter().filter(|part| useful(part.frame_id)) {
            let Some(sent) = self.kept.iter_mut().find(|s| s.frame_id == part.frame_id) else {
                repairs.hopeless = Some(part.frame_id);
                break;
            };
            let range = match part.count {
                0 => 0..sent.chunks.len(),
                count => part.first as usize..part.first as usize + count as usize,
            };
            for (chunk, resent) in sent.chunks.iter().zip(&mut sent.resent).take(range.end).skip(range.start)
            {
                if resent.is_some_and(|at| now < at + too_soon) {
                    continue;
                }
                if self.allowance < chunk.len() as f64 {
                    repairs.hopeless = Some(part.frame_id);
                    return repairs;
                }
                self.allowance -= chunk.len() as f64;
                *resent = Some(now);
                repairs.chunks.push(chunk.clone());
            }
        }
        repairs
    }

    /// Traduce una pérdida a la cuenta del codificador, o `None` si no hay que
    /// avisarle: ya lo sabe o esos cuadros eran de otro codificador.
    pub fn lost(&mut self, first: u32, last: u32, rtt: Duration, now: Instant) -> Option<(u32, u32)> {
        let ((oldest, forgotten), newest) = (self.oldest_own()?, self.newest()?);
        if before(last, first) || before(newest, first) || (before(last, oldest) && !forgotten) {
            return None;
        }
        let known = |id: u32| match id {
            id if before(id, oldest) => oldest,
            id if before(newest, id) => newest,
            id => id,
        };
        let recent = |at: Instant| now < at + rtt * 5 / 4 + REACTION;
        let notified = self.loss_notified.is_some_and(|(id, at)| id == first && recent(at));
        if notified || self.jumped.iter().any(|jump| jump.covers(first) && recent(jump.at)) {
            return None;
        }
        self.loss_notified = Some((first, now));
        let (from, to) = (self.id_of(known(first))?, self.id_of(known(last))?);
        Some(self.ask_to_avoid(Hole { first: from, last: to, wire: known(first) }))
    }

    /// Si hay que pedirle una clave al codificador, o ya se le pidió hace nada.
    pub fn key_wanted(&mut self, rtt: Duration, now: Instant) -> bool {
        if self.key_notified.is_some_and(|at| now < at + rtt * 5 / 4 + REACTION) {
            return false;
        }
        self.key_notified = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::Codec;
    use mirror_proto::video::{ChunkHeader, FLAG_RECOVERY, RECOVERY_REACH_SHIFT};

    const RTT: Duration = Duration::from_millis(40);
    const BPS: u32 = 20_000_000;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn frame(frame_id: u32, len: usize) -> VideoPacket {
        VideoPacket {
            frame_id,
            codec: Codec::H264,
            // El primero de cada codificador es siempre una clave.
            keyframe: frame_id == 0 || frame_id == 500,
            recovery: false,
            capture_us: 0,
            encoded_us: 0,
            data: vec![frame_id as u8; len],
        }
    }

    /// Número con el que un cuadro sale a la red, si sale.
    fn send_one(out: &mut Outgoing, packet: &VideoPacket, now: Instant) -> Option<u32> {
        let chunks = out.prepare(StreamKind::PcScreen, packet, false, now);
        let ids: Vec<_> = chunks.iter().map(|c| ChunkHeader::read(c).unwrap().0.frame_id).collect();
        assert!(ids.is_empty() || ids.len() == 3 && ids.iter().all(|i| *i == ids[0]));
        ids.first().copied()
    }

    fn send(out: &mut Outgoing, ids: impl IntoIterator<Item = u32>, now: Instant) -> Vec<u32> {
        ids.into_iter().filter_map(|id| send_one(out, &frame(id, 3_000), now)).collect()
    }

    fn indexes(repairs: &Repairs) -> Vec<(u32, u16)> {
        repairs
            .chunks
            .iter()
            .map(|c| ChunkHeader::read(c).unwrap().0)
            .map(|h| (h.frame_id, h.index))
            .collect()
    }

    fn part(frame_id: u32, first: u16, count: u16) -> MissingChunks {
        MissingChunks { frame_id, first, count }
    }

    /// Si el agente que codifica se reinicia, su cuenta vuelve a cero. El
    /// receptor tomaría esos cuadros por viejos y la imagen quedaría congelada.
    #[test]
    fn la_numeracion_sigue_aunque_el_codificador_se_reinicie() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        assert_eq!(send(&mut out, 500..503, t), [500, 501, 502]);
        assert_eq!(send(&mut out, 0..3, t), [503, 504, 505]);
        assert_eq!(out.newest(), Some(505));
        assert_eq!(out.to_encoder(504), 1);
        assert_eq!(out.skipped(t), None);
    }

    #[test]
    fn traduce_las_perdidas_a_la_cuenta_actual_del_codificador() {
        let t = Instant::now();
        let lost = |first, last| {
            let mut out = Outgoing::new(t);
            send(&mut out, 500..510, t);
            assert_eq!(out.lost(503, 505, RTT, t), Some((503, 505)));
            send(&mut out, 0..5, t);
            out.lost(first, last, RTT, t)
        };
        assert_eq!(lost(511, 512), Some((1, 2)));
        assert_eq!(lost(507, 513), Some((0, 3)), "lo del codificador anterior ya no existe");
        assert_eq!(lost(501, 508), None);
        assert_eq!(lost(512, 900), Some((2, 4)), "no se invalida lo que aún no se envió");
        assert_eq!(lost(513, 511), None);
        assert_eq!(lost(515, 516), None);
    }

    /// Las copias para reenviar se borran pronto, pero el codificador tiene que
    /// enterarse igual: si no, la imagen no se recuperaría nunca.
    #[test]
    fn una_perdida_se_avisa_aunque_haga_rato() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..5, t);
        send(&mut out, 5..8, t + ms(3_000));
        assert_eq!(out.lost(2, 3, RTT, t + ms(3_000)), Some((2, 3)));
        assert_eq!(out.to_encoder(1), 1);
        // Hace tanto que ya ni consta: desde lo más antiguo que se recuerda.
        let mut out = Outgoing::new(t);
        send(&mut out, 0..5_000, t);
        let (first, last) = out.lost(2, 3, RTT, t).unwrap();
        assert!(first == last && (3_000..5_000).contains(&first), "{first}");
    }

    /// El codificador cree que ya respondió al aviso, pero su respuesta no salió.
    #[test]
    fn una_respuesta_retenida_no_cuenta() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..10, t);
        assert_eq!(out.lost(4, 6, RTT, t), Some((4, 6)));
        let recovery = VideoPacket { recovery: true, ..frame(10, 3_000) };
        assert!(out.prepare(StreamKind::PcScreen, &recovery, true, t).is_empty());
        assert_eq!(out.skipped(t), Some((4, 10)), "tampoco puede apoyarse en lo que se perdió antes");
        assert_eq!(independent_from(&mut out, 11, t), Some(4));
    }

    /// Con la red atascada no se envía. Después, lo codificado mientras tanto
    /// depende de cuadros que nunca salieron: hace falta uno que no los use.
    #[test]
    fn tras_una_pausa_solo_sale_un_cuadro_que_no_dependa_de_lo_omitido() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        assert_eq!(send(&mut out, 0..3, t), [0, 1, 2]);
        for id in 3..6 {
            assert!(out.prepare(StreamKind::PcScreen, &frame(id, 3_000), true, t).is_empty());
        }
        assert_eq!(out.skipped(t), Some((3, 5)));
        assert_eq!(out.skipped(t + ms(20)), None, "ya se avisó");
        assert!(send(&mut out, 6..8, t).is_empty());
        assert_eq!(out.skipped(t + ms(200)), Some((3, 7)), "el aviso pudo cruzarse con más cuadros");
        let recovery = VideoPacket { recovery: true, ..frame(8, 3_000) };
        assert_eq!(send_one(&mut out, &recovery, t), Some(3), "el receptor no ve ningún hueco");
        assert_eq!(send(&mut out, [9], t), [4]);
        assert_eq!(out.skipped(t + ms(900)), None);
        // Lo que se pierda en la red se sigue traduciendo bien a través del salto.
        assert_eq!(out.lost(4, 4, RTT, t), Some((9, 9)));
        assert_eq!(out.lost(2, 4, RTT, t), Some((2, 9)));
    }

    /// Desde qué cuadro es independiente uno de recuperación, tal como lo verá el
    /// receptor.
    fn independent_from(out: &mut Outgoing, id: u32, now: Instant) -> Option<u32> {
        let packet = VideoPacket { recovery: true, ..frame(id, 3_000) };
        let chunks = out.prepare(StreamKind::PcScreen, &packet, false, now);
        let header = ChunkHeader::read(&chunks[0]).unwrap().0;
        (header.flags & FLAG_RECOVERY != 0)
            .then(|| header.frame_id - (header.flags >> RECOVERY_REACH_SHIFT) as u32)
    }

    #[test]
    fn cada_recuperacion_dice_desde_donde_es_independiente() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..10, t);
        out.lost(4, 6, RTT, t).unwrap();
        assert_eq!(independent_from(&mut out, 10, t), Some(4));
        assert_eq!(independent_from(&mut out, 11, t), None, "nadie la pidió: es un cuadro normal");

        // Con dos avisos pendientes no se sabe a cuál responde: vale el menos
        // ambicioso, aunque quizá haya que pedir otra.
        send(&mut out, 12..20, t);
        assert_eq!(out.lost(17, 18, RTT, t), Some((17, 18)));
        assert_eq!(out.lost(13, 14, RTT, t), Some((13, 18)));
        assert_eq!(independent_from(&mut out, 20, t), Some(17));

        // Tras una pausa propia depende de lo último que se envió, llegara o no.
        out.prepare(StreamKind::PcScreen, &frame(21, 3_000), true, t);
        out.skipped(t).unwrap();
        assert_eq!(independent_from(&mut out, 22, t), None);

        // Una clave responde a todo.
        send(&mut out, 23..26, t);
        out.lost(22, 23, RTT, t).unwrap();
        let key = VideoPacket { keyframe: true, ..frame(26, 3_000) };
        send_one(&mut out, &key, t);
        assert_eq!(independent_from(&mut out, 27, t), None);
    }

    /// Tras un aviso, el codificador se apoya en el cuadro anterior al primero que
    /// falta. Ese tampoco puede ser uno que el receptor ya saltó.
    #[test]
    fn un_aviso_nunca_deja_como_bueno_un_cuadro_perdido() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..13, t);
        assert_eq!(out.lost(7, 12, RTT, t), Some((7, 12)));
        let recovery = |id| VideoPacket { recovery: true, ..frame(id, 3_000) };
        assert_eq!(send_one(&mut out, &recovery(13), t), Some(13));
        send(&mut out, 14..17, t);
        // Un aviso tardío que ya no menciona el 7.
        assert_eq!(out.lost(8, 16, RTT, t + ms(200)), Some((7, 16)));
        assert_eq!(send_one(&mut out, &recovery(17), t + ms(200)), Some(17));
        // Dos pérdidas seguidas forman una sola.
        assert_eq!(out.lost(17, 17, RTT, t + ms(210)), Some((7, 17)));
        assert_eq!(send_one(&mut out, &recovery(18), t + ms(210)), Some(18));
        send(&mut out, 19..25, t + ms(210));
        assert_eq!(out.lost(23, 23, RTT, t + ms(220)), Some((23, 23)), "el 22 sí llegó");
        // Lo anterior a una clave deja de importar.
        let key = VideoPacket { keyframe: true, ..frame(25, 3_000) };
        send_one(&mut out, &key, t + ms(230));
        send(&mut out, 26..28, t + ms(230));
        assert_eq!(out.lost(26, 26, RTT, t + ms(240)), Some((26, 26)));
    }

    /// Un cuadro de recuperación en camino vuelve inútil lo que salta: ni hay que
    /// reenviarlo ni avisar otra vez.
    #[test]
    fn lo_que_ya_salta_una_recuperacion_no_se_repara() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..13, t);
        out.lost(7, 12, RTT, t).unwrap();
        let recovery = VideoPacket { recovery: true, ..frame(13, 3_000) };
        send_one(&mut out, &recovery, t + ms(10));
        send(&mut out, [14], t + ms(20));
        let wanted = [part(6, 0, 1), part(8, 0, 0), part(13, 1, 1), part(14, 2, 1)];
        let repairs = out.resend(&wanted, BPS, RTT, t + ms(30));
        assert_eq!(indexes(&repairs), [(6, 0), (13, 1), (14, 2)]);
        assert_eq!(out.lost(7, 14, RTT, t + ms(30)), None);
        assert_eq!(out.lost(9, 14, RTT, t + ms(50)), None);
        // Una pérdida distinta, o que la recuperación no resuelve, sí se avisa.
        assert_eq!(out.lost(14, 14, RTT, t + ms(50)), Some((14, 14)));
        assert_eq!(out.lost(5, 14, RTT, t + ms(50)), Some((5, 14)));
        // Pasado el tiempo de sobra, es que la recuperación tampoco llegó.
        let mut out = Outgoing::new(t);
        send(&mut out, 0..13, t);
        out.lost(7, 12, RTT, t).unwrap();
        send_one(&mut out, &recovery, t + ms(10));
        assert_eq!(out.lost(7, 13, RTT, t + ms(120)), Some((7, 13)));
    }

    /// Entre el codificador y la sesión hay una cola que puede descartar video.
    #[test]
    fn un_salto_del_codificador_se_nota_sin_esperar_al_receptor() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..3, t);
        assert!(send(&mut out, [5], t).is_empty());
        assert_eq!(out.skipped(t), Some((3, 5)));
        let key = VideoPacket { keyframe: true, ..frame(6, 3_000) };
        assert_eq!(send_one(&mut out, &key, t), Some(3));
    }

    /// Si dejara de usar solo lo que falta, el codificador se apoyaría en la clave que
    /// nunca salió, y la imagen quedaría rota hasta la próxima.
    #[test]
    fn otro_codificador_cuya_clave_se_perdio_tiene_que_enviar_otra() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        assert!(send(&mut out, [7], t).is_empty(), "tampoco al empezar");
        assert!(out.skipped(t).is_some() && out.needs_key());
        send(&mut out, 500..503, t);
        assert!(!out.needs_key());
        assert!(send(&mut out, [1], t).is_empty());
        assert!(out.skipped(t).is_some() && out.needs_key());
        let recovery = VideoPacket { recovery: true, ..frame(2, 3_000) };
        assert_eq!(send_one(&mut out, &recovery, t), None);
        let key = VideoPacket { keyframe: true, ..frame(3, 3_000) };
        assert_eq!(send_one(&mut out, &key, t), Some(503));
        assert!(!out.needs_key() && out.skipped(t).is_none());
        assert_eq!(send(&mut out, 4..6, t), [504, 505]);
    }

    /// El receptor insiste por si el aviso se perdió, pero cada invalidación
    /// cuesta calidad: solo se repite si la respuesta ya debería haber llegado.
    #[test]
    fn no_repite_un_aviso_que_ya_tiene_respuesta_en_camino() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..20, t);
        assert!(out.lost(5, 8, RTT, t).is_some());
        assert_eq!(out.lost(5, 12, RTT, t + ms(50)), None);
        assert_eq!(out.lost(5, 15, RTT, t + ms(150)), Some((5, 15)));
        assert_eq!(out.lost(17, 18, RTT, t + ms(155)), Some((5, 18)), "otra, y la anterior sigue ahí");
        assert!(out.key_wanted(RTT, t));
        assert!(!out.key_wanted(RTT, t + ms(50)));
        assert!(out.key_wanted(RTT, t + ms(150)));
    }

    #[test]
    fn reenvia_solo_lo_pedido() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..5, t);
        let repairs = out.resend(&[part(1, 1, 2), part(3, 0, 0)], BPS, RTT, t + ms(40));
        assert_eq!(indexes(&repairs), [(1, 1), (1, 2), (3, 0), (3, 1), (3, 2)]);
        assert_eq!(repairs.hopeless, None);
        // La misma petición por duplicado no debe costar el doble.
        let again = out.resend(&[part(1, 1, 2)], BPS, RTT, t + ms(45));
        assert!(again.chunks.is_empty() && again.hopeless.is_none());
        let retry = out.resend(&[part(1, 1, 2)], BPS, RTT, t + ms(100));
        assert_eq!(indexes(&retry), [(1, 1), (1, 2)]);
    }

    #[test]
    fn lo_que_ya_no_conserva_se_da_por_perdido() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        send(&mut out, 0..5, t);
        send(&mut out, 5..8, t + ms(3_000));
        let repairs = out.resend(&[part(2, 0, 1), part(6, 0, 1)], BPS, RTT, t + ms(3_001));
        assert_eq!(repairs.hopeless, Some(2));
        assert!(repairs.chunks.is_empty(), "reparar lo que depende de lo perdido no sirve de nada");
    }

    /// Reenviar mucho por una red lenta la atasca más: sale antes un cuadro nuevo.
    #[test]
    fn los_reenvios_tienen_un_presupuesto_segun_la_red() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        for id in 0..10 {
            out.prepare(StreamKind::PcScreen, &frame(id, 30_000), false, t);
        }
        let all: Vec<_> = (0..10).map(|id| part(id, 0, 0)).collect();
        let slow = out.resend(&all, 2_000_000, RTT, t + ms(50));
        assert!(slow.chunks.len() < 40 && slow.hopeless.is_some(), "{}", slow.chunks.len());
        let mut out = Outgoing::new(t);
        for id in 0..10 {
            out.prepare(StreamKind::PcScreen, &frame(id, 30_000), false, t);
        }
        let fast = out.resend(&all, 40_000_000, RTT, t + ms(50));
        assert!(fast.chunks.len() == 270 && fast.hopeless.is_none(), "{}", fast.chunks.len());
    }

    #[test]
    fn peticiones_absurdas_no_rompen() {
        let t = Instant::now();
        let mut out = Outgoing::new(t);
        assert!(out.resend(&[part(0, 0, 0)], BPS, RTT, t).chunks.is_empty());
        assert_eq!(out.lost(0, u32::MAX, RTT, t), None);
        send(&mut out, 0..3, t);
        let odd = [part(1, u16::MAX, u16::MAX), part(1, 2, u16::MAX), part(u32::MAX, 0, 0), part(1, 3, 1)];
        let repairs = out.resend(&odd, BPS, RTT, t);
        assert_eq!(indexes(&repairs), [(1, 2)]);
        assert_eq!(repairs.hopeless, None, "un cuadro que nunca se envió no se pierde");
        assert!(out.prepare(StreamKind::PcScreen, &frame(3, 0), false, t).is_empty());
    }
}
