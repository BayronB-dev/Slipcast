//! El proceso que vive en la sesión del usuario: une la imagen, la entrada, el
//! portapapeles y el sonido con la tubería del servicio.

use super::audio::AudioCapture;
use super::clipboard::Clipboard;
use super::controls::{Control, Controls, CursorEcho, Injector, NotedInput};
use super::desktop;
use super::input::InputInjector;
use super::video::capture::Desktop;
use super::video::screens::monitors;
use super::video::source::Source;
use super::video::synthetic::{Scene, SyntheticSource};
use super::video::{VideoCommand, VideoOptions, VideoOutput, VideoPipeline};
use crate::ipc::{self, Sender};
use crate::journal;
use crate::service::power;
use crate::win;
use anyhow::Context;
use mirror_proto::ipc::{FromAgent, ToAgent};
use mirror_proto::signal::PowerAction;
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

/// Lo que tarda como mucho en irse.
const GOODBYE: Duration = Duration::from_secs(3);
/// Lo que se espera a que el servicio sepa qué codificador se va a probar.
const NOTICE: Duration = Duration::from_millis(100);

/// Lo que toca de verdad el equipo hay que pedirlo: sin nada, solo se anota.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub pipe: String,
    pub real_input: bool,
    pub real_clipboard: bool,
    /// Bloquear, apagar y reiniciar.
    pub real_power: bool,
    /// Un texto que se desplaza en lugar del escritorio, para pruebas.
    pub synthetic: bool,
    pub video: VideoOptions,
}

/// Atiende al servicio hasta que se despida o se corte la tubería.
pub fn run(options: &Options) -> anyhow::Result<()> {
    // Antes que nada: Windows solo lo acepta si aún no se ha usado ninguna ventana.
    if let Err(error) = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        log::warn!("no se pudo declarar la escala de las pantallas: {error}");
    }
    win::restrict_dll_search();
    win::raise_process_priority();

    let pipe = Arc::new(ipc::connect(&options.pipe).context("el servicio no responde")?);
    let service = Sender::spawn(pipe.clone(), "servicio")?;
    // Antes que lo demás: en cuanto arranca el video, un controlador puede tirar este proceso.
    service.send(&FromAgent::Ready {
        pid: std::process::id(),
        session: current_session(),
        monitors: monitors().unwrap_or_else(|error| {
            log::warn!("no se pueden ver las pantallas: {error:#}");
            Vec::new()
        }),
    });
    let mut agent = Agent::start(options, service)?;
    win::raise_priority(THREAD_PRIORITY_HIGHEST);
    match ipc::read_all(&pipe, |message| agent.obey(message)) {
        None => log::info!("el servicio pidió terminar"),
        Some(error) => log::info!("se cortó la conexión con el servicio: {error}"),
    }
    // Con el controlador de video colgado, soltarlo todo no volvería nunca.
    std::thread::spawn(|| {
        std::thread::sleep(GOODBYE);
        log::error!("no se pudo cerrar en orden");
        journal::finish();
        std::process::exit(1);
    });
    Ok(())
}

fn current_session() -> u32 {
    let mut session = 0;
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    session
}

// El orden importa al destruir: primero se suelta la entrada.
struct Agent {
    controls: Controls,
    video: VideoPipeline,
    sound: crossbeam_channel::Sender<bool>,
    clipboard: Option<Clipboard>,
    service: Sender<FromAgent>,
    real_power: bool,
}

impl Agent {
    fn start(options: &Options, service: Sender<FromAgent>) -> anyhow::Result<Self> {
        let told = service.clone();
        let echo = Arc::new(CursorEcho::new(move |cursor| _ = told.send(&FromAgent::Cursor(cursor))));
        let real_input = options.real_input;
        let injector = move || -> Box<dyn Injector> {
            if real_input {
                Box::new(InputInjector::new())
            } else {
                Box::new(NotedInput::default())
            }
        };
        let controls = Controls::spawn(injector, echo.clone())?;

        // Windows solo deja capturar una pantalla con su propia tarjeta: sin usarla, el escritorio no se puede ver.
        let synthetic = options.synthetic || options.video.warp;
        let source = move || -> Box<dyn Source> {
            if synthetic {
                let scene = Scene { scroll: 4, ..Scene::default() };
                Box::new(SyntheticSource::new(Arc::new(parking_lot::Mutex::new(scene))))
            } else {
                Box::new(Desktop::default())
            }
        };
        let (told, orders) = (service.clone(), controls.sender());
        let video = VideoPipeline::spawn(options.video.clone(), source, move |output| {
            let message = match output {
                // Si la tubería va atrasada se descarta el video en espera. El núcleo ve
                // el salto en la numeración y pide que el siguiente no dependa de él.
                VideoOutput::Packet(packet) => FromAgent::Video(packet),
                VideoOutput::Cursor { pos, visible, shape } => return echo.moved(pos, visible, shape),
                VideoOutput::Info(info, rect) => {
                    let _ = orders.send(Control::Surface(rect));
                    FromAgent::StreamInfo(info)
                }
                VideoOutput::Shape(shape) => FromAgent::CursorShape(shape),
                VideoOutput::Monitors(monitors) => FromAgent::Monitors(monitors),
                VideoOutput::Desktop(state) => FromAgent::Desktop(state),
                VideoOutput::Stats(stats) => FromAgent::Stats(stats),
                VideoOutput::NoPicture { why, text } => FromAgent::NoPicture { why, text },
                VideoOutput::Ability(ability) => {
                    told.send(&FromAgent::Ability(ability));
                    // Si el codificador que se va a probar tira el proceso, que ya haya salido.
                    told.flush(NOTICE);
                    return;
                }
            };
            told.send(&message);
        });

        let clipboard = options.real_clipboard.then(|| {
            let told = service.clone();
            Clipboard::spawn(move |text| _ = told.send(&FromAgent::Clipboard(text)))
        });
        let sound = sound_switch(service.clone())?;
        Ok(Self { controls, video, sound, clipboard, service, real_power: options.real_power })
    }

    /// Devuelve `false` si hay que terminar.
    fn obey(&mut self, message: ToAgent) -> bool {
        match message {
            ToAgent::Start(params) => {
                // Con la pantalla dormida no habría nada que capturar.
                self.controls.send(Control::Stir);
                self.video.send(VideoCommand::Start(params));
                let _ = self.sound.send(params.audio);
            }
            ToAgent::Stop => {
                self.video.send(VideoCommand::Stop);
                let _ = self.sound.send(false);
            }
            ToAgent::Bitrate { bps } => self.video.send(VideoCommand::Bitrate(bps)),
            ToAgent::Keyframe => self.video.send(VideoCommand::Keyframe),
            ToAgent::Invalidate { first, last } => self.video.send(VideoCommand::Invalidate { first, last }),
            ToAgent::Input(events) => self.controls.send(Control::Events(events)),
            ToAgent::Pointer(pointer) => self.controls.send(Control::Pointer(pointer)),
            ToAgent::ReleaseInput => self.controls.send(Control::Release),
            ToAgent::TypeText(text) => self.controls.send(Control::Text(text)),
            ToAgent::Clipboard(text) => match &self.clipboard {
                Some(clipboard) => clipboard.set(text),
                None => log::info!("portapapeles solo anotado: {} caracteres", text.chars().count()),
            },
            ToAgent::SetAudio(enabled) => _ = self.sound.send(enabled),
            ToAgent::Lock => self.power(PowerAction::Lock, false),
            ToAgent::Power { action, force } => self.power(action, force),
            ToAgent::Ping(n) => _ = self.service.send(&FromAgent::Pong(n)),
            ToAgent::Exit => return false,
        }
        true
    }

    fn power(&self, action: PowerAction, force: bool) {
        if !self.real_power {
            return log::info!("energía solo anotada: {action:?}");
        }
        let done = match action {
            PowerAction::Lock => desktop::lock(),
            PowerAction::Shutdown => power::shut_down_session(false, force),
            PowerAction::Restart => power::shut_down_session(true, force),
            // Suspender no depende de la sesión: lo hace el servicio.
            PowerAction::Suspend => return,
        };
        if let Err(error) = done {
            log::error!("Windows no aceptó {action:?}: {error}");
        }
    }
}

/// Enciende y apaga el sonido desde un hilo propio: abrir el dispositivo puede
/// tardar, y mientras tanto la entrada no espera.
fn sound_switch(service: Sender<FromAgent>) -> std::io::Result<crossbeam_channel::Sender<bool>> {
    let (wanted, orders) = crossbeam_channel::unbounded::<bool>();
    std::thread::Builder::new().name("sonido".into()).spawn(move || {
        let mut capture = None;
        while let Ok(order) = orders.recv() {
            let enabled = orders.try_iter().last().unwrap_or(order);
            if !enabled {
                capture = None;
            } else if capture.is_none() {
                let service = service.clone();
                match AudioCapture::start(move |packet| _ = service.send(&FromAgent::Audio(packet))) {
                    Ok(started) => capture = Some(started),
                    Err(error) => log::warn!("sin sonido: {error:#}"),
                }
            }
        }
    })?;
    Ok(wanted)
}
