//! Ritmo: cuándo codificar la imagen que hay.
//!
//! La pantalla refresca a su ritmo (165 Hz) y se transmite a otro (60). Tomar
//! una muestra cada 16,7 ms daría imágenes de hasta 6 ms de edad; en su lugar se
//! elige qué refrescos transmitir y cada uno sale en cuanto se presenta, con el
//! promedio de cuadros pedido.

/// Sin cambios durante este tiempo, una animación ha terminado. Por encima de los
/// 42 ms de un video de 24 cuadros, para no gastar bits entre dos suyos.
const QUIET_US: u64 = 50_000;
/// Con la imagen ya nítida basta con mantener viva la transmisión.
const HEARTBEAT_US: u64 = 500_000;
/// Tope para afinar algo que nunca llega a quedar nítido, como una foto con grano.
const REFINE_US: u64 = 2_500_000;
/// Máximo que se espera por una imagen que se retrasa.
const MAX_PATIENCE_US: u64 = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shot {
    /// Imagen nueva, con la hora en que Windows la presentó.
    Fresh { presented_us: u64 },
    /// La misma otra vez: para afinarla o porque alguien la pidió.
    Repeat,
}

#[derive(Clone, Copy, Debug)]
struct Waiting {
    presented_us: u64,
    ready_us: u64,
    /// La pantalla llevaba un rato sin cambiar.
    isolated: bool,
}

#[derive(Debug)]
pub struct Pacer {
    interval_us: u64,
    refresh_us: u64,
    /// Cuánto puede adelantarse una imagen a su turno.
    slack_us: u64,
    /// Cuánto esperar de más a una imagen antes de darla por perdida. Con la GPU
    /// ocupada, Windows no presenta a intervalos exactos.
    patience_us: u64,
    due_us: u64,
    last_present_us: Option<u64>,
    waiting: Option<Waiting>,
    hurried: bool,
    sharp: bool,
    refine_until_us: u64,
    last_shot_us: u64,
    /// `None` hasta que hay una primera imagen.
    next_repeat_us: Option<u64>,
}

impl Pacer {
    pub fn new(fps: u32, refresh_us: u64) -> Self {
        let interval_us = 1_000_000 / fps.clamp(1, 1_000) as u64;
        let refresh_us = refresh_us.clamp(1_000, 100_000);
        Self {
            interval_us,
            refresh_us,
            slack_us: (refresh_us * 3 / 4).min(interval_us / 2),
            patience_us: (refresh_us / 2).min(MAX_PATIENCE_US),
            due_us: 0,
            last_present_us: None,
            waiting: None,
            hurried: false,
            sharp: false,
            refine_until_us: 0,
            last_shot_us: 0,
            next_repeat_us: None,
        }
    }

    /// Hay una imagen nueva lista para codificar; reemplaza a la que esperaba.
    pub fn presented(&mut self, presented_us: u64) {
        let earliest = self.due_us.saturating_sub(self.slack_us);
        let expected = presented_us + self.refresh_us;
        // Si la pantalla cambia en cada refresco, la siguiente llegará enseguida
        // y será más reciente: vale la pena esperarla en vez de enviar esta.
        let gap = self.last_present_us.map_or(u64::MAX, |last| presented_us.saturating_sub(last));
        let animated = gap <= self.refresh_us * 3 / 2;
        let ready_us = if presented_us >= earliest {
            presented_us
        } else if animated && expected >= earliest {
            self.due_us.max(expected + self.patience_us)
        } else {
            self.due_us
        };
        self.last_present_us = Some(presented_us);
        self.waiting = Some(Waiting { presented_us, ready_us, isolated: gap > QUIET_US });
    }

    /// Codificar cuanto antes lo que haya, aunque la pantalla no cambie.
    pub fn hurry(&mut self) {
        self.hurried = true;
    }

    /// Qué codificar ahora, si toca algo.
    pub fn poll(&mut self, now_us: u64) -> Option<Shot> {
        if self.deadline_us()? > now_us {
            return None;
        }
        self.last_shot_us = now_us;
        let hurried = std::mem::take(&mut self.hurried);
        if let Some(image) = self.waiting.take() {
            self.due_us = (self.due_us + self.interval_us).max(now_us + self.interval_us - self.slack_us);
            self.sharp = false;
            self.refine_until_us = now_us + QUIET_US + REFINE_US;
            // Un cambio suelto, como abrir una ventana, se afina enseguida.
            let pause = if image.isolated { self.interval_us } else { QUIET_US.max(2 * self.interval_us) };
            self.next_repeat_us = Some(now_us + pause);
            return Some(Shot::Fresh { presented_us: image.presented_us });
        }
        if hurried {
            self.sharp = false;
            self.refine_until_us = now_us + REFINE_US;
        }
        let refining = !self.sharp && now_us < self.refine_until_us;
        self.next_repeat_us = Some(now_us + if refining { self.interval_us } else { HEARTBEAT_US });
        Some(Shot::Repeat)
    }

    /// Resultado de codificar lo último que devolvió [`Self::poll`].
    pub fn encoded(&mut self, sharp: bool) {
        self.sharp = sharp;
        if sharp {
            self.next_repeat_us = Some(self.last_shot_us + HEARTBEAT_US);
        }
    }

    /// Cuándo volver a llamar a [`Self::poll`] si no llega nada antes.
    pub fn deadline_us(&self) -> Option<u64> {
        match self.waiting {
            Some(_) if self.hurried => Some(0),
            Some(image) => Some(image.ready_us),
            None if self.hurried => self.next_repeat_us.map(|_| 0),
            None => self.next_repeat_us,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELIVERY_US: u64 = 50;
    const ENCODE_US: u64 = 2_000;
    const SECOND: u64 = 1_000_000;

    /// Reproduce el bucle real: las imágenes llegan poco después de presentarse,
    /// codificar ocupa el hilo y solo se despierta por una imagen o por el plazo.
    /// `sharp` recibe cuántas veces seguidas se repitió la misma imagen.
    fn run(
        pacer: &mut Pacer,
        presents: impl IntoIterator<Item = u64>,
        until: u64,
        sharp: impl Fn(usize) -> bool,
    ) -> Vec<(u64, Shot)> {
        let mut presents = presents.into_iter().peekable();
        let (mut now, mut repeats, mut shots) = (0, 0, Vec::new());
        while now < until {
            while let Some(present) = presents.next_if(|p| p + DELIVERY_US <= now) {
                pacer.presented(present);
            }
            if let Some(shot) = pacer.poll(now) {
                repeats = if shot == Shot::Repeat { repeats + 1 } else { 0 };
                shots.push((now, shot));
                now += ENCODE_US;
                pacer.encoded(sharp(repeats));
                continue;
            }
            let deadline = pacer.deadline_us().unwrap_or(u64::MAX);
            assert!(deadline > now, "plazo vencido sin nada que hacer: gastaría CPU sin parar");
            let arrival = presents.peek().map_or(u64::MAX, |p| p + DELIVERY_US);
            now = deadline.min(arrival).min(until);
        }
        shots
    }

    fn fresh(shots: &[(u64, Shot)]) -> Vec<(u64, u64)> {
        shots
            .iter()
            .filter_map(|(at, shot)| match shot {
                Shot::Fresh { presented_us } => Some((*at, *presented_us)),
                Shot::Repeat => None,
            })
            .collect()
    }

    /// Edad de la imagen al empezar a codificarla, en el percentil pedido.
    fn age(shots: &[(u64, u64)], percentile: usize) -> u64 {
        let mut ages: Vec<u64> = shots.iter().map(|(at, presented)| at - presented).collect();
        ages.sort_unstable();
        ages[(ages.len() - 1) * percentile / 100]
    }

    fn steady(period: u64, until: u64) -> impl Iterator<Item = u64> {
        (0..until / period).map(move |i| i * period)
    }

    #[test]
    fn una_imagen_aislada_sale_en_cuanto_llega() {
        let shots = run(&mut Pacer::new(60, 6060), [100_000], 110_000, |_| false);
        assert_eq!(shots, [(100_050, Shot::Fresh { presented_us: 100_000 })]);
    }

    /// Muestrear cada 16,7 ms daría imágenes de hasta 6 ms de edad. Seguir a la
    /// pantalla mantiene el promedio pedido y cada una sale recién presentada.
    #[test]
    fn de_165_hz_salen_60_por_segundo_recien_presentadas() {
        for (fps, expected) in [(60, 300), (120, 600)] {
            let shots = run(&mut Pacer::new(fps, 6060), steady(6060, 5 * SECOND), 5 * SECOND, |_| false);
            let shots = fresh(&shots);
            assert!(shots.len().abs_diff(expected) <= expected / 50, "{} de {expected}", shots.len());
            assert!(age(&shots, 99) < 1_000, "edad p99 de {} us a {fps}", age(&shots, 99));
        }
    }

    /// Con la GPU ocupada por otro programa, Windows presenta con saltos de 4 a 8
    /// ms en lugar de 6. Rendirse un instante antes de que llegue la imagen buena
    /// enviaría una vieja y haría esperar a la nueva.
    #[test]
    fn con_una_pantalla_irregular_tampoco_salen_imagenes_viejas() {
        for fps in [60, 120] {
            let mut state = 7u64;
            let presents: Vec<u64> = (1..800u64)
                .map(|i| {
                    state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    i * 6060 + (state >> 33) % 3000 - 1500
                })
                .collect();
            let shots = fresh(&run(&mut Pacer::new(fps, 6060), presents, 4_800_000, |_| false));
            assert!(age(&shots, 95) < 1_000, "edad p95 de {} us a {fps}", age(&shots, 95));
            assert!(shots.len().abs_diff(fps as usize * 48 / 10) < fps as usize / 10, "{}", shots.len());
        }
    }

    #[test]
    fn respeta_los_cuadros_pedidos_con_cualquier_pantalla() {
        for hz in [60, 75, 90, 120, 144, 165, 240, 360] {
            for fps in [24, 30, 60, 90, 120] {
                let period = SECOND / hz;
                let shots =
                    run(&mut Pacer::new(fps, period), steady(period, 4 * SECOND), 4 * SECOND, |_| false);
                let count = fresh(&shots).len() as u64;
                let expected = 4 * hz.min(fps as u64);
                assert!(count <= expected + 2, "{count} de {expected} con {hz} Hz y {fps} fps");
                assert!(count >= expected * 95 / 100, "{count} de {expected} con {hz} Hz y {fps} fps");
            }
        }
    }

    #[test]
    fn un_video_de_60_en_pantalla_de_165_no_pierde_cuadros() {
        // El navegador presenta en el refresco siguiente a cada instante ideal.
        let video: Vec<u64> = (1..300u64).map(|i| (i * 16_667).div_ceil(6060) * 6060).collect();
        let shots = run(&mut Pacer::new(60, 6060), video.clone(), 5 * SECOND, |_| false);
        let shots = fresh(&shots);
        assert_eq!(shots.iter().map(|(_, presented)| *presented).collect::<Vec<_>>(), video);
        assert!(age(&shots, 95) <= 4_000, "edad p95 de {} us", age(&shots, 95));
    }

    #[test]
    fn la_ultima_imagen_de_una_rafaga_no_se_pierde() {
        for burst in 1..12u64 {
            let last = (burst - 1) * 6060;
            let shots = run(&mut Pacer::new(60, 6060), steady(6060, burst * 6060), 200_000, |_| true);
            let (at, presented) = *fresh(&shots).last().unwrap();
            assert_eq!(presented, last);
            assert!(at - presented <= 17_000, "esperó {} us", at - presented);
        }
    }

    #[test]
    fn quieto_se_afina_hasta_quedar_nitido_y_luego_late() {
        let shots = run(&mut Pacer::new(60, 6060), [0], 4 * SECOND, |repeats| repeats >= 25);
        let repeats: Vec<u64> = shots[1..].iter().map(|(at, _)| *at).collect();
        assert!((16_000..20_000).contains(&repeats[0]), "empezó a los {} us", repeats[0]);
        assert!(repeats[..25].windows(2).all(|w| (16_000..20_000).contains(&(w[1] - w[0]))));
        assert!(repeats[24..].windows(2).all(|w| (490_000..=510_000).contains(&(w[1] - w[0]))));
        assert!((30..=33).contains(&repeats.len()), "{} repeticiones", repeats.len());
    }

    /// Afinar entre dos imágenes de una animación gastaría red en algo que se va a
    /// reemplazar enseguida, y retrasaría la que viene.
    #[test]
    fn al_final_de_una_animacion_espera_a_que_se_detenga() {
        let shots = run(&mut Pacer::new(60, 6060), steady(6060, 300_000), 500_000, |_| false);
        let last = fresh(&shots).last().unwrap().0;
        let first_repeat = shots.iter().find(|(_, shot)| *shot == Shot::Repeat).unwrap().0;
        assert!((48_000..60_000).contains(&(first_repeat - last)), "{} us", first_repeat - last);
    }

    #[test]
    fn un_cambio_que_ya_sale_nitido_no_se_repite_en_vano() {
        let shots = run(&mut Pacer::new(60, 6060), [0], 1_100_000, |_| true);
        assert_eq!(shots.len(), 3, "la imagen y dos latidos: {shots:?}");
    }

    #[test]
    fn si_no_queda_nitido_deja_de_insistir() {
        let shots = run(&mut Pacer::new(60, 6060), [0], 5 * SECOND, |_| false);
        let late = shots.iter().filter(|(at, _)| *at > 3 * SECOND).count();
        assert!((3..=5).contains(&late), "{late} repeticiones entre el tercer y el quinto segundo");
    }

    #[test]
    fn afinar_no_retrasa_la_siguiente_imagen() {
        for next in (60_000..400_000).step_by(1_777) {
            let shots = run(&mut Pacer::new(60, 6060), [0, next], next + 30_000, |_| false);
            let (at, presented) = fresh(&shots)[1];
            assert!(at - presented <= DELIVERY_US + ENCODE_US, "esperó {} us", at - presented);
        }
    }

    #[test]
    fn un_video_no_intercala_repeticiones() {
        for period in [33_333, 41_667] {
            let end = 24 * period;
            let shots = run(&mut Pacer::new(60, 6060), steady(period, end), end, |_| false);
            // Tras la primera imagen todavía no se sabe que es un video.
            let second = Shot::Fresh { presented_us: period };
            let playing = shots.iter().skip_while(|(_, shot)| *shot != second);
            assert!(playing.clone().count() > 20);
            assert!(playing.clone().all(|(_, shot)| *shot != Shot::Repeat));
        }
    }

    #[test]
    fn un_pedido_urgente_no_espera_a_que_cambie_la_pantalla() {
        let mut pacer = Pacer::new(60, 6060);
        pacer.hurry();
        assert_eq!(pacer.poll(0), None, "todavía no hay imagen");
        assert_eq!(pacer.deadline_us(), None);

        pacer.presented(1_000);
        assert_eq!(pacer.poll(1_050), Some(Shot::Fresh { presented_us: 1_000 }));
        pacer.encoded(true);
        assert_eq!(pacer.poll(3_000), None);

        pacer.hurry();
        assert!(pacer.deadline_us().unwrap() <= 3_000);
        assert_eq!(pacer.poll(3_000), Some(Shot::Repeat));
        pacer.encoded(false);
        assert_eq!(pacer.poll(3_001), None);

        // Si además hay una imagen esperando su turno, va esa.
        pacer.presented(4_000);
        assert_eq!(pacer.poll(4_050), None);
        pacer.hurry();
        assert_eq!(pacer.poll(4_060), Some(Shot::Fresh { presented_us: 4_000 }));
    }

    #[test]
    fn soporta_parametros_absurdos() {
        for (fps, refresh) in [(0, 0), (255, 0), (1, u64::MAX), (u32::MAX, 1)] {
            let shots = run(&mut Pacer::new(fps, refresh), steady(6060, SECOND), SECOND, |_| false);
            assert!(!shots.is_empty());
        }
    }
}
