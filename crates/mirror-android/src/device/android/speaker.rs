//! AAudio en modo de baja latencia. Se usa directamente porque el envoltorio del crate
//! `ndk` aborta el proceso si falla al cerrar, y eso puede pasar al quitar unos auriculares.

use crossbeam_channel::Sender;
use mirror_sound::playout::{Notice, Playout, Speaker, CHANNELS, RATE};
use ndk_sys::*;
use parking_lot::Mutex;
use std::ffi::{c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::time::Duration;

const STOP_TIME_NS: i64 = 200_000_000;
/// En Android 11 y anteriores el hilo del altavoz puede seguir usando el flujo un instante
/// después de parar, y cerrarlo entonces rompe el proceso.
const SETTLE: Duration = Duration::from_millis(10);

pub struct PhoneSpeaker {
    notices: Sender<Notice>,
    stream: Option<Stream>,
}

struct Stream {
    raw: NonNull<AAudioStream>,
    /// Lo usa el hilo del altavoz: se libera después de cerrar el flujo.
    shared: *mut Shared,
    burst: i32,
    underruns: i32,
}

struct Shared {
    playout: Arc<Mutex<Playout>>,
    notices: Sender<Notice>,
}

impl PhoneSpeaker {
    pub fn new(notices: Sender<Notice>) -> Self {
        Self { notices, stream: None }
    }
}

impl Speaker for PhoneSpeaker {
    fn start(&mut self, playout: Arc<Mutex<Playout>>) -> anyhow::Result<()> {
        self.stop();
        self.stream = Some(Stream::open(Box::new(Shared { playout, notices: self.notices.clone() }))?);
        Ok(())
    }

    fn stop(&mut self) {
        self.stream = None;
    }

    fn tune(&mut self) {
        if let Some(stream) = &mut self.stream {
            stream.tune();
        }
    }
}

fn check(result: aaudio_result_t) -> anyhow::Result<()> {
    if result == AAUDIO_OK as aaudio_result_t {
        return Ok(());
    }
    // SAFETY: devuelve siempre un texto constante.
    let text = unsafe { CStr::from_ptr(AAudio_convertResultToText(result)) };
    anyhow::bail!("AAudio: {}", text.to_string_lossy())
}

impl Stream {
    fn open(shared: Box<Shared>) -> anyhow::Result<Self> {
        let shared = Box::into_raw(shared);
        let raw = match Self::open_raw(shared.cast()) {
            Ok(raw) => raw,
            Err(error) => {
                // SAFETY: sin flujo, nadie más conoce este puntero.
                drop(unsafe { Box::from_raw(shared) });
                return Err(error);
            }
        };
        // Desde aquí, soltarlo lo cierra.
        // SAFETY: `raw` es un flujo recién abierto.
        let burst = unsafe { AAudioStream_getFramesPerBurst(raw.as_ptr()) }.max(1);
        let stream = Self { raw, shared, burst, underruns: 0 };
        unsafe {
            // Lo mínimo para no quedarse sin sonido entre dos peticiones; `tune` lo amplía.
            AAudioStream_setBufferSizeInFrames(raw.as_ptr(), burst * 2);
            check(AAudioStream_requestStart(raw.as_ptr()))?;
            log::info!(
                "altavoz abierto: ráfagas de {burst}, modo {}, exclusivo {}",
                AAudioStream_getPerformanceMode(raw.as_ptr()),
                AAudioStream_getSharingMode(raw.as_ptr())
                    == AAUDIO_SHARING_MODE_EXCLUSIVE as aaudio_sharing_mode_t,
            );
        }
        Ok(stream)
    }

    fn open_raw(user: *mut c_void) -> anyhow::Result<NonNull<AAudioStream>> {
        let mut raw = ptr::null_mut();
        // SAFETY: el constructor se usa solo aquí y se destruye siempre.
        unsafe {
            let mut builder = ptr::null_mut();
            check(AAudio_createStreamBuilder(&mut builder))?;
            AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_FLOAT as aaudio_format_t);
            AAudioStreamBuilder_setChannelCount(builder, CHANNELS as i32);
            AAudioStreamBuilder_setSampleRate(builder, RATE as i32);
            AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as _);
            // Si no se puede en exclusiva, Android da uno compartido.
            AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_EXCLUSIVE as _);
            AAudioStreamBuilder_setUsage(builder, AAUDIO_USAGE_MEDIA as _);
            AAudioStreamBuilder_setContentType(builder, AAUDIO_CONTENT_TYPE_MOVIE as _);
            AAudioStreamBuilder_setDataCallback(builder, Some(fill), user);
            AAudioStreamBuilder_setErrorCallback(builder, Some(failed), user);
            let opened = check(AAudioStreamBuilder_openStream(builder, &mut raw));
            AAudioStreamBuilder_delete(builder);
            opened?;
        }
        NonNull::new(raw).ok_or_else(|| anyhow::anyhow!("AAudio no dio ningún flujo"))
    }

    fn tune(&mut self) {
        // SAFETY: el flujo sigue abierto.
        unsafe {
            let underruns = AAudioStream_getXRunCount(self.raw.as_ptr());
            if underruns > self.underruns {
                self.underruns = underruns;
                let size = AAudioStream_getBufferSizeInFrames(self.raw.as_ptr()) + self.burst;
                if size <= AAudioStream_getBufferCapacityInFrames(self.raw.as_ptr()) {
                    AAudioStream_setBufferSizeInFrames(self.raw.as_ptr(), size);
                }
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let raw = self.raw.as_ptr();
        // SAFETY: es la última vez que se usa. Tras parar y esperar, `fill` ya no se llama.
        unsafe {
            if AAudioStream_requestStop(raw) == AAUDIO_OK as aaudio_result_t {
                let mut state = AAUDIO_STREAM_STATE_STOPPING as aaudio_stream_state_t;
                AAudioStream_waitForStateChange(raw, state, &mut state, STOP_TIME_NS);
            }
            std::thread::sleep(SETTLE);
            if let Err(error) = check(AAudioStream_close(raw)) {
                log::debug!("al cerrar el altavoz: {error}");
            }
            drop(Box::from_raw(self.shared));
        }
    }
}

/// Lo llama Android desde un hilo de tiempo real cada pocos milisegundos.
unsafe extern "C" fn fill(
    _: *mut AAudioStream,
    user: *mut c_void,
    audio: *mut c_void,
    frames: i32,
) -> aaudio_data_callback_result_t {
    let len = usize::try_from(frames).unwrap_or(0) * CHANNELS;
    if user.is_null() || audio.is_null() {
        return AAUDIO_CALLBACK_RESULT_CONTINUE as aaudio_data_callback_result_t;
    }
    // SAFETY: `user` es el `Shared` del flujo, y `audio` tiene sitio para `frames` tramas
    // del formato que se pidió.
    let (shared, out) =
        unsafe { (&*user.cast::<Shared>(), std::slice::from_raw_parts_mut(audio.cast::<f32>(), len)) };
    if catch_unwind(AssertUnwindSafe(|| shared.playout.lock().fill(out))).is_err() {
        out.fill(0.0);
        let _ = shared.notices.send(Notice::Disconnected);
        return AAUDIO_CALLBACK_RESULT_STOP as aaudio_data_callback_result_t;
    }
    AAUDIO_CALLBACK_RESULT_CONTINUE as aaudio_data_callback_result_t
}

/// Se quitaron los auriculares, cambió la salida o el servicio de sonido se reinició.
unsafe extern "C" fn failed(_: *mut AAudioStream, user: *mut c_void, _: aaudio_result_t) {
    if !user.is_null() {
        // SAFETY: como en `fill`. El flujo no se puede cerrar desde aquí: solo se avisa.
        let _ = unsafe { &*user.cast::<Shared>() }.notices.send(Notice::Disconnected);
    }
}
