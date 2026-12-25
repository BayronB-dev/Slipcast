//! Relojes comunes a todos los módulos y procesos del equipo.

use std::time::{SystemTime, UNIX_EPOCH};

/// Hora Unix en milisegundos.
pub fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Reloj monótono en microsegundos, igual para todos los procesos del equipo.
/// En Windows es QueryPerformanceCounter, el mismo de `LastPresentTime` en DXGI.
#[cfg(windows)]
pub fn mono_us() -> u64 {
    use windows::Win32::System::Performance::QueryPerformanceCounter;
    let mut ticks = 0i64;
    // Documentado como infalible desde Windows XP.
    unsafe { QueryPerformanceCounter(&mut ticks) }.expect("QueryPerformanceCounter");
    qpc_to_us(ticks)
}

/// Convierte una marca de QueryPerformanceCounter a la escala de [`mono_us`].
#[cfg(windows)]
pub fn qpc_to_us(ticks: i64) -> u64 {
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::QueryPerformanceFrequency;
    static FREQUENCY: OnceLock<u128> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut f = 0i64;
        unsafe { QueryPerformanceFrequency(&mut f) }.expect("QueryPerformanceFrequency");
        f as u128
    });
    (ticks as u128 * 1_000_000 / frequency) as u64
}

/// En Android es CLOCK_MONOTONIC, la base de `System.nanoTime()`.
#[cfg(unix)]
pub fn mono_us() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
}

#[cfg(test)]
mod tests {
    #[test]
    fn el_reloj_monotono_avanza_en_microsegundos() {
        let a = super::mono_us();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let elapsed = super::mono_us() - a;
        // El tope es holgado: con el equipo cargado, despertar tarda. En nanosegundos se pasaría igual.
        assert!((19_000..10_000_000).contains(&elapsed), "{elapsed} us");
    }
}
