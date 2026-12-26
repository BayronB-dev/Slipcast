//! El bucle de video: órdenes, captura, ritmo y codificación en un solo hilo.

use super::convert::{self, Converter};
use super::cursor::{to_point, CursorTracker};
use super::encoder::{self, EncoderConfig, Frame, Ladder, Limits, MissingComponent, VideoEncoder};
use super::gpu::Gpu;
use super::pacer::{Pacer, Shot};
use super::screens::Place;
use super::source::{Source, Surface, Trouble, Update};
use super::{explain, FrameTrace, VideoCommand, VideoOptions, VideoOutput};
use anyhow::{anyhow, Context};
use crossbeam_channel::{Receiver, RecvTimeoutError, TryRecvError};
use mirror_core::clock::mono_us;
use mirror_proto::ipc::{EncodeParams, EncoderStats, VideoAbility, VideoPacket, VideoStep};
use mirror_proto::language::{both, Both};
use mirror_proto::session::{DesktopState, MonitorInfo, NoPicture, StreamInfo, StreamKind};
use std::time::{Duration, Instant};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

/// Los cuadros por segundo los pide el otro equipo.
const MIN_FPS: u8 = 10;
const MAX_FPS: u8 = 240;
/// Cada cuánto se atienden las órdenes si no pasa nada en la pantalla.
const POLL_US: u64 = 8_000;
const RETRY_US: u64 = 50_000;
/// Reintentos seguidos antes de espaciarlos: abrir de nuevo cuesta CPU.
const EAGER_RETRIES: u32 = 100;
const PATIENT_RETRY_US: u64 = 200_000;
/// Sin ningún codificador que funcione, cada vuelta los prueba todos.
const ENCODERS_RETRY_US: u64 = 1_000_000;
/// Al cambiar de modo, Windows no deja capturar durante un instante. Tras estos intentos, un segundo, ya no es
/// eso.
const OTHER_GPU_RETRIES: u32 = 20;
/// Lo que casi siempre se arregla abriendo otra vez, si dura esto ya es una avería. Bastante menos de lo que espera
/// el servicio a un agente que no manda nada.
const PASSING_US: u64 = 2_000_000;
/// Sin nadie mirando, cada cuánto se comprueba si lo preparado sigue sirviendo: al arrancar Windows puede que el
/// controlador aún no estuviera, y después han podido cambiarlo, o cambiar de monitor.
const SECOND_LOOK: Duration = Duration::from_secs(60);
const HOUSEKEEPING_US: u64 = 1_000_000;
/// Si pasado este tiempo siguen reclamando lo mismo, la respuesta también se
/// perdió. Mayor que cualquier ida y vuelta razonable.
const ANSWER_PATIENCE_US: u64 = 400_000;
const REPORT_EVERY_US: u64 = 5_000_000;
/// Con la pantalla quieta durante este tiempo, la GPU puede volver a descansar.
const REST_AFTER_US: u64 = 10_000_000;

type Sink = Box<dyn FnMut(VideoOutput)>;
type Tracer = Box<dyn FnMut(FrameTrace)>;

pub(super) struct Engine {
    options: VideoOptions,
    source: Box<dyn Source>,
    sink: Sink,
    tracer: Tracer,
    /// Tiempos de la última imagen convertida.
    trace: FrameTrace,
    /// Lo que hay que transmitir; `None` si nadie mira.
    wanted: Option<EncodeParams>,
    awake: Option<Awake>,
    // El orden importa al destruir: lo que usa la GPU va antes que la GPU.
    stage: Option<Stage>,
    gpu: Option<Gpu>,

    /// Los codificadores de esa tarjeta.
    ladder: Ladder,
    /// El que está en marcha, o el último que lo estuvo.
    using: Option<VideoStep>,
    /// Lo último que se contó de lo que puede este PC.
    ability: Option<VideoAbility>,
    /// No puede mostrar su pantalla, y esperar no lo arregla.
    unable: bool,
    spending: Spending,
    /// Qué parte de la imagen pudo cambiar desde el último cuadro.
    changed: f32,

    open: bool,
    /// Lo último que se abrió para quien está mirando.
    surface: Option<Surface>,
    retry_us: u64,
    /// Fallos seguidos sin que salga una imagen nueva, y cuándo empezaron.
    failures: u32,
    failing_since_us: u64,
    /// Hasta cuándo pedir a la GPU que no baje sus relojes.
    boost_until_us: Option<u64>,
    reported: Option<(NoPicture, Both, u64)>,

    pacer: Pacer,
    /// Número del próximo cuadro. Los de 32 bits que viajan son su parte baja.
    next_frame: u64,
    keys: KeyBudget,
    key_wanted: bool,
    /// El receptor acaba de llegar o perdió todas las referencias: hasta la próxima
    /// clave no puede mostrar nada de lo que se le envíe, así que no se la hace esperar.
    stranded: bool,
    /// Primer cuadro que el receptor no tiene, pendiente de responder.
    recovering: Option<u64>,
    answer: Option<Answer>,

    cursor: CursorTracker,
    monitors: Vec<MonitorInfo>,
    desktop: Option<DesktopState>,
    meter: Meter,
    housekeeping_us: u64,
}

/// Lo que depende del tamaño y del codificador.
struct Stage {
    surface: Surface,
    /// Lo que se pidió y lo que se da, que puede ser menos.
    params: EncodeParams,
    step: VideoStep,
    size: (u32, u32),
    fps: u32,
    /// El codificador ya dio algún cuadro.
    started: bool,
    // El codificador lee la textura del convertidor: se destruye primero.
    encoder: Box<dyn VideoEncoder>,
    converter: Converter,
}

/// Último cuadro clave o de recuperación. No se apoya en `first` ni en los que le
/// siguieron, así que quien lo reciba ya no echa de menos ninguno de ellos.
struct Answer {
    first: u64,
    frame: u64,
    at_us: u64,
}

fn no_card() -> Both {
    both("sin tarjeta gráfica", "no graphics card")
}

impl Engine {
    pub fn new(options: VideoOptions, source: Box<dyn Source>, sink: Sink, tracer: Tracer) -> Self {
        Self {
            options,
            source,
            sink,
            tracer,
            trace: FrameTrace::default(),
            wanted: None,
            awake: None,
            stage: None,
            gpu: None,
            ladder: Ladder::default(),
            using: None,
            ability: None,
            unable: false,
            spending: Spending::default(),
            changed: 0.0,
            open: false,
            surface: None,
            retry_us: 0,
            failures: 0,
            failing_since_us: 0,
            boost_until_us: None,
            reported: None,
            pacer: Pacer::new(60, 16_667),
            // 250 por segundo, más deprisa que cualquier transmisión: si el agente
            // se reinicia, los números nuevos siguen siendo mayores.
            next_frame: mono_us() / 4_000,
            keys: KeyBudget::default(),
            key_wanted: false,
            stranded: false,
            recovering: None,
            answer: None,
            cursor: CursorTracker::default(),
            monitors: Vec::new(),
            desktop: None,
            meter: Meter::default(),
            housekeeping_us: 0,
        }
    }

    pub fn run(mut self, commands: &Receiver<VideoCommand>) {
        self.warm_up();
        loop {
            // Sin nadie mirando, el hilo duerme hasta la próxima orden.
            if self.wanted.is_none() {
                match commands.recv_timeout(SECOND_LOOK) {
                    Ok(command) if self.obey(command) => {}
                    Err(RecvTimeoutError::Timeout) => {
                        if self.unable || self.source.outdated() {
                            self.warm_up();
                        }
                    }
                    _ => return,
                }
                continue;
            }
            match commands.try_recv() {
                Ok(command) if self.obey(command) => continue,
                Err(TryRecvError::Empty) => {}
                _ => return,
            }
            if let Some(wait) = self.step() {
                match commands.recv_timeout(wait) {
                    Ok(command) if self.obey(command) => {}
                    Err(RecvTimeoutError::Timeout) => {}
                    _ => return,
                }
            }
        }
    }

    /// Lo que tarda la primera vez (dispositivo, controlador, sombreadores) se
    /// hace al arrancar y no cuando alguien se conecta. Lo que falla, también.
    fn warm_up(&mut self) {
        match self.prepare() {
            Ok(able) => {
                self.unable &= !able;
                self.tell_ability();
            }
            Err(Trouble::Failed(error)) => log::warn!("no se pudo preparar el video: {error:#}"),
            Err(trouble) => self.fail(trouble),
        }
        self.interrupt();
        self.retry_us = 0;
        self.failures = 0;
    }

    /// Devuelve `false` si la pantalla no se deja capturar con su propia tarjeta.
    fn prepare(&mut self) -> Result<bool, Trouble> {
        const SIZE: (u32, u32) = (320, 180);
        convert::warm_up()?;
        self.ladder.forgive();
        let place = self.place(0)?;
        self.use_gpu(place)?;
        let gpu = self.gpu.as_ref().with_context(no_card)?;
        let converter = Converter::new(gpu, SIZE, Default::default(), SIZE)?;
        loop {
            let (step, _) = self.ladder.first().ok_or(Trouble::NoEncoder)?;
            self.announce(step);
            let gpu = self.gpu.as_ref().with_context(no_card)?;
            let config = EncoderConfig {
                codec: step.codec,
                width: SIZE.0,
                height: SIZE.1,
                fps: 60,
                bitrate_bps: 1_000_000,
                quality: Default::default(),
            };
            let tried = encoder::open(step, gpu, converter.output(), config, self.options.sabotage)
                .and_then(|mut encoder| encoder.encode(Frame { stamp: 0, keyframe: true, changed: 1.0 }));
            let Err(error) = tried else { break };
            if gpu.is_lost() {
                self.ladder.lost_card(step, Instant::now());
                return Err(error.into());
            }
            self.blame(step, error, false);
        }
        let gpu = self.gpu.as_ref().with_context(no_card)?;
        gpu.boost_clocks(false);
        let opened = self.source.open(gpu, 0);
        if let Err(trouble) = &opened {
            log::debug!("la pantalla todavía no se puede capturar: {trouble:?}");
        }
        self.source.desktop();
        Ok(!matches!(opened, Err(Trouble::OtherGpu(_))))
    }

    /// La tarjeta de la pantalla pedida.
    fn place(&mut self, monitor: u8) -> anyhow::Result<Place> {
        let place = self.source.place(monitor)?;
        if self.options.warp {
            return Place::warp();
        }
        Ok(place)
    }

    fn use_gpu(&mut self, place: Place) -> anyhow::Result<()> {
        if self.gpu.as_ref().is_some_and(|gpu| gpu.place == place && !gpu.is_lost()) {
            return Ok(());
        }
        self.interrupt();
        self.stage = None;
        self.boost_until_us = None;
        self.gpu = None;
        self.gpu = Some(Gpu::open_on(place)?);
        if !self.ladder.is_of(place) {
            self.ladder = Ladder::new(place, &self.options);
        }
        Ok(())
    }

    /// Devuelve `false` si hay que terminar.
    fn obey(&mut self, command: VideoCommand) -> bool {
        match command {
            VideoCommand::Start(params) => self.start(params),
            VideoCommand::Stop => self.stop(),
            VideoCommand::Bitrate(bps) => self.set_bitrate(bps),
            VideoCommand::Keyframe => self.key_wanted = true,
            VideoCommand::Invalidate { first, last } => self.lost(first, last),
            VideoCommand::Exit => return false,
        }
        true
    }

    /// También sirve para cambiar de parámetros, o para que empiece a mirar
    /// alguien más: siempre anuncia el estado completo y manda un cuadro clave.
    fn start(&mut self, params: EncodeParams) {
        let params = EncodeParams { fps: params.fps.clamp(MIN_FPS, MAX_FPS), ..params };
        self.wanted = Some(params);
        self.awake.get_or_insert_with(Awake::begin);
        self.retry_us = 0;
        self.failures = 0;
        self.reported = None;
        // La tasa se cambia sobre la marcha y el sonido no pasa por aquí. Y si lo que cambia no da para otro
        // video, porque aquí no se llega a tanto, tampoco hay que empezar de nuevo.
        let chosen = self.ladder.pick(params.codec);
        match &mut self.stage {
            Some(stage) if chosen.is_some_and(|(step, limits)| stage.gives(&params, step, limits)) => {
                stage.params = params;
            }
            Some(_) => {
                self.interrupt();
                self.stage = None;
            }
            None => {}
        }
        self.set_bitrate(params.bitrate_bps);

        self.key_wanted = true;
        self.stranded = true;
        self.monitors.clear();
        self.desktop = None;
        self.cursor.forget_viewer();
        if let Some(shape) = self.cursor.current_shape().cloned() {
            self.tell(VideoOutput::Shape(shape));
        }
        self.tell_surroundings();
        self.tell_info();
    }

    fn stop(&mut self) {
        self.wanted = None;
        self.interrupt();
        self.stage = None;
        self.surface = None;
        self.rest();
        if let Some(gpu) = &self.gpu {
            gpu.trim();
        }
        self.awake = None;
        self.cursor = CursorTracker::default();
        self.key_wanted = false;
        self.stranded = false;
        self.recovering = None;
        self.meter = Meter::default();
        // Con nadie mirando, lo que falló se puede volver a probar sin que se note.
        if self.ladder.forgive() {
            self.warm_up();
        }
    }

    fn set_bitrate(&mut self, bps: u32) {
        if let Some(params) = &mut self.wanted {
            params.bitrate_bps = bps;
        }
        let Some(stage) = &mut self.stage else { return };
        if let Err(error) = stage.encoder.set_bitrate(bps) {
            let step = stage.step;
            self.blame(step, error, true);
        }
    }

    /// El receptor no tiene los cuadros `first..=last`, ni puede usar los que
    /// vinieron después.
    fn lost(&mut self, first: u32, last: u32) {
        let Some(stage) = &mut self.stage else { return };
        let newest = self.next_frame.wrapping_sub(1);
        let age = |frame: u32| (newest as u32).wrapping_sub(frame) as i32;
        if age(first) < 0 {
            // Todavía no se ha enviado: no puede haberse perdido.
            return;
        }
        let first = newest.saturating_sub(age(first) as u64);
        let last = newest.saturating_sub(age(last).max(0) as u64);
        let answered = self.answer.as_ref().is_some_and(|answer| {
            first >= answer.first && last < answer.frame && mono_us() < answer.at_us + ANSWER_PATIENCE_US
        });
        if answered {
            // El aviso y la respuesta se cruzaron por el camino.
            return;
        }
        let repaired = stage.encoder.invalidate(first).unwrap_or_else(|error| {
            log::warn!("no se pudo invalidar la referencia: {error:#}");
            false
        });
        if repaired {
            self.recovering = Some(self.recovering.map_or(first, |earlier| earlier.min(first)));
        } else {
            self.key_wanted = true;
            self.stranded = true;
        }
        self.pacer.hurry();
    }

    /// Una vuelta del bucle. Si no hay captura, devuelve cuánto esperar.
    fn step(&mut self) -> Option<Duration> {
        if !self.open && mono_us() >= self.retry_us {
            if let Err(trouble) = self.open() {
                self.fail(trouble);
            }
        }
        if !self.open {
            // Lo último que se vio sigue sirviendo a quien pida un cuadro clave.
            self.encode_if_due();
            // Sin etapa no hay nada que repetir: el plazo que quedó en el ritmo ya
            // venció, nadie lo atiende y el bucle giraría sin pausa.
            let repeat = self.stage.as_ref().and_then(|_| self.pacer.deadline_us());
            let until = self.retry_us.min(repeat.unwrap_or(u64::MAX));
            return Some(Duration::from_micros(until.saturating_sub(mono_us()).min(PATIENT_RETRY_US)));
        }

        let now = mono_us();
        let wait = self.wake_us(now).saturating_sub(now).min(POLL_US);
        match self.source.next(Duration::from_micros(wait)) {
            Ok(update) => {
                if let Err(error) = self.absorb(update) {
                    self.fail(error.into());
                    return None;
                }
            }
            Err(trouble) => {
                self.fail(trouble);
                return None;
            }
        }
        self.tell_cursor();
        self.encode_if_due();
        self.keep_house();
        None
    }

    fn wake_us(&self, now: u64) -> u64 {
        // Si la clave ya se puede enviar, quien manda es el ritmo: sin una imagen
        // todavía, despertar por ella haría girar el bucle sin pausa.
        let key = Some(self.keys.ready_us()).filter(|ready| self.key_wanted && *ready > now);
        [self.pacer.deadline_us(), self.cursor.deadline_us(), key]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(u64::MAX)
    }

    fn open(&mut self) -> Result<(), Trouble> {
        let params = self.wanted.ok_or(Trouble::Lost)?;
        let place = self.place(params.monitor)?;
        self.use_gpu(place)?;
        let gpu = self.gpu.as_ref().with_context(no_card)?;
        let surface = self.source.open(gpu, params.monitor)?;
        self.open = true;
        if self.surface.replace(surface).is_some_and(|last| last != surface) {
            // Al cambiar de modo la tarjeta se para un momento, y a su codificador se le dio por colgado sin estarlo.
            self.ladder.forgive();
        }

        let known = self.stage.as_ref().map(|stage| stage.surface);
        let best = self.ladder.pick(params.codec).map(|(step, _)| step);
        let serves = |stage: &Stage| {
            (stage.surface.seen_size(), stage.surface.rotation) == (surface.seen_size(), surface.rotation)
                && Some(stage.step) == best
        };
        if !self.stage.as_ref().is_some_and(serves) {
            self.stage = None;
            if !self.build(surface, params)? {
                return Ok(());
            }
        }
        if let Some(stage) = self.stage.as_mut().filter(|_| known != Some(surface)) {
            stage.surface = surface;
            self.pacer = Pacer::new(stage.fps, surface.refresh_us);
            self.tell_info();
        }
        self.tell_surroundings();
        Ok(())
    }

    /// Abre el mejor codificador que quede. `false` si falló: ya está todo dispuesto para probar otra vez.
    fn build(&mut self, surface: Surface, params: EncodeParams) -> Result<bool, Trouble> {
        let (step, limits) = self.ladder.pick(params.codec).ok_or(Trouble::NoEncoder)?;
        self.announce(step);
        let gpu = self.gpu.as_ref().with_context(no_card)?;
        let size = limits.fit(surface.seen_size(), &params);
        let fps = (params.fps as u32).min(limits.fps);
        let converter = Converter::new(gpu, surface.texture_size(), surface.rotation, size)?;
        let config = EncoderConfig {
            codec: step.codec,
            width: size.0,
            height: size.1,
            fps,
            bitrate_bps: params.bitrate_bps,
            quality: params.quality,
        };
        match encoder::open(step, gpu, converter.output(), config, self.options.sabotage) {
            Ok(encoder) => {
                log::info!(
                    "video: {} de {}x{} a {fps}, con {}",
                    step.name(),
                    size.0,
                    size.1,
                    encoder.describe()
                );
                self.stage =
                    Some(Stage { surface, params, step, size, fps, started: false, encoder, converter });
                self.spending = Spending::default();
                Ok(true)
            }
            Err(error) => {
                if self.ladder.shrink(step, size) {
                    log::warn!("video: {} no puede con {}x{}: {error:#}", step.name(), size.0, size.1);
                    self.begin_again();
                } else {
                    self.blame(step, error, false);
                }
                Ok(false)
            }
        }
    }

    /// Ese codificador falló: se apunta y se sigue enseguida, con él o con el siguiente. Si lo que se perdió es la
    /// tarjeta, es una avería como otra cualquiera.
    fn blame(&mut self, step: VideoStep, error: anyhow::Error, started: bool) {
        log::warn!("video: falló {}: {error:#}", step.name());
        if self.gpu.as_ref().is_some_and(Gpu::is_lost) {
            self.ladder.lost_card(step, Instant::now());
            return self.fail(Trouble::Failed(error));
        }
        self.begin_again();
        self.ladder.failed(step, &error, started);
        // Si no queda ninguno, antes hay que decir por qué: ver [`Self::report`].
        if self.ladder.first().is_some() {
            self.tell_ability();
        }
    }

    fn begin_again(&mut self) {
        self.interrupt();
        self.stage = None;
        self.retry_us = 0;
    }

    /// Lo que se va a usar se cuenta antes de probarlo: ver [`VideoOutput::Ability`].
    fn announce(&mut self, step: VideoStep) {
        self.using = Some(step);
        self.tell_ability();
    }

    /// Deja de capturar, pero conserva el codificador con la última imagen.
    fn interrupt(&mut self) {
        self.open = false;
        self.source.close();
    }

    fn fail(&mut self, trouble: Trouble) {
        self.interrupt();
        let now = mono_us();
        if self.failures == 0 {
            self.failing_since_us = now;
        }
        // Un cambio de escritorio se resuelve casi siempre a la primera.
        self.retry_us = now
            + match self.failures {
                _ if matches!(trouble, Trouble::NoEncoder) => ENCODERS_RETRY_US,
                0 if matches!(trouble, Trouble::Lost) => 0,
                ..EAGER_RETRIES => RETRY_US,
                _ => PATIENT_RETRY_US,
            };
        self.failures = self.failures.saturating_add(1);
        let lasts = now >= self.failing_since_us + PASSING_US;
        // Repetir lo último que se vio mantiene viva la transmisión, y a la larga haría creer que sigue llegando imagen.
        // Lo prohibido es distinto: el celular sabe que hay delante algo que no se puede enseñar.
        if lasts && !matches!(trouble, Trouble::Denied) {
            // Uno sin estrenar no tiene nada que repetir, y abrirlo en cada intento costaría.
            self.stage.take_if(|stage| stage.started);
        }
        match trouble {
            Trouble::Lost => {
                if lasts {
                    let text = both(
                        "Windows corta la captura cada vez que se abre",
                        "Windows ends the capture every time it starts",
                    );
                    self.report(NoPicture::Broken, anyhow!(text));
                }
            }
            Trouble::Denied => {
                self.tell_surroundings();
                if lasts {
                    let text = both(
                        "Windows no da permiso para ver la pantalla",
                        "Windows doesn't allow viewing the screen",
                    );
                    self.report(NoPicture::Broken, anyhow!(text));
                }
            }
            Trouble::NoScreen => {
                // Pide a Windows que encienda la pantalla, por si solo dormía.
                unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) };
                let text = both("no hay ninguna pantalla encendida", "no screen is turned on");
                self.report(NoPicture::NoScreen, anyhow!(text));
            }
            Trouble::OtherGpu(error) => {
                if self.failures > OTHER_GPU_RETRIES {
                    self.stage = None;
                    self.report(NoPicture::OtherGpu, error);
                }
            }
            Trouble::NoEncoder => {
                let why = self.ladder.why();
                let error = match why {
                    NoPicture::MissingComponent => anyhow!(MissingComponent),
                    _ => anyhow!(both("ningún codificador funciona", "no encoder works")),
                };
                self.report(why, error);
                self.ladder.forgive();
            }
            Trouble::Failed(error) => {
                self.stage = None;
                self.report(NoPicture::Broken, error);
            }
        }
    }

    /// Primero el motivo y después, si es para largo, que este PC no puede.
    fn report(&mut self, why: NoPicture, error: anyhow::Error) {
        let (now, text) = (mono_us(), explain(&error));
        let repeated = self
            .reported
            .as_ref()
            .is_some_and(|(last, detail, at)| (*last, detail) == (why, &text) && now < at + REPORT_EVERY_US);
        if !repeated {
            log::warn!("video: {error:#}");
            self.reported = Some((why, text.clone(), now));
            self.tell(VideoOutput::NoPicture { why, text });
        }
        if why.lasting() {
            self.unable = true;
            self.tell_ability();
        }
    }

    fn absorb(&mut self, update: Update) -> anyhow::Result<()> {
        if let Some(shape) = update.shape.and_then(|shape| self.cursor.shape(shape)) {
            self.tell(VideoOutput::Shape(shape));
        }
        let (Some(stage), Some(gpu)) = (&mut self.stage, &self.gpu) else { return Ok(()) };
        if let Some(pointer) = update.pointer {
            let (width, height) = stage.surface.seen_size();
            self.cursor.moved(to_point(pointer.x, pointer.y, width, height), pointer.visible);
        }
        if let Some(image) = update.image {
            self.trace.presented_us = image.presented_us;
            self.trace.delivered_us = mono_us();
            stage.converter.convert(gpu, &image.texture)?;
            self.trace.converted_us = mono_us();
            self.changed = (self.changed + image.changed).min(1.0);
            self.pacer.presented(image.presented_us);
        }
        Ok(())
    }

    fn encode_if_due(&mut self) {
        let Some(stage) = &mut self.stage else { return };
        let now = mono_us();
        let keyframe = self.key_wanted && (self.stranded || self.keys.ready_us() <= now);
        if keyframe {
            self.pacer.hurry();
        }
        let Some(shot) = self.pacer.poll(now) else { return };
        let frame = self.next_frame;
        let step = stage.step;
        let changed = std::mem::take(&mut self.changed);
        let encoded = match stage.encoder.encode(Frame { stamp: frame, keyframe, changed }) {
            Ok(encoded) => encoded,
            Err(error) => {
                let started = stage.started;
                return self.blame(step, error, started);
            }
        };
        stage.started = true;
        let encoded_us = mono_us();
        self.next_frame += 1;
        self.pacer.encoded(encoded.sharp);

        let recovered = self.recovering.take();
        if encoded.keyframe {
            self.keys.spend(now);
            self.key_wanted = false;
            self.stranded = false;
            self.answer = Some(Answer { first: 0, frame, at_us: now });
        } else if let Some(first) = recovered {
            self.answer = Some(Answer { first, frame, at_us: now });
        }
        let capture_us = match shot {
            Shot::Fresh { presented_us } => {
                self.meter.delay(encoded_us.saturating_sub(presented_us));
                presented_us
            }
            // La pantalla sigue igual en este instante.
            Shot::Repeat => now,
        };
        self.meter.frame(encoded.data.len());
        (self.tracer)(FrameTrace {
            repeated: shot == Shot::Repeat,
            keyframe: encoded.keyframe,
            bytes: encoded.data.len(),
            qp: encoded.qp,
            started_us: now,
            encoded_us,
            ..self.trace
        });
        let allowed = self.wanted.map_or(0, |params| encoder::clamp_bitrate(params.bitrate_bps));
        let overspent = self.spending.add(now, encoded.data.len(), allowed);
        let packet = VideoPacket {
            frame_id: frame as u32,
            codec: step.codec,
            keyframe: encoded.keyframe,
            recovery: recovered.is_some() && !encoded.keyframe,
            capture_us,
            encoded_us,
            data: encoded.data,
        };
        self.tell(VideoOutput::Packet(packet));
        if std::mem::take(&mut self.unable) {
            self.tell_ability();
        }
        if matches!(shot, Shot::Fresh { .. }) {
            self.failures = 0;
            self.exert(now);
        }
        if overspent && self.ladder.overspends(step) {
            log::warn!("video: {} no respeta la tasa: se le reparte de otra manera", step.name());
            self.begin_again();
        }
    }

    /// Mantiene la GPU a pleno rendimiento mientras hay movimiento.
    fn exert(&mut self, now: u64) {
        if self.boost_until_us.replace(now + REST_AFTER_US).is_none() {
            if let Some(gpu) = &self.gpu {
                gpu.boost_clocks(true);
            }
        }
    }

    fn rest(&mut self) {
        if self.boost_until_us.take().is_some() {
            if let Some(gpu) = &self.gpu {
                gpu.boost_clocks(false);
            }
        }
    }

    fn keep_house(&mut self) {
        let now = mono_us();
        if now < self.housekeeping_us {
            return;
        }
        self.housekeeping_us = now + HOUSEKEEPING_US;
        if self.boost_until_us.is_some_and(|until| until <= now) {
            self.rest();
        }
        if let Some(stats) = self.meter.read(now) {
            self.tell(VideoOutput::Stats(stats));
        }
        if self.source.outdated() {
            // Conectaron o cambiaron una pantalla: puede que ahora esté la pedida.
            self.interrupt();
            return;
        }
        self.tell_surroundings();
    }

    fn tell(&mut self, output: VideoOutput) {
        (self.sink)(output);
    }

    fn tell_ability(&mut self) {
        let Some(gpu) = &self.gpu else { return };
        let limits = self.ladder.first().map(|(_, limits)| limits);
        let ability = VideoAbility {
            codecs: if self.unable { Vec::new() } else { self.ladder.codecs() },
            max_fps: limits.map_or(0, |limits| limits.fps as u8),
            max_side: limits.map_or(0, |limits| limits.size.0.max(limits.size.1) as u16),
            gpu: gpu.card.name.clone(),
            driver: gpu.card.driver.clone(),
            using: self.using,
        };
        if self.ability.as_ref() != Some(&ability) {
            self.ability = Some(ability.clone());
            self.tell(VideoOutput::Ability(ability));
        }
    }

    fn tell_info(&mut self) {
        let Some(stage) = &self.stage else { return };
        let info = StreamInfo {
            stream: StreamKind::PcScreen,
            codec: stage.step.codec,
            width: stage.size.0 as u16,
            height: stage.size.1 as u16,
            fps: stage.fps as u8,
            source_width: stage.surface.rect.width as u16,
            source_height: stage.surface.rect.height as u16,
            monitor: stage.surface.monitor,
        };
        let rect = stage.surface.rect;
        self.tell(VideoOutput::Info(info, rect));
    }

    /// Pantallas y estado del escritorio, solo si cambiaron.
    fn tell_surroundings(&mut self) {
        let monitors = self.source.monitors();
        if monitors != self.monitors {
            self.monitors.clone_from(&monitors);
            self.tell(VideoOutput::Monitors(monitors));
        }
        let desktop = self.source.desktop();
        if self.desktop != Some(desktop) {
            self.desktop = Some(desktop);
            self.tell(VideoOutput::Desktop(desktop));
        }
    }

    fn tell_cursor(&mut self) {
        if let Some((pos, visible, shape)) = self.cursor.due(mono_us()) {
            self.tell(VideoOutput::Cursor { pos, visible, shape });
        }
    }
}

impl Stage {
    /// Si ya da lo que se conseguiría empezando de nuevo con esos parámetros.
    fn gives(&self, params: &EncodeParams, step: VideoStep, limits: Limits) -> bool {
        self.step == step
            && self.fps == (params.fps as u32).min(limits.fps)
            && self.size == limits.fit(self.surface.seen_size(), params)
            && (self.params.monitor, self.params.quality) == (params.monitor, params.quality)
    }
}

/// Límite de las claves que pide el receptor: una por segundo de promedio, con margen
/// para las primeras, porque al conectar se pide una justo después de empezar. No
/// frena la que hace falta para ver algo: ver [`Engine::stranded`].
#[derive(Debug, Default)]
struct KeyBudget {
    /// Momento en que el presupuesto vuelve a estar completo.
    full_us: u64,
}

impl KeyBudget {
    const EVERY_US: u64 = 1_000_000;
    const BURST: u64 = 3;

    fn ready_us(&self) -> u64 {
        self.full_us.saturating_sub((Self::BURST - 1) * Self::EVERY_US)
    }

    /// También gastan las que nadie pidió, como la de un tamaño nuevo; el tope evita
    /// que varias seguidas dejen sin ninguna, durante segundos, a quien la necesite.
    fn spend(&mut self, now_us: u64) {
        let full_us = self.full_us.max(now_us) + Self::EVERY_US;
        self.full_us = full_us.min(now_us + Self::BURST * Self::EVERY_US);
    }
}

/// Vigila que no salga mucho más de lo que se pide.
#[derive(Debug, Default)]
struct Spending {
    since_us: u64,
    last_us: u64,
    bits: f64,
    allowed: f64,
}

impl Spending {
    const PERIOD_US: u64 = 3_000_000;
    const EXCESS: f64 = 1.5;

    /// `true` si en los últimos tres segundos salió más de vez y media lo pedido.
    fn add(&mut self, now_us: u64, bytes: usize, bitrate_bps: u32) -> bool {
        if self.since_us == 0 {
            (self.since_us, self.last_us) = (now_us, now_us);
        }
        self.bits += bytes as f64 * 8.0;
        self.allowed += bitrate_bps as f64 * now_us.saturating_sub(self.last_us) as f64 / 1e6;
        self.last_us = now_us;
        if now_us < self.since_us + Self::PERIOD_US {
            return false;
        }
        let period = std::mem::replace(self, Self { since_us: now_us, last_us: now_us, ..Self::default() });
        period.bits > period.allowed * Self::EXCESS
    }
}

/// Lo ocurrido desde la última lectura.
#[derive(Debug, Default)]
struct Meter {
    since_us: u64,
    frames: u32,
    bytes: usize,
    delays: Vec<u32>,
}

impl Meter {
    fn frame(&mut self, bytes: usize) {
        self.frames += 1;
        self.bytes += bytes;
    }

    fn delay(&mut self, delay_us: u64) {
        self.delays.push(delay_us.min(u32::MAX as u64) as u32);
    }

    fn read(&mut self, now_us: u64) -> Option<EncoderStats> {
        let mut period = std::mem::take(self);
        self.since_us = now_us;
        // La primera lectura no tiene con qué comparar.
        let elapsed = now_us.checked_sub(period.since_us).filter(|_| period.since_us > 0)?.max(1);
        period.delays.sort_unstable();
        let percentile = |p: usize| {
            period.delays.get(period.delays.len().saturating_sub(1) * p / 100).copied().unwrap_or(0)
        };
        Some(EncoderStats {
            fps: period.frames as f32 * 1e6 / elapsed as f32,
            bitrate_bps: (period.bytes as u64 * 8_000_000 / elapsed).min(u32::MAX as u64) as u32,
            encode_us_p50: percentile(50),
            encode_us_p95: percentile(95),
        })
    }
}

/// Mientras alguien mira: temporizadores finos y pantalla encendida. Es una
/// petición de este hilo y este proceso; al soltarla todo vuelve a su sitio.
struct Awake;

impl Awake {
    fn begin() -> Self {
        unsafe {
            timeBeginPeriod(1);
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        }
        Self
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
            timeEndPeriod(1);
        }
    }
}

windows::core::link!("winmm.dll" "system" fn timeBeginPeriod(period: u32) -> u32);
windows::core::link!("winmm.dll" "system" fn timeEndPeriod(period: u32) -> u32);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_claves_se_limitan_sin_retrasar_las_primeras() {
        let mut keys = KeyBudget::default();
        let start = 50_000_000;
        // Se pide sin parar durante diez segundos.
        let served: Vec<u64> = (start..start + 10_000_000)
            .step_by(1_000)
            .filter(|now| {
                let ready = keys.ready_us() <= *now;
                if ready {
                    keys.spend(*now);
                }
                ready
            })
            .collect();
        assert!(served[2] - start < 5_000, "las tres primeras salen al instante");
        assert!(
            served[2..].windows(2).all(|w| w[1] - w[0] >= 990_000),
            "y luego una por segundo: {served:?}"
        );
        assert!((11..=13).contains(&served.len()), "{}", served.len());
    }

    /// Una clave o un cambio de ventana se pasan un momento; no respetar la tasa es otra cosa.
    #[test]
    fn solo_se_pasa_quien_se_pasa_tres_segundos() {
        let run = |bytes: &dyn Fn(u64) -> usize| {
            let mut spending = Spending::default();
            (0..600u64)
                .filter(|i| spending.add(1_000 + i * 16_667, bytes(*i), 20_000_000))
                .collect::<Vec<_>>()
        };
        let share = 20_000_000 / 8 / 60;
        assert!(run(&|_| share).is_empty() && run(&|_| share * 14 / 10).is_empty());
        assert!(run(&|i| if i % 60 == 0 { share * 20 } else { share }).is_empty());
        assert_eq!(run(&|_| share * 2), [180, 360, 540]);
        // Quieta manda dos por segundo: lo que cuenta es el tiempo, no los cuadros.
        let mut idle = Spending::default();
        assert!((0..40u64).all(|i| !idle.add(1_000 + i * 500_000, share * 10, 20_000_000)));
    }

    #[test]
    fn el_medidor_resume_el_ultimo_periodo() {
        let mut meter = Meter::default();
        assert!(meter.read(1_000_000).is_none());
        for i in 1..=100u64 {
            meter.frame(1_250);
            meter.delay(i * 10);
        }
        let stats = meter.read(3_000_000).unwrap();
        assert_eq!((stats.fps, stats.bitrate_bps), (50.0, 500_000));
        assert_eq!((stats.encode_us_p50, stats.encode_us_p95), (500, 950));
        assert_eq!(meter.read(4_000_000).unwrap(), EncoderStats::default());
    }
}
