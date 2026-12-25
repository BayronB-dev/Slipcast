//! Conexión permanente con el punto de encuentro de Cloudflare.
//!
//! Un hilo mantiene un WebSocket abierto y lo rehace cuando se corta. Cada
//! intento de conectar va en un hilo aparte: resolver un nombre en una red que
//! acaba de caer puede bloquear muchos segundos, y entretanto hay que poder
//! reaccionar a la red nueva.

use crate::api::IdentitySeed;
use crate::clock::unix_ms;
use crate::crypto::random;
use crate::identity::Identity;
use crossbeam_channel::{unbounded, RecvTimeoutError};
use mirror_proto::cloud::*;
use mirror_proto::{DeviceId, DeviceKind};
use parking_lot::{Condvar, Mutex};
use polling::{Event, Events, Poller};
use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::mem::{replace, take};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};
use tungstenite::http::{HeaderMap, Uri};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{client_tls_with_config, ClientRequestBuilder, Connector};
use tungstenite::{Error, HandshakeError, Message, WebSocket};

/// Diferencia de hora que merece corregirse; el servidor tolera diez minutos.
const CLOCK_ERROR_MS: u64 = 60_000;
/// Mensajes en espera de conexión. El servidor admite 30 de golpe.
const MAX_WAITING: usize = 16;
/// Desconocidos que esperan a que se los eche. En un grupo no caben tantos.
const MAX_STRANGERS: usize = 64;
/// El servidor no envía nada mayor de 2 KB, salvo la lista de miembros.
const MAX_MESSAGE: usize = 256 * 1024;
/// Lo que se le escribe y no lee: con más, esa conexión ya no sirve.
const MAX_UNREAD: usize = 16 * 1024 * 1024;
/// Una conexión que dura menos cuenta como otro fallo al calcular la espera.
const STABLE_AFTER: Duration = Duration::from_secs(10);
/// Lo que tarda en calmarse una ráfaga de avisos de cambio de red.
const SETTLE: Duration = Duration::from_secs(1);
/// Sin respuesta del servidor durante el saludo TLS y HTTP.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(10);
/// Un servidor equivocado no puede dejar fuera a un equipo para siempre.
const MAX_RETRY_SECS: u64 = 24 * 3600;
/// Cloudflare desconfía de quien llega a `workers.dev` sin decir qué programa es, y eso no se puede apagar.
const AGENT: &str = concat!("Slipcast/", env!("CARGO_PKG_VERSION"));

/// Pide al punto de encuentro que borre todo lo que sabe del grupo de este PC, y espera a que lo confirme.
/// Solo al desinstalar: un grupo que nadie borra caduca solo.
pub fn erase_cloud(seed: &IdentitySeed, url: &str, patience: Duration) -> io::Result<()> {
    let end = Instant::now() + patience;
    let identity = Identity::from_seed(seed);
    let (sender, events) = unbounded();
    let access = CloudAccess { url: url.to_owned(), pass: None };
    let (group, sink) = (identity.id(), move |event| drop(sender.send(event)));
    let link = CloudLink::spawn(access, identity, group, DeviceKind::Pc, sink);
    link.send(CloudUp::Erase);
    loop {
        match events.recv_deadline(end) {
            Ok(CloudEvent::Down(CloudDown::Erased)) => return Ok(()),
            // Hoy ya no le quedan borrados.
            Ok(CloudEvent::Down(CloudDown::Error { code })) => {
                return Err(io::Error::other(format!("no quiso borrar el grupo: {code:?}")));
            }
            Ok(CloudEvent::Refused(why)) => {
                return Err(io::Error::new(ErrorKind::PermissionDenied, format!("no deja entrar: {why:?}")));
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Err(ErrorKind::TimedOut.into()),
            Err(RecvTimeoutError::Disconnected) => return Err(ErrorKind::InvalidInput.into()),
        }
    }
}

/// Lo que hace falta para entrar en un grupo. No se imprime: lleva el pase.
#[derive(Clone, PartialEq, Eq)]
pub struct CloudAccess {
    /// `https://servidor`
    pub url: String,
    /// Solo quien no es el PC del grupo: la clave pública de ese PC y el pase que dio, en base64url.
    pub pass: Option<([u8; 32], String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudEvent {
    Online,
    /// Se perdió la conexión. Solo llega después de un `Online`.
    Offline,
    /// No deja entrar. Se repite solo si cambia el motivo, y deja de valer con el próximo `Online`.
    Refused(Why),
    Down(CloudDown),
}

/// Lo que cambian las pruebas.
#[derive(Clone)]
struct Options {
    /// Si el servidor no pide otra cosa.
    ping_every: Duration,
    pong_wait: Duration,
    /// Al despertar, o al mirarlo la persona, lo que se espera a que conteste antes de abrir otra conexión.
    check_wait: Duration,
    first_wait: Duration,
    max_wait: Duration,
    /// Tras un rechazo no sirve insistir: hace falta que cambie algo.
    max_wait_rejected: Duration,
    /// Si lo que falla es el servidor. Volverá, y conviene estar pronto.
    max_wait_broken: Duration,
    /// Tras un rechazo sin plazo, lo más pronto que se adelanta el siguiente intento, haya lo que haya que enviar.
    calm: Duration,
    /// Lo que se espera si otro equipo con esta misma identidad ocupó el sitio; se duplica cada vez.
    duel_wait: Duration,
    max_duel_wait: Duration,
    attempt: Duration,
    message_ttl: Duration,
    /// Por defecto, TLS con las autoridades de certificación públicas.
    tls: Option<Arc<rustls::ClientConfig>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ping_every: Duration::from_secs(PING_INTERVAL_SECS),
            pong_wait: Duration::from_secs(10),
            check_wait: Duration::from_secs(1),
            first_wait: Duration::from_millis(500),
            max_wait: Duration::from_secs(30),
            max_wait_rejected: Duration::from_secs(30 * 60),
            max_wait_broken: Duration::from_secs(5 * 60),
            calm: Duration::from_secs(60),
            duel_wait: Duration::from_secs(60),
            max_duel_wait: Duration::from_secs(3600),
            attempt: Duration::from_secs(20),
            message_ttl: Duration::from_secs(5),
            tls: None,
        }
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

struct Shared {
    poller: Poller,
    state: Mutex<State>,
    /// Despierta a quien espera en [`CloudLink::flush`].
    flushed: Condvar,
    /// Intento de conexión vigente. Los anteriores se retiran al ver otro número.
    attempt: AtomicU64,
}

#[derive(Default)]
struct State {
    outbox: VecDeque<(Instant, CloudUp)>,
    results: Vec<(u64, Result<Opened, Failure>)>,
    connected: bool,
    /// Conexiones perdidas hasta ahora, y con ellas quizá lo último enviado.
    lost: u64,
    network_changed: bool,
    /// Ver [`CloudLink::check`] y [`CloudLink::welcome`].
    check: bool,
    welcome: bool,
    /// Alguien quiere enviar algo: si no hay conexión segura, no conviene esperar.
    impatient: bool,
    closing: bool,
    /// Llamadas a `flush` y hasta cuál ha confirmado el servidor.
    flushes: u64,
    flushes_done: u64,
}

impl Shared {
    fn wake(&self) {
        if let Err(e) = self.poller.notify() {
            log::error!("no se pudo despertar al hilo de la nube: {e}");
        }
    }
}

/// Manejador de la conexión. Al soltarlo se cierra, sin bloquear.
pub struct CloudLink {
    shared: Arc<Shared>,
}

impl CloudLink {
    /// `sink` se llama desde el hilo de la conexión y debe volver enseguida.
    pub fn spawn(
        access: CloudAccess,
        identity: Identity,
        group: DeviceId,
        kind: DeviceKind,
        sink: impl FnMut(CloudEvent) + Send + 'static,
    ) -> Self {
        Self::spawn_with(Options::default(), access, identity, group, kind, sink)
    }

    fn spawn_with(
        options: Options,
        access: CloudAccess,
        identity: Identity,
        group: DeviceId,
        kind: DeviceKind,
        sink: impl FnMut(CloudEvent) + Send + 'static,
    ) -> Self {
        static CRYPTO: Once = Once::new();
        CRYPTO.call_once(|| {
            // Falla si el programa ya eligió otro proveedor, que también sirve.
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
        let shared = Arc::new(Shared {
            poller: Poller::new().expect("el sistema no permite vigilar conexiones"),
            state: Mutex::default(),
            flushed: Condvar::new(),
            attempt: AtomicU64::new(0),
        });
        let link = Self { shared: shared.clone() };
        let Some(address) = CloudAddress::parse(&access.url) else {
            log::error!("la dirección del punto de encuentro no es válida");
            return link;
        };
        if identity.id() != group && access.pass.is_none() {
            log::info!("todavía no se puede entrar en el punto de encuentro: falta el pase de ese PC");
            return link;
        }
        let worker = Worker {
            shared,
            options,
            address,
            pass: access.pass,
            identity,
            kind,
            sink,
            link: None,
            attempt: None,
            last_attempt: Instant::now(),
            strayed_at: None,
            retry_at: None,
            held_until: None,
            failures: 0,
            duels: 0,
            clock_offset_ms: 0,
            clock_retried: false,
            online: false,
            refused: None,
        };
        let thread = std::thread::Builder::new().name("mirror-nube".into());
        if let Err(e) = thread.spawn(move || worker.run()) {
            log::error!("no se pudo crear el hilo de la nube: {e}");
        }
        link
    }

    /// Envía en cuanto se pueda; nunca bloquea. Sin conexión, un `Send` espera
    /// unos segundos y se descarta; `Allow`, `Revoke` y `Erase` esperan lo que haga falta;
    /// `Farewell` y `Who` no se guardan, porque más tarde ya no serían ciertos.
    pub fn send(&self, up: CloudUp) {
        let mut state = self.shared.state.lock();
        match &up {
            CloudUp::Send { .. } => {
                state.impatient = true;
                let is_send = |(_, waiting): &(Instant, CloudUp)| matches!(waiting, CloudUp::Send { .. });
                if !state.connected && state.outbox.iter().filter(|m| is_send(m)).count() >= MAX_WAITING {
                    let oldest = state.outbox.iter().position(is_send);
                    oldest.and_then(|i| state.outbox.remove(i));
                }
            }
            // Quien ya está en la cola para salir puede llevar la constancia de que se le olvidó. Echarlo otra vez,
            // ahora como desconocido, no puede borrarla.
            CloudUp::Revoke { id, pair: None, .. }
                if state.outbox.iter().any(|(_, up)| is_revoke(up, id)) =>
            {
                return;
            }
            // Los demás desconocidos vuelven a salir en la próxima lista.
            CloudUp::Revoke { pair: None, .. } if state.outbox.len() >= MAX_STRANGERS => return,
            // Vale lo último que se diga de cada equipo.
            CloudUp::Allow { id, .. } | CloudUp::Revoke { id, .. } => state.outbox.retain(|(_, waiting)| {
                !is_revoke(waiting, id) && !matches!(waiting, CloudUp::Allow { id: other, .. } if other == id)
            }),
            CloudUp::Farewell { .. } | CloudUp::Who if !state.connected => return,
            _ => {}
        }
        state.outbox.push_back((Instant::now(), up));
        drop(state);
        self.shared.wake();
    }

    /// El sistema cambió de red: abre otra conexión sin esperar. La actual, si
    /// aún vive, se sustituye cuando la nueva funcione.
    pub fn network_changed(&self) {
        self.shared.state.lock().network_changed = true;
        self.shared.wake();
    }

    /// El equipo despertó, o la persona lo está mirando. Si la conexión contesta, se queda con ella; si no, abre
    /// otra. De paso pregunta quién hay: el PC pudo quedarse sin luz sin que nadie lo notara.
    pub fn check(&self) {
        self.shared.state.lock().check = true;
        self.shared.wake();
    }

    /// El PC acaba de decir que este equipo es de los suyos: si el servidor pidió esperar porque no lo era,
    /// ya no hace falta.
    pub fn welcome(&self) {
        self.shared.state.lock().welcome = true;
        self.shared.wake();
    }

    /// Espera hasta que el servidor confirme que recibió todo lo enviado antes.
    /// Devuelve `false` si no hay conexión, si se corta o si pasa `wait`. Para
    /// despedirse antes de apagar o suspender.
    pub fn flush(&self, wait: Duration) -> bool {
        let mut state = self.shared.state.lock();
        if !state.connected {
            return false;
        }
        state.flushes += 1;
        let (ticket, lost) = (state.flushes, state.lost);
        self.shared.wake();
        let pending = |state: &mut State| state.lost == lost && state.flushes_done < ticket;
        self.shared.flushed.wait_while_for(&mut state, pending, wait);
        state.lost == lost && state.flushes_done >= ticket
    }
}

impl Drop for CloudLink {
    fn drop(&mut self) {
        self.shared.state.lock().closing = true;
        self.shared.wake();
    }
}

enum Failure {
    /// El servidor contestó, pero no deja entrar.
    Refused(Refusal),
    Unreachable(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Unreachable(e.to_string())
    }
}

struct Refusal {
    status: u16,
    /// Falta si quien contesta no es él, sino Cloudflare, o si es un motivo que aquí no se conoce.
    why: Option<Why>,
    /// Lo que pidió esperar.
    retry: Option<Duration>,
    server_ms: Option<u64>,
}

impl Refusal {
    fn read(status: u16, headers: &HeaderMap) -> Self {
        let wait = |secs: u64| Duration::from_secs(secs.min(MAX_RETRY_SECS));
        Self {
            status,
            why: headers.get(WHY_HEADER).and_then(|why| why.to_str().ok()?.parse().ok()),
            retry: number(headers, "retry-after").map(wait),
            server_ms: number(headers, TIME_HEADER),
        }
    }
}

struct Attempt {
    id: u64,
    started: Instant,
    deadline: Instant,
}

struct Worker<F> {
    shared: Arc<Shared>,
    options: Options,
    address: CloudAddress,
    pass: Option<([u8; 32], String)>,
    identity: Identity,
    kind: DeviceKind,
    sink: F,
    link: Option<Link>,
    attempt: Option<Attempt>,
    last_attempt: Instant,
    /// Cuándo se abandonó un intento. El servidor aún puede atenderlo y creer que es el último.
    strayed_at: Option<Instant>,
    retry_at: Option<Instant>,
    /// Lo último que hizo el servidor fue no dejar entrar. Lo que haya que enviar adelanta el próximo intento,
    /// pero no a antes de esto. Encender la pantalla o cambiar de red no lo adelantan: él diría lo mismo.
    held_until: Option<Instant>,
    /// Fallos seguidos, para calcular la espera.
    failures: u32,
    /// Veces seguidas que otro con esta identidad ocupó el sitio.
    duels: u32,
    /// Cuánto hay que sumar a nuestro reloj para tener la hora del servidor.
    clock_offset_ms: i64,
    clock_retried: bool,
    /// Lo último que se avisó.
    online: bool,
    refused: Option<Why>,
}

impl<F: FnMut(CloudEvent)> Worker<F> {
    fn run(mut self) {
        let mut events = Events::new();
        while self.step() {
            self.wait(&mut events);
        }
        self.shared.attempt.fetch_add(1, SeqCst);
        if let Some(link) = self.link {
            link.close();
        }
    }

    /// Atiende todo lo pendiente. Devuelve `false` cuando hay que terminar.
    fn step(&mut self) -> bool {
        let mut state = self.shared.state.lock();
        let closing = state.closing;
        let network_changed = take(&mut state.network_changed);
        let (check, welcome) = (take(&mut state.check), take(&mut state.welcome));
        let impatient = take(&mut state.impatient);
        let results = take(&mut state.results);
        drop(state);
        if closing {
            return false;
        }

        if welcome {
            self.held_until = None;
        }
        if network_changed {
            self.look_for_better();
        } else if let Some(link) = self.link.as_mut().filter(|_| check) {
            link.check(&self.options);
        } else if (check || welcome) && self.link.is_none() {
            // Si el equipo se durmió a mitad de un intento, ese ya no terminará.
            let hung = |attempt: &Attempt| check && attempt.started.elapsed() >= SETTLE;
            if self.attempt.as_ref().is_none_or(hung) {
                self.connect_unless_refused();
            }
        }
        for (id, result) in results {
            // Los de intentos abandonados se descartan, y con ellos su conexión.
            if self.attempt.as_ref().is_some_and(|a| a.id == id) {
                self.attempt_ended(result);
            }
        }
        if self.attempt.as_ref().is_some_and(|a| Instant::now() >= a.deadline) {
            self.strayed_at = Some(Instant::now());
            self.attempt_ended(Err(Failure::Unreachable("tardó demasiado".into())));
        }
        if let Some(link) = &mut self.link {
            if let Err(lost) = link.work(&self.options, self.attempt.is_some(), &mut self.sink) {
                self.link_lost(&lost);
            } else if link.check_failed() && self.attempt.is_none() {
                self.look_for_better();
            }
        }
        if self.link.as_ref().is_some_and(|link| link.proven) {
            (self.retry_at, self.held_until) = (None, None);
        } else if self.attempt.is_none() {
            if impatient {
                let soon = self.held_until.unwrap_or(self.last_attempt + SETTLE);
                self.retry_at = self.retry_at.map(|t| t.min(soon));
            }
            if self.retry_at.is_none_or(|t| Instant::now() >= t) {
                self.connect();
            }
        }
        true
    }

    /// Duerme hasta que llegue algo, alguien llame o venza un plazo.
    fn wait(&mut self, events: &mut Events) {
        let attempt = self.attempt.as_ref().map(|a| a.deadline);
        let link = self.link.as_ref().map(|l| l.deadline(&self.options));
        let deadline = [attempt, link, self.retry_at].into_iter().flatten().min();
        let timeout = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        events.clear();
        let armed = self.link.as_ref().map_or(Ok(()), Link::arm);
        if let Err(e) = armed.and_then(|()| self.shared.poller.wait(events, timeout)) {
            log::error!("no se pudo vigilar la conexión con la nube: {e}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn connect(&mut self) {
        let now = Instant::now();
        let id = self.shared.attempt.fetch_add(1, SeqCst) + 1;
        let attempt = Attempt { id, started: now, deadline: now + self.options.attempt };
        if self.attempt.replace(attempt).is_some() {
            self.strayed_at = Some(now);
        }
        self.last_attempt = now;
        (self.retry_at, self.held_until) = (None, None);

        let server_ms = unix_ms().saturating_add_signed(self.clock_offset_ms);
        let pass = self.pass.as_ref().map(|(pc, pass)| (pc, &pass[..]));
        let auth = self.identity.cloud_auth(self.address.server(), self.kind, pass, server_ms);
        let url = self.address.socket();
        let shared = self.shared.clone();
        let tls = self.options.tls.clone().map(Connector::Rustls);
        let finish = move |shared: &Shared, result| {
            shared.state.lock().results.push((id, result));
            shared.wake();
        };
        let work = move || {
            let result = open_socket(&url, auth, tls, &|| shared.attempt.load(SeqCst) != id);
            finish(&shared, result);
        };
        if let Err(e) = std::thread::Builder::new().name("mirror-nube-conectar".into()).spawn(work) {
            finish(&self.shared, Err(e.into()));
        }
    }

    fn look_for_better(&mut self) {
        if let Some(link) = &mut self.link {
            link.stale = true;
            link.proven = false;
            link.next_ping = Instant::now();
        }
        match &mut self.attempt {
            // Estos avisos llegan en ráfaga: empezar de nuevo con cada uno no
            // dejaría terminar ningún intento.
            Some(attempt) if attempt.started.elapsed() < SETTLE => {
                attempt.deadline = attempt.deadline.min(attempt.started + SETTLE);
            }
            _ => self.connect_unless_refused(),
        }
    }

    /// Algo cambió, y quizá ahora sí se llegue al servidor.
    fn connect_unless_refused(&mut self) {
        if self.held_until.is_none() {
            self.failures = 0;
            self.connect();
        }
    }

    fn attempt_ended(&mut self, result: Result<Opened, Failure>) {
        self.attempt = None;
        let opened = result.and_then(|opened| Ok(Link::new(opened, &self.shared, &self.options)?));
        // Solo el primer fallo de cada racha: sin red se repetiría cada 30 s.
        let level = if self.failures == 0 { log::Level::Warn } else { log::Level::Debug };
        let refusal = match opened {
            Ok(link) => {
                self.link = Some(link);
                self.shared.state.lock().connected = true;
                (self.clock_retried, self.refused) = (false, None);
                log::info!("conectado al punto de encuentro");
                return self.tell_online(true);
            }
            Err(Failure::Unreachable(reason)) => {
                log::log!(level, "sin conexión con el punto de encuentro: {reason}");
                None
            }
            Err(Failure::Refused(refusal)) => {
                let Refusal { status, why, .. } = refusal;
                log::log!(level, "el punto de encuentro no deja entrar: {status} {why:?}");
                if self.fix_clock(&refusal) {
                    return self.connect();
                }
                Some(refusal)
            }
        };
        match &self.link {
            // Sigue la de siempre, y no hace falta otra.
            Some(link) if link.proven => return,
            // La red nueva puede tardar en funcionar. Mientras la conexión de antes no
            // demuestre que sigue viva, hay que seguir buscando.
            Some(_) => {}
            None => self.tell_online(false),
        }
        match refusal {
            Some(refusal) => self.obey(&refusal),
            None => self.retry_later(self.options.max_wait),
        }
    }

    /// Si el servidor dice que la hora está mal, desde ahora se usa la suya. Devuelve si merece la pena repetir ya.
    fn fix_clock(&mut self, refusal: &Refusal) -> bool {
        let Some(server_ms) = refusal.server_ms else { return false };
        let offset = server_ms.wrapping_sub(unix_ms()) as i64;
        if offset.abs_diff(self.clock_offset_ms) <= CLOCK_ERROR_MS {
            return false;
        }
        self.clock_offset_ms = offset;
        if replace(&mut self.clock_retried, true) {
            return false;
        }
        log::warn!("la hora de este equipo está mal: se usará la del servidor");
        true
    }

    /// El servidor no deja entrar: se vuelve cuando él diga o, si no dice nada, cada vez más tarde.
    fn obey(&mut self, refusal: &Refusal) {
        if self.link.is_none() {
            self.tell_refused(refusal.why);
        }
        let broken = refusal.status >= 500;
        let wait = self.next_wait(if broken {
            self.options.max_wait_broken
        } else {
            self.options.max_wait_rejected
        });
        let now = Instant::now();
        match refusal.retry {
            // Nunca más deprisa que por su cuenta, por si pidiera cero.
            Some(asked) => self.hold(asked.max(wait.min(self.options.calm))),
            None => (self.held_until, self.retry_at) = (Some(now + self.options.calm), Some(now + wait)),
        }
    }

    fn link_lost(&mut self, lost: &Lost) {
        log::info!("se cortó la conexión con el punto de encuentro: {lost}");
        let lasted = self.link.take().map_or(Duration::ZERO, |link| link.opened.elapsed());
        if lasted >= STABLE_AFTER {
            self.failures = 0;
        }
        if lasted >= self.options.max_duel_wait {
            self.duels = 0;
        }
        let mut state = self.shared.state.lock();
        state.connected = false;
        state.lost += 1;
        drop(state);
        self.shared.flushed.notify_all();
        // Con otro intento en marcha todavía puede no haber nada que lamentar.
        if self.attempt.is_some() {
            return;
        }
        self.tell_online(false);
        let own = self.strayed_at.is_some_and(|at| at.elapsed() < self.options.attempt);
        match lost {
            // Este equipo no abrió otra: hay uno más con su identidad, quizá el clon de su disco. Si los dos
            // insistieran, se echarían el uno al otro sin parar.
            Lost::Closed(CLOSE_REPLACED) if !own => {
                log::warn!("otro equipo entró en el punto de encuentro con esta misma identidad");
                let wait = self.options.duel_wait.saturating_mul(1 << self.duels.min(16));
                self.duels = self.duels.saturating_add(1);
                self.hold(wait.min(self.options.max_duel_wait));
            }
            Lost::Closed(code @ (CLOSE_REVOKED | CLOSE_FLOOD | CLOSE_ERASED)) => {
                self.tell_refused((*code == CLOSE_REVOKED).then_some(Why::Revoked));
                self.hold(self.options.max_wait_rejected);
            }
            _ => self.retry_later(self.options.max_wait),
        }
    }

    /// Espera eso, aunque entretanto haya algo que enviar o cambie la red. Un poco más de lo pedido, para que no
    /// vuelvan todos los equipos a la vez.
    fn hold(&mut self, wait: Duration) {
        let until = Instant::now() + wait.mul_f32(1.0 + luck() / 4.0);
        (self.held_until, self.retry_at) = (Some(until), Some(until));
    }

    fn retry_later(&mut self, max_wait: Duration) {
        self.retry_at = Some(Instant::now() + self.next_wait(max_wait));
    }

    /// Lo que toca esperar por un fallo más.
    fn next_wait(&mut self, max_wait: Duration) -> Duration {
        let wait = backoff(self.failures, self.options.first_wait, max_wait, luck());
        self.failures = self.failures.saturating_add(1);
        wait
    }

    fn tell_online(&mut self, online: bool) {
        if replace(&mut self.online, online) != online {
            (self.sink)(if online { CloudEvent::Online } else { CloudEvent::Offline });
        }
    }

    fn tell_refused(&mut self, why: Option<Why>) {
        if let Some(why) = why.filter(|why| self.refused != Some(*why)) {
            self.refused = Some(why);
            (self.sink)(CloudEvent::Refused(why));
        }
    }
}

/// Por qué se perdió una conexión.
#[derive(Debug)]
enum Lost {
    /// La cerró el servidor, con su código.
    Closed(u16),
    Broken(String),
}

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed(code) => write!(f, "la cerró el servidor ({code})"),
            Self::Broken(reason) => f.write_str(reason),
        }
    }
}

impl From<Error> for Lost {
    fn from(error: Error) -> Self {
        Self::Broken(error.to_string())
    }
}

/// Una conexión establecida.
struct Link {
    shared: Arc<Shared>,
    socket: Socket,
    opened: Instant,
    ping_every: Duration,
    next_ping: Instant,
    /// Latidos sin respuesta: cuándo salió cada uno y qué `flush` confirma.
    unanswered: VecDeque<(Instant, u64)>,
    /// Último `flush` que ya tiene su latido en camino.
    flushes_asked: u64,
    /// Se busca una mejor: lo que haya que enviar espera a esa.
    stale: bool,
    /// Contestó a un latido enviado después del último cambio de red.
    proven: bool,
    /// Hasta cuándo se espera a que conteste, si se está comprobando.
    checking: Option<Instant>,
    /// Queda algo por escribir que el sistema aún no admite.
    blocked: bool,
    /// Puede quedar algo ya leído de la red y sin atender.
    unread: bool,
}

impl Link {
    fn new(Opened { socket, ping }: Opened, shared: &Arc<Shared>, options: &Options) -> io::Result<Self> {
        let now = Instant::now();
        let state = shared.state.lock();
        // Si sustituye a otra, hereda los `flush` que aquella dejó a medias.
        let flushes_asked = if state.connected { state.flushes_done } else { state.flushes };
        drop(state);
        let ping_every = ping.unwrap_or(options.ping_every);
        let link = Self {
            shared: shared.clone(),
            socket,
            opened: now,
            ping_every,
            next_ping: now + ping_every,
            unanswered: VecDeque::new(),
            flushes_asked,
            stale: false,
            proven: true,
            checking: None,
            blocked: false,
            unread: false,
        };
        if let Some(tcp) = link.tcp() {
            // SAFETY: `Drop` lo retira antes de que el socket se cierre.
            unsafe { shared.poller.add(tcp, Event::none(0)) }?;
        }
        Ok(link)
    }

    fn tcp(&self) -> Option<&TcpStream> {
        match self.socket.get_ref() {
            MaybeTlsStream::Plain(tcp) => Some(tcp),
            MaybeTlsStream::Rustls(tls) => Some(tls.get_ref()),
            _ => None,
        }
    }

    fn arm(&self) -> io::Result<()> {
        let interest = Event::new(0, true, self.blocked);
        self.tcp().map_or(Ok(()), |tcp| self.shared.poller.modify(tcp, interest))
    }

    fn deadline(&self, options: &Options) -> Instant {
        if self.unread {
            return self.opened;
        }
        let pong = self.unanswered.front().map(|(sent, _)| *sent + options.pong_wait);
        [pong, self.checking].into_iter().flatten().fold(self.next_ping, Instant::min)
    }

    /// Que conteste ya, y que cuente quién hay.
    fn check(&mut self, options: &Options) {
        let now = Instant::now();
        (self.checking, self.next_ping) = (Some(now + options.check_wait), now);
        self.shared.state.lock().outbox.push_back((now, CloudUp::Who));
    }

    /// No contestó a tiempo. Lo dice una sola vez.
    fn check_failed(&mut self) -> bool {
        self.checking.take_if(|until| Instant::now() >= *until).is_some()
    }

    /// `searching`: hay un intento en marcha que podría sustituir a esta conexión.
    fn work(
        &mut self,
        options: &Options,
        searching: bool,
        sink: &mut impl FnMut(CloudEvent),
    ) -> Result<(), Lost> {
        self.send_waiting(options)?;
        self.receive(sink)?;
        if self.stale && self.proven && !searching {
            // No hay otra mejor y esta sigue viva.
            self.stale = false;
            self.send_waiting(options)?;
        }
        // Después de leer: tras una suspensión, la respuesta puede estar esperando.
        if self.unanswered.front().is_some_and(|(sent, _)| sent.elapsed() >= options.pong_wait) {
            return Err(Lost::Broken("no contesta a los latidos".into()));
        }
        self.blocked = would_block(self.socket.flush())?;
        Ok(())
    }

    fn send_waiting(&mut self, options: &Options) -> Result<(), Error> {
        let flushes = loop {
            let mut state = self.shared.state.lock();
            // Un cambio de red aún sin atender también deja atrás a esta conexión.
            self.stale |= state.network_changed;
            let next = if self.stale { None } else { state.outbox.pop_front() };
            let Some((queued, up)) = next else { break state.flushes };
            drop(state);
            if matches!(up, CloudUp::Send { .. }) && queued.elapsed() > options.message_ttl {
                continue;
            }
            let text = serde_json::to_string(&up).expect("CloudUp siempre es JSON válido");
            if let Err(e) = self.write(text) {
                self.shared.state.lock().outbox.push_front((queued, up));
                return Err(e);
            }
        };
        // Con la cola vacía, el próximo latido confirma los `flush` pedidos hasta
        // aquí. Si la cola espera a otra conexión, esta no puede confirmar nada.
        let flush = !self.stale && flushes > self.flushes_asked;
        if flush {
            self.flushes_asked = flushes;
        }
        if flush || Instant::now() >= self.next_ping {
            self.write(PING.to_owned())?;
            let now = Instant::now();
            self.unanswered.push_back((now, self.flushes_asked));
            self.next_ping = now + self.ping_every;
        }
        Ok(())
    }

    fn write(&mut self, text: String) -> Result<(), Error> {
        // Si no cabe ahora, queda en el búfer y sale con el próximo `flush`.
        would_block(self.socket.write(Message::text(text))).map(|_| ())
    }

    fn receive(&mut self, sink: &mut impl FnMut(CloudEvent)) -> Result<(), Lost> {
        // Con un tope, para que un servidor que no calla no acapare el hilo.
        for _ in 0..64 {
            let text = match self.socket.read() {
                Ok(Message::Text(text)) => text,
                Ok(Message::Close(frame)) => {
                    let _ = self.socket.flush();
                    return Err(Lost::Closed(frame.map_or(0, |f| f.code.into())));
                }
                Ok(_) => continue,
                Err(Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {
                    self.unread = false;
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            };
            if text.as_str() == PONG {
                if let Some((_, flush)) = self.unanswered.pop_front() {
                    if self.unanswered.is_empty() {
                        (self.proven, self.checking) = (true, None);
                    }
                    self.shared.state.lock().flushes_done = flush;
                    self.shared.flushed.notify_all();
                }
            } else if let Ok(down) = serde_json::from_str(&text) {
                sink(CloudEvent::Down(down));
            } else {
                log::warn!("el punto de encuentro envió algo que no se entiende");
            }
        }
        self.unread = true;
        Ok(())
    }

    /// Envía lo pendiente y se despide, sin esperar respuesta.
    fn close(mut self) {
        self.stale = false;
        self.shared.state.lock().network_changed = false;
        let _ = self.send_waiting(&Options::default());
        let _ = self.socket.close(None);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(tcp) = self.tcp() {
            let _ = self.shared.poller.delete(tcp);
        }
    }
}

fn is_revoke(up: &CloudUp, of: &DeviceId) -> bool {
    matches!(up, CloudUp::Revoke { id, .. } if id == of)
}

/// Convierte "ahora no cabe" en `true` y deja pasar los demás errores.
fn would_block(result: Result<(), Error>) -> Result<bool, Error> {
    match result {
        Ok(()) => Ok(false),
        Err(Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => Ok(true),
        Err(e) => Err(e),
    }
}

/// Lo que sale de un saludo que terminó bien.
struct Opened {
    socket: Socket,
    /// Cada cuánto pide el servidor que se lata.
    ping: Option<Duration>,
}

/// Una cabecera que es un número. Lo demás, como una fecha, es como si no viniera.
fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

/// Conecta y completa los saludos TLS y WebSocket. Bloquea.
fn open_socket(
    url: &str,
    auth: String,
    tls: Option<Connector>,
    abandoned: &dyn Fn() -> bool,
) -> Result<Opened, Failure> {
    let uri: Uri = url.parse().map_err(|_| Failure::Unreachable("la dirección no es válida".into()))?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let host = uri.host().unwrap_or_default().trim_matches(['[', ']']);
    let addrs: Vec<_> = (host, port).to_socket_addrs()?.collect();
    let stream = dial(&addrs, abandoned)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_WAIT))?;
    stream.set_write_timeout(Some(HANDSHAKE_WAIT))?;

    let request =
        ClientRequestBuilder::new(uri).with_header(AUTH_HEADER, auth).with_header("User-Agent", AGENT);
    let config = WebSocketConfig::default()
        .read_buffer_size(16 * 1024)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_UNREAD)
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, answer) = match client_tls_with_config(request, stream, Some(config), tls) {
        Ok(opened) => opened,
        Err(HandshakeError::Failure(Error::Http(answer))) => {
            return Err(Failure::Refused(Refusal::read(answer.status().as_u16(), answer.headers())));
        }
        Err(HandshakeError::Failure(e)) => {
            // Va al registro. Lo que sigue es de quién es el certificado, y el de otro, como el portal de un hotel,
            // diría dónde estuvo la persona.
            let reason = e.to_string();
            return Err(Failure::Unreachable(reason.split(" for name ").next().unwrap_or_default().into()));
        }
        Err(HandshakeError::Interrupted(_)) => return Err(io::Error::from(ErrorKind::TimedOut).into()),
    };
    match socket.get_ref() {
        MaybeTlsStream::Plain(tcp) => tcp.set_nonblocking(true)?,
        MaybeTlsStream::Rustls(tls) => tls.get_ref().set_nonblocking(true)?,
        _ => {}
    }
    let ping = number(answer.headers(), PING_HEADER);
    let ping = ping.map(|secs| Duration::from_secs(secs.clamp(*PING_SECS.start(), *PING_SECS.end())));
    Ok(Opened { socket, ping })
}

/// Conecta con la primera dirección que conteste. Da una vuelta rápida antes de
/// insistir: si la red anuncia IPv6 y no funciona, no hay que esperar a que se
/// rinda para probar con IPv4.
fn dial(addrs: &[SocketAddr], abandoned: &dyn Fn() -> bool) -> io::Result<TcpStream> {
    let mut error = io::Error::new(ErrorKind::NotFound, "el nombre no tiene direcciones");
    for patience in [Duration::from_millis(400), Duration::from_secs(4)] {
        for addr in addrs {
            if abandoned() {
                return Err(io::Error::other("intento abandonado"));
            }
            match TcpStream::connect_timeout(addr, patience) {
                Ok(stream) => return Ok(stream),
                Err(e) => error = e,
            }
        }
    }
    Err(error)
}

/// Un número al azar de 0 a 1.
fn luck() -> f32 {
    u16::from_le_bytes(random()) as f32 / u16::MAX as f32
}

/// Se duplica con cada fallo y varía un 25 % según `luck` (de 0 a 1), sin salir
/// de `first..=max`.
fn backoff(failures: u32, first: Duration, max: Duration, luck: f32) -> Duration {
    let base = first.saturating_mul(1 << failures.min(20)).min(max);
    base.mul_f32(0.75 + luck / 2.0).max(first).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{is_pass, is_signed_by};
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use crossbeam_channel::{bounded, Receiver};
    use mirror_proto::signal::FarewellReason;
    use std::net::TcpListener;
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};
    use tungstenite::protocol::CloseFrame;
    use tungstenite::{accept_hdr, http};

    const OTHER: DeviceId = DeviceId([8; 16]);
    const PATIENCE: Duration = Duration::from_secs(10);
    const HOUR: Duration = Duration::from_secs(3600);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn pc() -> Identity {
        Identity::from_seed(&IdentitySeed([9; 32]))
    }

    fn phone() -> Identity {
        Identity::from_seed(&IdentitySeed([2; 32]))
    }

    /// Un celular con el pase de su PC.
    fn with_pass(url: String) -> CloudAccess {
        let pass = URL_SAFE_NO_PAD.encode(pc().cloud_pass(phone().id()));
        CloudAccess { url, pass: Some((pc().public_key(), pass)) }
    }

    /// Tiempos cortos y latidos lejanos: cada prueba acerca los que le interesan.
    fn fast() -> Options {
        Options {
            ping_every: Duration::from_secs(60),
            first_wait: Duration::from_millis(20),
            max_wait: Duration::from_millis(100),
            max_wait_rejected: Duration::from_millis(100),
            max_wait_broken: Duration::from_millis(100),
            calm: Duration::from_millis(20),
            ..Options::default()
        }
    }

    fn spawn(url: String, options: Options) -> (CloudLink, Receiver<CloudEvent>) {
        spawn_as(with_pass(url), options)
    }

    fn spawn_as(access: CloudAccess, options: Options) -> (CloudLink, Receiver<CloudEvent>) {
        let (sender, events) = unbounded();
        let sink = move |event| drop(sender.send(event));
        (CloudLink::spawn_with(options, access, phone(), pc().id(), DeviceKind::Phone, sink), events)
    }

    fn next(events: &Receiver<CloudEvent>) -> CloudEvent {
        events.recv_timeout(PATIENCE).expect("no llegó ningún aviso")
    }

    fn message(text: &str) -> CloudUp {
        CloudUp::Send { to: OTHER, d: text.into() }
    }

    fn json(up: &CloudUp) -> String {
        serde_json::to_string(up).unwrap()
    }

    /// El lado del servidor, manejado paso a paso por la propia prueba.
    struct Server {
        listener: TcpListener,
    }

    impl Server {
        fn new() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            Self { listener }
        }

        fn url(&self) -> String {
            format!("http://{}", self.listener.local_addr().unwrap())
        }

        fn try_connection(&self, wait: Duration) -> Option<TcpStream> {
            let start = Instant::now();
            loop {
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(PATIENCE)).unwrap();
                        return Some(stream);
                    }
                    Err(_) if start.elapsed() >= wait => return None,
                    Err(_) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        }

        fn connection(&self) -> TcpStream {
            self.try_connection(PATIENCE).expect("nadie se conectó")
        }

        fn accept(&self) -> Visitor {
            self.accept_with(&[])
        }

        fn accept_with(&self, headers: &[(&'static str, &str)]) -> Visitor {
            let mut caller = None;
            let check = |request: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
                caller = Some(read_auth(request));
                for (name, value) in headers {
                    response.headers_mut().insert(*name, value.parse().unwrap());
                }
                Ok(response)
            };
            let socket = accept_hdr(self.connection(), check).map_err(|e| e.to_string()).unwrap();
            Visitor { socket, caller: caller.unwrap() }
        }

        fn refuse(&self, status: u16, headers: &[(&str, &str)]) -> Caller {
            let mut caller = None;
            let refuse = |request: &Request, _: Response| -> Result<Response, ErrorResponse> {
                caller = Some(read_auth(request));
                let answer = http::Response::builder().status(status);
                let answer =
                    headers.iter().fold(answer, |answer, (name, value)| answer.header(*name, *value));
                Err(answer.body(None).unwrap())
            };
            assert!(matches!(accept_hdr(self.connection(), refuse), Err(HandshakeError::Failure(_))));
            caller.unwrap()
        }

        /// Que diga que está mal la hora, y que son las `server_ms`.
        fn correct(&self, server_ms: u64) -> Caller {
            self.refuse(401, &[(WHY_HEADER, "clock"), (TIME_HEADER, &server_ms.to_string())])
        }
    }

    #[derive(Debug, PartialEq)]
    struct Caller {
        group: DeviceId,
        id: DeviceId,
        kind: DeviceKind,
        ts_ms: u64,
    }

    /// Lo mismo que comprueba el servidor de verdad: ruta, identidad, firma y pase.
    fn read_auth(request: &Request) -> Caller {
        fn bytes<const N: usize>(text: &str) -> [u8; N] {
            URL_SAFE_NO_PAD.decode(text).unwrap().try_into().unwrap()
        }
        let header = |name: &str| request.headers()[name].to_str().unwrap();
        assert_eq!(header("user-agent"), AGENT);
        assert_eq!(request.uri().path(), "/v2/ws");
        let json = URL_SAFE_NO_PAD.decode(header(AUTH_HEADER)).unwrap();
        let CloudAuth { v: 2, kind, pk, ts_ms, sig, pc, pass } = serde_json::from_slice(&json).unwrap()
        else {
            panic!("otra versión")
        };
        let (pk, owner) = (bytes(&pk), pc.as_deref().map(bytes));
        let (id, group) = (DeviceId::from_public_key(&pk), DeviceId::from_public_key(&owner.unwrap_or(pk)));
        if let Some(owner) = owner {
            assert!(is_pass(&owner, id, &bytes(&pass.unwrap())), "el pase no vale");
        }
        let text = CloudAuth::signed_text(header("host"), group, id, kind, ts_ms);
        assert!(is_signed_by(&pk, text.as_bytes(), &bytes(&sig)), "la firma no vale");
        Caller { group, id, kind, ts_ms }
    }

    struct Visitor {
        socket: WebSocket<TcpStream>,
        caller: Caller,
    }

    impl Visitor {
        /// El siguiente texto que envía el equipo, latidos incluidos.
        fn read(&mut self) -> String {
            loop {
                match self.socket.read().expect("se cortó la conexión") {
                    Message::Text(text) => return text.to_string(),
                    Message::Close(_) => panic!("cerró la conexión"),
                    _ => {}
                }
            }
        }

        fn say(&mut self, text: impl Into<String>) {
            self.socket.send(Message::text(text.into())).unwrap();
        }

        /// El servidor la cierra con ese código, y el equipo se entera.
        fn kick(&mut self, code: u16) {
            self.socket.close(Some(CloseFrame { code: code.into(), reason: "".into() })).unwrap();
            while let Ok(Message::Text(_)) = self.socket.read() {}
        }

        /// Si se cerró; antes puede haber preguntado si seguía viva.
        fn is_gone(&mut self) -> bool {
            loop {
                match self.socket.read() {
                    Ok(Message::Text(text)) if text.as_str() == PING => {}
                    other => return matches!(other, Err(_) | Ok(Message::Close(_))),
                }
            }
        }
    }

    #[test]
    fn nube_reconecta() {
        for politely in [true, false] {
            let server = Server::new();
            let (link, events) = spawn(server.url(), fast());

            let mut first = server.accept();
            assert_eq!(next(&events), CloudEvent::Online);
            assert!(unix_ms().abs_diff(first.caller.ts_ms) < 5000);
            if politely {
                first.socket.close(None).unwrap();
                assert!(first.is_gone());
            }
            drop(first);
            assert_eq!(next(&events), CloudEvent::Offline);

            let mut second = server.accept();
            assert_eq!(next(&events), CloudEvent::Online);
            let down = CloudDown::Msg { from: OTHER, d: "abc".into() };
            second.say(serde_json::to_string(&down).unwrap());
            assert_eq!(next(&events), CloudEvent::Down(down));
            link.send(message("def"));
            assert_eq!(second.read(), json(&message("def")));
        }
    }

    /// Un servidor en malas manos puede no leer nada, o inventarse equipos sin fin para que el PC los eche. Lo que
    /// se le quiere decir espera en la memoria.
    #[test]
    fn un_servidor_que_no_lee_no_llena_la_memoria() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let _deaf = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        for _ in 0..4_000 {
            link.send(message(&"a".repeat(8_000)));
        }
        assert_eq!(next(&events), CloudEvent::Offline, "se siguió guardando todo");

        let (link, _events) = spawn("http://127.0.0.1:9".into(), fast());
        for _ in 0..1_000 {
            link.send(CloudUp::Revoke { id: DeviceId(random()), pair: None, sig: None });
        }
        assert!(link.shared.state.lock().outbox.len() <= MAX_STRANGERS);
    }

    #[test]
    fn sigue_conectada_mientras_contesten_a_los_latidos() {
        let server = Server::new();
        let (_link, events) =
            spawn(server.url(), Options { ping_every: Duration::from_millis(30), ..fast() });
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        for _ in 0..10 {
            assert_eq!(visitor.read(), PING);
            visitor.say(PONG);
        }
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn sin_respuesta_al_latido_reconecta() {
        let server = Server::new();
        let ping_every = Duration::from_millis(50);
        let pong_wait = Duration::from_millis(300);
        let (_link, events) = spawn(server.url(), Options { ping_every, pong_wait, ..fast() });
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        let start = Instant::now();
        // Que lleguen otras cosas no demuestra que lo nuestro salga.
        visitor.say(r#"{"t":"presence","members":[]}"#);
        assert_eq!(next(&events), CloudEvent::Down(CloudDown::Presence { members: vec![] }));
        assert_eq!(next(&events), CloudEvent::Offline);
        assert!(start.elapsed() >= Duration::from_millis(300), "{:?}", start.elapsed());
        server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
    }

    #[test]
    fn con_la_hora_mal_puesta_tambien_entra() {
        const DAYS_3: u64 = 3 * 24 * 60 * 60 * 1000;
        // Que el servidor diga "faltan 3 días" equivale a que este equipo atrase 3 días.
        let server = Server::new();
        let slow = Duration::from_secs(60);
        let (_link, events) =
            spawn(server.url(), Options { first_wait: slow, max_wait_rejected: slow, ..fast() });
        let first = server.correct(unix_ms() + DAYS_3);
        assert!(unix_ms().abs_diff(first.ts_ms) < 5000);
        let second = server.accept();
        assert!(
            (unix_ms() + DAYS_3).abs_diff(second.caller.ts_ms) < 5000,
            "debe corregirse y entrar enseguida"
        );
        assert_eq!(next(&events), CloudEvent::Online);
    }

    #[test]
    fn un_rechazo_no_se_convierte_en_insistencia() {
        let server = Server::new();
        let wait = Duration::from_millis(600);
        let (_link, events) =
            spawn(server.url(), Options { first_wait: wait, max_wait_rejected: wait, ..fast() });
        // Aunque traiga la hora: si ya era correcta, repetirlo no cambia nada.
        for _ in 0..3 {
            server.correct(unix_ms());
            assert!(server.try_connection(Duration::from_millis(200)).is_none());
        }
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [CloudEvent::Refused(Why::Clock)]);
        server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
    }

    #[test]
    fn el_cambio_de_red_reconecta_sin_perder_nada() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let mut current = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        // Muchas veces: el aviso puede llegar en cualquier punto de la vuelta del hilo.
        for i in 0..50 {
            link.network_changed();
            // Lo que se envíe desde ya no se confía a la conexión vieja.
            link.send(message(&i.to_string()));
            let mut new = server.accept();
            assert_eq!(new.read(), json(&message(&i.to_string())));
            assert!(current.is_gone(), "la vieja se cierra al tener la nueva");
            current = new;
        }
        current.say(r#"{"t":"offline","id":"aaaaaaaaaaaaaaaaaaaaaaaaaa"}"#);
        let expected = CloudDown::Offline { id: DeviceId([0; 16]) };
        assert_eq!(next(&events), CloudEvent::Down(expected), "sin avisos de corte por el camino");
    }

    #[test]
    fn flush_no_da_por_entregado_lo_que_espera_a_la_conexion_nueva() {
        let server = Server::new();
        let ping_every = Duration::from_millis(20);
        let (link, events) = spawn(server.url(), Options { ping_every, ..fast() });
        let mut old = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        let old_side = std::thread::spawn(move || {
            // La vieja sigue contestando a los latidos hasta que la sustituyen.
            while let Ok(Message::Text(text)) = old.socket.read() {
                assert_eq!(text.as_str(), PING, "no debe recibir nada más");
                let _ = old.socket.send(Message::text(PONG));
            }
        });
        link.network_changed();
        link.send(message("importante"));
        let handshake = server.connection();
        let start = Instant::now();
        assert!(!link.flush(Duration::from_millis(200)), "aún no ha salido");
        assert!(start.elapsed() >= Duration::from_millis(190));
        let new_side = std::thread::spawn(move || {
            let mut new = tungstenite::accept(handshake).map_err(|e| e.to_string()).unwrap();
            assert_eq!(new.read().unwrap(), Message::text(json(&message("importante"))));
            while let Ok(Message::Text(text)) = new.read() {
                assert_eq!(text.as_str(), PING);
                let _ = new.send(Message::text(PONG));
            }
        });
        assert!(link.flush(PATIENCE));
        drop(link);
        old_side.join().unwrap();
        new_side.join().unwrap();
    }

    #[test]
    fn que_el_servidor_retire_primero_la_vieja_no_es_un_corte() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let mut old = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        let mut replace = |new_works: bool| {
            link.network_changed();
            let handshake = server.connection();
            // El servidor de verdad cierra la anterior antes de aceptar la nueva.
            old.kick(CLOSE_REPLACED);
            if new_works {
                old.socket = tungstenite::accept(handshake).map_err(|e| e.to_string()).unwrap();
                old.say(r#"{"t":"presence","members":[]}"#);
            }
        };
        for _ in 0..5 {
            replace(true);
            assert_eq!(next(&events), CloudEvent::Down(CloudDown::Presence { members: vec![] }));
        }
        replace(false);
        assert_eq!(next(&events), CloudEvent::Offline, "ahora sí: ni la vieja ni la nueva");
    }

    #[test]
    fn si_la_red_nueva_no_sirve_conserva_la_conexion() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let mut old = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        link.network_changed();
        drop(server.connection());
        link.send(message("sigue por aquí"));
        assert_eq!(old.read(), PING, "primero comprueba que siga viva");
        old.say(PONG);
        assert_eq!(old.read(), json(&message("sigue por aquí")));
        assert!(events.try_recv().is_err());
        assert!((0..20).any(|_| server.try_connection(ms(500)).is_none()), "ya no busca otra");
    }

    /// El aviso de cambio llega antes de que la red nueva funcione, y la conexión vieja
    /// ya no lleva a ningún sitio aunque el sistema aún no lo sepa.
    #[test]
    fn si_la_red_nueva_tarda_no_se_confia_en_la_conexion_vieja() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let old = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        link.network_changed();
        for _ in 0..3 {
            drop(server.connection());
        }
        link.send(message("hola"));
        let start = Instant::now();
        let mut new = server.accept();
        assert_eq!(new.read(), json(&message("hola")), "no se perdió por la vieja");
        assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());
        assert!(events.try_recv().is_err(), "sin avisos de corte por el camino");
        drop(old);

        // Aunque la espera ya sea larga, querer enviar algo adelanta el próximo intento.
        let server = Server::new();
        let slow = Duration::from_secs(60);
        let (link, events) = spawn(server.url(), Options { first_wait: slow, max_wait: slow, ..fast() });
        let _old = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        link.network_changed();
        drop(server.connection());
        assert!(server.try_connection(Duration::from_millis(100)).is_none());
        link.send(message("ya"));
        assert_eq!(server.accept().read(), json(&message("ya")));
    }

    #[test]
    fn el_cambio_de_red_no_espera_a_un_intento_colgado() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let _hung = server.connection();
        std::thread::sleep(Duration::from_millis(1100));
        let start = Instant::now();
        link.network_changed();
        server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        assert!(start.elapsed() < Duration::from_millis(1000), "{:?}", start.elapsed());
    }

    /// Acepta conexiones hasta que una quede en uso y dice cuántas hicieron falta.
    fn accept_until_online(server: &Server, events: &Receiver<CloudEvent>) -> usize {
        for count in 1..20 {
            let _visitor = server.accept();
            match events.recv_timeout(Duration::from_millis(300)) {
                Ok(event) => {
                    assert_eq!(event, CloudEvent::Online);
                    return count;
                }
                Err(_) => continue,
            }
        }
        panic!("no llegó a conectar");
    }

    #[test]
    fn una_rafaga_de_cambios_de_red_no_impide_conectar() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        for _ in 0..10 {
            link.network_changed();
            std::thread::sleep(Duration::from_millis(10));
        }
        let count = accept_until_online(&server, &events);
        assert!(count <= 2, "{count} conexiones");
    }

    #[test]
    fn un_intento_colgado_se_abandona() {
        let server = Server::new();
        let attempt = Duration::from_millis(500);
        let (_link, events) = spawn(server.url(), Options { attempt, ..fast() });
        let _hung = server.connection();
        accept_until_online(&server, &events);
    }

    #[test]
    fn lo_enviado_antes_de_conectar_sale_al_conectar() {
        let server = Server::new();
        let ttl = Duration::from_secs(1);
        let (link, events) = spawn(server.url(), Options { message_ttl: ttl, ..fast() });
        let allow =
            CloudUp::Allow { id: OTHER, pk: "x".into(), kind: DeviceKind::Phone, pair: "union".into() };
        link.send(allow.clone());
        link.send(CloudUp::Farewell { reason: FarewellReason::Suspend });
        link.send(message("viejo"));
        std::thread::sleep(ttl + Duration::from_millis(100));
        link.send(message("reciente"));
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        assert_eq!(visitor.read(), json(&allow), "admitir a un equipo no caduca");
        assert_eq!(visitor.read(), json(&message("reciente")), "una despedida o un saludo viejos, sí");
        // Lo último que se dijo de un equipo es lo que vale.
        drop(visitor);
        assert_eq!(next(&events), CloudEvent::Offline);
        link.send(CloudUp::Revoke { id: OTHER, pair: None, sig: None });
        link.send(allow.clone());
        let mut visitor = server.accept();
        assert_eq!(visitor.read(), json(&allow));
    }

    /// El PC olvida a un celular justo cuando llega la lista de quién hay, en la que todavía sale: ya es un
    /// desconocido, y se le echa otra vez. Eso no puede borrar la constancia de que se le olvidó.
    #[test]
    fn echar_a_un_desconocido_no_borra_la_constancia_de_haberlo_olvidado() {
        let signed = CloudUp::Revoke { id: OTHER, pair: Some("union".into()), sig: Some("firma".into()) };
        let plain = CloudUp::Revoke { id: OTHER, pair: None, sig: None };
        for order in [[&signed, &plain], [&plain, &signed]] {
            let server = Server::new();
            let (link, _events) = spawn(server.url(), fast());
            order.into_iter().for_each(|up| link.send(up.clone()));
            link.send(message("nada más"));
            let mut visitor = server.accept();
            assert_eq!([visitor.read(), visitor.read()], [json(&signed), json(&message("nada más"))]);
        }
    }

    #[test]
    fn no_acumula_mas_de_lo_que_el_servidor_admite_de_golpe() {
        let server = Server::new();
        let (link, _events) = spawn(server.url(), fast());
        for i in 0..100 {
            link.send(message(&i.to_string()));
        }
        let mut visitor = server.accept();
        let first = visitor.read();
        assert_eq!(first, json(&message("84")), "se quedan los 16 últimos");
    }

    #[test]
    fn querer_enviar_algo_adelanta_la_reconexion() {
        let server = Server::new();
        let slow = Duration::from_secs(60);
        let (link, _events) =
            spawn(server.url(), Options { first_wait: slow, max_wait_rejected: slow, ..fast() });
        server.refuse(403, &[]);
        assert!(server.try_connection(Duration::from_millis(100)).is_none());
        link.send(message("hola"));
        assert_eq!(server.accept().read(), json(&message("hola")));
    }

    #[test]
    fn flush_espera_a_que_el_servidor_lo_tenga() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        assert!(!link.flush(PATIENCE), "sin conexión no hay nada que esperar");
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);

        let start = Instant::now();
        link.send(CloudUp::Farewell { reason: FarewellReason::Shutdown });
        assert!(!link.flush(Duration::from_millis(100)), "nadie contestó");
        assert!(start.elapsed() >= Duration::from_millis(95));

        let server_side = std::thread::spawn(move || {
            assert_eq!(visitor.read(), r#"{"t":"farewell","reason":"shutdown"}"#);
            assert_eq!(visitor.read(), PING);
            assert_eq!(visitor.read(), json(&message("otra")));
            assert_eq!(visitor.read(), PING);
            // La primera respuesta es para el primer latido: aún no confirma lo segundo.
            visitor.say(PONG);
            std::thread::sleep(Duration::from_millis(100));
            visitor.say(PONG);
            visitor
        });
        link.send(message("otra"));
        let start = Instant::now();
        assert!(link.flush(PATIENCE));
        assert!(start.elapsed() >= Duration::from_millis(90), "{:?}", start.elapsed());

        // Si la conexión se cae mientras se espera, no hay que agotar el plazo.
        let visitor = server_side.join().unwrap();
        let cut = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(visitor);
        });
        let start = Instant::now();
        assert!(!link.flush(PATIENCE));
        assert!(start.elapsed() < Duration::from_secs(5));
        cut.join().unwrap();
    }

    #[test]
    fn mensajes_sin_sentido_se_ignoran() {
        let server = Server::new();
        let (_link, events) = spawn(server.url(), fast());
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        for text in
            ["", "{", "null", "[]", r#"{"t":"nuevo"}"#, r#"{"t":"msg"}"#, r#"{"t":"offline","id":"x"}"#]
        {
            visitor.say(text);
        }
        visitor.socket.send(Message::binary(vec![0xFF; 100])).unwrap();
        visitor.socket.send(Message::Ping(vec![1, 2, 3].into())).unwrap();
        visitor.say(r#"{"t":"error","code":"rate_limited"}"#);
        let expected = CloudDown::Error { code: CloudErrorCode::RateLimited };
        assert_eq!(next(&events), CloudEvent::Down(expected));
        // Un mensaje desmesurado no se guarda en memoria: se corta y se vuelve a entrar.
        let _ = visitor.socket.send(Message::text("x".repeat(2 << 20)));
        assert_eq!(next(&events), CloudEvent::Offline);
        server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
    }

    /// Certificado propio para 127.0.0.1 y su clave. Solo sirven para esta prueba.
    const TLS_CERT: &str =
        "MIIBhjCCAS2gAwIBAgIUVkhbShDn+04cRJ6I8eeTsA+pz3wwCgYIKoZIzj0EAwIwETEPMA0GA1UEAwwGcHJ1ZWJhMCAXDTIw\
        MDEwMTAwMDAwMFoYDzIxMjAwMTAxMDAwMDAwWjARMQ8wDQYDVQQDDAZwcnVlYmEwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNC\
        AARZrYZNgmU6Yeaq/q9tJeIpUhVkE2zhoImcsqKlvQw+pCZ09Vkvkf+zDMkishQsTl/v5UNGhzHyNqENuvKLMT1Ao2EwXzAd\
        BgNVHQ4EFgQUU+GW+TzR1qWEECs0TpF0JHbaFjYwHwYDVR0jBBgwFoAUU+GW+TzR1qWEECs0TpF0JHbaFjYwDwYDVR0RBAgw\
        BocEfwAAATAMBgNVHRMBAf8EAjAAMAoGCCqGSM49BAMCA0cAMEQCIDF4e3t3Xuw+HD0UgjXtiR2JQRs1Hr21w8ISZ7BqaB88\
        AiASBrqN5I7vbMQOLRLPkJIeCuxSiZbPwIO9mnwAT2CN1w==";
    const TLS_KEY: &str =
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgQ9Hi18fUZWXDbCLbfwHielWv49oH0YZ+AsysatUencShRANC\
        AARZrYZNgmU6Yeaq/q9tJeIpUhVkE2zhoImcsqKlvQw+pCZ09Vkvkf+zDMkishQsTl/v5UNGhzHyNqENuvKLMT1A";

    fn tls() -> (Arc<rustls::ClientConfig>, Arc<rustls::ServerConfig>) {
        use base64::engine::general_purpose::STANDARD;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        let certificate = CertificateDer::from(STANDARD.decode(TLS_CERT).unwrap());
        let key = PrivateKeyDer::try_from(STANDARD.decode(TLS_KEY).unwrap()).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate.clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap();
        (Arc::new(client), Arc::new(server))
    }

    #[test]
    fn por_tls_no_se_atasca_ni_pierde_nada() {
        let server = Server::new();
        let (client_config, server_config) = tls();
        let url = server.url().replace("http:", "https:");
        let (link, events) = spawn(url.clone(), Options { tls: Some(client_config), ..fast() });
        let session = rustls::ServerConnection::new(server_config).unwrap();
        let stream = rustls::StreamOwned::new(session, server.connection());
        let mut socket = tungstenite::accept(stream).map_err(|e| e.to_string()).unwrap();
        assert_eq!(next(&events), CloudEvent::Online);

        // Muchos de golpe: varios viajan en el mismo registro TLS, y a partir de
        // ahí el sistema ya no avisa de que queda algo por leer.
        for i in 0..500 {
            let down = CloudDown::Msg { from: OTHER, d: i.to_string() };
            socket.write(Message::text(serde_json::to_string(&down).unwrap())).unwrap();
        }
        socket.flush().unwrap();
        for i in 0..500 {
            assert_eq!(next(&events), CloudEvent::Down(CloudDown::Msg { from: OTHER, d: i.to_string() }));
        }

        // Más de lo que cabe en los búferes del sistema mientras el servidor no lee.
        let big = |i: usize| message(&format!("{i}-{}", "x".repeat(8000)));
        for i in 0..1000 {
            link.send(big(i));
        }
        std::thread::sleep(Duration::from_millis(300));
        for i in 0..1000 {
            assert_eq!(socket.read().unwrap(), Message::text(json(&big(i))));
        }
        assert!(events.try_recv().is_err(), "ni un corte");

        // Sin el certificado de prueba no debe fiarse del servidor.
        drop(link);
        let (_link, events) = spawn(url, fast());
        let (_, server_config) = tls();
        let session = rustls::ServerConnection::new(server_config).unwrap();
        let stream = rustls::StreamOwned::new(session, server.connection());
        assert!(tungstenite::accept(stream).is_err());
        assert!(events.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn el_motivo_no_cuenta_de_quien_es_el_certificado() {
        let server = Server::new();
        let (client_config, server_config) = tls();
        let url = server.url().replace("http://127.0.0.1", "wss://localhost");
        let connector = Connector::Rustls(client_config);
        let work = move || open_socket(&url, String::new(), Some(connector), &|| false).err();
        let result = std::thread::spawn(work);
        let session = rustls::ServerConnection::new(server_config).unwrap();
        assert!(tungstenite::accept(rustls::StreamOwned::new(session, server.connection())).is_err());
        let Some(Failure::Unreachable(reason)) = result.join().unwrap() else { panic!("se fio de otro") };
        assert!(reason.ends_with("certificate not valid"), "{reason}");
    }

    #[test]
    fn al_soltarla_se_despide_del_servidor() {
        let server = Server::new();
        // Sin sitio para guardar avisos, el hilo se queda en cada uno hasta que se lee.
        let (sender, events) = bounded(0);
        let sink = move |event| drop(sender.send(event));
        let access = with_pass(server.url());
        let link = CloudLink::spawn_with(fast(), access, phone(), pc().id(), DeviceKind::Phone, sink);
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        visitor.say(r#"{"t":"presence","members":[]}"#);
        std::thread::sleep(Duration::from_millis(50));
        link.send(CloudUp::Revoke { id: OTHER, pair: None, sig: None });
        drop(link);
        assert_eq!(next(&events), CloudEvent::Down(CloudDown::Presence { members: vec![] }));
        assert_eq!(
            visitor.read(),
            json(&CloudUp::Revoke { id: OTHER, pair: None, sig: None }),
            "lo pendiente sale antes"
        );
        assert!(matches!(visitor.socket.read(), Ok(Message::Close(_))));
        assert!(events.recv_timeout(PATIENCE).is_err(), "el hilo termina y no avisa de nada más");
        assert!(server.try_connection(Duration::from_millis(200)).is_none());
    }

    #[test]
    fn una_direccion_que_no_contesta_no_retrasa_a_la_buena() {
        let good = TcpListener::bind("127.0.0.1:0").unwrap();
        // Windows insiste 2 s antes de dar por cerrado un puerto local.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let start = Instant::now();
        let stream = dial(&[closed, good.local_addr().unwrap()], &|| false).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), good.local_addr().unwrap());
        assert!(start.elapsed() < Duration::from_millis(1200), "{:?}", start.elapsed());
        assert!(dial(&[good.local_addr().unwrap()], &|| true).is_err(), "un intento abandonado no conecta");
    }

    #[test]
    fn la_espera_crece_de_medio_segundo_a_treinta() {
        let (first, max) = (Duration::from_millis(500), Duration::from_secs(30));
        for luck in [0.0, 0.3, 0.999] {
            let waits: Vec<_> = (0..40).map(|n| backoff(n, first, max, luck)).collect();
            assert!(waits.iter().all(|w| (first..=max).contains(w)), "{waits:?}");
            assert!(waits.windows(2).all(|w| w[0] <= w[1]), "{waits:?}");
            assert!(waits[0] < Duration::from_millis(700) && waits[10] > Duration::from_secs(20));
        }
        assert_ne!(backoff(3, first, max, 0.1), backoff(3, first, max, 0.9));
    }

    #[test]
    fn cada_uno_entra_con_lo_suyo() {
        let server = Server::new();
        let group = pc().id();
        for (access, me, kind) in [
            (CloudAccess { url: server.url(), pass: None }, pc(), DeviceKind::Pc),
            (with_pass(server.url()), phone(), DeviceKind::Phone),
        ] {
            let id = me.id();
            let _link = CloudLink::spawn_with(fast(), access, me, group, kind, |_| ());
            let caller = server.accept().caller;
            assert_eq!(caller, Caller { group, id, kind, ts_ms: caller.ts_ms });
        }
    }

    #[test]
    fn sin_pase_no_llama_a_nadie() {
        let server = Server::new();
        let access = CloudAccess { url: server.url(), pass: None };
        let (_link, _events) = spawn_as(access, fast());
        assert!(server.try_connection(ms(300)).is_none());
    }

    /// Lo que tarda en volver a llamar, aunque el equipo tenga prisa.
    fn comes_back(server: &Server, link: &CloudLink, since: Instant) -> (Duration, TcpStream) {
        loop {
            link.send(message("prisa"));
            if let Some(stream) = server.try_connection(ms(5)) {
                return (since.elapsed(), stream);
            }
            assert!(since.elapsed() < PATIENCE, "no volvió");
        }
    }

    /// Con la app abierta y el PC sin contestar salen varios mensajes por segundo: cada uno no puede ser otro
    /// intento. Tampoco encender la pantalla ni pasar de la Wi-Fi a los datos.
    #[test]
    fn lo_que_pide_esperar_el_servidor_se_respeta_aunque_haya_prisa() {
        let server = Server::new();
        let (link, _events) = spawn(server.url(), fast());
        for _ in 0..2 {
            server.refuse(429, &[(WHY_HEADER, "limit"), ("retry-after", "1")]);
            let since = Instant::now();
            while server.try_connection(ms(10)).is_none() {
                link.send(message("prisa"));
                link.check();
                link.network_changed();
                assert!(since.elapsed() < PATIENCE, "no volvió");
            }
            assert!(since.elapsed() >= ms(900), "{:?}", since.elapsed());
        }
        // Sin plazo, lo que haya que enviar tampoco adelanta nada hasta que pase un rato.
        let server = Server::new();
        let slow = Options { first_wait: HOUR, max_wait_rejected: HOUR, calm: ms(500), ..fast() };
        let (link, _events) = spawn(server.url(), slow);
        server.refuse(403, &[(WHY_HEADER, "member")]);
        let (time, _) = comes_back(&server, &link, Instant::now());
        assert!((ms(450)..PATIENCE).contains(&time), "{time:?}");
    }

    /// Desinstalaron Slipcast del PC, y el celular sigue en uso: encender la pantalla cien veces al día no puede ser
    /// llamar cien veces a un grupo que ya no existe.
    #[test]
    fn mirar_el_celular_no_adelanta_nada_si_el_servidor_dijo_que_no() {
        let server = Server::new();
        let slow = Options { first_wait: HOUR, max_wait_rejected: HOUR, calm: ms(50), ..fast() };
        let (link, _events) = spawn(server.url(), slow);
        server.refuse(403, &[(WHY_HEADER, "group")]);
        std::thread::sleep(ms(100));
        for _ in 0..5 {
            link.check();
            link.network_changed();
            assert!(server.try_connection(ms(50)).is_none());
        }
        // Querer hablar con el PC, sí.
        link.send(message("hola"));
        assert_eq!(server.accept().read(), json(&message("hola")));
    }

    #[test]
    fn un_plazo_absurdo_ni_desata_una_avalancha_ni_deja_fuera_para_siempre() {
        let read = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert("retry-after", value.parse().unwrap());
            Refusal::read(429, &headers).retry
        };
        assert_eq!(read("60"), Some(Duration::from_secs(60)));
        assert_eq!(read(&u64::MAX.to_string()), Some(24 * HOUR));
        for bad in ["", "-1", "1.5", "Wed, 23 Dec 2026 20:00:00 GMT", "99999999999999999999999"] {
            assert_eq!(read(bad), None, "{bad}");
        }
        // Con un cero, la espera es la de siempre: cada vez mayor.
        let server = Server::new();
        let slow = Options { first_wait: ms(150), max_wait_rejected: HOUR, calm: ms(300), ..fast() };
        let (_link, _events) = spawn(server.url(), slow);
        server.refuse(429, &[("retry-after", "0")]);
        for least in [ms(140), ms(200)] {
            let since = Instant::now();
            server.refuse(429, &[("retry-after", "0")]);
            assert!(since.elapsed() >= least, "{:?}", since.elapsed());
        }
    }

    /// Lo olvidó y lo volvió a unir enseguida: el servidor le dijo que esperase seis horas justo antes de enterarse.
    #[test]
    fn si_el_pc_lo_acoge_no_espera_lo_que_pidio_el_servidor() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        server.refuse(403, &[(WHY_HEADER, "revoked"), ("retry-after", "21600")]);
        assert_eq!(next(&events), CloudEvent::Refused(Why::Revoked));
        assert!(server.try_connection(ms(200)).is_none());
        link.welcome();
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        // Ya dentro, no hay nada que hacer.
        link.welcome();
        assert!(server.try_connection(ms(200)).is_none());
        link.send(message("hola"));
        assert_eq!(visitor.read(), json(&message("hola")));
    }

    #[test]
    fn cuenta_una_vez_por_que_no_le_dejan_entrar() {
        let server = Server::new();
        let (_link, events) = spawn(server.url(), fast());
        for why in ["closed", "closed", "revoked", "revoked", "closed"] {
            server.refuse(403, &[(WHY_HEADER, why)]);
        }
        server.refuse(403, &[]);
        let mut visitor = server.accept();
        visitor.kick(CLOSE_STALE);
        server.refuse(403, &[(WHY_HEADER, "closed")]);
        let (closed, revoked) = (CloudEvent::Refused(Why::Closed), CloudEvent::Refused(Why::Revoked));
        let expected =
            [closed.clone(), revoked, closed.clone(), CloudEvent::Online, CloudEvent::Offline, closed];
        assert_eq!(expected.each_ref().map(|_| next(&events)), expected);
    }

    /// Dos PC clonados del mismo disco tienen la misma identidad, y el servidor solo deja una conexión: la última.
    #[test]
    fn dos_equipos_con_la_misma_identidad_no_se_echan_sin_parar() {
        let server = Server::new();
        let options = Options { duel_wait: ms(100), max_duel_wait: ms(500), ..fast() };
        let (link, events) = spawn(server.url(), options);
        let mut visitor = server.accept();
        for least in [ms(100), ms(200), ms(400), ms(500), ms(500)] {
            visitor.kick(CLOSE_REPLACED);
            let since = Instant::now();
            assert_eq!((next(&events), next(&events)), (CloudEvent::Online, CloudEvent::Offline));
            let (time, lost) = comes_back(&server, &link, since);
            assert!(time >= least - ms(10), "{time:?} en vez de {least:?}");
            // Esa se pierde, y la siguiente es la buena.
            drop(lost);
            visitor = server.accept();
        }
        // Si después dura un buen rato es que el otro se fue: se empieza de nuevo.
        std::thread::sleep(ms(550));
        visitor.kick(CLOSE_REPLACED);
        let since = Instant::now();
        server.accept();
        assert!(since.elapsed() < ms(400), "{:?}", since.elapsed());
    }

    /// Un saludo que se dio por perdido puede llegar después que el siguiente. No es otro equipo.
    #[test]
    fn si_lo_echa_un_intento_suyo_que_se_retraso_vuelve_enseguida() {
        let server = Server::new();
        let (_link, _events) = spawn(server.url(), Options { attempt: SETTLE, ..fast() });
        let _late = server.connection();
        let mut visitor = server.accept();
        visitor.kick(CLOSE_REPLACED);
        let since = Instant::now();
        server.accept();
        assert!(since.elapsed() < SETTLE, "{:?}", since.elapsed());
    }

    #[test]
    fn a_quien_echan_de_verdad_se_toma_su_tiempo() {
        for (code, why) in [(CLOSE_REVOKED, Some(Why::Revoked)), (CLOSE_FLOOD, None), (CLOSE_ERASED, None)] {
            let server = Server::new();
            let (link, events) = spawn(server.url(), Options { max_wait_rejected: ms(500), ..fast() });
            let mut visitor = server.accept();
            visitor.kick(code);
            let (time, _) = comes_back(&server, &link, Instant::now());
            assert!(time >= ms(450), "{code}: {time:?}");
            let expected = [CloudEvent::Online, CloudEvent::Offline].into_iter();
            let expected: Vec<_> = expected.chain(why.map(CloudEvent::Refused)).collect();
            assert_eq!(events.try_iter().collect::<Vec<_>>(), expected, "{code}");
        }
    }

    #[test]
    fn late_al_ritmo_que_pide_el_servidor() {
        let server = Server::new();
        let (url, asked) = (server.url(), ["50", "1", "100000", "nada"]);
        let visits = std::thread::spawn(move || {
            for secs in asked {
                server.accept_with(&[(PING_HEADER, secs)]);
            }
        });
        let address = CloudAddress::parse(&url).unwrap();
        let pings = asked.map(|_| {
            let auth = pc().cloud_auth(address.server(), DeviceKind::Pc, None, unix_ms());
            let opened = open_socket(&address.socket(), auth, None, &|| false);
            opened.unwrap_or_else(|_| panic!("no dejó entrar")).ping
        });
        assert_eq!(pings, [Some(50), Some(15), Some(300), None].map(|s| s.map(Duration::from_secs)));
        visits.join().unwrap();

        // Y lo que diga manda sobre lo de siempre.
        let server = Server::new();
        let (_link, _events) = spawn(server.url(), Options { ping_every: ms(20), ..fast() });
        let mut visitor = server.accept_with(&[(PING_HEADER, "50")]);
        visitor.socket.get_ref().set_read_timeout(Some(ms(300))).unwrap();
        assert!(visitor.socket.read().is_err(), "latió antes de tiempo");
    }

    #[test]
    fn al_mirarlo_se_queda_con_la_conexion_si_contesta() {
        let server = Server::new();
        let (link, events) = spawn(server.url(), fast());
        let mut visitor = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        for _ in 0..3 {
            link.check();
            assert_eq!(visitor.read(), json(&CloudUp::Who), "pregunta quién hay");
            assert_eq!(visitor.read(), PING);
            visitor.say(PONG);
        }
        assert!(server.try_connection(ms(1_200)).is_none(), "no abre otra");
        assert!(events.try_recv().is_err());
    }

    /// Los routers olvidan las conexiones que callan. Con los tiempos de verdad: la persona está mirando.
    #[test]
    fn al_mirarlo_con_la_conexion_muerta_abre_otra_en_menos_de_dos_segundos() {
        let server = Server::new();
        let (link, events) =
            spawn(server.url(), Options { check_wait: Options::default().check_wait, ..fast() });
        let mut dead = server.accept();
        assert_eq!(next(&events), CloudEvent::Online);
        let since = Instant::now();
        link.check();
        let mut visitor = server.accept();
        visitor.say(r#"{"t":"presence","members":[]}"#);
        assert_eq!(next(&events), CloudEvent::Down(CloudDown::Presence { members: vec![] }));
        assert!(since.elapsed() < Duration::from_secs(2), "{:?}", since.elapsed());
        assert!(events.try_recv().is_err(), "sin avisos de corte por el camino");
        assert_eq!((dead.read(), dead.read()), (json(&CloudUp::Who), PING.into()));

        // Sin conexión, no espera al próximo intento.
        let server = Server::new();
        let slow = Options { first_wait: HOUR, max_wait: HOUR, ..fast() };
        let (link, _events) = spawn(server.url(), slow);
        drop(server.connection());
        assert!(server.try_connection(ms(200)).is_none());
        link.check();
        // Se durmió a mitad de este.
        let _hung = server.connection();
        link.check();
        assert!(server.try_connection(ms(1_100)).is_none(), "a uno que acaba de empezar se le da su tiempo");
        link.check();
        let since = Instant::now();
        server.accept();
        assert!(since.elapsed() < SETTLE, "{:?}", since.elapsed());
    }

    #[test]
    fn borrar_el_grupo_espera_a_que_lo_confirmen() {
        let erase = |url: &str| erase_cloud(&IdentitySeed([9; 32]), url, Duration::from_secs(2));
        let answer = |text: &'static str| {
            let server = Server::new();
            let url = server.url();
            let work = move || {
                let mut visitor = server.accept();
                let Caller { group, id, kind, .. } = visitor.caller;
                assert_eq!((group, id, kind), (pc().id(), pc().id(), DeviceKind::Pc));
                visitor.say(r#"{"t":"presence","members":[]}"#);
                assert_eq!(visitor.read(), r#"{"t":"erase"}"#);
                visitor.say(text);
                visitor.kick(CLOSE_ERASED);
                assert!(server.try_connection(ms(700)).is_none(), "no vuelve a darse de alta");
            };
            let side = std::thread::spawn(work);
            let result = erase(&url).map_err(|e| e.kind());
            side.join().unwrap();
            result
        };
        assert_eq!(answer(r#"{"t":"erased"}"#), Ok(()));
        assert_eq!(answer(r#"{"t":"error","code":"rate_limited"}"#), Err(ErrorKind::Other));

        let server = Server::new();
        let url = server.url();
        let refused = std::thread::spawn(move || server.refuse(403, &[(WHY_HEADER, "blocked")]));
        assert_eq!(erase(&url).unwrap_err().kind(), ErrorKind::PermissionDenied);
        refused.join().unwrap();
        // Quien no contesta no retiene la desinstalación, y sin dirección no hay a quién preguntar.
        let silent = Server::new();
        let since = Instant::now();
        assert_eq!(erase(&silent.url()).unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(since.elapsed() < Duration::from_secs(4), "{:?}", since.elapsed());
        assert_eq!(erase("nada").unwrap_err().kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn una_direccion_no_valida_no_rompe_nada() {
        let (link, events) = spawn("no es una dirección".into(), fast());
        link.send(message("x"));
        link.network_changed();
        assert!(!link.flush(Duration::from_millis(50)));
        drop(link);
        assert!(events.recv_timeout(PATIENCE).is_err());
    }
}
