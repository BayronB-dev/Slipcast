//! Conversión y codificación en la GPU real, siempre con imágenes sintéticas.
#![cfg(windows)]

mod video_util;

use mirror_host::agent::video::convert::{fit, Converter, Rotation};
use mirror_host::agent::video::encoder::{open, Encoded, EncoderConfig, Frame, Limits, VideoEncoder};
use mirror_host::agent::video::synthetic::Page;
use mirror_proto::ipc::{RateMode, Via, VideoStep};
use mirror_proto::session::{Codec, Quality};
use video_util::*;

const WHITE: u32 = 0xFFFFFF;
const BLACK: u32 = 0x000000;
const RED: u32 = 0xFF0000;
const GREEN: u32 = 0x00FF00;
const BLUE: u32 = 0x0000FF;

#[test]
fn convierte_colores_conocidos() {
    let gpu = gpu();
    // BT.709 de rango limitado, calculado a mano.
    let bars = [
        (WHITE, [235, 128, 128]),
        (BLACK, [16, 128, 128]),
        (RED, [63, 102, 240]),
        (GREEN, [173, 42, 26]),
        (BLUE, [32, 240, 118]),
    ];
    let source = Picture::draw(320, 240, |x, _| bars[x as usize / 64].0);
    // Sin escala y con escala son dos caminos distintos.
    for target in [(320, 240), (160, 120), (214, 160)] {
        let frame = convert(&gpu, &source, Rotation::None, target);
        for (i, (color, expected)) in bars.iter().enumerate() {
            let x = (i as u32 * 64 + 32) * target.0 / 320;
            let yuv = frame.at(x, target.1 / 2);
            for (got, want) in yuv.iter().zip(expected) {
                assert!(
                    got.abs_diff(*want) <= 2,
                    "{color:06X} a {target:?}: {yuv:?}, se esperaba {expected:?}"
                );
            }
        }
    }
}

/// El color va a la mitad de resolución y alineado con la columna par, como
/// supone el decodificador: con otra alineación los bordes salen teñidos.
#[test]
fn el_color_queda_alineado_con_la_columna_par() {
    let gpu = gpu();
    let source = Picture::draw(64, 64, |x, _| if x < 32 { RED } else { BLUE });
    let frame = convert(&gpu, &source, Rotation::None, (64, 64));
    let cb = |column: u32| frame.at(column * 2, 32)[1];
    let mixed = 102 + (240 - 102) * 3 / 4;
    assert!(cb(15).abs_diff(102) <= 1, "{}", cb(15));
    assert!(cb(16).abs_diff(mixed as u8) <= 2, "{} en vez de {mixed}", cb(16));
    assert!(cb(17).abs_diff(240) <= 1, "{}", cb(17));
}

/// Con la pantalla girada, Windows entrega la imagen sin girar.
#[test]
fn endereza_una_pantalla_girada() {
    let gpu = gpu();
    let quadrant = |x: u32, y: u32, w: u32, h: u32| match (x * 2 / w, y * 2 / h) {
        (0, 0) => BLACK,
        (1, 0) => RED,
        (0, 1) => GREEN,
        _ => WHITE,
    };
    for (rotation, w, h) in [
        (Rotation::None, 200, 120),
        (Rotation::Quarter, 120, 200),
        (Rotation::Half, 200, 120),
        (Rotation::ThreeQuarters, 120, 200),
    ] {
        // Tal como lo describe el ejemplo de Microsoft: dónde acaba en el
        // escritorio cada píxel de la superficie sin girar.
        let source = Picture::draw(200, 120, |sx, sy| {
            let (x, y) = match rotation {
                Rotation::None => (sx, sy),
                Rotation::Quarter => (w - 1 - sy, sx),
                Rotation::Half => (w - 1 - sx, h - 1 - sy),
                Rotation::ThreeQuarters => (sy, h - 1 - sx),
            };
            quadrant(x, y, w, h)
        });
        let frame = convert(&gpu, &source, rotation, (w, h));
        for (x, y, luma) in [(0, 0, 16), (1, 0, 63), (0, 1, 173), (1, 1, 235)] {
            let got = frame.at(w / 4 + x * w / 2, h / 4 + y * h / 2)[0];
            assert!(got.abs_diff(luma) <= 2, "{rotation:?} cuadrante ({x}, {y}): {got}, se esperaba {luma}");
        }
    }
}

#[test]
fn al_reducir_no_desplaza_ni_deja_patrones_falsos() {
    let gpu = gpu();
    let gray = |v: u32| v << 16 | v << 8 | v;
    let ramp = Picture::draw(1536, 864, |x, _| gray(x / 6));
    let lines = Picture::draw(1536, 864, |x, _| if x % 2 == 0 { BLACK } else { WHITE });
    for target in [(1024, 576), (768, 432), (640, 360)] {
        let frame = convert(&gpu, &ramp, Rotation::None, target);
        for x in (8..target.0 - 8).step_by(37) {
            let value = ((x as f64 + 0.5) * 1536.0 / target.0 as f64 - 0.5) / 6.0 - 0.416;
            let expected = 16.0 + 219.0 * value / 255.0;
            let got = frame.at(x, 100)[0] as f64;
            assert!(
                (got - expected).abs() <= 1.5,
                "columna {x} de {target:?}: {got} en vez de {expected:.1}"
            );
        }
        // Líneas más finas que un píxel: gris liso, no bandas.
        let frame = convert(&gpu, &lines, Rotation::None, target);
        for x in 8..target.0 - 8 {
            let got = frame.at(x, 100)[0];
            assert!(got.abs_diff(125) <= 22, "columna {x} de {target:?}: {got}");
        }
    }
}

#[test]
fn ajusta_el_tamano_sin_deformar() {
    for (source, max, expected) in [
        ((1920, 1080), (1920, 1920), (1920, 1080)),
        ((1920, 1080), (2460, 1080), (1920, 1080)),
        ((1920, 1080), (1280, 1280), (1280, 720)),
        ((1920, 1080), (1080, 2460), (1080, 608)),
        ((2560, 1440), (1920, 1920), (1920, 1080)),
        ((1080, 1920), (1280, 720), (406, 720)),
        ((3440, 1440), (1920, 1920), (1920, 804)),
        // Nunca agranda, y siempre pares.
        ((800, 600), (1920, 1920), (800, 600)),
        ((1367, 769), (1920, 1920), (1366, 768)),
    ] {
        assert_eq!(fit(source, max), expected, "{source:?} dentro de {max:?}");
    }
    // Lo que pida el otro equipo nunca puede romper el codificador.
    for source in [(1920, 1080), (5120, 1440), (1, 1), (0, 0), (7680, 4320)] {
        for max in [(0, 0), (1, 1), (65535, 0), (65535, 65535), (100, 9)] {
            let (w, h) = fit(source, max);
            assert!(w % 2 == 0 && h % 2 == 0 && w >= 2 && h >= 2, "{source:?} en {max:?} dio {w}x{h}");
        }
    }
}

fn convert(gpu: &TestGpu, source: &Picture, rotation: Rotation, target: (u32, u32)) -> Nv12 {
    let texture = gpu.upload(source);
    let mut converter = Converter::new(gpu, (source.width, source.height), rotation, target).unwrap();
    converter.convert(gpu, &texture).unwrap();
    gpu.download(converter.output())
}

const SIZE: (u32, u32) = (1280, 720);

const fn step(via: Via, codec: Codec, rate: RateMode) -> VideoStep {
    VideoStep { via, codec, rate }
}

const NVENC: VideoStep = step(Via::Nvenc, Codec::H264, RateMode::Driver);
const NVENC_HEVC: VideoStep = step(Via::Nvenc, Codec::Hevc, RateMode::Driver);
/// Los de Media Foundation que se usan, y los que solo mide la prueba para voluntarios.
const VENDOR: VideoStep = step(Via::Vendor, Codec::H264, RateMode::Own);
const VENDOR_DRIVER: VideoStep = step(Via::Vendor, Codec::H264, RateMode::Driver);
const VENDOR_HEVC: VideoStep = step(Via::Vendor, Codec::Hevc, RateMode::Own);
const VENDOR_HEVC_DRIVER: VideoStep = step(Via::Vendor, Codec::Hevc, RateMode::Driver);
const WINDOWS: VideoStep = step(Via::Windows, Codec::H264, RateMode::Own);

/// Codificador con su entrada, alimentado con una página que se desplaza.
struct Bench {
    gpu: TestGpu,
    converter: Converter,
    encoder: Box<dyn VideoEncoder>,
    page: Page,
    stamp: u64,
}

impl Bench {
    fn new(step: VideoStep, config: EncoderConfig) -> Self {
        let gpu = gpu();
        let size = (config.width, config.height);
        let converter = Converter::new(&gpu, size, Rotation::None, size).unwrap();
        let encoder = open(step, &gpu, converter.output(), config, None).unwrap();
        let page = Page::text(size.0, size.1 * 3, 7);
        Self { gpu, converter, encoder, page, stamp: 1_000 }
    }

    /// Codifica la página a partir de la fila `top` y devuelve lo que entró.
    fn encode(&mut self, top: u32, keyframe: bool) -> (Nv12, Encoded) {
        let (width, height) = (self.page.width, self.page.height / 3);
        let view = Picture { width, height, pixels: self.page.view(top, height).to_vec() };
        self.converter.convert(&self.gpu, &self.gpu.upload(&view)).unwrap();
        let encoded = self.encoder.encode(Frame { stamp: self.stamp, keyframe, changed: 1.0 }).unwrap();
        self.stamp += 1;
        (self.gpu.download(self.converter.output()), encoded)
    }
}

fn config() -> EncoderConfig {
    let (width, height) = SIZE;
    EncoderConfig {
        codec: Codec::H264,
        width,
        height,
        fps: 60,
        bitrate_bps: 20_000_000,
        quality: Quality::Auto,
    }
}

#[test]
fn codifica_y_decodifica() {
    let ways = [
        (NVENC, Quality::Auto),
        (NVENC, Quality::Sharp),
        (VENDOR, Quality::Auto),
        (VENDOR_DRIVER, Quality::Auto),
        (WINDOWS, Quality::Auto),
    ];
    for (step, quality) in ways {
        let mut bench = Bench::new(step, EncoderConfig { quality, ..config() });
        let mut decoder = Decoder::new();
        let mut worst = f64::MAX;
        for i in 0..40u32 {
            // Se desplaza 20 cuadros y después se queda quieta.
            let (input, encoded) = bench.encode(i.min(20) * 13, false);
            assert_eq!(encoded.keyframe, i == 0, "cuadro {i}");
            let output = decoder.decode(&encoded.data).unwrap_or_else(|| panic!("el cuadro {i} no salió"));
            // Un cuadro clave en el presupuesto de uno normal tarda unos pocos
            // cuadros en afinarse.
            if i >= 8 {
                worst = worst.min(input.psnr(&output));
            }
            if i == 39 {
                assert!(encoded.sharp, "{step:?}: quieta desde hace 19 cuadros y con QP {}", encoded.qp);
                assert!(input.psnr(&output) >= 45.0, "{step:?}: {:.1} dB", input.psnr(&output));
            }
        }
        println!("{step:?}, {quality:?}: el peor cuadro, {worst:.1} dB");
        assert!(worst >= 35.0, "{step:?}, {quality:?}: {worst:.1} dB");
    }
}

/// Si se le pide la baja latencia tarde, el de Windows retiene un cuadro por hilo: a 60 por segundo, 300 ms. Aquí
/// cada uno tiene que salir antes de que entre el siguiente, y tiene que ser el que entró.
#[test]
fn ninguno_retiene_cuadros() {
    for step in [NVENC, VENDOR, VENDOR_DRIVER, WINDOWS] {
        let mut bench = Bench::new(step, EncoderConfig { width: 1920, height: 1080, ..config() });
        let mut decoder = Decoder::new();
        let mut last: Option<Nv12> = None;
        for i in 0..30u32 {
            let (input, encoded) = bench.encode(i * 13, false);
            let output = decoder.decode(&encoded.data).unwrap_or_else(|| panic!("{step:?}: no salió el {i}"));
            let own = input.psnr(&output);
            let older = last.replace(input).map_or(0.0, |last| last.psnr(&output));
            assert!(
                own > older + 5.0,
                "{step:?}, cuadro {i}: {own:.1} dB con el suyo y {older:.1} con el anterior"
            );
        }
    }
}

/// Se pierden tres cuadros. Al invalidarlos, el siguiente se apoya en uno que el
/// receptor sí tiene y se ve bien sin necesidad de un cuadro clave.
#[test]
fn invalidar_no_produce_clave() {
    let after_losing_three = |invalidate: bool| {
        let mut bench = Bench::new(NVENC, config());
        let mut decoder = Decoder::new();
        for i in 0..13 {
            let (_, encoded) = bench.encode(i * 24, false);
            if i < 10 {
                decoder.decode(&encoded.data).unwrap();
            }
        }
        if invalidate {
            assert!(bench.encoder.invalidate(1_010).unwrap());
        }
        let (input, encoded) = bench.encode(13 * 24, false);
        assert!(!encoded.keyframe);
        decoder.decode(&encoded.data).map_or(0.0, |output| input.psnr(&output))
    };
    let (recovered, broken) = (after_losing_three(true), after_losing_three(false));
    println!("tras invalidar {recovered:.1} dB, sin invalidar {broken:.1} dB");
    assert!(recovered >= 30.0, "tras invalidar: {recovered:.1} dB");
    assert!(broken < recovered - 8.0, "sin invalidar debería verse mal: {broken:.1} y {recovered:.1} dB");
}

#[test]
fn sin_referencias_validas_hace_falta_una_clave() {
    let mut bench = Bench::new(NVENC, config());
    for i in 0..30 {
        bench.encode(i, false);
    }
    // Conserva 16: 1014 a 1029.
    assert!(bench.encoder.invalidate(1_015).unwrap(), "queda 1014");
    assert!(!bench.encoder.invalidate(1_014).unwrap(), "no queda ninguna");
    let (_, encoded) = bench.encode(30, true);
    assert!(encoded.keyframe);
    assert!(!bench.encoder.invalidate(1_030).unwrap(), "antes de la clave no hay nada que sirva");
}

#[test]
fn cambio_de_tasa_sin_clave() {
    for step in [NVENC, NVENC_HEVC, VENDOR, VENDOR_DRIVER, VENDOR_HEVC, VENDOR_HEVC_DRIVER, WINDOWS] {
        let mut bench = Bench::new(step, config());
        // Saltar por la página obliga a gastar todo el presupuesto.
        let spend = |bench: &mut Bench, first: u32| {
            let sizes: Vec<usize> = (first..first + 30)
                .map(|i| {
                    let (_, encoded) = bench.encode(i * 331 % (SIZE.1 * 2), false);
                    assert_eq!(encoded.keyframe, i == 0, "cuadro {i} con {step:?}");
                    encoded.data.len()
                })
                .collect();
            sizes[10..].iter().sum::<usize>() * 8 * 60 / 20
        };
        let before = spend(&mut bench, 0);
        // El de Windows no baja de 5 con una página nueva en cada cuadro, ni con la peor calidad.
        let slower: usize = if step == WINDOWS { 8_000_000 } else { 4_000_000 };
        bench.encoder.set_bitrate(slower as u32).unwrap();
        let after = spend(&mut bench, 30);
        println!("{step:?}: de {before} a {after} bps");
        assert!((10_000_000..24_000_000).contains(&before), "{step:?}: {before} bps en vez de 20 millones");
        assert!((slower / 2..slower * 5 / 4).contains(&after), "{step:?}: {after} bps en vez de {slower}");
    }
}

/// Lo que se aprende al desplazar no vale para la página siguiente. A 20 Mbps, medio mega son 200 ms sin ver nada.
#[test]
fn saltar_de_pagina_mientras_se_desplaza_no_hace_cola_en_la_red() {
    for step in [VENDOR, VENDOR_HEVC, WINDOWS] {
        let mut bench = Bench::new(step, EncoderConfig { width: 1920, height: 1080, ..config() });
        let mut decoder = Decoder::new();
        for i in 0..90u32 {
            // Cada 30 cuadros, a otra parte.
            let (input, encoded) = bench.encode(i / 30 * 1000 + i % 30 * 5, false);
            assert!(encoded.data.len() <= 150 * 1024, "{step:?}, {i}: {} KB", encoded.data.len() / 1024);
            assert!(!encoded.keyframe || i % 30 == 0, "{step:?}: clave en el {i}");
            if step.codec == Codec::H264 {
                let output =
                    decoder.decode(&encoded.data).unwrap_or_else(|| panic!("{step:?}: no salió el {i}"));
                assert!(
                    i % 30 < 20 || input.psnr(&output) > 35.0,
                    "{step:?}, {i}: {:.1} dB",
                    input.psnr(&output)
                );
            }
        }
    }
}

/// Una clave que nadie pidió, o un cuadro completo sin llegar a clave, emborrona la
/// imagen un instante; si fueran periódicos, se vería latir.
#[test]
fn nunca_sale_una_clave_sin_pedirla() {
    let gpu = gpu();
    let size = (320, 180);
    let page = Page::text(size.0, size.1, 7);
    let page = gpu.upload(&Picture { width: size.0, height: size.1, pixels: page.pixels });
    let mut converter = Converter::new(&gpu, size, Rotation::None, size).unwrap();
    converter.convert(&gpu, &page).unwrap();
    for step in [NVENC, NVENC_HEVC, VENDOR, VENDOR_DRIVER, VENDOR_HEVC, VENDOR_HEVC_DRIVER, WINDOWS] {
        let config = EncoderConfig { width: size.0, height: size.1, ..config() };
        let mut encoder = open(step, &gpu, converter.output(), config, None).unwrap();
        // Diez segundos con la imagen quieta: solo la clave vuelve a describirla.
        let still = |stamp| Frame { stamp, keyframe: stamp == 450, changed: 0.0 };
        let frames: Vec<Encoded> = (0..600).map(|stamp| encoder.encode(still(stamp)).unwrap()).collect();
        let keys: Vec<usize> = (0..600).filter(|i| frames[*i].keyframe).collect();
        assert_eq!(keys, [0, 450], "{step:?}");
        let largest = frames[100..450].iter().map(|frame| frame.data.len()).max().unwrap();
        println!("{step:?}: clave de {} bytes y ningún otro de más de {largest}", frames[450].data.len());
        assert!(largest < frames[450].data.len() / 10, "{step:?}: uno de {largest} bytes sin cambios");
    }
}

/// Sin esta declaración, muchos decodificadores retienen varios cuadros por si
/// llegaran desordenados.
#[test]
fn declara_que_no_hay_nada_que_reordenar() {
    for step in [NVENC, VENDOR, VENDOR_DRIVER, WINDOWS] {
        let mut bench = Bench::new(step, config());
        let (_, encoded) = bench.encode(0, false);
        let units = nal_units(&encoded.data);
        // Los de Media Foundation separan los cuadros, y el de Windows los parte en un trozo por hilo.
        let units: Vec<&[u8]> = units.into_iter().filter(|unit| ![6, 9].contains(&(unit[0] & 31))).collect();
        let kinds: Vec<u8> = units.iter().map(|unit| unit[0] & 31).collect();
        assert!(kinds[..3] == [7, 8, 5] && kinds[3..].iter().all(|kind| *kind == 5), "{step:?}: {kinds:?}");
        assert!(step != NVENC || kinds.len() == 3, "un único trozo de cuadro clave");
        let sps = Sps::parse(units[0]);
        assert_eq!(sps.profile, 100, "{step:?}: High");
        assert_eq!((sps.width, sps.height), SIZE, "{step:?}");
        // El de Windows no los dice: el celular los supone así.
        let color = (step != WINDOWS).then_some((false, 1, 1, 1));
        assert_eq!(sps.color, color, "{step:?}: BT.709 de rango limitado");
        assert_eq!(sps.max_reorder_frames, Some(0), "{step:?}");
        assert!(sps.max_dec_frame_buffering.unwrap() >= sps.ref_frames, "{step:?}");

        // Cada cuadro clave lleva su cabecera: quien llega tarde puede empezar ahí.
        bench.encode(5, false);
        let (_, encoded) = bench.encode(10, true);
        assert!(
            encoded.keyframe && nal_units(&encoded.data).iter().any(|unit| unit[0] & 31 == 7),
            "{step:?}"
        );
    }
}

#[test]
fn hevc_empieza_con_sus_cabeceras_y_sigue_sin_claves() {
    let mut bench = Bench::new(NVENC_HEVC, config());
    let kinds = |encoded: &Encoded| -> Vec<u8> {
        nal_units(&encoded.data).iter().map(|unit| unit[0] >> 1 & 63).collect()
    };
    let (_, first) = bench.encode(0, false);
    assert!(first.keyframe);
    let first = kinds(&first);
    assert_eq!(first[..3], [32, 33, 34], "VPS, SPS y PPS");
    assert!((19..=20).contains(&first[3]), "IDR, no {}", first[3]);
    for i in 1..8 {
        let (_, encoded) = bench.encode(i * 9, false);
        assert!(!encoded.keyframe && kinds(&encoded) == [1], "cuadro {i}: {:?}", kinds(&encoded));
    }
    assert!(bench.encoder.invalidate(1_005).unwrap());
    assert!(!bench.encode(80, false).1.keyframe);
}

/// El tamaño lo decide el monitor y el celular: con cualquiera debe funcionar.
#[test]
fn codifica_pantallas_de_cualquier_tamano() {
    let gpu = gpu();
    for step in [NVENC, NVENC_HEVC, VENDOR, VENDOR_DRIVER, WINDOWS] {
        for (screen, wanted) in [
            ((3840, 2160), (65535, 65535)),
            ((5120, 1440), (65535, 65535)),
            ((4096, 4096), (65535, 65535)),
            ((1440, 2560), (1920, 1920)),
            ((1366, 768), (1920, 1920)),
            ((3440, 1440), (1080, 2460)),
            ((1920, 1080), (1, 1)),
            ((640, 480), (0, 0)),
        ] {
            let limit = Limits::of(step).size;
            let (width, height) = fit(screen, (limit.0.min(wanted.0), limit.1.min(wanted.1)));
            let converter = Converter::new(&gpu, screen, Rotation::None, (width, height)).unwrap();
            for (fps, bitrate_bps, quality) in
                [(60, 20_000_000, Quality::Auto), (0, 0, Quality::Speed), (255, u32::MAX, Quality::Sharp)]
            {
                let config = EncoderConfig { width, height, fps, bitrate_bps, quality, ..config() };
                let encoded = open(step, &gpu, converter.output(), config, None)
                    .and_then(|mut encoder| encoder.encode(Frame { stamp: 1, keyframe: false, changed: 1.0 }))
                    .unwrap_or_else(|error| panic!("{step:?}, {config:?}: {error:#}"));
                assert!(encoded.keyframe);
            }
        }
    }
}
