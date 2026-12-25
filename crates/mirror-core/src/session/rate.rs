//! De la capacidad de la red a la tasa a la que conviene codificar.

use super::queue::{Echo, QueueGuard};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Margen para reenvíos, sonido y la variación propia de cada cuadro.
const MARGIN_PCT: u64 = 85;
const MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Por debajo de esta parte del objetivo, la estimación no mide la red.
const IDLE_PCT: u64 = 30;
/// Sin llegar en este tiempo a esta parte del objetivo, la pantalla estaba quieta.
const REST: Duration = Duration::from_secs(2);
const REST_PCT: u64 = 10;
/// Mientras tanto, str0m retiene el video al ritmo de su estimación hundida.
const MIN_RESTART_INTERVAL: Duration = Duration::from_millis(500);
/// Hasta aquí, las pérdidas no son señal de que sobre tráfico.
const MAX_CLEAN_LOSS: f32 = 0.02;
/// Mientras str0m busca la capacidad por primera vez no se le ponen límites.
const DISCOVERY: Duration = Duration::from_millis(1_500);
/// Tras rehacer la estimación, str0m ignora lo que se le pida durante un segundo.
const AFTER_RESTART: Duration = Duration::from_millis(300);
/// Lo que tarda en saberse el resultado de un sondeo.
const PROBE_TIME: Duration = Duration::from_millis(500);
/// La estimación no crece tanto en un segundo si no es por un sondeo.
const JUMP_PCT: u64 = 140;
const DEFAULT_LIMITS: (u32, u32) = (500_000, 50_000_000);

/// Promedio del último segundo.
#[derive(Debug)]
pub(super) struct Meter {
    buckets: [u64; Self::BUCKETS as usize],
    start: Instant,
    /// Tramo de 100 ms más reciente que se tocó, contado desde `start`.
    latest: u64,
}

impl Meter {
    const BUCKETS: u64 = 10;

    pub fn new(now: Instant) -> Self {
        Self { buckets: [0; Self::BUCKETS as usize], start: now, latest: 0 }
    }

    fn slot(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.start).as_millis() as u64 / 100
    }

    pub fn add(&mut self, bytes: usize, now: Instant) {
        let slot = self.slot(now).max(self.latest);
        for stale in (self.latest + 1..=slot).rev().take(Self::BUCKETS as usize) {
            self.buckets[(stale % Self::BUCKETS) as usize] = 0;
        }
        self.latest = slot;
        self.buckets[(slot % Self::BUCKETS) as usize] += bytes as u64;
    }

    pub fn bps(&self, now: Instant) -> u32 {
        let current = self.slot(now);
        let oldest = (current + 1).saturating_sub(Self::BUCKETS);
        let kept = (self.latest + 1).saturating_sub(Self::BUCKETS);
        let slots = oldest.max(kept)..=current.min(self.latest);
        let bytes: u64 = slots.map(|s| self.buckets[(s % Self::BUCKETS) as usize]).sum();
        (bytes * 8).min(u32::MAX as u64) as u32
    }
}

/// Bytes de archivos que pueden estar en camino a la vez: solo lo que la red no use.
/// SCTP por sí solo llenaría la cola hasta que algo se perdiera, y el video y los
/// clics esperarían detrás.
#[derive(Debug)]
struct FileWindow {
    bytes: f64,
    used_at: Instant,
    /// Hubo algo que enviar y no cupo.
    limiting: bool,
}

impl FileWindow {
    const START: f64 = 16.0 * 1024.0;
    const MAX: f64 = 1024.0 * 1024.0;

    fn new(now: Instant) -> Self {
        Self { bytes: Self::START, used_at: now, limiting: false }
    }

    /// Si caben `bytes` más con `in_flight` sin confirmar. Uno siempre cabe.
    fn allows(&mut self, bytes: usize, in_flight: usize, now: Instant) -> bool {
        if now > self.used_at + Duration::from_secs(2) {
            // Lo aprendido antes de la pausa ya no vale.
            self.bytes = self.bytes.min(Self::START);
        }
        self.used_at = now;
        let fits = in_flight == 0 || (in_flight + bytes) as f64 <= self.bytes;
        self.limiting |= !fits;
        fits
    }

    /// Si una bajada de la estimación se le puede achacar a los archivos; entonces
    /// ceden ellos. Con la ventana ya al mínimo, no.
    fn takes_blame(&mut self, fell: bool, now: Instant) -> bool {
        let guilty = self.bytes > Self::START / 4.0 && now < self.used_at + Duration::from_millis(500);
        if guilty && fell {
            self.bytes *= 0.75;
        }
        guilty
    }

    /// Cede antes de que el video tenga que frenar, y solo avanza si era esta
    /// ventana lo que frenaba.
    fn adjust(&mut self, queue_us: u32, limit_us: u32) {
        let limiting = std::mem::take(&mut self.limiting);
        if queue_us > limit_us / 2 {
            self.bytes *= 0.75;
        } else if queue_us < limit_us / 4 && limiting {
            self.bytes *= 1.125;
        }
        self.bytes = self.bytes.clamp(1.0, Self::MAX);
    }
}

/// Lo que hay que decirle a str0m.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    /// Buscar hasta esta capacidad.
    Want(u32),
    /// Olvidar lo estimado y partir de aquí.
    Restart(u32),
}

/// Combina la estimación de str0m con la cola que se observa en la red.
#[derive(Debug)]
pub(super) struct RateControl {
    limits: (u32, u32),
    /// Con lo que se empieza a medir una vía.
    start: u32,
    /// Estimaciones de str0m en el último segundo, y la anterior a ellas.
    estimates: VecDeque<(Instant, u32)>,
    /// La última en la que se puede confiar.
    good: u32,
    loss: f32,
    queue: QueueGuard,
    files: FileWindow,
    announced: Option<(Instant, u32)>,
    traffic: Meter,
    /// Solo el video, sin el relleno que añade str0m, y cuándo hubo bastante.
    video: Meter,
    busy_at: Instant,
    /// Lo último que se le dijo buscar a str0m, y hasta cuándo no conviene cambiarlo.
    wanted: Option<u32>,
    wanted_frozen_until: Instant,
    restart: Option<u32>,
    restarted_at: Option<Instant>,
}

impl RateControl {
    pub fn new(estimate_bps: u32, now: Instant) -> Self {
        Self {
            limits: DEFAULT_LIMITS,
            start: estimate_bps,
            estimates: VecDeque::from([(now, estimate_bps)]),
            good: estimate_bps,
            loss: 0.0,
            queue: QueueGuard::new(),
            files: FileWindow::new(now),
            announced: None,
            traffic: Meter::new(now),
            video: Meter::new(now),
            busy_at: now,
            wanted: None,
            wanted_frozen_until: now,
            restart: None,
            restarted_at: None,
        }
    }

    pub fn set_limits(&mut self, min_bps: u32, max_bps: u32) {
        self.limits = (min_bps.min(max_bps), max_bps);
    }

    pub fn sent(&mut self, bytes: usize, now: Instant) {
        self.traffic.add(bytes, now);
    }

    pub fn sent_video(&mut self, bytes: usize, now: Instant) {
        self.video.add(bytes, now);
        if self.video.bps(now) as u64 * 100 < self.target() as u64 * REST_PCT {
            return;
        }
        if now > self.busy_at + REST {
            self.queue.wake();
        }
        self.busy_at = now;
    }

    fn idle(&self, now: Instant) -> bool {
        (self.traffic.bps(now) as u64 * 100) < self.target() as u64 * IDLE_PCT
    }

    /// Nueva estimación de str0m. Con el escritorio quieto, cualquier pico de
    /// retardo la hunde al 85 % de lo poco que se envía; eso no dice nada de la
    /// red, y además frenaría la salida del próximo cuadro grande.
    ///
    /// Tras un atasco también se hunde sola: recuerda las pérdidas durante varios
    /// segundos aunque la cola ya no exista. Ahí manda la capacidad medida.
    pub fn estimated(&mut self, bps: u32, now: Instant) {
        let fell = self.estimates.back().is_some_and(|(_, last)| bps < *last);
        while self.estimates.get(1).is_some_and(|(at, _)| *at + Duration::from_secs(1) < now) {
            self.estimates.pop_front();
        }
        let lowest = self.estimates.iter().map(|(_, bps)| *bps).min().unwrap_or(bps);
        self.estimates.push_back((now, bps));
        if bps as u64 * 100 > lowest as u64 * JUMP_PCT {
            self.queue.promise(bps as f64 * MARGIN_PCT as f64 / 100.0);
        }
        let clean = self.loss < MAX_CLEAN_LOSS;
        let known = self.queue.known_capacity_bps(now).filter(|_| clean);
        let unrelated = self.idle(now) || (clean && self.files.takes_blame(fell, now));
        // Un retroceso del 15 % tras notar una sobrecarga es normal; más, no.
        let (floor, tolerated_pct) = match known {
            Some(capacity) if !unrelated || capacity > self.good => (capacity, 75),
            _ if unrelated => (self.good, 90),
            _ => (0, 0),
        };
        if bps as u64 * 100 >= floor as u64 * tolerated_pct {
            self.good = bps;
            return;
        }
        self.good = floor;
        if self.restarted_at.is_none_or(|at| now >= at + MIN_RESTART_INTERVAL) {
            self.restart_from(floor, now);
        }
    }

    /// Parte de los paquetes que se pierde.
    pub fn lost(&mut self, fraction: f32) {
        self.loss = fraction;
    }

    pub fn asked(&mut self, now: Instant) {
        self.queue.asked(now);
    }

    pub fn delivering(&mut self) {
        self.queue.delivering();
    }

    pub fn answered(&mut self, echo: Echo) {
        let enough = self.target() as f64 * IDLE_PCT as f64 / 100.0;
        let believed = self.good as f64 * MARGIN_PCT as f64 / 100.0;
        self.queue.observe(echo, if self.idle(echo.at) { enough } else { 0.0 }, believed);
        if let Some((queue_us, limit_us)) = self.queue.standing_queue_us() {
            self.files.adjust(queue_us, limit_us);
        }
        if let Some(measured) = self.queue.take_measured() {
            if (self.good as u64) * 10 < measured as u64 * 9 {
                self.good = measured;
                self.restart_from(measured, echo.at);
            }
        }
    }

    fn restart_from(&mut self, bps: u32, now: Instant) {
        self.restarted_at = Some(now);
        self.restart = Some(bps);
        self.estimates = VecDeque::from([(now, bps)]);
        self.wanted = None;
    }

    /// Otra vía es otra red: se empieza con la misma prudencia que al conectar.
    pub fn path_changed(&mut self, now: Instant) {
        self.queue.forget();
        self.good = self.good.min(self.start);
        self.restart_from(self.good, now);
        self.wanted = Some(self.most());
        self.wanted_frozen_until = now + DISCOVERY;
    }

    /// Hasta dónde interesa buscar como máximo.
    fn most(&self) -> u32 {
        (self.limits.1 as u64 * 100 / MARGIN_PCT).min(u32::MAX as u64) as u32
    }

    /// Si un trozo de archivo puede salir ya, con `in_flight` bytes sin confirmar.
    pub fn allows_file(&mut self, bytes: usize, in_flight: usize, now: Instant) -> bool {
        self.files.allows(bytes, in_flight, now)
    }

    /// Si el video debe esperar a que la red se vacíe.
    pub fn holds(&self, now: Instant) -> bool {
        self.queue.holds(now)
    }

    pub fn resumes_at(&self) -> Option<Instant> {
        self.queue.paused_until()
    }

    pub fn target(&self) -> u32 {
        self.capacity().clamp(self.limits.0, self.limits.1)
    }

    /// Lo que admite la red, interese o no usarlo todo.
    pub fn capacity(&self) -> u32 {
        let estimated = (self.good as u64 * MARGIN_PCT / 100) as u32;
        self.queue.cap_bps().map_or(estimated, |cap| cap.min(estimated)).max(self.limits.0)
    }

    /// Órdenes pendientes para str0m; llamar hasta que devuelva `None`.
    pub fn order(&mut self, now: Instant) -> Option<Order> {
        if let Some(good) = self.restart {
            // Los sondeos con los que str0m empieza no pasan del doble de lo que
            // se le dijo buscar.
            if self.wanted.is_none() {
                self.wanted = Some(good / 2);
                self.wanted_frozen_until = now + AFTER_RESTART;
                return self.wanted.map(Order::Want);
            }
            self.restart = None;
            return Some(Order::Restart(good));
        }
        let most = self.most();
        let Some(wanted) = self.wanted else {
            self.wanted = Some(most);
            self.wanted_frozen_until = now + DISCOVERY;
            return Some(Order::Want(most));
        };
        if now < self.wanted_frozen_until {
            return None;
        }
        // str0m sondea una vez cuando se le pide buscar más, al doble de lo estimado.
        let double = (self.good.saturating_mul(2)).min(most);
        if wanted < double && self.queue.wants_probe(now) {
            self.wanted = Some(double);
            self.wanted_frozen_until = now + PROBE_TIME;
            return Some(Order::Want(double));
        }
        // Por su cuenta sondea a varias veces lo que se le dice buscar: tiene que ser
        // proporcional a lo que hay, o cada sondeo atascaría una red lenta.
        let ideal = ((self.good as u64 * 3 / 2) as u32).min(most);
        let short = wanted < ideal && (wanted as u64) * 10 < self.good as u64 * 11;
        let excessive = wanted > most || wanted as u64 >= self.good as u64 * 2;
        if ideal == wanted || !(short || excessive) {
            return None;
        }
        self.wanted = Some(ideal);
        Some(Order::Want(ideal))
    }

    /// Objetivo nuevo, si cambió lo bastante como para molestar al codificador.
    pub fn poll(&mut self, now: Instant) -> Option<u32> {
        if self.announced.is_some() && self.deadline()? > now {
            return None;
        }
        let target = self.target();
        self.announced = Some((now, target));
        Some(target)
    }

    /// Cuándo se podrá anunciar un cambio aplazado.
    pub fn deadline(&self) -> Option<Instant> {
        let (at, last) = self.announced?;
        let changed = self.target().abs_diff(last) > last / 20;
        changed.then(|| at + MIN_INTERVAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Envía a una tasa constante durante un tiempo.
    fn send(rate: &mut RateControl, from: Instant, time: Duration, bps: u32) -> Instant {
        let end = from + time;
        let mut now = from;
        while now < end {
            now += ms(10);
            rate.sent(bps as usize / 800, now);
        }
        now
    }

    fn orders(rate: &mut RateControl, now: Instant) -> Vec<Order> {
        std::iter::from_fn(|| rate.order(now)).collect()
    }

    #[test]
    fn el_medidor_promedia_el_ultimo_segundo() {
        let t = Instant::now();
        let mut meter = Meter::new(t);
        for i in 0..200u64 {
            meter.add(1_250, t + ms(i * 10));
        }
        let bps = meter.bps(t + ms(1_990));
        assert!((900_000..=1_100_000).contains(&bps), "{bps}");
        assert!(meter.bps(t + ms(2_490)) < 600_000);
        assert_eq!(meter.bps(t + ms(3_100)), 0);
        assert_eq!(meter.bps(t), 0, "una hora anterior no debe romper nada");
    }

    #[test]
    fn los_archivos_ceden_en_cuanto_aparece_cola() {
        let t = Instant::now();
        let mut window = FileWindow::new(t);
        assert!(window.allows(4_000, 12_000, t));
        assert!(!window.allows(4_000, 13_000, t));
        for _ in 0..60 {
            window.allows(4_000, usize::MAX / 2, t);
            window.adjust(1_000, 30_000);
        }
        assert_eq!(window.bytes, FileWindow::MAX);
        window.adjust(10_000, 30_000);
        assert_eq!(window.bytes, FileWindow::MAX);
        (0..60).for_each(|_| window.adjust(40_000, 30_000));
        assert!(!window.allows(4_000, 1, t));
        assert!(window.allows(4_000, 0, t), "nunca se detiene del todo");
    }

    /// Si el archivo se lee despacio, la ventana no debe crecer sin que nadie haya
    /// comprobado que cabe.
    #[test]
    fn la_ventana_no_crece_si_no_es_lo_que_frena() {
        let t = Instant::now();
        let mut window = FileWindow::new(t);
        for _ in 0..60 {
            assert!(window.allows(4_000, 4_000, t));
            window.adjust(0, 30_000);
        }
        assert_eq!(window.bytes, FileWindow::START);
        window.bytes = FileWindow::MAX;
        assert!(!window.allows(4_000, 100_000, t + ms(5_000)), "tras una pausa se empieza de nuevo");
    }

    #[test]
    fn el_objetivo_deja_margen_y_respeta_los_limites() {
        let t = Instant::now();
        let mut rate = RateControl::new(10_000_000, t);
        assert_eq!(rate.poll(t), Some(8_500_000), "el inicial también se anuncia");
        assert_eq!(rate.poll(t), None);
        rate.set_limits(2_000_000, 5_000_000);
        assert_eq!(rate.poll(t + ms(100)), Some(5_000_000));
        let now = send(&mut rate, t, ms(1_500), 5_000_000);
        rate.estimated(500_000, now);
        assert_eq!(rate.poll(now), Some(2_000_000));
    }

    #[test]
    fn no_molesta_por_cambios_pequenos_ni_demasiado_seguidos() {
        let t = Instant::now();
        let mut rate = RateControl::new(10_000_000, t);
        rate.poll(t);
        let now = send(&mut rate, t, ms(1_500), 8_500_000);
        rate.estimated(10_400_000, now);
        assert_eq!(rate.poll(now), None, "menos del 5 %");
        rate.estimated(12_000_000, now);
        assert_eq!(rate.poll(now), Some(10_200_000));
        rate.estimated(14_000_000, now + ms(20));
        assert_eq!(rate.poll(now + ms(20)), None);
        assert_eq!(rate.deadline(), Some(now + ms(100)), "el cambio no se olvida, se aplaza");
        assert_eq!(rate.poll(now + ms(100)), Some(11_900_000));
        assert_eq!(rate.deadline(), None);
    }

    /// Con el escritorio quieto, un pico de retardo hunde la estimación al 85 %
    /// de lo poco que se envía. No es la red: es que no hay qué enviar.
    #[test]
    fn el_reposo_no_hunde_el_objetivo() {
        let t = Instant::now();
        let mut rate = RateControl::new(20_000_000, t);
        rate.poll(t);
        let now = send(&mut rate, t, ms(2_000), 17_000_000);
        let now = send(&mut rate, now, ms(1_500), 200_000);
        orders(&mut rate, now);
        rate.estimated(170_000, now);
        // Sin rebajar antes lo buscado, rehacerla provocaría una ráfaga de sondeos.
        let expected = [Order::Want(10_000_000), Order::Restart(20_000_000)];
        assert_eq!(orders(&mut rate, now), expected);
        assert_eq!(rate.poll(now), None);
        assert_eq!(rate.target(), 17_000_000);
        rate.estimated(160_000, now + ms(50));
        assert_eq!(orders(&mut rate, now + ms(50)), [], "sin insistir a cada paso");
        assert_eq!(orders(&mut rate, now + ms(400)), [Order::Want(30_000_000)]);
        rate.estimated(160_000, now + ms(2_500));
        assert_eq!(orders(&mut rate, now + ms(2_500)).len(), 2);
    }

    /// Los sondeos de str0m van a 2 veces lo que se le dice buscar. Con el máximo
    /// de una red local, en una red móvil cada uno encolaría medio segundo.
    #[test]
    fn lo_que_se_busca_es_proporcional_a_lo_que_hay() {
        let t = Instant::now();
        let mut rate = RateControl::new(4_000_000, t);
        rate.set_limits(1_000_000, 42_500_000);
        assert_eq!(orders(&mut rate, t), [Order::Want(50_000_000)], "al empezar, sin límite");
        assert_eq!(orders(&mut rate, t + ms(1_000)), []);
        assert_eq!(orders(&mut rate, t + ms(2_000)), [Order::Want(6_000_000)]);
        rate.estimated(5_800_000, t + ms(2_100));
        assert_eq!(orders(&mut rate, t + ms(2_100)), [Order::Want(8_700_000)]);
        rate.estimated(40_000_000, t + ms(2_200));
        assert_eq!(orders(&mut rate, t + ms(2_200)), [Order::Want(50_000_000)]);
        assert_eq!(orders(&mut rate, t + ms(2_300)), []);
        let now = send(&mut rate, t + ms(2_300), ms(1_500), 34_000_000);
        rate.estimated(6_000_000, now);
        assert_eq!(orders(&mut rate, now), [Order::Want(9_000_000)]);
    }

    /// Tras un atasco, str0m recuerda las pérdidas durante varios segundos aunque la
    /// cola ya no exista. Si se midió la capacidad, manda la medida.
    #[test]
    fn la_capacidad_medida_corrige_una_estimacion_deprimida() {
        let t = Instant::now();
        let mut rate = RateControl::new(10_000_000, t);
        let (mut now, mut received) = (t, 0u32);
        orders(&mut rate, t);
        for i in 0..60u64 {
            now = send(&mut rate, now, ms(50), 8_500_000);
            // Cola de 60 ms entre los pings 20 y 35, con la red entregando 6 Mbps.
            let queue_us = if (20..35).contains(&i) { 60_000 } else { 0 };
            received += 37_500;
            let (rtt_us, remote_us) = (20_000 + queue_us, i * 50_000 + queue_us as u64);
            rate.asked(now - Duration::from_micros(rtt_us as u64));
            rate.answered(Echo { at: now, rtt_us, remote_us, received_bytes: received });
            if i == 30 {
                rate.estimated(1_000_000, now);
            }
        }
        assert!(rate.target() > 4_500_000, "{}", rate.target());
        let got = orders(&mut rate, now);
        assert!(got.iter().any(|o| matches!(o, Order::Restart(5_800_000..=6_200_000))), "{got:?}");

        // La estimación también puede hundirse después, ya sin cola ni pérdidas.
        now = send(&mut rate, now, ms(2_100), 5_000_000);
        rate.estimated(3_000_000, now);
        assert!(rate.target() > 4_500_000, "{}", rate.target());
        assert_eq!(orders(&mut rate, now).len(), 2);
        // Con pérdidas es otra cosa: hay redes que tiran lo que sobra sin encolarlo.
        now = send(&mut rate, now, ms(2_100), 5_000_000);
        rate.lost(0.05);
        rate.estimated(3_000_000, now);
        assert_eq!(rate.target(), 2_550_000);
    }

    /// La estimación crece despacio por sí sola. Un salto solo puede ser un sondeo que
    /// encontró sitio, y vale más que la capacidad medida antes.
    #[test]
    fn un_salto_de_la_estimacion_levanta_el_limite() {
        let t = Instant::now();
        let run = |estimates: [u32; 4]| {
            let mut rate = RateControl::new(10_000_000, t);
            let (mut now, mut received) = (t, 0u32);
            for i in 0..100u64 {
                now = send(&mut rate, now, ms(50), 5_000_000);
                let queue_us = if (20..35).contains(&i) { 60_000 } else { 0 };
                received += 37_500;
                let (rtt_us, remote_us) = (20_000 + queue_us, i * 50_000 + queue_us as u64);
                rate.asked(now - Duration::from_micros(rtt_us as u64));
                rate.answered(Echo { at: now, rtt_us, remote_us, received_bytes: received });
                orders(&mut rate, now);
                if let Some(bps) = (i.checked_sub(60)).and_then(|i| estimates.get(i as usize)) {
                    rate.estimated(*bps, now);
                }
            }
            rate.target()
        };
        let slow = run([6_000_000, 6_600_000, 7_200_000, 7_900_000]);
        assert!(slow < 6_000_000, "{slow}");
        let jump = run([6_000_000, 6_000_000, 11_500_000, 11_500_000]);
        assert!(jump > 9_000_000, "{jump}");
    }

    /// Con el límite puesto y sin cola, se sondea al doble de lo que hay.
    #[test]
    fn busca_capacidad_a_proposito_cuando_esta_limitado() {
        let t = Instant::now();
        let mut rate = RateControl::new(10_000_000, t);
        let (mut now, mut received, mut wanted) = (t, 0u32, Vec::new());
        for i in 0..160u64 {
            now = send(&mut rate, now, ms(50), 5_000_000);
            let queue_us = if (20..35).contains(&i) { 60_000 } else { 0 };
            received += 37_500;
            let (rtt_us, remote_us) = (20_000 + queue_us, i * 50_000 + queue_us as u64);
            rate.asked(now - Duration::from_micros(rtt_us as u64));
            rate.answered(Echo { at: now, rtt_us, remote_us, received_bytes: received });
            if i == 36 {
                rate.estimated(6_000_000, now);
            }
            wanted.extend(orders(&mut rate, now).into_iter().filter_map(|o| match o {
                Order::Want(bps) if i > 36 => Some(bps),
                _ => None,
            }));
        }
        assert_eq!(wanted, [12_000_000, 9_000_000, 12_000_000, 9_000_000]);
    }

    /// str0m no distingue quién llena la red. Si hay un archivo en camino, cede él.
    #[test]
    fn ante_una_sobrecarga_ceden_los_archivos_y_no_el_video() {
        let t = Instant::now();
        let mut rate = RateControl::new(10_000_000, t);
        orders(&mut rate, t);
        let mut now = send(&mut rate, t, ms(2_000), 8_500_000);
        let mut estimate = 10_000_000;
        assert!(rate.allows_file(4_000, 12_000, now));
        for _ in 0..3 {
            now = send(&mut rate, now, ms(100), 8_500_000);
            estimate = estimate * 85 / 100;
            rate.estimated(estimate, now);
            assert_eq!(rate.target(), 8_500_000);
        }
        assert!(!rate.allows_file(4_000, 12_000, now), "el archivo tuvo que ceder");
        assert!(orders(&mut rate, now).contains(&Order::Restart(10_000_000)));
        // Si con los archivos casi parados sigue bajando, es la red.
        for _ in 0..10 {
            now = send(&mut rate, now, ms(100), 8_500_000);
            rate.allows_file(4_000, 12_000, now);
            estimate = estimate * 85 / 100;
            rate.estimated(estimate, now);
        }
        assert!(rate.target() < 3_000_000, "{}", rate.target());
    }

    /// Una cola en la red manda más que la estimación de str0m.
    #[test]
    fn la_cola_de_la_red_limita_el_objetivo() {
        let t = Instant::now();
        let mut rate = RateControl::new(10_000_000, t);
        rate.poll(t);
        let mut now = t;
        for i in 0..20u64 {
            now = send(&mut rate, now, ms(100), 8_500_000);
            // La red entrega 3 Mbps y la cola crece sin parar.
            let queue_us = i.saturating_sub(8) * 40_000;
            rate.asked(now - Duration::from_micros(20_000 + queue_us));
            rate.answered(Echo {
                at: now,
                rtt_us: 20_000 + queue_us as u32,
                remote_us: i * 100_000,
                received_bytes: (i * 37_500) as u32,
            });
        }
        assert!(rate.target() < 3_000_000, "{}", rate.target());
        assert!(rate.poll(now).is_some());
        assert!(rate.holds(now), "con tanta cola conviene callar");
        rate.path_changed(now);
        assert_eq!(rate.target(), 8_500_000, "otra vía, otra cola");
        assert!(!rate.holds(now));
    }

    /// Con tráfico, unos paquetes esperan a otros y el retardo sube algo aunque sobre red.
    /// Comparado con el del reposo parecería una cola, y la tasa caería sin motivo justo
    /// al volver a moverse la imagen.
    #[test]
    fn al_salir_del_reposo_el_retardo_normal_no_parece_una_cola() {
        let run = |busy_rtt_us: fn(u32) -> u32| {
            let t = Instant::now();
            let mut rate = RateControl::new(20_000_000, t);
            let (mut now, mut received) = (t, 0u32);
            let mut ping = |rate: &mut RateControl, now: Instant, rtt_us: u32, bytes: u32| {
                received += bytes;
                rate.asked(now - Duration::from_micros(rtt_us as u64));
                let remote_us = (now - t).as_micros() as u64;
                rate.answered(Echo { at: now, rtt_us, remote_us, received_bytes: received });
            };
            for _ in 0..10 {
                now += ms(500);
                ping(&mut rate, now, 30_000, 200);
            }
            for i in 0..40 {
                for _ in 0..5 {
                    now += ms(10);
                    rate.sent(21_250, now);
                    rate.sent_video(20_000, now);
                }
                ping(&mut rate, now, busy_rtt_us(i), 106_250);
            }
            rate.target()
        };
        assert_eq!(run(|_| 62_000), 17_000_000);
        let growing = run(|i| 40_000 + i * 8_000);
        assert!(growing < 15_000_000, "una cola de verdad se sigue notando: {growing}");
        let sudden = run(|_| 85_000);
        assert!(sudden < 16_000_000, "también la que aparece de golpe: {sudden}");
    }

    /// De la red local a la móvil: la tasa anterior la inundaría.
    #[test]
    fn otra_via_se_mide_desde_el_principio() {
        let t = Instant::now();
        let mut rate = RateControl::new(4_000_000, t);
        orders(&mut rate, t);
        let now = send(&mut rate, t, ms(3_000), 34_000_000);
        rate.estimated(40_000_000, now);
        orders(&mut rate, now);
        rate.path_changed(now);
        assert_eq!(rate.target(), 3_400_000);
        let seek = 50_000_000 / 85 * 100;
        assert_eq!(orders(&mut rate, now), [Order::Restart(4_000_000)]);
        assert!(rate.wanted.is_some_and(|bps| bps >= seek), "como al conectar, sin límite");
        // Si la nueva vía ya se sabía peor que el comienzo, no se sube.
        rate.estimated(1_000_000, now + ms(100));
        rate.path_changed(now + ms(100));
        assert_eq!(rate.target(), 850_000);
    }

    #[test]
    fn una_caida_con_trafico_real_se_obedece() {
        let t = Instant::now();
        let mut rate = RateControl::new(20_000_000, t);
        rate.poll(t);
        let now = send(&mut rate, t, ms(2_000), 17_000_000);
        orders(&mut rate, now);
        rate.estimated(4_000_000, now);
        assert_eq!(rate.poll(now), Some(3_400_000));
        // Desde ahí se envía menos porque se pidió menos: no es reposo.
        let now = send(&mut rate, now, ms(2_000), 3_400_000);
        rate.estimated(2_000_000, now);
        assert_eq!(rate.poll(now), Some(1_700_000));
        assert!(!orders(&mut rate, now).iter().any(|o| matches!(o, Order::Restart(_))));
    }
}
