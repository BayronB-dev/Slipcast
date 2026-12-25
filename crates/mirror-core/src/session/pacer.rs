//! Reparte en el tiempo la salida de los cuadros grandes.
//!
//! El espaciador de str0m va atado a su propia estimación de la red, que se hunde
//! tras cualquier corte breve y retiene el video cuando más urge. Este sigue la tasa
//! que decide la sesión.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Un cuadro normal sale de golpe. Una ráfaga mayor desbordaría el búfer del socket
/// o el de un enrutador modesto.
const MAX_BURST: f64 = 63_000.0;
const MIN_BURST: f64 = 6_000.0;
const BURST_TIME: f64 = 0.040;
/// La tasa ya descuenta un margen, y más vale vaciar un cuadro grande cuanto antes.
const SPEEDUP: f64 = 1.5;
/// Despertar más a menudo solo serviría para enviar un paquete cada vez.
const STEP: Duration = Duration::from_millis(1);

#[derive(Clone, Debug)]
pub(super) struct Packet {
    pub timestamp: u32,
    pub last_of_frame: bool,
    pub payload: Arc<[u8]>,
}

#[derive(Debug)]
pub(super) struct Pacer {
    queue: VecDeque<(Instant, Packet)>,
    /// Bytes que pueden salir ya. Negativo si salieron de más.
    credit: f64,
    credited_at: Instant,
    bytes_per_second: f64,
}

impl Pacer {
    pub fn new(now: Instant) -> Self {
        Self { queue: VecDeque::new(), credit: MAX_BURST, credited_at: now, bytes_per_second: 1.0 }
    }

    pub fn push(&mut self, packet: Packet, now: Instant) {
        self.queue.push_back((now, packet));
    }

    /// Siguiente paquete que puede salir ya; `bps` es la tasa que admite la red.
    pub fn next(&mut self, bps: u32, now: Instant) -> Option<Packet> {
        self.bytes_per_second = (bps as f64 / 8.0 * SPEEDUP).max(MIN_BURST);
        let elapsed = now.saturating_duration_since(self.credited_at).as_secs_f64();
        let most = (self.bytes_per_second * BURST_TIME).clamp(MIN_BURST, MAX_BURST);
        self.credit = (self.credit + elapsed * self.bytes_per_second).min(most);
        self.credited_at = self.credited_at.max(now);
        if self.credit <= 0.0 {
            return None;
        }
        let (_, packet) = self.queue.pop_front()?;
        self.credit -= packet.payload.len() as f64;
        Some(packet)
    }

    /// Desde cuándo espera el paquete más antiguo.
    pub fn waiting_since(&self) -> Option<Instant> {
        self.queue.front().map(|(at, _)| *at)
    }

    /// Cuándo podrá salir el siguiente.
    pub fn deadline(&self) -> Option<Instant> {
        self.queue.front()?;
        let debt = Duration::from_secs_f64((-self.credit).max(0.0) / self.bytes_per_second);
        Some(self.credited_at + debt.max(STEP))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn packet(n: u32) -> Packet {
        Packet { timestamp: n, last_of_frame: false, payload: vec![0; 1_000].into() }
    }

    /// Envía `count` paquetes de 1000 bytes y devuelve cuándo sale cada uno y cuántas
    /// veces hubo que despertar.
    fn send(pacer: &mut Pacer, count: u32, bps: u32, from: Instant) -> (Vec<Duration>, usize) {
        (0..count).for_each(|n| pacer.push(packet(n), from));
        let (mut now, mut times, mut wakes) = (from, Vec::new(), 0);
        loop {
            while let Some(packet) = pacer.next(bps, now) {
                assert_eq!(packet.timestamp, times.len() as u32, "en orden");
                times.push(now - from);
            }
            let Some(at) = pacer.deadline() else { break };
            assert!(at > now, "una espera vencida haría girar el hilo en vacío");
            assert_eq!(pacer.waiting_since(), Some(from));
            now = at;
            wakes += 1;
        }
        assert_eq!(pacer.waiting_since(), None);
        (times, wakes)
    }

    #[test]
    fn un_cuadro_normal_sale_de_golpe() {
        let t = Instant::now();
        let mut pacer = Pacer::new(t);
        // 20 KB a 8 Mbps, un cuadro cada 16 ms.
        for i in 0..200 {
            let (times, _) = send(&mut pacer, 16, 8_000_000, t + ms(16 * i));
            assert_eq!(times.len(), 16);
            assert_eq!(times[15], Duration::ZERO, "cuadro {i}");
        }
    }

    #[test]
    fn un_cuadro_enorme_se_reparte_sin_pasarse_de_la_red() {
        let t = Instant::now();
        let mut pacer = Pacer::new(t);
        let (times, wakes) = send(&mut pacer, 300, 20_000_000, t);
        assert_eq!(times.len(), 300);
        let burst = times.iter().filter(|at| at.is_zero()).count();
        assert!((40..=63).contains(&burst), "ráfaga de {burst} KB");
        // El resto, algo más rápido que la tasa: 237 KB a 30 Mbps son 63 ms.
        let total = *times.last().unwrap();
        assert!((ms(55)..=ms(75)).contains(&total), "{total:?}");
        assert!(wakes <= 80, "{wakes} despertares");
    }

    #[test]
    fn tras_un_cuadro_enorme_el_siguiente_espera_su_turno() {
        let t = Instant::now();
        let mut pacer = Pacer::new(t);
        send(&mut pacer, 300, 20_000_000, t);
        let (times, _) = send(&mut pacer, 40, 20_000_000, t + ms(66));
        assert!(times[39] > ms(3) && times[39] < ms(15), "{:?}", times[39]);
        let (times, _) = send(&mut pacer, 40, 20_000_000, t + ms(1_000));
        assert!(times[39].is_zero(), "con el tiempo recupera el margen");
    }
}
