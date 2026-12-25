//! Vías por las que el otro equipo da señales de vida.
//!
//! El agente ICE tarda más de 15 s en dar por muerta la vía en uso, aunque otra
//! funcione: lo que tarda en olvidar la última petición que recibió por ella.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// Por una vía viva llegan varios mensajes de ICE cada 250 ms.
const DEAD_AFTER: Duration = Duration::from_millis(1_000);
const ALIVE_WITHIN: Duration = Duration::from_millis(400);
const RETRY_AFTER: Duration = Duration::from_secs(10);
const MAX_PATHS: usize = 32;

/// Dirección local y remota.
pub(super) type Path = (SocketAddr, SocketAddr);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Local(SocketAddr),
    Remote(SocketAddr),
}

#[derive(Debug, Default)]
pub(super) struct Paths {
    heard: Vec<(Path, Instant)>,
    abandoned: Vec<(End, Instant)>,
}

impl Paths {
    /// Llegó un mensaje de ICE por esta vía.
    pub fn heard(&mut self, path: Path, now: Instant) {
        if let Some((_, at)) = self.heard.iter_mut().find(|(known, _)| *known == path) {
            *at = now;
            return;
        }
        if self.heard.len() == MAX_PATHS {
            let oldest = self.heard.iter().enumerate().min_by_key(|(_, (_, at))| *at);
            if let Some((i, _)) = oldest {
                self.heard.swap_remove(i);
            }
        }
        self.heard.push((path, now));
    }

    /// Direcciones que hay que dejar de usar. Solo si la vía en uso calló y hay otra
    /// que sigue viva: si callan todas, el problema no es la vía.
    pub fn abandon(&mut self, current: Path, now: Instant) -> Vec<End> {
        let dead = |at: Instant| now >= at + DEAD_AFTER;
        let heard = self.heard.iter();
        let alive: Vec<Path> = heard.filter(|(_, at)| now < *at + ALIVE_WITHIN).map(|(p, _)| *p).collect();
        if alive.is_empty() || !self.heard.iter().any(|(path, at)| *path == current && dead(*at)) {
            return Vec::new();
        }
        let mut ends = Vec::new();
        for (local, remote) in self.heard.iter().filter(|(_, at)| dead(*at)).map(|(path, _)| *path) {
            let local_works = alive.iter().any(|(l, _)| *l == local);
            let remote_works = alive.iter().any(|(_, r)| *r == remote);
            if !local_works && !ends.contains(&End::Local(local)) {
                ends.push(End::Local(local));
            }
            if (!remote_works || local_works) && !ends.contains(&End::Remote(remote)) {
                ends.push(End::Remote(remote));
            }
        }
        self.heard.retain(|(_, at)| !dead(*at));
        self.abandoned.extend(ends.iter().map(|end| (*end, now)));
        ends
    }

    /// Direcciones abandonadas hace tiempo, que quizá ya funcionen.
    pub fn retry(&mut self, now: Instant) -> Vec<End> {
        let due = |at: Instant| now >= at + RETRY_AFTER;
        let ends = self.abandoned.iter().filter(|(_, at)| due(*at)).map(|(end, _)| *end).collect();
        self.abandoned.retain(|(_, at)| !due(*at));
        ends
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn addr(n: u8) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, n], 47_820))
    }

    /// Escucha por estas vías cada 200 ms durante un tiempo.
    fn listen(paths: &mut Paths, alive: &[Path], from: Instant, time: Duration) -> Instant {
        let end = from + time;
        let mut now = from;
        while now < end {
            now += ms(200);
            alive.iter().for_each(|path| paths.heard(*path, now));
        }
        now
    }

    const PC: u8 = 1;
    const WIFI: u8 = 2;
    const MOBILE: u8 = 3;
    const PUBLIC: u8 = 4;

    #[test]
    fn abandona_la_direccion_que_desaparecio_y_no_la_que_sigue_viva() {
        let (wifi, mobile) = ((addr(WIFI), addr(PC)), (addr(MOBILE), addr(PC)));
        let mut paths = Paths::default();
        let now = listen(&mut paths, &[wifi, mobile], Instant::now(), ms(3_000));
        assert_eq!(paths.abandon(wifi, now), []);
        let now = listen(&mut paths, &[mobile], now, ms(800));
        assert_eq!(paths.abandon(wifi, now), [], "aún puede ser una racha de pérdidas");
        let now = listen(&mut paths, &[mobile], now, ms(400));
        assert_eq!(paths.abandon(wifi, now), [End::Local(addr(WIFI))]);
        assert_eq!(paths.abandon(wifi, now), [], "una sola vez");

        // Lo mismo, visto desde el otro equipo.
        let flip = |(a, b): Path| (b, a);
        let mut paths = Paths::default();
        let now = listen(&mut paths, &[flip(wifi), flip(mobile)], Instant::now(), ms(3_000));
        let now = listen(&mut paths, &[flip(mobile)], now, ms(1_400));
        assert_eq!(paths.abandon(flip(wifi), now), [End::Remote(addr(WIFI))]);
    }

    /// Si calla todo, la causa no es la vía: cambiarla no arregla nada.
    #[test]
    fn sin_alternativa_viva_no_hace_nada() {
        let (wifi, mobile) = ((addr(WIFI), addr(PC)), (addr(MOBILE), addr(PC)));
        let mut paths = Paths::default();
        let now = listen(&mut paths, &[wifi, mobile], Instant::now(), ms(1_000));
        assert_eq!(paths.abandon(wifi, now + ms(5_000)), []);
        assert_eq!(paths.abandon((addr(9), addr(8)), now), [], "de una vía desconocida no se sabe nada");
        // Una alternativa muerta tampoco molesta a la vía en uso.
        let now = listen(&mut paths, &[wifi], now, ms(5_000));
        assert_eq!(paths.abandon(wifi, now), []);
    }

    /// Todas las vías muertas a la vez: probarlas de una en una costaría más de un
    /// segundo por cada una.
    #[test]
    fn abandona_de_golpe_todo_lo_que_callo() {
        let (local, hairpin) = ((addr(WIFI), addr(PC)), (addr(WIFI), addr(PUBLIC)));
        let mobile = (addr(MOBILE), addr(PUBLIC));
        let mut paths = Paths::default();
        let now = listen(&mut paths, &[local, hairpin, mobile], Instant::now(), ms(2_000));
        let now = listen(&mut paths, &[mobile], now, ms(1_400));
        assert_eq!(paths.abandon(local, now), [End::Local(addr(WIFI)), End::Remote(addr(PC))]);
    }

    #[test]
    fn vuelve_a_probar_lo_abandonado() {
        let (wifi, mobile) = ((addr(WIFI), addr(PC)), (addr(MOBILE), addr(PC)));
        let mut paths = Paths::default();
        let now = listen(&mut paths, &[wifi, mobile], Instant::now(), ms(1_000));
        let now = listen(&mut paths, &[mobile], now, ms(1_400));
        assert_eq!(paths.abandon(wifi, now).len(), 1);
        assert_eq!(paths.retry(now + ms(9_900)), []);
        assert_eq!(paths.retry(now + ms(10_100)), [End::Local(addr(WIFI))]);
        assert_eq!(paths.retry(now + ms(30_000)), []);
    }

    #[test]
    fn la_memoria_de_vias_tiene_un_tope() {
        let t = Instant::now();
        let mut paths = Paths::default();
        for i in 0..1_000u64 {
            paths.heard((addr(PC), SocketAddr::from(([10, 1, 1, 1], i as u16))), t + ms(i));
        }
        assert_eq!(paths.heard.len(), MAX_PATHS);
        assert!(paths.heard.iter().any(|(_, at)| *at == t + ms(999)), "se olvida la más antigua");
    }
}
