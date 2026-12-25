//! Vigila la cola que se forma en la red.
//!
//! La estimación de str0m tarda más de un segundo en notar una sobrecarga leve, y
//! mientras tanto la cola suma cientos de milisegundos de retraso. Aquí se mira
//! directamente el retardo: si se mantiene por encima del mínimo, se baja la tasa
//! por debajo de lo que la red está entregando hasta que la cola se vacíe.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_millis(600);
/// Un retardo alto solo es una cola si se mantiene durante varias respuestas
/// espaciadas. Tras un corte de Wi-Fi llegan todas juntas, y cuentan como una.
const MIN_ECHOES: usize = 3;
const MIN_SPACING: Duration = Duration::from_millis(20);
const MIN_SPAN: Duration = Duration::from_millis(100);
const MIN_LIMIT_US: u32 = 30_000;
/// Menos que esto se confunde con la variación normal del retardo.
const EMPTY_US: u32 = 8_000;
/// Tiempo para que un recorte se note antes de juzgarlo.
const SETTLE: Duration = Duration::from_millis(800);
/// Con más cola que esta es mejor callar un momento que seguir detrás de ella: lo
/// que está en camino se seguirá viendo mientras tanto.
const PAUSE_ABOVE_US: u32 = 150_000;
const MAX_PAUSE: Duration = Duration::from_secs(2);
/// La red se paró si quedan varios pings sin respuesta y el primero ya tardó esto de
/// más.
const SILENCE_US: u32 = 180_000;
const MIN_UNANSWERED: usize = 3;
const MAX_UNANSWERED: usize = 256;
/// Tras vaciar la cola se vuelve a un poco menos de la capacidad medida, se llega a
/// ella en este tiempo y solo después se tantea si hay más.
const PLATEAU: Duration = Duration::from_secs(5);
const STEP_BACK: f64 = 0.08;
/// Superada en esta proporción sin que haya cola, la capacidad medida ya no vale.
const OUTGROWN: f64 = 1.1;
/// Cuánto crece cada segundo entonces.
const SEARCH_GROWTH: f64 = 1.25;
const CAPACITY_MEMORY: Duration = Duration::from_secs(15);
/// Cuánto crece cada segundo si un sondeo encontró más capacidad.
const FAST_GROWTH: f64 = 2.0;
/// Un bache del Wi-Fi dura poco: conviene mirar pronto si ya pasó, y si no, cada vez
/// menos, porque cada sondeo añade algo de cola.
const FIRST_PROBE: Duration = Duration::from_millis(1_500);
const MAX_PROBE_INTERVAL: Duration = Duration::from_secs(15);
/// Si lo prometido resultó falso, no se vuelve a creer en este tiempo; cada vez, el
/// doble.
const FIRST_DISTRUST: Duration = Duration::from_secs(20);
const MAX_DISTRUST: Duration = Duration::from_secs(160);
/// Parte de los bytes de la red que son video y no cabeceras.
const PAYLOAD_SHARE: f64 = 0.93;
/// El retardo mínimo se olvida pasado este tiempo: la red puede haber cambiado.
const FLOOR_MEMORY: Duration = Duration::from_secs(10);
/// Cuánto puede subir ese mínimo solo porque vuelva a haber tráfico.
const TRAFFIC_WAIT_US: u32 = 10_000;

/// Respuesta a un ping, con lo que el otro lado llevaba recibido al contestar.
#[derive(Clone, Copy, Debug)]
pub(super) struct Echo {
    pub at: Instant,
    pub rtt_us: u32,
    pub remote_us: u64,
    pub received_bytes: u32,
}

#[derive(Clone, Copy, Debug)]
struct Cut {
    at: Instant,
    queue_us: u32,
    capacity_bps: f64,
    /// Se enviaba tan poco que lo entregado no mide la capacidad.
    idle: bool,
}

/// Menor retardo de los últimos segundos.
#[derive(Debug)]
struct Floor {
    since: Instant,
    current_us: u32,
    previous_us: u32,
}

impl Floor {
    fn lowest_us(&self) -> u32 {
        self.current_us.min(self.previous_us)
    }
}

fn limit_us(floor_us: u32) -> u32 {
    MIN_LIMIT_US.max(floor_us / 4)
}

#[derive(Debug, Default)]
pub(super) struct QueueGuard {
    echoes: VecDeque<Echo>,
    /// Pings enviados después del último que tuvo respuesta.
    unanswered: VecDeque<Instant>,
    floor: Option<Floor>,
    /// Lo más que puede valer el retardo mínimo al volver a medirlo.
    floor_limit_us: Option<u32>,
    cap_bps: Option<f64>,
    cut: Option<Cut>,
    /// Desde cuándo vuelve a subir, y la capacidad a la que apunta.
    rising: Option<(Instant, f64)>,
    grown_at: Option<Instant>,
    /// Tasa que encontró posible un sondeo, y última vez que se creció hacia ella.
    promised_bps: Option<f64>,
    trusted_at: Option<Instant>,
    distrust_until: Option<Instant>,
    distrust: Duration,
    paused_until: Option<Instant>,
    measured_bps: Option<f64>,
    /// Última capacidad medida; no se borra al volver a crecer.
    known_bps: Option<f64>,
    probe_at: Option<Instant>,
    probe_interval: Duration,
}

impl QueueGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Límite de la tasa de video mientras haga falta.
    pub fn cap_bps(&self) -> Option<u32> {
        self.cap_bps.map(|bps| bps.min(u32::MAX as f64) as u32)
    }

    /// Si conviene no enviar video por ahora: hay demasiada cola, o la red dejó de
    /// contestar y todo lo que se envíe llegará tarde.
    pub fn holds(&self, now: Instant) -> bool {
        let late = self.floor.as_ref().zip(self.unanswered.front()).is_some_and(|(floor, sent)| {
            let patience = Duration::from_micros((floor.lowest_us() + SILENCE_US) as u64);
            self.unanswered.len() >= MIN_UNANSWERED && now > *sent + patience
        });
        late || self.paused_until.is_some_and(|until| until > now)
    }

    /// Cola que se mantiene, y a partir de cuál hay que frenar.
    pub fn standing_queue_us(&self) -> Option<(u32, u32)> {
        let floor_us = self.floor.as_ref()?.lowest_us();
        Some((self.standing_us()?.saturating_sub(floor_us), limit_us(floor_us)))
    }

    pub fn paused_until(&self) -> Option<Instant> {
        self.paused_until
    }

    /// Se envió un ping.
    pub fn asked(&mut self, now: Instant) {
        // Solo importa el más antiguo: con muchos sin respuesta, otro no añade nada.
        if self.unanswered.len() < MAX_UNANSWERED {
            self.unanswered.push_back(now);
        }
    }

    /// El otro lado reaccionó a algo recién enviado: la red no está parada.
    pub fn delivering(&mut self) {
        self.unanswered.clear();
    }

    /// Vuelve a haber tráfico tras un rato casi sin él. Entonces ningún paquete esperaba a
    /// otro, y comparada con aquel retardo la espera normal parecería una cola.
    pub fn wake(&mut self) {
        self.floor_limit_us = self.floor.take().map(|floor| floor.lowest_us() + TRAFFIC_WAIT_US);
        self.echoes.clear();
    }

    /// La vía cambió: nada de lo medido vale.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Capacidad medida al vaciarse la última cola, una sola vez.
    pub fn take_measured(&mut self) -> Option<u32> {
        self.measured_bps.take().map(|bps| bps.min(u32::MAX as f64) as u32)
    }

    /// Un sondeo encontró sitio para esta tasa.
    pub fn promise(&mut self, bps: f64) {
        if self.distrust_until.is_none() && self.cap_bps.is_some_and(|cap| bps > cap) {
            self.promised_bps = Some(bps);
            self.probe_interval = FIRST_PROBE;
        }
    }

    /// Si conviene sondear ya: el límite es viejo y no hay cola que lo justifique.
    pub fn wants_probe(&mut self, now: Instant) -> bool {
        let limited = self.cap_bps.is_some() && self.cut.is_none();
        let calm = self.standing_queue_us().is_some_and(|(queue_us, limit_us)| queue_us < limit_us / 3);
        if !limited || !calm || self.probe_at.is_none_or(|at| now < at) {
            return false;
        }
        self.probe_interval = (self.probe_interval * 2).min(MAX_PROBE_INTERVAL);
        self.probe_at = Some(now + self.probe_interval);
        true
    }

    /// Lo que se entregue por debajo de `idle_below_bps` no mide la capacidad de la
    /// red, sino que hay poco que enviar. `believed_bps` es la tasa que str0m cree
    /// posible.
    pub fn observe(&mut self, echo: Echo, idle_below_bps: f64, believed_bps: f64) {
        let now = echo.at;
        let asked_at = now.checked_sub(Duration::from_micros(echo.rtt_us as u64)).unwrap_or(now);
        while self.unanswered.front().is_some_and(|sent| *sent <= asked_at) {
            self.unanswered.pop_front();
        }
        if self.echoes.back().is_some_and(|last| now < last.at + MIN_SPACING) {
            self.echoes.pop_back();
        }
        self.echoes.push_back(echo);
        while self.echoes.len() > MIN_ECHOES && self.echoes[0].at + WINDOW < now {
            self.echoes.pop_front();
        }
        let floor_us = self.lower_floor(echo);
        if echo.rtt_us - floor_us < MIN_LIMIT_US {
            // La cola ya se vació: no hace falta agotar la pausa.
            self.paused_until = None;
        }
        let Some(standing_us) = self.standing_us() else { return };
        let queue_us = standing_us.saturating_sub(floor_us);
        let limit_us = limit_us(floor_us);
        let settle = SETTLE + Duration::from_micros(floor_us as u64);
        match self.cut {
            None if queue_us > limit_us => self.reduce(queue_us, idle_below_bps, now),
            None => self.grow(believed_bps, now),
            Some(cut) if queue_us < limit_us / 3 => self.release(cut, now),
            // El recorte se quedó muy corto: no hay que esperar para verlo.
            Some(cut) if queue_us > PAUSE_ABOVE_US && queue_us / 2 > cut.queue_us => {
                self.reduce(queue_us, idle_below_bps, now)
            }
            Some(cut) if now < cut.at + settle => {}
            // Ceder no sirvió: el retardo no lo causa este tráfico.
            Some(cut) if queue_us as u64 * 10 > cut.queue_us as u64 * 7 => {
                self.floor = Some(Floor { since: now, current_us: standing_us, previous_us: standing_us });
                self.release(cut, now);
            }
            Some(_) => self.reduce(queue_us, idle_below_bps, now),
        }
    }

    fn lower_floor(&mut self, echo: Echo) -> u32 {
        let first_us = echo.rtt_us.min(self.floor_limit_us.unwrap_or(u32::MAX));
        let floor =
            self.floor.get_or_insert(Floor { since: echo.at, current_us: first_us, previous_us: first_us });
        if echo.at > floor.since + FLOOR_MEMORY {
            *floor = Floor { since: echo.at, current_us: echo.rtt_us, previous_us: floor.current_us };
        }
        floor.current_us = floor.current_us.min(echo.rtt_us);
        floor.lowest_us()
    }

    /// Retardo que se mantuvo en todas las respuestas recientes.
    fn standing_us(&self) -> Option<u32> {
        let last = self.echoes.back()?.at;
        let mut lowest = u32::MAX;
        for (i, echo) in self.echoes.iter().rev().enumerate() {
            lowest = lowest.min(echo.rtt_us);
            if i + 1 >= MIN_ECHOES && last.saturating_duration_since(echo.at) >= MIN_SPAN {
                return Some(lowest);
            }
        }
        None
    }

    /// Entre dos pings que encontraron cola la red no descansó: lo que entregó es su
    /// capacidad.
    fn delivered_bps(&self) -> Option<f64> {
        let empty_us = self.floor.as_ref()?.lowest_us() + EMPTY_US;
        let queued = self.echoes.iter().rev().take_while(|echo| echo.rtt_us > empty_us).count();
        let last = self.echoes.back()?;
        let first = self.echoes.get(self.echoes.len().checked_sub(queued.max(2))?)?;
        let elapsed_us = last.remote_us.checked_sub(first.remote_us).filter(|us| *us > 0)?;
        let bytes = last.received_bytes.wrapping_sub(first.received_bytes);
        Some(bytes as f64 * 8e6 / elapsed_us as f64)
    }

    fn reduce(&mut self, queue_us: u32, idle_below_bps: f64, now: Instant) {
        let Some(capacity_bps) = self.delivered_bps() else { return };
        let idle = capacity_bps < idle_below_bps;
        // Cuanto más larga la cola, más hay que ceder para vaciarla en un segundo.
        let yielded = (queue_us as f64 / 1e6).clamp(0.1, 0.5);
        self.cap_bps = Some(capacity_bps * PAYLOAD_SHARE * (1.0 - yielded));
        self.cut = Some(Cut { at: now, queue_us, capacity_bps, idle });
        self.rising = None;
        self.promised_bps = None;
        if self.trusted_at.take().is_some_and(|at| now < at + Duration::from_secs(1)) {
            self.distrust = (self.distrust * 2).clamp(FIRST_DISTRUST, MAX_DISTRUST);
            self.distrust_until = Some(now + self.distrust);
        }
        if queue_us > PAUSE_ABOVE_US && !idle {
            let excess = Duration::from_micros((queue_us - PAUSE_ABOVE_US / 3) as u64);
            self.paused_until = Some(now + excess.min(MAX_PAUSE));
        }
    }

    fn release(&mut self, cut: Cut, now: Instant) {
        self.cut = None;
        self.cap_bps = None;
        self.rising = (!cut.idle).then_some((now, cut.capacity_bps * PAYLOAD_SHARE));
        self.measured_bps = (!cut.idle).then_some(cut.capacity_bps);
        let known = self.known_bps.replace(cut.capacity_bps);
        if known.is_none_or(|known| cut.capacity_bps < known * 0.7) {
            self.probe_interval = FIRST_PROBE;
        }
        self.probe_at = Some(now + self.probe_interval);
        self.grow(0.0, now);
    }

    /// Capacidad medida hace poco, si la red sigue sin cola.
    pub fn known_capacity_bps(&self, now: Instant) -> Option<u32> {
        let (since, plateau_bps) = self.rising.filter(|_| self.cut.is_none())?;
        let fresh = now.saturating_duration_since(since) < CAPACITY_MEMORY;
        fresh.then(|| (plateau_bps / PAYLOAD_SHARE).min(u32::MAX as f64) as u32)
    }

    /// Sube como el control de congestión CUBIC: rápido lejos de la capacidad
    /// conocida, casi nada cerca de ella y, si la cola no reaparece, cada vez más.
    /// Hacia lo que encontró un sondeo no hace falta tantear.
    fn grow(&mut self, believed_bps: f64, now: Instant) {
        let Some((since, plateau_bps)) = self.rising else { return };
        let elapsed = now.saturating_duration_since(self.grown_at.replace(now).unwrap_or(now));
        self.distrust_until = self.distrust_until.filter(|until| *until > now);
        if let Some((cap, promised)) = self.cap_bps.zip(self.promised_bps) {
            let cap = (cap * FAST_GROWTH.powf(elapsed.as_secs_f64())).min(promised);
            self.cap_bps = Some(cap);
            self.promised_bps = Some(promised).filter(|promised| cap < *promised);
            self.rising = Some((now.checked_sub(PLATEAU).unwrap_or(now), cap));
            self.trusted_at = Some(now);
            return;
        }
        let limiting = self.cap_bps.is_none_or(|cap| believed_bps > cap);
        if let Some(cap) = self.cap_bps.filter(|cap| *cap > plateau_bps * OUTGROWN) {
            let cap = if limiting { cap * SEARCH_GROWTH.powf(elapsed.as_secs_f64()) } else { cap };
            self.cap_bps = (cap < u32::MAX as f64).then_some(cap);
            return;
        }
        let since = if limiting { since } else { since + elapsed };
        self.rising = Some((since, plateau_bps));
        let distance = now.saturating_duration_since(since).as_secs_f64() / PLATEAU.as_secs_f64() - 1.0;
        let cap = plateau_bps * (1.0 + STEP_BACK * distance.powi(3));
        self.cap_bps = (cap < u32::MAX as f64).then_some(cap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const STEP: Duration = Duration::from_millis(5);

    /// Una tubería con cola, y un emisor que obedece al vigilante pero cuya otra
    /// estimación de la red es ciega: siempre pide `wish`.
    struct Pipe {
        start: Instant,
        now: Instant,
        capacity: f64,
        base_us: u64,
        /// Tráfico ajeno que comparte la cola.
        foreign: f64,
        queue_bits: f64,
        sent_bytes: f64,
        echoes: VecDeque<Echo>,
        next_ping: Instant,
        guard: QueueGuard,
        wish: f64,
        idle: bool,
        measured: Option<u32>,
        /// Lo que dicen los sondeos de str0m, y cuántos se pidieron.
        promised: f64,
        probes: usize,
        history: Vec<(Duration, f64, f64)>,
    }

    impl Pipe {
        fn new(capacity: f64, base_ms: u64, wish: f64) -> Self {
            let now = Instant::now();
            Self {
                start: now,
                now,
                capacity,
                base_us: base_ms * 1_000,
                foreign: 0.0,
                queue_bits: 0.0,
                sent_bytes: 0.0,
                echoes: VecDeque::new(),
                next_ping: now,
                guard: QueueGuard::new(),
                wish,
                idle: false,
                measured: None,
                promised: 0.0,
                probes: 0,
                history: Vec::new(),
            }
        }

        fn queue_ms(&self) -> f64 {
            self.queue_bits / self.capacity * 1e3
        }

        fn run(&mut self, time: Duration) {
            let end = self.now + time;
            while self.now < end {
                self.now += STEP;
                let paused = self.guard.holds(self.now);
                let cap = self.guard.cap_bps().map_or(f64::MAX, |bps| bps as f64);
                // Cabeceras aparte, por la red pasa un 7 % más de lo que se codifica.
                let sending = if paused { 0.0 } else { self.wish.min(cap) * 1.07 };
                let dt = STEP.as_secs_f64();
                let arriving = sending + self.foreign;
                self.queue_bits += arriving * dt;
                let out = self.queue_bits.min(self.capacity * dt);
                self.queue_bits -= out;
                self.sent_bytes += sending * dt / 8.0;
                self.history.push((self.now - self.start, self.queue_ms(), sending));
                if self.next_ping <= self.now {
                    self.next_ping = self.now + Duration::from_millis(50);
                    self.guard.asked(self.now);
                    let queue_us = (self.queue_ms() * 1e3) as u64;
                    self.echoes.push_back(Echo {
                        at: self.now + Duration::from_micros(self.base_us + queue_us),
                        rtt_us: (self.base_us + queue_us) as u32,
                        remote_us: (self.now - self.start).as_micros() as u64 + self.base_us / 2 + queue_us,
                        // Cuando el ping llega, también llegó todo lo enviado antes.
                        received_bytes: self.sent_bytes as u64 as u32,
                    });
                }
                while self.echoes.front().is_some_and(|echo| echo.at <= self.now) {
                    let echo = self.echoes.pop_front().unwrap();
                    if self.promised > 0.0 {
                        self.guard.promise(self.promised);
                    }
                    let believed = self.promised.max(sending / 1.07 * 1.5 * 0.85);
                    self.guard.observe(echo, if self.idle { 5e6 } else { 0.0 }, believed);
                    self.probes += usize::from(self.guard.wants_probe(self.now));
                    self.measured = self.guard.take_measured().or(self.measured);
                }
            }
        }

        /// Cola máxima y aprovechamiento medio en los últimos `seconds`.
        fn last(&self, seconds: u64) -> (f64, f64) {
            let since = (self.now - self.start).saturating_sub(Duration::from_secs(seconds));
            let recent: Vec<_> = self.history.iter().filter(|(at, ..)| *at >= since).collect();
            let worst = recent.iter().map(|(_, queue, _)| *queue).fold(0.0, f64::max);
            let sent = recent.iter().map(|(.., bps)| *bps).sum::<f64>() / recent.len() as f64;
            (worst, sent / self.capacity)
        }
    }

    #[test]
    fn mantiene_corta_la_cola_sin_desperdiciar_la_red() {
        for (capacity, base_ms) in [(3e6, 40), (10e6, 60), (40e6, 5), (6e6, 150)] {
            // Sin sondeos, y con sondeos que prometen el triple de lo que hay.
            for (promised, limit) in [(0.0, 90.0), (capacity * 3.0, 200.0)] {
                let mut pipe = Pipe::new(capacity, base_ms, capacity * 3.0);
                pipe.promised = promised;
                pipe.run(Duration::from_secs(10));
                pipe.run(Duration::from_secs(30));
                let (worst, used) = pipe.last(30);
                let case = format!("{} Mbps, {base_ms} ms, sondeo {}", capacity / 1e6, promised / 1e6);
                println!("{case}: cola máxima {worst:.0} ms, uso {:.0} %", used * 100.0);
                assert!(worst < limit, "{case}: cola de {worst:.0} ms");
                assert!(used > 0.8, "{case}: uso del {:.0} %", used * 100.0);
            }
        }
    }

    /// Lo enviado antes de notar la caída tarda en salir lo que tarda. Lo que se
    /// puede exigir es notarla pronto, no añadir nada más y volver en cuanto vacíe.
    #[test]
    fn reacciona_rapido_a_una_caida_de_la_red() {
        let mut pipe = Pipe::new(25e6, 30, 20e6);
        pipe.run(Duration::from_secs(5));
        assert_eq!(pipe.guard.cap_bps(), None, "si no hay cola no estorba");
        pipe.capacity = 3e6;
        let dropped_at = pipe.history.len();
        pipe.run(Duration::from_secs(4));
        let after = &pipe.history[dropped_at..];
        let peak = after.iter().map(|(_, queue, _)| *queue).fold(0.0, f64::max);
        let empty = after.iter().skip(100).position(|(_, queue, _)| *queue < 50.0).unwrap() * 5 + 500;
        let resumed = after.iter().skip(100).position(|(.., bps)| *bps > 1e6).unwrap() * 5 + 500;
        println!(
            "de 25 a 3 Mbps: cola máxima {peak:.0} ms, vacía a los {empty} ms, retoma a los {resumed} ms"
        );
        assert!(peak < 1_700.0, "reacción lenta: {peak:.0} ms de cola");
        assert!((empty as f64) < peak + 500.0, "siguió enviando: {empty} ms");
        assert!(resumed.abs_diff(empty) < 300, "retoma a los {resumed} ms");
    }

    #[test]
    fn vuelve_a_subir_cuando_la_red_mejora() {
        let mut pipe = Pipe::new(3e6, 40, 20e6);
        pipe.run(Duration::from_secs(15));
        pipe.capacity = 30e6;
        pipe.run(Duration::from_secs(15));
        let (_, used) = pipe.last(1);
        println!("15 s después de pasar de 3 a 30 Mbps se envían {:.1} Mbps", used * 30.0);
        assert!(used * 30.0 > 15.0);
    }

    /// El límite solo se tantea cuando es él quien frena. Si crece mientras otra cosa
    /// frena antes, deja de proteger justo cuando haga falta.
    #[test]
    fn no_crece_mientras_no_es_quien_limita() {
        let mut pipe = Pipe::new(3e6, 40, 9e6);
        pipe.run(Duration::from_secs(8));
        pipe.wish = 1.5e6;
        pipe.run(Duration::from_secs(20));
        let cap = pipe.guard.cap_bps().expect("la capacidad sigue siendo la misma");
        assert!(cap < 3_300_000, "{cap}");
        pipe.wish = 9e6;
        pipe.run(Duration::from_secs(5));
        assert!(pipe.last(5).0 < 90.0, "cola de {:.0} ms", pipe.last(5).0);
    }

    /// Si además un sondeo confirma que cabe mucho más, no hay que tantear.
    #[test]
    fn sube_deprisa_si_un_sondeo_lo_respalda() {
        let mut pipe = Pipe::new(3e6, 40, 25e6);
        pipe.run(Duration::from_secs(15));
        let (worst, _) = pipe.last(10);
        pipe.capacity = 30e6;
        pipe.promised = 28e6;
        pipe.run(Duration::from_secs(4));
        let (_, used) = pipe.last(1);
        println!("con un sondeo a favor, 4 s después se envían {:.1} Mbps", used * 30.0);
        assert!(used * 30.0 > 20.0);
        assert!(worst < 90.0 && pipe.last(4).0 < 90.0, "{worst:.0} ms y {:.0} ms", pipe.last(4).0);
    }

    /// Un bache del Wi-Fi dura poco: hay que mirar pronto si ya pasó. Si no pasa,
    /// insistir cada vez menos, porque cada sondeo añade algo de cola.
    #[test]
    fn pide_sondeos_pronto_y_cada_vez_menos() {
        let mut pipe = Pipe::new(30e6, 20, 20e6);
        pipe.run(Duration::from_secs(5));
        assert_eq!(pipe.probes, 0, "sin límite puesto no hacen falta");
        pipe.capacity = 5e6;
        let settled = (0..200).any(|_| {
            pipe.run(Duration::from_millis(50));
            pipe.guard.cut.is_none() && pipe.guard.cap_bps().is_some()
        });
        assert!(settled, "diez segundos sin poner un límite");
        pipe.run(Duration::from_secs(2));
        assert_eq!(pipe.probes, 1);
        pipe.run(Duration::from_secs(60));
        assert!((2..=8).contains(&pipe.probes), "{} sondeos en un minuto", pipe.probes);
    }

    /// Al pasar de una antena a otra el retardo mínimo cambia. No es una cola, y
    /// frenar no la va a vaciar.
    #[test]
    fn un_retardo_que_no_baja_al_frenar_se_acepta() {
        let mut pipe = Pipe::new(50e6, 20, 10e6);
        pipe.run(Duration::from_secs(5));
        pipe.base_us = 90_000;
        pipe.run(Duration::from_secs(4));
        pipe.run(Duration::from_secs(10));
        let (_, used) = pipe.last(3);
        println!("con otro retardo mínimo se envían {:.1} Mbps", used * 50.0);
        assert!(used * 50.0 > 8.0, "se quedó frenado");
    }

    /// Una descarga ajena llena la cola: ceder más no la vacía.
    #[test]
    fn una_cola_ajena_no_lo_deja_en_nada() {
        let mut pipe = Pipe::new(20e6, 30, 10e6);
        pipe.run(Duration::from_secs(5));
        pipe.queue_bits = 20e6 * 0.15;
        pipe.foreign = 20e6 - 10e6 * 1.07;
        for _ in 0..200 {
            // Como TCP, ocupa todo lo que se le deje.
            pipe.run(Duration::from_millis(50));
            pipe.queue_bits = pipe.queue_bits.max(20e6 * 0.15);
        }
        let (_, used) = pipe.last(3);
        println!("junto a una descarga ajena se envían {:.1} Mbps", used * 20.0);
        assert!(used * 20.0 > 5.0, "{:.1} Mbps", used * 20.0);
    }

    #[test]
    fn un_corte_breve_de_wifi_no_es_una_cola() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut guard = QueueGuard::new();
        let echo = |sent_ms: u64, at_ms: u64| Echo {
            at: t + ms(at_ms),
            rtt_us: ((at_ms - sent_ms) * 1_000) as u32,
            remote_us: at_ms * 1_000,
            received_bytes: (at_ms * 2_000) as u32,
        };
        for i in 0..20 {
            guard.observe(echo(i * 100, i * 100 + 4), 0.0, 0.0);
        }
        // Medio segundo sin aire: todas las respuestas llegan juntas al final.
        for i in 20..25 {
            guard.observe(echo(i * 100, 2_504), 0.0, 0.0);
        }
        for i in 25..30 {
            guard.observe(echo(i * 100, i * 100 + 4), 0.0, 0.0);
        }
        assert_eq!(guard.cap_bps(), None);
        assert!(!guard.holds(t + ms(2_910)));
    }

    /// Si nadie contesta, todo lo que se envíe llegará tarde.
    #[test]
    fn calla_mientras_la_red_no_contesta() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut guard = QueueGuard::new();
        guard.asked(t);
        assert!(!guard.holds(t + ms(5_000)), "sin ninguna medida no hay con qué comparar");
        let echo = Echo { at: t + ms(20), rtt_us: 20_000, remote_us: 0, received_bytes: 0 };
        guard.observe(echo, 0.0, 0.0);
        // En reposo hay un ping cada medio segundo: que se pierda uno no es un corte.
        guard.asked(t + ms(100));
        guard.asked(t + ms(150));
        assert!(!guard.holds(t + ms(2_000)));
        guard.asked(t + ms(200));
        assert!(!guard.holds(t + ms(299)));
        assert!(guard.holds(t + ms(301)));
        // Si pide reenvíos es que le llega algo.
        guard.delivering();
        assert!(!guard.holds(t + ms(302)));
        (300..303).for_each(|i| guard.asked(t + ms(i)));
        assert!(guard.holds(t + ms(520)));
        // El primer ping se perdió, pero la respuesta al segundo basta.
        guard.observe(Echo { at: t + ms(600), rtt_us: 299_000, remote_us: 1, ..echo }, 0.0, 0.0);
        assert!(!guard.holds(t + ms(600)));
    }

    /// Al volver a moverse la imagen, los primeros instantes mezclan reposo y
    /// tráfico: la capacidad se mide solo mientras hubo cola.
    #[test]
    fn mide_bien_la_capacidad_nada_mas_salir_del_reposo() {
        let mut pipe = Pipe::new(25e6, 30, 0.1e6);
        pipe.idle = true;
        pipe.run(Duration::from_secs(5));
        pipe.wish = 30e6;
        pipe.run(Duration::from_secs(2));
        let measured = pipe.measured.expect("hubo cola y se vació") as f64;
        assert!((23e6..=27e6).contains(&measured), "midió {measured:.0} de 25 Mbps");
        assert!(pipe.guard.cap_bps().is_some());
    }

    /// Con el escritorio quieto lo entregado no dice nada de la capacidad.
    #[test]
    fn en_reposo_no_deja_un_limite_puesto() {
        let mut pipe = Pipe::new(50e6, 20, 0.2e6);
        pipe.idle = true;
        pipe.run(Duration::from_secs(5));
        pipe.base_us = 70_000;
        pipe.run(Duration::from_millis(1_500));
        pipe.base_us = 20_000;
        pipe.run(Duration::from_secs(1));
        assert_eq!((pipe.guard.cap_bps(), pipe.measured), (None, None));
        assert!(!pipe.guard.holds(pipe.now));
    }
}
