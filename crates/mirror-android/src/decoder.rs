//! Pinta el video del PC: el cuadro entra en cuanto llega y, de lo que salga listo,
//! se muestra solo lo último.
//!
//! Aquí está lo que decide, sin nada de Android: MediaCodec queda detrás de [`Opener`] y
//! [`Decoder`], y la hora la pone quien llama, en microsegundos del reloj monótono.

use crate::contract::DecoderJson;
use crate::format::StreamFormat;
use crate::stats::{Mean, VideoMeter};
use crossbeam_channel::{unbounded, Receiver, Select, Sender, TryRecvError};
use mirror_core::clock::mono_us;
use mirror_core::FrameArrival;
use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::{Codec, RxReport};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Con cuadros dentro y sin dar ninguna imagen durante este tiempo, está colgado.
const STUCK_US: u64 = 700_000;
/// La primera imagen tarda más.
const FIRST_IMAGE_US: u64 = 1_500_000;
/// Retener uno o dos cuadros es normal en algunos.
const STUCK_FRAMES: usize = 3;
/// Un cuadro que lleve esperando más que esto para entrar es retraso que ya no se
/// recupera: hay que saltar a una clave.
const LATE_US: u64 = 400_000;
/// Recién abierto es normal que vaya atrasado, y se pone al día solo.
const SETTLE_US: u64 = 1_000_000;
/// Sin fallar durante este tiempo, los fallos anteriores se olvidan.
const HEALTHY_US: u64 = 10_000_000;
/// Fallos con unos mismos ajustes antes de probar los siguientes.
const TRIES: u32 = 2;
/// Agotados todos los ajustes, se vuelve a empezar tras esta pausa.
const PAUSE_US: u64 = 3_000_000;
/// La sesión ya repite la petición; esto solo cubre que cambiara a media espera.
const ASK_AGAIN_US: u64 = 2_000_000;
const REPORT_US: u64 = 100_000;

/// Un MediaCodec en marcha. Se cierra al soltarlo, y al volver ya no usa la superficie.
pub trait Decoder {
    fn queue(&mut self, input: usize, data: &[u8], pts_us: u64) -> anyhow::Result<()>;
    fn release(&mut self, output: usize, show: bool) -> anyhow::Result<()>;
}

pub trait Opener {
    type Surface: PartialEq;
    type Decoder: Decoder;

    /// `number` acompaña a los avisos de este decodificador, para distinguirlos de los que
    /// lleguen tarde de uno anterior.
    fn open(
        &mut self,
        plan: &Plan,
        format: &StreamFormat,
        surface: &Self::Surface,
        number: u64,
    ) -> anyhow::Result<Self::Decoder>;
}

#[derive(Clone, Debug)]
pub enum CodecEvent {
    /// Hay un búfer de entrada libre.
    Input(usize),
    /// Hay una imagen lista.
    Output {
        index: usize,
        pts_us: u64,
    },
    Failed(String),
}

/// Una forma de abrir el decodificador.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// `None`: el que elija Android.
    pub decoder: Option<String>,
    /// Clave estándar de baja latencia; `configure` falla si no la admite.
    pub low_latency: bool,
    /// Claves propias del fabricante.
    pub vendor: bool,
    /// Pedir la velocidad máxima en vez de la necesaria.
    pub full_speed: bool,
}

/// Formas de abrir un decodificador, de la más rápida a la más tolerante.
pub fn plans(codec: Codec, catalog: &[DecoderJson]) -> Vec<Plan> {
    let own: Vec<_> = catalog.iter().filter(|d| d.codec == codec).collect();
    let fast = own.iter().filter(|d| d.hardware && d.low_latency);
    let hardware = own.iter().filter(|d| d.hardware && !d.low_latency);
    let software = own.iter().filter(|d| !d.hardware);
    let plan = |decoder: Option<&str>, low_latency, vendor, full_speed| Plan {
        decoder: decoder.map(str::to_owned),
        low_latency,
        vendor,
        full_speed,
    };
    let mut plans = Vec::new();
    for decoder in fast.chain(hardware) {
        let name = Some(decoder.name.as_str());
        if decoder.low_latency {
            plans.push(plan(name, true, true, true));
            plans.push(plan(name, true, false, false));
        } else {
            plans.push(plan(name, false, true, true));
        }
        plans.push(plan(name, false, true, false));
        plans.push(plan(name, false, false, false));
    }
    if plans.is_empty() {
        plans.push(plan(None, false, true, true));
    }
    plans.push(plan(None, false, false, false));
    plans.extend(software.map(|d| plan(Some(&d.name), false, false, false)));
    plans
}

pub struct Frame {
    pub packet: VideoPacket,
    pub arrival: FrameArrival,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    RequestKeyframe,
    FirstFrame,
    Problem { text: String, fatal: bool },
    Report(RxReport),
}

/// Lo que se recuerda de un cuadro mientras está dentro del decodificador.
struct Inside {
    pts_us: u64,
    frame_id: u32,
    arrival: FrameArrival,
}

struct Running<D> {
    decoder: D,
    number: u64,
    format: StreamFormat,
    opened_us: u64,
    inputs: VecDeque<usize>,
    inside: VecDeque<Inside>,
    /// Imágenes listas, en orden.
    ready: Vec<(usize, u64)>,
    /// Última imagen o, si no debía ninguna, el cuadro que la hizo esperar.
    alive_us: u64,
    shown_any: bool,
    last_pts_us: u64,
}

#[derive(Default)]
struct Period {
    since_us: u64,
    shown: u16,
    dropped: u16,
    last_frame: u32,
    decode: Mean,
    network: Mean,
    total: Mean,
}

pub struct Pipeline<O: Opener> {
    opener: O,
    surface: Option<O::Surface>,
    catalog: Vec<DecoderJson>,
    /// Posición en [`plans`]. Solo avanza cuando algo falla.
    plan: usize,
    plan_codec: Codec,
    running: Option<Running<O::Decoder>>,
    opened: u64,
    /// Cuadros que esperan un búfer de entrada.
    waiting: VecDeque<Frame>,
    needs_key: bool,
    asked_us: Option<u64>,
    /// Hubo video que no se pudo aprovechar: sin pedir una clave no habrá imagen.
    missed: bool,
    failures: u32,
    paused_until_us: Option<u64>,
    announced: bool,
    period: Period,
    meter: Arc<VideoMeter>,
    actions: Vec<Action>,
}

impl<O: Opener> Pipeline<O> {
    pub fn new(opener: O, meter: Arc<VideoMeter>) -> Self {
        Self {
            opener,
            surface: None,
            catalog: Vec::new(),
            plan: 0,
            plan_codec: Codec::H264,
            running: None,
            opened: 0,
            waiting: VecDeque::new(),
            needs_key: true,
            asked_us: None,
            missed: false,
            failures: 0,
            paused_until_us: None,
            announced: false,
            period: Period::default(),
            meter,
            actions: Vec::new(),
        }
    }

    /// Al volver con `None`, la superficie anterior ya no la usa nadie.
    pub fn set_surface(&mut self, surface: Option<O::Surface>, now_us: u64) {
        if surface == self.surface {
            return;
        }
        self.missed |= self.running.is_some() || !self.waiting.is_empty();
        self.start_over();
        self.surface = surface;
        self.announced = false;
        self.failures = 0;
        self.paused_until_us = None;
        if self.surface.is_some() && self.missed {
            self.ask_key(now_us);
        }
    }

    pub fn set_catalog(&mut self, catalog: Vec<DecoderJson>) {
        self.catalog = catalog;
        // Con uno en marcha se deja estar: el orden nuevo vale para el siguiente.
        self.plan = 0;
    }

    /// La app espera que se le avise de la próxima imagen: hay conexión, nueva o recuperada, o
    /// volvió a pedirla.
    pub fn expect_image(&mut self) {
        self.announced = false;
    }

    /// Terminó la sesión. La siguiente empezará por una clave, sin tener que pedirla. Lo
    /// último que se pintó sigue a la vista.
    pub fn ended(&mut self) {
        self.start_over();
        self.missed = false;
    }

    /// Se perdió un cuadro antes de llegar aquí.
    pub fn gap(&mut self, now_us: u64) {
        self.period.dropped = self.period.dropped.saturating_add(self.waiting.len() as u16);
        self.waiting.clear();
        self.needs_key = true;
        self.ask_key(now_us);
    }

    pub fn frame(&mut self, frame: Frame, now_us: u64) {
        if self.surface.is_none() || self.paused_until_us.is_some_and(|until| now_us < until) {
            self.missed = true;
            self.needs_key = true;
            return;
        }
        if frame.packet.keyframe {
            // Lo que aún no había entrado ya no hace falta.
            self.period.dropped = self.period.dropped.saturating_add(self.waiting.len() as u16);
            self.waiting.clear();
            self.needs_key = false;
            self.asked_us = None;
            self.missed = false;
        } else if self.needs_key {
            self.missed = true;
            self.ask_key(now_us);
            return;
        }
        if let Some(running) = self.running.as_mut().filter(|r| r.inside.is_empty()) {
            if self.waiting.is_empty() {
                running.alive_us = now_us;
            }
        }
        self.waiting.push_back(frame);
    }

    pub fn codec_event(&mut self, number: u64, event: CodecEvent, now_us: u64) {
        let Some(running) = self.running.as_mut().filter(|r| r.number == number) else { return };
        match event {
            CodecEvent::Input(index) => running.inputs.push_back(index),
            CodecEvent::Output { index, pts_us } => {
                running.ready.push((index, pts_us));
                running.alive_us = now_us;
            }
            CodecEvent::Failed(text) => self.fail(text, now_us),
        }
    }

    /// Hace todo lo que se pueda. Hay que llamarlo tras cada novedad y al vencer
    /// [`Self::deadline`].
    pub fn step(&mut self, now_us: u64) {
        if self.paused_until_us.is_some_and(|until| now_us >= until) {
            self.paused_until_us = None;
            self.ask_key(now_us);
        }
        self.show_latest(now_us);
        self.feed(now_us);
        self.watch(now_us);
        self.report(now_us);
    }

    pub fn deadline(&self) -> Option<u64> {
        let stuck = self.running.as_ref().filter(|r| self.is_owed(r)).map(|r| r.alive_us + r.patience());
        let pending = self.period.shown > 0 || self.period.dropped > 0;
        let report = pending.then_some(self.period.since_us + REPORT_US);
        [stuck, report, self.paused_until_us].into_iter().flatten().min()
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    fn show_latest(&mut self, now_us: u64) {
        let Some(running) = &mut self.running else { return };
        let Some((index, pts_us)) = running.ready.pop() else { return };
        let mut released = Ok(());
        for (older, _) in running.ready.drain(..) {
            released = released.and(running.decoder.release(older, false));
            self.period.dropped = self.period.dropped.saturating_add(1);
        }
        released = released.and(running.decoder.release(index, true));
        running.shown_any = true;
        let mut shown = None;
        // Los anteriores ya no van a salir, aunque el decodificador no avise.
        while running.inside.front().is_some_and(|inside| inside.pts_us <= pts_us) {
            shown = running.inside.pop_front();
        }
        if now_us > running.opened_us + HEALTHY_US {
            self.failures = 0;
        }
        if let Some(inside) = shown {
            self.count(&inside, now_us);
        }
        if !std::mem::replace(&mut self.announced, true) {
            self.actions.push(Action::FirstFrame);
        }
        if let Err(error) = released {
            self.fail(error.to_string(), now_us);
        }
    }

    fn count(&mut self, shown: &Inside, now_us: u64) {
        let FrameArrival { complete_us, captured_local_us, .. } = shown.arrival;
        let decode_us = now_us.saturating_sub(complete_us);
        let total_us = captured_local_us.map(|at| now_us.saturating_sub(at));
        let period = &mut self.period;
        period.shown = period.shown.saturating_add(1);
        period.last_frame = shown.frame_id;
        period.decode.add(decode_us);
        if let (Some(at), Some(total_us)) = (captured_local_us, total_us) {
            period.network.add(complete_us.saturating_sub(at));
            period.total.add(total_us);
        }
        self.meter.shown(decode_us, total_us);
    }

    fn feed(&mut self, now_us: u64) {
        while let Some(frame) = self.waiting.front() {
            if frame.packet.keyframe {
                let current = self.running.as_ref().map(|r| &r.format);
                match StreamFormat::of_keyframe(frame.packet.codec, &frame.packet.data) {
                    // Otro tamaño u otro códec: abrir de nuevo cuesta unos milisegundos y
                    // funciona en todos; lo último que se pintó sigue a la vista.
                    Some(format) if !current.is_some_and(|open| open.accepts(&format)) => {
                        if !self.open(format, now_us) {
                            return;
                        }
                    }
                    None if current.is_none() => {
                        log::warn!("llegó una clave sin cabeceras");
                        self.gap(now_us);
                        return;
                    }
                    _ => {}
                }
            }
            let (Some(running), Some(frame)) = (&mut self.running, self.waiting.front()) else { return };
            let Some(input) = running.inputs.pop_front() else { return };
            // MediaCodec entrega esta marca a la pantalla como hora deseada: con la actual,
            // Android muestra el cuadro cuanto antes y salta los que se acumulen.
            let pts_us = now_us.max(running.last_pts_us + 1);
            if let Err(error) = running.decoder.queue(input, &frame.packet.data, pts_us) {
                self.fail(error.to_string(), now_us);
                return;
            }
            running.last_pts_us = pts_us;
            running.inside.push_back(Inside {
                pts_us,
                frame_id: frame.packet.frame_id,
                arrival: frame.arrival,
            });
            self.waiting.pop_front();
        }
    }

    fn open(&mut self, format: StreamFormat, now_us: u64) -> bool {
        // Antes que nada: la superficie no admite dos a la vez.
        self.running = None;
        if self.plan_codec != format.codec {
            self.plan_codec = format.codec;
            self.plan = 0;
        }
        let Some(surface) = &self.surface else { return false };
        while let Some(plan) = plans(format.codec, &self.catalog).get(self.plan) {
            self.opened += 1;
            match self.opener.open(plan, &format, surface, self.opened) {
                Ok(decoder) => {
                    let (width, height, codec) = (format.width, format.height, format.codec);
                    log::info!("decodificador de {width}x{height} {codec:?} abierto con {plan:?}");
                    self.running = Some(Running {
                        decoder,
                        number: self.opened,
                        format,
                        opened_us: now_us,
                        inputs: VecDeque::new(),
                        inside: VecDeque::new(),
                        ready: Vec::new(),
                        alive_us: now_us,
                        shown_any: false,
                        last_pts_us: 0,
                    });
                    return true;
                }
                Err(error) => {
                    log::warn!("no se pudo abrir el decodificador con {plan:?}: {error:#}");
                    self.plan += 1;
                }
            }
        }
        self.give_up("ningún decodificador acepta este video".into(), now_us);
        false
    }

    /// Si el decodificador debe algo: una imagen o sitio para otro cuadro.
    fn is_owed(&self, running: &Running<O::Decoder>) -> bool {
        running.inside.len() >= STUCK_FRAMES || !self.waiting.is_empty()
    }

    fn watch(&mut self, now_us: u64) {
        let Some(running) = &self.running else { return };
        if self.is_owed(running) && now_us >= running.alive_us + running.patience() {
            self.fail("el decodificador dejó de responder".into(), now_us);
            return;
        }
        // Solo si está vivo: a uno colgado no lo arregla otra clave.
        let working = running.shown_any && now_us < running.alive_us + LATE_US;
        let late = self.waiting.front().is_some_and(|f| now_us > f.arrival.complete_us + LATE_US);
        if working && late && now_us > running.opened_us + SETTLE_US {
            log::warn!("el decodificador no da abasto: se salta a una clave");
            self.gap(now_us);
        }
    }

    fn fail(&mut self, text: String, now_us: u64) {
        log::warn!("falló el decodificador: {text}");
        self.start_over();
        self.announced = false;
        self.failures += 1;
        if self.failures >= TRIES {
            self.failures = 0;
            self.plan += 1;
        }
        if self.plan >= plans(self.plan_codec, &self.catalog).len() {
            self.give_up(text, now_us);
            return;
        }
        self.actions.push(Action::Problem { text, fatal: false });
        self.ask_key(now_us);
    }

    fn give_up(&mut self, text: String, now_us: u64) {
        self.start_over();
        self.plan = 0;
        self.failures = 0;
        self.announced = false;
        self.paused_until_us = Some(now_us + PAUSE_US);
        self.actions.push(Action::Problem { text, fatal: true });
    }

    /// Cierra el decodificador: lo siguiente que se pinte tiene que ser una clave.
    fn start_over(&mut self) {
        self.running = None;
        self.waiting.clear();
        self.needs_key = true;
        self.asked_us = None;
    }

    fn ask_key(&mut self, now_us: u64) {
        if self.asked_us.is_none_or(|at| now_us >= at + ASK_AGAIN_US) {
            self.asked_us = Some(now_us);
            self.actions.push(Action::RequestKeyframe);
        }
    }

    fn report(&mut self, now_us: u64) {
        let period = &mut self.period;
        if period.shown == 0 && period.dropped == 0 {
            // El plazo cuenta desde lo primero que haya que contar.
            period.since_us = now_us;
        } else if now_us >= period.since_us + REPORT_US {
            self.actions.push(Action::Report(RxReport {
                last_frame: period.last_frame,
                frames_shown: period.shown,
                frames_dropped: period.dropped,
                decode_us: period.decode.value(),
                network_us: period.network.value(),
                total_us: period.total.value(),
            }));
            *period = Period { since_us: now_us, last_frame: period.last_frame, ..Period::default() };
        }
    }
}

impl<D> Running<D> {
    fn patience(&self) -> u64 {
        if self.shown_any {
            STUCK_US
        } else {
            FIRST_IMAGE_US
        }
    }
}

// ---------------------------------------------------------------- El hilo

/// Cuadros que pueden esperar mientras el hilo está ocupado abriendo un decodificador.
const MAX_QUEUED: usize = 240;

enum Item {
    Frame(Frame),
    Expected,
    Ended,
}

pub enum Control<S> {
    /// Soltar el segundo indica que la superficie anterior ya no se usa.
    Surface(Option<S>, Sender<()>),
    Catalog(Vec<DecoderJson>),
}

/// Extremo del hilo de red: nunca espera.
#[derive(Clone)]
pub struct VideoSink {
    items: Sender<Item>,
    queued: Arc<AtomicUsize>,
    overflow: Arc<AtomicBool>,
}

impl VideoSink {
    pub fn frame(&self, frame: Frame) {
        if self.queued.load(Ordering::Relaxed) >= MAX_QUEUED {
            self.overflow.store(true, Ordering::Relaxed);
            return;
        }
        self.queued.fetch_add(1, Ordering::Relaxed);
        let _ = self.items.send(Item::Frame(frame));
    }

    pub fn expect_image(&self) {
        let _ = self.items.send(Item::Expected);
    }

    pub fn ended(&self) {
        let _ = self.items.send(Item::Ended);
    }
}

/// Lo que atiende el hilo del decodificador.
pub struct VideoInbox<S> {
    items: Receiver<Item>,
    /// Mantiene abierto el canal: cerrado parecería tener siempre algo.
    _open: Sender<Item>,
    queued: Arc<AtomicUsize>,
    overflow: Arc<AtomicBool>,
    control: Receiver<Control<S>>,
}

/// Los dos extremos: para la red, para la app y para el hilo.
pub fn channel<S>() -> (VideoSink, Sender<Control<S>>, VideoInbox<S>) {
    let ((items, items_rx), (control, control_rx)) = (unbounded(), unbounded());
    let (queued, overflow) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let sink = VideoSink { items: items.clone(), queued: queued.clone(), overflow: overflow.clone() };
    (sink, control, VideoInbox { items: items_rx, _open: items, queued, overflow, control: control_rx })
}

/// Atiende hasta que se cierre el extremo de la app. `codec` recibe los avisos de los
/// decodificadores que abra `pipeline`.
pub fn run<O: Opener>(
    mut pipeline: Pipeline<O>,
    inbox: &VideoInbox<O::Surface>,
    codec: &Receiver<(u64, CodecEvent)>,
    act: &mut impl FnMut(Action),
) {
    let mut news = Select::new();
    news.recv(&inbox.control);
    news.recv(codec);
    news.recv(&inbox.items);
    loop {
        let wait = pipeline.deadline().map_or(u64::MAX, |at| at.saturating_sub(mono_us()));
        // Un plazo desmesurado haría que la espera no venciera nunca.
        let _ = news.ready_timeout(Duration::from_micros(wait).min(Duration::from_secs(3600)));
        // Todo lo que ya espera entra antes de actuar: así solo se muestra lo último. Primero
        // lo de la app: el cuadro que llega detrás de una superficie es para ella.
        loop {
            match inbox.control.try_recv() {
                Ok(Control::Surface(surface, released)) => {
                    pipeline.set_surface(surface, mono_us());
                    drop(released);
                }
                Ok(Control::Catalog(catalog)) => pipeline.set_catalog(catalog),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        for (number, event) in codec.try_iter() {
            pipeline.codec_event(number, event, mono_us());
        }
        for item in inbox.items.try_iter() {
            inbox.deliver(item, &mut pipeline);
        }
        if inbox.overflow.swap(false, Ordering::Relaxed) {
            pipeline.gap(mono_us());
        }
        pipeline.step(mono_us());
        pipeline.take_actions().into_iter().for_each(&mut *act);
    }
}

impl<S: PartialEq> VideoInbox<S> {
    fn deliver<O: Opener<Surface = S>>(&self, item: Item, pipeline: &mut Pipeline<O>) {
        match item {
            Item::Frame(frame) => {
                self.queued.fetch_sub(1, Ordering::Relaxed);
                pipeline.frame(frame, mono_us());
            }
            Item::Expected => pipeline.expect_image(),
            Item::Ended => pipeline.ended(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::tests::{keyframe, NVENC};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    const MS: u64 = 1_000;

    /// Un MediaCodec de mentira que protesta si se usa mal.
    #[derive(Default)]
    struct World {
        opens: Vec<(Plan, u32, u32, u32)>,
        refuse: Option<fn(&Plan) -> bool>,
        alive: Option<u64>,
        inputs: Vec<usize>,
        /// Dentro, por orden de entrada.
        inside: VecDeque<u64>,
        outputs: Vec<usize>,
        next_output: usize,
        fresh: bool,
        fed: Vec<u8>,
        shown: usize,
        skipped: usize,
        break_queue: bool,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<World>>);

    struct FakeDecoder(Fake, u64);

    impl Opener for Fake {
        type Surface = u32;
        type Decoder = FakeDecoder;

        fn open(
            &mut self,
            plan: &Plan,
            format: &StreamFormat,
            surface: &u32,
            number: u64,
        ) -> anyhow::Result<FakeDecoder> {
            let mut world = self.0.borrow_mut();
            assert_eq!(world.alive, None, "la superficie solo admite un decodificador");
            world.opens.push((plan.clone(), format.width, format.height, *surface));
            if world.refuse.is_some_and(|refuse| refuse(plan)) {
                anyhow::bail!("no se admite");
            }
            world.alive = Some(number);
            world.fresh = true;
            Ok(FakeDecoder(self.clone(), number))
        }
    }

    impl Decoder for FakeDecoder {
        fn queue(&mut self, input: usize, data: &[u8], pts_us: u64) -> anyhow::Result<()> {
            let mut world = self.0 .0.borrow_mut();
            assert_eq!(world.alive, Some(self.1));
            let slot = world.inputs.iter().position(|i| *i == input).expect("búfer de entrada ajeno");
            world.inputs.remove(slot);
            let is_key = data[4] & 31 == 7 || data[4] >> 1 & 63 == 32;
            assert!(is_key || !world.fresh, "un decodificador vacío necesita una clave");
            assert!(world.inside.back().is_none_or(|last| *last < pts_us), "marcas en desorden");
            world.fresh = false;
            if world.break_queue {
                anyhow::bail!("búfer rechazado");
            }
            world.inside.push_back(pts_us);
            world.fed.push(*data.last().unwrap());
            Ok(())
        }

        fn release(&mut self, output: usize, show: bool) -> anyhow::Result<()> {
            let mut world = self.0 .0.borrow_mut();
            assert_eq!(world.alive, Some(self.1));
            let slot = world.outputs.iter().position(|o| *o == output).expect("búfer de salida ajeno");
            world.outputs.remove(slot);
            if show {
                world.shown += 1;
            } else {
                world.skipped += 1;
            }
            Ok(())
        }
    }

    impl Drop for FakeDecoder {
        fn drop(&mut self) {
            let mut world = self.0 .0.borrow_mut();
            assert_eq!(world.alive.take(), Some(self.1));
            world.inputs.clear();
            world.inside.clear();
            world.outputs.clear();
        }
    }

    struct Bench {
        world: Rc<RefCell<World>>,
        pipeline: Pipeline<Fake>,
        now: u64,
        next_id: u32,
    }

    impl Bench {
        fn new() -> Self {
            let fake = Fake::default();
            let meter = Arc::new(VideoMeter::new(Instant::now()));
            Self { world: fake.0.clone(), pipeline: Pipeline::new(fake, meter), now: 1_000_000, next_id: 0 }
        }

        fn with_surface() -> Self {
            let mut bench = Self::new();
            bench.pipeline.set_surface(Some(1), bench.now);
            assert_eq!(bench.act(), []);
            bench
        }

        fn number(&self) -> u64 {
            self.world.borrow().alive.expect("no hay decodificador")
        }

        /// Da `count` búferes de entrada libres.
        fn inputs(&mut self, count: usize) {
            for _ in 0..count {
                let number = self.number();
                let index = {
                    let mut world = self.world.borrow_mut();
                    let index = (0..).find(|i| !world.inputs.contains(i)).unwrap();
                    world.inputs.push(index);
                    index
                };
                self.pipeline.codec_event(number, CodecEvent::Input(index), self.now);
            }
        }

        /// Termina de decodificar los `count` primeros cuadros que haya dentro.
        fn outputs(&mut self, count: usize) {
            for _ in 0..count {
                let number = self.number();
                let (index, pts_us) = {
                    let mut world = self.world.borrow_mut();
                    let pts_us = world.inside.pop_front().expect("no hay nada dentro");
                    world.next_output += 1;
                    let index = world.next_output;
                    world.outputs.push(index);
                    (index, pts_us)
                };
                self.pipeline.codec_event(number, CodecEvent::Output { index, pts_us }, self.now);
            }
        }

        fn send(&mut self, keyframe: bool, data: Vec<u8>, codec: Codec) {
            self.next_id += 1;
            let packet = VideoPacket {
                frame_id: self.next_id,
                codec,
                keyframe,
                recovery: false,
                capture_us: 0,
                encoded_us: 0,
                data,
            };
            let arrival = FrameArrival {
                first_packet_us: self.now,
                complete_us: self.now,
                captured_local_us: Some(self.now - 20 * MS),
            };
            self.pipeline.frame(Frame { packet, arrival }, self.now);
        }

        fn key(&mut self, sample: usize) {
            self.send(true, keyframe(sample, 100), NVENC[sample].0);
        }

        fn delta(&mut self) {
            let mark = self.next_id as u8 | 1;
            self.send(false, vec![0, 0, 0, 1, 0x41, mark], Codec::H264);
        }

        fn act(&mut self) -> Vec<Action> {
            self.pipeline.step(self.now);
            self.pipeline.take_actions()
        }

        fn wait(&mut self, ms: u64) {
            self.now += ms * MS;
        }

        /// Deja el video en marcha, ya con una imagen a la vista.
        fn playing() -> Self {
            let mut bench = Self::with_surface();
            bench.key(0);
            assert_eq!(bench.act(), []);
            bench.inputs(4);
            bench.act();
            bench.wait(5);
            bench.outputs(1);
            assert_eq!(bench.act(), [Action::FirstFrame]);
            bench
        }
    }

    fn decoder(name: &str, codec: Codec, hardware: bool, low_latency: bool) -> DecoderJson {
        DecoderJson { name: name.into(), codec, hardware, low_latency }
    }

    #[test]
    fn cada_cuadro_entra_en_cuanto_hay_sitio() {
        let mut bench = Bench::with_surface();
        bench.key(0);
        bench.act();
        assert_eq!(bench.world.borrow().opens.len(), 1);
        bench.delta();
        bench.delta();
        bench.act();
        assert_eq!(bench.world.borrow().inside.len(), 0, "aún no hay búferes");
        bench.inputs(2);
        bench.act();
        assert_eq!(bench.world.borrow().inside.len(), 2);
        bench.inputs(1);
        bench.act();
        assert_eq!(bench.world.borrow().inside.len(), 3);
        assert_eq!(bench.world.borrow().fed.len(), 3, "ninguno dos veces");
    }

    #[test]
    fn de_lo_que_esta_listo_se_muestra_lo_ultimo() {
        let mut bench = Bench::playing();
        for _ in 0..3 {
            bench.delta();
        }
        bench.act();
        bench.outputs(3);
        bench.act();
        let world = bench.world.borrow();
        assert_eq!((world.shown, world.skipped), (2, 2));
        assert!(world.outputs.is_empty(), "todos los búferes vuelven al decodificador");
    }

    #[test]
    fn otro_tamano_abre_otro_decodificador_y_sigue() {
        let mut bench = Bench::playing();
        bench.delta();
        bench.act();
        bench.key(1);
        assert_eq!(bench.act(), [], "la clave ya está aquí: no hay que pedir nada");
        let opens: Vec<_> = bench.world.borrow().opens.iter().map(|(_, w, h, _)| (*w, *h)).collect();
        assert_eq!(opens, [(1920, 1080), (1366, 768)]);
        // Otra clave igual no interrumpe nada.
        bench.inputs(3);
        bench.key(1);
        bench.act();
        assert_eq!(bench.world.borrow().opens.len(), 2);
        // Y otro códec del mismo tamaño, sí.
        bench.key(4);
        bench.act();
        assert_eq!(bench.world.borrow().opens.len(), 3);
    }

    #[test]
    fn al_quitar_la_superficie_se_suelta_y_al_volver_se_pide_una_clave() {
        let mut bench = Bench::playing();
        bench.pipeline.set_surface(None, bench.now);
        assert_eq!(bench.world.borrow().alive, None, "nadie puede seguir usando la superficie");
        bench.delta();
        assert_eq!(bench.act(), []);
        bench.pipeline.set_surface(Some(2), bench.now);
        assert_eq!(bench.act(), [Action::RequestKeyframe]);
        bench.delta();
        assert_eq!(bench.act(), [], "ya está pedida");
        bench.key(0);
        bench.act();
        assert_eq!(bench.world.borrow().opens.last().unwrap().3, 2);
        bench.inputs(1);
        bench.act();
        bench.outputs(1);
        assert_eq!(bench.act(), [Action::FirstFrame], "avisa otra vez: es otra superficie");
        // Repetir la misma no reinicia nada.
        bench.pipeline.set_surface(Some(2), bench.now);
        assert!(bench.world.borrow().alive.is_some());
        // Y cambiarla por otra, aunque con la pantalla quieta no llegue nada en medio, sí.
        bench.pipeline.set_surface(Some(3), bench.now);
        assert_eq!(bench.act(), [Action::RequestKeyframe]);
    }

    /// Pedir una clave descarta la que venga en camino: solo si hace falta.
    #[test]
    fn la_superficie_que_llega_antes_que_el_video_no_pide_nada() {
        let mut bench = Bench::with_surface();
        bench.pipeline.expect_image();
        bench.key(0);
        assert_eq!(bench.act(), []);

        // Lo que se perdió en una sesión anterior no cuenta para la siguiente.
        let mut again = Bench::playing();
        again.pipeline.set_surface(None, again.now);
        again.delta();
        again.pipeline.ended();
        again.pipeline.set_surface(Some(2), again.now);
        assert_eq!(again.act(), []);

        let mut late = Bench::new();
        late.key(0);
        late.delta();
        assert_eq!(late.act(), []);
        late.pipeline.set_surface(Some(1), late.now);
        assert_eq!(late.act(), [Action::RequestKeyframe], "la primera ya pasó");
    }

    #[test]
    fn si_no_se_puede_configurar_prueba_ajustes_mas_tolerantes() {
        let mut bench = Bench::with_surface();
        bench.pipeline.set_catalog(vec![
            decoder("c2.qti.avc.decoder", Codec::H264, true, false),
            decoder("c2.qti.avc.decoder.low_latency", Codec::H264, true, true),
            decoder("c2.android.avc.decoder", Codec::H264, false, false),
            decoder("c2.qti.hevc.decoder", Codec::Hevc, true, false),
        ]);
        bench.world.borrow_mut().refuse = Some(|plan| plan.low_latency || plan.full_speed);
        bench.key(0);
        assert_eq!(bench.act(), []);
        let tried: Vec<Plan> = bench.world.borrow().opens.iter().map(|o| o.0.clone()).collect();
        assert_eq!(tried.len(), 3);
        assert!(tried.iter().all(|p| p.decoder.as_deref() == Some("c2.qti.avc.decoder.low_latency")));
        assert!(tried[0].low_latency && tried[0].vendor && tried[0].full_speed);
        assert!(tried[1].low_latency && !tried[1].full_speed);
        // Con otro tamaño empieza por lo que funcionó.
        bench.key(1);
        bench.act();
        assert_eq!(bench.world.borrow().opens.last().unwrap().0, tried[2]);
        assert_eq!(bench.world.borrow().opens.len(), 4);
        // Con otro códec no se sabe nada: desde el principio.
        bench.key(3);
        bench.act();
        let last = bench.world.borrow().opens.last().unwrap().0.clone();
        assert_eq!(last.decoder.as_deref(), Some("c2.qti.hevc.decoder"));
    }

    #[test]
    fn hay_forma_de_abrir_aunque_no_se_sepa_que_decodificadores_hay() {
        let plans = plans(Codec::H264, &[]);
        assert!(plans.iter().all(|p| p.decoder.is_none()));
        let bare = Plan { decoder: None, low_latency: false, vendor: false, full_speed: false };
        assert_eq!(plans.last(), Some(&bare));
    }

    #[test]
    fn un_fallo_se_recupera_con_otro_decodificador_y_una_clave() {
        let mut bench = Bench::playing();
        let number = bench.number();
        bench.pipeline.codec_event(number, CodecEvent::Failed("roto".into()), bench.now);
        let problem = Action::Problem { text: "roto".into(), fatal: false };
        assert_eq!(bench.act(), [problem, Action::RequestKeyframe]);
        bench.delta();
        assert_eq!(bench.act(), []);
        // Un aviso atrasado del anterior no afecta a nadie.
        bench.key(0);
        bench.act();
        bench.pipeline.codec_event(number, CodecEvent::Failed("tarde".into()), bench.now);
        bench.pipeline.codec_event(number, CodecEvent::Input(9), bench.now);
        bench.delta();
        assert_eq!(bench.act(), []);
        assert!(bench.world.borrow().alive.is_some());
        bench.inputs(1);
        bench.act();
        bench.outputs(1);
        assert_eq!(bench.act(), [Action::FirstFrame]);
    }

    #[test]
    fn si_sigue_fallando_cambia_de_ajustes_y_al_final_descansa() {
        let mut bench = Bench::with_surface();
        bench.world.borrow_mut().break_queue = true;
        let mut fatal = false;
        for _ in 0..20 {
            bench.key(0);
            bench.act();
            if bench.world.borrow().alive.is_some() {
                bench.inputs(1);
            }
            let actions = bench.act();
            if actions.iter().any(|a| matches!(a, Action::Problem { fatal: true, .. })) {
                fatal = true;
                assert!(!actions.contains(&Action::RequestKeyframe));
                break;
            }
            assert!(actions.contains(&Action::RequestKeyframe), "{actions:?}");
        }
        assert!(fatal);
        let tried = bench.world.borrow().opens.len();
        assert_eq!(tried, plans(Codec::H264, &[]).len() * TRIES as usize);
        // En la pausa no gasta nada; después vuelve a empezar.
        bench.key(0);
        assert_eq!(bench.act(), []);
        assert_eq!(bench.world.borrow().opens.len(), tried);
        assert_eq!(bench.pipeline.deadline(), Some(bench.now + PAUSE_US));
        bench.now += PAUSE_US;
        assert_eq!(bench.act(), [Action::RequestKeyframe]);
        bench.world.borrow_mut().break_queue = false;
        bench.key(0);
        bench.act();
        assert_eq!(bench.world.borrow().opens.last().unwrap().0, plans(Codec::H264, &[])[0]);
    }

    #[test]
    fn un_decodificador_colgado_se_reemplaza() {
        // No da imágenes.
        let mut bench = Bench::playing();
        for _ in 0..STUCK_FRAMES {
            bench.delta();
        }
        bench.act();
        bench.wait(500);
        assert!(!bench.act().contains(&Action::RequestKeyframe));
        assert_eq!(bench.pipeline.deadline(), Some(bench.now + 200 * MS));
        bench.wait(200);
        assert!(bench.act().contains(&Action::RequestKeyframe));

        // No da ni búferes de entrada.
        let mut bench = Bench::with_surface();
        bench.key(0);
        bench.act();
        bench.wait(1_499);
        assert_eq!(bench.act(), []);
        bench.wait(1);
        assert!(bench.act().contains(&Action::RequestKeyframe));
    }

    #[test]
    fn retener_un_cuadro_con_la_pantalla_quieta_no_es_colgarse() {
        let mut bench = Bench::playing();
        bench.delta();
        bench.act();
        bench.wait(60_000);
        bench.act();
        assert!(bench.world.borrow().alive.is_some());
        // Tras un minuto quieta, llega otro cuadro: el plazo cuenta desde ahora.
        bench.outputs(1);
        bench.act();
        bench.wait(60_000);
        for _ in 0..5 {
            bench.delta();
        }
        bench.act();
        assert!(bench.world.borrow().alive.is_some());
    }

    #[test]
    fn una_clave_nueva_deja_atras_lo_que_esperaba() {
        let mut bench = Bench::with_surface();
        bench.key(0);
        bench.act();
        for _ in 0..5 {
            bench.delta();
        }
        bench.key(0);
        bench.delta();
        bench.inputs(4);
        bench.act();
        assert_eq!(bench.world.borrow().fed.len(), 2, "la clave nueva y lo que le sigue");
    }

    #[test]
    fn si_no_da_abasto_salta_a_una_clave() {
        let mut bench = Bench::playing();
        bench.wait(2_000);
        let mut asked = false;
        // Llegan 60 por segundo y solo salen 20.
        for i in 0..240 {
            bench.wait(16);
            bench.delta();
            if i % 3 == 0 && !bench.world.borrow().inside.is_empty() {
                bench.outputs(1);
                bench.inputs(1);
            }
            let actions = bench.act();
            assert!(!actions.iter().any(|a| matches!(a, Action::Problem { .. })), "no está roto");
            if actions.contains(&Action::RequestKeyframe) {
                asked = true;
                break;
            }
        }
        assert!(asked);
        assert!(bench.world.borrow().alive.is_some(), "el mismo decodificador sigue sirviendo");
    }

    #[test]
    fn informa_diez_veces_por_segundo_con_los_promedios() {
        let mut bench = Bench::playing();
        let mut reports = Vec::new();
        for _ in 0..60 {
            bench.wait(10);
            bench.delta();
            bench.act();
            bench.wait(6);
            bench.inputs(1);
            bench.outputs(1);
            reports.extend(bench.act().into_iter().filter_map(|action| match action {
                Action::Report(report) => Some(report),
                _ => None,
            }));
        }
        assert!((8..=10).contains(&reports.len()), "{} en 0,96 s", reports.len());
        for report in &reports[1..] {
            assert_eq!((report.decode_us, report.network_us, report.total_us), (6_000, 20_000, 26_000));
            assert!((6..=7).contains(&report.frames_shown));
        }
        assert!(reports.last().unwrap().last_frame >= 55);
        // Quieto, no cuenta nada.
        bench.wait(5_000);
        bench.act();
        bench.wait(5_000);
        assert_eq!(bench.act(), []);
        assert_eq!(bench.pipeline.deadline(), None);
    }

    /// Cualquier sucesión de sucesos: el decodificador de mentira vigila el buen uso.
    #[test]
    fn nada_de_lo_que_pase_rompe_las_reglas_de_mediacodec() {
        let mut random = 1u64;
        let mut pick = move |count: u64| {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (random >> 33) % count
        };
        for _ in 0..200 {
            let mut bench = Bench::new();
            for _ in 0..300 {
                let alive = bench.world.borrow().alive;
                match pick(16) {
                    0 => bench.pipeline.set_surface(None, bench.now),
                    1 => bench.pipeline.set_surface(Some(pick(3) as u32), bench.now),
                    2 | 3 => bench.key(pick(6) as usize),
                    4..=8 => bench.delta(),
                    9 | 10 if alive.is_some() => bench.inputs(1 + pick(3) as usize),
                    11 | 12 if !bench.world.borrow().inside.is_empty() => bench.outputs(1),
                    13 => {
                        let number = alive.unwrap_or(1).saturating_sub(pick(2));
                        bench.pipeline.codec_event(number, CodecEvent::Failed("azar".into()), bench.now);
                    }
                    14 => bench.wait(pick(1_000)),
                    15 if pick(2) == 0 => bench.pipeline.expect_image(),
                    15 => bench.pipeline.ended(),
                    _ => {}
                }
                bench.act();
                assert!(bench.pipeline.deadline().is_none_or(|at| at > bench.now), "espera ya vencida");
            }
        }
    }
}
