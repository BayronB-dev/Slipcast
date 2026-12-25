//! Archivos que envía el PC. Se escriben en un hilo aparte, porque el almacenamiento de un
//! celular puede tardar, y nada de lo que diga el otro lado se da por bueno: ni el
//! tamaño, ni las posiciones, ni el nombre.

use crate::contract::EventJson;
use crossbeam_channel::{Receiver, Sender};
use mirror_proto::session::BulkMsg;
use mirror_proto::DeviceId;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Se confirma cada tanto, y siempre al quedarse sin nada que escribir: si no, quien
/// envía con una ventana más corta esperaría para siempre.
const CONFIRM_BYTES: u64 = 256 * 1024;
const PROGRESS: Duration = Duration::from_millis(200);
/// Lo que puede esperar a escribirse. Quien respeta las confirmaciones nunca llega.
const MAX_QUEUED: usize = 64 * 1024 * 1024;
/// Ofertas y descargas a la vez de un mismo equipo.
const MAX_TRANSFERS: usize = 256;
/// Lo que puede medir la app, con mucho margen.
const MAX_APP: u64 = 512 * 1024 * 1024;
const MAX_NAME: usize = 200;

pub type Target = Box<dyn Write + Send>;

enum Order {
    Bulk(DeviceId, BulkMsg),
    /// Se acumuló demasiado sin escribir.
    Flooded(DeviceId, u32),
    /// La app se la va a pedir a ese PC.
    WantApp(DeviceId),
    Accept(DeviceId, u32, Target),
    Refuse(DeviceId, u32),
    Cancel(DeviceId, u32),
    Gone(DeviceId),
}

pub enum Effect {
    Send(DeviceId, BulkMsg),
    Event(EventJson),
}

/// Extremo que usan el hilo de red y la app. Ninguna llamada bloquea.
#[derive(Clone)]
pub struct Files {
    orders: Sender<Order>,
    queued: Arc<AtomicUsize>,
}

impl Files {
    pub fn spawn(emit: impl FnMut(Effect) + Send + 'static) -> std::io::Result<Self> {
        let (orders, inbox) = crossbeam_channel::unbounded();
        let queued = Arc::new(AtomicUsize::new(0));
        let shared = queued.clone();
        let thread = std::thread::Builder::new().name("mirror-archivos".into());
        thread.spawn(move || serve(inbox, &shared, emit))?;
        Ok(Self { orders, queued })
    }

    pub fn receive(&self, peer: DeviceId, msg: BulkMsg) {
        let order = match &msg {
            BulkMsg::Chunk { id, data, .. } => {
                if self.queued.load(Ordering::Relaxed) + data.len() > MAX_QUEUED {
                    Order::Flooded(peer, *id)
                } else {
                    self.queued.fetch_add(data.len(), Ordering::Relaxed);
                    Order::Bulk(peer, msg)
                }
            }
            _ => Order::Bulk(peer, msg),
        };
        self.send(order);
    }

    /// Antes de pedirle a ese PC la app que lleva: la que nadie pidió se rechaza.
    pub fn want_app(&self, peer: DeviceId) {
        self.send(Order::WantApp(peer));
    }

    pub fn accept(&self, peer: DeviceId, id: u32, target: Target) {
        self.send(Order::Accept(peer, id, target));
    }

    pub fn refuse(&self, peer: DeviceId, id: u32) {
        self.send(Order::Refuse(peer, id));
    }

    pub fn cancel(&self, peer: DeviceId, id: u32) {
        self.send(Order::Cancel(peer, id));
    }

    /// Terminó la sesión: lo que estuviera a medias ya no va a llegar.
    pub fn gone(&self, peer: DeviceId) {
        self.send(Order::Gone(peer));
    }

    fn send(&self, order: Order) {
        let _ = self.orders.send(order);
    }
}

fn serve(inbox: Receiver<Order>, queued: &AtomicUsize, mut emit: impl FnMut(Effect)) {
    let mut desk = Desk::default();
    while let Ok(order) = inbox.recv() {
        match order {
            Order::Bulk(peer, BulkMsg::Offer { id, name, size }) => desk.offer(peer, id, &name, size),
            Order::Bulk(peer, BulkMsg::Chunk { id, offset, data }) => {
                desk.chunk(peer, id, offset, &data);
                queued.fetch_sub(data.len(), Ordering::Relaxed);
            }
            Order::Bulk(peer, BulkMsg::Done { id }) => desk.done(peer, id),
            Order::Bulk(peer, BulkMsg::Cancel { id }) => desk.close(peer, id, false),
            // Son respuestas a archivos enviados, y el celular no envía.
            Order::Bulk(_, BulkMsg::Accept { .. } | BulkMsg::Refuse { .. } | BulkMsg::Progress { .. }) => {}
            Order::Bulk(peer, BulkMsg::OfferApp { id, version, size }) => {
                desk.offer_app(peer, id, version, size);
            }
            // Es para un PC.
            Order::Bulk(_, BulkMsg::WantApp) => {}
            Order::WantApp(peer) => desk.want_app(peer),
            Order::Flooded(peer, id) => desk.abort(peer, id, "llegan más datos de los que se pueden guardar"),
            Order::Accept(peer, id, target) => desk.accept(peer, id, target),
            Order::Refuse(peer, id) => desk.refuse(peer, id),
            Order::Cancel(peer, id) => desk.abort(peer, id, "cancelado aquí"),
            Order::Gone(peer) => desk.gone(peer),
        }
        if inbox.is_empty() {
            desk.confirm_all();
        }
        desk.effects.drain(..).for_each(&mut emit);
    }
}

struct Transfer {
    size: u64,
    /// `None` hasta que la app lo acepta.
    target: Option<Target>,
    received: u64,
    confirmed: u64,
    reported: Option<Instant>,
}

#[derive(Default)]
struct Desk {
    transfers: HashMap<(DeviceId, u32), Transfer>,
    /// Los PC a los que se les pidió la app y aún no la han ofrecido.
    asked: HashSet<DeviceId>,
    effects: Vec<Effect>,
}

impl Desk {
    fn offer(&mut self, peer: DeviceId, id: u32, name: &str, size: u64) {
        if self.expect(peer, id, size) {
            self.event(EventJson::FileOffer { peer, id, name: safe_name(name), size });
        }
    }

    fn want_app(&mut self, peer: DeviceId) {
        self.asked.insert(peer);
    }

    /// La que nadie pidió se rechaza, y cada petición vale para una.
    fn offer_app(&mut self, peer: DeviceId, id: u32, version: String, size: u64) {
        if !self.asked.remove(&peer) || size > MAX_APP {
            self.effects.push(Effect::Send(peer, BulkMsg::Refuse { id }));
        } else if self.expect(peer, id, size) {
            self.event(EventJson::AppOffer { peer, id, version, size });
        }
    }

    /// Apunta lo que ofrece ese equipo, hasta que la app decida. Falso si ya hay demasiado y se rechazó.
    fn expect(&mut self, peer: DeviceId, id: u32, size: u64) -> bool {
        // El mismo número otra vez: el envío anterior quedó abandonado.
        self.close(peer, id, false);
        if self.transfers.keys().filter(|(owner, _)| *owner == peer).count() >= MAX_TRANSFERS {
            self.effects.push(Effect::Send(peer, BulkMsg::Refuse { id }));
            return false;
        }
        let transfer = Transfer { size, target: None, received: 0, confirmed: 0, reported: None };
        self.transfers.insert((peer, id), transfer);
        true
    }

    fn accept(&mut self, peer: DeviceId, id: u32, target: Target) {
        match self.transfers.get_mut(&(peer, id)) {
            Some(transfer) if transfer.target.is_none() => {
                transfer.target = Some(target);
                self.effects.push(Effect::Send(peer, BulkMsg::Accept { id }));
            }
            Some(_) => log::warn!("el archivo {id} ya se había aceptado"),
            None => {
                // Se canceló mientras la app decidía.
                drop(target);
                self.event(EventJson::FileEnded { peer, id, ok: false });
            }
        }
    }

    fn chunk(&mut self, peer: DeviceId, id: u32, offset: u64, data: &[u8]) {
        let Some(transfer) = self.transfers.get_mut(&(peer, id)) else { return };
        let Some(target) = &mut transfer.target else {
            self.abort(peer, id, "llegaron datos sin haberlo aceptado");
            return;
        };
        // Tras una reconexión puede repetirse una parte; un hueco no tiene arreglo.
        let repeated = transfer.received.checked_sub(offset);
        let fresh = repeated.map(|n| data.get(usize::try_from(n).unwrap_or(usize::MAX)..).unwrap_or(&[]));
        let Some(fresh) = fresh else {
            self.abort(peer, id, "falta una parte");
            return;
        };
        if fresh.len() as u64 > transfer.size - transfer.received {
            self.abort(peer, id, "es más grande de lo anunciado");
            return;
        }
        if let Err(error) = target.write_all(fresh) {
            self.abort(peer, id, &error.to_string());
            return;
        }
        transfer.received += fresh.len() as u64;
        let (received, size) = (transfer.received, transfer.size);
        if received - transfer.confirmed >= CONFIRM_BYTES || received == size {
            transfer.confirmed = received;
            self.effects.push(Effect::Send(peer, BulkMsg::Progress { id, received }));
        }
        if received == size || transfer.reported.is_none_or(|at| at.elapsed() >= PROGRESS) {
            transfer.reported = Some(Instant::now());
            self.event(EventJson::FileProgress { peer, id, received, size });
        }
    }

    fn confirm_all(&mut self) {
        for ((peer, id), transfer) in &mut self.transfers {
            if transfer.confirmed < transfer.received {
                transfer.confirmed = transfer.received;
                let msg = BulkMsg::Progress { id: *id, received: transfer.received };
                self.effects.push(Effect::Send(*peer, msg));
            }
        }
    }

    fn done(&mut self, peer: DeviceId, id: u32) {
        let Some(transfer) = self.transfers.get_mut(&(peer, id)) else { return };
        let whole = transfer.received == transfer.size;
        let saved = whole && transfer.target.as_mut().is_some_and(|target| target.flush().is_ok());
        self.close(peer, id, saved);
    }

    fn refuse(&mut self, peer: DeviceId, id: u32) {
        if self.transfers.remove(&(peer, id)).is_some() {
            self.effects.push(Effect::Send(peer, BulkMsg::Refuse { id }));
        }
    }

    fn abort(&mut self, peer: DeviceId, id: u32, why: &str) {
        if self.transfers.contains_key(&(peer, id)) {
            log::warn!("el archivo {id} no se guardó: {why}");
            self.effects.push(Effect::Send(peer, BulkMsg::Cancel { id }));
            self.close(peer, id, false);
        }
    }

    /// El archivo se cierra antes de avisar: la app ya puede usarlo o borrarlo.
    fn close(&mut self, peer: DeviceId, id: u32, ok: bool) {
        if self.transfers.remove(&(peer, id)).is_some() {
            self.event(EventJson::FileEnded { peer, id, ok });
        }
    }

    fn gone(&mut self, peer: DeviceId) {
        self.asked.remove(&peer);
        let mut ids: Vec<u32> =
            self.transfers.keys().filter(|(owner, _)| *owner == peer).map(|(_, id)| *id).collect();
        ids.sort_unstable();
        ids.into_iter().for_each(|id| self.close(peer, id, false));
    }

    fn event(&mut self, event: EventJson) {
        self.effects.push(Effect::Event(event));
    }
}

/// Nombre que se puede usar tal cual como archivo: sin carpetas, sin caracteres de
/// control y sin marcas que lo muestren al revés de como es.
fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    let clean: String = last
        .chars()
        .filter(|c| !hidden(*c))
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        return "archivo".into();
    }
    if clean.len() <= MAX_NAME {
        return clean.into();
    }
    // Se recorta por el medio: la extensión dice qué es.
    let extension = clean.rsplit_once('.').map(|(_, ext)| ext).filter(|ext| ext.len() <= 16);
    let tail = extension.map(|ext| format!(".{ext}")).unwrap_or_default();
    let mut end = MAX_NAME - tail.len();
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{tail}", &clean[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use BulkMsg::*;

    const PC: DeviceId = DeviceId([1; 16]);
    const OTHER: DeviceId = DeviceId([2; 16]);

    #[derive(Clone, Default)]
    struct Disk {
        data: Arc<Mutex<Vec<u8>>>,
        capacity: Option<usize>,
        closed: Arc<Mutex<bool>>,
    }

    impl Write for Disk {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let mut disk = self.data.lock();
            if self.capacity.is_some_and(|max| disk.len() + data.len() > max) {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            // Un disco real también escribe por partes.
            let len = data.len().min(1_000);
            disk.extend(&data[..len]);
            Ok(len)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Open(Disk);

    impl Write for Open {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.write(data)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            *self.0.closed.lock() = true;
        }
    }

    impl Disk {
        fn open(&self) -> Target {
            Box::new(Open(self.clone()))
        }
    }

    fn sent(desk: &mut Desk) -> (Vec<BulkMsg>, Vec<EventJson>) {
        let (mut messages, mut events) = (Vec::new(), Vec::new());
        for effect in desk.effects.drain(..) {
            match effect {
                Effect::Send(peer, msg) => {
                    assert_eq!(peer, PC);
                    messages.push(msg);
                }
                Effect::Event(event) => events.push(event),
            }
        }
        (messages, events)
    }

    fn ended(ok: bool) -> EventJson {
        EventJson::FileEnded { peer: PC, id: 7, ok }
    }

    /// Oferta aceptada, lista para recibir datos.
    fn accepted(size: u64, disk: &Disk) -> Desk {
        let mut desk = Desk::default();
        desk.offer(PC, 7, "foto.jpg", size);
        let (messages, events) = sent(&mut desk);
        assert!(messages.is_empty(), "nada se acepta solo");
        assert_eq!(events, [EventJson::FileOffer { peer: PC, id: 7, name: "foto.jpg".into(), size }]);
        desk.accept(PC, 7, disk.open());
        assert_eq!(sent(&mut desk).0, [Accept { id: 7 }]);
        desk
    }

    #[test]
    fn guarda_el_archivo_entero_y_lo_cierra_antes_de_avisar() {
        let disk = Disk::default();
        let content: Vec<u8> = (0..1_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut desk = accepted(content.len() as u64, &disk);
        let mut confirmed = 0;
        for (i, part) in content.chunks(60_000).enumerate() {
            desk.chunk(PC, 7, i as u64 * 60_000, part);
            for msg in sent(&mut desk).0 {
                let Progress { id: 7, received } = msg else { panic!("{msg:?}") };
                assert_eq!(received as usize, disk.data.lock().len(), "solo se confirma lo escrito");
                confirmed = received;
            }
            let written = disk.data.lock().len() as u64;
            assert!(written - confirmed < CONFIRM_BYTES, "demasiado sin confirmar");
        }
        assert_eq!(confirmed as usize, content.len());
        assert!(!*disk.closed.lock());
        desk.done(PC, 7);
        assert!(*disk.closed.lock());
        assert_eq!(sent(&mut desk).1, [ended(true)]);
        assert_eq!(*disk.data.lock(), content);
    }

    #[test]
    fn la_app_que_nadie_pidio_se_rechaza() {
        let (seen, effects) = crossbeam_channel::unbounded();
        let files = Files::spawn(move |effect| {
            let Effect::Send(peer, msg) = effect else { panic!("no hay nada que contar a la app") };
            let _ = seen.send((peer, msg));
        });
        files.unwrap().receive(PC, OfferApp { id: 7, version: "0.5.0".into(), size: 5 });
        assert_eq!(effects.recv_timeout(Duration::from_secs(5)).unwrap(), (PC, Refuse { id: 7 }));
    }

    #[test]
    fn la_app_pedida_llega_como_un_archivo_y_solo_una_vez() {
        let disk = Disk::default();
        let mut desk = Desk::default();
        let refused = |desk: &mut Desk| assert_eq!(sent(desk), (vec![Refuse { id: 7 }], vec![]));
        desk.want_app(OTHER);
        desk.offer_app(PC, 7, "0.5.0".into(), 3);
        refused(&mut desk);

        desk.want_app(PC);
        desk.offer_app(PC, 7, "0.5.0".into(), 3);
        let offered = EventJson::AppOffer { peer: PC, id: 7, version: "0.5.0".into(), size: 3 };
        assert_eq!(sent(&mut desk), (vec![], vec![offered]), "decide la app");
        desk.accept(PC, 7, disk.open());
        desk.chunk(PC, 7, 0, &[1, 2, 3]);
        desk.done(PC, 7);
        assert_eq!(sent(&mut desk).1.last(), Some(&ended(true)));
        assert_eq!(*disk.data.lock(), [1, 2, 3]);

        desk.offer_app(PC, 7, "0.5.0".into(), 3);
        refused(&mut desk);
        // Lo que se pidió en una conexión no vale en la siguiente.
        desk.want_app(PC);
        desk.gone(PC);
        desk.offer_app(PC, 7, "0.5.0".into(), 3);
        refused(&mut desk);
        // Ninguna app mide eso, y a Kotlin ni siquiera le cabe el número.
        desk.want_app(PC);
        desk.offer_app(PC, 7, "0.5.0".into(), u64::MAX);
        refused(&mut desk);
    }

    #[test]
    fn no_se_fia_de_tamanos_ni_posiciones() {
        // (desplazamiento, bytes) tras los 10 primeros de un archivo de 20.
        for (offset, len) in [(11, 1), (10, 11), (u64::MAX, 5), (0, 21)] {
            let disk = Disk::default();
            let mut desk = accepted(20, &disk);
            desk.chunk(PC, 7, 0, &[1; 10]);
            sent(&mut desk);
            desk.chunk(PC, 7, offset, &vec![2; len]);
            assert_eq!(sent(&mut desk), (vec![Cancel { id: 7 }], vec![ended(false)]), "{offset} + {len}");
            assert!(*disk.closed.lock());
            assert_eq!(disk.data.lock().len(), 10);
            // Lo que siga llegando de ese envío se ignora.
            desk.chunk(PC, 7, 10, &[1; 10]);
            desk.done(PC, 7);
            assert_eq!(sent(&mut desk), (vec![], vec![]));
        }
    }

    #[test]
    fn lo_repetido_tras_reconectar_no_se_escribe_dos_veces() {
        let disk = Disk::default();
        let mut desk = accepted(10, &disk);
        desk.chunk(PC, 7, 0, &[0, 1, 2, 3, 4]);
        desk.chunk(PC, 7, 0, &[0, 1, 2]);
        desk.chunk(PC, 7, 3, &[3, 4, 5, 6, 7, 8, 9]);
        desk.done(PC, 7);
        assert_eq!(sent(&mut desk).1.last(), Some(&ended(true)));
        assert_eq!(*disk.data.lock(), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn un_archivo_incompleto_o_un_disco_lleno_no_se_dan_por_buenos() {
        let disk = Disk::default();
        let mut desk = accepted(20, &disk);
        desk.chunk(PC, 7, 0, &[1; 10]);
        desk.done(PC, 7);
        assert_eq!(sent(&mut desk).1.last(), Some(&ended(false)));

        let full = Disk { capacity: Some(5), ..Disk::default() };
        let mut desk = accepted(20, &full);
        desk.chunk(PC, 7, 0, &[1; 10]);
        assert_eq!(sent(&mut desk), (vec![Cancel { id: 7 }], vec![ended(false)]));
    }

    #[test]
    fn un_archivo_vacio_tambien_llega() {
        let disk = Disk::default();
        let mut desk = accepted(0, &disk);
        desk.done(PC, 7);
        assert_eq!(sent(&mut desk).1, [ended(true)]);
    }

    #[test]
    fn cancelar_rechazar_y_desconectar() {
        let disk = Disk::default();
        let mut desk = accepted(20, &disk);
        desk.offer(OTHER, 7, "otro", 5);
        desk.effects.clear();
        desk.abort(PC, 7, "cancelado aquí");
        assert_eq!(sent(&mut desk), (vec![Cancel { id: 7 }], vec![ended(false)]));
        assert_eq!(desk.transfers.len(), 1, "el del otro equipo sigue");
        desk.gone(OTHER);
        desk.effects.clear();

        // Cancelado por el PC antes de que la app decidiera.
        desk.offer(PC, 7, "a", 5);
        desk.close(PC, 7, false);
        sent(&mut desk);
        let late = Disk::default();
        desk.accept(PC, 7, late.open());
        assert_eq!(sent(&mut desk), (vec![], vec![ended(false)]));
        assert!(*late.closed.lock());

        desk.offer(PC, 7, "a", 5);
        sent(&mut desk);
        desk.refuse(PC, 7);
        assert_eq!(sent(&mut desk), (vec![Refuse { id: 7 }], vec![]));
        // Datos sin permiso.
        desk.offer(PC, 7, "a", 5);
        sent(&mut desk);
        desk.chunk(PC, 7, 0, &[1]);
        assert_eq!(sent(&mut desk), (vec![Cancel { id: 7 }], vec![ended(false)]));
    }

    #[test]
    fn demasiadas_ofertas_se_rechazan() {
        let mut desk = Desk::default();
        for id in 0..MAX_TRANSFERS as u32 + 3 {
            desk.offer(PC, id, "a", 1);
        }
        assert_eq!(sent(&mut desk).0.len(), 3);
    }

    #[test]
    fn los_nombres_no_pueden_salir_de_su_carpeta_ni_enganar() {
        for (name, expected) in [
            ("foto año.jpg", "foto año.jpg"),
            ("../../data/app.apk", "app.apk"),
            (r"C:\Windows\..\x.txt", "x.txt"),
            ("a\0b\n.txt", "ab.txt"),
            ("factura\u{202E}gpj.apk", "facturagpj.apk"),
            ("que?.txt", "que_.txt"),
            ("..", "archivo"),
            ("carpeta/", "archivo"),
            ("", "archivo"),
            (".oculto", "oculto"),
        ] {
            assert_eq!(safe_name(name), expected, "{name:?}");
        }
        let long = safe_name(&format!("{}.jpeg", "ñ".repeat(500)));
        assert!(long.len() <= MAX_NAME && long.ends_with("ñ.jpeg"), "{long}");
        assert!(safe_name(&"x".repeat(5_000)).len() <= MAX_NAME);
    }

    /// Quien envía con una ventana corta espera la confirmación para seguir.
    #[test]
    fn confirma_todo_al_quedarse_sin_nada_que_escribir() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let files = Files::spawn(move |effect| drop(tx.send(effect))).unwrap();
        let disk = Disk::default();
        let busy = disk.data.lock();
        files.receive(PC, Offer { id: 7, name: "a".into(), size: 1_000 });
        files.accept(PC, 7, disk.open());
        files.receive(PC, Chunk { id: 7, offset: 0, data: vec![0; 10] });
        // Detrás del último trozo puede venir otra cosa.
        files.receive(OTHER, Offer { id: 8, name: "b".into(), size: 1 });
        drop(busy);
        let confirmed = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(1)).ok())
            .any(|effect| matches!(effect, Effect::Send(PC, Progress { id: 7, received: 10 })));
        assert!(confirmed);
    }

    #[test]
    fn el_hilo_atiende_en_orden_y_frena_a_quien_inunda() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let files = Files::spawn(move |effect| drop(tx.send(effect))).unwrap();
        let disk = Disk::default();
        // Con el disco bloqueado, todo se queda esperando.
        let busy = disk.data.lock();
        files.receive(PC, Offer { id: 7, name: "grande".into(), size: u64::MAX });
        files.accept(PC, 7, disk.open());
        for i in 0..70u64 {
            files.receive(PC, Chunk { id: 7, offset: i << 20, data: vec![0; 1 << 20] });
        }
        assert!(files.queued.load(Ordering::Relaxed) <= MAX_QUEUED);
        drop(busy);
        let mut last = None;
        while let Ok(effect) = rx.recv_timeout(Duration::from_millis(500)) {
            if let Effect::Event(event) = effect {
                last = Some(event);
            }
        }
        assert_eq!(last, Some(ended(false)));
        assert_eq!(files.queued.load(Ordering::Relaxed), 0);
    }
}
