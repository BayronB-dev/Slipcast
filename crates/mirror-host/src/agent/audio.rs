//! Sonido del PC: captura lo que está sonando y lo comprime con Opus.
//!
//! Mientras no suena nada no se envía nada. `AudioPacket::seq` solo avanza con
//! lo enviado: un salto es siempre una pérdida, nunca un silencio.

use anyhow::Context;
use mirror_core::clock::mono_us;
use mirror_proto::ipc::AudioPacket;
use mirror_sound::packer::Packer;
use mirror_sound::{CHANNELS, RATE as SAMPLE_RATE};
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
    use std::sync::Mutex;
    use std::time::Instant;

    /// 10 ms de algo que se oye.
    fn sound() -> Vec<f32> {
        (0..SAMPLE_RATE / 100 * CHANNELS).map(|i| if i / 48 % 2 == 0 { 0.5 } else { -0.5 }).collect()
    }

    /// Con el equipo cargado se leen dos entregas de una vez, y el aviso de la
    /// segunda llega cuando ya no hay nada: no es el final del sonido.
    #[test]
    fn un_aviso_sin_datos_no_corta_el_sonido() {
        let sound = sound();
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

            // Puede no estar sonando nada; si suena, los datos deben ser coherentes. Lo primero que entrega Windows
            // pudo sonar justo antes de empezar.
            for (i, &(seq, capture_us, len, arrived_us)) in heard.lock().unwrap().iter().enumerate() {
                assert_eq!((seq, len), (i as u32, 160));
                assert!(
                    (started_us - 10_000..=arrived_us - 10_000).contains(&capture_us),
                    "{capture_us} {arrived_us}"
                );
            }
        }
    }
}
