//! La tubería por la que la interfaz pide cosas y se entera de lo que pasa.

use super::consent::Consent;
use super::launch::{is_active, session_of, Stranger};
use super::orders::{Input, UiId};
use super::untold::Arrived;
use crate::ipc::{read_all, Access, Listener, Pipe, Sender, Sent};
use crate::win::{current_user_sid, raise_priority, wait_any, Event};
use mirror_proto::ipc::{UiEvent, UiRequest};
use mirror_proto::DeviceId;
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
    /// La sesión de Windows en la que está.
    session: u32,
}

type Clients = Arc<Mutex<BTreeMap<UiId, Client>>>;

/// Lo que no es para todas las ventanas, y a cuáles se les contaría.
enum Private {
    /// Lo de unas notificaciones de los celulares.
    Alerts(Vec<UiId>, Vec<UiEvent>),
    /// Llegó algo de un celular.
    Arrived(Vec<UiId>, Box<Arrived>),
}

/// Al soltarlo corta a todos.
pub struct UiServer {
    clients: Clients,
    private: crossbeam_channel::Sender<Private>,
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
        let (private, errands) = crossbeam_channel::unbounded();
        let (seen_by, watch, back) = (clients.clone(), consent.clone(), inbox.clone());
        // En su propio hilo, y uno solo para que no se adelanten: Windows puede tardar en decir quién está delante, sobre
        // todo mientras cambia de una cuenta a otra, y el estado central no puede esperar.
        std::thread::Builder::new().name("avisos".into()).spawn(move || {
            for errand in errands {
                let missed = match errand {
                    Private::Alerts(uis, events) => {
                        let missed = tell_attended(&seen_by, &watch, &uis, &events);
                        (!missed.is_empty()).then_some(Input::Unseen(missed))
                    }
                    Private::Arrived(uis, arrived) => {
                        let told = tell_arrived(&seen_by, &watch, &uis, &arrived);
                        (!told).then_some(Input::Untold(arrived))
                    }
                };
                if missed.is_some_and(|input| back.send(input).is_err()) {
                    return;
                }
            }
        })?;
        let server = Server { name, trust, consent, inbox, clients: shared, stop: stop.clone() };
        let thread = std::thread::Builder::new().name("interfaz".into()).spawn(move || server.run())?;
        Ok(Self { clients, private, stop, thread: Some(thread) })
    }

    pub fn send(&self, ui: UiId, event: &UiEvent) -> Sent {
        send(&self.clients, ui, event)
    }

    /// Lo que dice una notificación solo llega a las ventanas de la sesión que está delante: lo demás, que no dice nada,
    /// a todas. Vuelve enseguida; lo que no reciba ninguna vuelve con [`Input::Unseen`].
    pub fn send_attended(&self, uis: Vec<UiId>, events: Vec<UiEvent>) {
        let _ = self.private.send(Private::Alerts(uis, events));
    }

    /// Solo a las que estén en esa sesión de Windows.
    pub fn send_in_session(&self, session: u32, uis: &[UiId], event: &UiEvent) {
        in_session(&self.clients, session, uis).into_iter().for_each(|ui| _ = self.send(ui, event));
    }

    /// Lo que llegó de un celular solo se le cuenta a quien lo recibió, y si está delante. Vuelve enseguida; si no lo
    /// oye ninguna ventana, vuelve con [`Input::Untold`].
    pub fn send_arrived(&self, uis: Vec<UiId>, arrived: Arrived) {
        let _ = self.private.send(Private::Arrived(uis, arrived.into()));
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

/// Devuelve las notificaciones que no recibió nadie.
fn tell_attended(
    clients: &Clients,
    consent: &Consent,
    uis: &[UiId],
    events: &[UiEvent],
) -> Vec<(DeviceId, u64)> {
    let session = |ui: &&UiId| clients.lock().get(ui).map(|client| client.session);
    let mut here: Option<Vec<UiId>> = None;
    let mut missed = Vec::new();
    for event in events {
        let UiEvent::PhoneAlert { id, alert, .. } = event else {
            uis.iter().for_each(|ui| _ = send(clients, *ui, event));
            continue;
        };
        // Una vez para todas: llegan juntas al desbloquear, y son hasta cien.
        let here = here.get_or_insert_with(|| {
            let may = |ui: &&UiId| session(ui).is_some_and(|session| consent.may_show(session));
            uis.iter().filter(may).copied().collect()
        });
        let told = here.iter().filter(|ui| send(clients, **ui, event) != Sent::Closed).count();
        if told == 0 {
            missed.push((*id, alert.key));
        }
    }
    missed
}

/// Si lo oyó alguna ventana de la sesión en la que llegó.
fn tell_arrived(clients: &Clients, consent: &Consent, uis: &[UiId], arrived: &Arrived) -> bool {
    if !consent.is_in_front(arrived.session) {
        return false;
    }
    let there = in_session(clients, arrived.session, uis);
    there.iter().filter(|ui| send(clients, **ui, &arrived.event) != Sent::Closed).count() > 0
}

/// De esas ventanas, las que están en esa sesión.
fn in_session(clients: &Clients, session: u32, uis: &[UiId]) -> Vec<UiId> {
    let clients = clients.lock();
    let there = |ui: &&UiId| clients.get(ui).is_some_and(|client| client.session == session);
    uis.iter().filter(there).copied().collect()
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
        clients.insert(id, Client { pipe: pipe.clone(), sender, session });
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
    use mirror_proto::signal::Alert;

    const LONG: Duration = Duration::from_secs(5);
    const NOBODY: Consent = Consent::Always(Answer::Nobody);
    const PHONE: DeviceId = DeviceId([1; 16]);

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

    fn alert(key: u64) -> UiEvent {
        let (app, title, text) = ("Mensajes".into(), "Ana".into(), "Ya voy".into());
        let alert = Alert { key, package: String::new(), app, title, text };
        UiEvent::PhoneAlert { id: PHONE, alert, quiet: false }
    }

    /// Con quién está delante según `answer`, qué recibe una ventana y qué vuelve por no haberlo visto nadie.
    fn told(answer: Answer) -> (Vec<UiEvent>, Vec<(DeviceId, u64)>) {
        let name = random_name().unwrap();
        let (inbox, received) = unbounded();
        let server = UiServer::start(&name, Trust::SameUser, Consent::Always(answer), inbox).unwrap();
        let pipe = connect_soon(&name);
        let client = Sender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
        client.send(&UiRequest::Diagnostics);
        assert!(matches!(next(&received), Input::Ui(1, UiRequest::Diagnostics)));
        // La ventana 9 se acaba de ir.
        let gone = UiEvent::PhoneAlertGone { id: PHONE, key: 1 };
        server.send_attended(vec![1, 9], vec![alert(1), alert(2), gone]);
        let mut heard = Vec::new();
        while !matches!(heard.last(), Some(UiEvent::PhoneAlertGone { .. })) {
            heard.push(pipe.read::<UiEvent>(&mut Vec::new()).unwrap());
        }
        let missed = received.recv_timeout(Duration::from_millis(200)).map(|input| match input {
            Input::Unseen(missed) => missed,
            _ => panic!("no se esperaba nada más"),
        });
        (heard, missed.unwrap_or_default())
    }

    /// Que una se quitó no dice nada de ella, y hay que retirarla también donde ya no haya nadie delante.
    #[test]
    fn lo_que_dicen_las_notificaciones_solo_llega_a_quien_puede_verlas() {
        let gone = UiEvent::PhoneAlertGone { id: PHONE, key: 1 };
        assert_eq!(told(Answer::Yes), (vec![alert(1), alert(2), gone.clone()], Vec::new()));
        for nobody in [Answer::Nobody, Answer::NotAdmin] {
            let missed = vec![(PHONE, 1), (PHONE, 2)];
            assert_eq!(told(nobody), (vec![gone.clone()], missed), "{nobody:?}");
        }
    }

    /// Dice en qué carpeta de una persona quedó algo, y eso no es para la ventana de otra cuenta. La sesión bloqueada o la
    /// cuenta corriente no importan: no dice qué llegó, y es suyo.
    #[test]
    fn lo_que_llega_solo_se_le_cuenta_a_quien_lo_recibio() {
        let own = session_of(std::process::id()).unwrap();
        for (answer, session, told) in [
            (Answer::Yes, own, true),
            (Answer::NotAdmin, own, true),
            (Answer::Yes, own + 1, false),
            (Answer::Nobody, own, false),
        ] {
            let name = random_name().unwrap();
            let (inbox, received) = unbounded();
            let server = UiServer::start(&name, Trust::SameUser, Consent::Always(answer), inbox).unwrap();
            let pipe = connect_soon(&name);
            let client = Sender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
            client.send(&UiRequest::Diagnostics);
            assert!(matches!(next(&received), Input::Ui(1, UiRequest::Diagnostics)));
            let event = UiEvent::FilesReceived { id: PHONE, count: 2, path: r"C:\Users\Ana\foto.jpg".into() };
            let arrived = Arrived { session, event: event.clone() };
            // La ventana 9 se acaba de ir.
            server.send_arrived(vec![1, 9], arrived.clone());
            if told {
                assert_eq!(pipe.read::<UiEvent>(&mut Vec::new()).unwrap(), event);
                assert!(received.recv_timeout(Duration::from_millis(200)).is_err(), "ya se oyó");
            } else {
                assert!(matches!(next(&received), Input::Untold(back) if *back == arrived), "{answer:?}");
                // Lo siguiente que oye es otra cosa.
                server.send(1, &UiEvent::Error { text: "otra".into() });
                let heard = pipe.read::<UiEvent>(&mut Vec::new()).unwrap();
                assert_eq!(heard, UiEvent::Error { text: "otra".into() });
            }
        }
    }

    /// El nombre de lo que va llegando tampoco es para otra cuenta. Aquí da igual quién esté delante: si se cambia de cuenta
    /// a mitad, la ventana de quien lo recibe tiene que enterarse de cómo acabó.
    #[test]
    fn como_va_un_archivo_no_sale_de_la_sesion_de_quien_lo_recibe() {
        let (name, own) = (random_name().unwrap(), session_of(std::process::id()).unwrap());
        let (inbox, received) = unbounded();
        let server = UiServer::start(&name, Trust::SameUser, NOBODY, inbox).unwrap();
        let pipe = connect_soon(&name);
        let client = Sender::<UiRequest>::spawn(pipe.clone(), "prueba").unwrap();
        client.send(&UiRequest::Diagnostics);
        assert!(matches!(next(&received), Input::Ui(1, UiRequest::Diagnostics)));
        let progress = |name: &str| UiEvent::FileProgress {
            transfer: 1,
            id: PHONE,
            name: name.into(),
            sent: 1,
            size: 2,
            failed: false,
            incoming: true,
        };
        server.send_in_session(own + 1, &[1], &progress("de otra cuenta.pdf"));
        server.send_in_session(own, &[9, 1], &progress("propio.pdf"));
        assert_eq!(pipe.read::<UiEvent>(&mut Vec::new()).unwrap(), progress("propio.pdf"));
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
