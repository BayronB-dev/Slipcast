//! Relación entre el reloj monótono de este equipo y el del otro.
//!
//! Cada muestra es un intercambio como el de NTP. Una cola en un solo sentido
//! desplaza el resultado la mitad de lo que dura, así que para el reloj solo
//! cuenta la muestra más rápida de las recientes.

use std::collections::VecDeque;

const WINDOW: usize = 16;
/// Mientras no hay medidas, un valor prudente para una red móvil.
const DEFAULT_RTT_US: u32 = 100_000;
/// Por encima no es retardo de red, sino una muestra corrupta.
const MAX_RTT_US: u64 = 10_000_000;

#[derive(Clone, Copy, Debug)]
struct Sample {
    /// Reloj remoto menos reloj local.
    offset_us: i64,
    rtt_us: u32,
}

#[derive(Debug, Default)]
pub struct ClockSync {
    recent: VecDeque<Sample>,
    offset_us: Option<i64>,
    rtt_us: Option<u32>,
}

impl ClockSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade un intercambio: `t0` y `t3` son del reloj local (envío y llegada de
    /// la respuesta); `t1` y `t2`, del remoto (llegada y envío). Devuelve la ida y
    /// vuelta, o `None` si las horas no son coherentes.
    pub fn sample(&mut self, t0: u64, t1: u64, t2: u64, t3: u64) -> Option<u32> {
        let sample = Self::measure(t0, t1, t2, t3)?;
        if self.recent.len() == WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(sample);
        self.offset_us = self.recent.iter().min_by_key(|s| s.rtt_us).map(|s| s.offset_us);
        self.observe_rtt(sample.rtt_us);
        Some(sample.rtt_us)
    }

    fn measure(t0: u64, t1: u64, t2: u64, t3: u64) -> Option<Sample> {
        let rtt_us = t3.checked_sub(t0)?.checked_sub(t2.checked_sub(t1)?)?;
        if rtt_us > MAX_RTT_US {
            return None;
        }
        let offset = ((t1 as i128 - t0 as i128) + (t2 as i128 - t3 as i128)) / 2;
        Some(Sample { offset_us: i64::try_from(offset).ok()?, rtt_us: rtt_us as u32 })
    }

    /// Incorpora una ida y vuelta medida por otro medio.
    ///
    /// Sube rápido y baja despacio: un plazo algo largo solo retrasa un reintento,
    /// uno corto da por perdido lo que venía en camino.
    pub fn observe_rtt(&mut self, rtt_us: u32) {
        let new = rtt_us as i64;
        let smoothed = match self.rtt_us {
            None => new,
            Some(old) => {
                let delta = new - old as i64;
                old as i64 + if delta > 0 { delta / 2 } else { delta / 8 }
            }
        };
        self.rtt_us = Some(smoothed as u32);
    }

    /// Traduce una hora del reloj remoto al local.
    pub fn to_local(&self, remote_us: u64) -> Option<u64> {
        u64::try_from(remote_us as i128 - self.offset_us? as i128).ok()
    }

    /// Recupera la hora remota completa a partir de sus 32 bits bajos: la más
    /// cercana a `now_us`, que es del reloj local.
    pub fn widen(&self, low32: u32, now_us: u64) -> Option<u64> {
        let remote_now = u64::try_from(now_us as i128 + self.offset_us? as i128).ok()?;
        let distance = low32.wrapping_sub(remote_now as u32) as i32;
        remote_now.checked_add_signed(distance as i64)
    }

    /// Ida y vuelta suavizada.
    pub fn rtt_us(&self) -> u32 {
        self.rtt_us.unwrap_or(DEFAULT_RTT_US)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_US: u64 = 24 * 3600 * 1_000_000;

    /// Un intercambio con retardos de ida y de vuelta distintos.
    fn exchange(sync: &mut ClockSync, t0: u64, offset: i64, out_us: u64, back_us: u64) {
        let remote = |local: u64| local.checked_add_signed(offset).unwrap();
        let t1 = remote(t0 + out_us);
        let t2 = t1 + 150;
        let t3 = t0 + out_us + 150 + back_us;
        sync.sample(t0, t1, t2, t3);
    }

    #[test]
    fn traduce_relojes_separados_siete_dias() {
        for offset in [7 * DAY_US as i64, -7 * (DAY_US as i64)] {
            let mut sync = ClockSync::new();
            let t0 = 9 * DAY_US;
            exchange(&mut sync, t0, offset, 20_000, 20_000);
            let local = t0 + 1_000_000;
            let remote = local.checked_add_signed(offset).unwrap();
            assert_eq!(sync.to_local(remote), Some(local));
            assert_eq!(sync.rtt_us(), 40_000);
        }
    }

    #[test]
    fn manda_la_muestra_de_menor_ida_y_vuelta() {
        let mut sync = ClockSync::new();
        let offset = 5_000_000;
        // Una cola de 80 ms solo de ida desviaría el reloj 40 ms.
        exchange(&mut sync, 10_000_000, offset, 100_000, 20_000);
        exchange(&mut sync, 10_100_000, offset, 20_000, 20_000);
        exchange(&mut sync, 10_200_000, offset, 90_000, 20_000);
        assert_eq!(sync.to_local(30_000_000 + offset as u64), Some(30_000_000));
    }

    #[test]
    fn olvida_las_muestras_viejas() {
        let mut sync = ClockSync::new();
        exchange(&mut sync, 10_000_000, 1_000, 1_000, 1_000);
        // El otro equipo se reinició: su reloj ya no tiene nada que ver.
        for i in 0..16 {
            exchange(&mut sync, 20_000_000 + i * 500_000, 9_000_000, 30_000, 30_000);
        }
        assert_eq!(sync.to_local(49_000_000), Some(40_000_000));
    }

    #[test]
    fn sin_muestras_no_inventa_la_hora() {
        let sync = ClockSync::new();
        assert_eq!(sync.to_local(1), None);
        assert_eq!(sync.widen(1, 1), None);
        assert_eq!(sync.rtt_us(), 100_000, "hasta medir, un valor prudente");
    }

    #[test]
    fn completa_los_32_bits_altos_cerca_de_un_desborde() {
        let mut sync = ClockSync::new();
        let wrap = 1u64 << 32;
        // En el reloj remoto, "ahora" es justo después de dar la vuelta.
        let now_local = 50_000_000u64;
        let offset = (3 * wrap + 200) as i64 - now_local as i64;
        exchange(&mut sync, now_local - 40_000, offset, 5_000, 5_000);
        let before_wrap = 3 * wrap - 9_000;
        assert_eq!(sync.widen(before_wrap as u32, now_local), Some(before_wrap));
        let after_wrap = 3 * wrap + 100;
        assert_eq!(sync.widen(after_wrap as u32, now_local), Some(after_wrap));
    }

    #[test]
    fn el_retardo_sube_rapido_y_baja_despacio() {
        let mut sync = ClockSync::new();
        exchange(&mut sync, 1_000_000, 0, 5_000, 5_000);
        exchange(&mut sync, 1_500_000, 0, 50_000, 50_000);
        let risen = sync.rtt_us();
        assert!((50_000..=100_000).contains(&risen), "{risen}");
        exchange(&mut sync, 2_000_000, 0, 5_000, 5_000);
        assert!(sync.rtt_us() > risen * 3 / 4 && sync.rtt_us() < risen);
    }

    #[test]
    fn muestras_imposibles_se_descartan() {
        let mut sync = ClockSync::new();
        sync.sample(10, 5, 4, 20);
        sync.sample(20, 1, 2, 10);
        sync.sample(0, u64::MAX, u64::MAX, 100);
        sync.sample(0, 0, u64::MAX, 100);
        sync.sample(0, 5, 5, u64::MAX);
        assert_eq!(sync.to_local(1), None);
        sync.sample(1_000, 501_000, 501_000, 2_000);
        assert_eq!(sync.to_local(0), None, "anterior al origen del reloj local");
        assert_eq!(sync.to_local(u64::MAX), Some(u64::MAX - 499_500));
    }
}
