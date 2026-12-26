//! Captura, conversión y codificación del escritorio, en la GPU siempre que se pueda.
//!
//! [`VideoPipeline`] es lo único que necesita el agente: recibe órdenes y
//! entrega cuadros codificados, cursor y estado. Sin una orden `Start` activa no
//! captura ni usa la GPU.

pub mod capture;
pub mod convert;
pub mod cursor;
pub mod encoder;
mod engine;
pub mod gpu;
mod mf;
mod nvenc;
pub mod pacer;
mod rate;
pub mod screens;
pub mod source;
pub mod synthetic;
pub mod trial;

pub use super::SurfaceRect;

use crate::win::reason;
use crossbeam_channel::{unbounded, Sender};
use engine::Engine;
use mirror_proto::ipc::{EncodeParams, EncoderStats, Via, VideoAbility, VideoPacket};
use mirror_proto::language::{both, Both};
use mirror_proto::session::{Codec, CursorShape, DesktopState, MonitorInfo, NoPicture, Point, StreamInfo};
use mirror_proto::Language;
use source::Source;
use std::thread::JoinHandle;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

/// Un error con todas sus causas, para Diagnóstico: lo leerá una persona, y aquí no se sabe en qué idioma. De los de
/// Windows, solo el código, como en [`reason`]. En el registro va entero: `{error:#}`.
fn explain(error: &anyhow::Error) -> Both {
    let causes: Vec<Both> = error
        .chain()
        .map(|cause| {
            if let Some(windows) = cause.downcast_ref::<windows::core::Error>() {
                let code = windows.code().to_string();
                both(code.clone(), code)
            } else if let Some(windows) = cause.downcast_ref::<std::io::Error>() {
                reason(windows)
            } else {
                both(format!("{cause}"), format!("{cause:+}"))
            }
        })
        .collect();
    let joined = |language| causes.iter().map(|cause| cause.text(language)).collect::<Vec<_>>().join(": ");
    both(joined(Language::Es), joined(Language::En))
}

/// Lo que cambia la escalera de codificadores de siempre.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoOptions {
    /// Los que ya tiraron al agente, según el servicio: ni se prueban.
    pub avoid: Vec<(Via, Codec)>,
    /// Solo por aquí, para desarrollo.
    pub only: Option<Via>,
    /// Con el Direct3D por software de Windows, como un PC sin tarjeta gráfica útil. Para desarrollo, y solo con
    /// imágenes sintéticas.
    pub warp: bool,
    /// Una avería a propósito, para las pruebas.
    pub sabotage: Option<Sabotage>,
}

/// Ese codificador falla tras unos cuantos cuadros buenos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sabotage {
    pub via: Via,
    pub after: u32,
    /// En lugar de dar un error, se queda sin contestar.
    pub hangs: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoCommand {
    /// Empieza a transmitir, cambia de parámetros o recibe a otro espectador:
    /// siempre responde con el estado completo y un cuadro clave.
    Start(EncodeParams),
    Stop,
    Bitrate(u32),
    Keyframe,
    /// El receptor no tiene estos cuadros.
    Invalidate {
        first: u32,
        last: u32,
    },
    Exit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VideoOutput {
    /// Qué se transmite y de qué zona del escritorio virtual sale.
    Info(StreamInfo, SurfaceRect),
    Packet(VideoPacket),
    /// `pos` es donde apunta el cursor, no la esquina de su dibujo.
    Cursor {
        pos: Point,
        visible: bool,
        shape: u32,
    },
    /// Se envía una vez por forma; después solo se cita su número.
    Shape(CursorShape),
    Monitors(Vec<MonitorInfo>),
    Desktop(DesktopState),
    Stats(EncoderStats),
    /// No hay imagen, y por qué. Se sigue intentando.
    NoPicture {
        why: NoPicture,
        text: Both,
    },
    /// Lo que puede este PC. La primera sale nada más empezar, y siempre antes de probar otro codificador: si
    /// su controlador tira el proceso, se sabe cuál fue.
    Ability(VideoAbility),
}

/// Por dónde pasó un cuadro y cuándo, en microsegundos del reloj monótono.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameTrace {
    /// La imagen no había cambiado: se repitió para afinarla o a petición.
    pub repeated: bool,
    pub keyframe: bool,
    pub bytes: usize,
    pub qp: u32,
    /// Windows la mostró en pantalla.
    pub presented_us: u64,
    /// Windows la entregó a la captura.
    pub delivered_us: u64,
    /// Conversión encargada a la GPU.
    pub converted_us: u64,
    /// Le llegó el turno y empezó a codificarse.
    pub started_us: u64,
    pub encoded_us: u64,
}

pub struct VideoPipeline {
    commands: Sender<VideoCommand>,
    thread: Option<JoinHandle<()>>,
}

impl VideoPipeline {
    /// `sink` se llama desde el hilo de video y debe volver enseguida.
    pub fn spawn(
        options: VideoOptions,
        source: impl FnOnce() -> Box<dyn Source> + Send + 'static,
        sink: impl FnMut(VideoOutput) + Send + 'static,
    ) -> Self {
        Self::traced(options, source, sink, |_| {})
    }

    /// Además cuenta los tiempos de cada cuadro, para medir.
    pub fn traced(
        options: VideoOptions,
        source: impl FnOnce() -> Box<dyn Source> + Send + 'static,
        sink: impl FnMut(VideoOutput) + Send + 'static,
        trace: impl FnMut(FrameTrace) + Send + 'static,
    ) -> Self {
        let (commands, inbox) = unbounded();
        let run = move || {
            unsafe {
                // Sin esto Windows da medidas escaladas y niega la captura.
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                // Pasa casi todo el tiempo esperando, y al despertar cada
                // milisegundo cuenta.
                if let Err(error) = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) {
                    log::debug!("sin prioridad para el hilo de video: {error}");
                }
            }
            Engine::new(options, source(), Box::new(sink), Box::new(trace)).run(&inbox);
        };
        let thread = std::thread::Builder::new()
            .name("video".into())
            .spawn(run)
            .expect("Windows no pudo crear el hilo de video");
        Self { commands, thread: Some(thread) }
    }

    /// Nunca bloquea.
    pub fn send(&self, command: VideoCommand) {
        // Solo falla si el hilo ya terminó, y entonces no hay nada que hacer.
        let _ = self.commands.send(command);
    }
}

impl Drop for VideoPipeline {
    /// Espera a que el hilo libere la captura y la GPU.
    fn drop(&mut self) {
        self.send(VideoCommand::Exit);
        if let Some(thread) = self.thread.take() {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};
    use std::io;
    use windows::Win32::Foundation::E_ACCESSDENIED;

    /// Pasa por varias manos, y cada una añade lo que estaba haciendo.
    #[test]
    fn un_fallo_se_cuenta_entero_en_los_dos_idiomas() {
        let windows = windows::core::Error::from(E_ACCESSDENIED);
        let inside = Err::<(), _>(windows).context(both("no se pudo abrir", "couldn't open it"));
        let error = inside.context(both(format!("pantalla {}", 2), format!("screen {}", 2))).unwrap_err();
        let told = explain(&error);
        assert_eq!(told.text(Language::Es), "pantalla 2: no se pudo abrir: 0x80070005");
        assert_eq!(told.text(Language::En), "screen 2: couldn't open it: 0x80070005");
        // Lo que explica Windows, en su idioma, queda para el registro.
        assert!(format!("{error:#}").len() > told.text(Language::Es).len(), "{error:#}");

        let told = explain(&anyhow!(both("ya no está", "it's gone")).context("NVENC"));
        assert_eq!(
            (told.text(Language::Es), told.text(Language::En)),
            ("NVENC: ya no está", "NVENC: it's gone")
        );
        let told = explain(&anyhow!(encoder::Hung).context("NVENC"));
        assert_eq!(told.text(Language::En), "NVENC: the encoder isn't responding");
        let told = explain(&anyhow!(io::Error::from_raw_os_error(5)).context(both("al abrir", "opening")));
        assert_eq!(
            (told.text(Language::Es), told.text(Language::En)),
            ("al abrir: error 5", "opening: error 5")
        );
    }
}
