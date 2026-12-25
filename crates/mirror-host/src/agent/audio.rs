//! Sonido del PC: captura lo que está sonando y lo comprime con Opus.
//!
//! Mientras no suena nada no se envía nada. `AudioPacket::seq` solo avanza con
//! lo enviado: un salto es siempre una pérdida, nunca un silencio.

use anyhow::Context;
use mirror_core::clock::mono_us;
use mirror_proto::ipc::AudioPacket;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::{Builder, JoinHandle};
use std::time::Duration;
use wasapi::{
    DeviceEnumerator, DeviceEventCallbacks, Direction, Role, SampleType, StreamMode, WasapiError, WaveFormat,
};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::*;

const SAMPLE_RATE: usize = 48_000;
const CHANNELS: usize = 2;
const BITRATE: i32 = 128_000;
/// Valores por trama: 10 ms de los dos canales intercalados.
const FRAME: usize = SAMPLE_RATE / 100 * CHANNELS;
/// El último bit de un sonido de 16 bits: por debajo no se oye nada.
const INAUDIBLE: f32 = 1.0 / 32768.0;
/// Tramas en silencio que aún se envían antes de callar: 200 ms.
const QUIET_FRAMES: u32 = 20;

/// Lo que Windows guarda si este hilo se atrasa; no añade retraso. En 100 ns.
const BUFFER_HNS: i64 = 100 * 10_000;
/// Windows entrega cada 10 ms: si pasa este tiempo sin nada, el sonido terminó.
const END_OF_SOUND: Duration = Duration::from_millis(25);
/// Mientras no suena nada, cada cuánto se comprueba que el dispositivo sigue ahí.
const IDLE_CHECK: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_secs(1);

/// Captura mientras exista; al soltarlo, para y espera a su hilo.
pub struct AudioCapture {
    signals: Arc<Signals>,
    thread: Option<JoinHandle<()>>,
}

impl AudioCapture {
    /// `sink` recibe las tramas en el hilo de captura: debe volver enseguida.
    /// Que no haya dispositivo de salida no es un error: se espera a que lo haya.
    pub fn start(sink: impl FnMut(AudioPacket) + Send + 'static) -> anyhow::Result<Self> {
        let signals = Arc::new(Signals { stop: Event::new()?, device_changed: Event::new()? });
        let (ready, is_ready) = channel();
        let shared = signals.clone();
        let thread = Builder::new().name("mirror-sonido".into()).spawn(move || {
            if let Err(error) = run(&shared, &ready, sink) {
                let _ = ready.send(Err(error));
            }
        })?;
        is_ready.recv().context("el hilo de sonido no arrancó")??;
        Ok(Self { signals, thread: Some(thread) })
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.signals.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    signals: &Arc<Signals>,
    ready: &Sender<anyhow::Result<()>>,
    mut sink: impl FnMut(AudioPacket),
) -> anyhow::Result<()> {
    let _com = Com::open()?;
    let _priority = AudioPriority::raise();
    let mut packer = Packer::new()?;
    let _ = ready.send(Ok(()));

    let mut last_error = String::new();
    loop {
        let ended = capture(signals, &mut packer, &mut sink);
        packer.discard();
        match ended {
            Ok(Ended::Stopped) => return Ok(()),
            Ok(Ended::DeviceChanged) => last_error.clear(),
            Err(error) => {
                // Una vez por motivo, no en cada reintento.
                let error = error.to_string();
                if error != last_error {
                    log::warn!("no se puede capturar el sonido, se reintentará: {error}");
                    last_error = error;
                }
                if let Wake::Stop = signals.wait(None, RETRY) {
                    return Ok(());
                }
            }
        }
    }
}

enum Ended {
    Stopped,
    DeviceChanged,
}

/// Captura del dispositivo de salida por defecto hasta que cambie o haya que parar.
fn capture(
    signals: &Arc<Signals>,
    packer: &mut Packer,
    sink: &mut impl FnMut(AudioPacket),
) -> Result<Ended, WasapiError> {
    let devices = DeviceEnumerator::new()?;
    let mut callbacks = DeviceEventCallbacks::new();
    let shared = signals.clone();
    callbacks.set_default_device_callback(move |direction, role, _| {
        if direction == Direction::Render && role == Role::Console {
            shared.device_changed.set();
        }
    });
    let _notifications = devices.register_notification_callback(callbacks)?;

    let mut client = devices.get_default_device(Direction::Render)?.get_iaudioclient()?;
    let format = WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE, CHANNELS, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
    // Pedir captura a un dispositivo de salida activa el modo en bucle.
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let data_ready = client.set_get_eventhandle()?;
    let source = client.get_audiocaptureclient()?;
    client.start_stream()?;

    let mut bytes = Vec::new();
    let read = |samples: &mut Vec<f32>| {
        while let Some(frames @ 1..) = source.get_next_packet_size()? {
            bytes.resize(frames as usize * CHANNELS * size_of::<f32>(), 0);
            source.read_from_device(&mut bytes)?;
            samples.extend(bytes.as_chunks().0.iter().copied().map(f32::from_le_bytes));
        }
        Ok(())
    };
    pump(|patience| signals.wait(Some(data_ready.as_handle()), patience), read, packer, sink)
}

/// Lleva a `packer` lo que devuelva `read` tras cada `wait`.
fn pump<E>(
    mut wait: impl FnMut(Duration) -> Wake,
    mut read: impl FnMut(&mut Vec<f32>) -> Result<(), E>,
    packer: &mut Packer,
    sink: &mut impl FnMut(AudioPacket),
) -> Result<Ended, E> {
    let mut samples = Vec::new();
    loop {
        let expired = match wait(if packer.is_sending() { END_OF_SOUND } else { IDLE_CHECK }) {
            Wake::Stop => return Ok(Ended::Stopped),
            Wake::DeviceChanged => return Ok(Ended::DeviceChanged),
            Wake::DataReady => false,
            Wake::Timeout => true,
        };
        samples.clear();
        // También tras el plazo: si el dispositivo ya no existe, aquí se descubre.
        read(&mut samples)?;
        if !samples.is_empty() {
            packer.push(&samples, mono_us(), sink);
        } else if expired {
            // Un aviso sin datos no basta: puede ser de lo que ya se leyó antes.
            packer.finish(sink);
        }
    }
}

fn duration_us(values: usize) -> u64 {
    (values / CHANNELS * 1_000_000 / SAMPLE_RATE) as u64
}

/// Agrupa las muestras en tramas de 10 ms y las codifica, salvo el silencio.
struct Packer {
    encoder: opus::Encoder,
    /// Muestras que aún no llenan una trama.
    pending: Vec<f32>,
    /// Momento en que terminan las pendientes. Es el de la entrega: Windows fecha
    /// cada muestra cuando va a sonar, y eso queda unos 20 ms en el futuro.
    end_us: u64,
    /// Tramas seguidas en silencio; al llegar a [`QUIET_FRAMES`] se deja de enviar.
    quiet: u32,
    seq: u32,
}

impl Packer {
    fn new() -> opus::Result<Self> {
        let (stereo, low_delay) = (opus::Channels::Stereo, opus::Application::LowDelay);
        let mut encoder = opus::Encoder::new(SAMPLE_RATE as u32, stereo, low_delay)?;
        encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
        encoder.set_vbr(false)?;
        // Predice menos de una trama a otra: con un 5 % de pérdida el error baja
        // unos 4 dB, y sin pérdidas no se nota.
        encoder.set_packet_loss_perc(5)?;
        Ok(Self { encoder, pending: Vec::new(), end_us: 0, quiet: QUIET_FRAMES, seq: 0 })
    }

    fn is_sending(&self) -> bool {
        self.quiet < QUIET_FRAMES
    }

    fn push(&mut self, samples: &[f32], end_us: u64, sink: &mut impl FnMut(AudioPacket)) {
        self.pending.extend_from_slice(samples);
        self.end_us = end_us;
        let whole = self.pending.len() / FRAME * FRAME;
        for start in (0..whole).step_by(FRAME) {
            self.send_frame(start, sink);
        }
        self.pending.drain(..whole);
    }

    /// No llega más sonido: completa la última trama con silencio y añade otra,
    /// porque el codificador retiene los últimos 2,5 ms.
    fn finish(&mut self, sink: &mut impl FnMut(AudioPacket)) {
        if self.is_sending() {
            let missing = self.pending.len().next_multiple_of(FRAME) - self.pending.len();
            let silence = &[0.0; FRAME * 2][..missing + FRAME];
            self.push(silence, self.end_us + duration_us(silence.len()), sink);
        }
        self.discard();
    }

    /// Lo que venga después no será continuación de lo anterior.
    fn discard(&mut self) {
        self.pending.clear();
        self.quiet = QUIET_FRAMES;
    }

    fn send_frame(&mut self, start: usize, sink: &mut impl FnMut(AudioPacket)) {
        let frame = &self.pending[start..start + FRAME];
        if frame.iter().any(|sample| sample.abs() > INAUDIBLE) {
            self.quiet = 0;
        } else if self.is_sending() {
            self.quiet += 1;
        } else {
            return;
        }
        let capture_us = self.end_us.saturating_sub(duration_us(self.pending.len() - start));
        match self.encoder.encode_vec_float(frame, 512) {
            Ok(data) => {
                sink(AudioPacket { seq: self.seq, capture_us, data });
                self.seq = self.seq.wrapping_add(1);
            }
            Err(error) => log::warn!("no se pudo codificar el sonido: {error}"),
        }
    }
}

struct Signals {
    stop: Event,
    device_changed: Event,
}

enum Wake {
    Stop,
    DeviceChanged,
    DataReady,
    Timeout,
}

impl Signals {
    fn wait(&self, data_ready: Option<HANDLE>, timeout: Duration) -> Wake {
        let mut handles = vec![self.stop.0, self.device_changed.0];
        handles.extend(data_ready);
        match unsafe { WaitForMultipleObjects(&handles, false, timeout.as_millis() as u32) } {
            WAIT_TIMEOUT => Wake::Timeout,
            signaled if signaled.0 == 1 => Wake::DeviceChanged,
            signaled if signaled.0 == 2 => Wake::DataReady,
            // El 0 es la orden de parar. Lo demás sería un identificador inválido:
            // la espera volvería al instante y el bucle no tendría freno.
            _ => Wake::Stop,
        }
    }
}

/// Evento de Windows que se apaga solo al atenderlo.
struct Event(HANDLE);

// Se puede activar y esperar desde cualquier hilo.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> windows::core::Result<Self> {
        unsafe { CreateEventW(None, false, false, None) }.map(Self)
    }

    fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Debe crearse antes y soltarse después que los objetos de sonido.
struct Com;

impl Com {
    fn open() -> windows::core::Result<Self> {
        wasapi::initialize_mta().ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { wasapi::deinitialize() };
    }
}

/// Prioridad que Windows reserva al sonido, para que no se corte con el equipo cargado.
struct AudioPriority(Option<HANDLE>);

impl AudioPriority {
    fn raise() -> Self {
        let mut task = 0;
        let handle = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
        if let Err(error) = &handle {
            log::warn!("el hilo de sonido queda sin prioridad: {error}");
        }
        Self(handle.ok())
    }
}

impl Drop for AudioPriority {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use std::sync::Mutex;
    use std::time::Instant;

    /// Un tono distinto en cada canal, intercalados.
    fn tone(samples: std::ops::Range<usize>) -> Vec<f32> {
        let wave = |i: usize, hz: f32, volume: f32| (TAU * hz * i as f32 / SAMPLE_RATE as f32).sin() * volume;
        samples.flat_map(|i| [wave(i, 440.0, 0.5), wave(i, 1000.0, 0.25)]).collect()
    }

    /// Los paquetes que `lost` señala no llegan y el decodificador los disimula.
    fn decode(packets: &[AudioPacket], lost: impl Fn(usize) -> bool) -> Vec<f32> {
        let mut decoder = opus::Decoder::new(SAMPLE_RATE as u32, opus::Channels::Stereo).unwrap();
        let mut sound = Vec::new();
        for (i, packet) in packets.iter().enumerate() {
            let mut frame = [0.0; FRAME];
            let data: &[u8] = if lost(i) { &[] } else { &packet.data };
            assert_eq!(decoder.decode_float(data, &mut frame, false).unwrap(), FRAME / CHANNELS);
            sound.extend(frame);
        }
        sound
    }

    /// Relación entre la señal y el error, en decibelios.
    fn snr_db(original: &[f32], decoded: &[f32]) -> f32 {
        let power = |values: &mut dyn Iterator<Item = f32>| values.map(|v| v * v).sum::<f32>();
        let error = power(&mut original.iter().zip(decoded).map(|(a, b)| a - b));
        10.0 * (power(&mut original.iter().copied()) / error).log10()
    }

    #[test]
    fn tono_sintetico_sobrevive_a_opus() {
        let original = tone(0..SAMPLE_RATE);
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        // Windows entrega trozos de cualquier tamaño.
        let (mut start, mut sizes) = (0, [441, 480, 37, 1024].iter().cycle());
        while start < SAMPLE_RATE {
            let end = (start + sizes.next().unwrap()).min(SAMPLE_RATE);
            let end_us = 5_000_000 + (end * 1_000_000 / SAMPLE_RATE) as u64;
            packer.push(&original[start * CHANNELS..end * CHANNELS], end_us, &mut |packet| {
                packets.push(packet)
            });
            start = end;
        }

        assert_eq!(packets.len(), 100);
        for (i, packet) in packets.iter().enumerate() {
            assert_eq!(packet.seq, i as u32);
            assert_eq!(packet.data.len(), 160, "10 ms a 128 kbps constantes");
            let expected = 5_000_000 + i as u64 * 10_000;
            assert!(packet.capture_us.abs_diff(expected) <= 1, "{} en vez de {expected}", packet.capture_us);
        }
        // Opus retrasa 2,5 ms; los primeros 50 ms aún se está adaptando.
        let (delay, warmup) = (120 * CHANNELS, 2400 * CHANNELS);
        let decoded = decode(&packets, |_| false);
        let snr = snr_db(&original[warmup..original.len() - delay], &decoded[warmup + delay..]);
        assert!(snr > 25.0, "{snr} dB");
    }

    /// Opus predice cada trama a partir de la anterior: si una se pierde, el
    /// error debe apagarse enseguida.
    #[test]
    fn una_perdida_no_arrastra_su_error() {
        // Cuatro golpes de tono y ruido por segundo: la energía cambia en cada trama.
        let mut seed = 1u32;
        let mut original = tone(0..SAMPLE_RATE * 4);
        for (i, sample) in original.iter_mut().enumerate() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 16) as f32 / 65536.0 - 0.5;
            let beat = 1.0 - (i % (SAMPLE_RATE / 2)) as f32 / (SAMPLE_RATE / 2) as f32;
            *sample = (*sample * 0.5 + noise * 0.1) * beat * beat;
        }
        let mut packets = Vec::new();
        Packer::new().unwrap().push(&original, 0, &mut |packet| packets.push(packet));

        let decoded = decode(&packets, |i| i % 20 == 10);
        let delay = 120 * CHANNELS;
        let snr = snr_db(&original[..original.len() - delay], &decoded[delay..]);
        assert!(snr > 9.0, "{snr} dB");
    }

    #[test]
    fn silencio_no_genera_paquetes() {
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        let mut push = |samples: &[f32], start_ms: u64| {
            let before = packets.len();
            let end_us = start_ms * 1000 + duration_us(samples.len());
            packer.push(samples, end_us, &mut |packet| packets.push(packet));
            packets.len() - before
        };
        let silence = vec![0.0; FRAME * 100];
        let sound = tone(0..SAMPLE_RATE / 10);

        assert_eq!(push(&silence, 0), 0, "no ha sonado nada");
        assert_eq!(push(&sound, 1000), 10);
        assert_eq!(push(&silence, 1100), 20, "se calla a los 200 ms");
        assert_eq!(push(&silence, 2100), 0);
        // El ruido de cuantificación de 16 bits no se oye.
        let dither: Vec<_> = (0..FRAME * 50).map(|i| [-1.0, 0.0, 1.0][i * 7 % 3] / 32768.0).collect();
        assert_eq!(push(&dither, 3100), 0);
        assert_eq!(push(&sound, 3600), 10, "vuelve en cuanto suena algo");

        // Un salto en `seq` significa pérdida; el silencio no lo produce.
        assert!(packets.iter().enumerate().all(|(i, packet)| packet.seq == i as u32));
        assert_eq!(packets.last().unwrap().capture_us, 3_690_000);
    }

    #[test]
    fn el_final_del_sonido_no_se_pierde() {
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        // 105 ms: la última trama queda a medias.
        let original = tone(0..5040);
        packer.push(&original, 0, &mut |packet| packets.push(packet));
        assert_eq!(packets.len(), 10);
        packer.finish(&mut |packet| packets.push(packet));

        let decoded = decode(&packets, |_| false);
        let (delay, last_5_ms) = (120 * CHANNELS, 4800 * CHANNELS..5040 * CHANNELS);
        let heard = &decoded[last_5_ms.start + delay..last_5_ms.end + delay];
        let snr = snr_db(&original[last_5_ms], heard);
        assert!(snr > 10.0, "{snr} dB");
        let end = decoded.iter().rev().take(FRAME / 4).fold(0.0f32, |peak, v| peak.max(v.abs()));
        assert!(end < 0.01, "debe acabar en silencio y no con un chasquido: {end}");

        let sent = packets.len();
        packer.finish(&mut |packet| packets.push(packet));
        assert_eq!(packets.len(), sent, "terminar dos veces no envía nada más");
    }

    #[test]
    fn lo_pendiente_no_se_mezcla_con_otra_captura() {
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        packer.push(&tone(0..720), 15_000, &mut |packet| packets.push(packet));
        packer.discard();
        packer.push(&tone(0..480), 910_000, &mut |packet| packets.push(packet));
        assert_eq!(packets.iter().map(|packet| packet.capture_us).collect::<Vec<_>>(), [0, 900_000]);
    }

    /// Con el equipo cargado se leen dos entregas de una vez, y el aviso de la
    /// segunda llega cuando ya no hay nada: no es el final del sonido.
    #[test]
    fn un_aviso_sin_datos_no_corta_el_sonido() {
        let sound = tone(0..SAMPLE_RATE / 100);
        // Lo que se lee tras cada aviso; `None` es que venció el plazo.
        let script = [Some(2), Some(0), Some(1), None, Some(0), None];
        let step = std::cell::Cell::new(0);
        let wait = |patience: Duration| {
            let i = step.get();
            assert_eq!(patience == END_OF_SOUND, (1..4).contains(&i), "espera del paso {i}");
            match script.get(i) {
                Some(Some(_)) => Wake::DataReady,
                Some(None) => Wake::Timeout,
                None => Wake::Stop,
            }
        };
        let read = |samples: &mut Vec<f32>| -> Result<(), ()> {
            for _ in 0..script[step.replace(step.get() + 1)].unwrap_or(0) {
                samples.extend(&sound);
            }
            Ok(())
        };
        let mut sent_at = Vec::new();
        let mut packer = Packer::new().unwrap();
        assert!(matches!(
            pump(wait, read, &mut packer, &mut |_| sent_at.push(step.get())),
            Ok(Ended::Stopped)
        ));
        assert_eq!(sent_at, [1, 1, 3, 4], "una trama por entrega y el cierre solo al vencer el plazo");
    }

    #[test]
    fn captura_arranca_y_para() {
        for _ in 0..3 {
            // Solo se guardan los datos de cada paquete, nunca el sonido.
            let heard = Arc::new(Mutex::new(Vec::new()));
            let sink = heard.clone();
            let started_us = mono_us();
            let capture = AudioCapture::start(move |packet| {
                sink.lock().unwrap().push((packet.seq, packet.capture_us, packet.data.len(), mono_us()));
            })
            .unwrap();
            std::thread::sleep(Duration::from_millis(100));
            capture.signals.device_changed.set();
            std::thread::sleep(Duration::from_millis(100));
            assert!(!capture.thread.as_ref().unwrap().is_finished(), "debe seguir con el nuevo dispositivo");

            let stopping = Instant::now();
            drop(capture);
            assert!(stopping.elapsed() < Duration::from_millis(250), "parar tardó {:?}", stopping.elapsed());
            assert_eq!(Arc::strong_count(&heard), 1, "el hilo de captura sigue vivo");

            // Puede no estar sonando nada; si suena, los datos deben ser coherentes.
            for (i, &(seq, capture_us, len, arrived_us)) in heard.lock().unwrap().iter().enumerate() {
                assert_eq!((seq, len), (i as u32, 160));
                assert!(
                    (started_us..=arrived_us - 10_000).contains(&capture_us),
                    "{capture_us} {arrived_us}"
                );
            }
        }
    }
}
