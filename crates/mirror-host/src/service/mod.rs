//! Servicio: mantiene la conexión, vigila al agente y atiende a la interfaz.
//!
//! Todo lo que pasa llega a un solo hilo, que se lo cuenta al estado central ([`hub`]) y
//! hace lo que este decida. Los demás hilos solo mueven datos: ninguno decide nada.

pub mod arrivals;
pub mod availability;
pub mod cloud;
pub mod consent;
pub mod development;
pub mod erase;
pub mod files;
pub mod hub;
pub mod landing;
pub mod launch;
pub mod machine;
pub mod network;
pub mod notices;
pub mod orders;
pub mod power;
pub mod quality;
pub mod report;
pub mod scm;
pub mod store;
pub mod supervisor;
pub mod trial;
pub mod ui;
pub mod untold;
pub mod updater;
pub mod updates;

use crate::ipc::Sent;
use crate::journal;
use crate::win::{computer_name, raise_priority};
use anyhow::Context;
use availability::on_mains;
use consent::{Answer, Consent};
use crossbeam_channel::{after, never, select, unbounded, Receiver, Sender};
use development::Development;
use files::{News, Piece};
use hub::{Hub, Setup};
use landing::Landing;
use mirror_core::files::Files;
use mirror_core::identity::Identity;
use mirror_core::{Command, Endpoint, EndpointConfig, Event};
use mirror_proto::ipc::UI_PIPE;
use mirror_proto::session::Declined;
use mirror_proto::signal::FarewellReason;
use mirror_proto::{DeviceId, DeviceKind, PC_PORT};
use network::NetworkWatch;
use orders::{Input, Output};
use power::{NotedPower, PowerControl, WindowsPower};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::{Saved, Store};
use supervisor::{Launch, Supervisor};
use ui::{Trust, UiServer};
use updater::{Kit, Updater};
use windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST;

/// Dentro de la carpeta de datos, donde anotan el servicio y el agente.
pub const LOGS: &str = "registro";
/// La app para el celular, que se instala junto al servicio.
const APK: &str = "Slipcast.apk";
/// En la consola, dentro de la carpeta de datos, donde quedan los archivos que llegan.
pub const RECEIVED: &str = "recibidos";
/// La de este programa, que es la de todo el proyecto.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Lo único que el servicio necesita del núcleo. Las pruebas ponen otro en su lugar.
pub trait Core {
    /// No espera a nadie, salvo [`Command::Farewell`], que vuelve cuando la despedida
    /// salió o venció su plazo.
    fn send(&self, command: Command);
}

impl Core for Endpoint {
    fn send(&self, command: Command) {
        self.send(command);
    }
}

pub type Events = Box<dyn FnMut(Event) + Send>;

pub struct Options {
    pub data: PathBuf,
    /// Si hay que crear la carpeta de datos, que nadie más pueda entrar.
    pub closed_data: bool,
    pub port: u16,
    pub loopback_only: bool,
    pub ui_pipe: String,
    pub trust: Trust,
    pub agent: Launch,
    /// Apagar, bloquear y Ctrl+Alt+Supr de verdad; si no, solo se anotan.
    pub real_power: bool,
    /// Quién pregunta si un celular puede unirse.
    pub consent: Consent,
    /// Lo que cambia `desarrollo.json`. Solo lo mira el servicio instalado.
    pub development: Development,
    /// La de este programa. En una prueba puede hacer de otra.
    pub version: String,
    /// La app que se le da al celular que la pide. Es de esta misma versión.
    pub app: PathBuf,
    /// Dónde quedan los archivos que envían los celulares.
    pub landing: Landing,
    /// Con qué cambia de versión. Sin eso no pregunta por ninguna.
    pub updates: Option<Kit>,
}

impl Options {
    /// Sin privilegios y sin tocar el equipo. Quien añada una opción le da aquí el valor que tiene en la
    /// consola.
    pub fn console(data: PathBuf, agent: Launch) -> Self {
        let app = agent.exe.with_file_name(APK);
        let landing = Landing::In(data.join(RECEIVED));
        Self {
            data,
            closed_data: false,
            port: PC_PORT,
            loopback_only: false,
            ui_pipe: UI_PIPE.into(),
            trust: Trust::SameUser,
            agent,
            real_power: false,
            consent: Consent::Always(Answer::No),
            development: Development::default(),
            version: VERSION.into(),
            app,
            // Nunca en las Descargas de quien la ejecuta: las pruebas las llenarían de basura.
            landing,
            // Cambiaría el Slipcast instalado en este PC.
            updates: None,
        }
    }
}

/// Lo que solo sabe quien ejecuta el servicio.
pub enum Notice {
    /// Despedirse con este motivo y terminar.
    Stop(FarewellReason),
    /// El equipo se va a dormir. Al soltar lo que lleva, la despedida ya salió.
    Suspending(Sender<()>),
    Awake,
    /// Lo enchufaron, lo desenchufaron o cambió la batería.
    Mains,
}

/// Corre hasta que se le pida parar. `start_core` suele ser [`start_endpoint`].
pub fn run(
    options: Options,
    notices: &Receiver<Notice>,
    start_core: impl FnOnce(EndpointConfig, Events) -> io::Result<Box<dyn Core>>,
) -> anyhow::Result<()> {
    let store =
        Store::open(&options.data, options.closed_data).context("no se pudo abrir la carpeta de datos")?;
    let saved = store.load().context("no se pudieron leer los datos")?;
    let setup = Setup {
        id: Identity::from_seed(&saved.seed()).id(),
        name: computer_name(),
        version: options.version,
        can_suspend: !options.real_power || power::can_suspend(),
        official: cloud::official(),
        page: updater::page(),
        windows: machine::windows_version(),
        port: options.port,
        development: options.development.told.clone(),
        sees_secure: options.agent.privileged,
    };
    log::info!("Slipcast {} en marcha, con {} dispositivos", setup.version, saved.peers.len());
    let config = EndpointConfig {
        kind: DeviceKind::Pc,
        seed: saved.seed(),
        name: setup.name.clone(),
        app_version: setup.version.clone(),
        peers: saved.peers.clone(),
        port: options.port,
        cloud_url: cloud::address(&saved.settings, setup.official.as_deref()),
        upnp: true,
        lan_only: saved.settings.lan_only,
        loopback_only: options.loopback_only,
    };

    let (inbox, received) = unbounded();
    let events = inbox.clone();
    let core = start_core(config, Box::new(move |event| _ = events.send(Input::Core(event))))
        .context("no se pudo abrir la conexión")?;
    let supervisor = Supervisor::start(options.agent.clone(), inbox.clone())?;
    let power: Box<dyn PowerControl> = if options.real_power {
        Box::new(WindowsPower::new(supervisor.agent.clone()))
    } else {
        Box::new(NotedPower)
    };
    let arriving = inbox.clone();
    let incoming = Files::spawn(DeviceKind::Pc, move |effect| _ = arriving.send(Input::Arriving(effect)))?;
    let updates = options.updates.map(|kit| kit.start(&setup.version, inbox.clone())).transpose()?;
    let (updates, updater) = updates.unzip();
    let mut host = Host {
        hub: Hub::new(setup, saved, Instant::now()).with_updates(updates),
        updater,
        ui: UiServer::start(&options.ui_pipe, options.trust, options.consent.clone(), inbox.clone())?,
        _network: NetworkWatch::start(inbox.clone())
            .inspect_err(|error| log::warn!("no se sabrá cuándo cambia la red: {error}"))
            .ok(),
        saver: Saver::start(store)?,
        files: HashMap::new(),
        incoming,
        landing: options.landing,
        core,
        power,
        consent: options.consent,
        launch: options.agent,
        app: options.app,
        data: options.data,
        supervisor,
        inbox,
    };
    host.hub.handle(Input::Mains(on_mains()), Instant::now());
    raise_priority(THREAD_PRIORITY_HIGHEST);
    host.work(&received, notices);
    log::info!("Slipcast termina");
    Ok(())
}

pub fn start_endpoint(config: EndpointConfig, events: Events) -> io::Result<Box<dyn Core>> {
    Ok(Box::new(Endpoint::start(config, events)?))
}

// El orden importa al destruir: el agente suelta la entrada antes de cerrar la conexión.
struct Host {
    hub: Hub,
    supervisor: Supervisor,
    core: Box<dyn Core>,
    ui: UiServer,
    _network: Option<NetworkWatch>,
    files: HashMap<u32, Sender<Piece>>,
    /// Quien escribe lo que envían los celulares, y dónde.
    incoming: Files,
    landing: Landing,
    power: Box<dyn PowerControl>,
    consent: Consent,
    /// Cómo se lanza el agente, para la prueba de video.
    launch: Launch,
    app: PathBuf,
    updater: Option<Updater>,
    data: PathBuf,
    saver: Saver,
    inbox: Sender<Input>,
}

impl Host {
    fn work(&mut self, received: &Receiver<Input>, notices: &Receiver<Notice>) {
        loop {
            self.act();
            let now = Instant::now();
            let timer = match self.hub.deadline() {
                Some(at) => after(at.saturating_duration_since(now)),
                None => never(),
            };
            select! {
                recv(received) -> input => match input {
                    Ok(input) => self.hub.handle(input, Instant::now()),
                    // Este mismo hilo conserva un extremo: no puede pasar.
                    Err(_) => return,
                },
                recv(notices) -> notice => match notice {
                    Ok(Notice::Stop(reason)) => {
                        self.hub.handle(Input::Leaving(reason), Instant::now());
                        return self.act();
                    }
                    Ok(Notice::Suspending(done)) => {
                        self.hub.handle(Input::Leaving(FarewellReason::Suspend), Instant::now());
                        self.act();
                        drop(done);
                    }
                    Ok(Notice::Awake) => {
                        self.hub.handle(Input::Mains(on_mains()), Instant::now());
                        self.hub.handle(Input::Awake, Instant::now());
                    }
                    Ok(Notice::Mains) => self.hub.handle(Input::Mains(on_mains()), Instant::now()),
                    Err(_) => return,
                },
                recv(timer) -> _ => self.hub.review(Instant::now()),
            }
        }
    }

    /// Hace lo decidido, y lo que se decida por el camino.
    fn act(&mut self) {
        loop {
            let outputs = self.hub.take_outputs();
            if outputs.is_empty() {
                return;
            }
            outputs.into_iter().for_each(|output| self.perform(output));
        }
    }

    fn perform(&mut self, output: Output) {
        match output {
            Output::Core(command) => self.core.send(command),
            Output::Agent(message) => _ = self.supervisor.agent.send(&message),
            Output::RestartAgent => self.supervisor.restart(),
            Output::Avoid(steps) => self.supervisor.avoid(&steps),
            Output::Ui(ui, event) => {
                if self.ui.send(ui, &event) == Sent::VideoDropped {
                    self.hub.handle(Input::PhoneVideoDropped(ui), Instant::now());
                }
            }
            Output::InSession { session, uis, event } => self.ui.send_in_session(session, &uis, &event),
            Output::Save(saved) => self.saver.save(*saved),
            Output::OpenFile { transfer, ui, path } => {
                let client = self.ui.pipe(ui).ok_or(io::ErrorKind::BrokenPipe.into());
                let reader =
                    client.and_then(|client| files::open(transfer, path, client, self.inbox.clone()));
                self.keep_open(transfer, reader);
            }
            Output::OpenApp { transfer } => {
                let reader = files::open_own(transfer, self.app.clone(), self.inbox.clone());
                self.keep_open(transfer, reader);
            }
            Output::ReadFile { transfer, piece } => {
                if let Some(reader) = self.files.get(&transfer) {
                    let _ = reader.send(piece);
                }
            }
            Output::CloseFile { transfer } => _ = self.files.remove(&transfer),
            Output::Receive(peer, msg) => self.incoming.receive(peer, msg),
            Output::SaveFile { peer, id, name, size } => self.save(peer, id, name, size),
            Output::DropFile { peer, id } => self.incoming.cancel(peer, id),
            Output::DropFiles(peer) => self.incoming.gone(peer),
            Output::StayAwake(yes) => self.power.stay_awake(yes),
            Output::TestVideo => {
                let (launch, data, inbox) = (self.launch.clone(), self.data.clone(), self.inbox.clone());
                let test = move || _ = inbox.send(Input::VideoTested(trial::run(&launch, &data)));
                if !self.aside("prueba-video", test) {
                    self.hub.handle(Input::VideoTested(Vec::new()), Instant::now());
                }
            }
            Output::Report { ui, language, lines, mut names, window } => {
                let (logs, inbox) = (self.data.join(LOGS), self.inbox.clone());
                let session = launch::active_session().unwrap_or_default();
                let account = language.pick("Cuenta", "Account");
                names.extend(launch::user_name(session).map(|name| (name, account.into())));
                self.aside("informe", move || {
                    // Lo último que pasó suele ser lo que hay que contar.
                    journal::finish();
                    let text = report::write(&lines, &names, &window, &logs, language);
                    let _ = inbox.send(Input::Reported { ui, text });
                });
            }
            Output::Update(job) => {
                if let Some(updater) = &self.updater {
                    updater.perform(job);
                }
            }
            Output::Attended { uis, events } => self.ui.send_attended(uis, events),
            Output::Arrived { uis, arrived } => self.ui.send_arrived(uis, arrived),
            Output::SecureAttention => self.power.secure_attention(),
            Output::Power { action, force } => self.power.run(action, force),
            Output::OpenFirmware => self.power.open_firmware(),
            Output::AskWindows { token, newcomer } => {
                let (consent, inbox) = (self.consent.clone(), self.inbox.clone());
                let ask = move || _ = inbox.send(Input::Answered { token, answer: consent.ask(&newcomer) });
                if !self.aside("pregunta", ask) {
                    self.hub.handle(Input::Answered { token, answer: Answer::Nobody }, Instant::now());
                }
            }
        }
    }

    /// En su propio hilo: Descargas puede estar en una unidad de red apagada, y ahí se tiene la identidad de la persona.
    fn save(&mut self, peer: DeviceId, id: u32, name: String, size: u64) {
        let (landing, incoming, inbox) = (self.landing.clone(), self.incoming.clone(), self.inbox.clone());
        let open = move || {
            let opened = landing.open(&name, size);
            let place = match &opened {
                Ok((place, _)) => Ok(place.clone()),
                Err((session, _)) => Err(*session),
            };
            // Antes de que pueda llegar nada: el estado central lo cuenta desde que tiene sitio.
            let _ = inbox.send(Input::Landed { peer, id, place });
            match opened {
                Ok((_, target)) => incoming.accept(peer, id, target),
                Err((_, why)) => incoming.decline(peer, id, why),
            }
        };
        if !self.aside("destino", open) {
            self.hub.handle(Input::Landed { peer, id, place: Err(None) }, Instant::now());
            self.incoming.decline(peer, id, Declined::CannotWrite);
        }
    }

    fn keep_open(&mut self, transfer: u32, reader: io::Result<Sender<Piece>>) {
        match reader {
            Ok(reader) => _ = self.files.insert(transfer, reader),
            Err(error) => {
                let news = News::failed(&error);
                self.hub.handle(Input::File { transfer, news }, Instant::now());
            }
        }
    }

    /// Lo que puede tardar un minuto va en su propio hilo, y nadie lo espera: el servicio debe poder seguir, y
    /// también terminar, con eso a medias. `false` si no se pudo ni empezar.
    fn aside(&self, name: &str, work: impl FnOnce() + Send + 'static) -> bool {
        let started = std::thread::Builder::new().name(name.into()).spawn(work);
        started.inspect_err(|error| log::error!("no se pudo empezar {name}: {error}")).is_ok()
    }
}

/// Guarda desde su propio hilo: el disco puede tardar y la entrada no debe esperar.
struct Saver {
    pending: Option<Sender<Saved>>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    fn start(store: Store) -> io::Result<Self> {
        let (pending, received) = unbounded::<Saved>();
        let thread = std::thread::Builder::new().name("guardar".into()).spawn(move || {
            while let Ok(saved) = received.recv() {
                // Si se acumularon varios, el último ya incluye a los demás.
                let mut saved = received.try_iter().last().unwrap_or(saved);
                while let Err(error) = store.save(&saved) {
                    log::error!("no se pudieron guardar los datos: {error}");
                    match received.recv_timeout(Duration::from_secs(5)) {
                        Ok(newer) => saved = newer,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })?;
        Ok(Self { pending: Some(pending), thread: Some(thread) })
    }

    fn save(&self, saved: Saved) {
        if let Some(pending) = &self.pending {
            let _ = pending.send(saved);
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.pending = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
