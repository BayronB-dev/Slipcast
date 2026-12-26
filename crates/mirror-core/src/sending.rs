//! Lo que un celular envía a un PC: archivos y textos. Es la otra mitad de [`crate::files`], con la misma ventana y los
//! mismos plazos que usa el PC para enviar (`mirror-host/src/service/files.rs`).
//!
//! Se lee en un hilo aparte, porque el archivo puede ser de otra app y estar en internet, y por posición: si se corta la
//! conexión hay que volver a empezar.

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use mirror_proto::session::{BulkMsg, Declined, PHONE_TRANSFER};
use mirror_proto::DeviceId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io;
use std::time::{Duration, Instant};

const CHUNK: u64 = 64 * 1024;
/// Lo que puede haber en camino sin que el PC lo confirme.
const WINDOW: u64 = 1024 * 1024;
const MAX_WINDOW: u64 = 8 * 1024 * 1024;
/// Si el PC confirma en pasos mayores que la ventana, hay que ampliarla.
const WIDEN_AFTER: Duration = Duration::from_secs(1);
const TELL_EVERY: Duration = Duration::from_millis(200);
/// Un disco dormido puede tardar en dejar crear el archivo.
const ACCEPT_PATIENCE: Duration = Duration::from_secs(120);
const STALL_PATIENCE: Duration = Duration::from_secs(45);

/// Llena lo que se le da con lo que hay en esa posición, o falla.
pub type Source = Box<dyn FnMut(&mut [u8], u64) -> io::Result<()> + Send>;

pub struct Outgoing {
    pub name: String,
    pub size: u64,
    pub source: Source,
}

enum Order {
    Add(DeviceId, u32, What),
    Cancel(u32),
    Answer(DeviceId, BulkMsg),
    Connected(DeviceId),
    Gone(DeviceId),
}

pub enum Effect {
    Send(DeviceId, BulkMsg),
    Event(SendEvent),
}

/// Cómo va algo que se envía, con el número que eligió quien lo pidió.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendEvent {
    /// Lo que el PC confirmó de un archivo. El primero, con cero, dice que ya le toca; si se corta la conexión, vuelve a
    /// empezar.
    Progress { peer: DeviceId, id: u32, sent: u64, size: u64 },
    /// Cada envío termina una sola vez.
    Ended { peer: DeviceId, id: u32, how: SendEnd },
}

/// Cómo terminó algo que se enviaba al PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendEnd {
    Sent,
    /// Se canceló en este celular.
    Cancelled,
    /// Lo detuvo el PC.
    Stopped,
    /// El PC no sabe recibir: lleva una versión anterior a la 0.5.0.
    Refused,
    /// Los cuatro que da el PC: ver [`Declined`].
    NoSpace,
    NobodyThere,
    CannotWrite,
    TooMany,
    /// El PC dejó de contestar, aunque la conexión sigue.
    Silent,
    /// El archivo ya no se puede leer, o cambió mientras se enviaba.
    Unreadable,
    /// No hay conexión.
    Gone,
}

/// Extremo que usan el hilo de red y la app. Ninguna llamada bloquea.
#[derive(Clone)]
pub struct Sending {
    orders: Sender<Order>,
}

impl Sending {
    pub fn spawn(emit: impl FnMut(Effect) + Send + 'static) -> io::Result<Self> {
        let (orders, inbox) = crossbeam_channel::unbounded();
        std::thread::Builder::new().name("mirror-envios".into()).spawn(move || serve(&inbox, emit))?;
        Ok(Self { orders })
    }

    /// `id` lo elige la app, y no se repite. Pase lo que pase, termina con un solo
    /// [`SendEvent::Ended`]; sin conexión, ya mismo.
    pub fn file(&self, peer: DeviceId, id: u32, file: Outgoing) {
        self.send(Order::Add(peer, id, What::File(file)));
    }

    /// Igual que [`Self::file`]. No espera a los archivos que haya en marcha.
    pub fn text(&self, peer: DeviceId, id: u32, text: String) {
        self.send(Order::Add(peer, id, What::Text(text)));
    }

    pub fn cancel(&self, id: u32) {
        self.send(Order::Cancel(id));
    }

    /// Se queda con lo que contesta un PC a lo que se le envía. Lo demás lo devuelve: es de lo que envía él.
    pub fn answer(&self, peer: DeviceId, msg: BulkMsg) -> Option<BulkMsg> {
        if offer_of(&msg).is_none_or(|id| id & PHONE_TRANSFER == 0) {
            return Some(msg);
        }
        self.send(Order::Answer(peer, msg));
        None
    }

    /// Hay conexión, o volvió tras un corte.
    pub fn connected(&self, peer: DeviceId) {
        self.send(Order::Connected(peer));
    }

    pub fn gone(&self, peer: DeviceId) {
        self.send(Order::Gone(peer));
    }

    fn send(&self, order: Order) {
        let _ = self.orders.send(order);
    }
}

/// A qué oferta contesta un mensaje, si contesta a alguna.
fn offer_of(msg: &BulkMsg) -> Option<u32> {
    match msg {
        BulkMsg::Accept { id }
        | BulkMsg::Refuse { id }
        | BulkMsg::Declined { id, .. }
        | BulkMsg::Progress { id, .. }
        | BulkMsg::Cancel { id } => Some(*id),
        _ => None,
    }
}

fn serve(inbox: &Receiver<Order>, mut emit: impl FnMut(Effect)) {
    let mut desk = Desk::default();
    loop {
        // Con algo que leer no se espera a nadie, pero entre trozo y trozo se atiende lo que llegue.
        let order = if desk.ready().is_some() {
            inbox.recv_timeout(Duration::ZERO)
        } else if let Some(due) = desk.deadline() {
            inbox.recv_deadline(due)
        } else {
            inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let now = Instant::now();
        match order {
            Ok(order) => desk.take(order, now),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        desk.review(now);
        desk.read_one(now);
        desk.effects.drain(..).for_each(&mut emit);
    }
}

enum What {
    File(Outgoing),
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Espera su turno.
    Waiting,
    /// El PC todavía no contestó.
    Offered,
    Sending,
}

struct Transfer {
    id: u32,
    /// Con el que lo conoce el PC; cero, hasta que se le ofrece. Cambia si hay que volver a empezar.
    offer: u32,
    peer: DeviceId,
    what: What,
    stage: Stage,
    /// Hasta dónde se envió y hasta dónde confirmó el PC.
    sent: u64,
    confirmed: u64,
    window: u64,
    moved_at: Instant,
    told_at: Option<Instant>,
}

/// Los envíos en curso. A cada PC le llegan los archivos de uno en uno.
#[derive(Default)]
struct Desk {
    last_offer: u32,
    list: Vec<Transfer>,
    connected: HashSet<DeviceId>,
    /// Lo que se dejó después de ofrecerlo, con el número que conoce ese PC. Si fue durante un corte, no lo sabe.
    given_up: Vec<(DeviceId, u32)>,
    effects: Vec<Effect>,
}

impl Desk {
    fn take(&mut self, order: Order, now: Instant) {
        match order {
            Order::Add(peer, id, what) => self.add(peer, id, what, now),
            Order::Cancel(id) => self.cancel(id, now),
            Order::Answer(peer, msg) => self.answer(peer, msg, now),
            Order::Connected(peer) => self.reconnected(peer, now),
            Order::Gone(peer) => self.gone(peer),
        }
    }

    fn add(&mut self, peer: DeviceId, id: u32, what: What, now: Instant) {
        if !self.connected.contains(&peer) {
            // Nadie le diría que ya no va a haberla.
            self.effects.push(Effect::Event(SendEvent::Ended { peer, id, how: SendEnd::Gone }));
            return;
        }
        self.list.push(Transfer {
            id,
            offer: 0,
            peer,
            what,
            stage: Stage::Waiting,
            sent: 0,
            confirmed: 0,
            window: WINDOW,
            moved_at: now,
            told_at: None,
        });
        self.next(peer, now);
    }

    fn cancel(&mut self, id: u32, now: Instant) {
        if let Some(at) = self.list.iter().position(|transfer| transfer.id == id) {
            self.give_up(at, SendEnd::Cancelled, now);
        }
    }

    /// Lo que dice el PC. Solo se le cree sobre lo que tiene ofrecido él.
    fn answer(&mut self, peer: DeviceId, msg: BulkMsg, now: Instant) {
        let ours = |transfer: &Transfer| transfer.peer == peer && Some(transfer.offer) == offer_of(&msg);
        let Some(at) = self.list.iter().position(ours) else { return };
        let transfer = &mut self.list[at];
        match msg {
            BulkMsg::Accept { id } if transfer.stage == Stage::Offered => {
                let size = transfer.size();
                if size == 0 {
                    if transfer.is_file() {
                        self.effects.push(Effect::Send(peer, BulkMsg::Done { id }));
                    }
                    return self.end(at, SendEnd::Sent, now);
                }
                transfer.stage = Stage::Sending;
                transfer.moved_at = now;
                self.tell(at, now);
            }
            BulkMsg::Progress { received, .. } if transfer.stage == Stage::Sending => {
                transfer.confirmed = received.clamp(transfer.confirmed, transfer.sent);
                transfer.moved_at = now;
                if transfer.confirmed == transfer.size() {
                    return self.end(at, SendEnd::Sent, now);
                }
                if transfer.told_at.is_none_or(|told| now >= told + TELL_EVERY) {
                    self.tell(at, now);
                }
            }
            BulkMsg::Refuse { .. } => self.end(at, SendEnd::Refused, now),
            BulkMsg::Declined { why, .. } => self.end(at, why.into(), now),
            BulkMsg::Cancel { .. } => self.end(at, SendEnd::Stopped, now),
            _ => {}
        }
    }

    /// Lo que iba por la conexión anterior se perdió, así que se vuelve a ofrecer.
    fn reconnected(&mut self, peer: DeviceId, now: Instant) {
        self.connected.insert(peer);
        // Repetírselo no hace daño: lo que no conoce no le importa.
        for (_, id) in self.given_up.extract_if(.., |(of, _)| *of == peer) {
            self.effects.push(Effect::Send(peer, BulkMsg::Cancel { id }));
        }
        for at in 0..self.list.len() {
            if self.list[at].peer == peer {
                // Puede ser la misma conexión de antes: que no guarde lo que tenía a medias.
                self.withdraw(at);
                self.list[at].stage = Stage::Waiting;
            }
        }
        self.next(peer, now);
    }

    fn gone(&mut self, peer: DeviceId) {
        self.connected.remove(&peer);
        self.given_up.retain(|(of, _)| *of != peer);
        let (lost, rest): (Vec<_>, _) =
            std::mem::take(&mut self.list).into_iter().partition(|t| t.peer == peer);
        self.list = rest;
        for Transfer { id, .. } in lost {
            self.effects.push(Effect::Event(SendEvent::Ended { peer, id, how: SendEnd::Gone }));
        }
    }

    /// Lo que depende del tiempo.
    fn review(&mut self, now: Instant) {
        while let Some(at) = self.list.iter().position(|t| t.expiry().is_some_and(|due| due <= now)) {
            self.give_up(at, SendEnd::Silent, now);
        }
        for transfer in &mut self.list {
            if transfer.widening().is_some_and(|due| due <= now) {
                transfer.window *= 2;
            }
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.list.iter().flat_map(|transfer| [transfer.expiry(), transfer.widening()]).flatten().min()
    }

    /// El primero al que se le puede enviar otro trozo ya mismo.
    fn ready(&self) -> Option<usize> {
        self.list.iter().position(|t| t.stage == Stage::Sending && t.has_room())
    }

    /// Lee un trozo y lo envía.
    fn read_one(&mut self, now: Instant) {
        let Some(at) = self.ready() else { return };
        let transfer = &mut self.list[at];
        let (id, peer, offset, size) = (transfer.offer, transfer.peer, transfer.sent, transfer.size());
        let What::File(file) = &mut transfer.what else { return };
        let mut data = vec![0; (size - offset).min(CHUNK) as usize];
        if let Err(error) = (file.source)(&mut data, offset) {
            log::warn!("no se pudo leer lo que se estaba enviando: {:?}", error.kind());
            return self.give_up(at, SendEnd::Unreadable, now);
        }
        transfer.sent += data.len() as u64;
        let whole = transfer.sent == size;
        self.effects.push(Effect::Send(peer, BulkMsg::Chunk { id, offset, data }));
        if whole {
            self.effects.push(Effect::Send(peer, BulkMsg::Done { id }));
        }
    }

    /// Ofrece los textos que esperen y, si no hay otro en marcha, el siguiente archivo.
    fn next(&mut self, peer: DeviceId, now: Instant) {
        let mut busy = self.list.iter().any(|t| t.peer == peer && t.is_file() && t.stage != Stage::Waiting);
        for transfer in self.list.iter_mut().filter(|t| t.peer == peer && t.stage == Stage::Waiting) {
            if transfer.is_file() && std::mem::replace(&mut busy, true) {
                continue;
            }
            self.last_offer = (self.last_offer + 1) & !PHONE_TRANSFER;
            let id = PHONE_TRANSFER | self.last_offer;
            transfer.offer = id;
            transfer.stage = Stage::Offered;
            transfer.moved_at = now;
            (transfer.sent, transfer.confirmed, transfer.window) = (0, 0, WINDOW);
            let msg = match &transfer.what {
                What::File(Outgoing { name, size, .. }) => {
                    BulkMsg::Offer { id, name: name.clone(), size: *size }
                }
                What::Text(text) => BulkMsg::Text { id, text: text.clone() },
            };
            self.effects.push(Effect::Send(peer, msg));
        }
    }

    /// Que el PC no espere más ese archivo. Un texto llega entero o no llega. `false` si no hacía falta decírselo.
    fn withdraw(&mut self, at: usize) -> bool {
        let transfer = &self.list[at];
        let offered = transfer.is_file() && transfer.stage != Stage::Waiting;
        if offered {
            self.effects.push(Effect::Send(transfer.peer, BulkMsg::Cancel { id: transfer.offer }));
        }
        offered
    }

    /// Se deja por decisión de este lado.
    fn give_up(&mut self, at: usize, how: SendEnd, now: Instant) {
        if self.withdraw(at) {
            let Transfer { peer, offer, .. } = self.list[at];
            self.given_up.push((peer, offer));
        }
        self.end(at, how, now);
    }

    /// El archivo se cierra antes de avisar: la app ya puede borrar su copia.
    fn end(&mut self, at: usize, how: SendEnd, now: Instant) {
        let Transfer { id, peer, .. } = self.list.remove(at);
        self.effects.push(Effect::Event(SendEvent::Ended { peer, id, how }));
        self.next(peer, now);
    }

    fn tell(&mut self, at: usize, now: Instant) {
        let transfer = &mut self.list[at];
        transfer.told_at = Some(now);
        let (peer, id, sent, size) = (transfer.peer, transfer.id, transfer.confirmed, transfer.size());
        self.effects.push(Effect::Event(SendEvent::Progress { peer, id, sent, size }));
    }
}

impl Transfer {
    fn is_file(&self) -> bool {
        matches!(self.what, What::File(_))
    }

    /// Lo que falta por enviar una vez aceptado: un texto ya fue con la oferta.
    fn size(&self) -> u64 {
        match &self.what {
            What::File(file) => file.size,
            What::Text(_) => 0,
        }
    }

    fn has_room(&self) -> bool {
        self.sent < self.size() && self.sent + CHUNK <= self.confirmed + self.window
    }

    /// Cuándo darlo por perdido.
    fn expiry(&self) -> Option<Instant> {
        match self.stage {
            Stage::Waiting => None,
            Stage::Offered if self.is_file() => Some(self.moved_at + ACCEPT_PATIENCE),
            Stage::Offered | Stage::Sending => Some(self.moved_at + STALL_PATIENCE),
        }
    }

    fn widening(&self) -> Option<Instant> {
        let more = self.stage == Stage::Sending && self.sent < self.size() && self.window < MAX_WINDOW;
        (more && !self.has_room()).then(|| self.moved_at + WIDEN_AFTER * (self.window / WINDOW) as u32)
    }
}

impl From<Declined> for SendEnd {
    fn from(why: Declined) -> Self {
        match why {
            Declined::NoSpace => Self::NoSpace,
            Declined::NobodyThere => Self::NobodyThere,
            Declined::CannotWrite => Self::CannotWrite,
            Declined::TooMany => Self::TooMany,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::sync::Arc;

    const PC: DeviceId = DeviceId([1; 16]);
    const OTHER: DeviceId = DeviceId([2; 16]);

    /// Un PC que guarda lo que recibe y confirma cada tantos bytes.
    struct Bench {
        desk: Desk,
        now: Instant,
        content: Vec<u8>,
        /// Hasta dónde se deja leer: un archivo que se acorta o que otra app quita.
        readable: Arc<Mutex<usize>>,
        /// Cuántos archivos siguen abiertos.
        open: Arc<()>,
        offered: Vec<(u32, String, u64)>,
        texts: Vec<(u32, String)>,
        received: Vec<u8>,
        completed: Vec<Vec<u8>>,
        confirm_every: usize,
        confirmed: usize,
        done: bool,
        cancelled: Vec<u32>,
        told: Vec<(u32, u64)>,
        ended: Vec<(u32, SendEnd)>,
        max_ahead: u64,
    }

    impl Bench {
        fn new(size: usize, confirm_every: usize) -> Self {
            let mut bench = Self {
                desk: Desk::default(),
                now: Instant::now(),
                content: (0..size).map(|i| (i * 31 % 251) as u8).collect(),
                readable: Arc::new(Mutex::new(size)),
                open: Arc::default(),
                offered: Vec::new(),
                texts: Vec::new(),
                received: Vec::new(),
                completed: Vec::new(),
                confirm_every,
                confirmed: 0,
                done: false,
                cancelled: Vec::new(),
                told: Vec::new(),
                ended: Vec::new(),
                max_ahead: 0,
            };
            bench.take(Order::Connected(PC));
            bench
        }

        fn act(&mut self, step: impl FnOnce(&mut Desk, Instant)) {
            step(&mut self.desk, self.now);
            for effect in std::mem::take(&mut self.desk.effects) {
                match effect {
                    Effect::Send(PC, msg) => self.pc(msg),
                    Effect::Event(SendEvent::Progress { peer: PC, id, sent, size }) => {
                        assert_eq!(size, self.content.len() as u64);
                        self.told.push((id, sent));
                    }
                    Effect::Event(SendEvent::Ended { peer: PC, id, how }) => self.ended.push((id, how)),
                    _ => panic!("para otro PC, o algo inesperado"),
                }
            }
        }

        fn take(&mut self, order: Order) {
            self.act(|desk, now| desk.take(order, now));
        }

        fn pc(&mut self, msg: BulkMsg) {
            match msg {
                BulkMsg::Offer { id, name, size } => {
                    self.offered.push((id, name, size));
                    (self.received, self.confirmed, self.done) = (Vec::new(), 0, false);
                }
                BulkMsg::Text { id, text } => self.texts.push((id, text)),
                BulkMsg::Chunk { id, offset, data } => {
                    assert_eq!(Some(id), self.offered.last().map(|offer| offer.0), "de una oferta anterior");
                    assert_eq!(offset, self.received.len() as u64, "fuera de orden");
                    self.received.extend(data);
                    self.max_ahead = self.max_ahead.max((self.received.len() - self.confirmed) as u64);
                }
                BulkMsg::Done { .. } => {
                    self.done = true;
                    self.completed.push(self.received.clone());
                }
                BulkMsg::Cancel { id } => self.cancelled.push(id),
                other => panic!("{other:?}"),
            }
        }

        fn send(&mut self, id: u32) {
            let (content, readable, open) = (self.content.clone(), self.readable.clone(), self.open.clone());
            let source: Source = Box::new(move |data, offset| {
                let _open = &open;
                let end = offset as usize + data.len();
                if end > *readable.lock() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                data.copy_from_slice(&content[offset as usize..end]);
                Ok(())
            });
            let file = Outgoing { name: "playa ñ.jpg".into(), size: self.content.len() as u64, source };
            self.take(Order::Add(PC, id, What::File(file)));
        }

        fn say(&mut self, msg: impl FnOnce(u32) -> BulkMsg) {
            let msg = msg(self.offered.last().unwrap().0);
            self.take(Order::Answer(PC, msg));
        }

        fn accept(&mut self) {
            self.say(|id| BulkMsg::Accept { id });
        }

        /// Sale un trozo y el PC confirma si ya le toca.
        fn step(&mut self) -> bool {
            if self.desk.ready().is_none() {
                return false;
            }
            self.act(|desk, now| desk.read_one(now));
            if self.received.len() - self.confirmed >= self.confirm_every || self.done {
                self.confirmed = self.received.len();
                let received = self.confirmed as u64;
                self.say(|id| BulkMsg::Progress { id, received });
            }
            true
        }

        fn run(&mut self) {
            for _ in 0..100_000 {
                if self.step() {
                    continue;
                }
                let Some(due) = self.desk.deadline() else { return };
                assert!(due > self.now, "un plazo vencido haría girar el bucle");
                self.now = due;
                self.act(|desk, now| desk.review(now));
            }
            panic!("no termina nunca");
        }
    }

    #[test]
    fn llega_entero_sin_adelantarse_demasiado() {
        let mut bench = Bench::new(5_000_001, 200_000);
        bench.send(7);
        let (id, name, size) = bench.offered[0].clone();
        assert_eq!((&name[..], size), ("playa ñ.jpg", 5_000_001));
        assert!(id & PHONE_TRANSFER != 0, "se confundiría con lo que envía el PC");
        assert!(!bench.step(), "todavía no lo aceptó");
        bench.accept();
        assert_eq!(bench.told, [(7, 0)], "ya le toca a este");
        bench.run();
        assert!(bench.received == bench.content && bench.done);
        assert!(bench.max_ahead <= WINDOW, "{} bytes sin confirmar", bench.max_ahead);
        assert_eq!(bench.ended, [(7, SendEnd::Sent)]);
        assert_eq!(Arc::strong_count(&bench.open), 1, "queda cerrado");
    }

    #[test]
    fn un_pc_que_confirma_poco_no_lo_atasca() {
        let mut bench = Bench::new(20_000_000, 3_000_000);
        bench.send(1);
        bench.accept();
        bench.run();
        assert!(bench.received == bench.content, "se quedó en {}", bench.received.len());
    }

    #[test]
    fn un_archivo_vacio_tambien_se_envia() {
        let mut bench = Bench::new(0, 1);
        bench.send(1);
        bench.accept();
        assert!(bench.done);
        assert_eq!(bench.ended, [(1, SendEnd::Sent)]);
    }

    #[test]
    fn el_avance_se_cuenta_pero_no_a_cada_paso() {
        let mut bench = Bench::new(10_000_000, 100_000);
        bench.send(1);
        bench.accept();
        for _ in 0..20 {
            bench.step();
        }
        assert_eq!(bench.told, [(1, 0)], "acaba de contarse");
        bench.now += TELL_EVERY;
        for _ in 0..4 {
            bench.step();
        }
        assert_eq!(bench.told.len(), 2);
        assert!(bench.told[1].1 > 0);
    }

    #[test]
    fn varios_archivos_van_de_uno_en_uno() {
        let mut bench = Bench::new(300_000, 50_000);
        (1..=3).for_each(|id| bench.send(id));
        for sent in 1..=3 {
            assert_eq!(bench.offered.len(), sent);
            bench.accept();
            let ended = (0..100).any(|_| bench.completed.len() == sent || !bench.step());
            assert!(ended && bench.completed.len() == sent);
        }
        assert!(bench.completed.iter().all(|file| *file == bench.content));
        assert_eq!(bench.ended, [1, 2, 3].map(|id| (id, SendEnd::Sent)));
        let mut offers: Vec<_> = bench.offered.iter().map(|offer| offer.0).collect();
        offers.dedup();
        assert_eq!(offers.len(), 3, "cada oferta con su número");
    }

    /// Compartir un enlace mientras sale una película no espera a que termine.
    #[test]
    fn un_texto_no_espera_a_los_archivos() {
        let mut bench = Bench::new(3_000_000, 100_000);
        bench.send(1);
        bench.accept();
        bench.step();
        bench.take(Order::Add(PC, 2, What::Text("https://ejemplo.com/año".into())));
        let (id, text) = bench.texts[0].clone();
        assert_eq!(text, "https://ejemplo.com/año");
        assert!(bench.ended.is_empty(), "falta que lo confirme");
        bench.take(Order::Answer(PC, BulkMsg::Accept { id }));
        assert_eq!(bench.ended, [(2, SendEnd::Sent)]);
        bench.run();
        assert!(bench.received == bench.content && bench.cancelled.is_empty());
    }

    #[test]
    fn si_se_corta_la_conexion_vuelve_a_empezar() {
        let mut bench = Bench::new(3_000_000, 100_000);
        bench.send(1);
        bench.accept();
        for _ in 0..10 {
            bench.step();
        }
        let first = bench.offered[0].0;
        bench.take(Order::Connected(PC));
        assert_eq!((bench.offered.len(), &bench.cancelled[..]), (2, &[first][..]));
        // Lo que se dijo de la oferta anterior ya no cuenta.
        bench.take(Order::Answer(PC, BulkMsg::Progress { id: first, received: 3_000_000 }));
        bench.take(Order::Answer(PC, BulkMsg::Cancel { id: first }));
        assert!(bench.ended.is_empty() && !bench.step());
        bench.accept();
        bench.run();
        assert!(bench.received == bench.content);
        assert_eq!(bench.ended, [(1, SendEnd::Sent)]);

        // Un texto sin confirmar se repite, y el PC no tiene nada que olvidar.
        bench.take(Order::Add(PC, 2, What::Text("hola".into())));
        bench.take(Order::Connected(PC));
        assert_eq!((bench.texts.len(), bench.cancelled.len()), (2, 1));
        assert_ne!(bench.texts[0].0, bench.texts[1].0);
    }

    /// Durante un corte, el núcleo tira lo que se le da: el PC seguiría esperando un archivo que ya no va a llegar.
    #[test]
    fn lo_que_se_cancela_durante_un_corte_se_le_repite_al_pc_al_volver() {
        let mut bench = Bench::new(3_000_000, 100_000);
        (1..=3).for_each(|id| bench.send(id));
        bench.accept();
        bench.step();
        (1..=2).for_each(|id| bench.take(Order::Cancel(id)));
        let lost: Vec<u32> = bench.offered[..2].iter().map(|offer| offer.0).collect();
        assert_eq!(bench.cancelled, lost);
        bench.desk.take(Order::Connected(PC), bench.now);
        let said: Vec<_> = std::mem::take(&mut bench.desk.effects)
            .into_iter()
            .map(|effect| match effect {
                Effect::Send(PC, BulkMsg::Cancel { id }) => (id, false),
                Effect::Send(PC, BulkMsg::Offer { id, .. }) => (id, true),
                _ => panic!("no se esperaba nada más"),
            })
            .collect();
        let third = bench.offered[2].0;
        assert_eq!(said, [(lost[0], false), (lost[1], false), (third, false), (third + 1, true)]);

        // Una sola vez, y si la sesión terminó, el PC ya lo soltó todo.
        bench.cancelled.clear();
        bench.take(Order::Connected(PC));
        assert_eq!(bench.cancelled, [third + 1]);
        bench.take(Order::Cancel(3));
        bench.take(Order::Gone(PC));
        bench.cancelled.clear();
        bench.take(Order::Connected(PC));
        assert!(bench.cancelled.is_empty());
    }

    #[test]
    fn sin_conexion_se_sabe_enseguida() {
        let mut bench = Bench::new(1_000, 1_000);
        (1..=2).for_each(|id| bench.send(id));
        bench.take(Order::Gone(PC));
        assert_eq!(bench.ended, [(1, SendEnd::Gone), (2, SendEnd::Gone)]);
        bench.send(3);
        bench.take(Order::Add(PC, 4, What::Text("hola".into())));
        assert_eq!(bench.ended[2..], [(3, SendEnd::Gone), (4, SendEnd::Gone)]);
        assert_eq!((bench.offered.len(), bench.texts.len()), (1, 0));
        assert_eq!(Arc::strong_count(&bench.open), 1);
    }

    #[test]
    fn cancelar_y_callar_terminan_el_envio() {
        let mut bench = Bench::new(3_000_000, 100_000);
        (1..=2).for_each(|id| bench.send(id));
        bench.accept();
        bench.step();
        bench.take(Order::Cancel(1));
        assert_eq!(bench.cancelled, [bench.offered[0].0], "que el PC borre lo que llevaba");
        assert_eq!(bench.ended, [(1, SendEnd::Cancelled)]);
        assert_eq!(bench.offered.len(), 2, "sigue el otro");

        // El que no se ofreció no necesita que el PC lo sepa.
        bench.send(3);
        bench.take(Order::Cancel(3));
        assert_eq!((bench.cancelled.len(), bench.ended.last()), (1, Some(&(3, SendEnd::Cancelled))));

        // El PC no contesta: ni acepta ni rechaza.
        let start = bench.now;
        bench.run();
        assert_eq!(bench.ended.last(), Some(&(2, SendEnd::Silent)));
        assert_eq!((bench.now - start, bench.cancelled.len()), (ACCEPT_PATIENCE, 2));

        // Y otro se queda callado a mitad.
        let mut bench = Bench::new(20_000_000, usize::MAX);
        bench.send(1);
        bench.accept();
        let start = bench.now;
        bench.run();
        assert_eq!(bench.ended, [(1, SendEnd::Silent)]);
        assert_eq!(bench.now - start, STALL_PATIENCE);
        assert!(bench.received.len() as u64 <= MAX_WINDOW);
        bench.take(Order::Cancel(1));
        assert_eq!(bench.ended.len(), 1, "cada uno termina una sola vez");
    }

    #[test]
    fn el_motivo_que_da_el_pc_llega_a_la_app() {
        let mut bench = Bench::new(10, 1);
        type Answer = fn(u32) -> BulkMsg;
        let answers: [(Answer, SendEnd); 6] = [
            (|id| BulkMsg::Refuse { id }, SendEnd::Refused),
            (|id| BulkMsg::Cancel { id }, SendEnd::Stopped),
            (|id| BulkMsg::Declined { id, why: Declined::NoSpace }, SendEnd::NoSpace),
            (|id| BulkMsg::Declined { id, why: Declined::NobodyThere }, SendEnd::NobodyThere),
            (|id| BulkMsg::Declined { id, why: Declined::CannotWrite }, SendEnd::CannotWrite),
            (|id| BulkMsg::Declined { id, why: Declined::TooMany }, SendEnd::TooMany),
        ];
        for (id, (answer, how)) in (1..).zip(answers) {
            bench.send(id);
            bench.say(answer);
            assert_eq!(bench.ended.last(), Some(&(id, how)));
        }
        // También a mitad: el disco se llenó por otra cosa.
        bench.send(9);
        bench.accept();
        bench.say(|id| BulkMsg::Declined { id, why: Declined::NoSpace });
        assert_eq!(bench.ended.last(), Some(&(9, SendEnd::NoSpace)));
        assert!(bench.cancelled.is_empty());
    }

    #[test]
    fn un_archivo_que_ya_no_se_puede_leer_no_se_da_por_bueno() {
        let mut bench = Bench::new(300_000, 10_000);
        (1..=2).for_each(|id| bench.send(id));
        bench.accept();
        bench.step();
        *bench.readable.lock() = 100_000;
        while bench.ended.is_empty() {
            assert!(bench.step());
        }
        assert_eq!(bench.ended, [(1, SendEnd::Unreadable)]);
        assert!(!bench.done);
        assert_eq!((bench.cancelled.len(), bench.offered.len()), (1, 2), "el PC lo borra y sigue el otro");
    }

    #[test]
    fn lo_que_diga_un_pc_confundido_no_hace_dano() {
        let mut bench = Bench::new(1_000_000, 100_000);
        bench.send(1);
        let id = bench.offered[0].0;
        for msg in [
            BulkMsg::Progress { id, received: u64::MAX },
            BulkMsg::Accept { id: id + 1 },
            BulkMsg::Accept { id: PHONE_TRANSFER },
        ] {
            bench.take(Order::Answer(PC, msg));
        }
        assert!(!bench.step());
        bench.accept();
        bench.accept();
        bench.step();
        for received in [1_000_000, u64::MAX] {
            bench.say(|id| BulkMsg::Progress { id, received });
            assert!(bench.ended.is_empty(), "no puede haber recibido lo que no se envió");
        }
        // Otro PC no puede opinar sobre este envío.
        bench.take(Order::Answer(OTHER, BulkMsg::Cancel { id }));
        assert!(bench.ended.is_empty());
    }

    /// Los dos numeran lo suyo desde 1 y `Cancel` vale para los dos: el bit dice de quién es.
    #[test]
    fn lo_que_es_de_los_archivos_del_pc_se_devuelve() {
        let sending = Sending::spawn(|_| {}).unwrap();
        for msg in [
            BulkMsg::Offer { id: 1, name: "a".into(), size: 1 },
            BulkMsg::Chunk { id: 1, offset: 0, data: vec![1] },
            BulkMsg::Done { id: 1 },
            BulkMsg::Cancel { id: 1 },
            BulkMsg::Offer { id: PHONE_TRANSFER | 1, name: "a".into(), size: 1 },
            BulkMsg::OfferApp { id: 1, version: "0.5.0".into(), size: 1 },
        ] {
            assert_eq!(sending.answer(PC, msg.clone()), Some(msg));
        }
        let id = PHONE_TRANSFER | 1;
        for msg in [
            BulkMsg::Accept { id },
            BulkMsg::Refuse { id },
            BulkMsg::Progress { id, received: 1 },
            BulkMsg::Declined { id, why: Declined::NoSpace },
            BulkMsg::Cancel { id },
        ] {
            assert_eq!(sending.answer(PC, msg), None);
        }
    }

    /// El hilo de verdad: lee sin que nadie se lo pida, y entre trozo y trozo atiende.
    #[test]
    fn el_hilo_lee_solo_y_se_le_puede_cancelar_a_mitad() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let sending = Sending::spawn(move |effect| drop(tx.send(effect))).unwrap();
        sending.connected(PC);
        let endless = || Outgoing { name: "a".into(), size: u64::MAX, source: Box::new(|_, _| Ok(())) };
        sending.file(PC, 1, endless());
        let next = || rx.recv_timeout(Duration::from_secs(5)).expect("no contestó");
        let Effect::Send(PC, BulkMsg::Offer { id, .. }) = next() else { panic!("falta la oferta") };
        assert_eq!(sending.answer(PC, BulkMsg::Accept { id }), None);
        assert!(matches!(next(), Effect::Event(SendEvent::Progress { id: 1, sent: 0, .. })));
        for i in 0..WINDOW / CHUNK {
            let Effect::Send(PC, BulkMsg::Chunk { offset, .. }) = next() else {
                panic!("falta el trozo {i}")
            };
            assert_eq!(offset, i * CHUNK);
        }
        sending.cancel(1);
        assert!(matches!(next(), Effect::Send(PC, BulkMsg::Cancel { id: withdrawn }) if withdrawn == id));
        assert!(matches!(next(), Effect::Event(SendEvent::Ended { id: 1, how: SendEnd::Cancelled, .. })));
    }
}
