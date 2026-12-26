//! El celular de verdad. Aquí solo se traduce: lo que decide está fuera, donde se prueba.

mod codec;
mod speaker;

use crate::contract::LOG_TAG;
use crate::decoder::CodecEvent;
use crate::encoder::EncoderEvent;
use crate::host::Platform;
use crate::settings::Settings;
use android_logger::{Config, FilterBuilder};
use codec::{ScreenEncoder, SurfaceOpener};
use crossbeam_channel::Sender;
use jni::objects::JObject;
use jni::refs::Reference;
use jni::Env;
use log::LevelFilter;
use mirror_core::files::Target;
use mirror_core::sending::Source;
use mirror_proto::session::Codec;
use mirror_sound::playout::Notice;
use ndk::native_window::NativeWindow;
use speaker::PhoneSpeaker;
use std::fs::File;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::sync::Once;

pub const LOOPBACK_ONLY: bool = false;

pub struct Device;

impl Platform for Device {
    type Surface = NativeWindow;
    type Opener = SurfaceOpener;
    type Speaker = PhoneSpeaker;
    type Encoder = ScreenEncoder;

    fn opener(&self, events: Sender<(u64, CodecEvent)>) -> SurfaceOpener {
        SurfaceOpener::new(events)
    }

    fn speaker(&self, notices: Sender<Notice>) -> PhoneSpeaker {
        PhoneSpeaker::new(notices)
    }

    fn encoder(
        &self,
        codec: Codec,
        settings: &Settings,
        events: Sender<EncoderEvent>,
    ) -> anyhow::Result<(ScreenEncoder, NativeWindow)> {
        ScreenEncoder::open(codec, settings, events)
    }

    fn prioritize(&self) {
        // ANDROID_PRIORITY_VIDEO. Con 0 se refiere al hilo que llama.
        if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, -10) } != 0 {
            log::debug!("no se pudo cambiar la prioridad de un hilo de video");
        }
    }
}

/// Registro de Android y pánicos anotados en él. Se puede llamar más de una vez.
pub fn set_up() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Con más detalle, estas bibliotecas escribirían cabeceras firmadas.
        let filter = FilterBuilder::new()
            .parse("info,tungstenite=warn,igd_next=warn,str0m=warn,rustls=warn,jni=warn")
            .build();
        let config = Config::default().with_tag(LOG_TAG).with_max_level(LevelFilter::Info);
        android_logger::init_once(config.with_filter(filter));
        std::panic::set_hook(Box::new(|info| {
            // Solo el lugar: el mensaje podría citar datos del usuario.
            let place = info.location().map(|at| format!("{}:{}", at.file(), at.line()));
            log::error!("fallo interno en {}", place.unwrap_or_default());
        }));
    });
}

pub fn surface_from(env: &mut Env, surface: &JObject) -> Option<NativeWindow> {
    if surface.is_null() {
        return None;
    }
    // SAFETY: `env` es el de esta llamada y Kotlin declara el parámetro como `Surface`. Si
    // la superficie ya no es válida, devuelve nulo.
    unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) }
}

pub fn surface_to<'local>(env: &mut Env<'local>, window: &NativeWindow) -> JObject<'local> {
    // SAFETY: `ANativeWindow_toSurface` devuelve una referencia local nueva, o nulo.
    unsafe {
        let raw = window.to_surface(env.get_raw().cast());
        JObject::from_raw(env, raw.cast())
    }
}

/// Pasa a ser dueño de `fd`.
pub fn file_from(fd: i32) -> anyhow::Result<Target> {
    anyhow::ensure!(fd >= 0, "descriptor no válido");
    // SAFETY: Kotlin lo obtiene con `detachFd`, así que nadie más lo va a cerrar.
    Ok(Box::new(unsafe { File::from_raw_fd(fd) }))
}

/// Pasa a ser dueño de `fd`. Se lee por posición: el que lo abrió puede compartir con él por dónde va.
pub fn source_from(fd: i32) -> anyhow::Result<Source> {
    anyhow::ensure!(fd >= 0, "descriptor no válido");
    // SAFETY: Kotlin lo obtiene con `detachFd`, así que nadie más lo va a cerrar.
    let file = unsafe { File::from_raw_fd(fd) };
    Ok(Box::new(move |data, offset| file.read_exact_at(data, offset)))
}
