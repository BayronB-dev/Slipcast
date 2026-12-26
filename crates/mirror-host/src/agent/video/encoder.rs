//! Lo que el motor necesita de un codificador, sea el que sea, y en qué orden se prueban.
//!
//! De lo que un controlador dice de sí mismo no hay que fiarse: a cada codificador se le juzga por lo que
//! hace. El que falla deja paso al siguiente, y el de Windows está siempre al final.

use super::convert::fit;
use super::gpu::Gpu;
use super::mf::Platform;
use super::nvenc;
use super::screens::{Place, AMD, INTEL, NVIDIA};
use super::{Sabotage, VideoOptions};
use anyhow::{bail, Result};
use mirror_proto::ipc::{EncodeParams, RateMode, Via, VideoStep};
use mirror_proto::language::{both, Both};
use mirror_proto::session::{Codec, NoPicture, Quality};
use std::fmt;
use std::time::{Duration, Instant};
use thiserror::Error;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

/// Lo que se espera al primer cuadro de un codificador recién abierto, y a cada uno de los demás.
pub const FIRST_PATIENCE: Duration = Duration::from_secs(2);
pub const PATIENCE: Duration = Duration::from_millis(250);

const BITRATE_RANGE: std::ops::RangeInclusive<u32> = 200_000..=200_000_000;
/// Por debajo de este QP la imagen ya no mejora a la vista (unos 48 dB). Sin este
/// límite, una pantalla quieta seguiría gastando red en mejoras invisibles.
const MIN_QP_H264: u32 = 18;
const MIN_QP_HEVC: u32 = 20;
const FEW_THREADS: usize = 4;

/// No contestó a tiempo.
#[derive(Debug, Error)]
pub struct Hung;

impl fmt::Display for Hung {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Display::fmt(&both("el codificador no contesta", "the encoder isn't responding"), f)
    }
}

/// Los Windows «N» no la traen.
#[derive(Debug, Error)]
pub struct MissingComponent;

impl fmt::Display for MissingComponent {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let text =
            both("a este Windows le falta Media Foundation", "this Windows is missing Media Foundation");
        fmt::Display::fmt(&text, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    pub quality: Quality,
}

/// Lo que hay que saber de un cuadro para codificarlo, además de su imagen.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Lo identifica para [`VideoEncoder::invalidate`], y debe crecer.
    pub stamp: u64,
    pub keyframe: bool,
    /// Qué parte puede ser distinta del cuadro anterior, de 0 a 1.
    pub changed: f32,
}

#[derive(Clone, Debug)]
pub struct Encoded {
    /// Cuadro completo en Annex B.
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub qp: u32,
    /// Repetirla ya no la mejoraría.
    pub sharp: bool,
}

/// Un codificador en marcha. No es `Send`: vive y muere en el hilo de video.
pub trait VideoEncoder {
    /// Codifica lo que haya en la textura de entrada y espera el resultado: uno entra, uno sale.
    fn encode(&mut self, frame: Frame) -> Result<Encoded>;

    /// Cambia la tasa desde el próximo cuadro, sin cuadro clave ni reinicio.
    fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<()>;

    /// Quien mira no tiene el cuadro `first`: ni él ni los que vinieron después vuelven a usarse como
    /// referencia. `false` si el próximo cuadro tiene que ser clave.
    fn invalidate(&mut self, first: u64) -> Result<bool>;

    /// Quién es y qué ajustes no aceptó, para el registro.
    fn describe(&self) -> Both;
}

/// Hasta dónde se usa cada codificador.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub size: (u32, u32),
    pub fps: u32,
}

impl Limits {
    pub fn of(step: VideoStep) -> Self {
        match (step.via, step.codec) {
            (Via::Nvenc, Codec::H264) => Self { size: (4096, 4096), fps: 240 },
            (Via::Nvenc, Codec::Hevc) => Self { size: (8192, 8192), fps: 240 },
            // Prudencia, no medida: es lo que admiten las tarjetas de estos años de cualquier marca.
            (Via::Vendor, Codec::H264) => Self { size: (4096, 2304), fps: 60 },
            (Via::Vendor, Codec::Hevc) => Self { size: (8192, 4320), fps: 60 },
            (Via::Windows, _) => Self { size: SMALL, fps: processor_fps(threads()) },
        }
    }

    /// El tamaño con el que se transmite una pantalla que se ve de `seen`.
    pub fn fit(self, seen: (u32, u32), wanted: &EncodeParams) -> (u32, u32) {
        let max = (wanted.max_width as u32, wanted.max_height as u32);
        fit(seen, (max.0.min(self.size.0), max.1.min(self.size.1)))
    }
}

/// Los cuadros que se piden al procesador: a sesenta, uno con pocos hilos no podría hacer nada más.
fn processor_fps(threads: usize) -> u32 {
    if threads <= FEW_THREADS {
        30
    } else {
        60
    }
}

/// Lo que cualquier tarjeta con codificador admite.
const SMALL: (u32, u32) = (1920, 1920);

pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(FEW_THREADS, |threads| threads.get())
}

pub fn min_qp(codec: Codec) -> u32 {
    match codec {
        Codec::H264 => MIN_QP_H264,
        Codec::Hevc => MIN_QP_HEVC,
    }
}

pub fn clamp_bitrate(bitrate_bps: u32) -> u32 {
    bitrate_bps.clamp(*BITRATE_RANGE.start(), *BITRATE_RANGE.end())
}

/// Codifica siempre el contenido de `input`, una textura NV12.
pub fn open(
    step: VideoStep,
    gpu: &Gpu,
    input: &ID3D11Texture2D,
    config: EncoderConfig,
    sabotage: Option<Sabotage>,
) -> Result<Box<dyn VideoEncoder>> {
    // Lo que pide el otro equipo nunca puede romper el codificador.
    let config = EncoderConfig {
        codec: step.codec,
        fps: config.fps.clamp(1, Limits::of(step).fps),
        bitrate_bps: clamp_bitrate(config.bitrate_bps),
        ..config
    };
    let encoder: Box<dyn VideoEncoder> = match step.via {
        Via::Nvenc => Box::new(nvenc::Encoder::new(gpu, input, config)?),
        Via::Vendor => Box::new(Platform::vendor(gpu, input, config, step.rate)?),
        Via::Windows if step.codec == Codec::H264 => {
            Box::new(Platform::windows(gpu, input, config, step.rate)?)
        }
        Via::Windows => {
            bail!(both("Windows solo trae codificador de H.264", "Windows only comes with an H.264 encoder"))
        }
    };
    Ok(match sabotage.filter(|sabotage| sabotage.via == step.via) {
        Some(Sabotage { after, hangs, .. }) => Box::new(Fragile { encoder, good: 0, after, hangs }),
        None => encoder,
    })
}

/// Uno que se rompe a propósito.
struct Fragile {
    encoder: Box<dyn VideoEncoder>,
    good: u32,
    after: u32,
    hangs: bool,
}

impl VideoEncoder for Fragile {
    fn encode(&mut self, frame: Frame) -> Result<Encoded> {
        if self.good < self.after {
            self.good += 1;
            return self.encoder.encode(frame);
        }
        if self.hangs {
            std::thread::sleep(if self.good == 0 { FIRST_PATIENCE } else { PATIENCE });
            return Err(Hung.into());
        }
        bail!(both("avería de prueba en el codificador", "test failure in the encoder"))
    }

    fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<()> {
        self.encoder.set_bitrate(bitrate_bps)
    }

    fn invalidate(&mut self, first: u64) -> Result<bool> {
        self.encoder.invalidate(first)
    }

    fn describe(&self) -> Both {
        self.encoder.describe()
    }
}

/// Los codificadores de una tarjeta, del mejor al último recurso.
#[derive(Debug, Default)]
pub struct Ladder {
    place: Option<Place>,
    rungs: Vec<Rung>,
    missing: bool,
    /// Cuándo se perdió esa tarjeta por última vez con uno de los suyos en marcha.
    lost_at: Option<Instant>,
}

#[derive(Clone, Debug)]
struct Rung {
    step: VideoStep,
    limits: Limits,
    /// Uno por error y todos de golpe si no contestó. Con [`STRIKES`] se deja aparte.
    strikes: u8,
    /// Veces que no llegó a dar ni el primer cuadro. Con [`GRAVE`] ya no se prueba más, y tampoco si tira la tarjeta.
    grave: u8,
    /// Quién reparte la tasa mientras no se demuestre otra cosa, y cuántas veces se cambió.
    rate: RateMode,
    swaps: u8,
}

const STRIKES: u8 = 2;
/// Al que nunca contesta no se le pueden esperar dos segundos cada vez que alguien se conecta.
const GRAVE: u8 = 2;
/// Cambiar quién reparte la tasa, y volver si el otro tampoco la respeta.
const SWAPS: u8 = 2;
/// Si entre dos pérdidas de la tarjeta pasa más, no son la misma avería.
const SAME_TROUBLE: Duration = Duration::from_secs(600);

impl Ladder {
    pub fn new(place: Place, options: &VideoOptions) -> Self {
        let mut steps = steps(place.vendor, place.software);
        steps.retain(|step| !options.avoid.contains(&(step.via, step.codec)));
        steps.retain(|step| options.only.is_none_or(|only| only == step.via));
        let rung = |step: VideoStep| {
            let (limits, rate) = (Limits::of(step), step.rate);
            Rung { step, limits, strikes: 0, grave: 0, rate, swaps: 0 }
        };
        Self {
            place: Some(place),
            rungs: steps.into_iter().map(rung).collect(),
            missing: false,
            lost_at: None,
        }
    }

    pub fn is_of(&self, place: Place) -> bool {
        self.place == Some(place)
    }

    /// El primero que da ese formato; si no queda ninguno, el primero de H.264, que lo entienden todos los
    /// celulares.
    pub fn pick(&self, wanted: Codec) -> Option<(VideoStep, Limits)> {
        let first = |codec| self.usable().find(|rung| rung.step.codec == codec);
        first(wanted).or_else(|| first(Codec::H264)).map(|rung| (rung.step, rung.limits))
    }

    /// El que conviene tener listo.
    pub fn first(&self) -> Option<(VideoStep, Limits)> {
        self.usable().next().map(|rung| (rung.step, rung.limits))
    }

    pub fn codecs(&self) -> Vec<Codec> {
        let mut codecs: Vec<Codec> = self.usable().map(|rung| rung.step.codec).collect();
        codecs.dedup();
        codecs
    }

    /// Por qué no queda ninguno.
    pub fn why(&self) -> NoPicture {
        if self.missing {
            NoPicture::MissingComponent
        } else {
            NoPicture::NoEncoder
        }
    }

    /// Ese codificador falló. `started`: ya había dado algún cuadro.
    pub fn failed(&mut self, step: VideoStep, error: &anyhow::Error, started: bool) {
        let missing = error.is::<MissingComponent>();
        self.missing |= missing;
        let Some(rung) = self.rung(step) else { return };
        let hung = error.is::<Hung>();
        rung.strikes = if hung || missing { STRIKES } else { rung.strikes + 1 };
        rung.grave += (hung && !started) as u8;
    }

    /// Se perdió la tarjeta con ese codificador en marcha. Una vez no es culpa suya: se colgó un juego, o cambiaron el
    /// controlador. Si se repite enseguida, quien la tira es él: cada vez, la pantalla del PC se queda en negro, y a la
    /// quinta en un minuto Windows se reinicia. El suyo no la usa.
    pub fn lost_card(&mut self, step: VideoStep, now: Instant) {
        if step.via == Via::Windows {
            return;
        }
        let again = self.lost_at.replace(now).is_some_and(|last| now.duration_since(last) < SAME_TROUBLE);
        if let Some(rung) = self.rung(step).filter(|_| again) {
            (rung.strikes, rung.grave) = (STRIKES, GRAVE);
        }
    }

    /// No se abre con el tamaño de esa pantalla. `false` si ya se había probado con uno que admiten todos.
    pub fn shrink(&mut self, step: VideoStep, size: (u32, u32)) -> bool {
        let too_big = step.via == Via::Vendor && size.0.max(size.1) > SMALL.0;
        let rung = self.rung(step).filter(|_| too_big);
        rung.map(|rung| rung.limits.size = SMALL).is_some()
    }

    /// Se pasa de la tasa que se le pide. Si se puede repartir de otra manera, lo cambia y devuelve `true`: hay que
    /// abrirlo de nuevo. Si con la otra también se pasa, vuelve a la suya y ahí se queda: con una red muy mala no hay
    /// calidad que baste.
    pub fn overspends(&mut self, step: VideoStep) -> bool {
        let rung = self.rung(step).filter(|rung| step.via == Via::Vendor && rung.swaps < SWAPS);
        let Some(rung) = rung else { return false };
        rung.swaps += 1;
        rung.step.rate = match rung.step.rate {
            RateMode::Driver => RateMode::Own,
            RateMode::Own => RateMode::Driver,
        };
        true
    }

    /// Da otra oportunidad a los que fallaron: un mal momento del controlador, o de la red, no debe durar lo que dure
    /// el proceso. Menos a los de [`GRAVE`]. Devuelve si hay alguno que volver a probar.
    pub fn forgive(&mut self) -> bool {
        for rung in &mut self.rungs {
            (rung.step.rate, rung.swaps) = (rung.rate, 0);
        }
        let struck = self.rungs.iter_mut().filter(|rung| rung.strikes > 0 && rung.grave < GRAVE);
        struck.map(|rung| rung.strikes = 0).count() > 0
    }

    fn usable(&self) -> impl Iterator<Item = &Rung> {
        self.rungs.iter().filter(|rung| rung.strikes < STRIKES)
    }

    /// Quién reparta la tasa puede haber cambiado: es el mismo codificador.
    fn rung(&mut self, step: VideoStep) -> Option<&mut Rung> {
        self.rungs.iter_mut().find(|rung| (rung.step.via, rung.step.codec) == (step.via, step.codec))
    }
}

/// Los que se prueban en una tarjeta de esa marca, en orden. HEVC, solo con NVENC: por los demás caminos es
/// donde más fallan los controladores.
pub(super) fn steps(vendor: u32, software: bool) -> Vec<VideoStep> {
    let mut steps = Vec::new();
    let mut add = |via, codec, rate| steps.push(VideoStep { via, codec, rate });
    if vendor == NVIDIA {
        add(Via::Nvenc, Codec::Hevc, RateMode::Driver);
        add(Via::Nvenc, Codec::H264, RateMode::Driver);
    }
    if !software {
        // Algunas de Intel ignoran los cambios de tasa. Chromium no reparte la de AMD porque alguna no hace caso
        // del QP, pero en la RX 6600 XT de un voluntario un cambio de ventana baja así de 139 KB a 50. Si otra
        // no hace caso, se nota porque se pasa de la tasa, y se cambia sola.
        let own = matches!(vendor, NVIDIA | INTEL | AMD);
        add(Via::Vendor, Codec::H264, if own { RateMode::Own } else { RateMode::Driver });
    }
    add(Via::Windows, Codec::H264, RateMode::Own);
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};

    fn place(vendor: u32) -> Place {
        Place { luid: Default::default(), vendor, software: false }
    }

    fn ladder(vendor: u32) -> Ladder {
        Ladder::new(place(vendor), &VideoOptions::default())
    }

    fn names(ladder: &Ladder) -> Vec<String> {
        ladder.usable().map(|rung| rung.step.name()).collect()
    }

    fn step(ladder: &Ladder, wanted: Codec) -> VideoStep {
        ladder.pick(wanted).unwrap().0
    }

    #[test]
    fn cada_marca_empieza_por_lo_suyo_y_el_de_windows_va_al_final() {
        let all = ["nvenc:hevc", "nvenc:h264", "vendor:h264", "windows:h264"];
        assert_eq!(names(&ladder(NVIDIA)), all);
        for vendor in [INTEL, AMD, 0x1234] {
            assert_eq!(names(&ladder(vendor)), all[2..]);
        }
        let none = Ladder::new(Place { software: true, ..place(0x1414) }, &VideoOptions::default());
        assert_eq!(names(&none), all[3..]);

        let rate = |vendor| step(&ladder(vendor), Codec::H264).rate;
        assert_eq!((rate(INTEL), rate(AMD), rate(0x1234)), (RateMode::Own, RateMode::Own, RateMode::Driver));
        let own = ladder(NVIDIA)
            .rungs
            .iter()
            .all(|rung| (rung.step.via == Via::Nvenc) != (rung.step.rate == RateMode::Own));
        assert!(own, "en NVENC reparte la tasa la tarjeta; en los demás de una NVIDIA, Slipcast");
    }

    #[test]
    fn a_cada_uno_se_le_pide_lo_que_puede_dar() {
        assert_eq!([2, 4, 6, 16].map(processor_fps), [30, 30, 60, 60]);
        let limits = |via, codec| Limits::of(VideoStep { via, codec, rate: RateMode::Own });
        assert_eq!(limits(Via::Nvenc, Codec::Hevc), Limits { size: (8192, 8192), fps: 240 });
        assert!(
            limits(Via::Vendor, Codec::H264).fps == 60 && limits(Via::Windows, Codec::H264).size == SMALL
        );
    }

    #[test]
    fn lo_que_se_manda_evitar_ni_se_prueba() {
        let avoid = vec![(Via::Nvenc, Codec::Hevc), (Via::Vendor, Codec::H264)];
        let ladder = Ladder::new(place(NVIDIA), &VideoOptions { avoid, ..Default::default() });
        assert_eq!(names(&ladder), ["nvenc:h264", "windows:h264"]);
        assert_eq!(ladder.codecs(), [Codec::H264]);
        assert_eq!(step(&ladder, Codec::Hevc).name(), "nvenc:h264", "sin HEVC se da H.264");

        let only = VideoOptions { only: Some(Via::Vendor), ..Default::default() };
        assert_eq!(names(&Ladder::new(place(NVIDIA), &only)), ["vendor:h264"]);
        let nothing = VideoOptions { only: Some(Via::Nvenc), ..Default::default() };
        let nothing = Ladder::new(place(INTEL), &nothing);
        assert!(
            nothing.pick(Codec::H264).is_none() && nothing.first().is_none() && nothing.codecs().is_empty()
        );
        assert_eq!(nothing.why(), NoPicture::NoEncoder);
    }

    #[test]
    fn un_error_repite_el_mismo_y_el_segundo_pasa_al_siguiente() {
        let mut ladder = ladder(NVIDIA);
        let first = step(&ladder, Codec::Hevc);
        ladder.failed(first, &anyhow!("un error"), true);
        assert_eq!(step(&ladder, Codec::Hevc), first);
        ladder.failed(first, &anyhow!("otro"), true);
        assert_eq!(names(&ladder), ["nvenc:h264", "vendor:h264", "windows:h264"]);

        // No contestar cuenta por dos, venga el error envuelto como venga.
        let second = step(&ladder, Codec::Hevc);
        ladder.failed(second, &Err::<(), _>(Hung).context("esperando").unwrap_err(), true);
        assert_eq!(names(&ladder), ["vendor:h264", "windows:h264"]);
    }

    #[test]
    fn sin_media_foundation_se_dice_que_falta() {
        let mut ladder = ladder(INTEL);
        while let Some((step, _)) = ladder.first() {
            ladder.failed(step, &MissingComponent.into(), false);
        }
        assert_eq!(ladder.why(), NoPicture::MissingComponent);
    }

    /// Un fallo pasajero, como quedarse sin sesiones de NVENC, no puede dejar una NVIDIA codificando en el
    /// procesador hasta que se reinicie el PC. Pero al que nunca da el primer cuadro no se le puede esperar
    /// dos segundos cada vez que alguien se conecta.
    #[test]
    fn lo_que_fallo_se_vuelve_a_probar_menos_lo_que_nunca_contesta() {
        let mut ladder = ladder(NVIDIA);
        assert!(!ladder.forgive(), "nada que volver a probar");
        let (hevc, h264) = (step(&ladder, Codec::Hevc), step(&ladder, Codec::H264));
        ladder.failed(hevc, &anyhow!("uno"), false);
        ladder.failed(hevc, &anyhow!("dos"), false);
        ladder.failed(h264, &Hung.into(), false);
        assert_eq!(names(&ladder), ["vendor:h264", "windows:h264"]);
        assert!(ladder.forgive());
        assert_eq!(names(&ladder).len(), 4);

        ladder.failed(h264, &Hung.into(), false);
        assert!(!ladder.forgive());
        assert_eq!(names(&ladder), ["nvenc:hevc", "vendor:h264", "windows:h264"]);

        // Colgarse a mitad, por ejemplo al suspender el PC, no es no haber funcionado nunca.
        let vendor = step(&ladder, Codec::H264);
        for _ in 0..5 {
            ladder.failed(vendor, &Hung.into(), true);
            assert!(ladder.forgive());
        }
    }

    /// Con un controlador que se cae cada vez que codifica, reabrirlo sin fin dejaría parpadeando en negro la
    /// pantalla de quien esté delante.
    #[test]
    fn al_que_tira_la_tarjeta_dos_veces_no_se_le_da_otra() {
        let mut ladder = ladder(NVIDIA);
        let first = step(&ladder, Codec::Hevc);
        let start = Instant::now();
        for hour in 0..3 {
            ladder.lost_card(first, start + Duration::from_secs(hour * 3600));
            assert_eq!(step(&ladder, Codec::Hevc), first, "de vez en cuando le pasa a cualquiera");
        }
        for (at, left) in [3, 2, 1, 1, 1].into_iter().enumerate() {
            let step = step(&ladder, Codec::Hevc);
            ladder.lost_card(step, start + Duration::from_secs(7203 + at as u64));
            assert!(!ladder.forgive());
            assert_eq!(names(&ladder).len(), left, "ni una vez más con cada uno, y el de Windows se queda");
        }
    }

    #[test]
    fn quien_reparte_la_tasa_se_puede_cambiar() {
        let mut ladder = ladder(AMD);
        let before = step(&ladder, Codec::H264);
        assert!(ladder.overspends(before));
        let after = step(&ladder, Codec::H264);
        assert_eq!((after.via, after.rate), (Via::Vendor, RateMode::Driver));
        // Sigue siendo el mismo codificador: sus fallos cuentan juntos.
        ladder.failed(before, &anyhow!("uno"), true);
        ladder.failed(after, &anyhow!("dos"), true);
        assert_eq!(names(&ladder), ["windows:h264"]);
        let last = step(&ladder, Codec::H264);
        assert!(!ladder.overspends(last), "en el de Windows no hay otra manera");
    }

    /// Con una red muy mala se pasa cualquiera, porque no hay calidad tan baja. Eso no puede dejar a una Intel, hasta
    /// que se reinicie el PC, con el reparto que ignora los cambios de tasa.
    #[test]
    fn cambiar_el_reparto_no_es_para_siempre() {
        let mut ladder = ladder(INTEL);
        let own = step(&ladder, Codec::H264);
        assert!(ladder.overspends(own));
        let driver = step(&ladder, Codec::H264);
        assert!(ladder.overspends(driver), "si el otro tampoco la respeta, se vuelve al de siempre");
        assert_eq!(step(&ladder, Codec::H264), own);
        assert!(!ladder.overspends(own), "y ya no se cambia más");

        assert!(!ladder.forgive(), "nada falló: no hay que volver a probarlo");
        assert!(ladder.overspends(own));
        ladder.forgive();
        assert_eq!(step(&ladder, Codec::H264), own, "con otra persona mirando se empieza por el de siempre");
    }

    #[test]
    fn si_no_se_abre_con_una_pantalla_grande_se_prueba_mas_pequena() {
        let mut ladder = ladder(INTEL);
        let (step, limits) = ladder.first().unwrap();
        let wanted = EncodeParams {
            codec: Codec::H264,
            max_width: 65535,
            max_height: 65535,
            fps: 60,
            bitrate_bps: 0,
            monitor: 0,
            audio: false,
            quality: Quality::Auto,
        };
        let size = limits.fit((3840, 2160), &wanted);
        assert_eq!(size, (3840, 2160));
        assert!(ladder.shrink(step, size));
        let size = ladder.first().unwrap().1.fit((3840, 2160), &wanted);
        assert_eq!(size, (1920, 1080));
        assert!(!ladder.shrink(step, size), "más pequeña no: el fallo es de otra cosa");
    }
}
