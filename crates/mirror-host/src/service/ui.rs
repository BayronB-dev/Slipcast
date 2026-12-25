//! La tubería por la que la interfaz pide cosas y se entera de lo que pasa.

use super::consent::Consent;
use super::launch::{is_active, session_of, Stranger};
use super::orders::{Input, UiId};
use crate::ipc::{read_all, Access, Listener, Pipe, Sender, Sent};
use crate::win::{current_user_sid, raise_priority, wait_any, Event};
use mirror_proto::ipc::{UiEvent, UiRequest};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::System::Threading::THREAD_PRIORITY_ABOVE_NORMAL;

/// La bandeja, la ventana y alguna herramienta. Más sería un abuso.
const MAX_CLIENTS: usize = 8;
const RETRY: Duration = Duration::from_secs(3);

/// A quién se atiende, además de exigir que esté usando el equipo en este momento.
#[derive(Clone, Debug)]
pub enum Trust {
    /// Instalado: solo a este ejecutable, en una carpeta donde solo escriben los
    /// administradores. No basta con que esté en esa carpeta: `slipcast-host.exe emparejar`
    /// también lo está, y le daría la invitación a cualquier programa que lo ejecute.
    App(PathBuf),
    /// En desarrollo: a cualquier programa de la misma cuenta.
    SameUser,
}

impl Trust {
    fn check(&self, pid: u32) -> io::Result<()> {
        let refuse = |why: &str| Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
        if !is_active(session_of(pid)?) {
            return refuse("su usuario no está delante del equipo");
        }
        let process = Stranger::open(pid)?;
        match self {
            Self::App(app) if !same_path(app, &process.path()?) => refuse("no es la app de Slipcast"),
            Self::SameUser if process.user_sid()? != current_user_sid()? => refuse("es de otra cuenta"),
            _ => Ok(()),
        }
    }
}

/// Windows no distingue mayúsculas de minúsculas en las rutas.
fn same_path(one: &Path, other: &Path) -> bool {
    one.as_os_str().eq_ignore_ascii_case(other.as_os_str())
}

struct Client {
    pipe: Arc<Pipe>,
    sender: Sender<UiEvent>,
}

type Clients = Arc<Mutex<BTreeMap<UiId, Client>>>;

/// Al soltarlo corta a todos.
pub struct UiServer {
    clients: Clients,
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl UiServer {
    pub fn start(
        name: &str,
        trust: Trust,
        consent: Consent,
        inbox: crossbeam_channel::Sender<Input>,
    ) -> io::Result<Self> {
        let (clients, stop) = (Clients::default(), Arc::new(Event::manual()?));
        let (name, shared) = (name.into(), clients.clone());
        let server = Server { name, trust, consent, inbox, clients: shared, stop: stop.clone() };
        let thread = std::thread::Builder::new().name("interfaz".into()).spawn(move || server.run())?;
        Ok(Self { clients, stop, thread: Some(thread) })
    }

    pub fn send(&self, ui: UiId, event: &UiEvent) -> Sent {
        send(&self.clients, ui, event)
    }

    /// Para actuar con la identidad de quien está al otro lado.
    pub fn pipe(&self, ui: UiId) -> Option<Arc<Pipe>> {
        self.clients.lock().get(&ui).map(|client| client.pipe.clone())
    }
}

impl Drop for UiServer {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let clients = std::mem::take(&mut *self.clients.lock());
        for client in clients.into_values() {
            // Lo último que se dijo puede ser que el equipo se apaga.
            client.sender.flush(Duration::from_millis(200));
        }
    }
}

fn send(clients: &Clients, ui: UiId, event: &UiEvent) -> Sent {
    let sender = clients.lock().get(&ui).map(|client| client.sender.clone());
    sender.map_or(Sent::Closed, |sender| sender.send(event))
}

struct Server {
    name: String,
    trust: Trust,
    consent: Consent,
    inbox: crossbeam_channel::Sender<Input>,
    clients: Clients,
    stop: Arc<Event>,
}

impl Server {
    fn run(self) {
        let mut last_id = 0;
        let mut complained = false;
        // Sin interfaz el servicio sigue siendo útil: no se rinde ni se detiene.
        loop {
            let mut listener = match Listener::bind(&self.name, Access::Interactive) {
                Ok(listener) => listener,
                Err(error) => {
                    if !std::mem::replace(&mut complained, true) {
                        log::error!("otro proceso ocupa la tubería de la interfaz: {error}");
                    }
                    if wait_any(&[self.stop.raw()], Some(RETRY)).is_some() {
                        return;
                    }
                    continue;
                }
            };
            loop {
                match listener.accept(&[self.stop.raw()], None) {
                    Ok(None) => return,
                    Ok(Some(pipe)) => {
                        last_id += 1;
                        if let Err(error) = self.admit(last_id, pipe) {
                            log::warn!("no se atiende a quien llamó por la tubería de la interfaz: {error}");
                        }
                    }
                    Err(error) => {
                        log::debug!("se fue antes de atenderlo: {error}");
                        // Si fuera otra cosa, no debe girar sin pausa.
                        if wait_any(&[self.stop.raw()], Some(Duration::from_millis(20))).is_some() {
                            return;
                        }
                    }
                }
            }
        }
    }

    fn admit(&self, id: UiId, pipe: Pipe) -> io::Result<()> {
        let pid = pipe.client_pid()?;
        self.trust.check(pid)?;
        let session = session_of(pid)?;
        let pipe = Arc::new(pipe);
        let mut clients = self.clients.lock();
        if clients.len() >= MAX_CLIENTS {
            return Err(io::Error::other("ya hay demasiadas conexiones"));
        }
        let sender = Sender::spawn(pipe.clone(), "interfaz")?;
        clients.insert(id, Client { pipe: pipe.clone(), sender });
        drop(clients);

        let (inbox, clients, consent) = (self.inbox.clone(), self.clients.clone(), self.consent.clone());
        let read = std::thread::Builder::new().name("interfaz-lee".into()).spawn(move || {
            raise_priority(THREAD_PRIORITY_ABOVE_NORMAL);
            read_all::<UiRequest>(&pipe, |request| {
                // Aquí y no en el estado central, que no puede esperar a Windows.
                let input = match request {
                    UiRequest::BeginPairing { .. } if !consent.may_begin(session) => Input::NotAdmin(id),
                    request => {
                        if request == UiRequest::Subscribe {
                            send(&clients, id, &UiEvent::Account { admin: consent.may_begin(session) });
                        }
                        Input::Ui(id, request)
                    }
                };
                inbox.send(input).is_ok()
            });
            clients.lock().remove(&id);
            let _ = inbox.send(Input::UiGone(id));
        });
        if read.is_err() {
            self.clients.lock().remove(&id);
        }
        read.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::super::consent::Answer;
    use super::*;
    use crate::ipc::{connect, random_name};
    use crossbeam_channel::{unbounded, Receiver};

    const LONG: Duration = Duration::from_secs(5);
    const NOBODY: Consent = Consent::Always(Answer::Nobody);

    fn next(inbox: &Receiver<Input>) -> Input {
        inbox.recv_timeout(LONG).expect("no llegó nada")
    }

    fn connect_soon(name: &str) -> Arc<Pipe> {
        for _ in 0..200 {
            if let Ok(pipe) = connect(name) {
                return Arc::new(pipe);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no se pudo conectar");
    }

    #[test]
    fn solo_vale_el_mismo_ejecutable() {
        let app = Path::new(r"C:\Program Files\Slipcast\Slipcast.exe");
        assert!(same_path(app, Path::new(r"c:\program files\SLIPCAST\Slipcast.exe")));
        assert!(!same_path(app, Path::new(r"C:\Program Files\Slipcast\slipcast-host.exe")));
        assert!(!same_path(app, Path::new(r"D:\Program Files\Slipcast\Slipcast.exe")));
    }

    #[test]
    fn atiende_a_varios_y_avisa_cuando_se_van() {
        let name = random_name().unwrap();
        let (inbox, received) = unbounded();
        let server = UiServer::start(&name, Trust::SameUser, NOBODY, inbox).unwrap();
        for expected in 1..=2 {
            let pipe = connect_soon(&name);
            let client = Sender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
            client.send(&UiRequest::Subscribe);
            let Input::Ui(id, UiRequest::Subscribe) = next(&received) else { panic!() };
            assert_eq!(id, expected);
            assert_eq!(pipe.read::<UiEvent>(&mut Vec::new()).unwrap(), UiEvent::Account { admin: true });

            let event = UiEvent::Error { text: "hola".into() };
            assert_eq!(server.send(id, &event), Sent::Queued);
            assert_eq!(pipe.read::<UiEvent>(&mut Vec::new()).unwrap(), event);
            assert_eq!(server.send(99, &event), Sent::Closed);
            drop((client, pipe));
            assert!(matches!(next(&received), Input::UiGone(gone) if gone == id));
            assert!(server.pipe(id).is_none());
        }
        let pipe = connect_soon(&name);
        drop(server);
        assert!(pipe.read::<UiEvent>(&mut Vec::new()).is_err(), "al parar se corta a quien esté");
    }

    /// Lo sabe antes de ofrecer nada, y si aun así lo pide, no llega a empezar.
    #[test]
    fn a_una_cuenta_corriente_se_le_dice_que_lo_es() {
        let name = random_name().unwrap();
        let (inbox, received) = unbounded();
        let standard = Consent::Always(Answer::NotAdmin);
        let _server = UiServer::start(&name, Trust::SameUser, standard, inbox).unwrap();
        let pipe = connect_soon(&name);
        let client = Sender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
        client.send(&UiRequest::Subscribe);
        client.send(&UiRequest::BeginPairing { cable: false });
        assert_eq!(pipe.read::<UiEvent>(&mut Vec::new()).unwrap(), UiEvent::Account { admin: false });
        assert!(matches!(next(&received), Input::Ui(1, UiRequest::Subscribe)));
        assert!(matches!(next(&received), Input::NotAdmin(1)));
    }

    /// Una vez instalado no basta con ser el mismo usuario: cualquier programa suyo
    /// podría pedir archivos o emparejar otro celular.
    #[test]
    fn instalado_solo_atiende_a_la_app() {
        let here = std::env::current_exe().unwrap();
        for (app, trusted) in [(here.with_file_name("Slipcast.exe"), false), (here, true)] {
            let name = random_name().unwrap();
            let (inbox, received) = unbounded();
            let _server = UiServer::start(&name, Trust::App(app), NOBODY, inbox).unwrap();
            let pipe = connect_soon(&name);
            let client = Sender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
            client.send(&UiRequest::Diagnostics);
            let heard = received.recv_timeout(if trusted { LONG } else { Duration::from_millis(300) });
            assert_eq!(heard.is_ok(), trusted);
            if !trusted {
                assert!(pipe.read::<UiEvent>(&mut Vec::new()).is_err(), "se le corta");
            }
        }
    }
}
