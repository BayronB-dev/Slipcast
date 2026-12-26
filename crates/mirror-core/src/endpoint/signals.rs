//! Piezas comunes de la señalización: por dónde va cada mensaje, cuándo se repite y
//! cuánto se acepta de cada dirección.

use super::common::Reach;
use crate::api::PeerRecord;
use mirror_proto::signal::SignalBody;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// Por dónde llegó o por dónde sale un mensaje.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Udp { local: Option<IpAddr>, remote: SocketAddr },
    Cloud,
}

/// Cuándo toca el envío número `sent` de algo que se repite hasta tener respuesta.
pub(super) fn repeat_at(started: Instant, sent: u32) -> Instant {
    let ms = match sent {
        0 => 0,
        1 => 100,
        2 => 300,
        n => 700 + 1_000 * (n as u64 - 3),
    };
    started + Duration::from_millis(ms)
}

/// Si el envío número `sent` va también a los demás puertos en los que puede escuchar un PC. Si a los 300 ms no
/// contestó en el que se le conoce, quizá hoy se lo quedó otro programa.
pub(super) fn tries_every_port(sent: u32) -> bool {
    sent % 3 == 2
}

/// Por dónde va cada copia de una notificación. `near`: alguna de sus direcciones es de esta red, y ahí es más rápido y
/// no cuesta; la nube queda para si calla. Por ella van tres como mucho: la segunda y la tercera, por si al despertar
/// el celular su conexión con ella ya no valía. Más llenarían el cupo que da la nube, y con él el de los demás mensajes.
pub(super) fn alert_reach(sent: u32, near: bool) -> Reach {
    let first_by_cloud = if near { 2 } else { 0 };
    Reach { cloud: sent == first_by_cloud || matches!(sent, 6 | 10), every_port: tries_every_port(sent) }
}

/// Algo que se repite con el mismo número hasta que el otro equipo lo confirme. Así,
/// quien lo recibe varias veces lo atiende una sola.
pub(super) struct Request {
    pub to: PeerRecord,
    pub msg_id: u64,
    pub body: SignalBody,
    pub started: Instant,
    pub until: Instant,
    pub sent: u32,
    pub answered: bool,
}

/// Una pregunta de si otro equipo está, mientras se espera la respuesta.
pub(super) struct Probe {
    ids: Vec<u64>,
    started: Instant,
    sent: u32,
}

impl Probe {
    const TIME: Duration = Duration::from_millis(2_500);

    pub fn new(now: Instant) -> Self {
        Self { ids: Vec::new(), started: now, sent: 0 }
    }

    /// Nadie contestó a tiempo.
    pub fn is_over(&self, now: Instant) -> bool {
        now >= self.started + Self::TIME
    }

    pub fn is_due(&self, now: Instant) -> bool {
        now >= repeat_at(self.started, self.sent)
    }

    /// Por dónde toca preguntar ahora. `near`: hace poco contestó en la red local, y ahí es más rápido y no
    /// cuesta; la nube queda para si calla. Por ella basta una vez: lo que se le entrega no se pierde.
    pub fn reach(&self, near: bool) -> Reach {
        let first_by_cloud = if near { 2 } else { 0 };
        Reach { cloud: self.sent == first_by_cloud || self.sent > 2, every_port: tries_every_port(self.sent) }
    }

    /// Anota con qué números salió esta vez.
    pub fn asked(&mut self, ids: impl IntoIterator<Item = u64>) {
        self.sent += 1;
        self.ids.extend(ids);
    }

    pub fn is_answer(&self, probe: u64) -> bool {
        self.ids.contains(&probe)
    }

    pub fn wake(&self) -> Instant {
        repeat_at(self.started, self.sent).min(self.started + Self::TIME)
    }
}

/// Límite de mensajes por dirección, para no gastar cálculo en descifrar basura.
#[derive(Default)]
pub(super) struct Limiter {
    /// Cuántos puede enviar aún cada una, y cuándo se calculó.
    allowance: HashMap<IpAddr, (f32, Instant)>,
}

impl Limiter {
    const PER_SECOND: f32 = 20.0;
    /// Conectar gasta de golpe varios saludos por cada vía.
    const BURST: f32 = 40.0;
    const MAX_ADDRESSES: usize = 4096;

    pub fn allows(&mut self, ip: IpAddr, now: Instant) -> bool {
        if self.allowance.len() >= Self::MAX_ADDRESSES {
            // Solo pasa si alguien inventa direcciones de origen.
            self.allowance.clear();
        }
        let (left, at) = self.allowance.entry(ip).or_insert((Self::BURST, now));
        let earned = now.saturating_duration_since(*at).as_secs_f32() * Self::PER_SECOND;
        *left = (*left + earned).min(Self::BURST);
        *at = now;
        let allowed = *left >= 1.0;
        if allowed {
            *left -= 1.0;
        }
        allowed
    }
}

/// Lo más pronto que hay que volver a despertar.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Wake(pub Option<Instant>);

impl Wake {
    pub fn at(&mut self, at: impl Into<Option<Instant>>) {
        self.0 = [self.0, at.into()].into_iter().flatten().min();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn se_repite_deprisa_al_principio_y_luego_cada_segundo() {
        let t = Instant::now();
        let times: Vec<_> = (0..7).map(|n| (repeat_at(t, n) - t).as_millis()).collect();
        assert_eq!(times, [0, 100, 300, 700, 1_700, 2_700, 3_700]);
    }

    #[test]
    fn una_notificacion_va_primero_por_casa_y_pocas_veces_por_la_nube() {
        let by_cloud = |near| (0..13).filter(|n| alert_reach(*n, near).cloud).collect::<Vec<_>>();
        assert_eq!((by_cloud(true), by_cloud(false)), (vec![2, 6, 10], vec![0, 6, 10]));
    }

    #[test]
    fn una_direccion_ruidosa_no_perjudica_a_las_demas() {
        let (t, mut limiter) = (Instant::now(), Limiter::default());
        let (noisy, quiet) = (IpAddr::from([10, 0, 0, 1]), IpAddr::from([10, 0, 0, 2]));
        let allowed = (0..1_000).filter(|_| limiter.allows(noisy, t)).count();
        assert_eq!(allowed, Limiter::BURST as usize);
        assert!(limiter.allows(quiet, t));
        let later = t + Duration::from_secs(1);
        assert_eq!((0..1_000).filter(|_| limiter.allows(noisy, later)).count(), 20);
        for i in 0..20_000u32 {
            limiter.allows(IpAddr::from(i.to_be_bytes()), later);
        }
        assert!(limiter.allowance.len() <= Limiter::MAX_ADDRESSES);
    }
}
