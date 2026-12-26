//! Grabar en video el celular que se está viendo, con su sonido: lo que llega se guarda sin recomprimir la imagen.
//!
//! Todo se escribe en un hilo propio, porque Videos puede estar en un disco dormido o en una unidad de red. Quien
//! entrega la imagen y el sonido, que es el hilo que lee del servicio, nunca espera.
//!
//! La imagen viene con horas de este PC y el sonido con las del celular. Aquí se juntan en una sola línea de tiempo, que
//! va un segundo por detrás de lo que llega: así da tiempo a ordenarlo y a saber cuánto se llevan los dos relojes.

use crate::aac::{Encoder, Track, Unpacker};
use crate::h264::{Format, Headers, Picture};
use crate::mp4::{Disk, Mp4};
use crate::{mono_us, picture};
use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender};
use mirror_proto::ipc::{AudioPacket, VideoPacket};
use mirror_proto::language::Language;
use mirror_proto::session::Codec;
use mirror_proto::{say, DeviceId};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

/// Lo que se espera a que llegue lo que se retrasa. También lo que puede perderse, con un fragmento, si algo se corta.
const MARGIN_US: u64 = 1_000_000;
/// Cada cuánto se escribe un fragmento.
const FRAGMENT_US: u64 = 1_000_000;
/// El silencio se queda este trecho por detrás: lo que suena puede ir unos milisegundos retrasado.
const QUIET_US: u64 = 100_000;
/// Lo menos que tarda en llegar un paquete de sonido: los 10 ms que lleva, y los 2,5 que retrasa Opus.
const LEAST_US: u64 = 12_500;
/// Solo se puede avanzar en el video de clave en clave, y el celular no las manda si no se le piden.
const KEY_EVERY_US: u64 = 10_000_000;
/// Si una clave no llega, cuándo pedirla otra vez.
const ASK_AGAIN_US: u64 = 1_000_000;
/// Cada cuánto se mira lo que haya que hacer aunque no llegue nada.
const TICK: Duration = Duration::from_millis(250);
/// Más que esto entre una vez y la siguiente no es un tirón del equipo: el PC se durmió.
const SLEPT_US: u64 = 60_000_000;
/// Al disco del sistema no se le quita lo último: con menos que esto se deja de grabar.
const LEAST_FREE: u64 = 200_000_000;
const LOOK_AT_DISK_US: u64 = 5_000_000;
/// Lo que puede esperar en memoria a que el disco responda: medio minuto de la mejor imagen.
const MAX_WAITING: usize = 64 << 20;

/// Un archivo recién creado, y dónde está.
type NewFile = (Box<dyn Disk>, PathBuf);

/// Lo que las pruebas cambian de este PC.
#[derive(Clone, Copy)]
pub struct Place {
    /// Dónde se guardan los videos.
    pub folder: fn() -> io::Result<PathBuf>,
    /// Lo que queda libre ahí, si se sabe.
    pub free: fn(&Path) -> Option<u64>,
    pub create: fn(&Path, &str) -> io::Result<NewFile>,
    pub encoder: fn() -> anyhow::Result<Encoder>,
    /// La hora, en microsegundos. Cuenta también lo que el PC pasa dormido.
    pub now: fn() -> u64,
}

impl Place {
    pub fn new(folder: fn() -> io::Result<PathBuf>) -> Self {
        Self { folder, free, create, encoder: Encoder::new, now: mono_us }
    }
}

fn free(folder: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

fn create(folder: &Path, name: &str) -> io::Result<NewFile> {
    let (file, path) = picture::create(folder, name, "mp4")?;
    Ok((Box::new(file), path))
}

impl Disk for Box<dyn Disk> {
    fn write_at(&mut self, bytes: &[u8], at: u64) -> io::Result<()> {
        (**self).write_at(bytes, at)
    }

    fn cut(&mut self, len: u64) -> io::Result<()> {
        (**self).cut(len)
    }
}

/// Lo que cuenta mientras graba.
#[derive(Debug)]
pub enum News {
    /// Este Windows no tiene con qué guardar el sonido.
    Mute,
    /// Terminó, porque se le pidió o porque no pudo seguir.
    Ended(Film),
}

#[derive(Debug)]
pub struct Film {
    /// Los archivos, en orden: uno por cada vez que el celular giró, y uno más.
    pub parts: Vec<PathBuf>,
    pub problem: Option<Problem>,
}

#[derive(Debug)]
pub enum Problem {
    /// Casi no queda sitio.
    Full,
    Disk(io::Error),
    /// Del celular no llegó ninguna imagen.
    NoPicture,
    /// El PC se bloqueó o se durmió, y con él se deja de ver el celular. Lo grabado quedó bien.
    Away,
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

enum Item {
    /// Con la hora a la que llegó.
    Picture(VideoPacket, u64),
    Sound(AudioPacket, u64),
    /// No hay más, o lo que hay desde esa hora no interesa. Y por qué, si no lo pidió la persona.
    Stop(u64, Option<Problem>),
}

/// Lo que se está grabando.
pub struct Recorder {
    pub id: DeviceId,
    pub number: u32,
    /// Desde cuándo está cortada la conexión con el celular, si lo está.
    pub cut_us: Option<u64>,
    since: Instant,
    items: Sender<Item>,
    /// Bytes que esperan a que se escriban.
    waiting: Arc<AtomicUsize>,
    /// El disco no daba abasto y se perdió un cuadro: los que se apoyan en él no se pueden ver.
    skipping: bool,
    ended: Receiver<()>,
    now: fn() -> u64,
}

impl Recorder {
    /// `phone` es cómo se llama el celular. `ask` le pide una imagen completa, y `tell` cuenta lo que pase: los dos se
    /// llaman desde el hilo que escribe.
    pub fn start(
        (id, phone): (DeviceId, &str),
        number: u32,
        place: Place,
        ask: impl Fn() + Send + 'static,
        tell: impl Fn(News) + Send + 'static,
    ) -> io::Result<Self> {
        let (items, queue) = unbounded();
        let (working, ended) = bounded(0);
        let waiting = Arc::<AtomicUsize>::default();
        let (written, name, now) = (waiting.clone(), picture::name_now(phone), place.now);
        thread::Builder::new().name("grabacion".into()).spawn(move || {
            let _working: Sender<()> = working;
            tell(News::Ended(run(place, name, &queue, &written, &ask, &tell)));
        })?;
        let since = Instant::now();
        Ok(Self { id, number, cut_us: None, since, items, waiting, skipping: false, ended, now })
    }

    /// Lo que lleva grabando.
    pub fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }

    /// Vuelve enseguida: se llama desde el hilo que lee del servicio.
    pub fn picture(&mut self, packet: &VideoPacket) {
        self.skipping &= !packet.keyframe;
        if !self.skipping {
            self.skipping = !self.push(packet.data.len(), |at| Item::Picture(packet.clone(), at));
        }
    }

    /// También vuelve enseguida.
    pub fn sound(&self, packet: &AudioPacket) {
        self.push(packet.data.len(), |at| Item::Sound(packet.clone(), at));
    }

    /// Devuelve si cupo.
    fn push(&self, len: usize, item: impl FnOnce(u64) -> Item) -> bool {
        let fits = self.waiting.load(Ordering::Relaxed) + len <= MAX_WAITING;
        if fits {
            self.waiting.fetch_add(len, Ordering::Relaxed);
            // Solo falla si ya terminó, y eso se cuenta aparte.
            let _ = self.items.send(item((self.now)()));
        }
        fits
    }

    /// Termina y guarda, sin esperar. Lo que devuelve se corta cuando ya está. Tras un corte, el video acaba donde se cortó:
    /// después solo habría una imagen quieta. `why`, si no lo pidió la persona.
    pub fn stop(self, why: Option<Problem>) -> Receiver<()> {
        let _ = self.items.send(Item::Stop(self.cut_us.unwrap_or_else(self.now), why));
        self.ended
    }
}

fn run(
    place: Place,
    name: String,
    queue: &Receiver<Item>,
    written: &AtomicUsize,
    ask: &dyn Fn(),
    tell: &dyn Fn(News),
) -> Film {
    // Si el PC se durmiera o se bloqueara solo, cortaría el video. Dura lo que dure este hilo.
    if !cfg!(test) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
    }
    let mut reel = Reel::new(place, name);
    if reel.ear.is_none() {
        tell(News::Mute);
    }
    let (mut looked_us, mut last_us) = (0, (place.now)());
    let (end_us, problem) = loop {
        let item = queue.recv_timeout(TICK);
        // Es la hora de lo que se lee, y no la que sea ya: si el disco tardó, detrás hay más esperando, y ese rato no
        // hubo silencio.
        let now = match &item {
            Ok(Item::Picture(_, at) | Item::Sound(_, at) | Item::Stop(at, _)) => *at,
            Err(_) => (place.now)(),
        };
        // El video acaba donde se durmió. Llenar esas horas ocuparía cientos de megas de memoria y de disco.
        if now.saturating_sub(last_us) > SLEPT_US {
            break (last_us, Some(Problem::Away));
        }
        last_us = last_us.max(now);
        match item {
            Ok(Item::Picture(packet, _)) => {
                written.fetch_sub(packet.data.len(), Ordering::Relaxed);
                reel.picture(&packet, now);
            }
            Ok(Item::Sound(packet, _)) => {
                written.fetch_sub(packet.data.len(), Ordering::Relaxed);
                reel.sound(packet, now);
            }
            Ok(Item::Stop(_, why)) => break (now, why),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break (now, None),
        }
        if now.saturating_sub(looked_us) < TICK.as_micros() as u64 {
            continue;
        }
        looked_us = now;
        if reel.wants_key(now) {
            ask();
        }
        if let Err(problem) = reel.advance(now) {
            break (now, Some(problem));
        }
    };
    reel.finish(end_us, problem)
}

/// Un archivo que se está escribiendo.
struct Part {
    path: PathBuf,
    mp4: Mp4<Box<dyn Disk>>,
    format: Format,
    sound: Option<Track>,
    /// Cuándo empieza su primer cuadro.
    origin_us: u64,
    flushed_us: u64,
}

/// Todo lo que se graba de una vez. No mira la hora: se la dicen.
struct Reel {
    place: Place,
    folder: Option<PathBuf>,
    name: String,
    pictures: VecDeque<(u64, Picture)>,
    /// Por su hora, que es del reloj del celular.
    sounds: BTreeMap<u64, AudioPacket>,
    clock: PhoneClock,
    /// Sin él no hay sonido que guardar.
    ear: Option<Unpacker>,
    /// El que se hizo para saber si se podía.
    encoder: Option<Encoder>,
    part: Option<Part>,
    parts: Vec<PathBuf>,
    /// La hora del último cuadro.
    last_us: u64,
    key_us: Option<u64>,
    asked_us: Option<u64>,
    /// Hubo cuadros nuevos después de la última clave.
    moved: bool,
    checked_us: Option<u64>,
}

impl Reel {
    fn new(place: Place, name: String) -> Self {
        let sound = (place.encoder)().and_then(|encoder| Ok((encoder, Unpacker::new()?)));
        if let Err(e) = &sound {
            log::warn!("se graba sin sonido: {e:#}");
        }
        let (encoder, ear) = sound.ok().unzip();
        Self {
            place,
            folder: None,
            name,
            pictures: VecDeque::new(),
            sounds: BTreeMap::new(),
            clock: PhoneClock::default(),
            ear,
            encoder,
            part: None,
            parts: Vec::new(),
            last_us: 0,
            key_us: None,
            asked_us: None,
            moved: false,
            checked_us: None,
        }
    }

    fn picture(&mut self, packet: &VideoPacket, now_us: u64) {
        if packet.codec != Codec::H264 {
            return;
        }
        let picture = Picture::read(&packet.data);
        if picture.key {
            (self.key_us, self.moved) = (Some(now_us), false);
        } else {
            self.moved = true;
        }
        // Van en su orden aunque su hora no: un cuadro se apoya en el anterior.
        let at = packet.capture_us.clamp(now_us.saturating_sub(MARGIN_US), now_us).max(self.last_us + 1);
        self.last_us = at;
        self.pictures.push_back((at, picture));
    }

    fn sound(&mut self, packet: AudioPacket, now_us: u64) {
        self.clock.observe(now_us, packet.capture_us + LEAST_US);
        self.sounds.insert(packet.capture_us, packet);
    }

    /// Si toca pedirle al celular una imagen completa.
    fn wants_key(&mut self, now_us: u64) -> bool {
        let since = |at: Option<u64>| at.map_or(u64::MAX, |at| now_us.saturating_sub(at));
        let due = self.key_us.is_none() || self.moved && since(self.key_us) >= KEY_EVERY_US;
        let asks = due && since(self.asked_us) >= ASK_AGAIN_US;
        if asks {
            self.asked_us = Some(now_us);
        }
        asks
    }

    /// Escribe lo que ya no va a cambiar.
    fn advance(&mut self, now_us: u64) -> Result<(), Problem> {
        if self.checked_us.is_none_or(|at| now_us.saturating_sub(at) >= LOOK_AT_DISK_US) {
            self.checked_us = Some(now_us);
            let folder = self.folder()?;
            if (self.place.free)(&folder).is_some_and(|free| free < LEAST_FREE) {
                return Err(Problem::Full);
            }
        }
        let until = now_us.saturating_sub(MARGIN_US);
        self.settle(until)?;
        let Some(part) = &mut self.part else { return Ok(()) };
        let until = until.saturating_sub(part.origin_us);
        part.quiet(until.saturating_sub(QUIET_US));
        if until.saturating_sub(part.flushed_us) >= FRAGMENT_US {
            part.flushed_us = until;
            part.mp4.flush(until)?;
        }
        Ok(())
    }

    /// Se crea antes de que llegue nada: si no se puede escribir en ella, mejor saberlo al empezar.
    fn folder(&mut self) -> io::Result<PathBuf> {
        if let Some(folder) = &self.folder {
            return Ok(folder.clone());
        }
        let folder = (self.place.folder)()?;
        fs::create_dir_all(&folder)?;
        Ok(self.folder.insert(folder).clone())
    }

    /// Pone en su archivo, por orden, todo lo que pasó hasta entonces.
    fn settle(&mut self, until_us: u64) -> Result<(), Problem> {
        loop {
            let picture = self.pictures.front().map(|(at, _)| *at).filter(|at| *at <= until_us);
            let sound = self.sounds.keys().next().map(|at| self.clock.here(*at)).filter(|at| *at <= until_us);
            match (picture, sound) {
                (None, None) => return Ok(()),
                (Some(at), sound) if sound.is_none_or(|sound| at <= sound) => {
                    let (_, picture) = self.pictures.pop_front().expect("se acaba de mirar");
                    self.show(at, picture)?;
                }
                (_, sound) => {
                    let (_, packet) = self.sounds.pop_first().expect("se acaba de mirar");
                    self.hear(sound.unwrap_or(until_us), &packet);
                }
            }
        }
    }

    fn show(&mut self, at_us: u64, picture: Picture) -> Result<(), Problem> {
        if let (true, Some(headers)) = (picture.key, picture.headers) {
            // Al girar, el celular empieza otro video, y en un archivo no caben dos tamaños.
            if self.part.as_ref().is_none_or(|part| part.format != headers.format) {
                self.close(at_us)?;
                self.part = Some(self.open(at_us, headers)?);
            }
        }
        if let Some(part) = self.part.as_mut().filter(|_| !picture.data.is_empty()) {
            part.mp4.picture(at_us - part.origin_us, picture.key, &picture.data);
        }
        Ok(())
    }

    fn hear(&mut self, at_us: u64, packet: &AudioPacket) {
        // Se descomprime también lo que no se guarda: cada trama se apoya en la anterior.
        let Some(heard) = self.ear.as_mut().and_then(|ear| ear.open(packet)) else { return };
        let Some(part) = &mut self.part else { return };
        let at = at_us as i64 - part.origin_us as i64;
        part.keep_sound(|track, sink| track.put(at, &heard, sink));
    }

    fn open(&mut self, at_us: u64, headers: Headers) -> io::Result<Part> {
        let encoder = self.encoder.take().map(Ok);
        let encoder = self.ear.as_ref().map(|_| encoder.unwrap_or_else(self.place.encoder));
        let sound = encoder.and_then(|encoder| {
            encoder.inspect_err(|e| log::warn!("esta parte se graba sin sonido: {e:#}")).ok().map(Track::new)
        });
        let part = self.parts.len() + 1;
        let name = match part {
            1 => self.name.clone(),
            _ => say!(Language::current(), "{} (parte {part})", "{} (part {part})", self.name),
        };
        let folder = self.folder()?;
        let (disk, path) = (self.place.create)(&folder, &name)?;
        let config = sound.as_ref().map(|track| track.config().to_vec());
        let format = headers.format;
        match Mp4::create(disk, headers, config) {
            Ok(mp4) => Ok(Part { path, mp4, format, sound, origin_us: at_us, flushed_us: 0 }),
            Err(e) => {
                let _ = fs::remove_file(path);
                Err(e)
            }
        }
    }

    /// Termina el archivo que haya abierto.
    fn close(&mut self, end_us: u64) -> io::Result<()> {
        let Some(mut part) = self.part.take() else { return Ok(()) };
        let end = end_us.saturating_sub(part.origin_us);
        if let Some(track) = part.sound.take() {
            if let Err(e) = track.finish(end, &mut |data| part.mp4.sound(data)) {
                log::warn!("el final del sonido no se pudo guardar: {e:#}");
            }
        }
        let finished = part.mp4.finish(end);
        let watchable = part.mp4.is_watchable();
        drop(part.mp4);
        if watchable {
            self.parts.push(part.path);
        } else {
            // No llegó a tener ni un cuadro.
            let _ = fs::remove_file(part.path);
        }
        finished
    }

    fn finish(mut self, end_us: u64, mut problem: Option<Problem>) -> Film {
        let settled = match problem {
            // Lo que no cupo no va a caber ahora: se cierra con lo que ya tenía.
            Some(Problem::Disk(_)) => Ok(()),
            // Casi no queda sitio: lo que ya estaba empezado se termina, pero no se empieza nada.
            Some(Problem::Full) if self.part.is_none() => Ok(()),
            _ => self.settle(end_us),
        };
        let closed = self.close(end_us).map_err(Problem::Disk);
        let nothing = self.parts.is_empty().then_some(Problem::NoPicture);
        // Si además falló algo, es lo que hay que contar.
        let away = problem.take_if(|problem| matches!(problem, Problem::Away));
        let problem = problem.or(settled.err()).or(closed.err()).or(nothing).or(away);
        Film { parts: self.parts, problem }
    }
}

impl Part {
    /// Donde no sonó nada, silencio.
    fn quiet(&mut self, until_us: u64) {
        self.keep_sound(|track, sink| track.silence_us(until_us, sink));
    }

    /// Si el sonido falla, la imagen sigue.
    fn keep_sound(&mut self, work: impl FnOnce(&mut Track, &mut dyn FnMut(&[u8])) -> anyhow::Result<()>) {
        let Some(track) = &mut self.sound else { return };
        if let Err(e) = work(track, &mut |data| self.mp4.sound(data)) {
            log::warn!("el video sigue sin sonido: {e:#}");
            self.sound = None;
        }
    }
}

/// Cuánto hay que sumar a una hora del celular para tener la de este PC. El paquete que menos tardó en llegar es el que
/// mejor lo dice. Solo cuentan los de los últimos segundos: los dos relojes no van exactamente igual.
#[derive(Default)]
struct PhoneClock {
    /// Lo menos que tardó uno en el periodo en curso y en el anterior, cada uno con su inicio.
    windows: Option<[(u64, i64); 2]>,
}

impl PhoneClock {
    const WINDOW_US: u64 = 10_000_000;
    /// Nada llega tan tarde: es que el reloj del celular empezó de nuevo.
    const ABSURD_US: i64 = 5_000_000;

    fn observe(&mut self, now_us: u64, capture_us: u64) {
        let delay = now_us.wrapping_sub(capture_us) as i64;
        let fresh = [(now_us, delay); 2];
        let [current, previous] = self.windows.get_or_insert(fresh);
        let age = now_us.saturating_sub(current.0);
        // Tras un silencio largo, o de otro reloj, lo de antes ya no dice nada.
        if age > 2 * Self::WINDOW_US || delay.saturating_sub(current.1).abs() > Self::ABSURD_US {
            self.windows = Some(fresh);
            return;
        }
        if age > Self::WINDOW_US {
            (*previous, *current) = (*current, fresh[0]);
        }
        current.1 = current.1.min(delay);
    }

    fn here(&self, capture_us: u64) -> u64 {
        let delay = self.windows.map_or(0, |[current, previous]| current.1.min(previous.1));
        capture_us.wrapping_add(delay as u64)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::h264;
    use crate::mp4::tests::{
        names, numbers, watch, within, Camera, Reader, DARK, LIGHT, PICTURE_TABLE, TALL,
    };
    use crate::picture::tests::some_folder;
    use mirror_sound::packer::Packer;
    use mirror_sound::{CHANNELS, RATE};
    use std::cell::{Cell, RefCell};
    use std::f32::consts::TAU;

    thread_local! {
        /// La carpeta de Videos de la prueba que corre en este hilo.
        static FOLDER: RefCell<PathBuf> = RefCell::new(some_folder());
        /// Lo que queda libre ahí.
        static ROOM: Cell<u64> = const { Cell::new(u64::MAX) };
        /// La hora que es la primera vez que se mira, y la que será después.
        static CLOCK: Cell<[u64; 2]> = const { Cell::new([0; 2]) };
    }

    fn place() -> Place {
        let place = Place::new(|| Ok(FOLDER.with_borrow(PathBuf::clone)));
        let now = || {
            let [now, later] = CLOCK.get();
            CLOCK.set([later; 2]);
            now
        };
        Place { free: |_| Some(ROOM.get()), now, ..place }
    }

    /// Un AAC cualquiera, puesto en un archivo y vuelto a oír.
    pub fn listen(config: Vec<u8>, aac: &[Vec<u8>], end_us: u64) -> Vec<f32> {
        let folder = some_folder();
        let (disk, path) = create(&folder, "sonido").unwrap();
        let picture = Picture::read(&Camera::new(TALL).shoot(DARK, true));
        let mut mp4 = Mp4::create(disk, picture.headers.unwrap(), Some(config)).unwrap();
        mp4.picture(0, true, &picture.data);
        aac.iter().for_each(|data| mp4.sound(data));
        mp4.finish(end_us).unwrap();
        drop(mp4);
        let sound = watch(&path).sound.unwrap();
        fs::remove_dir_all(folder).unwrap();
        sound
    }

    /// Lo que se ve y se oye en el celular en cada instante, en segundos desde que se empieza.
    struct Scene {
        /// Si la pantalla cambia. Quieta, el celular no manda nada.
        moves: fn(f64) -> bool,
        /// Un destello y un pitido, a la vez.
        flash: fn(f64) -> bool,
        /// La forma de la pantalla.
        tall: fn(f64) -> bool,
        /// La conexión funciona.
        up: fn(f64) -> bool,
        /// Debajo del pitido suena algo todo el rato.
        hum: bool,
    }

    const STILL: Scene =
        Scene { moves: |_| true, flash: |_| false, tall: |_| true, up: |_| true, hum: false };

    /// El celular, la red y este PC, con el tiempo simulado.
    struct Sim {
        reel: Reel,
        now_us: u64,
        start_us: u64,
        cameras: [Camera; 2],
        packer: Packer,
        phase: usize,
        /// Cuánto se adelanta el reloj del celular al de este PC, en partes por millón.
        drift: f64,
        wire: Vec<(u64, Item)>,
        /// Cuándo se pidió una clave, en segundos.
        asked: Vec<f64>,
        key: bool,
        sent: u64,
        /// Cuándo llegó el último cuadro: no se adelantan unos a otros.
        seen_us: u64,
    }

    /// El reloj del celular no tiene nada que ver con el de aquí.
    const OTHER_CLOCK_US: u64 = 700_000_000_000;
    const STEP_US: u64 = 10_000;

    impl Sim {
        fn new(place: Place) -> Self {
            let start_us = 90_000_000;
            Self {
                reel: Reel::new(place, "moto g60".into()),
                now_us: start_us,
                start_us,
                cameras: [Camera::new(TALL), Camera::new((TALL.1, TALL.0))],
                packer: Packer::new().unwrap(),
                phase: 0,
                drift: 0.0,
                wire: Vec::new(),
                asked: Vec::new(),
                key: false,
                sent: 0,
                seen_us: 0,
            }
        }

        /// Entre 3 y 20 ms, y cada paquete el suyo.
        fn delay(&mut self) -> u64 {
            self.sent += 1;
            3_000 + self.sent * 7919 % 17_000
        }

        fn run(&mut self, seconds: f64, scene: &Scene) -> Result<(), Problem> {
            let end = self.now_us + (seconds * 1e6) as u64;
            while self.now_us < end {
                let at = (self.now_us - self.start_us) as f64 / 1e6;
                let (flash, tall) = ((scene.flash)(at), (scene.tall)(at));
                let turned = tall != (scene.tall)((at - 0.01).max(0.0));
                // Unos 33 cuadros por segundo.
                let due = (self.now_us / STEP_US).is_multiple_of(3) && (scene.moves)(at);
                if (scene.up)(at) && (due || self.key || turned) {
                    let camera = &mut self.cameras[!tall as usize];
                    let key = std::mem::take(&mut self.key) || turned;
                    let data = camera.shoot(if flash { LIGHT } else { DARK }, key);
                    let packet = VideoPacket {
                        frame_id: 0,
                        codec: Codec::H264,
                        keyframe: key,
                        recovery: false,
                        capture_us: self.now_us,
                        encoded_us: 0,
                        data,
                    };
                    self.seen_us = self.seen_us.max(self.now_us + self.delay());
                    self.wire.push((self.seen_us, Item::Picture(packet, self.seen_us)));
                }
                let level = [0.0, 0.05, 0.5][if flash { 2 } else { scene.hum as usize }];
                self.now_us += STEP_US;
                // Lo que ha pasado para el celular: con su reloj cuenta las horas y también las muestras.
                let passed = (self.now_us - self.start_us) as f64 * (1.0 + self.drift / 1e6);
                let sounded = (passed * RATE as f64 / 1e6) as usize;
                let samples: Vec<f32> = (self.phase..sounded)
                    .flat_map(|i| [(TAU * (i % 48) as f32 / 48.0).sin() * level; CHANNELS])
                    .collect();
                self.phase = sounded;
                let mut packets = Vec::new();
                self.packer.push(&samples, OTHER_CLOCK_US + passed as u64, &mut |p| packets.push(p));
                for packet in packets.into_iter().filter(|_| (scene.up)(at)) {
                    let arrival = self.now_us + self.delay();
                    self.wire.push((arrival, Item::Sound(packet, arrival)));
                }
                self.deliver()?;
            }
            Ok(())
        }

        fn deliver(&mut self) -> Result<(), Problem> {
            let now = self.now_us;
            let mut arrived: Vec<_> = self.wire.extract_if(.., |(at, _)| *at <= now).collect();
            arrived.sort_by_key(|(at, _)| *at);
            for (_, item) in arrived {
                match item {
                    Item::Picture(packet, at) => self.reel.picture(&packet, at),
                    Item::Sound(packet, at) => self.reel.sound(packet, at),
                    Item::Stop(..) => unreachable!(),
                }
            }
            if self.reel.wants_key(now) {
                self.key = true;
                self.asked.push((now - self.start_us) as f64 / 1e6);
            }
            if now.is_multiple_of(250_000) {
                self.reel.advance(now)?;
            }
            Ok(())
        }

        fn finish(self) -> Film {
            let now = self.now_us;
            self.reel.finish(now, None)
        }
    }

    /// Cuándo empieza cada pitido, en segundos.
    fn beeps(sound: &[f32]) -> Vec<f64> {
        let loud: Vec<bool> = sound.chunks(48).map(|ms| ms.iter().any(|sample| sample.abs() > 0.1)).collect();
        // Los picos de un pitido están separados: para que sea otro tiene que haber un rato de silencio.
        (50..loud.len())
            .filter(|&at| loud[at] && !loud[at - 50..at].contains(&true))
            .map(|at| at as f64 / 1000.0)
            .collect()
    }

    fn done(film: Film) -> Vec<PathBuf> {
        assert!(film.problem.is_none(), "{:?}", film.problem);
        film.parts
    }

    fn clean() {
        FOLDER.with_borrow(|folder| fs::remove_dir_all(folder).unwrap());
    }

    /// Cada destello con su pitido, también después de un buen rato de silencio y de pantalla quieta.
    #[test]
    fn la_imagen_y_el_sonido_van_a_la_vez() {
        const FLASHES: [f64; 4] = [1.0, 2.5, 14.0, 15.5];
        let flash = |at: f64| FLASHES.iter().any(|start| (*start..start + 0.4).contains(&at));
        let mut sim = Sim::new(place());
        let moves = |at: f64| !(3.5..13.0).contains(&at);
        sim.run(17.0, &Scene { flash, moves, ..STILL }).unwrap();
        let parts = done(sim.finish());
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].file_name().unwrap(), "moto g60.mp4");
        assert_eq!(names(&fs::read(&parts[0]).unwrap()), ["ftyp", "mdat", "moov"]);

        let watched = watch(&parts[0]);
        assert!((watched.seconds - 17.0).abs() < 0.1, "dura {}", watched.seconds);
        let sound = watched.sound.as_ref().unwrap();
        assert!((sound.len() as f64 / RATE as f64 - watched.seconds).abs() < 0.05, "suena hasta el final");
        let (flashes, beeps) = (watched.flashes(), beeps(sound));
        assert_eq!((flashes.len(), beeps.len()), (4, 4), "{flashes:?} {beeps:?}");
        for i in 0..4 {
            // El primer cuadro es el que contesta a la primera petición: unas centésimas después de empezar.
            assert!((flashes[i] - FLASHES[i]).abs() < 0.06, "{flashes:?}");
            assert!((beeps[i] - FLASHES[i]).abs() < 0.01, "{beeps:?}");
        }
        // Cada cuadro sale cuando se capturó, y no cuando llegó: aquí, cada tantas centésimas justas.
        let off = |at: &f64| (at * 100.0 - (at * 100.0).round()).abs() > 0.1;
        assert!(!watched.pictures.iter().any(|(at, _)| off(at)), "{:?}", watched.pictures);
        clean();
    }

    /// Con uno que se adelanta o se atrasa cinco segundos por hora, treinta veces más que uno malo, y sin ningún silencio
    /// que aprovechar.
    #[test]
    fn aunque_los_relojes_no_vayan_igual_no_se_separan_ni_se_oye_ningun_corte() {
        let flash = |at: f64| at % 10.0 > 9.0;
        for drift in [-1500.0, 1500.0] {
            let mut sim = Sim::new(place());
            sim.drift = drift;
            sim.run(60.0, &Scene { flash, hum: true, ..STILL }).unwrap();
            let sound = watch(&done(sim.finish())[0]).sound.unwrap();
            let beeps = beeps(&sound);
            assert_eq!(beeps.len(), 6, "{beeps:?}");
            assert!((beeps[5] - 59.01).abs() < 0.03, "con {drift}, el último suena a los {}", beeps[5]);
            // Quitados los extremos, cada 2 ms hay dos vueltas enteras de un tono de 1000 Hz.
            let middle = &sound[RATE / 2..sound.len() - RATE / 2];
            let faint = middle.as_chunks::<{ RATE / 500 }>().0.iter().position(|two_ms| {
                two_ms.iter().fold(0.0, |most: f32, sample| most.max(sample.abs())) < 0.04
            });
            assert!(faint.is_none(), "con {drift}, se corta a los {} ms", 500 + 2 * faint.unwrap());
        }
        clean();
    }

    /// El sonido viaja en trozos sueltos, y uno puede adelantar a otro.
    #[test]
    fn un_paquete_que_llega_despues_de_su_siguiente_cae_en_su_sitio() {
        let tone: Vec<f32> = (0..RATE).flat_map(|i| [(i as f32 / 20.0).sin() * 0.5; CHANNELS]).collect();
        let mut packets = Vec::new();
        Packer::new().unwrap().push(&tone, OTHER_CLOCK_US, &mut |packet| packets.push(packet));
        let start = 50_000_000;
        let record = |packets: &[AudioPacket]| {
            let mut reel = Reel::new(place(), "moto g60".into());
            let data = Camera::new(TALL).shoot(DARK, true);
            let (codec, capture_us) = (Codec::H264, start);
            let picture = VideoPacket {
                frame_id: 0,
                codec,
                keyframe: true,
                recovery: false,
                capture_us,
                encoded_us: 0,
                data,
            };
            reel.picture(&picture, start);
            for packet in packets {
                // Todos tardan lo mismo menos el adelantado, que no cambia la cuenta de los relojes.
                let now = start + packet.seq as u64 * 10_000 + 30_000;
                reel.sound(packet.clone(), now);
                reel.advance(now).unwrap();
            }
            watch(&done(reel.finish(start + 1_100_000, None))[0]).sound.unwrap()
        };
        let in_order = record(&packets);
        packets.as_chunks_mut::<7>().0.iter_mut().for_each(|some| some.swap(3, 4));
        assert!(record(&packets) == in_order);
        clean();
    }

    #[test]
    fn al_girar_empieza_otra_parte_y_no_se_pierde_nada() {
        let tall = |at: f64| !(4.0..7.0).contains(&at);
        let flash = |at: f64| (3.8..4.3).contains(&at) || (8.0..8.4).contains(&at);
        let mut sim = Sim::new(place());
        sim.run(10.0, &Scene { tall, flash, ..STILL }).unwrap();
        let parts = done(sim.finish());
        let names: Vec<_> = parts.iter().map(|path| path.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["moto g60.mp4", "moto g60 (parte 2).mp4", "moto g60 (parte 3).mp4"]);
        let [first, second, third] = [0, 1, 2].map(|i| watch(&parts[i]));
        let (long, short) = (TALL.1 as u32, TALL.0 as u32);
        assert_eq!([first.sides, second.sides, third.sides], [(short, long), (long, short), (short, long)]);
        for (part, seconds) in [(&first, 4.0), (&second, 3.0), (&third, 3.0)] {
            assert!((part.seconds - seconds).abs() < 0.1, "dura {} y no {seconds}", part.seconds);
        }
        // El pitido que sonaba al girar está repartido, y el último sigue en su sitio.
        let ends = |sound: &[f32]| sound[sound.len() - RATE / 20..].iter().any(|sample| sample.abs() > 0.1);
        assert!(ends(&first.sound.unwrap()), "suena hasta el giro");
        let loud = |sound: &[f32], from: f64, to: f64| {
            let at = |seconds: f64| (seconds * RATE as f64) as usize;
            sound[at(from)..at(to)].iter().any(|sample| sample.abs() > 0.1)
        };
        let second = second.sound.unwrap();
        assert!(loud(&second, 0.05, 0.25) && !loud(&second, 0.4, 3.0), "y sigue en la otra parte");
        let (flash, beep) = (third.flashes()[0], beeps(&third.sound.unwrap())[0]);
        assert!((flash - 1.0).abs() < 0.05 && (flash - beep).abs() < 0.035, "{flash} {beep}");
        clean();
    }

    /// Sin claves de vez en cuando, el video entero dependería de la primera y no se podría avanzar por él.
    #[test]
    fn pide_claves_de_vez_en_cuando_solo_si_algo_cambia() {
        let mut sim = Sim::new(place());
        let moves = |at: f64| at < 25.0;
        sim.run(60.0, &Scene { moves, ..STILL }).unwrap();
        let rounded: Vec<_> = sim.asked.iter().map(|at| at.round()).collect();
        // La última, por lo que cambió entre la de los 20 y los 25.
        assert_eq!(rounded, [0.0, 10.0, 20.0, 30.0]);
        let path = done(sim.finish()).remove(0);
        let bytes = fs::read(&path).unwrap();
        // Y la primera, que lo es sin pedirla.
        assert_eq!(numbers(within(within(&bytes, &PICTURE_TABLE), &["stss"])).len(), 5);
        let reader = Reader::open(&path).unwrap();
        for (to, key) in [(15.0, 10.0), (24.0, 20.0), (50.0, 30.0)] {
            let seen = reader.jump(to);
            assert!((seen - key).abs() < 0.2, "al ir a los {to} s empieza en {seen}");
        }
        drop(reader);
        clean();
    }

    /// Hasta que llega una imagen completa no se puede empezar, y puede perderse la petición.
    #[test]
    fn insiste_hasta_que_llega_la_primera() {
        let mut sim = Sim::new(place());
        sim.run(3.5, &Scene { up: |_| false, ..STILL }).unwrap();
        assert_eq!(sim.asked.len(), 4, "{:?}", sim.asked);
        let film = sim.finish();
        assert!(film.parts.is_empty() && matches!(film.problem, Some(Problem::NoPicture)));
        assert_eq!(FOLDER.with_borrow(|folder| fs::read_dir(folder).unwrap().count()), 0, "no deja nada");
        clean();
    }

    /// La última imagen se queda quieta mientras tanto, y lo que sigue tiene su hora.
    #[test]
    fn un_corte_no_termina_el_video_ni_lo_descoloca() {
        let mut sim = Sim::new(place());
        let up = |at: f64| !(3.0..9.0).contains(&at);
        let flash = |at: f64| (11.0..11.5).contains(&at);
        sim.run(9.0, &Scene { up, flash, ..STILL }).unwrap();
        // Al volver, el celular empieza su video de nuevo.
        sim.key = true;
        sim.run(5.0, &Scene { up, flash, ..STILL }).unwrap();
        let parts = done(sim.finish());
        assert_eq!(parts.len(), 1);
        let watched = watch(&parts[0]);
        assert!((watched.seconds - 14.0).abs() < 0.1);
        let longest = watched.pictures.windows(2).map(|w| w[1].0 - w[0].0).fold(0.0, f64::max);
        assert!((longest - 6.0).abs() < 0.1, "la imagen quieta dura {longest}");
        let (flash, beep) = (watched.flashes()[0], beeps(&watched.sound.unwrap())[0]);
        assert!((flash - 11.0).abs() < 0.06 && (flash - beep).abs() < 0.035, "{flash} {beep}");
        clean();
    }

    /// Si no vuelve, lo que sobra al final es una imagen quieta.
    #[test]
    fn tras_un_corte_sin_vuelta_acaba_donde_se_corto() {
        let mut sim = Sim::new(place());
        let up = |at: f64| at < 3.0;
        sim.run(12.0, &Scene { up, ..STILL }).unwrap();
        let cut = sim.start_us + 3_200_000;
        let watched = watch(&done(sim.reel.finish(cut, None))[0]);
        assert!((watched.seconds - 3.2).abs() < 0.1, "dura {}", watched.seconds);
        assert!((watched.sound.unwrap().len() as f64 / RATE as f64 - 3.2).abs() < 0.1);
        clean();
    }

    #[test]
    fn si_se_acaba_el_sitio_se_guarda_lo_que_habia() {
        let mut sim = Sim::new(place());
        sim.run(6.0, &STILL).unwrap();
        ROOM.set(LEAST_FREE - 1);
        let problem = sim.run(6.0, &STILL).unwrap_err();
        assert!(matches!(problem, Problem::Full));
        let film = sim.reel.finish(sim.now_us, Some(problem));
        assert!(matches!(film.problem, Some(Problem::Full)));
        let watched = watch(&film.parts[0]);
        assert!(watched.seconds > 5.5 && watched.seconds < 11.5, "dura {}", watched.seconds);
        clean();

        // Y si ya no había, no llega a empezar.
        let mut sim = Sim::new(place());
        let problem = sim.run(1.0, &STILL).unwrap_err();
        let film = sim.reel.finish(sim.now_us, Some(problem));
        assert!(film.parts.is_empty() && matches!(film.problem, Some(Problem::Full)));
        ROOM.set(u64::MAX);
        clean();
    }

    /// Escribe hasta que se le quita el disco.
    struct Unplugged(Box<dyn Disk>, usize);

    impl Disk for Unplugged {
        fn write_at(&mut self, bytes: &[u8], at: u64) -> io::Result<()> {
            if self.1 == 0 {
                return Err(io::ErrorKind::NotConnected.into());
            }
            self.1 -= 1;
            self.0.write_at(bytes, at)
        }

        fn cut(&mut self, len: u64) -> io::Result<()> {
            self.0.cut(len)
        }
    }

    #[test]
    fn si_el_disco_deja_de_responder_se_ve_lo_que_llego_a_escribirse() {
        let unplugged = |folder: &Path, name: &str| {
            let (disk, path) = create(folder, name)?;
            Ok((Box::new(Unplugged(disk, 5)) as Box<dyn Disk>, path))
        };
        let mut sim = Sim::new(Place { create: unplugged, ..place() });
        let problem = sim.run(20.0, &STILL).unwrap_err();
        let film = sim.reel.finish(sim.now_us, Some(problem));
        assert!(matches!(film.problem, Some(Problem::Disk(_))));
        let watched = watch(&film.parts[0]);
        // El principio y cuatro fragmentos.
        assert!(watched.pictures.len() > 100, "{} cuadros", watched.pictures.len());
        clean();
    }

    #[test]
    fn sin_carpeta_donde_escribir_lo_dice_enseguida() {
        let denied = || Err(io::ErrorKind::PermissionDenied.into());
        let mut sim = Sim::new(Place { folder: denied, ..place() });
        assert!(matches!(sim.run(0.5, &STILL), Err(Problem::Disk(_))));
    }

    #[test]
    fn sin_media_foundation_se_graba_sin_sonido() {
        let mut sim = Sim::new(Place { encoder: || anyhow::bail!("falta"), ..place() });
        sim.run(3.0, &Scene { flash: |at| at > 1.0, ..STILL }).unwrap();
        let watched = watch(&done(sim.finish())[0]);
        assert!(watched.sound.is_none() && watched.pictures.len() > 80);
        clean();
    }

    /// Si el celular se reinicia, su reloj empieza de cero.
    #[test]
    fn el_reloj_del_celular_puede_empezar_de_nuevo() {
        const AHEAD: u64 = 500_000_000;
        let mut clock = PhoneClock::default();
        for (now, took, best) in [
            (10_000_000, 20_000, 20_000),
            (10_100_000, 5_000, 5_000),
            (10_200_000, 9_000, 5_000),
            (22_000_000, 8_000, 5_000),
            // Lo de hace un rato se olvida: los dos relojes ya no se llevan lo mismo.
            (33_000_000, 7_000, 7_000),
            // Y tras un silencio largo, todo.
            (90_000_000, 30_000, 30_000),
        ] {
            let captured = now - took + AHEAD;
            clock.observe(now, captured);
            assert_eq!(clock.here(captured), now - took + best, "a los {now}");
        }
        clock.observe(91_000_000, 1_000);
        assert_eq!(clock.here(1_500), 91_000_500);
    }

    /// Por el hilo de verdad y con la hora de verdad.
    #[test]
    fn el_hilo_graba_pide_la_primera_clave_y_avisa_al_terminar() {
        static PLACE: parking_lot::Mutex<Option<PathBuf>> = parking_lot::Mutex::new(None);
        let folder = some_folder();
        *PLACE.lock() = Some(folder.clone());
        let place = Place::new(|| Ok(PLACE.lock().clone().unwrap()));
        let ((ask, asked), (tell, told)) = (unbounded(), unbounded());
        let id = DeviceId([1; 16]);
        let mut recorder = Recorder::start(
            (id, "moto g60"),
            1,
            place,
            move || _ = ask.send(()),
            move |news| _ = tell.send(news),
        )
        .unwrap();
        asked.recv_timeout(Duration::from_secs(10)).expect("no pidió la primera imagen");
        let mut camera = Camera::new(TALL);
        for i in 0..40 {
            let data = camera.shoot(DARK, i == 0);
            assert_eq!(Picture::read(&data).headers.is_some(), i == 0);
            recorder.picture(&VideoPacket {
                frame_id: i,
                codec: Codec::H264,
                keyframe: i == 0,
                recovery: false,
                capture_us: mono_us(),
                encoded_us: 0,
                data,
            });
            thread::sleep(Duration::from_millis(15));
        }
        assert!(recorder.elapsed() > Duration::from_millis(500));
        let ended = recorder.stop(None);
        let News::Ended(film) = told.recv_timeout(Duration::from_secs(10)).unwrap() else {
            panic!("sin sonido")
        };
        assert!(ended.recv_timeout(Duration::from_secs(10)) == Err(RecvTimeoutError::Disconnected));
        let parts = done(film);
        assert_eq!(watch(&parts[0]).pictures.len(), 40);
        assert!(parts[0].file_name().unwrap().to_str().unwrap().starts_with("moto g60 20"));
        fs::remove_dir_all(folder).unwrap();
    }

    const START_US: u64 = 50_000_000;

    /// Lo que llega en esos segundos: un cuadro cada décima y un tono sin ningún silencio.
    fn arrivals(seconds: usize) -> Vec<(u64, Item)> {
        let mut camera = Camera::new(TALL);
        let mut arrived = Vec::new();
        for i in 0..seconds as u32 * 10 {
            let (keyframe, capture_us) = (i == 0, START_US + i as u64 * 100_000);
            let data = camera.shoot(DARK, keyframe);
            let (codec, recovery, encoded_us) = (Codec::H264, false, 0);
            let packet = VideoPacket { frame_id: i, codec, keyframe, recovery, capture_us, encoded_us, data };
            arrived.push((capture_us, Item::Picture(packet, capture_us)));
        }
        let samples = |i: usize| [(TAU * i as f32 / 100.0).sin() * 0.5; CHANNELS];
        let tone: Vec<f32> = (0..seconds * RATE).flat_map(samples).collect();
        let end_us = OTHER_CLOCK_US + seconds as u64 * 1_000_000;
        Packer::new().unwrap().push(&tone, end_us, &mut |packet| {
            let at = START_US + LEAST_US + packet.capture_us - OTHER_CLOCK_US;
            arrived.push((at, Item::Sound(packet, at)));
        });
        arrived.sort_by_key(|(at, _)| *at);
        arrived
    }

    /// Lo que hace el hilo si, nada más empezar, tiene todo eso esperando y su reloj ya marca `now_us`.
    fn read_late(arrived: Vec<(u64, Item)>, now_us: u64) -> Film {
        CLOCK.set([START_US, now_us]);
        let (items, queue) = unbounded();
        arrived.into_iter().for_each(|(_, item)| items.send(item).unwrap());
        drop(items);
        run(place(), "moto g60".into(), &queue, &AtomicUsize::default(), &|| (), &|_| ())
    }

    /// Mientras el disco no responde, la imagen y el sonido esperan. Al leerlos ya es más tarde, y no por eso hubo
    /// silencio.
    #[test]
    fn lo_que_espero_al_disco_no_se_queda_sin_sonido() {
        let end = START_US + 6_000_000;
        let mut arrived = arrivals(6);
        arrived.push((end, Item::Stop(end, None)));
        let watched = watch(&done(read_late(arrived, end))[0]);
        assert_eq!(watched.pictures.len(), 60);
        let sound = watched.sound.unwrap();
        let mute = |ms: &&[f32]| ms.iter().all(|sample| sample.abs() < 0.1);
        let silent = sound.chunks(RATE / 100).filter(mute).count() as f64 / 100.0;
        assert!(
            (watched.seconds - 6.0).abs() < 0.1 && silent < 0.1,
            "de {} s, {silent} mudos",
            watched.seconds
        );
        clean();
    }

    /// El reloj también cuenta lo que durmió. Llenarlo de silencio, y de una imagen quieta, no acabaría nunca.
    #[test]
    fn si_el_pc_se_duerme_el_video_acaba_donde_se_durmio() {
        const NAP_US: u64 = 600_000_000;
        let awake = START_US + 2_000_000 + NAP_US;
        // Se entera porque al despertar ya es otra hora, o por lo primero que llega entonces.
        let mut told = arrivals(2);
        told.push((awake, Item::Stop(awake, Some(Problem::Away))));
        for arrived in [arrivals(2), told] {
            let film = read_late(arrived, awake);
            assert!(matches!(film.problem, Some(Problem::Away)), "{:?}", film.problem);
            let watched = watch(&film.parts[0]);
            assert!((watched.seconds - 2.0).abs() < 0.2, "dura {}", watched.seconds);
            assert_eq!(watched.pictures.len(), 20, "lo de antes está entero");
            clean();
        }
        // Un tirón del equipo, por largo que sea, no termina nada.
        let pause = START_US + 40_000_000;
        let mut arrived = arrivals(2);
        arrived.push((pause, Item::Stop(pause, None)));
        let watched = watch(&done(read_late(arrived, pause))[0]);
        assert!((watched.seconds - 40.0).abs() < 0.1, "dura {}", watched.seconds);
        clean();
    }

    /// Que el PC se bloqueara explica dónde acaba el video, pero no que falte.
    #[test]
    fn si_no_quedo_nada_grabado_no_se_dice_que_quedo() {
        let film = read_late(vec![(START_US, Item::Stop(START_US, Some(Problem::Away)))], START_US);
        assert!(film.parts.is_empty() && matches!(film.problem, Some(Problem::NoPicture)));
    }

    /// Con el disco parado no puede crecer sin límite, ni guardar cuadros que se apoyan en uno que falta.
    #[test]
    fn si_el_disco_no_da_abasto_se_salta_hasta_una_imagen_completa() {
        let (items, queue) = unbounded();
        let mut recorder = Recorder {
            id: DeviceId([1; 16]),
            number: 1,
            cut_us: None,
            since: Instant::now(),
            items,
            waiting: Arc::default(),
            skipping: false,
            ended: bounded(0).1,
            now: mono_us,
        };
        let mut send = |keyframe, megabytes: usize| {
            let data = vec![0; megabytes << 20];
            recorder.picture(&VideoPacket {
                frame_id: 0,
                codec: Codec::H264,
                keyframe,
                recovery: false,
                capture_us: 0,
                encoded_us: 0,
                data,
            });
            queue.len()
        };
        assert_eq!([send(true, 30), send(false, 30), send(false, 10), send(false, 1)], [1, 2, 2, 2]);
        assert_eq!([send(true, 2), send(false, 1)], [3, 4]);
    }

    /// Lo que se graba es lo que se manda, sin tocar un byte.
    #[test]
    fn la_imagen_no_se_recomprime() {
        let mut camera = Camera::new(TALL);
        let shots: Vec<_> = (0..5).map(|i| camera.shoot(DARK + i * 9, i == 0)).collect();
        let mut reel = Reel::new(place(), "moto g60".into());
        for (i, data) in (0..).zip(&shots) {
            let now = 5_000_000 + i * 20_000;
            let packet = VideoPacket {
                frame_id: i as u32,
                codec: Codec::H264,
                keyframe: i == 0,
                recovery: false,
                capture_us: now,
                encoded_us: 0,
                data: data.clone(),
            };
            reel.picture(&packet, now);
        }
        let bytes = fs::read(&done(reel.finish(5_100_000, None))[0]).unwrap();
        let expected: Vec<u8> = shots.iter().flat_map(|data| h264::Picture::read(data).data).collect();
        assert!(bytes.windows(expected.len()).any(|all| all == expected));
        clean();
    }
}
