//! Archivos hacia el celular, y la app que lleva este PC cuando un celular la pide.
//!
//! El servicio corre como SYSTEM y podría leer cualquier cosa: el archivo se abre con la
//! identidad de quien lo pidió, y a partir de ahí solo se usa lo ya abierto. La app es suya, y
//! es lo único que un celular puede pedir.

use super::orders::{Input, Orders, Output, UiId};
use crate::ipc::Pipe;
use crate::win::reason;
use crossbeam_channel::{unbounded, Sender};
use mirror_core::Command;
use mirror_proto::ipc::UiEvent;
use mirror_proto::language::{both, Both};
use mirror_proto::session::BulkMsg;
use mirror_proto::{say, DeviceId, Language};
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_LOCK_VIOLATION, ERROR_NETNAME_DELETED,
    ERROR_NETWORK_UNREACHABLE, ERROR_NOT_READY, ERROR_SHARING_VIOLATION, WIN32_ERROR,
};

const CHUNK: u32 = 64 * 1024;
/// Lo que puede haber en camino sin que el celular lo confirme.
const WINDOW: u64 = 1024 * 1024;
const MAX_WINDOW: u64 = 8 * 1024 * 1024;
/// Si el celular confirma en pasos mayores que la ventana, hay que ampliarla.
const WIDEN_AFTER: Duration = Duration::from_secs(1);
const TELL_EVERY: Duration = Duration::from_millis(100);
/// Puede haber que aceptarlo a mano en el celular.
const ACCEPT_PATIENCE: Duration = Duration::from_secs(120);
const STALL_PATIENCE: Duration = Duration::from_secs(45);

/// Lo que cuenta el hilo que lee el archivo.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    Opened {
        size: u64,
    },
    Data {
        piece: Piece,
        data: Vec<u8>,
    },
    /// Por qué no se pudo leer.
    Failed(Both),
}

impl News {
    pub fn failed(error: &io::Error) -> Self {
        Self::Failed(explain(error))
    }
}

/// Trozo que hay que leer, y para qué oferta: si se vuelve a empezar, los que se
/// pidieron antes ya no sirven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub offer: u32,
    pub offset: u64,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// El archivo se está abriendo.
    Opening,
    /// Espera su turno o a que haya conexión.
    Waiting,
    /// El celular todavía no contestó a la oferta.
    Offered,
    Sending,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    /// Lo pidió esa ventana, que lo ve avanzar y lo lee en ese idioma.
    File { ui: UiId, language: Language, name: String },
    /// La app de esta versión. Quien la pidió, y quien lo cuenta, es el celular.
    App { version: String },
}

struct Transfer {
    id: u32,
    /// Con el que lo conoce el celular. Cambia si hay que volver a empezar.
    offer: u32,
    what: What,
    peer: DeviceId,
    size: u64,
    stage: Stage,
    /// Hasta dónde se pidió leer, se envió y confirmó el celular.
    asked: u64,
    sent: u64,
    confirmed: u64,
    window: u64,
    moved_at: Instant,
    told_at: Option<Instant>,
}

/// Los envíos en curso. A cada celular le llegan de uno en uno.
#[derive(Default)]
pub struct Transfers {
    last_id: u32,
    last_offer: u32,
    list: Vec<Transfer>,
}

impl Transfers {
    /// El de algo nuevo que se cuenta a las ventanas. Lo que llega de los celulares lleva la misma cuenta: las ventanas
    /// solo los distinguen por él, y cancelan los dos igual.
    pub fn number(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// `asker`: la ventana que lo pide, y su idioma.
    pub fn request(
        &mut self,
        asker: (UiId, Language),
        peer: DeviceId,
        path: String,
        now: Instant,
        out: &mut Orders,
    ) {
        let (ui, language) = asker;
        let transfer = self.add(What::File { ui, language, name: name_of(Path::new(&path)) }, peer, now);
        out.push(Output::OpenFile { transfer, ui, path });
    }

    /// Un celular quiere la app que lleva este PC, que es de esta versión. Si ya le está llegando, sobra pedirla
    /// otra vez.
    pub fn want_app(&mut self, peer: DeviceId, version: &str, now: Instant, out: &mut Orders) {
        let coming = |transfer: &Transfer| transfer.peer == peer && transfer.is_app();
        if !self.list.iter().any(coming) {
            let transfer = self.add(What::App { version: version.into() }, peer, now);
            out.push(Output::OpenApp { transfer });
        }
    }

    fn add(&mut self, what: What, peer: DeviceId, now: Instant) -> u32 {
        let id = self.number();
        self.list.push(Transfer {
            id,
            offer: 0,
            what,
            peer,
            size: 0,
            stage: Stage::Opening,
            asked: 0,
            sent: 0,
            confirmed: 0,
            window: WINDOW,
            moved_at: now,
            told_at: None,
        });
        id
    }

    /// Para qué celular es un envío.
    pub fn peer(&self, id: u32) -> Option<DeviceId> {
        self.list.iter().find(|transfer| transfer.id == id).map(|transfer| transfer.peer)
    }

    /// Para qué celular es alguno de los que hay.
    pub fn any_peer(&self) -> Option<DeviceId> {
        self.list.first().map(|transfer| transfer.peer)
    }

    /// Si alguien de este PC le está enviando algo, en marcha o esperando.
    pub fn sending(&self, peer: DeviceId) -> bool {
        self.list.iter().any(|transfer| transfer.peer == peer && !transfer.is_app())
    }

    /// Si hay algo para este celular, en marcha o esperando.
    pub fn busy(&self, peer: DeviceId) -> bool {
        self.list.iter().any(|transfer| transfer.peer == peer)
    }

    /// `connected`: si ahora mismo se puede hablar con el celular de este envío.
    pub fn news(&mut self, id: u32, news: News, connected: bool, now: Instant, out: &mut Orders) {
        let Some(at) = self.list.iter().position(|transfer| transfer.id == id) else { return };
        let transfer = &mut self.list[at];
        match news {
            News::Opened { size } => {
                transfer.size = size;
                transfer.stage = Stage::Waiting;
                transfer.moved_at = now;
                transfer.tell(false, now, out);
                if connected {
                    let peer = transfer.peer;
                    self.next(peer, now, out);
                }
            }
            News::Data { piece: Piece { offer, offset, .. }, data } => {
                if transfer.stage != Stage::Sending || offer != transfer.offer {
                    return;
                }
                transfer.sent = offset + data.len() as u64;
                let (id, peer) = (offer, transfer.peer);
                out.core(Command::Bulk { peer, msg: BulkMsg::Chunk { id, offset, data } });
                if transfer.sent == transfer.size {
                    out.core(Command::Bulk { peer, msg: BulkMsg::Done { id } });
                }
            }
            News::Failed(reason) => {
                match &transfer.what {
                    What::File { ui, language, name } => {
                        let reason = reason.text(*language);
                        let text = say!(
                            language,
                            "No se pudo enviar «{name}»: {reason}.",
                            "Couldn't send “{name}”: {reason}."
                        );
                        out.ui(*ui, UiEvent::Error { text });
                    }
                    // Quien la espera se cansa solo: no hay forma de decirle que no.
                    What::App { .. } => log::warn!("no se le pudo dar la app a un celular: {reason}"),
                }
                self.fail(at, now, out);
            }
        }
    }

    /// Lo que dice el celular de los archivos que le envía este PC. De los suyos se ocupa [`super::arrivals`].
    pub fn message(&mut self, peer: DeviceId, msg: BulkMsg, now: Instant, out: &mut Orders) {
        let id = match msg {
            // Un celular numera lo suyo de otra manera. Con un número de este lado no se sabría de cuál se habla.
            BulkMsg::Offer { id, .. } | BulkMsg::OfferApp { id, .. } | BulkMsg::Text { id, .. } => {
                return out.core(Command::Bulk { peer, msg: BulkMsg::Refuse { id } });
            }
            // Quien sabe qué versión hay que darle es el estado central: ver `want_app`.
            BulkMsg::WantApp => return,
            // Solo lo dice un PC.
            BulkMsg::Declined { .. } => return,
            BulkMsg::Accept { id }
            | BulkMsg::Refuse { id }
            | BulkMsg::Chunk { id, .. }
            | BulkMsg::Progress { id, .. }
            | BulkMsg::Done { id }
            | BulkMsg::Cancel { id } => id,
        };
        let ours = |transfer: &Transfer| transfer.peer == peer && transfer.offer == id && id != 0;
        let Some(at) = self.list.iter().position(ours) else { return };
        let transfer = &mut self.list[at];
        match msg {
            BulkMsg::Accept { .. } if transfer.stage == Stage::Offered => {
                transfer.stage = Stage::Sending;
                transfer.moved_at = now;
                if transfer.size == 0 {
                    out.core(Command::Bulk { peer, msg: BulkMsg::Done { id } });
                    self.finish(at, now, out);
                } else {
                    transfer.read_more(out);
                }
            }
            BulkMsg::Progress { received, .. } if transfer.stage == Stage::Sending => {
                transfer.confirmed = received.clamp(transfer.confirmed, transfer.sent);
                transfer.moved_at = now;
                if transfer.confirmed == transfer.size {
                    return self.finish(at, now, out);
                }
                transfer.read_more(out);
                if transfer.told_at.is_none_or(|told| now >= told + TELL_EVERY) {
                    transfer.tell(false, now, out);
                }
            }
            BulkMsg::Refuse { .. } | BulkMsg::Cancel { .. } => self.fail(at, now, out),
            _ => {}
        }
    }

    /// Hay conexión nueva: lo que iba en la anterior se perdió, así que se vuelve a ofrecer.
    pub fn connected(&mut self, peer: DeviceId, now: Instant, out: &mut Orders) {
        for transfer in self.list.iter_mut().filter(|t| t.peer == peer && t.stage != Stage::Opening) {
            if transfer.stage != Stage::Waiting {
                // Puede ser la misma conexión de antes: que no guarde lo que tenía a medias.
                out.core(Command::Bulk { peer, msg: BulkMsg::Cancel { id: transfer.offer } });
                transfer.stage = Stage::Waiting;
            }
        }
        self.next(peer, now, out);
    }

    pub fn disconnected(&mut self, peer: DeviceId, now: Instant, out: &mut Orders) {
        while let Some(at) = self.list.iter().position(|transfer| transfer.peer == peer) {
            self.fail(at, now, out);
        }
    }

    pub fn cancel(&mut self, id: u32, now: Instant, out: &mut Orders) {
        let Some(at) = self.list.iter().position(|transfer| transfer.id == id) else { return };
        let transfer = &self.list[at];
        if matches!(transfer.stage, Stage::Offered | Stage::Sending) {
            let msg = BulkMsg::Cancel { id: transfer.offer };
            out.core(Command::Bulk { peer: transfer.peer, msg });
        }
        self.fail(at, now, out);
    }

    /// Lo que depende del tiempo.
    pub fn review(&mut self, now: Instant, out: &mut Orders) {
        while let Some(at) = self.list.iter().position(|t| t.expiry().is_some_and(|due| due <= now)) {
            let transfer = &self.list[at];
            if transfer.stage != Stage::Waiting {
                let msg = BulkMsg::Cancel { id: transfer.offer };
                out.core(Command::Bulk { peer: transfer.peer, msg });
            }
            self.fail(at, now, out);
        }
        for transfer in &mut self.list {
            if transfer.widening().is_some_and(|due| due <= now) {
                transfer.window *= 2;
                transfer.read_more(out);
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.list.iter().flat_map(|transfer| [transfer.expiry(), transfer.widening()]).flatten().min()
    }

    /// Ofrece el siguiente si no hay otro en marcha.
    fn next(&mut self, peer: DeviceId, now: Instant, out: &mut Orders) {
        let mut ours = self.list.iter_mut().filter(|transfer| transfer.peer == peer);
        if ours.by_ref().any(|transfer| matches!(transfer.stage, Stage::Offered | Stage::Sending)) {
            return;
        }
        let waiting = |transfer: &&mut Transfer| transfer.peer == peer && transfer.stage == Stage::Waiting;
        let Some(transfer) = self.list.iter_mut().find(waiting) else { return };
        self.last_offer += 1;
        transfer.offer = self.last_offer;
        transfer.stage = Stage::Offered;
        transfer.moved_at = now;
        (transfer.asked, transfer.sent, transfer.confirmed) = (0, 0, 0);
        transfer.window = WINDOW;
        let (id, size) = (transfer.offer, transfer.size);
        let msg = match transfer.what.clone() {
            What::File { name, .. } => BulkMsg::Offer { id, name, size },
            What::App { version } => BulkMsg::OfferApp { id, version, size },
        };
        out.core(Command::Bulk { peer, msg });
    }

    fn finish(&mut self, at: usize, now: Instant, out: &mut Orders) {
        let mut transfer = self.list.remove(at);
        transfer.confirmed = transfer.size;
        transfer.tell(false, now, out);
        out.push(Output::CloseFile { transfer: transfer.id });
        self.next(transfer.peer, now, out);
    }

    fn fail(&mut self, at: usize, now: Instant, out: &mut Orders) {
        let mut transfer = self.list.remove(at);
        transfer.tell(true, now, out);
        out.push(Output::CloseFile { transfer: transfer.id });
        self.next(transfer.peer, now, out);
    }
}

impl Transfer {
    fn is_app(&self) -> bool {
        matches!(self.what, What::App { .. })
    }

    fn read_more(&mut self, out: &mut Orders) {
        while self.asked < self.size && self.asked + u64::from(CHUNK) <= self.confirmed + self.window {
            let len = (self.size - self.asked).min(CHUNK.into()) as u32;
            let piece = Piece { offer: self.offer, offset: self.asked, len };
            out.push(Output::ReadFile { transfer: self.id, piece });
            self.asked += u64::from(len);
        }
    }

    /// Cuándo darlo por perdido.
    fn expiry(&self) -> Option<Instant> {
        match self.stage {
            // Los plazos de abrir y de conectar los llevan otros.
            Stage::Opening | Stage::Waiting => None,
            Stage::Offered => Some(self.moved_at + ACCEPT_PATIENCE),
            Stage::Sending => Some(self.moved_at + STALL_PATIENCE),
        }
    }

    fn widening(&self) -> Option<Instant> {
        let stuck = self.stage == Stage::Sending && self.asked < self.size && self.window < MAX_WINDOW;
        stuck.then(|| self.moved_at + WIDEN_AFTER * (self.window / WINDOW) as u32)
    }

    fn tell(&mut self, failed: bool, now: Instant, out: &mut Orders) {
        self.told_at = Some(now);
        let What::File { ui, name, .. } = &self.what else { return };
        let event = UiEvent::FileProgress {
            transfer: self.id,
            id: self.peer,
            name: name.clone(),
            sent: self.confirmed,
            size: self.size,
            failed,
            incoming: false,
        };
        out.ui(*ui, event);
    }
}

/// Abre el archivo con la identidad de quien está al otro lado de `client` y lee lo que
/// se le pida. Termina al soltar lo devuelto.
pub fn open(
    transfer: u32,
    path: String,
    client: Arc<Pipe>,
    news: Sender<Input>,
) -> io::Result<Sender<Piece>> {
    let open = move || client.as_client(|| open_regular(Path::new(&path))).and_then(|opened| opened);
    serve(transfer, open, news)
}

/// Lo mismo con un archivo de Slipcast, sin la identidad de nadie.
pub fn open_own(transfer: u32, path: PathBuf, news: Sender<Input>) -> io::Result<Sender<Piece>> {
    serve(transfer, move || open_regular(&path), news)
}

fn serve(
    transfer: u32,
    open: impl FnOnce() -> io::Result<(File, u64)> + Send + 'static,
    news: Sender<Input>,
) -> io::Result<Sender<Piece>> {
    let (wanted, orders) = unbounded::<Piece>();
    // En su propio hilo: una carpeta de red apagada puede tardar medio minuto en fallar,
    // y la identidad ajena no debe rozar a ningún otro.
    std::thread::Builder::new().name("archivo".into()).spawn(move || {
        let tell = |item: News| _ = news.send(Input::File { transfer, news: item });
        let file = match open() {
            Ok((file, size)) => {
                tell(News::Opened { size });
                file
            }
            Err(error) => return tell(News::failed(&error)),
        };
        for piece in orders {
            let mut data = vec![0; piece.len as usize];
            match read_exact_at(&file, &mut data, piece.offset) {
                Ok(()) => tell(News::Data { piece, data }),
                Err(error) => return tell(News::failed(&error)),
            }
        }
    })?;
    Ok(wanted)
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn open_regular(path: &Path) -> io::Result<(File, u64)> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, both("no es un archivo", "it isn't a file")));
    }
    Ok((file, metadata.len()))
}

fn read_exact_at(file: &File, mut data: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !data.is_empty() {
        let read = file.seek_read(data, offset)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                both("el archivo cambió mientras se enviaba", "the file changed while it was being sent"),
            ));
        }
        offset += read as u64;
        data = &mut data[read..];
    }
    Ok(())
}

/// Lo que sigue a «No se pudo enviar «playa.jpg»:». Lo que la persona puede arreglar se dice con palabras.
fn explain(error: &io::Error) -> Both {
    match error.raw_os_error().map(|code| WIN32_ERROR(code as u32)) {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => {
            return both("lo está usando otro programa", "another program is using it");
        }
        // Sacaron la memoria USB, o el equipo que comparte la carpeta está apagado.
        Some(
            ERROR_NOT_READY
            | ERROR_BAD_NETPATH
            | ERROR_BAD_NET_NAME
            | ERROR_NETNAME_DELETED
            | ERROR_NETWORK_UNREACHABLE,
        ) => {
            return both(
                "no se puede llegar a la unidad o a la carpeta de red donde está",
                "the drive or network folder it's in can't be reached",
            );
        }
        _ => {}
    }
    match error.kind() {
        io::ErrorKind::NotFound => both("no existe", "it doesn't exist"),
        io::ErrorKind::PermissionDenied => {
            both("no tienes permiso para leerlo", "you don't have permission to read it")
        }
        _ if error.raw_os_error().is_some() => {
            let number = reason(error);
            both(
                format!("Windows no pudo leerlo ({number})"),
                format!("Windows couldn't read it ({number:+})"),
            )
        }
        _ => reason(error),
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::store::tests::Folder;
    use super::*;
    use crate::ipc::{random_name, Access, Listener};
    use crossbeam_channel::Receiver;
    use mirror_proto::ipc::UiRequest;
    use std::collections::VecDeque;

    const UI: UiId = 7;
    const PHONE: DeviceId = DeviceId([1; 16]);

    /// Un celular que guarda lo que recibe y confirma cada tantos bytes.
    struct Bench {
        transfers: Transfers,
        now: Instant,
        content: Vec<u8>,
        /// Pedidos de lectura que el disco aún no atendió.
        reads: VecDeque<(u32, Piece)>,
        offered: Vec<(u32, String, u64)>,
        received: Vec<u8>,
        completed: Vec<Vec<u8>>,
        confirm_every: usize,
        confirmed: usize,
        done: bool,
        cancelled: Vec<u32>,
        told: Vec<(u32, u64, bool)>,
        errors: Vec<String>,
        max_ahead: u64,
    }

    impl Bench {
        fn new(size: usize, confirm_every: usize) -> Self {
            Self {
                transfers: Transfers::default(),
                now: Instant::now(),
                content: (0..size).map(|i| (i * 31 % 251) as u8).collect(),
                reads: VecDeque::new(),
                offered: Vec::new(),
                received: Vec::new(),
                completed: Vec::new(),
                confirm_every,
                confirmed: 0,
                done: false,
                cancelled: Vec::new(),
                told: Vec::new(),
                errors: Vec::new(),
                max_ahead: 0,
            }
        }

        fn act(&mut self, step: impl FnOnce(&mut Transfers, Instant, &mut Orders)) {
            let mut orders = Orders::default();
            step(&mut self.transfers, self.now, &mut orders);
            for output in orders.take() {
                match output {
                    Output::ReadFile { transfer, piece } => self.reads.push_back((transfer, piece)),
                    Output::Ui(UI, UiEvent::FileProgress { transfer, sent, failed, .. }) => {
                        self.told.push((transfer, sent, failed));
                    }
                    Output::Ui(UI, UiEvent::Error { text }) => self.errors.push(text),
                    Output::Core(Command::Bulk { peer: PHONE, msg }) => self.phone(msg),
                    Output::OpenFile { .. } | Output::OpenApp { .. } | Output::CloseFile { .. } => {}
                    _ => panic!("orden inesperada"),
                }
            }
        }

        fn phone(&mut self, msg: BulkMsg) {
            match msg {
                // Con la app, en lugar del nombre llega la versión.
                BulkMsg::Offer { id, name, size } | BulkMsg::OfferApp { id, version: name, size } => {
                    self.offered.push((id, name, size));
                    (self.received, self.confirmed, self.done) = (Vec::new(), 0, false);
                }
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

        fn send(&mut self) {
            self.act(|t, now, out| {
                t.request((UI, Language::Es), PHONE, r"C:\fotos\playa ñ.jpg".into(), now, out)
            });
        }

        fn opened(&mut self, id: u32, connected: bool) {
            let news = News::Opened { size: self.content.len() as u64 };
            self.act(|t, now, out| t.news(id, news, connected, now, out));
        }

        fn say(&mut self, msg: impl FnOnce(u32) -> BulkMsg) {
            let msg = msg(self.offered.last().unwrap().0);
            self.act(|t, now, out| t.message(PHONE, msg, now, out));
        }

        /// El disco lee un trozo y el celular confirma si ya le toca.
        fn step(&mut self) -> bool {
            let Some((transfer, piece)) = self.reads.pop_front() else { return false };
            let start = piece.offset as usize;
            let data = self.content[start..start + piece.len as usize].to_vec();
            self.act(|t, now, out| t.news(transfer, News::Data { piece, data }, true, now, out));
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
                let Some(due) = self.transfers.deadline() else { return };
                assert!(due > self.now, "un plazo vencido haría girar el bucle");
                self.now = due;
                self.act(|t, now, out| t.review(now, out));
            }
            panic!("no termina nunca");
        }
    }

    #[test]
    fn llega_entero_sin_adelantarse_demasiado() {
        let mut bench = Bench::new(5_000_001, 200_000);
        bench.send();
        assert!(bench.transfers.busy(PHONE));
        bench.opened(1, true);
        assert_eq!(bench.offered[0].1, "playa ñ.jpg", "el celular no ve la carpeta");
        assert!(bench.reads.is_empty(), "todavía no lo aceptó");
        bench.say(|id| BulkMsg::Accept { id });
        bench.run();
        assert!(bench.received == bench.content && bench.done);
        assert!(bench.max_ahead <= WINDOW, "{} bytes sin confirmar", bench.max_ahead);
        assert_eq!(bench.told.last(), Some(&(1, 5_000_001, false)));
        assert!(!bench.transfers.busy(PHONE));
    }

    #[test]
    fn un_celular_que_confirma_poco_no_lo_atasca() {
        let mut bench = Bench::new(20_000_000, 3_000_000);
        bench.send();
        bench.opened(1, true);
        bench.say(|id| BulkMsg::Accept { id });
        bench.run();
        assert!(bench.received == bench.content, "se quedó en {}", bench.received.len());
    }

    #[test]
    fn un_archivo_vacio_tambien_se_envia() {
        let mut bench = Bench::new(0, 1);
        bench.send();
        bench.opened(1, true);
        bench.say(|id| BulkMsg::Accept { id });
        assert!(bench.done && !bench.transfers.busy(PHONE));
        assert_eq!(bench.told.last(), Some(&(1, 0, false)));
    }

    #[test]
    fn varios_archivos_van_de_uno_en_uno() {
        let mut bench = Bench::new(300_000, 50_000);
        for id in 1..=3 {
            bench.send();
            bench.opened(id, true);
        }
        for sent in 1..=3 {
            assert_eq!(bench.offered.len(), sent);
            bench.say(|id| BulkMsg::Accept { id });
            let ended = (0..100).any(|_| bench.completed.len() == sent || !bench.step());
            assert!(ended && bench.completed.len() == sent);
        }
        assert!(!bench.transfers.busy(PHONE) && bench.completed.iter().all(|file| *file == bench.content));
    }

    #[test]
    fn si_se_corta_la_conexion_vuelve_a_empezar() {
        let mut bench = Bench::new(3_000_000, 100_000);
        bench.send();
        bench.opened(1, false);
        assert!(bench.offered.is_empty(), "sin conexión espera");
        bench.act(|t, now, out| t.connected(PHONE, now, out));
        bench.say(|id| BulkMsg::Accept { id });
        for _ in 0..10 {
            bench.step();
        }
        assert!(!bench.reads.is_empty(), "quedan lecturas de la conexión anterior");
        bench.act(|t, now, out| t.connected(PHONE, now, out));
        bench.say(|id| BulkMsg::Accept { id });
        bench.run();
        assert!(bench.received == bench.content);
        assert_eq!((bench.offered.len(), bench.cancelled.len()), (2, 1));

        bench.send();
        bench.opened(2, true);
        bench.act(|t, now, out| t.disconnected(PHONE, now, out));
        assert_eq!(bench.told.last().map(|told| told.2), Some(true));
        assert!(!bench.transfers.busy(PHONE));
    }

    #[test]
    fn cancelar_rechazar_y_callar_terminan_el_envio() {
        let mut bench = Bench::new(3_000_000, 100_000);
        bench.send();
        bench.opened(1, true);
        bench.say(|id| BulkMsg::Accept { id });
        bench.step();
        bench.act(|t, now, out| t.cancel(1, now, out));
        assert_eq!((bench.cancelled.len(), bench.told.last().unwrap().2), (1, true));

        bench.send();
        bench.opened(2, true);
        bench.say(|id| BulkMsg::Refuse { id });
        assert!(bench.told.last().unwrap().2 && !bench.transfers.busy(PHONE));

        // El celular no contesta: ni acepta ni rechaza.
        bench.send();
        bench.opened(3, true);
        bench.run();
        assert!(bench.told.last().unwrap().2 && !bench.transfers.busy(PHONE));
        assert_eq!(bench.cancelled.len(), 2);
    }

    #[test]
    fn lo_que_diga_un_celular_confundido_no_hace_dano() {
        let mut bench = Bench::new(1_000_000, 100_000);
        bench.send();
        bench.opened(1, true);
        for msg in [
            BulkMsg::Progress { id: 1, received: u64::MAX },
            BulkMsg::Accept { id: 99 },
            BulkMsg::Accept { id: 0 },
            BulkMsg::Done { id: 1 },
            BulkMsg::Chunk { id: 1, offset: u64::MAX, data: vec![1] },
        ] {
            bench.act(|t, now, out| t.message(PHONE, msg, now, out));
        }
        assert!(bench.reads.is_empty());
        bench.say(|id| BulkMsg::Accept { id });
        bench.say(|id| BulkMsg::Accept { id });
        bench.step();
        for received in [1_000_000, u64::MAX] {
            bench.say(|id| BulkMsg::Progress { id, received });
            assert!(bench.transfers.busy(PHONE), "no puede haber recibido lo que no se envió");
        }

        // Otro celular no puede opinar sobre este envío.
        let id = bench.offered[0].0;
        bench.act(|t, now, out| t.message(DeviceId([2; 16]), BulkMsg::Cancel { id }, now, out));
        assert!(bench.transfers.busy(PHONE));
    }

    /// Con los mismos topes y confirmaciones que un archivo, y sin que en el PC se vea nada.
    #[test]
    fn un_celular_se_lleva_la_app_que_pidio() {
        let mut bench = Bench::new(3_000_001, 100_000);
        let want = |t: &mut Transfers, now, out: &mut Orders| t.want_app(PHONE, "0.5.0", now, out);
        bench.act(want);
        assert!(bench.transfers.busy(PHONE) && !bench.transfers.sending(PHONE));
        bench.opened(1, true);
        assert_eq!(bench.offered, [(1, "0.5.0".to_owned(), 3_000_001)]);
        // Pedirla otra vez mientras le llega no la manda dos veces.
        bench.act(want);
        bench.say(|id| BulkMsg::Accept { id });
        bench.step();
        bench.act(want);
        bench.run();
        assert!(bench.received == bench.content && bench.done);
        assert!(bench.max_ahead <= WINDOW, "{} bytes sin confirmar", bench.max_ahead);
        assert!(!bench.transfers.busy(PHONE) && bench.told.is_empty());

        // Si no se puede leer tampoco se le cuenta a ninguna ventana, y se puede volver a pedir.
        bench.act(want);
        bench.act(|t, now, out| t.news(2, News::failed(&io::ErrorKind::NotFound.into()), true, now, out));
        assert!(!bench.transfers.busy(PHONE) && bench.errors.is_empty() && bench.told.is_empty());
        bench.act(want);
        bench.opened(3, true);
        assert_eq!(bench.offered.len(), 2);
        bench.say(|id| BulkMsg::Refuse { id });
        assert!(!bench.transfers.busy(PHONE), "la persona dijo que no");
    }

    #[test]
    fn la_app_y_los_archivos_van_en_la_misma_fila() {
        let mut bench = Bench::new(200_000, 50_000);
        bench.send();
        bench.act(|t, now, out| t.want_app(PHONE, "0.5.0", now, out));
        assert!(bench.transfers.sending(PHONE));
        (1..=2).for_each(|id| bench.opened(id, true));
        assert_eq!(bench.offered.len(), 1, "a cada celular, de uno en uno");
        bench.say(|id| BulkMsg::Accept { id });
        let ended = (0..100).any(|_| bench.completed.len() == 1 || !bench.step());
        assert!(ended && bench.offered.len() == 2);
        assert_eq!(bench.offered[1].1, "0.5.0");
        assert_eq!(bench.transfers.any_peer(), Some(PHONE));
        assert!(!bench.transfers.sending(PHONE), "lo que queda no lo envió nadie de este PC");
    }

    // --- Con archivos y tuberías de verdad ---

    /// La interfaz se conecta con la identidad que se le dé y pide un archivo.
    fn opened_by(identity: Identity, path: &Path) -> (News, Sender<Piece>, Receiver<Input>) {
        let name = random_name().unwrap();
        let mut listener = Listener::bind(&name, Access::Interactive).unwrap();
        let client = std::thread::spawn(move || {
            use std::io::Write;
            let _identity = identity.assume();
            let mut pipe = connect_as_app(&name);
            // `Subscribe` es la primera variante: un solo byte en cero.
            pipe.write_all(&[1, 0, 0, 0, 0]).unwrap();
            pipe
        });
        let server = Arc::new(listener.accept(&[], Some(Duration::from_secs(5))).unwrap().unwrap());
        let client = client.join().unwrap();
        // Windows no deja suplantar a quien todavía no ha dicho nada.
        assert_eq!(server.read::<UiRequest>(&mut Vec::new()).unwrap(), UiRequest::Subscribe);

        let (news, inbox) = unbounded();
        let wanted = open(1, path.to_string_lossy().into_owned(), server, news).unwrap();
        let first = next(&inbox);
        drop(client);
        (first, wanted, inbox)
    }

    /// Con lo mismo que pide la app: ver `desktop/src-tauri/src/pipe.rs`.
    fn connect_as_app(name: &str) -> File {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_GENERIC_READ, FILE_WRITE_DATA, SECURITY_IMPERSONATION,
        };
        std::fs::OpenOptions::new()
            .access_mode((FILE_GENERIC_READ | FILE_WRITE_DATA).0)
            .security_qos_flags(SECURITY_IMPERSONATION.0)
            .open(name)
            .unwrap()
    }

    fn next(inbox: &Receiver<Input>) -> News {
        match inbox.recv_timeout(Duration::from_secs(5)) {
            Ok(Input::File { transfer: 1, news }) => news,
            _ => panic!("no contestó"),
        }
    }

    use identity::Identity;

    #[test]
    fn se_lee_el_archivo_que_pidio_el_usuario() {
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        let path = folder.0.join("carta.txt");
        std::fs::write(&path, b"hola, mundo").unwrap();
        let (news, wanted, inbox) = opened_by(Identity::Own, &path);
        assert_eq!(news, News::Opened { size: 11 });
        let piece = Piece { offer: 1, offset: 6, len: 5 };
        wanted.send(piece).unwrap();
        assert_eq!(next(&inbox), News::Data { piece, data: b"mundo".into() });
        // El archivo se acorta mientras se envía.
        std::fs::write(&path, b"nada").unwrap();
        wanted.send(piece).unwrap();
        assert!(matches!(next(&inbox), News::Failed(_)));

        assert!(matches!(opened_by(Identity::Own, &folder.0).0, News::Failed(_)), "una carpeta no se envía");
        let missing = opened_by(Identity::Own, &folder.0.join("nada")).0;
        assert_eq!(missing, News::failed(&io::ErrorKind::NotFound.into()));
    }

    /// La frase termina en el motivo, así que tiene que leerse seguida en los dos idiomas.
    #[test]
    fn lo_que_no_se_pudo_enviar_se_cuenta_en_el_idioma_de_quien_lo_pidio() {
        let told = |language, error: io::Error| {
            let mut bench = Bench::new(1, 1);
            bench.act(|t, now, out| {
                t.request((UI, language), PHONE, r"C:\fotos\playa ñ.jpg".into(), now, out);
                t.news(1, News::failed(&error), true, now, out);
            });
            bench.errors.pop().unwrap()
        };
        let windows = io::Error::from_raw_os_error;
        for (code, spanish, english) in [
            (2, "no existe", "it doesn't exist"),
            (5, "no tienes permiso para leerlo", "you don't have permission to read it"),
            (32, "lo está usando otro programa", "another program is using it"),
            (
                53,
                "no se puede llegar a la unidad o a la carpeta de red donde está",
                "the drive or network folder it's in can't be reached",
            ),
            // Uno raro: Windows lo explicaría en su idioma, y como frase aparte.
            (1117, "Windows no pudo leerlo (error 1117)", "Windows couldn't read it (error 1117)"),
        ] {
            assert_eq!(
                told(Language::Es, windows(code)),
                format!("No se pudo enviar «playa ñ.jpg»: {spanish}.")
            );
            assert_eq!(told(Language::En, windows(code)), format!("Couldn't send “playa ñ.jpg”: {english}."));
        }
    }

    #[test]
    fn la_app_se_lee_de_donde_se_instalo() {
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        let app = folder.0.join("Slipcast.apk");
        let read = |app: &Path| {
            let (news, inbox) = unbounded();
            let wanted = open_own(1, app.into(), news).unwrap();
            (next(&inbox), wanted, inbox)
        };
        assert_eq!(read(&app).0, News::failed(&io::ErrorKind::NotFound.into()));
        std::fs::write(&app, b"apk de la 0.5.0").unwrap();
        let (opened, wanted, inbox) = read(&app);
        assert_eq!(opened, News::Opened { size: 15 });
        let piece = Piece { offer: 1, offset: 10, len: 5 };
        wanted.send(piece).unwrap();
        assert_eq!(next(&inbox), News::Data { piece, data: b"0.5.0".into() });
    }

    /// El servicio corre como SYSTEM: si abriera él, cualquiera con la interfaz podría
    /// sacar del PC los archivos de otra cuenta.
    #[test]
    fn no_se_lee_lo_que_el_usuario_no_puede() {
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        let path = folder.0.join("ajeno.txt");
        identity::write_only_for_me(&path, b"secreto");
        assert_eq!(std::fs::read(&path).unwrap(), b"secreto", "el servicio sí puede");
        assert!(matches!(opened_by(Identity::Own, &path).0, News::Opened { .. }));

        let (news, ..) = opened_by(Identity::Restricted, &path);
        assert_eq!(news, News::failed(&io::ErrorKind::PermissionDenied.into()));
        assert_eq!(std::fs::read(&path).unwrap(), b"secreto", "el servicio recupera su identidad");
    }

    /// Un usuario con menos permisos, sin tener que crear otra cuenta.
    pub mod identity {
        use crate::win::{current_user_sid, os_error, own, raw, SecurityDescriptor};
        use std::io::Write;
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use std::path::Path;
        use windows::core::HSTRING;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
        use windows::Win32::Security::*;
        use windows::Win32::Storage::FileSystem::*;
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        pub enum Identity {
            Own,
            /// La misma persona, pero su cuenta ya no le sirve para obtener permisos.
            Restricted,
        }

        /// Al soltarla, el hilo vuelve a ser quien era.
        pub struct Assumed(#[allow(dead_code)] Option<OwnedHandle>);

        impl Drop for Assumed {
            fn drop(&mut self) {
                let _ = unsafe { RevertToSelf() };
            }
        }

        impl Identity {
            pub fn assume(self) -> Assumed {
                let Self::Restricted = self else { return Assumed(None) };
                let restricted = self.token();
                unsafe { ImpersonateLoggedOnUser(raw(&restricted)) }.unwrap();
                Assumed(Some(restricted))
            }

            pub fn token(&self) -> OwnedHandle {
                unsafe {
                    let mut token = HANDLE::default();
                    let access = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_IMPERSONATE;
                    OpenProcessToken(GetCurrentProcess(), access, &mut token).unwrap();
                    let token = own(token);
                    let Self::Restricted = self else { return token };
                    let mut sid = PSID::default();
                    ConvertStringSidToSidW(&HSTRING::from(current_user_sid().unwrap()), &mut sid).unwrap();
                    let disabled = [SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0 }];
                    let mut restricted = HANDLE::default();
                    let flags = DISABLE_MAX_PRIVILEGE;
                    CreateRestrictedToken(raw(&token), flags, Some(&disabled), None, None, &mut restricted)
                        .unwrap();
                    own(restricted)
                }
            }
        }

        fn only_for_me(inherited: &str) -> SecurityDescriptor {
            let me = current_user_sid().unwrap();
            SecurityDescriptor::from_sddl(&format!("D:P(A;{inherited};FA;;;{me})")).unwrap()
        }

        pub fn folder_only_for_me(path: &Path) {
            let security = only_for_me("OICI");
            unsafe { CreateDirectoryW(&HSTRING::from(path), Some(&security.attributes())) }.unwrap();
        }

        pub fn write_only_for_me(path: &Path, content: &[u8]) {
            let security = only_for_me("");
            let handle = unsafe {
                CreateFileW(
                    &HSTRING::from(path),
                    FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    Some(&security.attributes()),
                    CREATE_NEW,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            let handle = handle.map_err(os_error).unwrap();
            let mut file = unsafe { std::fs::File::from_raw_handle(handle.0) };
            file.write_all(content).unwrap();
        }
    }
}
