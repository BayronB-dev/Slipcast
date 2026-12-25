//! Lo que el núcleo le cuenta a la app: en orden y desde un solo hilo, que nunca es el de
//! red. Quien lo entrega puede tardar; aquí nada espera por él.

use crate::contract::{EventJson, InputJson};
use mirror_proto::session::{CursorShape, TouchPoint};
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::sync::Arc;

/// Formas del cursor que se recuerdan: el PC envía cada una una sola vez.
const MAX_SHAPES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub x: u16,
    pub y: u16,
    pub visible: bool,
    pub shape: u32,
    /// Posiciones enviadas a este PC que ya aplicó.
    pub echo: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Upcall {
    Event(EventJson),
    Cursor(Cursor),
    Shape(Arc<CursorShape>),
    Input(Vec<InputJson>),
    TouchMove(Vec<TouchPoint>),
    CaptureRefresh,
}

#[derive(Clone, Default)]
pub struct Upcalls(Arc<Shared>);

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

#[derive(Default)]
struct Queue {
    calls: VecDeque<Upcall>,
    /// Del cursor solo importa la última posición, y no espera detrás de lo demás.
    cursor: Option<Cursor>,
    cursor_went_last: bool,
    known_cursor: Option<Cursor>,
    shapes: VecDeque<Arc<CursorShape>>,
    closed: bool,
}

impl Upcalls {
    pub fn event(&self, event: EventJson) {
        self.push(Upcall::Event(event));
    }

    pub fn push(&self, call: Upcall) {
        self.change(|queue| match (queue.calls.back_mut(), call) {
            // Entre dos toques, del movimiento solo importa el último.
            (Some(Upcall::TouchMove(old)), Upcall::TouchMove(new)) => *old = new,
            (_, call) => queue.calls.push_back(call),
        });
    }

    pub fn cursor(&self, cursor: Cursor) {
        self.change(|queue| {
            queue.known_cursor = Some(cursor);
            queue.cursor = Some(cursor);
        });
    }

    pub fn shape(&self, shape: CursorShape) {
        self.change(|queue| {
            let shape = Arc::new(shape);
            queue.shapes.retain(|known| known.id != shape.id);
            if queue.shapes.len() == MAX_SHAPES {
                queue.shapes.pop_front();
            }
            queue.shapes.push_back(shape.clone());
            queue.calls.push_back(Upcall::Shape(shape));
        });
    }

    /// Vuelve a contar lo que se sabe del cursor, para quien acaba de empezar a escuchar.
    pub fn replay_cursor(&self) {
        self.change(|queue| {
            queue.calls.extend(queue.shapes.iter().cloned().map(Upcall::Shape));
            queue.cursor = queue.known_cursor;
        });
    }

    /// Las formas son de cada PC.
    pub fn forget_cursor(&self) {
        self.change(|queue| {
            queue.shapes.clear();
            (queue.known_cursor, queue.cursor) = (None, None);
        });
    }

    /// Espera lo siguiente. `None` cuando se cerró; lo que quedara pendiente se pierde.
    pub fn next(&self) -> Option<Upcall> {
        let mut queue = self.0.queue.lock();
        loop {
            if queue.closed {
                return None;
            }
            // Se turnan: ni el cursor espera a los avisos, ni los deja sin salir.
            let turn = !queue.cursor_went_last || queue.calls.is_empty();
            if let Some(cursor) = queue.cursor.take_if(|_| turn) {
                queue.cursor_went_last = true;
                return Some(Upcall::Cursor(cursor));
            }
            queue.cursor_went_last = false;
            if let Some(call) = queue.calls.pop_front() {
                return Some(call);
            }
            self.0.ready.wait(&mut queue);
        }
    }

    pub fn close(&self) {
        self.change(|queue| queue.closed = true);
    }

    fn change(&self, action: impl FnOnce(&mut Queue)) {
        action(&mut self.0.queue.lock());
        self.0.ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::Point;
    use std::time::{Duration, Instant};

    fn cursor(x: u16) -> Cursor {
        Cursor { x, y: 0, visible: true, shape: 1, echo: 0 }
    }

    fn port(port: u16) -> Upcall {
        Upcall::Event(EventJson::Listening { port })
    }

    fn touch(x: u16) -> Upcall {
        Upcall::TouchMove(vec![TouchPoint { id: 0, pos: Point { x, y: 0 } }])
    }

    fn shape(id: u32) -> CursorShape {
        CursorShape { id, width: 1, height: 1, hot_x: 0, hot_y: 0, rgba: vec![0; 4] }
    }

    /// Todo lo que hay pendiente.
    fn drain(upcalls: &Upcalls) -> Vec<Upcall> {
        let pending = |u: &Upcalls| {
            let queue = u.0.queue.lock();
            !queue.calls.is_empty() || queue.cursor.is_some()
        };
        std::iter::from_fn(|| pending(upcalls).then(|| upcalls.next().unwrap())).collect()
    }

    #[test]
    fn del_cursor_solo_sale_lo_ultimo_y_lo_demas_no_se_pierde() {
        let upcalls = Upcalls::default();
        for i in 0..100 {
            upcalls.cursor(cursor(i));
            upcalls.push(port(i));
        }
        let calls = drain(&upcalls);
        assert_eq!(calls[0], Upcall::Cursor(cursor(99)), "no espera detrás de lo demás");
        assert_eq!(calls[1..], (0..100).map(port).collect::<Vec<_>>());
    }

    #[test]
    fn un_cursor_que_no_para_no_deja_mudo_al_resto() {
        let upcalls = Upcalls::default();
        upcalls.push(port(1));
        upcalls.push(port(2));
        let mut seen = Vec::new();
        for i in 0..4 {
            upcalls.cursor(cursor(i));
            seen.push(upcalls.next().unwrap());
        }
        assert_eq!(seen, [Upcall::Cursor(cursor(0)), port(1), Upcall::Cursor(cursor(2)), port(2)]);
    }

    /// Un movimiento atrasado después de levantar el dedo lo volvería a apoyar.
    #[test]
    fn los_movimientos_se_agrupan_sin_cruzar_un_toque() {
        let upcalls = Upcalls::default();
        let up = Upcall::Input(vec![InputJson::ReleaseAll]);
        for call in [touch(1), touch(2), up.clone(), touch(3), touch(4)] {
            upcalls.push(call);
        }
        assert_eq!(drain(&upcalls), [touch(2), up, touch(4)]);
    }

    #[test]
    fn quien_escucha_tarde_recibe_las_formas_ya_enviadas() {
        let upcalls = Upcalls::default();
        for id in 0..MAX_SHAPES as u32 + 5 {
            upcalls.shape(shape(id));
        }
        upcalls.cursor(cursor(7));
        drain(&upcalls);
        upcalls.replay_cursor();
        let calls = drain(&upcalls);
        assert_eq!(calls.len(), MAX_SHAPES + 1);
        assert_eq!(calls[0], Upcall::Cursor(cursor(7)));
        assert_eq!(calls.last(), Some(&Upcall::Shape(Arc::new(shape(MAX_SHAPES as u32 + 4)))));
        upcalls.forget_cursor();
        upcalls.replay_cursor();
        assert_eq!(drain(&upcalls), []);
    }

    #[test]
    fn despierta_a_quien_espera_y_termina_al_cerrar() {
        let upcalls = Upcalls::default();
        let listener = upcalls.clone();
        let thread = std::thread::spawn(move || {
            let first = listener.next();
            (first, listener.next())
        });
        std::thread::sleep(Duration::from_millis(20));
        upcalls.push(port(5));
        std::thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        upcalls.close();
        assert_eq!(thread.join().unwrap(), (Some(port(5)), None));
        assert!(start.elapsed() < Duration::from_millis(500));
    }
}
