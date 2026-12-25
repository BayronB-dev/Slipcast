//! Lo que se cuenta del video que se ve.

use parking_lot::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
pub struct Mean {
    sum: u64,
    count: u64,
}

impl Mean {
    pub fn add(&mut self, value: u64) {
        self.sum = self.sum.saturating_add(value);
        self.count += 1;
    }

    /// 0 si no hay nada que promediar.
    pub fn value(self) -> u32 {
        self.sum.checked_div(self.count).unwrap_or(0).min(u32::MAX as u64) as u32
    }
}

/// Lo mostrado desde la última consulta. Lo llena el decodificador y lo lee quien
/// atiende las estadísticas de la red.
pub struct VideoMeter(Mutex<Window>);

struct Window {
    since: Instant,
    shown: u32,
    decode: Mean,
    total: Mean,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VideoStats {
    pub fps: f32,
    pub decode_us: u32,
    pub total_us: u32,
}

impl VideoMeter {
    pub fn new(now: Instant) -> Self {
        Self(Mutex::new(Window::new(now)))
    }

    pub fn shown(&self, decode_us: u64, total_us: Option<u64>) {
        let mut window = self.0.lock();
        window.shown += 1;
        window.decode.add(decode_us);
        if let Some(total_us) = total_us {
            window.total.add(total_us);
        }
    }

    pub fn take(&self, now: Instant) -> VideoStats {
        let window = std::mem::replace(&mut *self.0.lock(), Window::new(now));
        let seconds = now.saturating_duration_since(window.since).as_secs_f32();
        VideoStats {
            fps: if seconds > 0.0 { window.shown as f32 / seconds } else { 0.0 },
            decode_us: window.decode.value(),
            total_us: window.total.value(),
        }
    }
}

impl Window {
    fn new(since: Instant) -> Self {
        Self { since, shown: 0, decode: Mean::default(), total: Mean::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn cada_consulta_cuenta_solo_lo_nuevo() {
        let start = Instant::now();
        let meter = VideoMeter::new(start);
        for i in 0..90 {
            // Los primeros cuadros llegan antes de sincronizar los relojes.
            meter.shown(4_000 + i % 2 * 2_000, (i >= 30).then_some(30_000));
        }
        let stats = meter.take(start + Duration::from_millis(1_500));
        assert_eq!(stats, VideoStats { fps: 60.0, decode_us: 5_000, total_us: 30_000 });
        assert_eq!(meter.take(start + Duration::from_secs(3)), VideoStats::default());
        assert_eq!(meter.take(start), VideoStats::default(), "sin tiempo transcurrido");
    }
}
