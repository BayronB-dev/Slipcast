//! El punto de conexión de un equipo: un hilo con un socket UDP que atiende
//! señalización, sesiones, nube y emparejamiento.
//!
//! La lógica está en [`hub`] y no sabe de sockets ni de hilos; aquí está lo que la une
//! con el exterior.

mod common;
mod door;
mod friends;
mod hub;
mod join;
mod peer;
mod signals;
#[cfg(test)]
mod tests;

use crate::api::{Command, DisconnectReason, EndpointConfig, Event, EventSink};
use crate::clock::unix_ms;
use crate::cloud::{CloudAccess, CloudEvent, CloudLink};
use crate::identity::Identity;
use crate::net::interfaces::{self, Interface};
use crate::net::system::{time_asleep, Urgent};
use crate::net::{Buffers, Sockets, Tricks};
use crate::pairing::Digits;
use crate::session::Session;
use crate::upnp::PortMapper;
use common::World;
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use hub::Hub;
use mirror_proto::cloud::CloudUp;
use mirror_proto::ipc::PortProblem;
use mirror_proto::signal::FarewellReason;
use mirror_proto::{DeviceId, DeviceKind, PC_PORT, PC_PORTS};
use polling::{Events, Poller};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

const STUN_SERVER: &str = "stun.cloudflare.com:3478";
/// Órdenes por vuelta, para que una avalancha no retrase lo que llega de la red.
const MAX_NOTES: usize = 64;
/// Suspensión que obliga a comprobar las conexiones.
const NAP: Duration = Duration::from_secs(2);
/// Lo que se espera a que el hilo termine y cierre el puerto del router.
const STOP_TIME: Duration = Duration::from_millis(900);

/// Manejador del hilo de red. Se puede clonar; al soltar el último, las sesiones se
/// cierran, el puerto queda libre y el hilo termina.
///
/// El receptor de eventos no debe guardar una copia: nunca se soltaría la última.
#[derive(Clone)]
pub struct Endpoint {
    inner: Arc<Inner>,
}

struct Inner {
    mailbox: Mailbox,
    thread: ThreadId,
    tricks: Arc<Tricks>,
    /// Se desconecta cuando no queda nada por hacer.
    finished: Receiver<()>,
}

impl Endpoint {
    pub fn start(config: EndpointConfig, sink: impl EventSink) -> io::Result<Self> {
        let ports = if config.port == PC_PORT { &PC_PORTS[..] } else { slice::from_ref(&config.port) };
        let sockets = Arc::new(Sockets::open(ports, config.loopback_only)?);
        let (notes, inbox) = unbounded();
        let mailbox = Mailbox { notes, poller: sockets.poller.clone() };
        let tricks = sockets.tricks.clone();
        let (running, finished) = bounded(0);
        let outside = Outside {
            sink: Box::new(sink),
            sockets,
            mailbox: mailbox.clone(),
            loopback_only: config.loopback_only,
            identity: Identity::from_seed(&config.seed),
            kind: config.kind,
            links: HashMap::new(),
            links_opened: 0,
            router: None,
            running,
        };
        let thread = thread::Builder::new().name("mirror-red".into());
        let thread = thread.spawn(move || run(config, outside, inbox))?.thread().id();
        Ok(Self { inner: Arc::new(Inner { mailbox, thread, tricks, finished }) })
    }

    /// Nunca bloquea, salvo con [`Command::Farewell`]: vuelve cuando la despedida salió o
    /// cuando vence su plazo. Se ignora si el hilo ya terminó.
    pub fn send(&self, command: Command) {
        let Command::Farewell { reason, wait } = command else {
            return self.inner.mailbox.post(Note::Command(command));
        };
        let (sent, all_sent) = bounded(0);
        self.inner.mailbox.post(Note::Farewell { reason, wait, sent });
        if thread::current().id() != self.inner.thread {
            let _ = all_sent.recv_timeout(wait);
        }
    }

    /// Descarta todo lo que entra y sale por UDP, como si se cayera la red.
    #[doc(hidden)]
    pub fn simulate_cut(&self, cut: bool) {
        self.inner.tricks.cut.store(cut, Relaxed);
    }

    /// La próxima petición de unirse de cerca usa estas seis cifras. Así un programa de prueba puede
    /// escribirlas en el PC sin tener que leerlas. Falso si no son seis cifras.
    #[doc(hidden)]
    pub fn simulate_digits(&self, digits: &str) -> bool {
        let digits = Digits::parse(digits);
        let valid = digits.is_some();
        *self.inner.tricks.digits.lock() = digits;
        valid
    }

    /// Desde ahora solo habla con `peer`, y a través de `via`: así un intermediario puede
    /// imitar una red mala. No se puede deshacer.
    #[doc(hidden)]
    pub fn simulate_detour(&self, peer: SocketAddr, via: SocketAddr) {
        let _ = self.inner.tricks.detour.set((peer, via));
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.mailbox.post(Note::Stop);
        if thread::current().id() != self.thread {
            let _ = self.finished.recv_timeout(STOP_TIME);
        }
    }
}

/// Lo que recibe el hilo de red de los demás.
enum Note {
    Command(Command),
    /// Soltar `sent` indica que ya salió todo.
    Farewell {
        reason: FarewellReason,
        wait: Duration,
        sent: Sender<()>,
    },
    Cloud {
        group: DeviceId,
        link: u64,
        event: CloudEvent,
    },
    PortMapped(Result<SocketAddr, PortProblem>),
    StunFound(Vec<SocketAddr>),
    Stop,
}

/// No retiene los sockets: un aviso rezagado no debe mantener ocupado el puerto.
#[derive(Clone)]
struct Mailbox {
    notes: Sender<Note>,
    poller: Arc<Poller>,
}

impl Mailbox {
    fn post(&self, note: Note) {
        // Solo falla si el hilo ya terminó.
        if self.notes.send(note).is_ok() {
            if let Err(e) = self.poller.notify() {
                log::error!("no se pudo despertar al hilo de red: {e}");
            }
        }
    }
}

// ---------------------------------------------------------------- El hilo

fn run(config: EndpointConfig, mut outside: Outside, inbox: Receiver<Note>) {
    let sockets = outside.sockets.clone();
    let port = sockets.port();
    outside.emit(Event::Listening { port });
    let mut hub = Hub::new(config, port, outside, Instant::now());
    // La primera sesión de un proceso tarda más en crearse; mejor ahora que al conectar.
    drop(Session::new(0, true, 1_000_000, Instant::now()));

    let (mut buffers, mut events) = (Buffers::new(), Events::new());
    let mut urgent = None;
    let mut asleep = time_asleep();
    loop {
        if time_asleep() > asleep + NAP {
            asleep = time_asleep();
            hub.network_changed(true, Instant::now());
        }
        // Un fallo de programación no debe dejar al equipo incomunicado para siempre.
        match catch_unwind(AssertUnwindSafe(|| turn(&mut hub, &inbox, &sockets, &mut buffers))) {
            Ok(Turn::Wait(until)) => {
                if hub.is_busy() {
                    urgent.get_or_insert_with(Urgent::new);
                } else {
                    urgent = None;
                }
                sockets.wait(&mut events, until);
            }
            Ok(Turn::Stop) => break,
            Err(_) => {
                log::error!("fallo interno en el hilo de red; se cierran las conexiones");
                let finish = || hub.finish_all(DisconnectReason::Lost, Instant::now());
                let _ = catch_unwind(AssertUnwindSafe(finish));
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

enum Turn {
    Wait(Option<Instant>),
    Stop,
}

fn turn(hub: &mut Hub<Outside>, inbox: &Receiver<Note>, sockets: &Sockets, buffers: &mut Buffers) -> Turn {
    for note in inbox.try_iter().take(MAX_NOTES) {
        let now = Instant::now();
        match note {
            Note::Command(command) => hub.command(command, now),
            Note::Farewell { reason, wait, sent } => {
                hub.command(Command::Farewell { reason, wait }, now);
                hub.common.world.wait_clouds(wait, sent);
            }
            Note::Cloud { group, link, event } if hub.common.world.is_open(group, link) => {
                hub.cloud(group, event, now);
            }
            Note::Cloud { .. } => {}
            Note::PortMapped(result) => hub.port_mapped(result, now),
            Note::StunFound(servers) => hub.stun_found(servers, now),
            Note::Stop => {
                // Quien escuchaba ya no está.
                hub.common.world.sink = Box::new(|_| {});
                hub.finish_all(DisconnectReason::Local, now);
                return Turn::Stop;
            }
        }
    }
    let more = sockets.receive(buffers, |from, local, data| hub.datagram(from, local, data, Instant::now()));
    let next = hub.advance(Instant::now());
    Turn::Wait(if more || !inbox.is_empty() { Some(Instant::now()) } else { next })
}

// ---------------------------------------------------------------- El exterior

struct Outside {
    sink: Box<dyn EventSink>,
    sockets: Arc<Sockets>,
    mailbox: Mailbox,
    loopback_only: bool,
    identity: Identity,
    kind: DeviceKind,
    links: HashMap<DeviceId, OpenLink>,
    links_opened: u64,
    router: Option<Router>,
    /// Lo conserva quien aún tenga algo que cerrar al terminar.
    running: Sender<()>,
}

/// Enlace con el grupo de un PC en la nube.
struct OpenLink {
    /// Distingue sus avisos de los de otro anterior, que pueden llegar tarde.
    number: u64,
    access: CloudAccess,
    link: Arc<CloudLink>,
}

impl Outside {
    fn is_open(&self, group: DeviceId, number: u64) -> bool {
        self.links.get(&group).is_some_and(|open| open.number == number)
    }

    /// Suelta `sent` cuando la nube confirme que recibió todo, o al vencer el plazo.
    fn wait_clouds(&self, wait: Duration, sent: Sender<()>) {
        for link in self.links.values().map(|open| open.link.clone()) {
            let sent = sent.clone();
            in_background(move || {
                link.flush(wait);
                drop(sent);
            });
        }
    }
}

impl World for Outside {
    fn send(&mut self, from: Option<IpAddr>, to: SocketAddr, data: &[u8]) {
        self.sockets.send(from, to, data);
    }

    fn emit(&mut self, event: Event) {
        self.sink.on_event(event);
    }

    fn unix_ms(&self) -> u64 {
        unix_ms()
    }

    fn interfaces(&mut self) -> Vec<Interface> {
        let found = if self.loopback_only { vec![Interface::loopback()] } else { interfaces::list() };
        self.sockets.set_interfaces(found.clone());
        found
    }

    fn set_cloud(&mut self, group: DeviceId, access: Option<CloudAccess>) -> bool {
        if self.links.get(&group).map(|open| &open.access) == access.as_ref() {
            return false;
        }
        let closed = self.links.remove(&group).is_some();
        let Some(access) = access else { return closed };
        self.links_opened += 1;
        let (number, mailbox) = (self.links_opened, self.mailbox.clone());
        let sink = move |event| mailbox.post(Note::Cloud { group, link: number, event });
        let link = CloudLink::spawn(access.clone(), self.identity.clone(), group, self.kind, sink);
        self.links.insert(group, OpenLink { number, access, link: Arc::new(link) });
        closed
    }

    fn cloud_send(&mut self, group: DeviceId, up: CloudUp) {
        if let Some(open) = self.links.get(&group) {
            open.link.send(up);
        }
    }

    fn rejoin_clouds(&mut self) {
        self.links.values().for_each(|open| open.link.network_changed());
    }

    fn check_clouds(&mut self) {
        self.links.values().for_each(|open| open.link.check());
    }

    fn welcomed_to(&mut self, group: DeviceId) {
        if let Some(open) = self.links.get(&group) {
            open.link.welcome();
        }
    }

    fn map_port(&mut self, open: bool) {
        if self.router.is_none() && open {
            let port = self.sockets.port();
            self.router = Some(Router::new(port, self.mailbox.clone(), self.running.clone()));
        }
        if let Some(router) = &self.router {
            router.set(open);
        }
    }

    fn find_stun(&mut self) {
        let mailbox = self.mailbox.clone();
        in_background(move || {
            let found = STUN_SERVER.to_socket_addrs().map(|all| all.filter(SocketAddr::is_ipv4).collect());
            let servers = found.unwrap_or_else(|e| {
                log::debug!("no se encontró el servidor STUN: {e}");
                Vec::new()
            });
            mailbox.post(Note::StunFound(servers));
        });
    }

    fn digits(&mut self) -> Digits {
        self.sockets.tricks.digits.lock().take().unwrap_or_else(Digits::random)
    }
}

/// Para lo que puede tardar: el hilo de red no espera a nadie.
fn in_background(work: impl FnOnce() + Send + 'static) {
    if let Err(e) = thread::Builder::new().name("mirror-apoyo".into()).spawn(work) {
        log::error!("no se pudo crear un hilo de apoyo: {e}");
    }
}

/// Abre y cierra el puerto del router desde su propio hilo: cerrarlo puede tardar dos
/// segundos, y hasta entonces no se puede volver a pedir.
struct Router(Sender<bool>);

impl Router {
    fn new(port: u16, mailbox: Mailbox, running: Sender<()>) -> Self {
        let (orders, inbox) = unbounded::<bool>();
        in_background(move || {
            let _running = running;
            let mut mapper: Option<PortMapper> = None;
            while let Ok(order) = inbox.recv() {
                // Si se acumularon varias, solo vale la última.
                let open = inbox.try_iter().last().unwrap_or(order);
                drop(mapper.take());
                if open {
                    let local = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
                    let mailbox = mailbox.clone();
                    let report = move |result| mailbox.post(Note::PortMapped(result));
                    mapper = Some(PortMapper::spawn(local, report));
                }
            }
        });
        Self(orders)
    }

    fn set(&self, open: bool) {
        // Solo falla si no se pudo crear el hilo, y eso ya se avisó.
        let _ = self.0.send(open);
    }
}
