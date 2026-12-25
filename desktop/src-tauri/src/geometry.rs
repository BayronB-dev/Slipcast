//! Medidas de la ventana: con un celular a la vista calza con su forma; en el inicio, la que quiera la persona.
//!
//! Todo en píxeles físicos salvo donde se diga otra cosa.

use serde::Deserialize;
use std::sync::OnceLock;

/// Lo que rodea a la imagen, en píxeles lógicos. La página usa el mismo archivo.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Layout {
    margin: f64,
    column: f64,
}

pub fn layout() -> Layout {
    static LAYOUT: OnceLock<Layout> = OnceLock::new();
    *LAYOUT.get_or_init(|| {
        serde_json::from_str(include_str!("../../src/lib/viewer-layout.json")).expect("medidas no válidas")
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Layout {
    /// Espacio de la ventana que no es imagen.
    pub fn around(self, scale: f64) -> Size {
        Size { width: (self.margin + self.column) * scale, height: 2.0 * self.margin * scale }
    }
}

/// Lado corto mínimo de la imagen al redimensionar, en píxeles lógicos.
const MIN_SHORT_SIDE: f64 = 220.0;

/// Tamaño interior de la ventana para una imagen con la forma de `stream`, con el lado
/// largo pedido o el mayor que quepa en `area`.
pub fn fit(stream: (u16, u16), long_side: f64, around: Size, area: Size) -> Size {
    let (width, height) = (stream.0.max(1) as f64, stream.1.max(1) as f64);
    let room =
        Size { width: (area.width - around.width).max(1.0), height: (area.height - around.height).max(1.0) };
    let scale = (long_side / width.max(height)).min(room.width / width).min(room.height / height);
    Size { width: (width * scale + around.width).round(), height: (height * scale + around.height).round() }
}

/// Lado largo de la imagen que hay ahora en una ventana de tamaño `inner`.
pub fn long_side(inner: Size, around: Size) -> f64 {
    (inner.width - around.width).max(inner.height - around.height)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Rect {
    pub fn at((left, top): (f64, f64), size: Size) -> Self {
        Self { left, top, right: left + size.width, bottom: top + size.height }
    }

    pub fn size(self) -> Size {
        Size { width: self.right - self.left, height: self.bottom - self.top }
    }
}

/// Entre dos sitios, cuando ha pasado `part` del tiempo. Arranca y llega despacio.
pub fn between(from: Rect, to: Rect, part: f64) -> Rect {
    let part = part.clamp(0.0, 1.0);
    let way = part * part * (3.0 - 2.0 * part);
    let side = |from: f64, to: f64| (from + (to - from) * way).round();
    Rect {
        left: side(from.left, to.left),
        top: side(from.top, to.top),
        right: side(from.right, to.right),
        bottom: side(from.bottom, to.bottom),
    }
}

/// Alto de la franja de arriba y ancho que tiene que asomar para poder agarrar una ventana.
const HANDLE: Size = Size { width: 120.0, height: 30.0 };

/// Si la persona puede agarrar la ventana por arriba y moverla.
pub fn reachable(window: Rect, area: Rect) -> bool {
    // Los bordes invisibles de Windows sobresalen unos píxeles de la pantalla.
    let across = window.right.min(area.right) - window.left.max(area.left);
    across >= HANDLE.width
        && window.top >= area.top - HANDLE.height / 2.0
        && window.top <= area.bottom - HANDLE.height
}

/// Coloca una ventana de tamaño `size` con el mismo centro que `old`, sin salirse de `area`.
pub fn recenter(old: Rect, size: Size, area: Rect) -> (f64, f64) {
    let place = |from: f64, to: f64, size: f64, low: f64, high: f64| {
        ((from + to - size) / 2.0).min(high - size).max(low)
    };
    (
        // Al par: con `round`, cada giro de ida y vuelta la correría un píxel.
        place(old.left, old.right, size.width, area.left, area.right).round_ties_even(),
        place(old.top, old.bottom, size.height, area.top, area.bottom).round_ties_even(),
    )
}

/// Un sitio recordado puede ser de un monitor que ya no está. Si no cabe en `area`, se encoge; y si no quedaría de
/// dónde agarrar la ventana, va al centro.
pub fn bring_back(window: Rect, area: Rect) -> Rect {
    let (own, room) = (window.size(), area.size());
    if own.width <= room.width && own.height <= room.height && reachable(window, area) {
        return window;
    }
    let size = Size { width: own.width.min(room.width), height: own.height.min(room.height) };
    Rect::at(recenter(area, size, area), size)
}

/// Bordes tal como los numera Windows en WM_SIZING.
const LEFT: usize = 1;
const RIGHT: usize = 2;
const TOP: usize = 3;
const TOP_LEFT: usize = 4;
const TOP_RIGHT: usize = 5;
const BOTTOM: usize = 6;
const BOTTOM_LEFT: usize = 7;

/// Corrige el rectángulo mientras la persona arrastra un borde, para que la imagen conserve
/// su forma (`aspect` = ancho entre alto). `around` incluye aquí el marco de la ventana.
pub fn constrain(rect: Rect, edge: usize, aspect: f64, around: Size, scale: f64) -> Rect {
    let smallest = MIN_SHORT_SIDE * scale * aspect.max(1.0);
    let by_height = (rect.bottom - rect.top - around.height) * aspect;
    let by_width = rect.right - rect.left - around.width;
    // Un borde manda con su propia medida; una esquina, con la mayor de las dos.
    let image = match edge {
        TOP | BOTTOM => by_height,
        LEFT | RIGHT => by_width,
        _ => by_width.max(by_height),
    }
    .max(smallest);
    let (width, height) = ((image + around.width).round(), (image / aspect + around.height).round());
    let mut out = rect;
    if matches!(edge, LEFT | TOP_LEFT | BOTTOM_LEFT) {
        out.left = rect.right - width;
    } else {
        out.right = rect.left + width;
    }
    if matches!(edge, TOP | TOP_LEFT | TOP_RIGHT) {
        out.top = rect.bottom - height;
    } else {
        out.bottom = rect.top + height;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AROUND: Size = Size { width: 70.0, height: 20.0 };
    const SCREEN: Size = Size { width: 1920.0, height: 1040.0 };
    const PORTRAIT: (u16, u16) = (720, 1640);
    const LANDSCAPE: (u16, u16) = (1640, 720);

    fn image(window: Size) -> (f64, f64) {
        (window.width - AROUND.width, window.height - AROUND.height)
    }

    #[test]
    fn la_ventana_calza_con_el_celular() {
        let window = fit(PORTRAIT, 820.0, AROUND, SCREEN);
        assert_eq!(image(window), (360.0, 820.0));
        assert_eq!(long_side(window, AROUND), 820.0);
    }

    #[test]
    fn al_girar_conserva_el_tamano_si_cabe() {
        let upright = fit(PORTRAIT, 820.0, AROUND, SCREEN);
        let sideways = fit(LANDSCAPE, long_side(upright, AROUND), AROUND, SCREEN);
        assert_eq!(image(sideways), (820.0, 360.0));
        let back = fit(PORTRAIT, long_side(sideways, AROUND), AROUND, SCREEN);
        assert_eq!(back, upright);
    }

    #[test]
    fn nunca_pide_mas_que_la_pantalla() {
        let window = fit(PORTRAIT, 5000.0, AROUND, SCREEN);
        assert_eq!(window.height, SCREEN.height);
        assert!((image(window).0 / image(window).1 - 720.0 / 1640.0).abs() < 0.002);
        let narrow = fit(LANDSCAPE, 5000.0, AROUND, Size { width: 800.0, height: 1040.0 });
        assert_eq!(narrow.width, 800.0);
        // Una imagen o una pantalla absurdas no rompen la cuenta.
        assert!(fit((0, 0), 800.0, AROUND, Size { width: 0.0, height: 0.0 }).width.is_finite());
    }

    #[test]
    fn al_girar_queda_centrada_y_dentro_de_la_pantalla() {
        let area = Rect { left: 0.0, top: 0.0, right: 1920.0, bottom: 1040.0 };
        let size = Size { width: 890.0, height: 380.0 };
        let middle = Rect { left: 700.0, top: 100.0, right: 1130.0, bottom: 940.0 };
        assert_eq!(recenter(middle, size, area), (470.0, 330.0));
        let corner = Rect { left: 1500.0, top: 200.0, right: 1930.0, bottom: 1040.0 };
        assert_eq!(recenter(corner, size, area), (1030.0, 430.0));
        let huge = Size { width: 3000.0, height: 2000.0 };
        assert_eq!(recenter(middle, huge, area), (0.0, 0.0), "si no cabe, se ve el principio");
    }

    #[test]
    fn girar_muchas_veces_no_la_corre_de_sitio() {
        let area = Rect { left: 0.0, top: 0.0, right: 1920.0, bottom: 1040.0 };
        let (upright, sideways) =
            (Size { width: 457.0, height: 875.0 }, Size { width: 932.0, height: 400.0 });
        let turn = |from: (f64, f64), old: Size, new| {
            recenter(
                Rect { left: from.0, top: from.1, right: from.0 + old.width, bottom: from.1 + old.height },
                new,
                area,
            )
        };
        let start = (739.0, 83.0);
        let mut at = start;
        for _ in 0..50 {
            at = turn(turn(at, upright, sideways), sideways, upright);
        }
        assert!((at.0 - start.0).abs() <= 1.0 && (at.1 - start.1).abs() <= 1.0, "{at:?}");
    }

    #[test]
    fn sabe_si_se_puede_agarrar() {
        let area = Rect { left: 0.0, top: 0.0, right: 1920.0, bottom: 1032.0 };
        let window = |left: f64, top: f64| Rect { left, top, right: left + 896.0, bottom: top + 619.0 };
        // Pegada a la izquierda, a medio salir por la derecha y por abajo.
        for (left, top) in [(512.0, 210.0), (-8.0, 0.0), (1700.0, 300.0), (300.0, 990.0)] {
            assert!(reachable(window(left, top), area), "{left}, {top}");
        }
        // Con el título por encima de la pantalla, en un monitor que ya no está o bajo la barra de tareas.
        for (left, top) in [(300.0, -300.0), (2500.0, 100.0), (-880.0, 100.0), (300.0, 1031.0)] {
            assert!(!reachable(window(left, top), area), "{left}, {top}");
        }
    }

    #[test]
    fn lo_recordado_de_un_monitor_que_ya_no_esta_vuelve_a_la_pantalla() {
        let area = Rect { left: 0.0, top: 0.0, right: 1920.0, bottom: 1032.0 };
        let own = Size { width: 896.0, height: 619.0 };
        let here = Rect::at((-8.0, 40.0), own);
        assert_eq!(bring_back(here, area), here, "donde la dejó la persona, aunque asome");
        let centered = Rect::at((512.0, 206.0), own);
        assert_eq!(bring_back(Rect::at((3600.0, 300.0), own), area), centered);
        assert_eq!(bring_back(Rect::at((300.0, -400.0), own), area), centered);
        let huge = Rect::at((100.0, 100.0), Size { width: 3400.0, height: 500.0 });
        assert_eq!(
            bring_back(huge, area),
            Rect::at((0.0, 266.0), Size { width: 1920.0, height: 500.0 }),
            "si no cabe, se encoge"
        );
    }

    #[test]
    fn de_una_forma_a_otra_sin_saltos_y_sin_correrse() {
        let from = Rect { left: 512.0, top: 206.0, right: 1408.0, bottom: 825.0 };
        let to = Rect { left: 737.0, top: 83.0, right: 1183.0, bottom: 948.0 };
        assert_eq!((between(from, to, 0.0), between(from, to, 1.0)), (from, to));
        assert_eq!(between(from, to, 7.0), to, "un cuadro que llega tarde no se pasa");
        let middle = |rect: Rect| ((rect.left + rect.right) / 2.0, (rect.top + rect.bottom) / 2.0);
        let mut last = from;
        for step in 0..=18 {
            let now = between(from, to, step as f64 / 18.0);
            assert!(now.left >= last.left && now.top <= last.top, "{step}: no vuelve atrás");
            assert!(now.left - last.left <= 20.0, "{step}: {} px de golpe", now.left - last.left);
            let ((x, y), (cx, cy)) = (middle(now), middle(from));
            assert!((x - cx).abs() <= 1.0 && (y - cy).abs() <= 1.0, "{step}: el centro no se mueve");
            last = now;
        }
    }

    #[test]
    fn redimensionar_conserva_la_forma_y_no_mueve_el_borde_opuesto() {
        let aspect = 0.5;
        let start = Rect { left: 100.0, top: 100.0, right: 570.0, bottom: 920.0 };
        for edge in 1..=8 {
            let mut dragged = start;
            if matches!(edge, 1 | 4 | 7) {
                dragged.left -= 60.0
            }
            if matches!(edge, 2 | 5 | 8) {
                dragged.right += 60.0
            }
            if matches!(edge, 3..=5) {
                dragged.top -= 60.0
            }
            if matches!(edge, 6..=8) {
                dragged.bottom += 60.0
            }
            let out = constrain(dragged, edge, aspect, AROUND, 1.0);
            let (w, h) = (out.right - out.left - AROUND.width, out.bottom - out.top - AROUND.height);
            assert!((w / h - aspect).abs() < 0.003, "borde {edge}: {w}x{h}");
            assert!(w > 400.0, "borde {edge}: agrandar agranda");
            assert_eq!(
                if matches!(edge, 1 | 4 | 7) { out.right } else { out.left },
                if matches!(edge, 1 | 4 | 7) { 570.0 } else { 100.0 }
            );
            assert_eq!(
                if matches!(edge, 3..=5) { out.bottom } else { out.top },
                if matches!(edge, 3..=5) { 920.0 } else { 100.0 }
            );
        }
    }

    #[test]
    fn en_una_esquina_manda_la_medida_que_mas_crece() {
        let start = Rect { left: 0.0, top: 0.0, right: 470.0, bottom: 820.0 };
        let wider = constrain(Rect { right: 530.0, ..start }, 8, 0.5, AROUND, 1.0);
        assert_eq!((wider.right, wider.bottom), (530.0, 940.0));
        let taller = constrain(Rect { bottom: 940.0, ..start }, 8, 0.5, AROUND, 1.0);
        assert_eq!((taller.right, taller.bottom), (530.0, 940.0));
    }

    #[test]
    fn no_se_encoge_hasta_desaparecer() {
        let tiny = Rect { left: 0.0, top: 0.0, right: 5.0, bottom: 5.0 };
        for aspect in [0.44, 2.28] {
            let out = constrain(tiny, 8, aspect, AROUND, 1.5);
            let (w, h) = (out.right - out.left - AROUND.width, out.bottom - out.top - AROUND.height);
            assert!((w.min(h) - 330.0).abs() <= 1.0, "{w}x{h}");
        }
    }

    #[test]
    fn las_medidas_son_las_de_la_pagina() {
        let around = layout().around(2.0);
        assert_eq!(around, Size { width: 140.0, height: 40.0 });
    }
}
