//! El sonido del celular que se está viendo, tocado en este PC con su propio volumen.
//!
//! De que no se corte se encarga [`mirror_sound::playout`], igual que en el celular. Aquí están el
//! dispositivo de Windows y el volumen.

use anyhow::Context;
use crossbeam_channel::{bounded, unbounded, Sender};
use mirror_proto::ipc::AudioPacket;
use mirror_sound::playout::{self, AudioSink, Notice, Playout, Speaker};
use mirror_sound::{CHANNELS, RATE};
use parking_lot::Mutex;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};
use wasapi::{
    AudioClient, AudioRenderClient, DeviceEnumerator, DeviceEventCallbacks, DeviceEventRegistration,
    Direction, Handle, Role, SampleType, StreamMode, WasapiError, WaveFormat,
};
use windows::core::{w, Owned};
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::*;

/// Lo que se le adelanta al dispositivo, en 100 ns: pide cada 10 ms y a veces se le atiende tarde.
const BUFFER_HNS: i64 = 30 * 10_000;
/// Si pasa este tiempo sin pedir nada, ya no suena.
const GONE: Duration = Duration::from_secs(1);
/// Lo que se espera tras un fallo antes de probar otra vez.
const RETRY: Duration = Duration::from_secs(1);
/// Lo que puede cambiar el volumen de una muestra a la siguiente: de un extremo al otro, 20 ms. De golpe se oiría
/// un chasquido.
const VOLUME_STEP: f32 = 50.0 / RATE as f32;

/// Lo que suena de un celular. Al soltarlo, se calla.
pub struct Sound {
    sink: AudioSink,
    volume: Arc<Volume>,
    /// Cuándo llegó lo último.
    last: Mutex<Option<Instant>>,
}

impl Sound {
    pub fn open() -> io::Result<Self> {
        Self::through(|notices, volume| DefaultDevice { notices, volume, playing: None })
    }

    /// Con otro altavoz. Hasta que llega algo que tocar, no se enciende.
    pub fn through<S: Speaker>(
        speaker: impl FnOnce(Sender<Notice>, Arc<Volume>) -> S + Send + 'static,
    ) -> io::Result<Self> {
        let (notices, heard) = unbounded();
        let sound =
            Self { sink: AudioSink::new(notices.clone()), volume: Arc::default(), last: Mutex::default() };
        let (sink, volume) = (sound.sink.clone(), sound.volume.clone());
        Builder::new()
            .name("sonido".into())
            .spawn(move || playout::run(sink, heard, speaker(notices, volume)))?;
        Ok(sound)
    }

    /// Vuelve enseguida: se llama desde el hilo que lee del servicio.
    pub fn push(&self, packet: AudioPacket) {
        *self.last.lock() = Some(Instant::now());
        self.sink.push(packet);
    }

    /// De 0 a 100. A cero no suena en ningún sitio: el celular sigue callado.
    pub fn set(&self, volume: u8) {
        self.volume.set(volume);
    }

    /// Si llegó algo que oír en ese tiempo. Cuando no suena nada, el celular no manda nada.
    pub fn heard_within(&self, time: Duration) -> bool {
        self.last.lock().is_some_and(|at| at.elapsed() < time)
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.sink.close();
    }
}

/// Por cuánto se multiplica cada muestra.
#[derive(Default)]
pub struct Volume(AtomicU32);

impl Volume {
    /// El oído no nota la mitad como la mitad: al cuadrado, cada paso se parece al anterior.
    fn set(&self, percent: u8) {
        let part = f32::from(percent.min(100)) / 100.0;
        self.0.store((part * part).to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Lleva `gain` hacia `wanted` mientras lo aplica.
fn apply(gain: &mut f32, wanted: f32, samples: &mut [f32]) {
    for frame in samples.as_chunks_mut::<CHANNELS>().0 {
        *gain += (wanted - *gain).clamp(-VOLUME_STEP, VOLUME_STEP);
        frame.iter_mut().for_each(|sample| *sample *= *gain);
    }
}

/// El dispositivo de salida que tenga puesto Windows. Si cambia, avisa para empezar en el nuevo.
struct DefaultDevice {
    notices: Sender<Notice>,
    volume: Arc<Volume>,
    playing: Option<(Arc<Signals>, JoinHandle<()>)>,
}

impl Speaker for DefaultDevice {
    fn start(&mut self, playout: Arc<Mutex<Playout>>) -> anyhow::Result<()> {
        self.stop();
        let signals = Arc::new(Signals::new()?);
        let (ready, is_ready) = bounded(1);
        let (own, notices, volume) = (signals.clone(), self.notices.clone(), self.volume.clone());
        let thread = Builder::new().name("altavoz".into()).spawn(move || {
            let _com = match Com::open() {
                Ok(com) => com,
                Err(e) => return drop(ready.send(Err(e.into()))),
            };
            let _priority = AudioPriority::raise();
            let device = match Device::open(&own) {
                Ok(device) => device,
                Err(e) => return drop(ready.send(Err(e.into()))),
            };
            let _ = ready.send(anyhow::Ok(()));
            match device.play(&own, &playout, &volume) {
                Ok(Ended::Stopped) => return,
                Ok(Ended::DeviceChanged) => {}
                Err(e) => {
                    log::warn!("el altavoz dejó de responder: {e:#}");
                    // Al desenchufarlo falla antes de que Windows ponga otro.
                    if let Wake::Stop = own.wait(None, RETRY) {
                        return;
                    }
                }
            }
            let _ = notices.send(Notice::Disconnected);
        })?;
        self.playing = Some((signals, thread));
        let started = is_ready.recv().context("el hilo del altavoz no arrancó").and_then(|started| started);
        if started.is_err() {
            self.stop();
        }
        started
    }

    fn stop(&mut self) {
        if let Some((signals, thread)) = self.playing.take() {
            signals.stop.set();
            let _ = thread.join();
        }
    }
}

impl Drop for DefaultDevice {
    fn drop(&mut self) {
        self.stop();
    }
}

enum Ended {
    Stopped,
    DeviceChanged,
}

struct Device {
    client: AudioClient,
    output: AudioRenderClient,
    wants_more: Handle,
    _notifications: DeviceEventRegistration,
}

impl Device {
    fn open(signals: &Arc<Signals>) -> Result<Self, WasapiError> {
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
        let format = WaveFormat::new(32, 32, SampleType::Float, RATE, CHANNELS, None);
        let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
        client.initialize_client(&format, Direction::Render, mode, None)?;
        let wants_more = client.set_get_eventhandle()?;
        let output = client.get_audiorenderclient()?;
        Ok(Self { client, output, wants_more, _notifications })
    }

    fn play(&self, signals: &Signals, playout: &Mutex<Playout>, volume: &Volume) -> anyhow::Result<Ended> {
        let mut gain = volume.get();
        let (mut samples, mut bytes) = (Vec::new(), Vec::new());
        let mut fill = || -> Result<(), WasapiError> {
            samples.resize(self.client.get_available_space_in_frames()? as usize * CHANNELS, 0.0);
            playout.lock().fill(&mut samples);
            apply(&mut gain, volume.get(), &mut samples);
            bytes.clear();
            bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
            self.output.write_to_device(&bytes, None)
        };
        fill()?;
        self.client.start_stream()?;
        loop {
            match signals.wait(Some(self.wants_more.as_handle()), GONE) {
                Wake::Stop => return Ok(Ended::Stopped),
                Wake::DeviceChanged => return Ok(Ended::DeviceChanged),
                Wake::WantsMore => fill()?,
                Wake::Timeout => anyhow::bail!("no pide nada"),
            }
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
    WantsMore,
    Timeout,
}

impl Signals {
    fn new() -> windows::core::Result<Self> {
        Ok(Self { stop: Event::new()?, device_changed: Event::new()? })
    }

    fn wait(&self, wants_more: Option<HANDLE>, timeout: Duration) -> Wake {
        let mut handles = vec![*self.stop.0, *self.device_changed.0];
        handles.extend(wants_more);
        match unsafe { WaitForMultipleObjects(&handles, false, timeout.as_millis() as u32) } {
            WAIT_TIMEOUT => Wake::Timeout,
            signaled if signaled.0 == 1 => Wake::DeviceChanged,
            signaled if signaled.0 == 2 => Wake::WantsMore,
            // El 0 es la orden de parar. Con un identificador inválido la espera volvería al instante, sin freno.
            _ => Wake::Stop,
        }
    }
}

/// Evento de Windows que se apaga solo al atenderlo.
struct Event(Owned<HANDLE>);

// Se puede activar y esperar desde cualquier hilo.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> windows::core::Result<Self> {
        unsafe { Ok(Self(Owned::new(CreateEventW(None, false, false, None)?))) }
    }

    fn set(&self) {
        let _ = unsafe { SetEvent(*self.0) };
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
        if let Err(e) = &handle {
            log::warn!("el altavoz queda sin prioridad: {e}");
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

    #[test]
    fn el_volumen_cambia_poco_a_poco_y_llega_justo() {
        let volume = Volume::default();
        assert_eq!(volume.get(), 0.0, "hasta que la página lo diga, no suena");
        let mut last = 0.0;
        for percent in (10..=100).step_by(10) {
            volume.set(percent);
            assert!(volume.get() > last, "con {percent} suena más");
            last = volume.get();
        }
        assert_eq!(last, 1.0, "al máximo suena tal cual");
        volume.set(255);
        assert_eq!(volume.get(), 1.0);

        // Un cambio de un extremo al otro, repartido entre varias peticiones del dispositivo.
        let mut gain = 1.0;
        let mut heard = vec![1.0];
        for _ in 0..3 {
            let mut samples = vec![1.0; RATE / 100 * CHANNELS];
            apply(&mut gain, 0.0, &mut samples);
            assert!(samples.as_chunks::<CHANNELS>().0.iter().all(|[left, right]| left == right));
            heard.extend(samples.into_iter().step_by(CHANNELS));
        }
        assert!(heard.windows(2).all(|pair| (pair[0] - pair[1]).abs() <= VOLUME_STEP * 1.01), "da un salto");
        assert_eq!(heard.last(), Some(&0.0));
    }

    /// En silencio: no hay nada que tocar.
    #[test]
    fn el_altavoz_de_windows_arranca_avisa_si_cambia_y_para() {
        let _com = Com::open().unwrap();
        if DeviceEnumerator::new().and_then(|all| all.get_default_device(Direction::Render)).is_err() {
            return eprintln!("este PC no tiene por dónde sonar");
        }
        let (notices, heard) = unbounded();
        let mut speaker = DefaultDevice { notices, volume: Arc::default(), playing: None };
        let playout = || Arc::new(Mutex::new(Playout::new(Arc::default()).unwrap()));
        let first = playout();
        speaker.start(first.clone()).unwrap();
        assert!(heard.recv_timeout(GONE + RETRY + RETRY).is_err(), "dejó de pedir sonido");
        speaker.playing.as_ref().unwrap().0.device_changed.set();
        assert_eq!(heard.recv_timeout(RETRY), Ok(Notice::Disconnected));

        speaker.start(playout()).unwrap();
        assert_eq!(Arc::strong_count(&first), 1, "el anterior sigue en uso");
        let stopping = Instant::now();
        speaker.stop();
        assert!(stopping.elapsed() < Duration::from_millis(500), "parar tardó {:?}", stopping.elapsed());
        assert!(heard.try_recv().is_err(), "parar no es que se desconecte");
    }
}
