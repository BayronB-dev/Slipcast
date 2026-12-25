//! Cursor del PC: viaja aparte de la imagen y el celular lo dibuja al instante.

use mirror_proto::session::{CursorShape, Point};
use std::collections::VecDeque;
use windows::Win32::Graphics::Dxgi::{
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

/// Un ratón de 1000 Hz avisa cada milisegundo; más de 250 por segundo no se nota.
const MIN_SPACING_US: u64 = 4_000;
/// Formas que se dan por conocidas; quien las recibe debe guardar al menos estas.
const KNOWN_SHAPES: usize = 64;
/// Tamaño a partir del cual los datos no pueden ser de un cursor.
const MAX_RAW_SIDE: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Monochrome,
    Color,
    MaskedColor,
}

impl ShapeKind {
    pub fn from_dxgi(kind: u32) -> Option<Self> {
        [
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, Self::Monochrome),
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, Self::Color),
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, Self::MaskedColor),
        ]
        .into_iter()
        .find_map(|(value, shape)| (value.0 as u32 == kind).then_some(shape))
    }
}

/// Forma tal como la entrega Windows. En las monocromas `height` es el doble del
/// real: primero va la máscara AND y debajo la XOR.
#[derive(Clone, Copy, Debug)]
pub struct RawShape<'a> {
    pub kind: ShapeKind,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub hot_x: i32,
    pub hot_y: i32,
    pub data: &'a [u8],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pixel {
    Clear,
    Color([u8; 4]),
    /// Invierte lo que haya debajo.
    Invert,
}

/// Convierte a RGBA sin premultiplicar, como máximo de [`CursorShape::MAX_SIDE`]
/// de lado. `None` si los datos no son coherentes.
pub fn to_rgba(raw: &RawShape) -> Option<CursorShape> {
    let monochrome = raw.kind == ShapeKind::Monochrome;
    let (width, height) = (raw.width, if monochrome { raw.height / 2 } else { raw.height });
    if !(1..=MAX_RAW_SIDE).contains(&width) || !(1..=MAX_RAW_SIDE).contains(&height) {
        return None;
    }
    let row = if monochrome { width.div_ceil(8) } else { width * 4 } as usize;
    let rows = if monochrome { height * 2 } else { height } as usize;
    let pitch = raw.pitch as usize;
    if pitch < row || raw.data.len() < pitch.checked_mul(rows - 1)?.checked_add(row)? {
        return None;
    }

    let (w, h) = (width as usize, height as usize);
    let pixel = |x: usize, y: usize| -> Pixel {
        if monochrome {
            let bit = |row: usize| raw.data[row * pitch + x / 8] & (0x80 >> (x % 8)) != 0;
            return match (bit(y), bit(y + h)) {
                (false, false) => Pixel::Color([0, 0, 0, 255]),
                (false, true) => Pixel::Color([255; 4]),
                (true, false) => Pixel::Clear,
                (true, true) => Pixel::Invert,
            };
        }
        let at = y * pitch + x * 4;
        let [b, g, r, a] = [raw.data[at], raw.data[at + 1], raw.data[at + 2], raw.data[at + 3]];
        match raw.kind {
            ShapeKind::MaskedColor if a == 0 => Pixel::Color([r, g, b, 255]),
            ShapeKind::MaskedColor if [r, g, b] == [0; 3] => Pixel::Clear,
            ShapeKind::MaskedColor => Pixel::Invert,
            _ => Pixel::Color([r, g, b, a]),
        }
    };
    let pixels: Vec<Pixel> =
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| pixel(x, y)).collect();
    let rgba: Vec<[u8; 4]> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| match pixels[y * w + x] {
            Pixel::Color(color) => color,
            Pixel::Invert => [0, 0, 0, 255],
            Pixel::Clear if touches_inverted(&pixels, w, h, x, y) => [255; 4],
            Pixel::Clear => [0; 4],
        })
        .collect();

    let hot_x = raw.hot_x.clamp(0, width as i32 - 1) as u32;
    let hot_y = raw.hot_y.clamp(0, height as i32 - 1) as u32;
    let (rgba, small_w, small_h) = shrink(rgba, w, h);
    let mut shape = CursorShape {
        id: 0,
        width: small_w as u16,
        height: small_h as u16,
        hot_x: (hot_x * small_w as u32 / width) as u16,
        hot_y: (hot_y * small_h as u32 / height) as u16,
        rgba: rgba.into_flattened(),
    };
    shape.id = content_id(&shape);
    Some(shape)
}

fn touches_inverted(pixels: &[Pixel], w: usize, h: usize, x: usize, y: usize) -> bool {
    let columns = x.saturating_sub(1)..=(x + 1).min(w - 1);
    (y.saturating_sub(1)..=(y + 1).min(h - 1))
        .any(|row| columns.clone().any(|column| pixels[row * w + column] == Pixel::Invert))
}

/// Reduce promediando áreas, con el color pesado por la opacidad para que lo
/// transparente no tiña los bordes.
fn shrink(rgba: Vec<[u8; 4]>, w: usize, h: usize) -> (Vec<[u8; 4]>, usize, usize) {
    let max = CursorShape::MAX_SIDE as usize;
    let side = w.max(h);
    if side <= max {
        return (rgba, w, h);
    }
    let (small_w, small_h) = ((w * max / side).max(1), (h * max / side).max(1));
    let mut small = Vec::with_capacity(small_w * small_h);
    for y in 0..small_h {
        for x in 0..small_w {
            let (rows, columns) = (
                y * h / small_h..((y + 1) * h).div_ceil(small_h),
                x * w / small_w..((x + 1) * w).div_ceil(small_w),
            );
            let count = (rows.len() * columns.len()) as u32;
            let mut sum = [0u32; 4];
            for [r, g, b, a] in rows.flat_map(|row| &rgba[row * w..][columns.clone()]) {
                let alpha = *a as u32;
                sum[0] += *r as u32 * alpha;
                sum[1] += *g as u32 * alpha;
                sum[2] += *b as u32 * alpha;
                sum[3] += alpha;
            }
            let [r, g, b, alpha] = sum;
            let color = |channel: u32| (channel + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
            small.push([color(r), color(g), color(b), ((alpha + count / 2) / count) as u8]);
        }
    }
    (small, small_w, small_h)
}

/// El número sale del contenido (FNV-1a), así que la misma forma conserva el
/// suyo aunque el agente se reinicie. El 0 significa que aún no hay forma.
fn content_id(shape: &CursorShape) -> u32 {
    let header = [shape.width, shape.height, shape.hot_x, shape.hot_y].map(u16::to_le_bytes);
    let hash =
        header.as_flattened().iter().chain(&shape.rgba).fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| {
            (hash ^ *byte as u64).wrapping_mul(0x0100_0000_01B3)
        });
    ((hash >> 32) as u32 ^ hash as u32).max(1)
}

/// Posición de 0 a 65535 de un píxel de la superficie transmitida.
pub fn to_point(x: i32, y: i32, width: u32, height: u32) -> Point {
    let scale = |px: i32, size: u32| {
        let last = size.saturating_sub(1) as u64;
        let px = (px.max(0) as u64).min(last);
        (px * 65535 + last / 2).checked_div(last).unwrap_or(0) as u16
    };
    Point { x: scale(x, width), y: scale(y, height) }
}

type CursorView = (Point, bool, u32);

/// Decide qué hay que contar del cursor y cuándo.
#[derive(Debug, Default)]
pub struct CursorTracker {
    known: VecDeque<u32>,
    shape: Option<CursorShape>,
    place: Option<(Point, bool)>,
    sent: Option<CursorView>,
    sent_us: Option<u64>,
}

impl CursorTracker {
    /// Devuelve la forma si hay que enviarla.
    pub fn shape(&mut self, shape: CursorShape) -> Option<CursorShape> {
        let id = shape.id;
        self.shape = Some(shape);
        if self.known.contains(&id) {
            return None;
        }
        self.remember(id);
        self.shape.clone()
    }

    pub fn moved(&mut self, pos: Point, visible: bool) {
        self.place = Some((pos, visible));
    }

    /// Quien mira es nuevo o empezó otra vez: no tiene formas ni posición.
    pub fn forget_viewer(&mut self) {
        self.known.clear();
        self.sent = None;
        self.sent_us = None;
        if let Some(id) = self.shape.as_ref().map(|shape| shape.id) {
            self.remember(id);
        }
    }

    pub fn current_shape(&self) -> Option<&CursorShape> {
        self.shape.as_ref()
    }

    /// Posición, visibilidad y forma, si cambiaron y ya toca avisar.
    pub fn due(&mut self, now_us: u64) -> Option<CursorView> {
        if self.deadline_us()? > now_us {
            return None;
        }
        self.sent = self.view();
        self.sent_us = Some(now_us);
        self.sent
    }

    /// Cuándo hay que volver a llamar a [`Self::due`].
    pub fn deadline_us(&self) -> Option<u64> {
        let view = self.view()?;
        (self.sent != Some(view)).then(|| self.sent_us.map_or(0, |sent| sent + MIN_SPACING_US))
    }

    fn view(&self) -> Option<CursorView> {
        let (pos, visible) = self.place?;
        Some((pos, visible, self.shape.as_ref().map_or(0, |shape| shape.id)))
    }

    fn remember(&mut self, id: u32) {
        if self.known.len() == KNOWN_SHAPES {
            self.known.pop_front();
        }
        self.known.push_back(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    fn raw(kind: ShapeKind, width: u32, height: u32, pitch: u32, data: &[u8]) -> RawShape<'_> {
        RawShape { kind, width, height, pitch, hot_x: 0, hot_y: 0, data }
    }

    fn pixels(shape: &CursorShape) -> Vec<[u8; 4]> {
        shape.rgba.as_chunks::<4>().0.to_vec()
    }

    #[test]
    fn formas_de_cursor() {
        // Monocromo: una fila de máscara AND y otra de máscara XOR.
        let mono = to_rgba(&raw(ShapeKind::Monochrome, 8, 2, 1, &[0b1100_0111, 0b0010_0000])).unwrap();
        assert_eq!((mono.width, mono.height), (8, 1));
        assert_eq!(pixels(&mono), [CLEAR, CLEAR, WHITE, BLACK, BLACK, CLEAR, CLEAR, CLEAR]);

        // Color: BGRA con transparencia sin premultiplicar.
        let color = to_rgba(&raw(ShapeKind::Color, 2, 1, 8, &[10, 20, 30, 128, 1, 2, 3, 0])).unwrap();
        assert_eq!(pixels(&color), [[30, 20, 10, 128], [3, 2, 1, 0]]);

        // Color enmascarado: alfa 0 pinta el color y alfa 255 lo mezcla con XOR.
        let data = [10, 20, 30, 0, 0, 0, 0, 255, 0, 0, 0, 255];
        let masked = to_rgba(&raw(ShapeKind::MaskedColor, 3, 1, 12, &data)).unwrap();
        assert_eq!(pixels(&masked), [[30, 20, 10, 255], CLEAR, CLEAR]);
    }

    /// La barra de texto clásica invierte el fondo, algo que RGBA no puede
    /// expresar: negra con borde blanco se ve sobre cualquier color.
    #[test]
    fn lo_que_invierte_el_fondo_se_ve_sobre_cualquier_color() {
        let mono = to_rgba(&raw(ShapeKind::Monochrome, 8, 2, 1, &[0b1111_1111, 0b0001_0000])).unwrap();
        assert_eq!(pixels(&mono), [CLEAR, CLEAR, WHITE, BLACK, WHITE, CLEAR, CLEAR, CLEAR]);

        let data = [0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255];
        let masked = to_rgba(&raw(ShapeKind::MaskedColor, 4, 1, 16, &data)).unwrap();
        assert_eq!(pixels(&masked), [WHITE, BLACK, WHITE, CLEAR]);
    }

    #[test]
    fn un_cursor_enorme_se_reduce_con_su_punto_activo() {
        // Mitad izquierda roja y opaca, mitad derecha transparente con basura.
        let data: Vec<u8> = (0..256 * 200)
            .flat_map(|i| if i % 256 < 128 { [0, 0, 200, 255] } else { [77, 77, 77, 0] })
            .collect();
        let big = RawShape { hot_x: 100, hot_y: 50, ..raw(ShapeKind::Color, 256, 200, 1024, &data) };
        let small = to_rgba(&big).unwrap();
        assert_eq!((small.width, small.height), (128, 100));
        assert_eq!((small.hot_x, small.hot_y), (50, 25));
        assert_eq!(small.rgba.len(), 128 * 100 * 4);
        assert_eq!(pixels(&small)[10], [200, 0, 0, 255], "el color no debe mezclarse con lo transparente");
        assert_eq!(pixels(&small)[120][3], 0);
    }

    #[test]
    fn la_misma_forma_tiene_siempre_el_mismo_numero() {
        let data = [1, 2, 3, 255, 4, 5, 6, 255];
        let a = to_rgba(&raw(ShapeKind::Color, 2, 1, 8, &data)).unwrap();
        let b = to_rgba(&raw(ShapeKind::Color, 2, 1, 8, &data)).unwrap();
        let moved = to_rgba(&RawShape { hot_x: 1, ..raw(ShapeKind::Color, 2, 1, 8, &data) }).unwrap();
        let turned = to_rgba(&raw(ShapeKind::Color, 1, 2, 4, &data)).unwrap();
        assert_eq!(a, b);
        assert!(a.id != 0 && a.id != moved.id && a.id != turned.id);
    }

    #[test]
    fn una_forma_incoherente_se_ignora() {
        let data = vec![0u8; 4096];
        for (kind, width, height, pitch, len) in [
            (ShapeKind::Color, 32, 32, 128, 4095),
            (ShapeKind::Color, 32, 32, 64, 4096),
            (ShapeKind::Color, 0, 32, 128, 4096),
            (ShapeKind::Color, 32, 0, 128, 4096),
            (ShapeKind::Color, u32::MAX, u32::MAX, u32::MAX, 4096),
            (ShapeKind::Monochrome, 32, 1, 4, 4096),
            (ShapeKind::Monochrome, 33, 2, 4, 4096),
            (ShapeKind::MaskedColor, 1, 1, 4, 0),
        ] {
            let shape = to_rgba(&raw(kind, width, height, pitch, &data[..len]));
            assert!(shape.is_none(), "{kind:?} {width}x{height} paso {pitch} con {len} bytes");
        }
        let outside = RawShape { hot_x: -5, hot_y: 900, ..raw(ShapeKind::Color, 32, 32, 128, &data) };
        let shape = to_rgba(&outside).unwrap();
        assert_eq!((shape.hot_x, shape.hot_y), (0, 31));
    }

    /// Quien inyecta la entrada convierte la posición en píxel con
    /// `round(pos * (tamaño - 1) / 65535)`: debe volver al mismo píxel.
    #[test]
    fn la_posicion_vuelve_al_mismo_pixel() {
        for size in [1u32, 2, 145, 768, 1080, 1366, 1920, 2560, 3840, 7680] {
            for px in 0..size {
                let point = to_point(px as i32, px as i32, size, size);
                for pos in [point.x, point.y] {
                    assert_eq!((pos as u64 * (size - 1) as u64 + 32767) / 65535, px as u64, "{px} de {size}");
                }
            }
        }
        assert_eq!(to_point(-40, 5000, 1920, 1080), Point { x: 0, y: 65535 });
        assert_eq!(to_point(1, 1, 0, 0), Point { x: 0, y: 0 });
    }

    fn shape(seed: u8) -> CursorShape {
        to_rgba(&raw(ShapeKind::Color, 1, 1, 4, &[seed, 0, 0, 255])).unwrap()
    }

    #[test]
    fn cada_forma_se_envia_una_sola_vez() {
        let mut tracker = CursorTracker::default();
        assert!(tracker.shape(shape(1)).is_some());
        assert!(tracker.shape(shape(2)).is_some());
        assert!(tracker.shape(shape(1)).is_none(), "ya la tiene");

        tracker.moved(Point { x: 5, y: 6 }, true);
        assert_eq!(tracker.due(0), Some((Point { x: 5, y: 6 }, true, shape(1).id)));

        // Quien empieza a mirar no tiene nada todavía.
        tracker.forget_viewer();
        assert_eq!(tracker.current_shape(), Some(&shape(1)));
        assert_eq!(tracker.due(1), Some((Point { x: 5, y: 6 }, true, shape(1).id)));
    }

    #[test]
    fn un_raton_de_1000_hz_no_genera_1000_avisos() {
        let mut tracker = CursorTracker::default();
        let mut sent = Vec::new();
        for ms in 0..1000u64 {
            tracker.moved(Point { x: ms as u16, y: 0 }, true);
            sent.extend(tracker.due(ms * 1000));
        }
        assert!((200..=260).contains(&sent.len()), "{} avisos", sent.len());

        // La última posición siempre llega, aunque ya no se mueva más.
        let deadline = tracker.deadline_us().expect("queda una posición por enviar");
        assert!(deadline <= 1_000_000 + MIN_SPACING_US);
        assert_eq!(tracker.due(deadline).unwrap().0.x, 999);
        assert_eq!(tracker.deadline_us(), None);
        assert_eq!(tracker.due(deadline + 1_000_000), None, "sin cambios no se repite");
    }

    #[test]
    fn el_primer_movimiento_tras_una_pausa_sale_al_instante() {
        let mut tracker = CursorTracker::default();
        tracker.moved(Point { x: 1, y: 1 }, true);
        assert!(tracker.due(10_000).is_some());
        tracker.moved(Point { x: 2, y: 1 }, true);
        assert_eq!(tracker.due(500_000).unwrap().0.x, 2);
        tracker.moved(Point { x: 2, y: 1 }, false);
        assert!(!tracker.due(900_000).unwrap().1, "ocultarse también se avisa");
    }
}
