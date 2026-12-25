//! Teclado y ratón: convierte lo que llega del celular en entrada de Windows.
//!
//! Todo sale por `SendInput` con la marca [`INPUT_TAG`]. Se recuerda lo que
//! queda pulsado para poder soltarlo si la conexión se corta.

use super::video::cursor::to_point;
use super::{desktop, SurfaceRect, INPUT_TAG};
use mirror_proto::session::{InputEvent, KeyCode, MouseButton, Point, TouchPhase};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Eventos por llamada al escribir: así un texto largo no deja fuera al ratón y
/// al teclado del propio PC mientras se inserta.
const TEXT_BATCH: usize = 128;
/// Espera antes de volver a intentar soltar lo que Windows no aceptó.
const RELEASE_RETRY: Duration = Duration::from_millis(50);
/// Quien controla avisa cada 150 ms de cada tecla que sigue pulsada. Sin noticias
/// durante este tiempo se deja de repetir: quizá ya la soltó y la red no lo contó.
const REPEAT_PATIENCE: Duration = Duration::from_millis(400);
/// Y pasado este otro, se suelta.
const HOLD_PATIENCE: Duration = Duration::from_millis(1500);

const MOVE_ABSOLUTE: MOUSE_EVENT_FLAGS =
    MOUSE_EVENT_FLAGS(MOUSEEVENTF_MOVE.0 | MOUSEEVENTF_ABSOLUTE.0 | MOUSEEVENTF_VIRTUALDESK.0);

const RIGHT_CTRL: KeyCode = KeyCode(0xE01D);
const RIGHT_SHIFT: KeyCode = KeyCode(0x36);
const RIGHT_WIN: KeyCode = KeyCode(0xE05C);
const BUTTONS: [MouseButton; 5] =
    [MouseButton::Left, MouseButton::Right, MouseButton::Middle, MouseButton::Back, MouseButton::Forward];
/// Con una de estas pulsada, una letra es un atajo y no texto.
const SHORTCUT_MODIFIERS: [KeyCode; 6] =
    [KeyCode::CTRL, RIGHT_CTRL, KeyCode::ALT, KeyCode::ALT_GR, KeyCode::WIN, RIGHT_WIN];
/// Interruptores: mantenerlos pulsados no debe repetirlos.
const TOGGLES: [KeyCode; 9] = [
    KeyCode(0x3A), // Bloq Mayús
    KeyCode(0x45), // Bloq Núm
    KeyCode(0x46), // Bloq Despl
    KeyCode::PRINT_SCREEN,
    KeyCode::MENU,
    KeyCode::MUTE,
    KeyCode::PLAY_PAUSE,
    KeyCode::MEDIA_NEXT,
    KeyCode::MEDIA_PREV,
];

/// Se usa desde un solo hilo, sin ventanas ni ganchos: si Windows cambia de
/// escritorio, el hilo lo sigue. Al destruirse suelta todo lo pulsado.
pub struct InputInjector {
    platform: Box<dyn Platform>,
    surface: SurfaceRect,
    /// En el orden en que se pulsó.
    held: Vec<Held>,
    /// Dedo que hace de botón izquierdo; los demás se ignoran.
    finger: Option<u8>,
    /// Tecla que se está repitiendo y cuándo toca la próxima vez.
    repeating: Option<(KeyCode, Instant)>,
    /// Los botones del PC estaban invertidos al pulsar el que sigue pulsado.
    swapped: bool,
    /// Ya hubo entrada del celular.
    started: bool,
    failing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Button(MouseButton),
    Key(KeyCode),
}

#[derive(Clone, Copy)]
struct Held {
    control: Control,
    /// Windows no aceptó soltarlo: hay que reintentarlo.
    stuck: bool,
    /// Última vez que quien controla dijo que lo tiene pulsado.
    heard: Instant,
}

impl Held {
    /// Cuándo darlo por soltado si no llegan más noticias. Los botones no las dan.
    fn expiry(&self) -> Option<Instant> {
        matches!(self.control, Control::Key(_)).then(|| self.heard + HOLD_PATIENCE)
    }
}

impl InputInjector {
    pub fn new() -> Self {
        Self::with(Win32)
    }

    fn with(platform: impl Platform + 'static) -> Self {
        Self {
            platform: Box::new(platform),
            surface: SurfaceRect::default(),
            held: Vec::new(),
            finger: None,
            repeating: None,
            swapped: false,
            started: false,
            failing: false,
        }
    }

    /// Zona a la que se refieren las posiciones. Sin ella, todo el escritorio.
    pub fn set_surface(&mut self, rect: SurfaceRect) {
        self.surface = rect;
    }

    pub fn pointer(&mut self, pos: Point) {
        self.prepare();
        self.emit(&[self.move_to(pos)]);
    }

    pub fn apply(&mut self, event: &InputEvent) {
        self.apply_at(event, Instant::now());
    }

    fn apply_at(&mut self, event: &InputEvent, now: Instant) {
        self.prepare();
        match event {
            InputEvent::Button { button, down, pos } => self.button(*button, *down, Some(*pos)),
            InputEvent::Wheel { dx, dy } => self.wheel(*dx, *dy),
            InputEvent::Key { code, down } => self.key(*code, *down, now),
            InputEvent::Text(text) => self.text(text),
            InputEvent::Touch { id, phase, pos } => self.touch(*id, *phase, *pos),
            // Solo tienen sentido en el celular.
            InputEvent::Global(_) => {}
            InputEvent::ReleaseAll => self.release_all(),
        }
    }

    /// Escribe el texto tal cual, sin depender de la distribución del teclado.
    pub fn type_text(&mut self, text: &str) {
        self.prepare();
        let mut inputs = Vec::with_capacity(TEXT_BATCH + 4);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match control_key(c) {
                _ if c == '\r' && chars.peek() == Some(&'\n') => {}
                Some(code) => inputs.extend(tap(code)),
                None if c.is_control() => {}
                None => {
                    for &mut unit in c.encode_utf16(&mut [0; 2]) {
                        inputs.extend([true, false].map(|down| key_event(unit, KEYEVENTF_UNICODE, down)));
                    }
                }
            }
            if inputs.len() >= TEXT_BATCH {
                if !self.emit(&inputs) {
                    return;
                }
                inputs.clear();
            }
        }
        self.emit(&inputs);
    }

    /// Suelta todo lo pulsado, empezando por lo último.
    pub fn release_all(&mut self) {
        self.prepare();
        self.finger = None;
        self.repeating = None;
        self.release(|_| true);
    }

    /// Mueve el cursor adonde ya está. Windows lo cuenta como actividad, y con eso
    /// enciende la pantalla si dormía.
    pub fn stir(&mut self) {
        self.platform.follow_desktop();
        let mut at = POINT::default();
        if in_physical_pixels(|| unsafe { GetCursorPos(&mut at) }).is_ok() {
            let desktop = self.platform.virtual_desktop();
            let x = normalize(at.x.into(), desktop.left, desktop.width);
            let y = normalize(at.y.into(), desktop.top, desktop.height);
            self.emit(&[mouse_input(MOVE_ABSOLUTE, x, y, 0)]);
        }
    }

    /// Dónde está el cursor dentro de la zona que se ve. `None` si no hay zona o si
    /// Windows no lo dice.
    pub fn position(&self) -> Option<Point> {
        let SurfaceRect { left, top, width, height } = self.surface;
        if width == 0 || height == 0 {
            return None;
        }
        let mut at = POINT::default();
        in_physical_pixels(|| unsafe { GetCursorPos(&mut at) }).ok()?;
        Some(to_point(at.x - left, at.y - top, width, height))
    }

    /// Lo que depende del tiempo: repite la tecla que sigue pulsada, como haría
    /// un teclado físico, suelta las que llevan demasiado sin noticias y vuelve a
    /// intentar soltar lo que Windows no aceptó.
    /// Devuelve cuándo hay que volver a llamarla; `None` si no hace falta.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        self.release_stuck();
        self.release(|held| held.expiry().is_some_and(|expiry| expiry <= now));
        if let Some((code, _)) = self.repeating.filter(|(_, due)| *due <= now) {
            if self.repeatable_until(code).is_some_and(|until| now <= until) {
                self.emit(&[key_input(code, true)]);
                // Las repeticiones atrasadas se pierden: saldrían todas de golpe.
                self.repeating = Some((code, now + self.platform.repeat_timing().1));
            }
        }
        // Vencida y sin repetir es que faltan noticias: si llegan, se vuelve a pasar por aquí.
        let repeat = self
            .repeating
            .filter(|(code, due)| {
                *due > now && self.repeatable_until(*code).is_some_and(|until| *due <= until)
            })
            .map(|(_, due)| due);
        let retry = self.held.iter().any(|held| held.stuck).then(|| now + RELEASE_RETRY);
        let expiry = self.held.iter().filter(|held| !held.stuck).filter_map(Held::expiry).min();
        repeat.into_iter().chain(retry).chain(expiry).min()
    }

    /// Hasta cuándo se puede repetir con las noticias que hay; `None` si ya no está pulsada.
    fn repeatable_until(&self, code: KeyCode) -> Option<Instant> {
        let held = self.held.iter().find(|held| held.control == Control::Key(code))?;
        Some(held.heard + REPEAT_PATIENCE)
    }

    /// El celular pide el botón principal o el secundario, y a Windows hay que decirle cuál es el físico: en
    /// un PC para zurdos, el contrario. Con uno pulsado no se vuelve a mirar, para soltar ese mismo.
    fn button(&mut self, button: MouseButton, down: bool, at: Option<Point>) {
        let is_side =
            |held: &Held| matches!(held.control, Control::Button(MouseButton::Left | MouseButton::Right));
        if !self.held.iter().any(is_side) {
            self.swapped = self.platform.swapped();
        }
        let physical = match button {
            MouseButton::Left if self.swapped => MouseButton::Right,
            MouseButton::Right if self.swapped => MouseButton::Left,
            same => same,
        };
        self.set(Control::Button(physical), down, at);
    }

    /// Pulsa o suelta; pedir lo que ya está hecho no tiene efecto. Con posición,
    /// mueve y pulsa en la misma llamada para que nada se cuele en medio.
    /// Devuelve si algo cambió.
    fn set(&mut self, control: Control, down: bool, at: Option<Point>) -> bool {
        let index = self.held.iter().position(|held| held.control == control);
        if index.is_some() == down {
            return false;
        }
        let sent = match at {
            Some(pos) => self.emit(&[self.move_to(pos), control.input(down)]),
            None => self.emit(&[control.input(down)]),
        };
        match index {
            None if sent => self.held.push(Held { control, stuck: false, heard: Instant::now() }),
            Some(index) if sent => drop(self.held.remove(index)),
            Some(index) => self.held[index].stuck = true,
            None => {}
        }
        sent
    }

    fn release(&mut self, which: impl Fn(&Held) -> bool) {
        let chosen: Vec<_> = self.held.iter().rev().filter(|held| which(held)).copied().collect();
        for held in chosen {
            self.set(held.control, false, None);
        }
    }

    fn release_stuck(&mut self) {
        self.release(|held| held.stuck);
    }

    /// Antes de cada entrada. La primera vez suelta también los modificadores y
    /// botones que Windows dé por pulsados: los pudo dejar así un agente que cayó
    /// en plena sesión, y nadie más los soltaría.
    fn prepare(&mut self) {
        if !std::mem::replace(&mut self.started, true) {
            // Desde un escritorio que no está a la vista, Windows no ve nada pulsado.
            self.platform.follow_desktop();
            let shifts = [KeyCode::SHIFT, RIGHT_SHIFT];
            let keys = SHORTCUT_MODIFIERS.into_iter().chain(shifts).map(Control::Key);
            let leftovers = keys.chain(BUTTONS.map(Control::Button)).filter(|&it| self.platform.is_down(it));
            let heard = Instant::now();
            self.held.extend(leftovers.map(|control| Held { control, stuck: true, heard }));
        }
        self.release_stuck();
    }

    fn key(&mut self, code: KeyCode, down: bool, now: Instant) {
        if !exists(code) {
            return;
        }
        let changed = self.set(Control::Key(code), down, None);
        if down {
            if let Some(held) = self.held.iter_mut().find(|held| held.control == Control::Key(code)) {
                held.heard = now;
            }
        }
        if down && changed && repeats(code) {
            self.repeating = Some((code, now + self.platform.repeat_timing().0));
        } else if !down && self.repeating.is_some_and(|(repeating, _)| repeating == code) {
            self.repeating = None;
        }
    }

    fn is_held(&self, code: KeyCode) -> bool {
        self.held.iter().any(|held| held.control == Control::Key(code))
    }

    /// Las fracciones de muesca pasan tal cual: la unidad del protocolo es la de
    /// Windows, y así el desplazamiento sigue al dedo.
    fn wheel(&mut self, dx: i16, dy: i16) {
        let wheels = [(MOUSEEVENTF_WHEEL, dy), (MOUSEEVENTF_HWHEEL, dx)];
        let moved = wheels.into_iter().filter(|(_, delta)| *delta != 0);
        let inputs: Vec<_> = moved.map(|(flags, delta)| mouse_input(flags, 0, 0, delta.into())).collect();
        self.emit(&inputs);
    }

    fn touch(&mut self, id: u8, phase: TouchPhase, pos: Point) {
        match (phase, self.finger) {
            (TouchPhase::Down, None) => {
                self.finger = Some(id);
                self.button(MouseButton::Left, true, Some(pos));
            }
            (TouchPhase::Up | TouchPhase::Cancel, Some(finger)) if finger == id => {
                self.finger = None;
                self.button(MouseButton::Left, false, (phase == TouchPhase::Up).then_some(pos));
            }
            _ => {}
        }
    }

    /// Una letra suelta con Ctrl, Alt o Win pulsados es un atajo: escribirla
    /// reemplazaría lo seleccionado en vez de, por ejemplo, copiarlo.
    fn text(&mut self, text: &str) {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return self.type_text(text) };
        if !SHORTCUT_MODIFIERS.into_iter().any(|code| self.is_held(code)) {
            return self.type_text(text);
        }
        let Some((code, needs_shift)) = key_for(c) else { return };
        let mut inputs = tap(code).to_vec();
        if needs_shift && !self.is_held(KeyCode::SHIFT) && !self.is_held(RIGHT_SHIFT) {
            inputs.insert(0, key_input(KeyCode::SHIFT, true));
            inputs.push(key_input(KeyCode::SHIFT, false));
        }
        self.emit(&inputs);
    }

    fn move_to(&self, pos: Point) -> INPUT {
        // Se consulta cada vez: la resolución y los monitores cambian en marcha.
        let desktop = self.platform.virtual_desktop();
        let empty = self.surface.width == 0 || self.surface.height == 0;
        let surface = if empty { desktop } else { self.surface };
        let x = to_pixel(pos.x, surface.left, surface.width);
        let y = to_pixel(pos.y, surface.top, surface.height);
        let (x, y) = (normalize(x, desktop.left, desktop.width), normalize(y, desktop.top, desktop.height));
        mouse_input(MOVE_ABSOLUTE, x, y, 0)
    }

    /// Devuelve si Windows aceptó todo.
    fn emit(&mut self, inputs: &[INPUT]) -> bool {
        if inputs.is_empty() {
            return true;
        }
        let mut sent = self.platform.send(inputs).min(inputs.len());
        if sent < inputs.len() {
            self.platform.follow_desktop();
            sent += self.platform.send(&inputs[sent..]);
        }
        let failed = sent < inputs.len();
        if failed && !self.failing {
            log::warn!("Windows no aceptó la entrada del celular");
        }
        self.failing = failed;
        !failed
    }
}

impl Default for InputInjector {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for InputInjector {
    fn drop(&mut self) {
        self.release(|_| true);
    }
}

impl Control {
    fn input(self, down: bool) -> INPUT {
        let (press, release, data) = match self {
            Self::Key(code) => return key_input(code, down),
            Self::Button(MouseButton::Left) => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            Self::Button(MouseButton::Right) => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            Self::Button(MouseButton::Middle) => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            Self::Button(MouseButton::Back) => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
            Self::Button(MouseButton::Forward) => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
        };
        mouse_input(if down { press } else { release }, 0, 0, data.into())
    }
}

/// Los scancodes van de 1 a 0x7F, solos o con el prefijo 0xE0.
fn exists(code: KeyCode) -> bool {
    (1..0x80).contains(&code.scancode()) && (code.extended() || code.0 < 0x100)
}

fn repeats(code: KeyCode) -> bool {
    let shift = code == KeyCode::SHIFT || code == RIGHT_SHIFT;
    !shift && !SHORTCUT_MODIFIERS.contains(&code) && !TOGGLES.contains(&code)
}

/// Caracteres que en un teclado son teclas y no texto.
fn control_key(c: char) -> Option<KeyCode> {
    match c {
        '\r' | '\n' => Some(KeyCode::ENTER),
        '\t' => Some(KeyCode::TAB),
        '\u{8}' => Some(KeyCode::BACKSPACE),
        _ => None,
    }
}

/// Tecla que escribe `c` en la ventana activa, y si necesita Mayús.
fn key_for(c: char) -> Option<(KeyCode, bool)> {
    if let Some(code) = control_key(c) {
        return Some((code, false));
    }
    // El teclado del celular pone mayúscula inicial por su cuenta.
    let unit = u16::try_from(c.to_lowercase().next()?).ok()?;
    let (found, scan);
    unsafe {
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None));
        found = VkKeyScanExW(unit, layout);
        scan = MapVirtualKeyExW(found as u32 & 0xFF, MAPVK_VK_TO_VSC_EX, Some(layout));
    }
    let code = KeyCode(scan as u16);
    // El byte alto son los modificadores: 0 ninguno, 1 Mayús. Vale -1 si no hay tecla.
    let modifiers = found >> 8;
    ((0..=1).contains(&modifiers) && exists(code)).then_some((code, modifiers == 1))
}

/// Píxel de la superficie que corresponde a una posición de 0 a 65535.
fn to_pixel(pos: u16, start: i32, size: u32) -> i64 {
    i64::from(start) + (i64::from(pos) * (i64::from(size) - 1) + 32767) / 65535
}

/// Coordenada de `SendInput` para un píxel del escritorio. Windows calcula
/// `n * tamaño / 65536` sin redondear, así que se apunta al centro del píxel.
fn normalize(pixel: i64, start: i32, size: u32) -> i32 {
    let n = ((pixel - i64::from(start)) * 65536 + 32768) / i64::from(size.max(1));
    n.clamp(0, 65535) as i32
}

fn tap(code: KeyCode) -> [INPUT; 2] {
    [key_input(code, true), key_input(code, false)]
}

fn key_input(code: KeyCode, down: bool) -> INPUT {
    let extended = if code.extended() { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
    key_event(code.scancode(), KEYEVENTF_SCANCODE | extended, down)
}

fn key_event(scan: u16, mut flags: KEYBD_EVENT_FLAGS, down: bool) -> INPUT {
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    let ki = KEYBDINPUT { wScan: scan, dwFlags: flags, dwExtraInfo: INPUT_TAG, ..Default::default() };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    let mi = MOUSEINPUT {
        dx,
        dy,
        mouseData: data as u32,
        dwFlags: flags,
        dwExtraInfo: INPUT_TAG,
        ..Default::default()
    };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}

/// Lo que se necesita de Windows; las pruebas lo simulan.
trait Platform: Send {
    /// Cuántos eventos se aceptaron.
    fn send(&mut self, inputs: &[INPUT]) -> usize;
    fn follow_desktop(&mut self);
    fn virtual_desktop(&self) -> SurfaceRect;
    fn is_down(&self, control: Control) -> bool;
    /// La persona usa el ratón con la izquierda: los botones están cambiados.
    fn swapped(&self) -> bool;
    /// Espera antes de empezar a repetir una tecla, e intervalo entre repeticiones.
    fn repeat_timing(&self) -> (Duration, Duration);
}

struct Win32;

impl Platform for Win32 {
    fn send(&mut self, inputs: &[INPUT]) -> usize {
        unsafe { SendInput(inputs, size_of::<INPUT>() as i32) as usize }
    }

    fn follow_desktop(&mut self) {
        // Si no se puede, el reintento fallará y quedará anotado.
        let _ = desktop::follow_input_desktop();
    }

    fn virtual_desktop(&self) -> SurfaceRect {
        in_physical_pixels(|| unsafe {
            SurfaceRect {
                left: GetSystemMetrics(SM_XVIRTUALSCREEN),
                top: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(0) as u32,
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(0) as u32,
            }
        })
    }

    fn is_down(&self, control: Control) -> bool {
        unsafe { GetAsyncKeyState(virtual_key(control).0.into()) < 0 }
    }

    fn swapped(&self) -> bool {
        unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
    }

    fn repeat_timing(&self) -> (Duration, Duration) {
        // De 0 a 3: 250 ms a 1 s. De 0 a 31: 2,5 a 30 por segundo.
        let setting = |action, default: u32| {
            let mut value = default;
            let target = Some((&raw mut value).cast());
            let _ = unsafe { SystemParametersInfoW(action, 0, target, Default::default()) };
            value
        };
        let delay = 250 * (setting(SPI_GETKEYBOARDDELAY, 1).min(3) + 1);
        let rate = 2.5 + setting(SPI_GETKEYBOARDSPEED, 31).min(31) as f32 * 27.5 / 31.0;
        (Duration::from_millis(delay.into()), Duration::from_secs_f32(1.0 / rate))
    }
}

fn virtual_key(control: Control) -> VIRTUAL_KEY {
    match control {
        Control::Key(code) => {
            VIRTUAL_KEY(unsafe { MapVirtualKeyW(code.0.into(), MAPVK_VSC_TO_VK_EX) } as u16)
        }
        Control::Button(MouseButton::Left) => VK_LBUTTON,
        Control::Button(MouseButton::Right) => VK_RBUTTON,
        Control::Button(MouseButton::Middle) => VK_MBUTTON,
        Control::Button(MouseButton::Back) => VK_XBUTTON1,
        Control::Button(MouseButton::Forward) => VK_XBUTTON2,
    }
}

/// Sin esto, Windows daría medidas escaladas a un proceso que no declare su DPI.
fn in_physical_pixels<T>(measure: impl FnOnce() -> T) -> T {
    let previous = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let result = measure();
    unsafe { SetThreadDpiAwarenessContext(previous) };
    result
}

#[cfg(test)]
mod tests {
    use super::trap::{Seen, Trap};
    use super::*;
    use parking_lot::Mutex;
    use std::collections::VecDeque;
    use std::sync::Arc;

    const MONITOR: SurfaceRect = SurfaceRect { left: 0, top: 0, width: 1920, height: 1080 };

    fn at(x: u16, y: u16) -> Point {
        Point { x, y }
    }

    fn button(button: MouseButton, down: bool, pos: Point) -> InputEvent {
        InputEvent::Button { button, down, pos }
    }

    fn key(code: KeyCode, down: bool) -> InputEvent {
        InputEvent::Key { code, down }
    }

    fn text(text: &str) -> InputEvent {
        InputEvent::Text(text.into())
    }

    // --- Con Windows de verdad: los eventos llegan al gancho de la prueba y ahí mueren ---

    /// Ya empezado: si no, soltaría lo que el usuario tenga pulsado ahora mismo.
    fn real_injector() -> InputInjector {
        let mut injector = InputInjector::new();
        injector.started = true;
        injector
    }

    #[test]
    fn clic_en_la_posicion_exacta() {
        let Some(trap) = Trap::set() else { return };
        // El monitor principal siempre empieza en (0, 0).
        let monitor = in_physical_pixels(|| SurfaceRect {
            width: unsafe { GetSystemMetrics(SM_CXSCREEN) } as u32,
            height: unsafe { GetSystemMetrics(SM_CYSCREEN) } as u32,
            ..Default::default()
        });
        let (right, bottom) = (monitor.width as i32 - 1, monitor.height as i32 - 1);
        let mut injector = real_injector();
        injector.set_surface(monitor);

        for (pos, x, y) in [
            (at(0, 0), 0, 0),
            (at(65535, 0), right, 0),
            (at(0, 65535), 0, bottom),
            (at(65535, 65535), right, bottom),
            (at(32768, 32768), monitor.width as i32 / 2, monitor.height as i32 / 2),
        ] {
            injector.apply(&button(MouseButton::Left, true, pos));
            injector.apply(&button(MouseButton::Left, false, pos));
            let expected = [
                Seen::Move(x, y),
                Seen::Button(MouseButton::Left, true),
                Seen::Move(x, y),
                Seen::Button(MouseButton::Left, false),
            ];
            assert_eq!(trap.seen(), expected, "{pos:?}");
        }
    }

    /// Las pruebas simuladas suponen cómo redondea Windows: aquí se comprueba.
    #[test]
    fn windows_redondea_como_en_la_simulacion() {
        let Some(trap) = Trap::set() else { return };
        let desktop = Win32.virtual_desktop();
        let edges = (0..desktop.width as i32).step_by(97).map(|px| px * 65536 / desktop.width as i32);
        for n in edges.flat_map(|n| [n, n + 1, n + 20]).filter(|n| *n < 65536) {
            Win32.send(&[mouse_input(MOVE_ABSOLUTE, n, n, 0)]);
            let x = windows_pixel(n, desktop.left, desktop.width);
            let y = windows_pixel(n, desktop.top, desktop.height);
            assert_eq!(trap.seen(), [Seen::Move(x, y)], "n = {n}");
        }
    }

    #[test]
    fn despertar_la_pantalla_no_mueve_el_raton() {
        let Some(trap) = Trap::set() else { return };
        // Quien usa el equipo puede moverlo justo entonces: basta con acertar una vez.
        let stays = (0..20).any(|_| {
            let mut before = POINT::default();
            in_physical_pixels(|| unsafe { GetCursorPos(&mut before) }).unwrap();
            real_injector().stir();
            trap.seen() == [Seen::Move(before.x, before.y)]
        });
        assert!(stays, "Windows no lo vio, o el cursor cambió de sitio");
    }

    #[test]
    fn la_posicion_se_cuenta_desde_la_zona_que_se_ve() {
        if desktop::is_secure() {
            return eprintln!("omitida: el equipo está bloqueado");
        }
        let mut injector = real_injector();
        assert_eq!(injector.position(), None, "sin zona no se sabe desde dónde contar");
        // Quien usa el equipo puede moverlo justo entonces: basta con acertar una vez.
        let right = (0..20).any(|_| {
            let mut at = POINT::default();
            in_physical_pixels(|| unsafe { GetCursorPos(&mut at) }).unwrap();
            // De 4 píxeles de lado, con el cursor en la segunda columna y la tercera fila.
            injector.set_surface(SurfaceRect { left: at.x - 1, top: at.y - 2, width: 4, height: 4 });
            injector.position() == Some(Point { x: 65535 / 3, y: 65535 / 3 * 2 })
        });
        assert!(right, "no es donde Windows dice que está");
    }

    #[test]
    fn scancodes_extendidos() {
        let Some(trap) = Trap::set() else { return };
        let mut injector = real_injector();
        // Sin el prefijo, las flechas serían las del teclado numérico.
        for (code, vk) in [
            (KeyCode::UP, VK_UP),
            (KeyCode::LEFT, VK_LEFT),
            (KeyCode::END, VK_END),
            (KeyCode::PAGE_DOWN, VK_NEXT),
            (KeyCode::SHIFT, VK_LSHIFT),
        ] {
            injector.apply(&key(code, true));
            injector.apply(&key(code, false));
            let (seen, keys) = trap.seen_with_keys();
            assert_eq!(seen, [Seen::Key(code, true), Seen::Key(code, false)]);
            assert_eq!(keys, [vk, vk]);
        }
    }

    #[test]
    fn texto_con_tildes_y_emojis() {
        let Some(trap) = Trap::set() else { return };
        let original = "Ñandú: «¿qué?» “así” 5 € 🙂 👨‍👩‍👧";
        real_injector().apply(&text(original));

        let mut units = Vec::new();
        for pair in trap.seen().chunks(2) {
            let [Seen::Unicode(down, true), Seen::Unicode(up, false)] = pair else {
                panic!("cada unidad UTF-16 se pulsa y se suelta: {pair:?}");
            };
            assert_eq!(down, up);
            units.push(*down);
        }
        assert_eq!(String::from_utf16(&units).unwrap(), original);
    }

    #[test]
    fn rueda_fraccionada() {
        let Some(trap) = Trap::set() else { return };
        let mut injector = real_injector();
        for (dx, dy) in [(0, 7), (0, 0), (0, -33), (15, 0), (-120, 240)] {
            injector.apply(&InputEvent::Wheel { dx, dy });
        }
        // Las fracciones de muesca llegan tal cual: su suma no pierde nada.
        let expected =
            [Seen::Wheel(7), Seen::Wheel(-33), Seen::HWheel(15), Seen::Wheel(240), Seen::HWheel(-120)];
        assert_eq!(trap.seen(), expected);
    }

    #[test]
    fn soltar_todo_tras_corte() {
        let Some(trap) = Trap::set() else { return };
        let mut injector = real_injector();
        injector.apply(&key(KeyCode::SHIFT, true));
        injector.apply(&key(KeyCode::RIGHT, true));
        injector.apply(&button(MouseButton::Middle, true, at(30_000, 30_000)));
        trap.seen();

        injector.release_all();
        let expected = [
            Seen::Button(MouseButton::Middle, false),
            Seen::Key(KeyCode::RIGHT, false),
            Seen::Key(KeyCode::SHIFT, false),
        ];
        assert_eq!(trap.seen(), expected, "en orden inverso y sin mover el ratón");
        injector.release_all();
        assert_eq!(trap.seen(), [], "ya no queda nada que soltar");
    }

    #[test]
    fn doble_pulsacion_no_se_duplica() {
        let Some(trap) = Trap::set() else { return };
        let mut injector = real_injector();
        for down in [true, true, false, false] {
            injector.apply(&key(KeyCode::SHIFT, down));
        }
        assert_eq!(trap.seen(), [Seen::Key(KeyCode::SHIFT, true), Seen::Key(KeyCode::SHIFT, false)]);

        injector.apply(&button(MouseButton::Forward, false, at(0, 0)));
        assert_eq!(trap.seen(), [], "soltar algo no pulsado no hace nada");
    }

    /// Como cuando aparece o se cierra un aviso de administrador: el hilo se
    /// quedó en un escritorio que ya no está a la vista.
    #[test]
    fn la_entrada_sigue_al_escritorio_a_la_vista() {
        let Some(trap) = Trap::set() else { return };
        desktop::tests::in_hidden_desktop("entrada", |_| {
            let tap = tap(KeyCode::SHIFT);
            assert_eq!(Win32.send(&tap), 0, "Windows debe avisar de que no la aceptó");
            let mut injector = real_injector();
            injector.apply(&key(KeyCode::SHIFT, true));
            injector.apply(&key(KeyCode::SHIFT, false));
        });
        assert_eq!(trap.seen(), [Seen::Key(KeyCode::SHIFT, true), Seen::Key(KeyCode::SHIFT, false)]);
    }

    #[test]
    fn la_repeticion_usa_los_ajustes_de_windows() {
        let (delay, interval) = Win32.repeat_timing();
        assert!((250..=1000).contains(&delay.as_millis()), "{delay:?}");
        assert!((33..=400).contains(&interval.as_millis()), "{interval:?}");
    }

    // --- Con Windows simulado ---

    /// Acepta todo salvo lo que indique `limits`, una cuota por llamada.
    #[derive(Clone)]
    struct Simulated(Arc<Mutex<State>>);

    #[derive(Default)]
    struct State {
        desktop: SurfaceRect,
        down: Vec<Control>,
        seen: Vec<Seen>,
        limits: VecDeque<usize>,
        follows: usize,
        swapped: bool,
    }

    impl Platform for Simulated {
        fn send(&mut self, inputs: &[INPUT]) -> usize {
            let mut state = self.0.lock();
            let accepted = state.limits.pop_front().unwrap_or(usize::MAX).min(inputs.len());
            let desktop = state.desktop;
            state.seen.extend(inputs[..accepted].iter().map(|input| interpret(input, desktop)));
            accepted
        }
        fn follow_desktop(&mut self) {
            self.0.lock().follows += 1;
        }
        fn virtual_desktop(&self) -> SurfaceRect {
            self.0.lock().desktop
        }
        /// Como Windows: desde un escritorio que no está a la vista, nada.
        fn is_down(&self, control: Control) -> bool {
            let state = self.0.lock();
            state.follows > 0 && state.down.contains(&control)
        }
        fn swapped(&self) -> bool {
            self.0.lock().swapped
        }
        fn repeat_timing(&self) -> (Duration, Duration) {
            (Duration::from_millis(500), Duration::from_millis(33))
        }
    }

    impl Simulated {
        fn injector(desktop: SurfaceRect) -> (InputInjector, Self) {
            let simulated = Self(Arc::new(Mutex::new(State { desktop, ..Default::default() })));
            let mut injector = InputInjector::with(simulated.clone());
            injector.started = true;
            (injector, simulated)
        }
        fn seen(&self) -> Vec<Seen> {
            std::mem::take(&mut self.0.lock().seen)
        }
        fn limit(&self, accepted: &[usize]) {
            self.0.lock().limits = accepted.iter().copied().collect();
        }
    }

    /// Lo que Windows entendería de cada evento.
    fn interpret(input: &INPUT, desktop: SurfaceRect) -> Seen {
        if input.r#type == INPUT_KEYBOARD {
            let key = unsafe { input.Anonymous.ki };
            assert_eq!(key.dwExtraInfo, INPUT_TAG);
            let down = !key.dwFlags.contains(KEYEVENTF_KEYUP);
            if key.dwFlags.contains(KEYEVENTF_UNICODE) {
                return Seen::Unicode(key.wScan, down);
            }
            assert!(key.dwFlags.contains(KEYEVENTF_SCANCODE) && (1..0x80).contains(&key.wScan));
            let prefix = if key.dwFlags.contains(KEYEVENTF_EXTENDEDKEY) { 0xE000 } else { 0 };
            return Seen::Key(KeyCode(prefix | key.wScan), down);
        }
        let mouse = unsafe { input.Anonymous.mi };
        assert_eq!((input.r#type, mouse.dwExtraInfo), (INPUT_MOUSE, INPUT_TAG));
        match mouse.dwFlags {
            MOVE_ABSOLUTE => {
                assert!((0..65536).contains(&mouse.dx) && (0..65536).contains(&mouse.dy));
                let x = windows_pixel(mouse.dx, desktop.left, desktop.width);
                Seen::Move(x, windows_pixel(mouse.dy, desktop.top, desktop.height))
            }
            MOUSEEVENTF_LEFTDOWN => Seen::Button(MouseButton::Left, true),
            MOUSEEVENTF_LEFTUP => Seen::Button(MouseButton::Left, false),
            MOUSEEVENTF_RIGHTDOWN => Seen::Button(MouseButton::Right, true),
            MOUSEEVENTF_RIGHTUP => Seen::Button(MouseButton::Right, false),
            MOUSEEVENTF_MIDDLEDOWN => Seen::Button(MouseButton::Middle, true),
            MOUSEEVENTF_MIDDLEUP => Seen::Button(MouseButton::Middle, false),
            MOUSEEVENTF_XDOWN if mouse.mouseData == 1 => Seen::Button(MouseButton::Back, true),
            MOUSEEVENTF_XUP if mouse.mouseData == 1 => Seen::Button(MouseButton::Back, false),
            MOUSEEVENTF_XDOWN if mouse.mouseData == 2 => Seen::Button(MouseButton::Forward, true),
            MOUSEEVENTF_XUP if mouse.mouseData == 2 => Seen::Button(MouseButton::Forward, false),
            MOUSEEVENTF_WHEEL => Seen::Wheel(mouse.mouseData as i32),
            MOUSEEVENTF_HWHEEL => Seen::HWheel(mouse.mouseData as i32),
            other => panic!("evento de ratón desconocido: {other:?}"),
        }
    }

    /// Píxel al que lleva Windows una coordenada normalizada (medido, no documentado).
    fn windows_pixel(n: i32, origin: i32, size: u32) -> i32 {
        origin + (n as i64 * size as i64 / 65536) as i32
    }

    #[test]
    fn clic_con_un_monitor_a_la_izquierda() {
        let left = SurfaceRect { left: -2560, top: -200, width: 2560, height: 1440 };
        let desktop = SurfaceRect { width: 2560 + 1920, ..left };
        let (mut injector, windows) = Simulated::injector(desktop);
        for monitor in [left, MONITOR] {
            injector.set_surface(monitor);
            let (width, height) = (monitor.width as i32, monitor.height as i32);
            for (pos, x, y) in [
                (at(0, 0), 0, 0),
                (at(65535, 0), width - 1, 0),
                (at(0, 65535), 0, height - 1),
                (at(65535, 65535), width - 1, height - 1),
                (at(32768, 32768), width / 2, height / 2),
            ] {
                injector.apply(&button(MouseButton::Right, true, pos));
                injector.apply(&button(MouseButton::Right, false, pos));
                let target = Seen::Move(monitor.left + x, monitor.top + y);
                let expected = [
                    target.clone(),
                    Seen::Button(MouseButton::Right, true),
                    target,
                    Seen::Button(MouseButton::Right, false),
                ];
                assert_eq!(windows.seen(), expected, "{pos:?} en {monitor:?}");
            }
        }
    }

    #[test]
    fn en_un_pc_para_zurdos_tocar_sigue_siendo_pulsar() {
        use MouseButton::{Left, Middle, Right};
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let buttons = |windows: &Simulated| -> Vec<Seen> {
            windows.seen().into_iter().filter(|seen| matches!(seen, Seen::Button(..))).collect()
        };
        let pressed = |button| [Seen::Button(button, true), Seen::Button(button, false)];

        windows.0.lock().swapped = true;
        injector.apply(&InputEvent::Touch { id: 0, phase: TouchPhase::Down, pos: at(9, 9) });
        // Ese mismo toque los puso como a un diestro, en Configuración: hay que soltar el que se pulsó.
        windows.0.lock().swapped = false;
        injector.apply(&InputEvent::Touch { id: 0, phase: TouchPhase::Up, pos: at(9, 9) });
        assert_eq!(buttons(&windows), pressed(Right));

        for (swapped, asked, physical) in
            [(false, Left, Left), (true, Left, Right), (true, Right, Left), (true, Middle, Middle)]
        {
            windows.0.lock().swapped = swapped;
            injector.apply(&button(asked, true, at(9, 9)));
            injector.apply(&button(asked, false, at(9, 9)));
            assert_eq!(buttons(&windows), pressed(physical));
        }
        assert!(injector.held.is_empty());
    }

    #[test]
    fn cada_pixel_es_alcanzable() {
        for width in [1, 2, 3, 800, 1080, 1366, 1920, 2560, 3440, 3840, 7680, 16384] {
            for (desktop_width, left) in [(width, 0), (width + 1920, -(width as i32)), (width * 2, 7)] {
                let surface = SurfaceRect { left, top: 0, width, height: 1 };
                let desktop = SurfaceRect { left, top: 0, width: desktop_width, height: 1 };
                let (mut injector, windows) = Simulated::injector(desktop);
                injector.set_surface(surface);
                for column in 0..width {
                    let last = (width - 1).max(1);
                    injector.pointer(at(((column * 65535 + last / 2) / last) as u16, 0));
                    assert_eq!(windows.seen(), [Seen::Move(left + column as i32, 0)], "{desktop:?}");
                }
            }
        }
    }

    #[test]
    fn sin_superficie_usa_todo_el_escritorio() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.pointer(at(65535, 65535));
        assert_eq!(windows.seen(), [Seen::Move(1919, 1079)]);
    }

    #[test]
    fn si_windows_lo_rechaza_sigue_el_escritorio_y_reintenta_una_vez() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        windows.limit(&[0]);
        injector.apply(&key(KeyCode::ENTER, true));
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::ENTER, true)]);
        assert_eq!(windows.0.lock().follows, 1);

        windows.limit(&[0, 0]);
        injector.apply(&key(KeyCode::TAB, true));
        assert_eq!(windows.0.lock().follows, 2, "no insiste sin fin");
        injector.apply(&key(KeyCode::TAB, false));
        assert_eq!(windows.seen(), [], "lo que no se pulsó no se suelta");
    }

    #[test]
    fn un_envio_a_medias_no_repite_lo_ya_aceptado() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        windows.limit(&[1]);
        injector.apply(&button(MouseButton::Left, true, at(0, 0)));
        assert_eq!(windows.seen(), [Seen::Move(0, 0), Seen::Button(MouseButton::Left, true)]);
    }

    #[test]
    fn lo_que_no_se_pudo_soltar_se_suelta_despues() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.apply(&key(KeyCode::CTRL, true));
        windows.seen();

        windows.limit(&[0, 0]);
        injector.release_all();
        assert_eq!(windows.seen(), []);
        injector.pointer(at(0, 0));
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::CTRL, false), Seen::Move(0, 0)]);
    }

    #[test]
    fn lo_pendiente_de_soltar_se_reintenta_sin_mas_eventos() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.apply(&key(KeyCode::CTRL, true));
        windows.limit(&[0, 0]);
        injector.apply(&key(KeyCode::CTRL, false));
        windows.seen();

        windows.limit(&[0, 0]);
        let now = Instant::now();
        assert!(injector.tick(now).is_some_and(|next| next > now), "debe pedir otra oportunidad");
        assert_eq!(injector.tick(now), None);
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::CTRL, false)]);
    }

    #[test]
    fn al_empezar_suelta_lo_que_dejo_pulsado_un_agente_caido() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.started = false;
        windows.0.lock().down = vec![Control::Button(MouseButton::Left), Control::Key(KeyCode::CTRL)];
        assert_eq!(injector.tick(Instant::now()), None);
        assert_eq!(windows.seen(), [], "sin nadie al mando no toca nada");

        injector.pointer(at(0, 0));
        let left = Seen::Button(MouseButton::Left, false);
        assert_eq!(windows.seen(), [left, Seen::Key(KeyCode::CTRL, false), Seen::Move(0, 0)]);
        injector.pointer(at(0, 0));
        assert_eq!(windows.seen(), [Seen::Move(0, 0)], "solo mira al empezar");
    }

    #[test]
    fn reconoce_los_modificadores_por_su_tecla_virtual() {
        for (code, key) in [
            (KeyCode::CTRL, VK_LCONTROL),
            (RIGHT_CTRL, VK_RCONTROL),
            (KeyCode::SHIFT, VK_LSHIFT),
            (RIGHT_SHIFT, VK_RSHIFT),
            (KeyCode::ALT, VK_LMENU),
            (KeyCode::ALT_GR, VK_RMENU),
            (KeyCode::WIN, VK_LWIN),
            (RIGHT_WIN, VK_RWIN),
        ] {
            assert_eq!(virtual_key(Control::Key(code)), key, "{code:?}");
        }
    }

    #[test]
    fn al_destruirse_suelta_todo() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.apply(&key(KeyCode::ALT, true));
        windows.seen();
        drop(injector);
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::ALT, false)]);
    }

    #[test]
    fn el_primer_dedo_es_el_boton_izquierdo() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let touch = |id, phase, pos| InputEvent::Touch { id, phase, pos };
        injector.apply(&touch(4, TouchPhase::Down, at(0, 0)));
        injector.apply(&touch(5, TouchPhase::Down, at(65535, 0)));
        injector.apply(&touch(5, TouchPhase::Up, at(65535, 0)));
        assert_eq!(windows.seen(), [Seen::Move(0, 0), Seen::Button(MouseButton::Left, true)]);
        injector.apply(&touch(4, TouchPhase::Up, at(65535, 65535)));
        assert_eq!(windows.seen(), [Seen::Move(1919, 1079), Seen::Button(MouseButton::Left, false)]);

        injector.apply(&touch(5, TouchPhase::Down, at(0, 0)));
        windows.seen();
        injector.apply(&touch(5, TouchPhase::Cancel, at(65535, 65535)));
        assert_eq!(windows.seen(), [Seen::Button(MouseButton::Left, false)], "cancelar no arrastra");
    }

    #[test]
    fn los_saltos_de_linea_y_tabulaciones_son_teclas() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.type_text("a\r\nb\n\tc\u{8}\u{1b}\0");
        let tap = |code| [Seen::Key(code, true), Seen::Key(code, false)];
        let letter = |c: char| [Seen::Unicode(c as u16, true), Seen::Unicode(c as u16, false)];
        let expected = [
            letter('a'),
            tap(KeyCode::ENTER),
            letter('b'),
            tap(KeyCode::ENTER),
            tap(KeyCode::TAB),
            letter('c'),
            tap(KeyCode::BACKSPACE),
        ];
        assert_eq!(windows.seen(), expected.concat());
    }

    #[test]
    fn un_texto_largo_llega_entero() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let original = "añb🙂".repeat(5_000);
        injector.type_text(&original);
        let units = windows.seen().into_iter().filter_map(|seen| match seen {
            Seen::Unicode(unit, true) => Some(unit),
            _ => None,
        });
        assert_eq!(String::from_utf16(&units.collect::<Vec<_>>()).unwrap(), original);
    }

    /// Con Ctrl fijado, el teclado del celular manda «C» como texto; escribirla
    /// reemplazaría la selección en vez de copiarla.
    #[test]
    fn una_letra_con_ctrl_es_un_atajo() {
        const C: KeyCode = KeyCode(0x2E);
        let (mut injector, windows) = Simulated::injector(MONITOR);
        injector.apply(&key(KeyCode::CTRL, true));
        windows.seen();
        for letter in ["c", "C"] {
            injector.apply(&text(letter));
            assert_eq!(windows.seen(), [Seen::Key(C, true), Seen::Key(C, false)], "{letter}");
        }
        injector.apply(&text("🙂"));
        assert_eq!(windows.seen(), [], "no hay tecla para eso");
        injector.apply(&text("cc"));
        assert_eq!(windows.seen().len(), 4, "una palabra es texto, no una ráfaga de atajos");

        injector.apply(&key(KeyCode::CTRL, false));
        windows.seen();
        injector.apply(&key(KeyCode::SHIFT, true));
        windows.seen();
        injector.apply(&text("C"));
        assert_eq!(windows.seen(), [Seen::Unicode(67, true), Seen::Unicode(67, false)]);
    }

    /// Quien controla avisa cada 150 ms de que la tecla sigue pulsada.
    fn hold(injector: &mut InputInjector, code: KeyCode, times: std::ops::Range<u64>, start: Instant) {
        for ms in times.step_by(150) {
            injector.apply_at(&key(code, true), start + Duration::from_millis(ms));
        }
    }

    #[test]
    fn mantener_una_tecla_la_repite() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(injector.tick(start), None);

        hold(&mut injector, KeyCode::BACKSPACE, 0..451, start);
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::BACKSPACE, true)], "los avisos no son pulsaciones");
        assert_eq!(injector.tick(at(450)), Some(at(500)), "espera antes de empezar a repetir");
        assert_eq!(injector.tick(at(500)), Some(at(533)));

        hold(&mut injector, KeyCode::BACKSPACE, 600..601, start);
        assert_eq!(injector.tick(at(900)), Some(at(933)));
        let expected = [Seen::Key(KeyCode::BACKSPACE, true), Seen::Key(KeyCode::BACKSPACE, true)];
        assert_eq!(windows.seen(), expected, "un retraso no provoca una ráfaga");

        injector.apply_at(&key(KeyCode::BACKSPACE, false), at(910));
        assert_eq!(injector.tick(at(950)), None);
        windows.seen();
        injector.apply_at(&key(KeyCode::CTRL, true), at(950));
        injector.tick(at(1300));
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::CTRL, true)], "los modificadores no se repiten");
    }

    /// Se corta la red con Borrar pulsado: no debe borrar de más ni quedarse pegada.
    #[test]
    fn sin_noticias_deja_de_repetir_y_luego_suelta() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        hold(&mut injector, KeyCode::BACKSPACE, 0..601, start);
        windows.seen();

        assert_eq!(injector.tick(at(990)), Some(at(2100)), "la siguiente ya caería sin noticias");
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::BACKSPACE, true)], "las últimas son de hace 390 ms");
        assert_eq!(injector.tick(at(1023)), Some(at(2100)));
        assert_eq!(windows.seen(), []);
        assert_eq!(injector.tick(at(2099)), Some(at(2100)));
        assert_eq!(windows.seen(), []);
        assert_eq!(injector.tick(at(2100)), None);
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::BACKSPACE, false)]);
        injector.apply_at(&key(KeyCode::BACKSPACE, false), at(2200));
        assert_eq!(windows.seen(), [], "ya estaba suelta");
    }

    #[test]
    fn si_vuelven_las_noticias_sigue_repitiendo() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        hold(&mut injector, KeyCode::DOWN, 0..451, start);
        assert_eq!(injector.tick(at(900)), Some(at(1950)));
        windows.seen();
        injector.apply_at(&key(KeyCode::DOWN, true), at(1000));
        assert_eq!(injector.tick(at(1000)), Some(at(1033)), "continúa sin volver a esperar");
        assert_eq!(windows.seen(), [Seen::Key(KeyCode::DOWN, true)]);
    }

    /// Cada tecla lleva su cuenta, también Ctrl y las demás que no se repiten.
    #[test]
    fn sin_noticias_solo_se_suelta_la_tecla_olvidada() {
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        injector.apply_at(&key(KeyCode::CTRL, true), start);
        injector.apply_at(&button(MouseButton::Left, true, Point::default()), start);
        hold(&mut injector, KeyCode::RIGHT, 0..1501, start);
        windows.seen();
        injector.tick(at(1501));
        let seen = windows.seen();
        assert!(seen.contains(&Seen::Key(KeyCode::CTRL, false)), "{seen:?}");
        assert!(!seen.contains(&Seen::Key(KeyCode::RIGHT, false)), "{seen:?}");
        assert!(!seen.contains(&Seen::Button(MouseButton::Left, false)), "un arrastre no manda avisos");
    }

    #[test]
    fn la_repeticion_termina_al_soltar_todo() {
        let (mut injector, _windows) = Simulated::injector(MONITOR);
        injector.apply(&key(KeyCode::DOWN, true));
        injector.release_all();
        assert_eq!(injector.tick(Instant::now()), None);
    }

    #[test]
    fn lo_que_llega_de_la_red_nunca_provoca_panico() {
        // Generador congruencial: la prueba es siempre la misma.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut random = move || {
            seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
            (seed >> 33) as u32
        };
        let phases = [TouchPhase::Down, TouchPhase::Up, TouchPhase::Cancel];
        let (mut injector, windows) = Simulated::injector(MONITOR);
        let mut held = std::collections::HashSet::new();
        for round in 0..20_000 {
            let pos = at(random() as u16, random() as u16);
            let down = random() % 2 == 0;
            let event = match random() % 7 {
                0 => button(BUTTONS[random() as usize % 5], down, pos),
                1 => InputEvent::Wheel { dx: random() as i16, dy: random() as i16 },
                2 => key(KeyCode(random() as u16), down),
                3 => key(KeyCode([0, 0xE000, 0xE100][random() as usize % 3] | (random() % 256) as u16), down),
                4 => text(
                    &(0..random() % 4)
                        .filter_map(|_| char::from_u32(random() % 0x11_0000))
                        .collect::<String>(),
                ),
                5 => InputEvent::Touch { id: random() as u8 % 3, phase: phases[random() as usize % 3], pos },
                _ => {
                    let side = |value: u32| [0, 1, 1920, u32::MAX][value as usize % 4];
                    injector.set_surface(SurfaceRect {
                        left: random() as i32,
                        top: random() as i32 - 0x4000_0000,
                        width: side(random()),
                        height: side(random()),
                    });
                    InputEvent::ReleaseAll
                }
            };
            injector.apply(&event);
            if round % 50 == 0 {
                injector.release_all();
            }
            for seen in windows.seen() {
                match seen {
                    Seen::Button(..) | Seen::Key(..) | Seen::Unicode(..) => {
                        let (what, down) = seen.split();
                        let changed = if down { held.insert(what) } else { held.remove(&what) };
                        assert!(changed, "pulsado o soltado dos veces: {event:?}");
                    }
                    _ => {}
                }
            }
        }
        injector.release_all();
        for seen in windows.seen() {
            held.remove(&seen.split().0);
        }
        assert!(held.is_empty(), "siguen pulsados: {held:?}");
    }
}

/// Ganchos de bajo nivel que anotan los eventos marcados y se los tragan, de
/// modo que no llegan a ninguna aplicación.
#[cfg(test)]
mod trap {
    use super::desktop::tests::Turn;
    use super::*;
    use crate::service::launch::Stranger;
    use std::cell::RefCell;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::thread::JoinHandle;
    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::System::Threading::*;

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    pub enum Seen {
        Move(i32, i32),
        Button(MouseButton, bool),
        Wheel(i32),
        HWheel(i32),
        Key(KeyCode, bool),
        Unicode(u16, bool),
    }

    impl Seen {
        /// Separa qué se pulsó de si bajó o subió.
        pub fn split(self) -> (Seen, bool) {
            match self {
                Seen::Button(button, down) => (Seen::Button(button, true), down),
                Seen::Key(code, down) => (Seen::Key(code, true), down),
                Seen::Unicode(unit, down) => (Seen::Unicode(unit, true), down),
                other => (other, true),
            }
        }
    }

    thread_local! {
        static NOTES: RefCell<Option<Sender<(Seen, VIRTUAL_KEY)>>> = const { RefCell::new(None) };
    }

    pub struct Trap {
        notes: Receiver<(Seen, VIRTUAL_KEY)>,
        hooks: Option<JoinHandle<()>>,
        thread_id: u32,
        // Lo último en soltarse: hasta entonces ninguna otra prueba pone ganchos.
        _turn: Turn,
    }

    /// Windows no deja que un programa corriente le escriba a uno con más permisos.
    fn admin_in_front() -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        let owner = Stranger::open(pid).and_then(|process| process.user_sid());
        pid != 0 && owner.is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
    }

    impl Trap {
        /// `None` si tal como está el equipo ahora no se puede probar.
        pub fn set() -> Option<Self> {
            if desktop::is_secure() {
                eprintln!("omitida: el equipo está bloqueado");
                return None;
            }
            if admin_in_front() {
                eprintln!("omitida: hay una aplicación de administrador delante");
                return None;
            }
            let turn = Turn::wait(w!("Local\\mirror-pruebas-de-entrada"));
            let (notes_in, notes) = channel();
            let (ready, is_ready) = channel();
            let hooks = std::thread::spawn(move || run_hooks(notes_in, ready));
            let thread_id = is_ready.recv().expect("no se pudieron poner los ganchos");
            let trap = Self { notes, hooks: Some(hooks), thread_id, _turn: turn };
            trap.check();
            Some(trap)
        }

        /// Antes de nada, dos eventos que serían inofensivos si se escaparan:
        /// una tecla sin asignar y mover el cursor adonde ya está.
        fn check(&self) {
            const UNASSIGNED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
            let mut input = INPUT { r#type: INPUT_KEYBOARD, ..Default::default() };
            input.Anonymous.ki = KEYBDINPUT {
                wVk: UNASSIGNED,
                dwFlags: KEYEVENTF_KEYUP,
                dwExtraInfo: INPUT_TAG,
                ..Default::default()
            };
            Win32.send(&[input]);
            let (_, keys) = self.seen_with_keys();
            assert_eq!(keys, [UNASSIGNED], "sin respuesta: ¿hay una aplicación de administrador delante?");

            let mut cursor = POINT::default();
            in_physical_pixels(|| unsafe { GetCursorPos(&mut cursor) }).unwrap();
            let desktop = Win32.virtual_desktop();
            let x = normalize(cursor.x.into(), desktop.left, desktop.width);
            let y = normalize(cursor.y.into(), desktop.top, desktop.height);
            Win32.send(&[mouse_input(MOVE_ABSOLUTE, x, y, 0)]);
            assert_eq!(self.seen(), [Seen::Move(cursor.x, cursor.y)], "sin respuesta del ratón");
        }

        /// Todo lo visto desde la última vez. `SendInput` espera a los ganchos,
        /// así que al volver ya está anotado.
        pub fn seen(&self) -> Vec<Seen> {
            self.seen_with_keys().0
        }

        pub fn seen_with_keys(&self) -> (Vec<Seen>, Vec<VIRTUAL_KEY>) {
            self.notes.try_iter().unzip()
        }
    }

    impl Drop for Trap {
        fn drop(&mut self) {
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if let Some(hooks) = self.hooks.take() {
                let _ = hooks.join();
            }
        }
    }

    fn run_hooks(notes: Sender<(Seen, VIRTUAL_KEY)>, ready: Sender<u32>) {
        NOTES.set(Some(notes));
        unsafe {
            // Si el gancho tardara en contestar, Windows dejaría pasar el evento.
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL).unwrap();
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0).unwrap();
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0).unwrap();
            ready.send(GetCurrentThreadId()).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {}
            UnhookWindowsHookEx(keyboard).unwrap();
            UnhookWindowsHookEx(mouse).unwrap();
        }
    }

    fn note(seen: Seen, key: VIRTUAL_KEY) {
        NOTES.with_borrow(|notes| notes.as_ref().map(|notes| notes.send((seen, key))));
    }

    unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if code != HC_ACTION as i32 || info.dwExtraInfo != INPUT_TAG {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let data = (info.mouseData >> 16) as i16;
        let side = if data == 1 { MouseButton::Back } else { MouseButton::Forward };
        let seen = match wparam.0 as u32 {
            WM_MOUSEMOVE => Seen::Move(info.pt.x, info.pt.y),
            WM_LBUTTONDOWN => Seen::Button(MouseButton::Left, true),
            WM_LBUTTONUP => Seen::Button(MouseButton::Left, false),
            WM_RBUTTONDOWN => Seen::Button(MouseButton::Right, true),
            WM_RBUTTONUP => Seen::Button(MouseButton::Right, false),
            WM_MBUTTONDOWN => Seen::Button(MouseButton::Middle, true),
            WM_MBUTTONUP => Seen::Button(MouseButton::Middle, false),
            WM_XBUTTONDOWN => Seen::Button(side, true),
            WM_XBUTTONUP => Seen::Button(side, false),
            WM_MOUSEHWHEEL => Seen::HWheel(data.into()),
            _ => Seen::Wheel(data.into()),
        };
        note(seen, VIRTUAL_KEY(0));
        LRESULT(1)
    }

    unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if code != HC_ACTION as i32 || info.dwExtraInfo != INPUT_TAG {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let down = !info.flags.contains(LLKHF_UP);
        let key = VIRTUAL_KEY(info.vkCode as u16);
        let scan = info.scanCode as u16;
        let seen = if key == VK_PACKET {
            Seen::Unicode(scan, down)
        } else {
            let prefix = if info.flags.contains(LLKHF_EXTENDED) { 0xE000 } else { 0 };
            Seen::Key(KeyCode(prefix | scan), down)
        };
        note(seen, key);
        LRESULT(1)
    }
}
