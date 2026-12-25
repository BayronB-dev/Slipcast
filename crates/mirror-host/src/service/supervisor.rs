//! Mantiene un agente vivo en la sesión que se está usando.

use super::hub::names_of;
use super::launch::{active_session, is_active, user_and_lock, Child};
use super::orders::Input;
use crate::ipc::{random_name, read_all, Access, Listener, Pipe, Sender};
use crate::win::{raise_priority, wait_any, Event};
use mirror_proto::ipc::{FromAgent, ToAgent, Via};
use mirror_proto::session::Codec;
use parking_lot::Mutex;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST;

/// Lo que se espera a que un agente recién lanzado se conecte.
const CONNECT_PATIENCE: Duration = Duration::from_secs(15);
/// Cada cuánto se mira si cambió la sesión o se bloqueó.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const GOODBYE: Duration = Duration::from_secs(2);
/// Lo que se espera a leer lo último que dijo un agente que ya terminó.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// Cómo se lanza el agente.
#[derive(Clone, Debug)]
pub struct Launch {
    pub exe: PathBuf,
    /// Además de la tubería, que se añade al final.
    pub args: Vec<String>,
    /// En la sesión activa y como SYSTEM. Sin esto, junto a este proceso y con sus permisos.
    pub privileged: bool,
}

/// El agente que haya en cada momento. Lo que se le envía mientras no hay ninguno se
/// pierde: al llegar otro, se le dice todo de nuevo.
#[derive(Clone, Default)]
pub struct AgentPort(Arc<Mutex<Option<Sender<ToAgent>>>>);

impl AgentPort {
    /// `false` si no hay nadie que lo reciba.
    pub fn send(&self, message: &ToAgent) -> bool {
        let link = self.0.lock().clone();
        link.is_some_and(|link| link.send(message) != crate::ipc::Sent::Closed)
    }
}

/// Al soltarlo despide al agente y espera a que termine.
pub struct Supervisor {
    pub agent: AgentPort,
    /// Cómo se nombran a los próximos agentes los codificadores que no deben probar.
    avoid: Arc<Mutex<String>>,
    stop: Arc<Event>,
    restart: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Supervisor {
    pub fn start(launch: Launch, inbox: crossbeam_channel::Sender<Input>) -> io::Result<Self> {
        let (stop, restart) = (Arc::new(Event::manual()?), Arc::new(Event::auto()?));
        let (agent, avoid) = (AgentPort::default(), Arc::default());
        let watch = Watch {
            launch,
            inbox,
            agent: agent.clone(),
            avoid: Arc::clone(&avoid),
            stop: stop.clone(),
            restart: restart.clone(),
            desktop: None,
        };
        let thread = std::thread::Builder::new().name("supervisor".into()).spawn(move || watch.run())?;
        Ok(Self { agent, avoid, stop, restart, thread: Some(thread) })
    }

    /// El agente dejó de funcionar: terminar con él y lanzar otro.
    pub fn restart(&self) {
        self.restart.set();
    }

    /// Vale desde el próximo agente.
    pub fn avoid(&self, steps: &[(Via, Codec)]) {
        *self.avoid.lock() = names_of(steps);
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Watch {
    launch: Launch,
    inbox: crossbeam_channel::Sender<Input>,
    agent: AgentPort,
    avoid: Arc<Mutex<String>>,
    stop: Arc<Event>,
    restart: Arc<Event>,
    /// Lo último que se contó: si hay usuario y si está bloqueado.
    desktop: Option<(bool, bool)>,
}

enum End {
    Stopped,
    SessionChanged,
    /// Lo cerró el servicio, o Windows no dejó lanzarlo.
    Failed(String),
    /// Terminó sin que nadie se lo pidiera.
    Fell(&'static str),
}

impl Watch {
    fn run(mut self) {
        let mut patience = Patience::default();
        loop {
            let Some(session) = self.session() else {
                // Windows está cambiando de una a otra.
                if self.pause(Duration::from_millis(250)) {
                    return;
                }
                continue;
            };
            let started = Instant::now();
            let mut end = self.attend(session).unwrap_or_else(|error| End::Failed(error.to_string()));
            if matches!(end, End::Fell(_)) && self.session() != Some(session) {
                // Al cerrarse una sesión, Windows termina todo lo que corre en ella.
                end = End::SessionChanged;
            }
            *self.agent.0.lock() = None;
            let by_itself = matches!(end, End::Fell(_));
            let _ = self.inbox.send(Input::AgentGone { by_itself });
            let why = match end {
                End::Stopped => return,
                End::SessionChanged => {
                    log::info!("cambió la sesión de Windows: el agente se muda");
                    patience = Patience::default();
                    continue;
                }
                End::Failed(why) => why,
                End::Fell(why) => why.into(),
            };
            let wait = patience.after(started.elapsed());
            log::warn!("el agente terminó ({why}); se lanza otro en {wait:?}");
            if self.pause(wait) {
                return;
            }
        }
    }

    /// Sin privilegios solo se puede estar en la propia.
    fn session(&self) -> Option<u32> {
        if self.launch.privileged {
            active_session()
        } else {
            super::launch::session_of(std::process::id()).ok()
        }
    }

    fn pause(&self, time: Duration) -> bool {
        wait_any(&[self.stop.raw()], Some(time)).is_some()
    }

    /// Lanza un agente y lo atiende hasta que termine por lo que sea.
    fn attend(&mut self, session: u32) -> io::Result<End> {
        // Lo que se pidiera para el anterior ya no cuenta.
        let _ = self.restart.is_set();
        let name = random_name()?;
        let listener = Listener::bind(&name, Access::Private)?;
        let args = self.arguments(name);
        let child = Child::launch(&self.launch.exe, &args, self.launch.privileged.then_some(session))?;

        let connected = listener.accept_only(&[self.stop.raw(), child.handle()], Some(CONNECT_PATIENCE))?;
        if self.stop.is_set() {
            return Ok(End::Stopped);
        }
        let Some(pipe) = connected else {
            let closed = child.wait(Duration::ZERO);
            return Ok(if closed {
                End::Fell("se cerró antes de conectarse")
            } else {
                End::Failed("no llegó a conectarse".into())
            });
        };
        if pipe.client_pid()? != child.pid {
            return Ok(End::Failed("se conectó otro proceso en su lugar".into()));
        }
        let pipe = Arc::new(pipe);
        let link = Sender::spawn(pipe.clone(), "agente")?;
        *self.agent.0.lock() = Some(link.clone());
        let cut = Arc::new(Event::manual()?);
        self.listen(pipe, cut.clone())?;

        let end = loop {
            self.look_at(session);
            let signals = [self.stop.raw(), self.restart.raw(), child.handle(), cut.raw()];
            match wait_any(&signals, Some(LOOK_EVERY)) {
                Some(0) => {
                    dismiss(&link, &child);
                    break End::Stopped;
                }
                // Está colgado: no va a despedirse.
                Some(1) => {
                    child.kill();
                    break End::Failed("no respondía".into());
                }
                Some(2) => break End::Fell("se cerró solo"),
                Some(_) => break End::Fell("se cortó la tubería"),
                None if self.session() != Some(session) => {
                    dismiss(&link, &child);
                    break End::SessionChanged;
                }
                None => {}
            }
        };
        // Lo que dijo antes de caer, como por dónde iba codificando, tiene que llegar antes que la noticia.
        let _ = wait_any(&[cut.raw()], Some(LAST_WORDS));
        Ok(end)
    }

    fn arguments(&self, pipe: String) -> Vec<String> {
        let mut args = self.launch.args.clone();
        let avoid = self.avoid.lock().clone();
        if !avoid.is_empty() {
            args.extend(["--evitar".into(), avoid]);
        }
        args.extend(["--tuberia".into(), pipe]);
        args
    }

    fn listen(&self, pipe: Arc<Pipe>, cut: Arc<Event>) -> io::Result<()> {
        let inbox = self.inbox.clone();
        std::thread::Builder::new().name("agente-lee".into()).spawn(move || {
            raise_priority(THREAD_PRIORITY_HIGHEST);
            read_all::<FromAgent>(&pipe, |message| inbox.send(Input::Agent(message)).is_ok());
            cut.set();
        })?;
        Ok(())
    }

    fn look_at(&mut self, session: u32) {
        let (user_session, locked) = user_and_lock(session);
        // Con otra persona usando el equipo, esta sesión no se ve.
        let locked = locked || !is_active(session);
        if self.desktop.replace((user_session, locked)) != Some((user_session, locked)) {
            let _ = self.inbox.send(Input::Desktop { user_session, locked });
        }
    }
}

fn dismiss(link: &Sender<ToAgent>, child: &Child) {
    link.send(&ToAgent::Exit);
    link.flush(GOODBYE);
    if !child.wait(GOODBYE) {
        log::warn!("el agente no terminó a tiempo");
        child.kill();
    }
}

/// Espera creciente entre intentos: si falla nada más arrancar, insistir sin pausa solo
/// gastaría el equipo.
#[derive(Default)]
struct Patience {
    failures: u32,
}

impl Patience {
    const FIRST: Duration = Duration::from_millis(200);
    const LONGEST: Duration = Duration::from_secs(5);
    /// Si aguantó esto, el fallo es nuevo.
    const SETTLED: Duration = Duration::from_secs(10);

    fn after(&mut self, lived: Duration) -> Duration {
        if lived >= Self::SETTLED {
            self.failures = 0;
        }
        let wait = Self::FIRST * 2u32.pow(self.failures.min(8));
        self.failures += 1;
        wait.min(Self::LONGEST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_espera_crece_y_se_olvida_si_aguanto() {
        let mut patience = Patience::default();
        let quick = Duration::from_millis(50);
        let waits: Vec<_> = (0..8).map(|_| patience.after(quick).as_millis()).collect();
        assert_eq!(waits, [200, 400, 800, 1600, 3200, 5000, 5000, 5000]);
        assert_eq!(patience.after(Duration::from_secs(60)), Duration::from_millis(200));
        for _ in 0..100 {
            assert!(patience.after(quick) <= Patience::LONGEST);
        }
    }

    fn supervise(exe: &str, args: &[&str]) -> (Supervisor, crossbeam_channel::Receiver<Input>) {
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let args = args.iter().map(|arg| (*arg).to_owned()).collect();
        let launch = Launch { exe: system.join(exe), args, privileged: false };
        let (inbox, received) = crossbeam_channel::unbounded();
        (Supervisor::start(launch, inbox).unwrap(), received)
    }

    /// Un ejecutable que no es el agente: ni se conecta ni debe bloquear la parada.
    #[test]
    fn un_agente_que_no_arranca_se_reintenta_y_se_puede_parar() {
        let (supervisor, received) = supervise("where.exe", &[]);
        for _ in 0..3 {
            let gone = received.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(matches!(gone, Input::AgentGone { by_itself: true }));
        }
        assert!(!supervisor.agent.send(&ToAgent::Stop), "no hay nadie");
        let start = Instant::now();
        drop(supervisor);
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());

        let (supervisor, _received) = supervise("ping.exe", &["-n", "60", "127.0.0.1"]);
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        drop(supervisor);
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    }
}
