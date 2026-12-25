//! El hilo que maneja el teclado y el ratón, y el eco con el que el celular sabe
//! hasta dónde se cumplieron sus movimientos.

use super::input::InputInjector;
use super::SurfaceRect;
use crate::win::raise_priority;
use crossbeam_channel::{unbounded, RecvTimeoutError, Sender};
use mirror_core::clock::mono_us;
use mirror_proto::session::{CursorPos, InputEvent, Point, PointerState};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST;

/// Un texto largo se escribe por partes: entre una y otra se comprueba si hay que
/// dejarlo. Cada una ocupa al teclado unos 20 ms.
const TEXT_PART: usize = 500;

/// Tras mover el cursor, la captura avisa en el siguiente refresco. Si no lo hace es que
/// ya estaba ahí, que algo lo retiene o que el hilo de video espera a la tarjeta gráfica,
/// y el celular también tiene que saberlo.
const ECHO_PATIENCE: Duration = Duration::from_millis(30);

/// Quien ejecuta la entrada que llega del celular.
pub trait Injector {
    fn set_surface(&mut self, rect: SurfaceRect);
    fn pointer(&mut self, pos: Point);
    fn apply(&mut self, event: &InputEvent);
    fn type_text(&mut self, text: &str);
    fn release_all(&mut self);
    /// Ver [`InputInjector::stir`].
    fn stir(&mut self);
    /// Ver [`InputInjector::tick`].
    fn tick(&mut self, now: Instant) -> Option<Instant>;
    /// Ver [`InputInjector::position`].
    fn position(&self) -> Option<Point> {
        None
    }
}

impl Injector for InputInjector {
    fn set_surface(&mut self, rect: SurfaceRect) {
        self.set_surface(rect);
    }
    fn pointer(&mut self, pos: Point) {
        self.pointer(pos);
    }
    fn apply(&mut self, event: &InputEvent) {
        self.apply(event);
    }
    fn type_text(&mut self, text: &str) {
        self.type_text(text);
    }
    fn release_all(&mut self) {
        self.release_all();
    }
    fn stir(&mut self) {
        self.stir();
    }
    fn tick(&mut self, now: Instant) -> Option<Instant> {
        self.tick(now)
    }
    fn position(&self) -> Option<Point> {
        self.position()
    }
}

/// Para desarrollo: anota qué llegaría sin tocar el teclado ni el ratón de quien
/// está usando el equipo. Nunca anota lo escrito.
#[derive(Default)]
pub struct NotedInput {
    moves: u32,
}

impl NotedInput {
    /// Con la hora del reloj común a todos los procesos, para medir lo que tardó en llegar.
    fn note(&mut self, what: &str) {
        let (at, moves) = (mono_us(), std::mem::take(&mut self.moves));
        log::info!("entrada solo anotada: {what} (tras {moves} movimientos, a los {at} us)");
    }
}

impl Injector for NotedInput {
    fn set_surface(&mut self, _rect: SurfaceRect) {}
    fn pointer(&mut self, _pos: Point) {
        self.moves += 1;
    }
    fn apply(&mut self, event: &InputEvent) {
        self.note(&describe(event));
    }
    fn type_text(&mut self, text: &str) {
        self.note(&format!("texto de {} caracteres", text.chars().count()));
    }
    fn release_all(&mut self) {
        self.note("soltar todo");
    }
    fn stir(&mut self) {}
    fn tick(&mut self, _now: Instant) -> Option<Instant> {
        None
    }
}

fn describe(event: &InputEvent) -> String {
    let press = |down: bool| if down { "pulsar" } else { "soltar" };
    match event {
        InputEvent::Button { button, down, pos } => {
            format!("{} {button:?} en ({}, {})", press(*down), pos.x, pos.y)
        }
        InputEvent::Wheel { dx, dy } => format!("rueda ({dx}, {dy})"),
        InputEvent::Key { down, .. } => format!("{} una tecla", press(*down)),
        InputEvent::Text(text) => format!("texto de {} caracteres", text.chars().count()),
        InputEvent::Touch { phase, pos, .. } => format!("dedo {phase:?} en ({}, {})", pos.x, pos.y),
        InputEvent::Global(action) => format!("{action:?}"),
        InputEvent::ReleaseAll => "soltar todo".into(),
    }
}

pub enum Control {
    /// Zona a la que se refieren las posiciones.
    Surface(SurfaceRect),
    Pointer(PointerState),
    Events(Vec<InputEvent>),
    Text(String),
    Release,
    /// Despertar la pantalla, por si dormía.
    Stir,
    /// Terminar. No basta con soltar un extremo: puede haber otros.
    End,
}

/// Al soltarlo, suelta todo lo pulsado y termina su hilo.
pub struct Controls {
    orders: Sender<Control>,
    thread: Option<JoinHandle<()>>,
}

impl Controls {
    /// `injector` se crea en su propio hilo, que no puede tener ventanas ni ganchos
    /// para poder seguir a Windows cuando cambia de escritorio.
    pub fn spawn(
        injector: impl FnOnce() -> Box<dyn Injector> + Send + 'static,
        echo: Arc<CursorEcho>,
    ) -> std::io::Result<Self> {
        let (orders, inbox) = unbounded();
        let thread = std::thread::Builder::new().name("entrada".into()).spawn(move || {
            raise_priority(THREAD_PRIORITY_HIGHEST);
            let mut injector = injector();
            // Lo que llegó mientras se escribía un texto largo.
            let mut waiting = VecDeque::new();
            loop {
                let now = Instant::now();
                let reminder = echo.remind(now, || injector.position());
                let next = injector.tick(now).into_iter().chain(reminder).min();
                let order = match (waiting.pop_front(), next) {
                    (Some(order), _) => Ok(order),
                    (None, Some(at)) => inbox.recv_deadline(at),
                    (None, None) => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match order {
                    Ok(Control::Surface(rect)) => injector.set_surface(rect),
                    Ok(Control::Pointer(pointer)) => {
                        injector.pointer(pointer.pos);
                        echo.applied(pointer.seq);
                    }
                    Ok(Control::Events(events)) => events.iter().for_each(|event| injector.apply(event)),
                    Ok(Control::Text(text)) => {
                        for part in parts(&text) {
                            injector.type_text(part);
                            waiting.extend(inbox.try_iter());
                            // Un corte también interrumpe lo que se estaba escribiendo.
                            if waiting.iter().any(|order| matches!(order, Control::Release | Control::End)) {
                                break;
                            }
                        }
                    }
                    Ok(Control::Release) => {
                        injector.release_all();
                        echo.reset();
                    }
                    Ok(Control::Stir) => injector.stir(),
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(Control::End) | Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            injector.release_all();
        })?;
        Ok(Self { orders, thread: Some(thread) })
    }

    pub fn sender(&self) -> Sender<Control> {
        self.orders.clone()
    }

    pub fn send(&self, control: Control) {
        let _ = self.orders.send(control);
    }
}

/// Trozos de [`TEXT_PART`] caracteres como mucho.
fn parts(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let mut end = text.char_indices().nth(TEXT_PART).map_or(text.len(), |(at, _)| at);
        if text[..end].ends_with('\r') && text[end..].starts_with('\n') {
            // Separados serían dos saltos de línea.
            end += 1;
        }
        let (part, rest) = text.split_at(end);
        text = rest;
        (!part.is_empty()).then_some(part)
    })
}

impl Drop for Controls {
    fn drop(&mut self) {
        self.send(Control::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Une cada posición del cursor con el último movimiento del celular ya cumplido.
/// Así el celular, que dibuja su cursor sin esperar, sabe cuándo corregirlo.
pub struct CursorEcho {
    tell: Box<dyn Fn(CursorPos) + Send + Sync>,
    state: Mutex<EchoState>,
}

#[derive(Default)]
struct EchoState {
    last: Option<CursorPos>,
    applied: u32,
    /// Desde cuándo hay un movimiento cumplido que el celular no sabe.
    untold: Option<Instant>,
}

impl CursorEcho {
    pub fn new(tell: impl Fn(CursorPos) + Send + Sync + 'static) -> Self {
        Self { tell: Box::new(tell), state: Mutex::default() }
    }

    /// El cursor se movió, apareció, se ocultó o cambió de forma.
    pub fn moved(&self, pos: Point, visible: bool, shape: u32) {
        let mut state = self.state.lock();
        let seq = state.last.map_or(1, |last| last.seq.wrapping_add(1));
        self.report(&mut state, CursorPos { seq, pos, visible, shape, echo: 0 });
    }

    fn report(&self, state: &mut EchoState, cursor: CursorPos) {
        let cursor = CursorPos { echo: state.applied, ..cursor };
        state.last = Some(cursor);
        state.untold = None;
        (self.tell)(cursor);
    }

    fn applied(&self, seq: u32) {
        let mut state = self.state.lock();
        state.applied = seq;
        state.untold.get_or_insert_with(Instant::now);
    }

    /// Cuenta lo pendiente si la captura no dio ocasión. Devuelve cuándo volver a mirar.
    fn remind(&self, now: Instant, position: impl FnOnce() -> Option<Point>) -> Option<Instant> {
        let mut state = self.state.lock();
        let (untold, last) = (state.untold?, state.last?);
        let due = untold + ECHO_PATIENCE;
        if now < due {
            return Some(due);
        }
        let pos = position().unwrap_or(last.pos);
        self.report(&mut state, CursorPos { seq: last.seq.wrapping_add(1), pos, ..last });
        None
    }

    /// Los próximos movimientos pueden ser de otro celular, con otra cuenta.
    fn reset(&self) {
        let mut state = self.state.lock();
        state.applied = 0;
        state.untold = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::Receiver;
    use mirror_proto::session::{KeyCode, MouseButton};

    #[derive(Debug, PartialEq)]
    enum Done {
        Surface(SurfaceRect),
        Pointer(Point),
        Event(InputEvent),
        Text(String),
        Release,
        Tick,
    }

    /// Lo que se le pide, y dónde dice que está el cursor.
    struct Fake(Sender<Done>, Option<Point>);

    impl Injector for Fake {
        fn set_surface(&mut self, rect: SurfaceRect) {
            let _ = self.0.send(Done::Surface(rect));
        }
        fn pointer(&mut self, pos: Point) {
            let _ = self.0.send(Done::Pointer(pos));
        }
        fn apply(&mut self, event: &InputEvent) {
            let _ = self.0.send(Done::Event(event.clone()));
        }
        fn type_text(&mut self, text: &str) {
            let _ = self.0.send(Done::Text(text.into()));
        }
        fn release_all(&mut self) {
            let _ = self.0.send(Done::Release);
        }
        fn stir(&mut self) {}
        fn tick(&mut self, now: Instant) -> Option<Instant> {
            let _ = self.0.send(Done::Tick);
            Some(now + Duration::from_millis(5))
        }
        fn position(&self) -> Option<Point> {
            self.1
        }
    }

    struct Bench {
        controls: Controls,
        echo: Arc<CursorEcho>,
        done: Receiver<Done>,
        told: Receiver<CursorPos>,
    }

    fn bench() -> Bench {
        bench_with(None)
    }

    fn bench_with(cursor: Option<Point>) -> Bench {
        let (tell, told) = unbounded();
        let (note, done) = unbounded();
        let echo = Arc::new(CursorEcho::new(move |cursor| _ = tell.send(cursor)));
        let controls = Controls::spawn(move || Box::new(Fake(note, cursor)), echo.clone()).unwrap();
        Bench { controls, echo, done, told }
    }

    fn at(x: u16) -> Point {
        Point { x, y: 0 }
    }

    const PATIENCE: Duration = Duration::from_secs(2);

    #[test]
    fn todo_se_ejecuta_en_orden_y_al_final_se_suelta() {
        let Bench { controls, done, .. } = bench();
        let rect = SurfaceRect { left: 1, top: 2, width: 3, height: 4 };
        let click = InputEvent::Button { button: MouseButton::Left, down: true, pos: at(9) };
        controls.send(Control::Surface(rect));
        controls.send(Control::Pointer(PointerState { seq: 1, pos: at(5) }));
        controls.send(Control::Events(vec![click.clone(), InputEvent::Text("ñ".into())]));
        controls.send(Control::Text("largo".into()));
        // El hilo de video conserva el suyo: no debe impedir que termine.
        let _other = controls.sender();
        drop(controls);
        let done: Vec<Done> = done.iter().filter(|done| *done != Done::Tick).collect();
        let expected = [
            Done::Surface(rect),
            Done::Pointer(at(5)),
            Done::Event(click),
            Done::Event(InputEvent::Text("ñ".into())),
            Done::Text("largo".into()),
            Done::Release,
        ];
        assert_eq!(done, expected);
    }

    /// Pegar un libro entero no puede dejar al celular sin poder parar.
    #[test]
    fn un_corte_interrumpe_un_texto_largo() {
        let original = "añb🙂".repeat(1000);
        assert_eq!(parts(&original).collect::<String>(), original);
        assert!(parts(&original).all(|part| part.chars().count() <= TEXT_PART));
        let lines = "x".repeat(TEXT_PART - 1) + "\r\nfin";
        assert_eq!(parts(&lines).last(), Some("fin"), "un salto de línea no se parte en dos");

        let (note, done) = unbounded();
        let (tell, _told) = unbounded();
        let echo = Arc::new(CursorEcho::new(move |cursor| _ = tell.send(cursor)));
        /// Tarda lo suyo en escribir cada trozo.
        struct Slow(Fake);
        impl Injector for Slow {
            fn set_surface(&mut self, _rect: SurfaceRect) {}
            fn pointer(&mut self, pos: Point) {
                self.0.pointer(pos);
            }
            fn apply(&mut self, _event: &InputEvent) {}
            fn type_text(&mut self, text: &str) {
                std::thread::sleep(Duration::from_millis(20));
                self.0.type_text(text);
            }
            fn release_all(&mut self) {
                self.0.release_all();
            }
            fn stir(&mut self) {}
            fn tick(&mut self, _now: Instant) -> Option<Instant> {
                None
            }
        }
        let controls = Controls::spawn(move || Box::new(Slow(Fake(note, None))), echo).unwrap();
        controls.send(Control::Text("x".repeat(TEXT_PART * 100)));
        controls.send(Control::Pointer(PointerState { seq: 1, pos: at(1) }));
        std::thread::sleep(Duration::from_millis(50));
        controls.send(Control::Release);
        drop(controls);
        let done: Vec<Done> = done.iter().collect();
        let typed = done.iter().filter(|done| matches!(done, Done::Text(_))).count();
        assert!((1..20).contains(&typed), "siguió escribiendo: {typed} trozos");
        assert_eq!(done[typed..], [Done::Pointer(at(1)), Done::Release, Done::Release]);
    }

    #[test]
    fn el_reloj_corre_aunque_no_llegue_nada() {
        let Bench { controls: _controls, done, .. } = bench();
        for _ in 0..5 {
            assert_eq!(done.recv_timeout(PATIENCE), Ok(Done::Tick), "sin esto no se repiten las teclas");
        }
    }

    #[test]
    fn el_cursor_lleva_el_ultimo_movimiento_cumplido() {
        let Bench { controls, echo, done, told } = bench();
        echo.moved(at(1), true, 7);
        assert_eq!(told.recv().unwrap().echo, 0);
        controls.send(Control::Pointer(PointerState { seq: 41, pos: at(2) }));
        controls.send(Control::Pointer(PointerState { seq: 42, pos: at(3) }));
        while done.recv_timeout(PATIENCE).unwrap() != Done::Pointer(at(3)) {}
        // Windows avisa del movimiento.
        std::thread::sleep(Duration::from_millis(5));
        echo.moved(at(3), true, 7);
        let cursor = told.iter().find(|cursor| cursor.echo == 42).unwrap();
        assert_eq!((cursor.pos, cursor.visible, cursor.shape), (at(3), true, 7));
        assert!(told.recv_timeout(ECHO_PATIENCE * 3).is_err(), "no repite lo que ya contó");
    }

    /// El cursor topa con un borde o un juego lo retiene: Windows no avisa de nada y
    /// el celular dibujaría el suyo donde no está.
    #[test]
    fn si_el_cursor_no_se_mueve_el_eco_llega_igual() {
        let Bench { controls, echo, told, .. } = bench();
        controls.send(Control::Pointer(PointerState { seq: 5, pos: at(1) }));
        assert!(told.recv_timeout(ECHO_PATIENCE * 3).is_err(), "aún no se sabe dónde está");
        echo.moved(at(8), true, 3);
        let first = told.recv_timeout(PATIENCE).unwrap();
        controls.send(Control::Pointer(PointerState { seq: 6, pos: at(9) }));
        let second = told.recv_timeout(PATIENCE).unwrap();
        assert_eq!((second.pos, second.shape, second.echo), (at(8), 3, 6));
        assert_eq!(second.seq, first.seq + 1, "debe contar como más reciente");
    }

    /// Solo el hilo de video sigue al cursor, y puede estar esperando a la tarjeta gráfica. Repetir lo
    /// último que contó haría retroceder el cursor del celular y, con él, el del PC.
    #[test]
    fn sin_noticias_del_video_se_cuenta_donde_esta_de_verdad() {
        let Bench { controls, echo, told, .. } = bench_with(Some(at(33)));
        echo.moved(at(8), true, 3);
        let first = told.recv_timeout(PATIENCE).unwrap();
        controls.send(Control::Pointer(PointerState { seq: 6, pos: at(33) }));
        let second = told.recv_timeout(PATIENCE).unwrap();
        assert_eq!((second.pos, second.shape, second.echo), (at(33), 3, 6));
        assert_eq!(second.seq, first.seq + 1, "debe contar como más reciente");
    }

    #[test]
    fn tras_un_corte_el_eco_empieza_de_nuevo() {
        let Bench { controls, echo, done, told } = bench();
        controls.send(Control::Pointer(PointerState { seq: 900, pos: at(1) }));
        controls.send(Control::Release);
        while done.recv_timeout(PATIENCE).unwrap() != Done::Release {}
        std::thread::sleep(Duration::from_millis(5));
        echo.moved(at(1), true, 1);
        assert_eq!(
            told.recv_timeout(PATIENCE).unwrap().echo,
            0,
            "el próximo celular cuenta desde el principio"
        );
    }

    #[test]
    fn lo_anotado_nunca_incluye_lo_escrito() {
        let secret = "contraseña";
        for event in [
            InputEvent::Text(secret.into()),
            InputEvent::Key { code: KeyCode(0x1E), down: true },
            InputEvent::Wheel { dx: 0, dy: 120 },
        ] {
            let text = describe(&event);
            assert!(!text.contains(secret) && !text.contains("30") && !text.contains("1E"), "{text}");
        }
        assert_eq!(describe(&InputEvent::Text(secret.into())), "texto de 10 caracteres");
    }
}
