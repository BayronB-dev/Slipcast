//! La prueba del video de este PC: si se deja capturar cada pantalla y qué hace de verdad cada codificador. Es
//! la misma para «Probar el video», que lanza el servicio, y para `Prueba de Slipcast.exe`.
//!
//! Cada cosa se prueba en otro proceso, porque hay controladores que se caen o se cuelgan: queda anotado y se
//! sigue con la siguiente. No mira nada de lo que hay en la pantalla: codifica un texto inventado.

use super::capture::{duplicate, Desktop};
use super::convert::{Converter, Rotation};
use super::encoder::{self, threads, EncoderConfig, Frame, Limits, VideoEncoder};
use super::explain;
use super::gpu::Gpu;
use super::screens::{Card, Layout, Place, NVIDIA};
use super::source::{Source, Trouble};
use super::synthetic::{texture, Page};
use crate::agent::desktop::follow_input_desktop;
use crate::service::launch::Child;
use crate::win;
use anyhow::{bail, Context, Result};
use mirror_proto::ipc::{RateMode, Via, VideoStep};
use mirror_proto::language::{both, Both, Language};
use mirror_proto::say;
use mirror_proto::session::{Codec, Quality};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BOX};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::{GetLocalTime, OSVERSIONINFOW};
use windows::Win32::System::Threading::{GetExitCodeProcess, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

/// Lo que se espera a que termine cada cosa. Tardan unos tres segundos, y el servicio espera un minuto a todas.
const PATIENCE: Duration = Duration::from_secs(12);
const SIZE: (u32, u32) = (1920, 1080);
const BIG: (u32, u32) = (3840, 2160);
const FPS: u32 = 60;
const FAST: u32 = 20_000_000;
const SLOW: u32 = 5_000_000;

/// Una de las cosas que se prueban.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    /// Capturar esa pantalla.
    Capture(usize),
    /// Un codificador de esa tarjeta.
    Encoder(usize, VideoStep),
}

/// Lo que se va anotando, en orden. Si lo último no es [`Note::Done`], la prueba se cortó ahí.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Note {
    Machine(Machine),
    Testing(Piece),
    Tested(Piece, Outcome),
    Done,
    /// Ni siquiera empezó, y por qué. Lo anota quien la lanza.
    Unable(Both),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub mirror: String,
    pub date: Date,
    pub windows: String,
    pub processor: String,
    pub threads: usize,
    pub on_battery: bool,
    pub cards: Vec<Card>,
    pub screens: Vec<ScreenFacts>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Date {
    pub year: u16,
    pub month: u16,
    pub day: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenFacts {
    pub card: usize,
    pub width: u16,
    pub height: u16,
    pub refresh_hz: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Captured {
        first_ms: f32,
        images: u32,
    },
    Encoded(EncoderFacts),
    /// Qué estaba haciendo y qué pasó.
    Failed(Both, Both),
}

/// Lo que hizo un codificador con un texto a 1080p y 60 cuadros.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EncoderFacts {
    /// Quién dice ser y qué ajustes no acepta.
    pub name: Both,
    pub open_ms: f32,
    pub first_ms: f32,
    /// Lo que tarda cada cuadro: la mediana y el que solo superan cinco de cada cien.
    pub p50_ms: f32,
    pub p95_ms: f32,
    /// Lo que sale pidiendo [`FAST`] y [`SLOW`].
    pub mbps: (f32, f32),
    /// El cuadro en el que cambia toda la imagen, como al pasar a otra ventana.
    pub change_kb: u32,
    /// Lo que ocupa cada cuadro cuando la imagen lleva un rato quieta.
    pub still_bytes: usize,
    /// Claves que nadie pidió.
    pub extra_keys: u32,
    pub big: Big,
}

/// Lo que tarda cada cuadro en 4K.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Big {
    #[default]
    Untested,
    Ms(f32),
    /// No puede, y por qué.
    Failed(Both),
}

/// `slipcast-host prueba`, con los argumentos que le sigan:
/// - `--resultado <archivo>`: anota ahí lo que va pasando, en lugar de contarlo al final.
/// - `--pieza <cuál> --anotar <archivo> [--bibliotecas todas]`: prueba solo eso, y si se le dice, cargando las
///   bibliotecas de donde sea. Lo usa este mismo programa.
pub fn run(args: Vec<String>) -> Result<()> {
    let mut args = args.into_iter();
    let (mut result, mut piece, mut anywhere) = (None, None, false);
    while let Some(name) = args.next() {
        let value = args.next().with_context(|| format!("falta el valor de {name}"))?;
        match name.as_str() {
            "--resultado" | "--anotar" => result = Some(PathBuf::from(value)),
            "--pieza" => piece = Some(serde_json::from_str::<Piece>(&value).context("esa pieza no existe")?),
            "--bibliotecas" => anywhere = value == "todas",
            _ => bail!("prueba no entiende «{name}»"),
        }
    }
    let mut notes = Vec::new();
    match (piece, result) {
        (Some(piece), Some(path)) => test(piece, anywhere, &mut Diary::create(&path)?)?,
        (Some(_), None) => bail!("falta --anotar"),
        (None, Some(path)) => {
            let mut diary = Diary::create(&path)?;
            let notes = path.with_extension("pieza");
            everything(&notes, &AtomicBool::new(false), |note, _| diary.write(&note))?;
        }
        (None, None) => {
            everything(&temporary(), &AtomicBool::new(false), |note, _| notes.push(note))?;
            println!("{}", report(&notes));
        }
    }
    Ok(())
}

/// Con qué argumentos la lanza el servicio en la sesión de la persona. Va escribiendo en `result` lo que hace:
/// si algo la corta, ahí queda hasta dónde llegó.
pub fn arguments(result: &Path) -> Vec<String> {
    vec!["prueba".into(), "--resultado".into(), result.to_string_lossy().into_owned()]
}

/// Una línea por anotación, y cada una al disco en el acto: puede ser la última.
struct Diary(File);

impl Diary {
    fn create(path: &Path) -> Result<Self> {
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(path);
        Ok(Self(file.context(both("no se puede escribir el resultado", "the result can't be written"))?))
    }

    fn write(&mut self, note: &impl Serialize) {
        let line = serde_json::to_string(note).unwrap_or_default() + "\n";
        let _ = self.0.write_all(line.as_bytes()).and_then(|()| self.0.sync_data());
    }
}

/// Lo que se entienda de cada línea: la última puede estar a medias.
fn read<T: for<'a> Deserialize<'a>>(text: &str) -> Vec<T> {
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

// ---------------------------------------------------------------- Quien reparte

/// Dónde puede escribir cada proceso cuando lo prueba una persona. El servicio, en cambio, tiene su carpeta
/// cerrada: en la temporal de Windows, cualquier programa podría haber puesto antes un archivo con ese nombre.
pub fn temporary() -> PathBuf {
    std::env::temp_dir().join(format!("mirror-prueba-{}.txt", std::process::id()))
}

/// Lo prueba todo, y cuenta cada cosa cuando pasa, con lo que lleva hecho de 0 a 1. En `notes` va escribiendo
/// cada proceso lo suyo.
pub fn everything(notes: &Path, stop: &AtomicBool, mut tell: impl FnMut(Note, f32)) -> Result<()> {
    let machine = machine()?;
    let pieces = pieces(&machine);
    tell(Note::Machine(machine), 0.0);
    let exe = std::env::current_exe()
        .context(both("no se sabe dónde está este programa", "it isn't known where this program is"))?;
    // Con los permisos del servicio, las bibliotecas nunca se buscan en otro sitio: quien pudiera dejar allí una
    // la vería cargada con ellos.
    let volunteer = !win::is_system();
    for (at, piece) in pieces.iter().enumerate() {
        tell(Note::Testing(*piece), at as f32 / pieces.len() as f32);
        let from = Instant::now();
        let Some(mut outcome) = delegate(&exe, notes, *piece, false, stop) else { return Ok(()) };
        let retry = volunteer && from.elapsed() < PATIENCE / 2;
        if let (Outcome::Failed(_, what), Piece::Encoder(..), true) = (&mut outcome, piece, retry) {
            // Slipcast solo deja cargar bibliotecas de sitios seguros, y a algún controlador podría faltarle una.
            let Some(again) = delegate(&exe, notes, *piece, true, stop) else { return Ok(()) };
            if matches!(again, Outcome::Encoded(_)) {
                *what = both(
                    format!("{what}; sin limitar de dónde salen las bibliotecas, sí funciona"),
                    format!("{what:+}; it does work when libraries can come from anywhere"),
                );
            }
        }
        tell(Note::Tested(*piece, outcome), (at + 1) as f32 / pieces.len() as f32);
    }
    tell(Note::Done, 1.0);
    Ok(())
}

fn pieces(machine: &Machine) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = (0..machine.screens.len()).map(Piece::Capture).collect();
    let has_screens = |card: usize| machine.screens.iter().any(|screen| screen.card == card);
    let mut windows = None;
    for (at, card) in machine.cards.iter().enumerate() {
        // Una pantalla virtual hace que Windows cuente dos veces la misma tarjeta.
        let repeated = machine.cards.iter().enumerate().any(|(other, same)| {
            other != at && same == card && (has_screens(other) || !has_screens(at) && other < at)
        });
        if repeated && !has_screens(at) {
            continue;
        }
        windows = windows.or(has_screens(at).then_some(at));
        let mut add = |via, codec, rate| pieces.push(Piece::Encoder(at, VideoStep { via, codec, rate }));
        for codec in [Codec::H264, Codec::Hevc] {
            if card.vendor == NVIDIA {
                add(Via::Nvenc, codec, RateMode::Driver);
            }
            if !card.software {
                add(Via::Vendor, codec, RateMode::Own);
                add(Via::Vendor, codec, RateMode::Driver);
            }
        }
    }
    // El de Windows da igual en qué tarjeta: con una basta, y mejor la que lleva las pantallas.
    for rate in [RateMode::Own, RateMode::Driver] {
        let step = VideoStep { via: Via::Windows, codec: Codec::H264, rate };
        pieces.push(Piece::Encoder(windows.unwrap_or(0), step));
    }
    pieces
}

/// Prueba una cosa en otro proceso. `None` si hubo que dejarlo.
fn delegate(exe: &Path, notes: &Path, piece: Piece, anywhere: bool, stop: &AtomicBool) -> Option<Outcome> {
    let which = serde_json::to_string(&piece).unwrap_or_default();
    let libraries = if anywhere { "todas" } else { "seguras" };
    let path = notes.to_string_lossy();
    let args = ["prueba", "--pieza", which.as_str(), "--anotar", path.as_ref(), "--bibliotecas", libraries];
    let args = args.map(str::to_owned);
    let child = match Child::launch(exe, &args, None) {
        Ok(child) => child,
        Err(error) => return Some(Outcome::Failed(both("lanzar", "launching"), win::reason(&error))),
    };
    let deadline = Instant::now() + PATIENCE;
    let given_up = || stop.load(Ordering::Relaxed);
    while !child.wait(Duration::from_millis(50)) && !given_up() && Instant::now() < deadline {}
    let ended = child.wait(Duration::ZERO);
    let mut code = 0;
    let _ = unsafe { GetExitCodeProcess(child.handle(), &mut code) };
    drop(child);
    let told = read::<Told>(&std::fs::read_to_string(notes).unwrap_or_default());
    let _ = std::fs::remove_file(notes);
    let end = if ended {
        both(format!("se cayó (0x{code:08X})"), format!("it crashed (0x{code:08X})"))
    } else {
        both("se quedó colgado", "it hung")
    };
    (!given_up()).then(|| conclude(told, end))
}

/// Cómo fue, según lo que llegó a anotar. `end`: cómo acabó el proceso, si no le dio tiempo a contarlo.
fn conclude(mut told: Vec<Told>, end: Both) -> Outcome {
    match told.pop() {
        Some(Told::Ended(outcome)) => outcome,
        None => Outcome::Failed(starting(), end),
        Some(Told::Doing(what)) => match told.pop() {
            // Solo le faltaba el 4K: lo demás ya estaba medido, y vale.
            Some(Told::Ended(Outcome::Encoded(facts))) => {
                Outcome::Encoded(EncoderFacts { big: Big::Failed(end), ..facts })
            }
            _ => Outcome::Failed(what, end),
        },
    }
}

fn machine() -> Result<Machine> {
    // Sin esto Windows da medidas escaladas.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let layout = Layout::read()?;
    let card = |place: Place| layout.places.iter().position(|known| *known == place).unwrap_or(0);
    let screens = layout.screens.iter().map(|screen| ScreenFacts {
        card: card(screen.place),
        width: screen.info.width,
        height: screen.info.height,
        refresh_hz: screen.info.refresh_hz,
    });
    let mut power = SYSTEM_POWER_STATUS::default();
    let _ = unsafe { GetSystemPowerStatus(&mut power) };
    Ok(Machine {
        mirror: env!("CARGO_PKG_VERSION").into(),
        date: today(),
        windows: windows_version(),
        processor: registry(w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), w!("ProcessorNameString"))
            .unwrap_or_default(),
        threads: threads(),
        on_battery: power.ACLineStatus == 0,
        cards: layout.places.iter().map(|place| Card::of(&place.adapter()?)).collect::<Result<_>>()?,
        screens: screens.collect(),
    })
}

fn today() -> Date {
    let now = unsafe { GetLocalTime() };
    Date { year: now.wYear, month: now.wMonth, day: now.wDay }
}

/// «23 de diciembre», o «December 23».
fn day_of(date: Date, language: Language) -> String {
    let months = language.pick(
        [
            "enero",
            "febrero",
            "marzo",
            "abril",
            "mayo",
            "junio",
            "julio",
            "agosto",
            "septiembre",
            "octubre",
            "noviembre",
            "diciembre",
        ],
        [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ],
    );
    let month = months.get((date.month as usize).wrapping_sub(1)).copied().unwrap_or_default();
    say!(language, "{day} de {month}", "{month} {day}", day = date.day)
}

windows::core::link!("ntdll.dll" "system" fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32);

/// Compilación y edición: a las «N» les falta Media Foundation.
fn windows_version() -> String {
    let mut info =
        OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    unsafe { RtlGetVersion(&mut info) };
    let edition = registry(w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), w!("EditionID"));
    let (major, minor, build) = (info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber);
    format!("Windows {major}.{minor}.{build} {}", edition.unwrap_or_default())
}

fn registry(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut text = [0u16; 256];
    let mut size = size_of_val(&text) as u32;
    let read = unsafe {
        let target = Some(text.as_mut_ptr().cast());
        RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, None, target, Some(&mut size))
    };
    let len = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    read.is_ok().then(|| String::from_utf16_lossy(&text[..len]).trim().to_owned())
}

// ---------------------------------------------------------------- Quien prueba

/// Lo que va anotando quien prueba una sola cosa.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Told {
    Doing(Both),
    Ended(Outcome),
}

/// Lo primero que hace cada proceso.
fn starting() -> Both {
    both("empezar", "starting")
}

/// En las mismas condiciones que el agente: sin ellas, lo que saliera aquí no diría nada de Slipcast.
fn test(piece: Piece, anywhere: bool, diary: &mut Diary) -> Result<()> {
    // Si no se puede, se notará al capturar, y los codificadores se prueban igual.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if !anywhere {
        win::restrict_dll_search();
    }
    win::raise_process_priority();
    win::raise_priority(THREAD_PRIORITY_TIME_CRITICAL);
    let mut doing = starting();
    let mut told = |what: Both| {
        doing = what.clone();
        diary.write(&Told::Doing(what));
    };
    let outcome = match piece {
        Piece::Capture(screen) => capture(screen, &mut told),
        Piece::Encoder(card, step) => measure(card, step, &mut told).map(Outcome::Encoded),
    };
    let outcome = outcome.unwrap_or_else(|error| Outcome::Failed(doing, explain(&error)));
    diary.write(&Told::Ended(outcome.clone()));
    // Lo que más puede atascar a una tarjeta modesta va al final, con lo demás ya anotado.
    if let (Piece::Encoder(card, step), Outcome::Encoded(facts)) = (piece, outcome) {
        let limit = Limits::of(step).size;
        if limit.0 >= BIG.0 && limit.1 >= BIG.1 {
            diary.write(&Told::Doing(both("4K", "4K")));
            let big = big(card, step).map_or_else(|error| Big::Failed(explain(&error)), Big::Ms);
            diary.write(&Told::Ended(Outcome::Encoded(EncoderFacts { big, ..facts })));
        }
    }
    Ok(())
}

fn opening_card() -> Both {
    both("abrir la tarjeta", "opening the graphics card")
}

fn capture(screen: usize, doing: &mut dyn FnMut(Both)) -> Result<Outcome> {
    doing(opening_card());
    follow_input_desktop().context(both("no se pudo seguir al escritorio", "couldn't follow the desktop"))?;
    let layout = Layout::read()?;
    let wanted = layout
        .screens
        .get(screen)
        .context(both("esa pantalla ya no está", "that screen is no longer there"))?;
    let gpu = Gpu::open_on(wanted.place)?;
    doing(both("pedir la captura", "requesting the capture"));
    // Aparte, para que quede el código de error tal como lo da Windows.
    drop(duplicate(&gpu, wanted)?);
    doing(both("capturar", "capturing"));
    let from = Instant::now();
    let mut desktop = Desktop::default();
    desktop.place(screen as u8)?;
    let mut open = desktop.open(&gpu, screen as u8).map(|_| ());
    let (mut first, mut images) = (None, 0);
    while from.elapsed() < Duration::from_millis(1500) {
        let update = open.and_then(|()| desktop.next(Duration::from_millis(20)));
        open = match update {
            Ok(update) => {
                images += update.image.is_some() as u32;
                first = first.or(update.image.map(|_| from.elapsed()));
                Ok(())
            }
            Err(Trouble::Lost) => desktop.open(&gpu, screen as u8).map(|_| ()),
            Err(Trouble::Denied) => {
                bail!(both("Windows no da permiso para verla", "Windows doesn't allow viewing it"))
            }
            Err(Trouble::NoScreen) => bail!(both("está apagada", "it's turned off")),
            Err(Trouble::NoEncoder) => bail!(both("sin codificador", "no encoder")),
            Err(Trouble::OtherGpu(error) | Trouble::Failed(error)) => return Err(error),
        };
    }
    let first = first.context(both("no llegó ninguna imagen", "no image arrived"))?;
    Ok(Outcome::Captured { first_ms: ms(first), images })
}

fn ms(time: Duration) -> f32 {
    time.as_secs_f32() * 1e3
}

/// Un texto que se desplaza, con su convertidor y su codificador.
struct Bench {
    page: ID3D11Texture2D,
    view: ID3D11Texture2D,
    converter: Converter,
    encoder: Box<dyn VideoEncoder>,
    size: (u32, u32),
    stamp: u64,
}

impl Bench {
    fn new(gpu: &Gpu, step: VideoStep, size: (u32, u32)) -> Result<Self> {
        let page = Page::text(size.0, size.1 * 2, 11);
        let page = texture(gpu, size.0, size.1 * 2, &page.pixels)?;
        let view = texture(gpu, size.0, size.1, &vec![0; (size.0 * size.1) as usize])?;
        let converter = Converter::new(gpu, size, Rotation::None, size)?;
        let (width, height) = size;
        let quality = Quality::Auto;
        let config = EncoderConfig { codec: step.codec, width, height, fps: FPS, bitrate_bps: FAST, quality };
        let encoder = encoder::open(step, gpu, converter.output(), config, None)?;
        Ok(Self { page, view, converter, encoder, size, stamp: 0 })
    }

    /// Codifica la página desde la fila `top`, y dice lo que tardó desde que la imagen estaba lista.
    fn encode(&mut self, gpu: &Gpu, top: u32, keyframe: bool, changed: f32) -> Result<(usize, bool, f32)> {
        let (width, height) = self.size;
        let rows = D3D11_BOX { left: 0, top, front: 0, right: width, bottom: top + height, back: 1 };
        unsafe { gpu.context.CopySubresourceRegion(&self.view, 0, 0, 0, 0, &self.page, 0, Some(&rows)) };
        let from = Instant::now();
        self.converter.convert(gpu, &self.view)?;
        let encoded = self.encoder.encode(Frame { stamp: self.stamp, keyframe, changed })?;
        self.stamp += 1;
        Ok((encoded.data.len(), encoded.keyframe, ms(from.elapsed())))
    }
}

fn open_card(card: usize) -> Result<Gpu> {
    let layout = Layout::read()?;
    let place =
        layout.places.get(card).context(both("esa tarjeta ya no está", "that card is no longer there"))?;
    let gpu = Gpu::open_on(*place)?;
    gpu.boost_clocks(true);
    Ok(gpu)
}

fn measure(card: usize, step: VideoStep, doing: &mut dyn FnMut(Both)) -> Result<EncoderFacts> {
    const PERIOD: Duration = Duration::from_micros(1_000_000 / FPS as u64);
    doing(opening_card());
    let gpu = open_card(card)?;
    doing(both("abrir el codificador", "opening the encoder"));
    let from = Instant::now();
    let mut bench = Bench::new(&gpu, step, SIZE)?;
    let mut facts =
        EncoderFacts { name: bench.encoder.describe(), open_ms: ms(from.elapsed()), ..Default::default() };
    doing(both("primer cuadro", "encoding the first frame"));
    facts.first_ms = bench.encode(&gpu, 0, false, 1.0)?.2;

    let (mut next, mut times, mut extra) = (Instant::now(), Vec::new(), 0);
    // Los bytes de cada cuadro, a su ritmo. `top` dice por qué fila va la página en cada uno.
    let mut play =
        |bench: &mut Bench, count: u32, top: &dyn Fn(u32) -> u32, changed: f32| -> Result<Vec<usize>> {
            let mut sizes = Vec::new();
            for at in 0..count {
                next = (next + PERIOD).max(Instant::now());
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
                let (bytes, keyframe, time) = bench.encode(&gpu, top(at), false, changed)?;
                extra += keyframe as u32;
                times.push(time);
                sizes.push(bytes);
            }
            Ok(sizes)
        };
    let mbps = |sizes: &[usize]| {
        let settled = &sizes[sizes.len() / 3..];
        settled.iter().sum::<usize>() as f32 * 8.0 * FPS as f32 / settled.len() as f32 / 1e6
    };
    doing(both("moverse a 20 Mbps", "moving at 20 Mbps"));
    facts.mbps.0 = mbps(&play(&mut bench, 45, &|at| at * 5, 1.0)?);
    doing(both("quedarse quieto", "holding still"));
    play(&mut bench, 10, &|_| 220, 0.0)?;
    doing(both("cambiar de ventana", "switching windows"));
    facts.change_kb = play(&mut bench, 1, &|_| 900, 1.0)?.iter().sum::<usize>() as u32 / 1024;
    play(&mut bench, 10, &|_| 900, 0.0)?;
    doing(both("moverse a 5 Mbps", "moving at 5 Mbps"));
    bench.encoder.set_bitrate(SLOW)?;
    facts.mbps.1 = mbps(&play(&mut bench, 45, &|at| 900 - at * 5, 1.0)?);
    doing(both("volver a quedarse quieto", "holding still again"));
    // Con poca tasa no le daría tiempo a afinarse del todo, y lo que interesa es lo que gasta después.
    bench.encoder.set_bitrate(FAST)?;
    facts.still_bytes = play(&mut bench, 40, &|_| 680, 0.0)?.pop().unwrap_or(0);
    doing(both("dar una clave", "giving a keyframe"));
    bench.encode(&gpu, 680, true, 0.0)?;
    times.sort_unstable_by(f32::total_cmp);
    let at = |percent: usize| times[(times.len() - 1) * percent / 100];
    (facts.p50_ms, facts.p95_ms, facts.extra_keys) = (at(50), at(95), extra);
    Ok(facts)
}

/// Los milisegundos que tarda cada cuadro en 4K.
fn big(card: usize, step: VideoStep) -> Result<f32> {
    let gpu = open_card(card)?;
    let mut bench = Bench::new(&gpu, step, BIG)?;
    let mut times =
        (0..8).map(|at| Ok(bench.encode(&gpu, at * 5, false, 1.0)?.2)).collect::<Result<Vec<_>>>()?;
    times.sort_unstable_by(f32::total_cmp);
    Ok(times[times.len() / 2])
}

// ---------------------------------------------------------------- Lo que se cuenta

/// Cuántos cuadros por segundo dará Slipcast en este PC. `None` si no podrá mostrar su pantalla.
fn verdict(notes: &[Note]) -> Option<(u32, f32)> {
    let machine = notes.iter().find_map(|note| match note {
        Note::Machine(machine) => Some(machine),
        _ => None,
    })?;
    let captured = notes.iter().find_map(|note| match note {
        Note::Tested(Piece::Capture(screen), Outcome::Captured { .. }) => machine.screens.get(*screen),
        _ => None,
    })?;
    // En el mismo orden en que los probará el agente.
    let card = machine.cards.get(captured.card)?;
    encoder::steps(card.vendor, card.software).into_iter().find_map(|step| {
        notes.iter().find_map(|note| match note {
            Note::Tested(Piece::Encoder(at, tested), Outcome::Encoded(facts))
                if *tested == step && (*at == captured.card || step.via == Via::Windows) =>
            {
                let enough = if facts.p95_ms > 14.0 { 30 } else { 60 };
                Some((Limits::of(step).fps.min(enough), facts.p50_ms))
            }
            _ => None,
        })
    })
}

/// El archivo de los voluntarios: arriba lo que entiende cualquiera y debajo lo que se midió. Como su ventana, solo en
/// español.
pub fn report(notes: &[Note]) -> String {
    const LANGUAGE: Language = Language::Es;
    let mut text = match (verdict(notes), notes.contains(&Note::Done)) {
        (_, false) => "La prueba no llegó a terminar. Debajo dice hasta dónde llegó.".to_owned(),
        (Some((fps, _)), _) => {
            format!("Este PC es compatible con Slipcast: {fps} cuadros por segundo.")
        }
        (None, _) => "Este PC todavía no es compatible con Slipcast.".to_owned(),
    };
    text += "\n\nLo que sigue son las medidas, para quien hace Slipcast. No dicen quién eres ni qué tenías abierto.\n\n";
    for note in notes {
        match note {
            Note::Machine(machine) => describe(&mut text, machine),
            Note::Testing(piece) if notes.last() == Some(note) => {
                let _ = writeln!(text, "{}: se cortó aquí", title(*piece, LANGUAGE));
            }
            Note::Tested(piece, outcome) => {
                let _ = writeln!(text, "{}: {}", title(*piece, LANGUAGE), detail(outcome, LANGUAGE));
            }
            _ => {}
        }
    }
    // El Bloc de notas de los Windows más viejos no separa las líneas de otra manera.
    text.replace('\n', "\r\n")
}

fn describe(text: &mut String, machine: &Machine) {
    let Machine { mirror, date, windows, processor, threads, .. } = machine;
    let power = if machine.on_battery { ", con batería" } else { "" };
    let date = format!("{} de {}", day_of(*date, Language::Es), date.year);
    let _ = writeln!(text, "Slipcast {mirror}, {date}\n{windows}\n{processor}, {threads} hilos{power}");
    for (at, card) in machine.cards.iter().enumerate() {
        let Card { name, driver, vendor, device, .. } = card;
        let software = if card.software { ", por software" } else { "" };
        let _ = writeln!(text, "Tarjeta {}: {name} ({vendor:04X}:{device:04X}), {driver}{software}", at + 1);
    }
    for (at, screen) in machine.screens.iter().enumerate() {
        let ScreenFacts { card, width, height, refresh_hz } = screen;
        let _ =
            writeln!(text, "Pantalla {}: {width}x{height} a {refresh_hz} Hz, tarjeta {}", at + 1, card + 1);
    }
    text.push('\n');
}

fn title(piece: Piece, language: Language) -> String {
    match piece {
        Piece::Capture(screen) => {
            say!(language, "Capturar la pantalla {}", "Capture screen {}", screen + 1)
        }
        Piece::Encoder(card, VideoStep { via, codec, rate }) => {
            let via = match via {
                Via::Nvenc => say!(language, "Tarjeta {} con NVENC", "Card {} with NVENC", card + 1),
                Via::Vendor => say!(language, "Tarjeta {} por Windows", "Card {} through Windows", card + 1),
                Via::Windows => language.pick("Windows en el procesador", "Windows on the processor").into(),
            };
            let codec = match codec {
                Codec::H264 => "H.264",
                Codec::Hevc => "HEVC",
            };
            let rate = match rate {
                RateMode::Own => language.pick("tasa propia", "bitrate set by Slipcast"),
                RateMode::Driver => language.pick("tasa del controlador", "bitrate set by the driver"),
            };
            format!("{via}, {codec}, {rate}")
        }
    }
}

fn detail(outcome: &Outcome, language: Language) -> String {
    let number = |number, decimals| decimal(number, decimals, language);
    match outcome {
        Outcome::Captured { first_ms, images } => say!(
            language,
            "bien; primera imagen a los {} ms, {images} en segundo y medio",
            "OK; first image after {} ms, {images} in a second and a half",
            number(*first_ms, 0)
        ),
        Outcome::Failed(doing, what) => {
            let what = what.text(language).replace(['\r', '\n'], " ");
            say!(language, "FALLA al {}: {what}", "FAILED while {}: {what}", doing.text(language))
        }
        Outcome::Encoded(facts) => {
            let keys = match facts.extra_keys {
                0 => String::new(),
                1 => language.pick(", una clave de más", ", one extra keyframe").into(),
                keys => say!(language, ", {keys} claves de más", ", {keys} extra keyframes"),
            };
            let big = match &facts.big {
                Big::Untested => String::new(),
                Big::Ms(ms) => format!(", 4K {} ms", number(*ms, 1)),
                Big::Failed(why) => say!(language, ", en 4K falla: {}", ", 4K fails: {}", why.text(language)),
            };
            say!(
                language,
                "{}/{} ms por cuadro; abre en {} ms y da el primero en {}; de 20 y 5 Mbps salen {} y {}; \
                 cambio de ventana {} KB, quieta {} bytes{keys}{big} [{}]",
                "{}/{} ms per frame; opens in {} ms and gives the first one in {}; of 20 and 5 Mbps it uses {} \
                 and {}; window change {} KB, still image {} bytes{keys}{big} [{}]",
                number(facts.p50_ms, 2),
                number(facts.p95_ms, 2),
                number(facts.open_ms, 0),
                number(facts.first_ms, 1),
                number(facts.mbps.0, 1),
                number(facts.mbps.1, 1),
                facts.change_kb,
                facts.still_bytes,
                facts.name.text(language),
            )
        }
    }
}

/// Con coma en español y con punto en inglés.
fn decimal(number: f32, decimals: usize, language: Language) -> String {
    format!("{number:.decimals$}").replace('.', language.pick(",", "."))
}

/// Lo que dejó escrito una prueba.
pub fn notes(result: &str) -> Vec<Note> {
    read(result)
}

/// Cómo se llama en Diagnóstico.
pub fn name(language: Language) -> &'static str {
    language.pick("Prueba de video", "Video test")
}

/// Cómo fue, en líneas para Diagnóstico. Vale también para una prueba que se cortó. De la que no hay notas no hay nada
/// que contar.
pub fn summary(notes: &[Note], language: Language) -> Vec<(String, String)> {
    let date = notes.iter().find_map(|note| match note {
        Note::Machine(machine) => Some(day_of(machine.date, language) + ", "),
        _ => None,
    });
    let outcome = match (verdict(notes), notes.last()) {
        (_, None) => return Vec::new(),
        (_, Some(Note::Unable(why))) => why.text(language).to_owned(),
        (Some((fps, p50)), Some(Note::Done)) => {
            let p50 = decimal(p50, 1, language);
            say!(language, "{fps} cuadros por segundo, {p50} ms", "{fps} frames per second, {p50} ms")
        }
        (None, Some(Note::Done)) => {
            language.pick("este PC no puede mostrar su pantalla", "this PC can't show its screen").into()
        }
        (_, Some(Note::Testing(piece))) => {
            say!(language, "se cortó en «{}»", "it was cut off at “{}”", title(*piece, language))
        }
        _ => language.pick("no llegó a terminar", "it didn't finish").into(),
    };
    let mut lines = vec![(name(language).into(), date.unwrap_or_default() + &outcome)];
    lines.extend(notes.iter().filter_map(|note| match note {
        Note::Tested(piece, outcome) => Some((title(*piece, language), detail(outcome, language))),
        _ => None,
    }));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::Language::{En, Es};

    fn card(vendor: u32, device: u32) -> Card {
        Card { name: "Una tarjeta".into(), driver: "31.0.101.2111".into(), vendor, device, software: false }
    }

    fn laptop() -> Machine {
        let software = Card { software: true, ..card(0x1414, 0x8C) };
        Machine {
            mirror: "0.4.0".into(),
            date: Date { year: 2026, month: 12, day: 23 },
            windows: "Windows 10.0.19045 Core".into(),
            processor: "Intel(R) Core(TM) i5-1135G7".into(),
            threads: 8,
            on_battery: true,
            cards: vec![card(0x8086, 0x9A49), card(NVIDIA, 0x1F9D), software],
            screens: vec![ScreenFacts { card: 0, width: 1920, height: 1080, refresh_hz: 60 }],
        }
    }

    fn step(via: Via, codec: Codec, rate: RateMode) -> VideoStep {
        VideoStep { via, codec, rate }
    }

    fn encoded(p50_ms: f32, p95_ms: f32) -> Outcome {
        Outcome::Encoded(EncoderFacts { p50_ms, p95_ms, name: both("Uno", "One"), ..Default::default() })
    }

    const VENDOR: VideoStep = VideoStep { via: Via::Vendor, codec: Codec::H264, rate: RateMode::Own };
    const WINDOWS: VideoStep = VideoStep { via: Via::Windows, codec: Codec::H264, rate: RateMode::Own };

    fn finished(tested: Vec<(Piece, Outcome)>) -> Vec<Note> {
        let tested = tested.into_iter().map(|(piece, outcome)| Note::Tested(piece, outcome));
        [Note::Machine(laptop())].into_iter().chain(tested).chain([Note::Done]).collect()
    }

    fn captured() -> (Piece, Outcome) {
        (Piece::Capture(0), Outcome::Captured { first_ms: 35.0, images: 60 })
    }

    #[test]
    fn se_prueba_cada_pantalla_y_cada_tarjeta_una_vez() {
        let pieces = pieces(&laptop());
        assert_eq!(pieces[0], Piece::Capture(0));
        let of = |card| {
            pieces.iter().filter(|piece| matches!(piece, Piece::Encoder(at, _) if *at == card)).count()
        };
        assert_eq!((of(0), of(1), of(2)), (4 + 2, 4 + 2, 0), "el de Windows, en la de las pantallas");

        // Este equipo: la misma tarjeta dos veces, la segunda sin pantallas.
        let twice = Machine { cards: vec![card(NVIDIA, 1), card(NVIDIA, 1)], ..laptop() };
        let encoders = super::pieces(&twice);
        assert!(encoders.iter().all(|piece| !matches!(piece, Piece::Encoder(1, _))), "{encoders:?}");
        // Dos iguales de verdad, con la pantalla en la segunda.
        let screens = vec![ScreenFacts { card: 1, ..laptop().screens[0] }];
        let encoders = super::pieces(&Machine { screens, ..twice });
        assert!(encoders.iter().all(|piece| !matches!(piece, Piece::Encoder(0, _))), "{encoders:?}");
    }

    #[test]
    fn arriba_dice_lo_que_hara_slipcast() {
        let line = |tested| report(&finished(tested)).lines().next().unwrap().to_owned();
        let vendor = |outcome| (Piece::Encoder(0, VENDOR), outcome);
        let windows = |outcome| (Piece::Encoder(0, WINDOWS), outcome);
        let failed = || Outcome::Failed(both("primer cuadro", "x"), both("el codificador no contesta", "x"));
        let yes = |fps| format!("Este PC es compatible con Slipcast: {fps} cuadros por segundo.");
        let no = "Este PC todavía no es compatible con Slipcast.";

        assert_eq!(line(vec![captured(), vendor(encoded(2.0, 3.0)), windows(encoded(5.0, 6.0))]), yes(60));
        assert_eq!(line(vec![captured(), vendor(failed()), windows(encoded(5.0, 6.0))]), yes(60));
        assert_eq!(line(vec![captured(), vendor(encoded(12.0, 18.0))]), yes(30), "no llega a sesenta");
        assert_eq!(line(vec![captured(), vendor(failed()), windows(failed())]), no);
        assert_eq!(line(vec![vendor(encoded(2.0, 3.0))]), no, "sin captura no hay nada que codificar");
        // Lo que solo se mide para más adelante no cuenta, ni lo que hace la otra tarjeta.
        let hevc = Piece::Encoder(0, step(Via::Vendor, Codec::Hevc, RateMode::Own));
        assert_eq!(line(vec![captured(), (hevc, encoded(2.0, 3.0))]), no);
        let other = Piece::Encoder(1, step(Via::Nvenc, Codec::Hevc, RateMode::Driver));
        assert_eq!(line(vec![captured(), (other, encoded(2.0, 3.0))]), no);
    }

    fn written(notes: &[Note]) -> String {
        notes.iter().map(|note| serde_json::to_string(note).unwrap() + "\n").collect()
    }

    fn told(notes: &[Note], language: Language) -> Vec<String> {
        summary(notes, language).into_iter().map(|(name, value)| format!("{name}: {value}")).collect()
    }

    #[test]
    fn lo_que_se_corto_dice_hasta_donde_llego() {
        let piece = Piece::Encoder(0, VENDOR);
        let cut = [Note::Machine(laptop()), Note::Testing(piece)];
        // Se fue la luz a mitad de la línea siguiente.
        let left = notes(&(written(&cut) + r#"{"tested":[{"enco"#));
        assert_eq!(left, cut);
        assert_eq!(
            told(&left, Es),
            ["Prueba de video: 23 de diciembre, se cortó en «Tarjeta 1 por Windows, H.264, tasa propia»"]
        );
        assert_eq!(
            told(&left, En),
            ["Video test: December 23, it was cut off at “Card 1 through Windows, H.264, bitrate set by Slipcast”"]
        );
        let text = report(&cut);
        assert!(
            text.starts_with("La prueba no llegó a terminar.") && text.contains("propia: se cortó aquí"),
            "{text}"
        );
        assert!(text.contains("Slipcast 0.4.0, 23 de diciembre de 2026"), "{text}");
        assert_eq!(told(&cut[..1], Es), ["Prueba de video: 23 de diciembre, no llegó a terminar"]);
        for junk in ["", "\n\n", "{}", "no es JSON", "\u{0}\u{1}"] {
            assert!(notes(junk).is_empty() && summary(&notes(junk), Es).is_empty());
        }
    }

    #[test]
    fn el_diagnostico_resume_la_prueba() {
        let vendor = Piece::Encoder(0, VENDOR);
        let failed = Outcome::Failed(
            both("abrir el codificador", "opening the encoder"),
            both("error\r\nraro", "odd"),
        );
        let tested = vec![captured(), (vendor, failed), (Piece::Encoder(0, WINDOWS), encoded(3.96, 5.0))];
        // Como llega: escrita por otro proceso.
        let notes = notes(&written(&finished(tested)));
        let spanish = told(&notes, Es);
        assert_eq!(spanish.len(), 4);
        assert_eq!(spanish[0], "Prueba de video: 23 de diciembre, 60 cuadros por segundo, 4,0 ms");
        assert_eq!(
            spanish[1],
            "Capturar la pantalla 1: bien; primera imagen a los 35 ms, 60 en segundo y medio"
        );
        assert!(spanish[2].ends_with(": FALLA al abrir el codificador: error  raro"), "{}", spanish[2]);
        let english = told(&notes, En);
        assert_eq!(
            english[..3],
            [
                "Video test: December 23, 60 frames per second, 4.0 ms",
                "Capture screen 1: OK; first image after 35 ms, 60 in a second and a half",
                "Card 1 through Windows, H.264, bitrate set by Slipcast: FAILED while opening the encoder: odd",
            ]
        );
        assert!(
            english[3].contains("3.96/5.00 ms per frame") && english[3].ends_with("[One]"),
            "{english:?}"
        );
    }

    /// Cada medida en su sitio en los dos idiomas: las dos frases reciben las mismas, y en el mismo orden.
    #[test]
    fn las_medidas_dicen_lo_mismo_en_los_dos_idiomas() {
        let facts = EncoderFacts {
            name: both("Uno", "One"),
            open_ms: 101.0,
            first_ms: 2.5,
            p50_ms: 3.25,
            p95_ms: 4.75,
            mbps: (19.5, 5.5),
            change_kb: 77,
            still_bytes: 88,
            extra_keys: 2,
            big: Big::Ms(9.5),
        };
        let shown = |facts: &EncoderFacts, language| detail(&Outcome::Encoded(facts.clone()), language);
        assert_eq!(
            shown(&facts, Es),
            "3,25/4,75 ms por cuadro; abre en 101 ms y da el primero en 2,5; de 20 y 5 Mbps salen 19,5 y 5,5; \
             cambio de ventana 77 KB, quieta 88 bytes, 2 claves de más, 4K 9,5 ms [Uno]"
        );
        assert_eq!(
            shown(&facts, En),
            "3.25/4.75 ms per frame; opens in 101 ms and gives the first one in 2.5; of 20 and 5 Mbps it uses \
             19.5 and 5.5; window change 77 KB, still image 88 bytes, 2 extra keyframes, 4K 9.5 ms [One]"
        );
        let stuck =
            EncoderFacts { big: Big::Failed(both("se quedó colgado", "it hung")), extra_keys: 1, ..facts };
        assert!(shown(&stuck, Es).ends_with(", una clave de más, en 4K falla: se quedó colgado [Uno]"));
        assert!(shown(&stuck, En).ends_with(", one extra keyframe, 4K fails: it hung [One]"));
    }

    /// Lo cuenta quien la lanza, y no hay nada más que enseñar.
    #[test]
    fn la_que_no_empezo_dice_por_que() {
        let unable = [Note::Unable(both("no llegó a empezar", "it didn't start"))];
        assert_eq!(told(&unable, Es), ["Prueba de video: no llegó a empezar"]);
        assert_eq!(told(&unable, En), ["Video test: it didn't start"]);
    }

    /// Un controlador que tira el proceso no se lleva la prueba entera.
    #[test]
    fn si_algo_se_cae_queda_anotado_y_se_sigue() {
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let failed = |exe| {
            let stop = AtomicBool::new(false);
            match delegate(&system.join(exe), &temporary(), Piece::Capture(0), false, &stop) {
                Some(Outcome::Failed(doing, what)) => (doing.to_string(), what.to_string()),
                other => panic!("{other:?}"),
            }
        };
        // Termina enseguida y sin contar nada, como quien se cae.
        let (doing, what) = failed("where.exe");
        assert!(doing == "empezar" && what.starts_with("se cayó (0x"), "{doing}: {what}");
        assert_eq!(failed("no-existe.exe").0, "lanzar");
    }

    /// En 4K se puede atascar una tarjeta que a 1080p va bien: lo que ya se había medido no se pierde.
    #[test]
    fn caerse_en_4k_no_borra_lo_que_ya_se_midio() {
        let doing = |what: &'static str| Told::Doing(both(what, "x"));
        let measured = || Told::Ended(encoded(2.0, 3.0));
        let end = || both("se cayó (0xC0000005)", "it crashed (0xC0000005)");
        let Outcome::Encoded(facts) = conclude(vec![doing("dar una clave"), measured(), doing("4K")], end())
        else {
            panic!("se perdió lo medido")
        };
        assert_eq!((facts.p50_ms, facts.big), (2.0, Big::Failed(end())));

        let failed = |what: Both| Outcome::Failed(what, end());
        assert_eq!(
            conclude(vec![doing("abrir la tarjeta"), doing("primer cuadro")], end()),
            failed(both("primer cuadro", "x"))
        );
        assert_eq!(conclude(Vec::new(), end()), failed(starting()));
        assert_eq!(conclude(vec![doing("dar una clave"), measured()], end()), encoded(2.0, 3.0));
    }

    /// El archivo se lo manda un desconocido a otro.
    #[test]
    fn el_archivo_no_dice_de_quien_es_el_pc() {
        let text = report(&[Note::Machine(machine().unwrap()), Note::Done]).to_lowercase();
        let user = std::env::var("USERNAME").unwrap();
        for private in [win::computer_name(), user] {
            assert!(!text.contains(&private.to_lowercase()), "sale «{private}»:\n{text}");
        }
        assert!(text.contains("tarjeta 1: ") && text.contains("windows 10.0."), "{text}");
    }
}
