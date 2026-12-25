//! Tocar lo que llega: decodifica Opus, absorbe las variaciones de la red y lo entrega al
//! ritmo que pide el altavoz.
//!
//! El margen es el menor que evita cortes, entre 20 y 60 ms. Los relojes de los dos
//! equipos nunca van igual: la diferencia se corrige leyendo un poco más rápido o más
//! despacio, sin saltos que se oigan.

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use mirror_core::clock::mono_us;
use mirror_proto::ipc::AudioPacket;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use crate::{CHANNELS, RATE};

const MIN_TARGET_MS: f64 = 20.0;
const MAX_TARGET_MS: f64 = 60.0;
/// Lo que se añade al mayor retraso visto.
const MARGIN_MS: f64 = 10.0;
/// Lo que se olvida de un retraso por cada segundo que no se repite.
const FORGET_MS_PER_S: f64 = 1.0;
/// Fuera de esta franja se corrige la velocidad.
const TOO_MUCH_MS: f64 = 12.0;
const TOO_LITTLE_MS: f64 = 8.0;
/// Medio semitono es un 3 %; esto no se percibe.
const NUDGE: f64 = 0.004;
/// Con tanto de más, tras un atasco, corregir despacio tardaría demasiado.
const JUMP_MS: f64 = 80.0;
/// El nivel sube y baja con cada paquete: se mira su promedio.
const SMOOTHING_S: f64 = 1.0;
/// Tramas inventadas seguidas; más allá, Opus solo produce zumbido.
const MAX_CONCEALED: u32 = 5;
/// La trama más larga que admite Opus: 120 ms.
const MAX_FRAME: usize = RATE * 120 / 1000;
const FADE: usize = RATE * 5 / 1000;
/// Un salto así en la numeración no es una pérdida: es otra sesión.
const NEW_STREAM: i64 = 500;
/// Un número ya pasado, pero capturado tanto después, tampoco llega tarde: la cuenta empezó de nuevo.
const LATER_US: i32 = 100_000;
/// Lo que se guarda si el altavoz no arranca.
const MAX_WAITING: usize = 100;

struct Received {
    packet: AudioPacket,
    arrival_us: u64,
}

/// Lo llena el hilo de red y lo vacía el del altavoz, sin que uno espere al otro.
#[derive(Default)]
pub struct Inbox(Mutex<Vec<Received>>);

impl Inbox {
    fn push(&self, packet: AudioPacket, arrival_us: u64) {
        let mut waiting = self.0.lock();
        if waiting.len() == MAX_WAITING {
            waiting.remove(0);
        }
        waiting.push(Received { packet, arrival_us });
    }

    fn take(&self) -> Vec<Received> {
        std::mem::take(&mut self.0.lock())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    /// Sin nada que tocar, o juntando el margen inicial.
    Waiting,
    Playing,
}

/// Convierte los paquetes que van llegando en un sonido continuo.
pub struct Playout {
    inbox: Arc<Inbox>,
    decoder: opus::Decoder,
    scratch: Vec<f32>,
    packets: BTreeMap<i64, Received>,
    /// Número del siguiente paquete que toca.
    next: Option<i64>,
    /// Cuándo se capturó el último que se tocó o, al empezar, el primero que toca.
    played_us: u64,
    /// Muestras por canal de la última trama.
    frame: usize,
    concealed: u32,
    state: State,
    tape: Tape,
    fade_in: bool,
    lateness: Lateness,
    /// Promedio de lo guardado.
    level_ms: f64,
    /// Lo que pide el altavoz cada vez.
    request_ms: f64,
    /// Veces que hubo que inventar sonido porque no quedaba nada guardado.
    stalls: u32,
}

impl Playout {
    pub fn new(inbox: Arc<Inbox>) -> anyhow::Result<Self> {
        Ok(Self {
            inbox,
            decoder: opus::Decoder::new(RATE as u32, opus::Channels::Stereo)?,
            scratch: vec![0.0; MAX_FRAME * CHANNELS],
            packets: BTreeMap::new(),
            next: None,
            played_us: 0,
            frame: RATE / 100,
            concealed: 0,
            state: State::Waiting,
            tape: Tape::default(),
            fade_in: true,
            lateness: Lateness::default(),
            level_ms: 0.0,
            request_ms: 0.0,
            stalls: 0,
        })
    }

    /// Rellena `out`, con los canales intercalados. Lo llama el altavoz.
    pub fn fill(&mut self, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        self.request_ms = ms(frames);
        self.receive();
        if self.state == State::Waiting && self.buffered_ms() >= self.target_ms() {
            self.state = State::Playing;
            self.fade_in = true;
            self.level_ms = self.buffered_ms();
        }
        while self.state == State::Playing && self.tape.len() < frames + frames / 100 + 4 {
            self.decode_next();
        }
        let ready = if self.state == State::Playing { frames } else { self.tape.len().min(frames) };
        let (sound, silence) = out.split_at_mut(ready * CHANNELS);
        self.tape.read(sound);
        // Un paquete dañado puede decodificarse como un estruendo.
        for sample in sound {
            *sample = if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 };
        }
        silence.fill(0.0);
        if self.state == State::Playing {
            self.steer(frames);
        } else {
            self.tape.clear();
        }
    }

    fn receive(&mut self) {
        for received in self.inbox.take() {
            let seq = received.packet.seq;
            // Los números se extienden para olvidarse del desborde.
            let mut id =
                self.next.map_or(seq as i64, |next| next + seq.wrapping_sub(next as u32) as i32 as i64);
            // Solo valen los 32 bits bajos: es lo que viaja por la red.
            let later = (received.packet.capture_us as u32).wrapping_sub(self.played_us as u32) as i32;
            let restarted = |next: i64| (id - next).abs() > NEW_STREAM || id < next && later > LATER_US;
            if self.next.is_some_and(restarted) {
                self.packets.clear();
                self.next = None;
                self.lateness = Lateness::default();
                id = seq as i64;
            }
            self.lateness.observe(received.arrival_us, received.packet.capture_us);
            // El que llega después de su turno ya se sustituyó.
            if self.next.is_none_or(|next| id >= next) {
                self.packets.insert(id, received);
            }
        }
        if let (None, Some((id, first))) = (self.next, self.packets.first_key_value()) {
            (self.next, self.played_us) = (Some(*id), first.packet.capture_us);
        }
    }

    fn target_ms(&self) -> f64 {
        let margin = MARGIN_MS.max(self.request_ms + 5.0);
        (self.lateness.peak_ms + margin).clamp(MIN_TARGET_MS, MAX_TARGET_MS)
    }

    /// Sonido guardado, incluido lo que falte entre dos paquetes: se inventará.
    fn buffered_ms(&self) -> f64 {
        let last = self.packets.keys().next_back();
        let packets = match (self.next, last) {
            (Some(next), Some(last)) => (last - next + 1).max(0) as usize,
            _ => 0,
        };
        ms(self.tape.len() + packets * self.frame)
    }

    fn decode_next(&mut self) {
        let Some(next) = self.next else {
            self.state = State::Waiting;
            return;
        };
        if let Some(received) = self.packets.remove(&next) {
            self.next = Some(next + 1);
            self.played_us = received.packet.capture_us;
            if self.decode(&received.packet.data) {
                self.concealed = 0;
                return;
            }
        } else if let Some(first) = self.packets.keys().next().copied() {
            // Se perdió: los que siguen ya están aquí.
            if self.concealed >= MAX_CONCEALED {
                // El hueco es largo y su principio ya se rellenó.
                self.next = Some(first);
                return;
            }
            self.next = Some(next + 1);
        } else if self.concealed >= MAX_CONCEALED {
            // Terminó el sonido o se cortó la red. Se sigue por donde iba cuando vuelva.
            self.state = State::Waiting;
            return;
        } else {
            self.stalls += 1;
        }
        self.conceal();
    }

    fn decode(&mut self, data: &[u8]) -> bool {
        match self.decoder.decode_float(data, &mut self.scratch, false) {
            Ok(frames) if frames > 0 && !data.is_empty() => {
                self.frame = frames;
                let samples = &mut self.scratch[..frames * CHANNELS];
                if std::mem::take(&mut self.fade_in) {
                    fade(samples, |i| i);
                }
                self.tape.push(samples);
                true
            }
            _ => false,
        }
    }

    /// Opus continúa el sonido anterior, cada vez más bajo.
    fn conceal(&mut self) {
        self.concealed += 1;
        let samples = &mut self.scratch[..self.frame * CHANNELS];
        let continued = self.decoder.decode_float(&[], samples, false).is_ok();
        if !continued || self.concealed > MAX_CONCEALED {
            samples.fill(0.0);
        } else if self.concealed == MAX_CONCEALED {
            let frames = self.frame;
            fade(samples, |i| frames - 1 - i);
            self.fade_in = true;
        }
        self.tape.push(samples);
    }

    /// Acerca el margen al que conviene.
    fn steer(&mut self, frames: usize) {
        let elapsed_s = frames as f64 / RATE as f64;
        self.lateness.forget(elapsed_s);
        let level = self.buffered_ms();
        self.level_ms += (level - self.level_ms) * (elapsed_s / SMOOTHING_S).min(1.0);
        let target = self.target_ms();
        if level.min(self.level_ms) > target + JUMP_MS {
            self.jump(level - target);
            self.level_ms = self.buffered_ms();
            return;
        }
        let excess = self.level_ms - target;
        self.tape.wanted = match self.tape.wanted {
            _ if excess > TOO_MUCH_MS => 1.0 + NUDGE,
            _ if excess < -TOO_LITTLE_MS => 1.0 - NUDGE,
            // Una corrección empezada llega hasta el centro.
            speed if (speed - 1.0) * excess > 0.0 => speed,
            _ => 1.0,
        };
    }

    /// Descarta sonido atrasado, uniendo los dos extremos sin chasquido.
    fn jump(&mut self, excess_ms: f64) {
        let skip = (excess_ms * RATE as f64 / 1000.0) as usize;
        while self.tape.len() < skip + FADE && !self.packets.is_empty() {
            self.decode_next();
        }
        self.tape.skip(skip.min(self.tape.len().saturating_sub(FADE)));
    }
}

fn ms(frames: usize) -> f64 {
    frames as f64 * 1000.0 / RATE as f64
}

/// Aplica una rampa: `step(i)` va de 0 (silencio) a [`FADE`] (sin cambio).
fn fade(samples: &mut [f32], step: impl Fn(usize) -> usize) {
    for (i, frame) in samples.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
        let gain = step(i).min(FADE) as f32 / FADE as f32;
        frame.iter_mut().for_each(|sample| *sample *= gain);
    }
}

/// Cuánto se retrasan los paquetes respecto al más rápido de los últimos segundos.
#[derive(Default)]
struct Lateness {
    /// Menor retraso del periodo en curso y del anterior, cada uno con su inicio.
    windows: Option<[(u64, i64); 2]>,
    peak_ms: f64,
}

impl Lateness {
    const WINDOW_US: u64 = 5_000_000;
    /// Nada llega tan tarde: es que la hora del otro equipo se acaba de corregir.
    const ABSURD_US: i64 = 5_000_000;

    fn observe(&mut self, arrival_us: u64, capture_us: u64) {
        // Son relojes distintos: solo significa algo la diferencia entre paquetes.
        let delay = arrival_us.wrapping_sub(capture_us) as i64;
        let fresh = [(arrival_us, delay); 2];
        let windows = self.windows.get_or_insert(fresh);
        let [current, previous] = windows;
        let age = arrival_us.saturating_sub(current.0);
        let best = current.1.min(previous.1);
        // Tras una pausa larga, los relojes ya se separaron.
        if age > 2 * Self::WINDOW_US || delay.saturating_sub(best) > Self::ABSURD_US {
            *windows = fresh;
            return;
        }
        if age > Self::WINDOW_US {
            (*previous, *current) = (*current, fresh[0]);
        }
        current.1 = current.1.min(delay);
        let late_us = delay.saturating_sub(current.1.min(previous.1));
        self.peak_ms = self.peak_ms.max(late_us as f64 / 1000.0).min(MAX_TARGET_MS);
    }

    fn forget(&mut self, seconds: f64) {
        self.peak_ms = (self.peak_ms - FORGET_MS_PER_S * seconds).max(0.0);
    }
}

/// Sonido decodificado que se puede leer a una velocidad algo distinta de la suya.
struct Tape {
    samples: Vec<f32>,
    /// Trama por la que va, y la fracción ya pasada de ella.
    at: usize,
    fraction: f64,
    speed: f64,
    /// Velocidad que se quiere. Solo cambia justo sobre una muestra: así, sin nada que
    /// corregir, el sonido pasa intacto.
    wanted: f64,
}

impl Default for Tape {
    fn default() -> Self {
        Self { samples: Vec::new(), at: 0, fraction: 0.0, speed: 1.0, wanted: 1.0 }
    }
}

impl Tape {
    fn len(&self) -> usize {
        (self.samples.len() / CHANNELS).saturating_sub(self.at)
    }

    fn push(&mut self, samples: &[f32]) {
        self.samples.extend_from_slice(samples);
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    /// Requiere [`Self::len`] algo mayor que lo que se lee.
    fn read(&mut self, out: &mut [f32]) {
        for frame in out.as_chunks_mut::<CHANNELS>().0 {
            if self.fraction == 0.0 {
                self.speed = self.wanted;
            }
            for (channel, sample) in frame.iter_mut().enumerate() {
                *sample = self.sample(channel);
            }
            self.fraction += self.speed;
            let whole = self.fraction as usize;
            self.fraction -= whole as f64;
            self.at += whole;
            if whole != 1 && self.speed != self.wanted {
                // Acaba de pasar por encima de una muestra: se queda en ella.
                self.at += usize::from(whole == 0);
                self.fraction = 0.0;
            }
        }
        // Queda una trama de lo ya leído, que hace falta para interpolar.
        let done = self.at.saturating_sub(1).min(self.samples.len() / CHANNELS);
        self.samples.drain(..done * CHANNELS);
        self.at -= done;
    }

    /// Interpolación cúbica (Hermite) entre las cuatro tramas más cercanas. Sin fracción
    /// devuelve la muestra exacta.
    fn sample(&self, channel: usize) -> f32 {
        let get = |frame: usize| self.samples.get(frame * CHANNELS + channel).copied();
        let current = get(self.at).unwrap_or(0.0);
        if self.fraction == 0.0 {
            return current;
        }
        let before = self.at.checked_sub(1).and_then(get).unwrap_or(current);
        let after = get(self.at + 1).unwrap_or(current);
        let beyond = get(self.at + 2).unwrap_or(after);
        let t = self.fraction as f32;
        let (slope_in, slope_out) = ((after - before) / 2.0, (beyond - current) / 2.0);
        let (t2, t3) = (t * t, t * t * t);
        current * (2.0 * t3 - 3.0 * t2 + 1.0)
            + slope_in * (t3 - 2.0 * t2 + t)
            + after * (3.0 * t2 - 2.0 * t3)
            + slope_out * (t3 - t2)
    }

    /// Adelanta `frames`, fundiendo lo que sonaba con lo que sigue. Requiere que después
    /// quede al menos una rampa.
    fn skip(&mut self, frames: usize) {
        for i in 0..FADE * CHANNELS {
            let (from, to) = (self.at * CHANNELS + i, (self.at + frames) * CHANNELS + i);
            let gain = (i / CHANNELS) as f32 / FADE as f32;
            if to < self.samples.len() {
                self.samples[to] = self.samples[from] * (1.0 - gain) + self.samples[to] * gain;
            }
        }
        self.at += frames;
    }
}

/// El altavoz: AAudio en el celular y WASAPI en el PC.
pub trait Speaker {
    /// Empieza a pedir sonido a `playout` desde un hilo propio, hasta [`Self::stop`]. Si se
    /// desconecta, manda [`Notice::Disconnected`].
    fn start(&mut self, playout: Arc<Mutex<Playout>>) -> anyhow::Result<()>;
    /// Al volver ya no usa `playout`.
    fn stop(&mut self);
    /// Se llama cada poco mientras suena, para ajustar el búfer del dispositivo.
    fn tune(&mut self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Llegó sonido estando parado.
    Sound,
    /// Se quitaron los auriculares o cambió la salida.
    Disconnected,
    Close,
}

/// Sin sonido durante este tiempo, el altavoz se apaga para no gastar batería.
const IDLE: Duration = Duration::from_secs(3);
const TUNE: Duration = Duration::from_millis(500);
/// Si el altavoz no abre, cada cuánto se vuelve a probar mientras siga llegando sonido.
const RETRY: Duration = Duration::from_secs(1);

/// Donde la red deja el sonido.
#[derive(Clone)]
pub struct AudioSink {
    inbox: Arc<Inbox>,
    notices: Sender<Notice>,
    /// Cuándo llegó lo último y si el altavoz está en marcha.
    activity: Arc<Mutex<Activity>>,
}

struct Activity {
    last: Option<Instant>,
    awake: bool,
    enabled: bool,
}

impl AudioSink {
    /// `notices` es el otro extremo de lo que atiende [`run`].
    pub fn new(notices: Sender<Notice>) -> Self {
        let activity = Activity { last: None, awake: false, enabled: true };
        Self { inbox: Arc::default(), notices, activity: Arc::new(Mutex::new(activity)) }
    }

    /// Vuelve enseguida: se llama desde el hilo de red.
    pub fn push(&self, packet: AudioPacket) {
        let mut activity = self.activity.lock();
        if !activity.enabled {
            return;
        }
        activity.last = Some(Instant::now());
        self.inbox.push(packet, mono_us());
        if !std::mem::replace(&mut activity.awake, true) {
            let _ = self.notices.send(Notice::Sound);
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut activity = self.activity.lock();
        activity.enabled = enabled;
        if !enabled {
            // Se apaga en cuanto quien atiende lo mire.
            activity.last = None;
        }
    }

    /// Termina [`run`], sin esperar a que suene lo que quede.
    pub fn close(&self) {
        let _ = self.notices.send(Notice::Close);
    }
}

/// Enciende el altavoz cuando llega sonido y lo apaga cuando deja de llegar, hasta
/// [`AudioSink::close`].
pub fn run(sink: AudioSink, notices: Receiver<Notice>, mut speaker: impl Speaker) {
    loop {
        match notices.recv() {
            Ok(Notice::Sound) => {
                let ended = play(&sink.inbox, &sink.activity, &notices, &mut speaker);
                speaker.stop();
                if ended {
                    return;
                }
            }
            // Un aviso atrasado de un altavoz que ya se apagó.
            Ok(Notice::Disconnected) => {}
            Ok(Notice::Close) | Err(_) => return,
        }
    }
}

/// Toca hasta que no llegue nada más. Devuelve si hay que terminar del todo.
fn play(
    inbox: &Arc<Inbox>,
    activity: &Mutex<Activity>,
    notices: &Receiver<Notice>,
    speaker: &mut impl Speaker,
) -> bool {
    let mut playing = false;
    let mut last_error = String::new();
    loop {
        if !playing {
            let started = Playout::new(inbox.clone()).and_then(|p| speaker.start(Arc::new(Mutex::new(p))));
            playing = started.is_ok();
            if let Err(error) = started {
                let error = format!("{error:#}");
                // Una vez por motivo, no en cada reintento.
                if error != last_error {
                    log::warn!("no se puede reproducir el sonido, se reintentará: {error}");
                    last_error = error;
                }
            }
        }
        match notices.recv_timeout(if playing { TUNE } else { RETRY }) {
            Ok(Notice::Disconnected) => {
                speaker.stop();
                playing = false;
            }
            Ok(Notice::Sound) => {}
            Ok(Notice::Close) | Err(RecvTimeoutError::Disconnected) => return true,
            Err(RecvTimeoutError::Timeout) if playing => speaker.tune(),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let mut activity = activity.lock();
        if activity.last.is_none_or(|at| at.elapsed() > IDLE) {
            // Con el candado tomado: el próximo paquete volverá a avisar.
            activity.awake = false;
            inbox.take();
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = RATE / 100;

    struct Random(u64);

    impl Random {
        /// Entre 0 y 1.
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as f64 / (1u64 << 31) as f64
        }
    }

    /// Un PC que suena, una red y un altavoz, con el tiempo simulado.
    struct Sim {
        encoder: opus::Encoder,
        inbox: Arc<Inbox>,
        playout: Playout,
        now_us: f64,
        next_capture_us: f64,
        seq: u32,
        phase: f64,
        /// Lo que va por la red, por hora de llegada.
        wire: Vec<(f64, AudioPacket)>,
        sent: Vec<Vec<u8>>,
        out: Vec<f32>,
        /// Cuánto se adelanta el reloj del altavoz.
        drift: f64,
        block: usize,
        /// Retraso del paquete, o `None` si se pierde.
        network: Box<dyn FnMut(f64, u32) -> Option<f64>>,
        talking: bool,
    }

    /// Los relojes de los dos equipos no tienen nada que ver.
    const OTHER_CLOCK_US: f64 = 7e11;

    impl Sim {
        fn new(network: impl FnMut(f64, u32) -> Option<f64> + 'static) -> Self {
            let (stereo, low_delay) = (opus::Channels::Stereo, opus::Application::LowDelay);
            let mut encoder = opus::Encoder::new(RATE as u32, stereo, low_delay).unwrap();
            encoder.set_bitrate(opus::Bitrate::Bits(128_000)).unwrap();
            encoder.set_vbr(false).unwrap();
            encoder.set_packet_loss_perc(5).unwrap();
            let inbox = Arc::new(Inbox::default());
            Self {
                encoder,
                playout: Playout::new(inbox.clone()).unwrap(),
                inbox,
                now_us: 1e6,
                next_capture_us: 1e6,
                seq: 0,
                phase: 0.0,
                wire: Vec::new(),
                sent: Vec::new(),
                out: Vec::new(),
                drift: 0.0,
                block: 192,
                network: Box::new(network),
                talking: true,
            }
        }

        fn send(&mut self) {
            let step = std::f64::consts::TAU * 440.0 / RATE as f64;
            let samples: Vec<f32> = (0..FRAME)
                .flat_map(|i| [(self.phase + step * i as f64).sin() as f32 * 0.5; CHANNELS])
                .collect();
            self.phase += step * FRAME as f64;
            let data = self.encoder.encode_vec_float(&samples, 512).unwrap();
            self.sent.push(data.clone());
            let capture_us = (self.next_capture_us + OTHER_CLOCK_US) as u64;
            let packet = AudioPacket { seq: self.seq, capture_us, data };
            if let Some(delay_ms) = (self.network)(self.next_capture_us, self.seq) {
                self.wire.push((self.next_capture_us + delay_ms * 1e3, packet));
            }
            self.seq = self.seq.wrapping_add(1);
        }

        fn run(&mut self, seconds: f64) {
            let end = self.now_us + seconds * 1e6;
            while self.now_us < end {
                while self.next_capture_us <= self.now_us {
                    if self.talking {
                        self.send();
                    }
                    self.next_capture_us += 10_000.0;
                }
                let now = self.now_us;
                let mut arrived: Vec<_> = self.wire.extract_if(.., |(at, _)| *at <= now).collect();
                arrived.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (at, packet) in arrived {
                    self.inbox.push(packet, at as u64);
                }
                let mut block = vec![9.0; self.block * CHANNELS];
                self.playout.fill(&mut block);
                self.out.extend(block);
                self.now_us += self.block as f64 / RATE as f64 * 1e6 / (1.0 + self.drift);
            }
        }

        fn left(&self, from: usize) -> Vec<f32> {
            self.out[from * CHANNELS..].iter().step_by(CHANNELS).copied().collect()
        }

        /// Fracción de ventanas de 5 ms en las que el tono casi desaparece.
        fn gaps(&self, from: usize) -> f64 {
            let left = self.left(from);
            let windows = left.as_chunks::<FADE>().0;
            let quiet = windows.iter().filter(|w| rms(w.as_slice()) < 0.35 * 0.4).count();
            quiet as f64 / windows.len() as f64
        }

        /// Mayor desviación de la curva suave que tendría que ser el tono.
        fn roughness(&self, from: usize) -> f32 {
            let bend = |w: &[f32]| (w[0] - 2.0 * w[1] + w[2]).abs();
            self.left(from).windows(3).map(bend).fold(0.0, f32::max)
        }
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    fn seconds(value: f64) -> usize {
        (value * RATE as f64) as usize
    }

    #[test]
    fn sin_nada_que_corregir_el_sonido_pasa_intacto() {
        let mut sim = Sim::new(|_, _| Some(3.0));
        sim.run(5.0);
        let mut decoder = opus::Decoder::new(RATE as u32, opus::Channels::Stereo).unwrap();
        let mut expected = Vec::new();
        for data in &sim.sent {
            let mut frame = vec![0.0; FRAME * CHANNELS];
            decoder.decode_float(data, &mut frame, false).unwrap();
            expected.extend(frame);
        }
        // Los primeros 100 ms pueden ir con rampa.
        let probe = &expected[seconds(0.1) * CHANNELS..seconds(4.0) * CHANNELS];
        let lag = (0..seconds(0.1) * CHANNELS)
            .step_by(CHANNELS)
            .find(|lag| sim.out[seconds(0.1) * CHANNELS + lag..].starts_with(probe))
            .expect("lo que suena no es lo que se envió");
        let delay_ms = ms(lag / CHANNELS);
        println!("retraso total: {delay_ms:.1} ms");
        // 3 de red, 20 de margen y lo que tarda en completarse una trama.
        assert!(delay_ms <= 35.0, "{delay_ms} ms");
    }

    #[test]
    fn absorbe_las_variaciones_de_la_red() {
        for (jitter_ms, max_ms) in [(5.0, 35.0), (30.0, 65.0)] {
            let mut random = Random(7);
            let mut sim = Sim::new(move |_, _| Some(20.0 + random.next() * jitter_ms));
            sim.run(10.0);
            let (from, stalls) = (seconds(10.0), sim.playout.stalls);
            sim.run(50.0);
            assert_eq!(sim.playout.stalls, stalls, "conocida la variación, el margen la cubre");
            println!(
                "variación {jitter_ms} ms: margen {:.0} ms, huecos {:.4}, aspereza {:.4}",
                sim.playout.level_ms,
                sim.gaps(from),
                sim.roughness(from)
            );
            assert_eq!(sim.gaps(from), 0.0);
            assert!(sim.roughness(from) < 0.004, "chasquidos: {}", sim.roughness(from));
            assert!(sim.playout.level_ms < max_ms, "{} ms", sim.playout.level_ms);
        }
    }

    #[test]
    fn las_perdidas_no_dejan_huecos() {
        let mut random = Random(3);
        let mut sim = Sim::new(move |_, _| (random.next() > 0.05).then(|| 20.0 + random.next() * 5.0));
        sim.run(60.0);
        println!("huecos {:.5}, aspereza {:.4}", sim.gaps(seconds(1.0)), sim.roughness(seconds(1.0)));
        assert!(sim.gaps(seconds(1.0)) < 0.002, "{}", sim.gaps(seconds(1.0)));
        assert!(sim.playout.level_ms < 40.0, "{} ms", sim.playout.level_ms);
    }

    /// Con 500 millonésimas de diferencia, en dos minutos sobrarían o faltarían 60 ms.
    #[test]
    fn relojes_distintos_no_vacian_ni_llenan_el_margen() {
        for drift in [500e-6, -500e-6] {
            let mut sim = Sim::new(|_, _| Some(10.0));
            sim.drift = drift;
            let (mut low, mut high, mut sum) = (f64::MAX, 0.0f64, 0.0);
            sim.run(5.0);
            for _ in 0..1_150 {
                sim.run(0.1);
                low = low.min(sim.playout.level_ms);
                high = high.max(sim.playout.level_ms);
                sum += sim.playout.level_ms;
            }
            let mean = sum / 1_150.0;
            println!(
                "deriva {drift}: margen de {low:.1} a {high:.1} ms ({mean:.1} de media), aspereza {:.4}",
                sim.roughness(seconds(1.0))
            );
            assert!(low > 8.0 && high < 36.0, "de {low} a {high} ms");
            // Cada corrección vuelve al centro en vez de quedarse en el borde.
            assert!((mean - MIN_TARGET_MS).abs() < 7.5, "{mean} ms de media");
            assert_eq!(sim.gaps(seconds(1.0)), 0.0);
            assert!(sim.roughness(seconds(1.0)) < 0.004, "{}", sim.roughness(seconds(1.0)));
        }
    }

    #[test]
    fn tras_un_atasco_recupera_el_ritmo_sin_quedarse_atrasado() {
        // Entre los segundos 5 y 5,4 no llega nada; después, todo de golpe.
        let mut sim = Sim::new(|at, _| {
            let into = at - 6e6;
            Some(if (0.0..400e3).contains(&into) { 10.0 + (400e3 - into) / 1e3 } else { 10.0 })
        });
        sim.run(8.0);
        assert!(sim.playout.level_ms < MAX_TARGET_MS + JUMP_MS, "{} ms", sim.playout.level_ms);
        assert!(sim.roughness(seconds(1.0)) < 0.02, "{}", sim.roughness(seconds(1.0)));
        sim.run(60.0);
        println!("un minuto después: {:.0} ms", sim.playout.level_ms);
        assert!(sim.playout.level_ms < 40.0, "{} ms", sim.playout.level_ms);
        assert_eq!(sim.gaps(seconds(8.0)), 0.0);
    }

    #[test]
    fn cuando_el_pc_calla_hay_silencio_y_despues_sigue() {
        let mut sim = Sim::new(|_, _| Some(10.0));
        sim.run(2.0);
        sim.talking = false;
        sim.run(20.0);
        let start = sim.out.len() / CHANNELS;
        assert!(sim.left(seconds(2.5)).iter().all(|s| *s == 0.0));
        assert!(sim.roughness(seconds(0.5)) < 0.01, "al callar: {}", sim.roughness(seconds(0.5)));
        sim.talking = true;
        sim.run(2.0);
        let heard = sim.left(start).iter().position(|s| *s != 0.0).expect("no volvió a sonar");
        assert!(ms(heard) < 60.0, "tardó {} ms", ms(heard));
        assert_eq!(sim.gaps(start + seconds(0.1)), 0.0);
        assert!(sim.playout.level_ms < 30.0, "callar no es un retraso: {} ms", sim.playout.level_ms);
    }

    #[test]
    fn la_numeracion_puede_dar_la_vuelta_o_empezar_de_nuevo() {
        let mut sim = Sim::new(|_, _| Some(10.0));
        sim.seq = u32::MAX - 100;
        sim.run(3.0);
        assert_eq!(sim.gaps(seconds(0.1)), 0.0);
        // Otra sesión, con otra cuenta y otro reloj.
        sim.seq = 90_000;
        sim.run(3.0);
        assert_eq!(sim.gaps(seconds(3.1)), 0.0);
        assert!(sim.playout.level_ms < 40.0, "{} ms", sim.playout.level_ms);
    }

    /// Cada conexión cuenta desde el principio, y puede volver cuando apenas había sonado algo.
    #[test]
    fn tras_un_corte_recien_empezado_no_se_queda_callado() {
        let mut sim = Sim::new(|_, _| Some(10.0));
        sim.run(3.0);
        sim.talking = false;
        sim.run(1.0);
        let start = sim.out.len() / CHANNELS;
        (sim.talking, sim.seq) = (true, 0);
        sim.run(2.0);
        let heard = sim.left(start).iter().position(|s| *s != 0.0).expect("no volvió a sonar");
        assert!(ms(heard) < 60.0, "tardó {} ms", ms(heard));
        assert_eq!(sim.gaps(start + seconds(0.1)), 0.0);
    }

    /// Una pausa no es un retraso, aunque mientras tanto los relojes se separen; y el reloj
    /// del PC puede corregirse de golpe al sincronizar.
    #[test]
    fn el_margen_no_crece_por_pausas_ni_por_cambios_de_hora() {
        let mut lateness = Lateness::default();
        let feed = |lateness: &mut Lateness, from_s: u64, offset_us: u64| {
            for i in 0..200 {
                let at = from_s * 1_000_000 + i * 10_000;
                lateness.observe(at + offset_us + i % 3 * 1_000, at);
            }
        };
        feed(&mut lateness, 1, 50_000);
        assert!((1.9..2.1).contains(&lateness.peak_ms), "{}", lateness.peak_ms);
        feed(&mut lateness, 600, 90_000);
        assert!(lateness.peak_ms < 2.1, "{}", lateness.peak_ms);
        feed(&mut lateness, 602, 90_000 + 7_000_000_000);
        feed(&mut lateness, 604, 90_000);
        assert!(lateness.peak_ms < 2.1, "{}", lateness.peak_ms);
        feed(&mut lateness, 606, 120_000);
        assert!((29.0..33.0).contains(&lateness.peak_ms), "un retraso de verdad sí cuenta");
    }

    #[test]
    fn muchos_paquetes_danados_seguidos_acaban_en_silencio() {
        let mut sim = Sim::new(|_, _| Some(5.0));
        sim.run(1.0);
        sim.talking = false;
        for seq in sim.seq..sim.seq + 30 {
            let packet = AudioPacket { seq, capture_us: 0, data: vec![0xFF; 3] };
            sim.inbox.push(packet, sim.now_us as u64);
        }
        sim.run(1.0);
        assert_eq!(sim.playout.state, State::Waiting);
        assert!(sim.left(seconds(1.2)).iter().all(|s| *s == 0.0));
        assert!(sim.roughness(seconds(0.5)) < 0.01, "{}", sim.roughness(seconds(0.5)));
    }

    #[test]
    fn datos_absurdos_no_rompen_nada() {
        let mut random = Random(11);
        let mut sim = Sim::new(|_, _| None);
        for i in 0..20_000 {
            let len = (random.next() * 40.0) as usize;
            let packet = AudioPacket {
                seq: if i % 7 == 0 { (random.next() * u32::MAX as f64) as u32 } else { i },
                capture_us: (random.next() * u64::MAX as f64) as u64,
                data: (0..len).map(|_| (random.next() * 256.0) as u8).collect(),
            };
            sim.inbox.push(packet, (random.next() * u64::MAX as f64) as u64);
            if i % 3 == 0 {
                let mut out = vec![0.0; (1 + (random.next() * 2_000.0) as usize) * CHANNELS];
                sim.playout.fill(&mut out);
                assert!(out.iter().all(|s| s.abs() <= 1.0));
            }
        }
    }

    #[derive(Default)]
    struct Log {
        events: Vec<&'static str>,
        failures: usize,
    }

    struct FakeSpeaker(Arc<Mutex<Log>>);

    impl Speaker for FakeSpeaker {
        fn start(&mut self, _: Arc<Mutex<Playout>>) -> anyhow::Result<()> {
            let mut log = self.0.lock();
            if log.failures > 0 {
                log.failures -= 1;
                log.events.push("falla");
                anyhow::bail!("ocupado");
            }
            log.events.push("arranca");
            Ok(())
        }

        fn stop(&mut self) {
            self.0.lock().events.push("para");
        }
    }

    fn until(log: &Arc<Mutex<Log>>, expected: &[&str], timeout: Duration) {
        let start = Instant::now();
        while log.lock().events != expected {
            assert!(start.elapsed() < timeout, "{:?} en vez de {expected:?}", log.lock().events);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn el_altavoz_solo_esta_encendido_mientras_llega_sonido() {
        let log = Arc::new(Mutex::new(Log { failures: 1, ..Log::default() }));
        let (notices, inbox) = crossbeam_channel::unbounded();
        let sink = AudioSink::new(notices.clone());
        let thread = {
            let (sink, speaker) = (sink.clone(), FakeSpeaker(log.clone()));
            std::thread::spawn(move || run(sink, inbox, speaker))
        };
        let packet = |seq| AudioPacket { seq, capture_us: 0, data: vec![0; 8] };
        let short = Duration::from_millis(700);
        std::thread::sleep(Duration::from_millis(50));
        assert!(log.lock().events.is_empty(), "sin sonido no se enciende");
        sink.push(packet(0));
        until(&log, &["falla", "arranca"], RETRY + short);
        sink.push(packet(1));
        notices.send(Notice::Disconnected).unwrap();
        until(&log, &["falla", "arranca", "para", "arranca"], short);
        sink.set_enabled(false);
        until(&log, &["falla", "arranca", "para", "arranca", "para"], TUNE + short);
        sink.push(packet(2));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(log.lock().events.len(), 5, "silenciado no se enciende");
        sink.set_enabled(true);
        sink.push(packet(3));
        until(&log, &["falla", "arranca", "para", "arranca", "para", "arranca"], short);
        sink.close();
        thread.join().unwrap();
        assert_eq!(log.lock().events.last(), Some(&"para"));
    }
}
