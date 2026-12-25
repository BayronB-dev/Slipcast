//! La ventana: una sola, con la forma del inicio o la del celular que se ve en ella. Pasa de una a otra a la vista y
//! recuerda cada una por separado.
//!
//! Se le habla a Windows directamente: Tauri mueve y estira en dos pasos, y no deja contestar mientras se arrastra un
//! borde.

use crate::geometry::{self, Rect, Size};
use crate::screen::{Room, Shape};
use crossbeam_channel::bounded;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::webview::Color;
use tauri::{AppHandle, Runtime, Theme, Webview, WebviewWindow};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmFlush, DwmSetWindowAttribute, DWMSBT_MAINWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE,
};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromRect, ReleaseDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    VREFRESH,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Parte del alto de la pantalla que ocupa la primera vez la imagen del celular.
const FIRST_HEIGHT: f64 = 0.82;
/// Lo que tarda en pasar de una forma a otra.
const GLIDE: Duration = Duration::from_millis(300);
/// Un retoque, como el de la forma exacta que dice el celular al contestar. Se nota menos de golpe.
const TOUCH_UP: f64 = 24.0;
/// El tamaño mínimo por dentro con un celular a la vista, en píxeles lógicos.
const LEAST: f64 = 200.0;
/// El del inicio. Tauri lo cumple mientras la persona la estira, pero no cuando la lleva la app.
pub const HOME_LEAST: Size = Size { width: 720.0, height: 520.0 };

/// Lo que acaba de terminar con la ventana en su tamaño normal, ni maximizada ni minimizada ni acoplada a un lado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// La persona la soltó.
    Moved,
    /// La estiró: ese tamaño es el que quiere.
    Sized,
    /// Volvió a su tamaño normal.
    Restored,
}

/// Lo que se sabe de la ventana desde su propio hilo y desde los demás.
struct Rules {
    /// Ancho entre alto del celular que se ve; 0 en el inicio.
    aspect: AtomicU64,
    /// Todavía no tiene la forma que le toca.
    owed: AtomicBool,
    /// La persona la tiene agarrada.
    held: AtomicBool,
    sized: AtomicBool,
    /// Maximizada, minimizada o acoplada.
    odd: AtomicBool,
    /// Cambia con cada forma nueva: la animación de la anterior lo deja.
    turn: AtomicU32,
    /// De una en una. No lo toma nunca el hilo de la ventana.
    moving: Mutex<()>,
    /// Dónde estaba la última vez que tuvo su tamaño normal. Ya medido: al cerrarse no se le puede preguntar.
    seen: Mutex<Option<Place>>,
    settled: Box<dyn Fn(Settled) + Send + Sync>,
}

impl Rules {
    fn aspect(&self) -> Option<f64> {
        Some(f64::from_bits(self.aspect.load(Relaxed))).filter(|aspect| *aspect > 0.0)
    }
}

/// Sitio por fuera y tamaño por dentro, en píxeles físicos.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    width: u32,
    height: u32,
    /// La del monitor en el que se midió: en otro, el mismo tamaño son otros píxeles. 0 si no se sabe, como en lo que
    /// dejaron las versiones anteriores.
    #[serde(default)]
    scale: f64,
}

/// Lo que se recuerda de una vez a otra. Con los nombres de cuando eran dos ventanas: quien actualiza no lo pierde.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Places {
    #[serde(rename = "main")]
    home: Option<Place>,
    /// Aquí solo importa el tamaño.
    #[serde(rename = "viewer-")]
    phone: Option<Place>,
}

pub struct Frame {
    file: PathBuf,
    places: Places,
    /// Lo que hay escrito.
    kept: Places,
    window: Option<(isize, Arc<Rules>)>,
    phone: Option<Shape>,
    /// Hacia dónde va, mientras no haya llegado; desde dónde y desde cuándo.
    flight: Option<(Rect, Rect, Instant)>,
}

impl Frame {
    pub fn new(file: PathBuf) -> Self {
        let places = std::fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok());
        let places: Places = places.unwrap_or_default();
        Self { file, places, kept: places, window: None, phone: None, flight: None }
    }

    /// Se hace cargo de una ventana recién creada, que todavía no se ve, y la pone donde estaba el inicio. `settled`
    /// corre en el hilo de la ventana.
    pub fn take<R: Runtime>(
        &mut self,
        window: &WebviewWindow<R>,
        settled: impl Fn(Settled) + Send + Sync + 'static,
    ) -> tauri::Result<()> {
        let hwnd = window.hwnd()?;
        let rules = self.adopt(hwnd, settled);
        let (own, given, (done, attached)) = (hwnd.0 as isize, rules.clone(), bounded::<()>(0));
        // Solo se puede hacer desde el hilo de la ventana. Hasta entonces no admitiría la forma de un celular.
        window.run_on_main_thread(move || {
            unsafe { attach(HWND(own as _), given) };
            drop(done);
        })?;
        let _ = attached.recv_timeout(Duration::from_secs(5));
        if let Some(home) = self.home(hwnd) {
            // La lleva la app, quizá a un monitor con otra escala.
            rules.owed.store(true, Relaxed);
            put(hwnd, home);
            rules.owed.store(false, Relaxed);
        }
        Ok(())
    }

    fn adopt(&mut self, hwnd: HWND, settled: impl Fn(Settled) + Send + Sync + 'static) -> Arc<Rules> {
        let rules = Arc::new(Rules {
            aspect: AtomicU64::default(),
            owed: AtomicBool::default(),
            held: AtomicBool::default(),
            sized: AtomicBool::default(),
            odd: AtomicBool::default(),
            turn: AtomicU32::default(),
            moving: Mutex::default(),
            seen: Mutex::new(place(hwnd)),
            settled: Box::new(settled),
        });
        self.window = Some((hwnd.0 as isize, rules.clone()));
        rules
    }

    /// Toma la forma de un celular, desde el inicio o porque giró. `Some` si va a verse: con qué tamaño por dentro queda.
    pub fn show(&mut self, shape: Shape, smooth: bool) -> Option<Room> {
        self.remember();
        self.phone = Some(shape);
        let (_, rules) = self.window.as_ref()?;
        rules.aspect.store((shape.0.max(1) as f64 / shape.1.max(1) as f64).to_bits(), Relaxed);
        self.apply(smooth, false)
    }

    /// Vuelve a la forma del inicio, donde estaba.
    pub fn leave(&mut self, smooth: bool) -> Option<Room> {
        self.phone.take()?;
        let (_, rules) = self.window.as_ref()?;
        rules.aspect.store(0, Relaxed);
        self.apply(smooth, false)
    }

    /// Va de una forma a otra.
    pub fn moving(&self) -> bool {
        self.flight.is_some() && self.owed()
    }

    fn owed(&self) -> bool {
        self.window.as_ref().is_some_and(|(_, rules)| rules.owed.load(Relaxed))
    }

    /// Lo que hizo la persona manda; lo que quedara a medias se termina.
    pub fn settle(&mut self, what: Settled, smooth: bool) {
        let Some((_, rules)) = self.window.clone() else { return };
        if what == Settled::Sized {
            rules.owed.store(false, Relaxed);
        }
        if rules.owed.load(Relaxed) {
            self.apply(smooth, what == Settled::Moved);
        } else if self.phone.is_some() && what != Settled::Restored {
            // También si solo la movió: en otro monitor, el tamaño que le tocaría es otro.
            self.places.phone = rules.seen.lock().or(self.places.phone);
        }
        self.remember();
    }

    /// Anota dónde está el inicio y lo escribe. También con la ventana ya cerrada.
    pub fn remember(&mut self) {
        self.note();
        if self.places == self.kept {
            return;
        }
        match write(&self.file, &self.places) {
            Ok(()) => self.kept = self.places,
            Err(e) => log::warn!("no se guardó el sitio de la ventana: {e}"),
        }
    }

    /// La ventana se cerró.
    pub fn gone(&mut self) {
        self.remember();
        if let Some((_, rules)) = self.window.take() {
            rules.turn.fetch_add(1, Relaxed);
        }
        self.phone = None;
    }

    /// Solo cuenta con la forma del inicio ya puesta: la del celular, o una a medio camino, no es suya.
    fn note(&mut self) {
        let Some((_, rules)) = &self.window else { return };
        if self.phone.is_none() && !rules.owed.load(Relaxed) {
            self.places.home = rules.seen.lock().or(self.places.home);
        }
    }

    /// Donde estaba el inicio, si ese monitor sigue ahí.
    fn home(&self, hwnd: HWND) -> Option<Rect> {
        let place = self.places.home.filter(|place| place.width > 0 && place.height > 0)?;
        let corner = (place.x as f64, place.y as f64);
        let ground = Ground::of(hwnd, Rect::at(corner, place.size()));
        let (size, grown) = (place.size(), ground.scale / place.scale_or(ground.scale));
        let size = Size {
            width: (size.width * grown).max(HOME_LEAST.width * ground.scale).round(),
            height: (size.height * grown).max(HOME_LEAST.height * ground.scale).round(),
        };
        Some(geometry::bring_back(Rect::at(corner, ground.outside(size)), ground.area))
    }

    /// Con la forma del celular y el tamaño que le dejó la persona, en el centro de `at` y sin salirse de la pantalla.
    fn around(&self, hwnd: HWND, shape: Shape, at: Rect) -> Rect {
        let ground = Ground::of(hwnd, at);
        let (area, own) = (ground.area.size(), geometry::layout().around(ground.scale));
        let long = self.places.phone.map_or(area.height * FIRST_HEIGHT, |place| {
            let scale = place.scale_or(ground.scale);
            geometry::long_side(place.size(), geometry::layout().around(scale)) * ground.scale / scale
        });
        let room = Size { width: area.width - ground.frame.width, height: area.height - ground.frame.height };
        let size = ground.outside(geometry::fit(shape, long, own, room));
        Rect::at(geometry::recenter(at, size, ground.area), size)
    }

    /// Le da la forma que le toca. `moved`: la persona acaba de soltarla, y ahí se queda.
    fn apply(&mut self, smooth: bool, moved: bool) -> Option<Room> {
        let (window, rules) = self.window.clone()?;
        let hwnd = HWND(window as _);
        let now = outer(hwnd)?;
        // Si iba de camino, cuenta el sitio al que iba.
        let flying = self.flight.take().filter(|_| !moved && self.owed());
        let inside = |to: Rect| {
            let place = Ground::of(hwnd, to).place(to);
            smooth.then_some((place.width, place.height))
        };
        if odd(hwnd) {
            // La imagen se ajusta dentro. La forma la tomará cuando vuelva a su tamaño normal.
            rules.owed.store(true, Relaxed);
            rules.turn.fetch_add(1, Relaxed);
            return inside(now).filter(|_| !unsafe { IsIconic(hwnd) }.as_bool());
        }
        let to = match self.phone {
            Some(shape) => {
                let to = self.around(hwnd, shape, flying.map_or(now, |(goal, ..)| goal));
                // Ya calza: se queda donde la persona la puso.
                let fits = to.size() == now.size() && geometry::reachable(now, Ground::of(hwnd, now).area);
                if fits && flying.is_none() {
                    now
                } else {
                    to
                }
            }
            None => {
                let home = self.home(hwnd)?;
                let near = || geometry::recenter(now, home.size(), Ground::of(hwnd, now).area);
                if moved {
                    Rect::at(near(), home.size())
                } else {
                    home
                }
            }
        };
        let (from, start) = match flying {
            Some((goal, from, start)) if smooth && close(goal, to) => (from, start),
            None if close(now, to) => (now, Instant::now() - GLIDE),
            _ if !smooth => (now, Instant::now() - GLIDE),
            _ => (now, Instant::now()),
        };
        self.flight = Some((to, from, start));
        // La que estuviera en marcha da su último paso antes de que empiece esta.
        let turn = {
            let _alone = rules.moving.lock();
            rules.owed.store(true, Relaxed);
            rules.turn.fetch_add(1, Relaxed) + 1
        };
        if start.elapsed() >= GLIDE {
            glide(hwnd, from, to, start, turn, &rules);
            return None;
        }
        let gliding = {
            let rules = rules.clone();
            move || glide(HWND(window as _), from, to, start, turn, &rules)
        };
        if thread::Builder::new().name("forma".into()).spawn(gliding).is_err() {
            glide(hwnd, from, to, Instant::now() - GLIDE, turn, &rules);
        }
        inside(to)
    }
}

fn close(a: Rect, b: Rect) -> bool {
    [a.left - b.left, a.top - b.top, a.right - b.right, a.bottom - b.bottom]
        .iter()
        .all(|d| d.abs() <= TOUCH_UP)
}

/// Lleva la ventana de un sitio a otro al ritmo del monitor. Con el PC cargado da menos pasos, pero el último lo da
/// siempre. Si la persona la agarra o la maximiza a mitad, lo deja: se termina cuando la suelte.
fn glide(hwnd: HWND, from: Rect, to: Rect, start: Instant, turn: u32, rules: &Rules) {
    loop {
        let part = start.elapsed().as_secs_f64() / GLIDE.as_secs_f64();
        {
            let _alone = rules.moving.lock();
            if rules.turn.load(Relaxed) != turn || rules.held.load(Relaxed) || odd(hwnd) {
                return;
            }
            put(hwnd, geometry::between(from, to, part));
            if part >= 1.0 {
                return rules.owed.store(false, Relaxed);
            }
        }
        let asked = Instant::now();
        let drawn = unsafe { DwmFlush() };
        // Con la pantalla apagada no hay a quién esperar.
        if drawn.is_err() || asked.elapsed() < Duration::from_millis(1) {
            thread::sleep(Duration::from_millis(8));
        }
    }
}

fn write(file: &Path, places: &Places) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Entero o nada: pueden estar apagando el PC.
    let new = file.with_extension("nuevo");
    std::fs::write(&new, serde_json::to_vec_pretty(places)?)?;
    std::fs::rename(new, file)
}

impl Place {
    fn size(self) -> Size {
        Size { width: self.width as f64, height: self.height as f64 }
    }

    fn scale_or(self, other: f64) -> f64 {
        if self.scale > 0.0 {
            self.scale
        } else {
            other
        }
    }
}

/// Lo que depende del monitor en el que cae un sitio.
struct Ground {
    /// Sin la barra de tareas.
    area: Rect,
    scale: f64,
    /// Lo que añade el marco de Windows.
    frame: Size,
}

impl Ground {
    fn of(hwnd: HWND, at: Rect) -> Self {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut same) = (96, 96);
        let mut frame = RECT::default();
        unsafe {
            let monitor = MonitorFromRect(&windows_rect(at), MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(monitor, &mut info);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
            #[cfg(test)]
            if tests::on_second(hwnd, at) {
                dpi = dpi * 3 / 2;
            }
            let (style, more) = (GetWindowLongW(hwnd, GWL_STYLE), GetWindowLongW(hwnd, GWL_EXSTYLE));
            // Maximizada o minimizada no cambia lo que mide su marco cuando vuelva.
            let style = WINDOW_STYLE(style as u32) & !(WS_MAXIMIZE | WS_MINIMIZE);
            let _ = AdjustWindowRectExForDpi(&mut frame, style, false, WINDOW_EX_STYLE(more as u32), dpi);
        }
        let mut area = rect(info.rcWork);
        if area.size().width <= 0.0 {
            // Sin ningún monitor, como al apagarse el único que hay.
            area = Rect::at((0.0, 0.0), Size { width: 1280.0, height: 720.0 });
        }
        Self { area, scale: dpi as f64 / 96.0, frame: rect(frame).size() }
    }

    fn outside(&self, inner: Size) -> Size {
        Size { width: inner.width + self.frame.width, height: inner.height + self.frame.height }
    }

    fn place(&self, outer: Rect) -> Place {
        let inside = |outer: f64, frame: f64| (outer - frame).max(0.0) as u32;
        Place {
            x: outer.left as i32,
            y: outer.top as i32,
            width: inside(outer.size().width, self.frame.width),
            height: inside(outer.size().height, self.frame.height),
            scale: self.scale,
        }
    }
}

/// Maximizada, minimizada o acoplada a un lado: su tamaño no es suyo.
fn odd(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() || IsWindowArranged(hwnd).as_bool() }
}

fn outer(hwnd: HWND) -> Option<Rect> {
    let mut found = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut found) }.ok().map(|()| rect(found))
}

fn place(hwnd: HWND) -> Option<Place> {
    outer(hwnd).map(|now| Ground::of(hwnd, now).place(now))
}

/// Espera al hilo de la ventana.
fn put(hwnd: HWND, to: Rect) {
    let (at, size) = (windows_rect(to), to.size());
    let flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE;
    let _ =
        unsafe { SetWindowPos(hwnd, None, at.left, at.top, size.width as i32, size.height as i32, flags) };
}

fn rect(from: RECT) -> Rect {
    Rect {
        left: from.left as f64,
        top: from.top as f64,
        right: from.right as f64,
        bottom: from.bottom as f64,
    }
}

fn windows_rect(from: Rect) -> RECT {
    RECT {
        left: from.left as i32,
        top: from.top as i32,
        right: from.right as i32,
        bottom: from.bottom as i32,
    }
}

/// La persona quiere ver las animaciones de Windows: lo mismo que mira la página.
pub fn wants_motion() -> bool {
    let mut on = windows::core::BOOL::from(true);
    let asked = SPI_GETCLIENTAREAANIMATION;
    let _ = unsafe { SystemParametersInfoW(asked, 0, Some(&mut on as *mut _ as _), Default::default()) };
    on.as_bool()
}

/// `mesa`, el color medio de la pared: la ventana se ve unas centésimas antes que su página, también al crecer, y de
/// noche ese blanco es un destello.
pub fn paint_wall<R: Runtime>(window: &WebviewWindow<R>) {
    let wall = match window.theme() {
        Ok(Theme::Dark) => Color(0x2A, 0x27, 0x43, 0xFF),
        _ => Color(0xF4, 0xEB, 0xF3, 0xFF),
    };
    let _ = window.set_background_color(Some(wall));
    if window.hwnd().is_ok_and(extend_bar) {
        // Se sumaría al de la barra. Con negro queda solo el de ella.
        let page: &Webview<R> = window.as_ref();
        let _ = page.window().set_background_color(Some(Color(0, 0, 0, 0xFF)));
    }
}

/// Al crecer la ventana, Windows enseña negro lo que todavía no pintó nadie: una franja que parpadea en el borde. Así
/// enseña el mismo material de la barra de título, que no cambia. Antes de Windows 11 22H2 no se puede.
fn extend_bar(hwnd: HWND) -> bool {
    let material = DWMSBT_MAINWINDOW;
    let all = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
    unsafe {
        let (value, size) = (&material as *const _ as _, size_of_val(&material) as u32);
        DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, value, size).is_ok()
            && DwmExtendFrameIntoClientArea(hwnd, &all).is_ok()
    }
}

/// Lado largo que conviene pedirle al celular: algo más de lo que cabe en pantalla, para que
/// el texto pequeño se siga leyendo.
pub fn wanted_side<R: Runtime>(handle: &AppHandle<R>) -> u16 {
    let height = handle.primary_monitor().ok().flatten().map_or(1080, |m| m.work_area().size.height);
    (height * 3 / 2).clamp(1280, 1920) as u16
}

/// Más de 60 cuadros por segundo solo si el monitor principal los enseña.
pub fn wanted_fps() -> u8 {
    let hz = unsafe {
        let dc = GetDC(None);
        let hz = GetDeviceCaps(Some(dc), VREFRESH);
        ReleaseDC(None, dc);
        hz
    };
    if hz >= 100 {
        120
    } else {
        60
    }
}

const SUBCLASS: usize = 0x4D49_5252;

/// La ventana se queda con `rules` hasta que se destruya.
///
/// # Safety
/// `hwnd` debe ser una ventana de este mismo hilo.
unsafe fn attach(hwnd: HWND, rules: Arc<Rules>) {
    let data = Arc::into_raw(rules);
    if !SetWindowSubclass(hwnd, Some(watch), SUBCLASS, data as usize).as_bool() {
        drop(Arc::from_raw(data));
    }
}

unsafe extern "system" fn watch(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let rules = &*(data as *const Rules);
    let pass = || DefSubclassProc(hwnd, message, wparam, lparam);
    match message {
        WM_ENTERSIZEMOVE => {
            rules.held.store(true, Relaxed);
            rules.sized.store(false, Relaxed);
        }
        WM_SIZING => {
            rules.sized.store(true, Relaxed);
            if let (Some(aspect), Some(now)) = (rules.aspect(), outer(hwnd)) {
                let ground = Ground::of(hwnd, now);
                let page = geometry::layout().around(ground.scale);
                // Windows garantiza que aquí hay un RECT que se puede corregir.
                let asked = &mut *(lparam.0 as *mut RECT);
                let fixed =
                    geometry::constrain(rect(*asked), wparam.0, aspect, ground.outside(page), ground.scale);
                *asked = windows_rect(fixed);
                return LRESULT(1);
            }
        }
        WM_EXITSIZEMOVE => {
            rules.held.store(false, Relaxed);
            if !odd(hwnd) {
                *rules.seen.lock() = place(hwnd);
                let sized = rules.sized.load(Relaxed);
                (rules.settled)(if sized { Settled::Sized } else { Settled::Moved });
            }
        }
        // El mínimo del inicio no vale para un celular, ni mientras se pasa de uno a otro.
        WM_GETMINMAXINFO if rules.aspect().is_some() || rules.owed.load(Relaxed) => {
            let answer = pass();
            let ground = Ground::of(hwnd, outer(hwnd).unwrap_or(rect(RECT::default())));
            let least = LEAST * ground.scale;
            let Size { width, height } = ground.outside(Size { width: least, height: least });
            (*(lparam.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: width as i32, y: height as i32 };
            return answer;
        }
        // Al pasar a un monitor con otra escala, Tauri la agranda o la encoge en esa proporción. Cuando la lleva la app,
        // ya va con el tamaño que le toca allí.
        WM_DPICHANGED if rules.owed.load(Relaxed) && !rules.held.load(Relaxed) && !odd(hwnd) => {
            let asked = outer(hwnd);
            let answer = pass();
            asked.into_iter().for_each(|asked| put(hwnd, asked));
            return answer;
        }
        WM_WINDOWPOSCHANGED => {
            let answer = pass();
            let now = odd(hwnd);
            // En la mano de la persona, el último sitio puede ser medio fuera: así llega al borde donde la acopla.
            if !now && !rules.held.load(Relaxed) {
                *rules.seen.lock() = place(hwnd);
            }
            if rules.odd.swap(now, Relaxed) && !now && !rules.held.load(Relaxed) {
                (rules.settled)(Settled::Restored);
            }
            return answer;
        }
        WM_NCDESTROY => {
            let _ = RemoveWindowSubclass(hwnd, Some(watch), SUBCLASS);
            drop(Arc::from_raw(data as *const Rules));
        }
        _ => {}
    }
    pass()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{unbounded, Receiver};
    use std::cell::Cell;
    use std::collections::HashMap;
    use windows::core::w;

    const HOME: Rect = Rect { left: 120.0, top: 90.0, right: 1016.0, bottom: 709.0 };
    const PHONE: Shape = (720, 1640);

    /// Dónde le empieza a cada ventana de prueba, por la derecha, un monitor con la escala una vez y media mayor.
    static SECOND: Mutex<Option<HashMap<isize, f64>>> = Mutex::new(None);

    thread_local! {
        static THERE: Cell<bool> = const { Cell::new(false) };
    }

    pub fn on_second(hwnd: HWND, at: Rect) -> bool {
        SECOND.lock().as_ref().and_then(|all| all.get(&(hwnd.0 as isize))).is_some_and(|x| middle(at).0 >= *x)
    }

    /// Lo que hacen Windows, al pasar la ventana de un monitor a otro, y Tauri, al enterarse.
    unsafe extern "system" fn like_tauri(
        hwnd: HWND,
        message: u32,
        first: WPARAM,
        second: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        match message {
            WM_WINDOWPOSCHANGED => {
                let now = outer(hwnd).unwrap();
                let there = on_second(hwnd, now);
                if THERE.replace(there) != there {
                    let (Size { width, height }, scale) = (now.size(), if there { 1.5 } else { 1.0 / 1.5 });
                    let size = Size { width: width * scale, height: height * scale };
                    let suggested = windows_rect(Rect::at((now.left, now.top), size));
                    SendMessageW(hwnd, WM_DPICHANGED, None, Some(LPARAM(&suggested as *const RECT as isize)));
                }
            }
            WM_DPICHANGED => put(hwnd, rect(*(second.0 as *const RECT))),
            _ => {}
        }
        DefSubclassProc(hwnd, message, first, second)
    }

    /// Una ventana de verdad que nunca se muestra, con su propio hilo, como en la app.
    struct Bench {
        window: isize,
        frame: Frame,
        said: Receiver<Settled>,
        file: PathBuf,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let file =
                std::env::temp_dir().join(format!("slipcast-ventana-{name}-{}.json", std::process::id()));
            let _ = std::fs::remove_file(&file);
            Self::with(file)
        }

        fn with(file: PathBuf) -> Self {
            let mut frame = Frame::new(file.clone());
            let (born, window) = bounded(0);
            let (rules, given) = bounded::<Arc<Rules>>(0);
            let thread = thread::spawn(move || unsafe {
                let style = WS_OVERLAPPEDWINDOW;
                let (at, size) = (windows_rect(HOME), HOME.size());
                let hwnd = CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    None,
                    style,
                    at.left,
                    at.top,
                    size.width as i32,
                    size.height as i32,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                born.send(hwnd.0 as isize).unwrap();
                let given = given.recv().unwrap();
                assert!(SetWindowSubclass(hwnd, Some(like_tauri), 1, 0).as_bool());
                attach(hwnd, given);
                let mut message = MSG::default();
                while IsWindow(Some(hwnd)).as_bool() && GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
            });
            let window = window.recv().unwrap();
            let (say, said) = unbounded();
            rules.send(frame.adopt(HWND(window as _), move |what| _ = say.send(what))).unwrap();
            Self { window, frame, said, file, thread: Some(thread) }
        }

        fn hwnd(&self) -> HWND {
            HWND(self.window as _)
        }

        fn rect(&self) -> Rect {
            outer(self.hwnd()).unwrap()
        }

        fn send(&self, message: u32, first: usize, second: isize) -> isize {
            unsafe { SendMessageW(self.hwnd(), message, Some(WPARAM(first)), Some(LPARAM(second))).0 }
        }

        /// Espera a que llegue a donde iba.
        fn arrive(&self) -> Rect {
            let limit = Instant::now() + Duration::from_secs(10);
            while self.frame.window.as_ref().unwrap().1.owed.load(Relaxed) {
                assert!(Instant::now() < limit, "se quedó a medias en {:?}", self.rect());
                thread::sleep(Duration::from_millis(2));
            }
            self.rect()
        }

        /// Cuánto se aparta de la forma del celular la imagen que cabe.
        fn off(&self, (width, height): Shape) -> f64 {
            let ground = Ground::of(self.hwnd(), self.rect());
            let (inner, own) = (ground.place(self.rect()).size(), geometry::layout().around(ground.scale));
            let image = (inner.width - own.width) / (inner.height - own.height);
            (image / (width as f64 / height as f64) - 1.0).abs()
        }

        /// Lo que hace Windows cuando la persona la agarra, la lleva a otro sitio y la suelta.
        fn drag(&mut self, to: Rect) -> Settled {
            self.send(WM_ENTERSIZEMOVE, 0, 0);
            put(self.hwnd(), to);
            self.send(WM_EXITSIZEMOVE, 0, 0);
            self.said.recv_timeout(Duration::from_secs(5)).unwrap()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.send(WM_CLOSE, 0, 0);
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_NULL, WPARAM(0), LPARAM(0)) };
            let _ = std::fs::remove_file(&self.file);
            SECOND.lock().as_mut().and_then(|all| all.remove(&self.window));
            drop(self.thread.take());
        }
    }

    fn middle(rect: Rect) -> (f64, f64) {
        ((rect.left + rect.right) / 2.0, (rect.top + rect.bottom) / 2.0)
    }

    #[test]
    fn va_y_vuelve_sin_moverse_de_su_centro_ni_perder_su_sitio() {
        let mut bench = Bench::new("ida");
        assert_eq!(bench.rect(), HOME);
        let room = bench.frame.show(PHONE, true).expect("se ve cambiar");
        let there = bench.arrive();
        let ground = Ground::of(bench.hwnd(), there);
        let place = ground.place(there);
        assert_eq!((place.width, place.height), room, "acaba como dijo");
        assert!(bench.off(PHONE) < 0.01);
        assert!((middle(there).0 - middle(HOME).0).abs() <= 1.0, "{there:?}");
        assert!(there.top >= ground.area.top && there.bottom <= ground.area.bottom, "{there:?}");

        let turned = bench.frame.show((1640, 720), true);
        assert!(turned.is_some_and(|(width, height)| width > height));
        bench.arrive();
        assert!(bench.off((1640, 720)) < 0.01);
        assert!(bench.frame.leave(true).is_some());
        assert_eq!(bench.arrive(), HOME);
        assert!(bench.frame.leave(true).is_none(), "ya estaba");
        bench.frame.show(PHONE, false);
        assert!(bench.off(PHONE) < 0.01, "sin animación, en el acto");
        bench.frame.leave(false);
        assert_eq!(bench.rect(), HOME);
    }

    /// Lo que se supone de un celular que no se ha visto casi nunca es exacto.
    #[test]
    fn la_forma_exacta_no_empieza_de_nuevo_la_animacion() {
        let mut bench = Bench::new("retoque");
        let start = Instant::now();
        bench.frame.show((1080, 2400), true);
        thread::sleep(GLIDE / 2);
        assert!(bench.frame.show(PHONE, true).is_some(), "la página tiene que saber el tamaño nuevo");
        bench.arrive();
        assert!(start.elapsed() < GLIDE * 3 / 2, "{:?}", start.elapsed());
        assert!(bench.off(PHONE) < 0.01);
        assert!(bench.frame.show((1080, 2400), true).is_none(), "ya parada, el retoque es de golpe");
        assert!(bench.off((1080, 2400)) < 0.01);
    }

    #[test]
    fn cambiar_de_idea_a_mitad_no_deja_nada_a_medias() {
        let mut bench = Bench::new("idea");
        for wait in [0, 40, 120, 250] {
            bench.frame.show(PHONE, true);
            thread::sleep(Duration::from_millis(wait));
            bench.frame.show((1080, 2400), true);
            thread::sleep(Duration::from_millis(wait / 2));
            bench.frame.leave(true);
            thread::sleep(Duration::from_millis(wait / 3));
            bench.frame.show(PHONE, true);
            bench.frame.leave(true);
        }
        assert_eq!(bench.arrive(), HOME);
        bench.frame.remember();
        assert_eq!(
            bench.frame.home(bench.hwnd()),
            Some(HOME),
            "una forma a medio camino no es la del inicio"
        );
    }

    #[test]
    fn si_la_persona_la_agarra_a_mitad_manda_ella() {
        let mut bench = Bench::new("mano");
        bench.frame.show(PHONE, true);
        thread::sleep(Duration::from_millis(100));
        bench.send(WM_ENTERSIZEMOVE, 0, 0);
        thread::sleep(Duration::from_millis(30));
        let held = bench.rect();
        thread::sleep(GLIDE);
        assert_eq!(bench.rect(), held, "se quedó en su mano");
        // La suelta en otro sitio: ahí toma la forma que le tocaba.
        let there = Rect::at((held.left + 200.0, held.top), held.size());
        put(bench.hwnd(), there);
        bench.send(WM_EXITSIZEMOVE, 0, 0);
        let what = bench.said.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(what, Settled::Moved);
        bench.frame.settle(what, true);
        let now = bench.arrive();
        assert!(bench.off(PHONE) < 0.01 && (middle(now).0 - middle(there).0).abs() <= 1.0, "{now:?}");

        // Ya con su forma, moverla no se la cambia, ni entonces ni cuando el celular vuelva a contestar.
        let size = Size { width: now.size().width - 100.0, height: now.size().height - 220.0 };
        let there = Rect::at((240.0, 60.0), size);
        let what = bench.drag(there);
        bench.frame.settle(what, true);
        assert_eq!((what, bench.rect()), (Settled::Moved, there), "como la dejó otro monitor");
        bench.frame.show(PHONE, true);
        let now = bench.arrive();
        assert!((now.size().height - size.height).abs() <= 1.0, "{now:?} {there:?}");

        // Y al volver al inicio, lo mismo: su tamaño, donde la soltó.
        bench.frame.leave(true);
        thread::sleep(Duration::from_millis(100));
        let there = Rect::at((300.0, 150.0), bench.rect().size());
        let what = bench.drag(there);
        bench.frame.settle(what, true);
        let now = bench.arrive();
        assert_eq!(now.size(), HOME.size());
        assert!((middle(now).0 - middle(there).0).abs() <= 1.0);
    }

    /// Tauri la agranda o la encoge por su cuenta al pasar de uno a otro, y eso no es lo que se le pidió.
    #[test]
    fn entre_monitores_con_distinta_escala_llega_con_el_tamano_pedido() {
        let mut bench = Bench::new("escala");
        SECOND.lock().get_or_insert_default().insert(bench.window, 1000.0);
        // Que quepa también agrandada: Windows no deja que una ventana sea mayor que la pantalla.
        bench.frame.places.phone = Some(Place { x: 0, y: 0, width: 300, height: 540, scale: 1.0 });
        let mut first = None;
        for smooth in [false, true, false] {
            bench.frame.show(PHONE, smooth);
            let phone = bench.arrive();
            let (now, before) = (phone.size().height, *first.get_or_insert(phone.size().height));
            assert!((now - before).abs() < 8.0, "del mismo tamaño que la primera vez: {now} y {before}");
            let what = bench.drag(Rect::at((1300.0, 60.0), phone.size()));
            assert!(bench.rect().size().width > phone.size().width * 1.4, "en la mano de la persona, sí");
            bench.frame.settle(what, smooth);
            bench.frame.leave(smooth);
            assert_eq!(bench.arrive(), HOME);
            bench.frame.remember();
            assert_eq!(bench.frame.home(bench.hwnd()), Some(HOME), "y así se recuerda");
        }
    }

    #[test]
    fn al_estirarla_conserva_la_forma_del_celular_y_se_recuerda_aparte() {
        let mut bench = Bench::new("tamano");
        let mut asked = RECT { left: 100, top: 100, right: 700, bottom: 300 };
        let sizing = |bench: &Bench, asked: &mut RECT| {
            bench.send(WM_SIZING, WMSZ_RIGHT as usize, asked as *mut RECT as isize)
        };
        sizing(&bench, &mut asked);
        assert_eq!(asked.bottom, 300, "el inicio, como quiera");
        bench.frame.show(PHONE, true);
        bench.arrive();
        assert_eq!(sizing(&bench, &mut asked), 1);
        assert_eq!((asked.left, asked.top, asked.right), (100, 100, 700), "solo se corrige el alto");
        assert!(asked.bottom > 1000);

        bench.send(WM_ENTERSIZEMOVE, 0, 0);
        let mut asked = RECT { left: 100, top: 100, right: 420, bottom: 300 };
        sizing(&bench, &mut asked);
        put(bench.hwnd(), rect(asked));
        bench.send(WM_EXITSIZEMOVE, 0, 0);
        let what = bench.said.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(what, Settled::Sized);
        bench.frame.settle(what, true);
        assert_eq!(bench.rect(), rect(asked), "el tamaño lo pone la persona");
        let small = bench.rect().size();
        bench.frame.leave(false);
        assert_eq!(bench.rect(), HOME);
        bench.frame.show(PHONE, false);
        assert!((bench.rect().size().width - small.width).abs() <= 1.0, "{:?} {small:?}", bench.rect());

        // Se cierra a mitad de una transmisión: la próxima vez, cada una como estaba.
        bench.send(WM_CLOSE, 0, 0);
        bench.frame.gone();
        let places: Places = serde_json::from_slice(&std::fs::read(&bench.file).unwrap()).unwrap();
        assert_eq!(places, bench.frame.places);
        let (home, phone) = (places.home.unwrap(), places.phone.unwrap());
        assert_eq!((home.x, home.y), (HOME.left as i32, HOME.top as i32));
        assert!(home.width > home.height && phone.width < phone.height, "{places:?}");
    }

    /// Una ventana cerrada ya no dice cuánto mide su marco: si se contara como parte de ella, crecería cada vez.
    #[test]
    fn cerrar_en_el_inicio_no_la_hace_crecer() {
        let mut bench = Bench::new("cerrar");
        let own = Ground::of(bench.hwnd(), HOME).place(HOME);
        bench.send(WM_CLOSE, 0, 0);
        assert!(outer(bench.hwnd()).is_none());
        bench.frame.gone();
        assert_eq!(bench.frame.places.home, Some(own));
        assert_eq!(Frame::new(bench.file.clone()).places, bench.frame.places);
    }

    /// El archivo que dejó la versión anterior, con más cosas y con el visor como otra ventana.
    #[test]
    fn se_entiende_lo_que_recordaba_la_version_anterior() {
        let old = r#"{ "main": { "width": 880, "height": 580, "x": 333, "y": 77, "prev_x": 0, "prev_y": 0,
            "maximized": false, "visible": true, "decorated": true, "fullscreen": false },
            "viewer-": { "width": 441, "height": 866, "x": 9, "y": 9, "maximized": false } }"#;
        let places: Places = serde_json::from_str(old).unwrap();
        assert_eq!(places.home, Some(Place { x: 333, y: 77, width: 880, height: 580, scale: 0.0 }));
        assert_eq!(places.phone.map(Place::size), Some(Size { width: 441.0, height: 866.0 }));
        assert_eq!(serde_json::from_str::<Places>("{}").unwrap(), Places::default());
    }

    /// Para acoplarla, la persona la lleva hasta el borde con el cursor: ese no es un sitio que quiera recordar.
    #[test]
    fn al_acoplarla_arrastrandola_se_recuerda_donde_estaba_antes() {
        let mut bench = Bench::new("acoplar");
        let own = Ground::of(bench.hwnd(), HOME).place(HOME);
        bench.send(WM_ENTERSIZEMOVE, 0, 0);
        put(bench.hwnd(), Rect::at((-440.0, 200.0), HOME.size()));
        bench.frame.remember();
        assert_eq!(bench.frame.places.home, Some(own));
        // Al soltarla, Windows la agranda. Maximizada cuenta igual que acoplada, y esto sí se puede pedir.
        let _ = unsafe { ShowWindow(bench.hwnd(), SW_HIDE) };
        unsafe { SetWindowLongW(bench.hwnd(), GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_MAXIMIZE).0 as i32) };
        assert!(odd(bench.hwnd()));
        bench.send(WM_EXITSIZEMOVE, 0, 0);
        bench.frame.remember();
        assert_eq!(bench.frame.places.home, Some(own));
        assert!(bench.said.try_recv().is_err(), "y no la soltó en ningún sitio");
    }

    /// Un monitor que se desconecta, u otra escala en Windows: el inicio vuelve del tamaño que se veía.
    #[test]
    fn el_inicio_recordado_con_otra_escala_no_sale_diminuto() {
        let mut bench = Bench::new("diminuto");
        let hwnd = bench.hwnd();
        let scale = Ground::of(hwnd, HOME).scale;
        let mut inside = |place: Place| {
            bench.frame.places.home = Some(place);
            let home = bench.frame.home(hwnd).unwrap();
            let place = Ground::of(hwnd, home).place(home);
            (place.width, place.height)
        };
        let place = Place { x: 100, y: 80, width: 450, height: 300, scale: scale / 2.0 };
        assert_eq!(inside(place), (900, 600));
        let least = ((HOME_LEAST.width * scale) as u32, (HOME_LEAST.height * scale) as u32);
        assert_eq!(inside(Place { scale: 0.0, ..place }), least, "sin saberla, al menos el mínimo");
        let own = Place { x: 100, y: 80, width: 880, height: 580, scale };
        assert_eq!(inside(own), (880, 580));
    }

    #[test]
    fn el_minimo_depende_de_lo_que_se_ve() {
        let mut bench = Bench::new("minimo");
        let least = |bench: &Bench| {
            let mut info = MINMAXINFO { ptMinTrackSize: POINT { x: 777, y: 555 }, ..Default::default() };
            bench.send(WM_GETMINMAXINFO, 0, &mut info as *mut _ as isize);
            info.ptMinTrackSize
        };
        assert_ne!(least(&bench).x, 0);
        let home = least(&bench);
        bench.frame.show(PHONE, false);
        let phone = least(&bench);
        assert!(phone.x < 300 && phone.y < 300, "{phone:?}");
        bench.frame.leave(false);
        assert_eq!(least(&bench), home);
    }
}
