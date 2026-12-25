//! Une el servicio con la bandeja, la ventana y el visor.
//!
//! Todo pasa, en orden, por un solo hilo ([`Desk`]), que sí puede esperar a que se cree una
//! ventana. Lo que no puede esperar va por su cuenta: los cuadros, del hilo de la tubería al
//! canal del visor; la entrada, del canal a la tubería.

use crate::cable::{self, CableContext, Joining, Target};
use crate::channel::{ChannelEvent, ViewerChannel};
use crate::contract::*;
use crate::link::{LinkEvent, ServiceLink};
use crate::screen::{Screen, Shape, TauriScreen};
use crate::state::{Model, Tray};
use crate::{report, shell};
use crossbeam_channel::{after, bounded, never, select, unbounded, Receiver, Sender, TryRecvError};
use mirror_proto::ipc::{PairingProblem, UiEvent, UiRequest, UpdateOrder, UpdateState, UpdateStep};
use mirror_proto::session::{InputEvent, StreamKind, ViewRequest};
use mirror_proto::DeviceId;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::ipc::Channel;
use tauri::{AppHandle, Runtime, State, WebviewWindow};

pub const MAIN: &str = "main";
/// Cada visor lleva un número detrás: así puede abrirse uno mientras el anterior se cierra.
pub const VIEWER: &str = "viewer-";

/// La forma de un celular cualquiera, hasta saber la del que se mira.
const USUAL_SHAPE: Shape = (1080, 2400);

/// De dónde salen las páginas de la app. En desarrollo, además, del servidor de Vite.
const ORIGINS: &[&str] = if cfg!(debug_assertions) {
    &["http://tauri.localhost", "http://localhost:4174", "http://127.0.0.1:4174"]
} else {
    &["http://tauri.localhost"]
};

/// Una página de la app no tiene a dónde ir: salir de aquí solo serviría para llevarse datos.
pub fn is_own_page(url: &tauri::Url) -> bool {
    ORIGINS.contains(&url.origin().ascii_serialization().as_str())
}

/// Un servicio que acepta la conexión contesta en el acto. Si no, es como si no estuviera, y se
/// mira otra vez cada tanto.
const SILENCE: Duration = Duration::from_secs(2);
/// Lo que se espera a la preparación por cable al salir. Windows da 5 s al cerrar la sesión.
const CABLE_GOODBYE: Duration = Duration::from_secs(4);
/// Con el visor minimizado este rato, el celular deja de mostrarse y puede apagar la pantalla.
const NAP: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(30) };
/// El servicio hace el informe en unas centésimas. Si tarda más, se guarda con lo que sabe la app.
const REPORT_PATIENCE: Duration =
    if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(5) };
/// Las de todo lo que usa Slipcast. Lo deja el instalador junto a este programa.
const LICENSES: &str = "Licencias.txt";
/// Con la ventana abierta, cada cuánto se busca a los celulares que no están en la nube. Cerrada, nunca: contestar
/// los despierta.
const SEEK_EVERY: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(60) };
/// Cada cuánto se mira si hay un celular enchufado, solo con la pantalla de unir a la vista.
const LOOK_EVERY: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(1) };

/// La app vista desde fuera de su hilo.
#[derive(Clone)]
pub struct App {
    jobs: Sender<Job>,
    cable: Arc<Mutex<Option<CableJob>>>,
}

impl App {
    fn new() -> (Self, Receiver<Job>) {
        let (jobs, queue) = unbounded();
        (Self { jobs, cable: Arc::default() }, queue)
    }

    pub fn push(&self, job: Job) {
        // Solo falla si la app ya se está cerrando.
        let _ = self.jobs.send(job);
    }

    /// Al salir a mitad de una preparación por cable: le da un momento para retirar del celular
    /// lo que copió y soltarlo.
    pub fn leave_cable(&self) {
        let Some(job) = self.cable.lock().take() else { return };
        job.cancelled.store(true, Ordering::Relaxed);
        let _ = job.ended.recv_timeout(CABLE_GOODBYE);
    }
}

pub enum Job {
    Service(LinkEvent),
    /// La ventana principal cargó y quiere saberlo todo.
    Page(Channel<AppEvent>),
    MainClosed,
    Request(AppRequest),
    OpenMain,
    /// Abre la ventana donde se une el primer celular.
    OpenPairing,
    ViewerUrl(String, Sender<String>),
    ViewerSaid(FromViewer),
    /// Se minimizó, o volvió.
    ViewerMinimized(bool),
    ViewerClosed(String),
    DropTarget(bool),
    Dropped(Vec<PathBuf>),
    SendFiles(DeviceId, Vec<PathBuf>),
    /// Ya se miró qué es cada uno: `None` si no se puede enviar.
    Send(DeviceId, Vec<Option<String>>),
    Cable(CableStatus),
    /// Una preparación se cortó con el celular ya tocado.
    CableHalfway(Arc<AtomicBool>),
    /// Esa preparación quiere una invitación para el cable, y saber qué pasa con ella.
    Join(Arc<AtomicBool>, Sender<Joining>),
    /// La persona eligió dónde guardar el informe.
    SaveReport(PathBuf),
    /// Ahí quedó, o no se pudo.
    ReportSaved(bool),
}

/// Para quién está abierta la puerta del servicio, por la que se unen los celulares.
enum Door {
    Closed,
    /// Para la ventana, que enseña el código.
    Page,
    /// Para una preparación por cable, que le da la invitación al celular.
    Cable(Sender<Joining>),
}

/// A dónde van los cuadros. Lo consulta el hilo de la tubería con cada uno.
type Frames = Arc<Mutex<Option<(DeviceId, ViewerChannel)>>>;

struct Viewer {
    id: DeviceId,
    label: String,
    name: String,
    /// La dirección del canal, hasta que la página la pide.
    url: Option<String>,
    stream: Option<Shape>,
    /// Esa imagen empezó después del último estado del servicio, que aún no la da por vista.
    fresh: bool,
    /// El celular dejó de mostrarse: no se le vuelve a llamar sin que lo pida la persona.
    ended: bool,
    /// Lleva rato minimizado: al celular se le llamará cuando vuelva.
    asleep: bool,
    /// Lo último que se le contó del celular.
    told: Option<ToViewer>,
}

struct Desk<S: Screen> {
    app: App,
    screen: S,
    link: ServiceLink,
    model: Model,
    tray: Tray,
    page: Option<Channel<AppEvent>>,
    /// Toca volver a buscar a los celulares.
    seek: Receiver<Instant>,
    files: Vec<FileProgress>,
    countdown: Option<(Countdown, Instant)>,
    viewer: Option<Viewer>,
    /// Vence si el visor sigue minimizado.
    nap: Receiver<Instant>,
    viewers: u32,
    frames: Frames,
    /// Forma de la pantalla de cada celular la última vez que se vio.
    shapes: HashMap<DeviceId, Shape>,
    door: Door,
    /// Toca mirar si hay un celular enchufado.
    look: Receiver<Instant>,
    /// Lo último que se contó de eso.
    plugged: Option<bool>,
    /// La página que está por cargar tiene que empezar donde se une el primer celular.
    to_pairing: bool,
    /// Algo quedó a medio preparar y aún no se ha dicho.
    halfway: Option<&'static str>,
    /// Vence si el servicio aceptó la conexión y no contó nada.
    silence: Receiver<Instant>,
    /// Cómo va lo de la versión nueva, según el servicio.
    update: Option<UpdateState>,
    /// Ya se avisó de que no funcionó.
    told_failure: bool,
    /// Dónde va el informe que se está haciendo.
    report: Option<PathBuf>,
    /// Vence si el servicio no lo hace.
    late_report: Receiver<Instant>,
    outside: Outside,
}

/// Lo que se hace con el celular enchufado. Las pruebas ponen otro.
#[derive(Clone, Copy)]
struct Outside {
    /// El trabajo del cable.
    prepare: fn(&CableContext),
    /// Si hay uno.
    plugged: fn() -> bool,
}

impl Outside {
    const REAL: Self = Self { prepare: cable::run, plugged: mirror_cable::phone_plugged };
}

struct CableJob {
    /// También identifica al trabajo.
    cancelled: Arc<AtomicBool>,
    television: bool,
    confirm: Sender<()>,
    /// Se corta cuando el trabajo termina del todo y suelta el celular.
    ended: Receiver<()>,
}

/// Arranca la conexión, la bandeja y el hilo que lo lleva todo.
pub fn start<R: Runtime>(handle: &AppHandle<R>, pipe_name: &str) -> anyhow::Result<App> {
    launch(pipe_name, Outside::REAL, |app, tray| Ok(TauriScreen::new(handle, app, tray)?))
}

fn launch<S: Screen + 'static>(
    pipe_name: &str,
    outside: Outside,
    screen: impl FnOnce(App, &Tray) -> anyhow::Result<S>,
) -> anyhow::Result<App> {
    let (app, queue) = App::new();
    let model = Model::default();
    let tray = model.tray();
    let screen = screen(app.clone(), &tray)?;
    let frames = Frames::default();
    let link = ServiceLink::spawn(pipe_name.into(), route(app.clone(), frames.clone()))?;
    let desk = Desk {
        app: app.clone(),
        screen,
        link,
        model,
        tray,
        page: None,
        seek: never(),
        files: Vec::new(),
        countdown: None,
        viewer: None,
        nap: never(),
        viewers: 0,
        frames,
        shapes: HashMap::new(),
        door: Door::Closed,
        look: never(),
        plugged: None,
        to_pairing: false,
        halfway: None,
        silence: never(),
        update: None,
        told_failure: false,
        report: None,
        late_report: never(),
        outside,
    };
    thread::Builder::new().name("app".into()).spawn(move || desk.run(queue))?;
    Ok(app)
}

/// Los cuadros van directos al visor; lo demás, a la cola.
fn route(app: App, frames: Frames) -> impl FnMut(LinkEvent) + Send {
    move |event| {
        if let LinkEvent::Message(message) = event {
            match *message {
                UiEvent::PhoneFrame { id, frame } => {
                    if let Some((_, channel)) = frames.lock().as_ref().filter(|(viewed, _)| *viewed == id) {
                        channel.frame(frame);
                    }
                }
                other => app.push(Job::Service(LinkEvent::Message(Box::new(other)))),
            }
        } else {
            app.push(Job::Service(event));
        }
    }
}

impl<S: Screen> Desk<S> {
    fn run(mut self, queue: Receiver<Job>) {
        loop {
            select! {
                recv(queue) -> job => match job {
                    Ok(job) => self.work(job),
                    Err(_) => return,
                },
                recv(self.silence) -> _ => {
                    self.silence = after(SILENCE);
                    self.lost(&"aceptó la conexión y no dice nada");
                }
                recv(self.nap) -> _ => self.rest_phone(),
                recv(self.look) -> _ => self.look_for_phone(),
                recv(self.seek) -> _ => self.seek_phones(),
                recv(self.late_report) -> _ => self.save_own_report(),
            }
        }
    }

    fn work(&mut self, job: Job) {
        match job {
            Job::Service(event) => self.service(event),
            Job::Page(page) => self.greet(page),
            Job::MainClosed => {
                self.page = None;
                self.stop_cable();
                // Un código que ya nadie ve no debe seguir valiendo.
                self.close_door();
                (self.look, self.seek) = (never(), never());
                self.screen.remember();
            }
            Job::Request(request) => self.request(request),
            Job::OpenMain => self.screen.open_main(),
            Job::OpenPairing => {
                self.screen.open_main();
                if self.page.is_some() {
                    self.tell(AppEvent::ShowPairing);
                } else {
                    self.to_pairing = true;
                }
            }
            Job::ViewerUrl(label, reply) => self.viewer_url(&label, reply),
            Job::ViewerSaid(message) => self.viewer_said(message),
            Job::ViewerMinimized(true) => self.nap = after(NAP),
            Job::ViewerMinimized(false) => self.viewer_back(),
            Job::ViewerClosed(label) => {
                if self.viewer.as_ref().is_some_and(|v| v.label == label) {
                    self.forget_viewer();
                }
                self.screen.remember();
            }
            Job::DropTarget(over) => self.tell_viewer(ToViewer::DropTarget { over }),
            Job::Dropped(paths) => {
                self.tell_viewer(ToViewer::DropTarget { over: false });
                if let Some(id) = self.viewer.as_ref().map(|v| v.id) {
                    self.send_files(id, paths);
                }
            }
            Job::SendFiles(id, paths) => self.send_files(id, paths),
            Job::Send(id, files) => self.send(id, files),
            Job::Cable(status) => {
                // Solo se abre para unirlos, que es el último paso, y al empezar, para saber si se puede. Lo que el
                // celular no llegue a usar no debe seguir valiendo.
                let joining = status.steps.contains(&(CableStep::Pair, StepState::Active));
                if !joining && matches!(self.door, Door::Cable(_)) {
                    self.close_door();
                }
                self.tell(AppEvent::Cable(status));
            }
            Job::CableHalfway(which) => {
                // Si ya se está repitiendo, lo dirá ese otro intento.
                let last = |job: &&CableJob| Arc::ptr_eq(&job.cancelled, &which);
                let television = self.app.cable.lock().as_ref().filter(last).map(|job| job.television);
                if let Some(television) = television {
                    self.halfway = Some(if television {
                        "El televisor quedó a medio preparar. Repite la preparación para terminarla."
                    } else {
                        "El celular quedó a medio preparar. Repite la preparación por cable para terminarla."
                    });
                    self.tell_halfway();
                }
            }
            // Uno abandonado puede enterarse tarde, con la puerta ya abierta para la ventana.
            Job::Join(which, _) if which.load(Ordering::Relaxed) => {}
            Job::Join(_, news) => {
                if self.link.send(UiRequest::BeginPairing { cable: true }) {
                    self.door = Door::Cable(news);
                }
            }
            Job::SaveReport(path) => self.make_report(path),
            Job::ReportSaved(ok) => self.tell(AppEvent::ReportSaved { ok }),
        }
    }

    // --- El servicio ---

    fn service(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Connected => {
                self.silence = after(SILENCE);
                self.model.standard = false;
                // Un servicio recién arrancado no sabe que se estaba viendo un celular.
                if let Some(id) = self.viewer.as_ref().filter(|v| !v.ended && !v.asleep).map(|v| v.id) {
                    self.call_phone(id);
                }
            }
            LinkEvent::Down(e) => {
                self.silence = never();
                self.door = Door::Closed;
                self.lost(&e);
            }
            LinkEvent::Message(message) => self.heard(*message),
        }
    }

    fn lost(&mut self, why: &dyn std::fmt::Display) {
        if self.model.down(Instant::now()) {
            log::warn!("sin servicio: {why}");
            self.files.clear();
            self.set_countdown(None);
            self.tell_state();
        }
    }

    fn heard(&mut self, message: UiEvent) {
        match message {
            UiEvent::State(state) => {
                self.silence = never();
                for name in self.model.update(state, Instant::now()) {
                    self.screen.announce(&name);
                }
                if self.viewer.as_ref().is_some_and(|v| self.model.device(v.id).is_none()) {
                    // Lo olvidaron: ya no hay a quién volver a llamar.
                    self.close_viewer();
                }
                self.viewer.iter_mut().for_each(|v| v.fresh = false);
                self.tell_state();
                self.review_update();
            }
            // Justo detrás viene el estado, y se cuentan juntos.
            UiEvent::Account { admin } => self.model.standard = !admin,
            UiEvent::PhoneInfo { id, state } => {
                let devices = self.model.state.iter_mut().flat_map(|s| &mut s.devices);
                devices.filter(|d| d.id == id).for_each(|d| d.phone = Some(state));
                self.tell_state();
            }
            UiEvent::Invite { text, ttl_secs, ended } => match &self.door {
                Door::Page => self.tell(AppEvent::Invite { text, ttl_secs, ended }),
                // Vale desde otra red: no tiene por qué verla nadie más.
                Door::Cable(job) => _ = job.send(Joining::Invited(text)),
                // Nadie lo está viendo, así que tampoco debe valer.
                Door::Closed => _ = self.link.send(UiRequest::CancelPairing),
            },
            UiEvent::PairingAsk { name, left } => self.tell(AppEvent::PairingAsk { name, left }),
            UiEvent::PairingConfirm { name } => {
                self.tell_cable(Joining::Asking);
                self.tell(AppEvent::PairingConfirm { name });
            }
            UiEvent::PairingEnded { paired, reason } => {
                self.tell_cable(match (&paired, reason) {
                    (Some(_), _) => Joining::Joined,
                    (None, why) => Joining::Refused(why.unwrap_or(PairingProblem::Expired)),
                });
                self.door = Door::Closed;
                self.tell(AppEvent::PairingEnded { paired, reason });
            }
            UiEvent::PhoneStream { id, info } => {
                let shape = (info.width, info.height);
                self.shapes.insert(id, shape);
                let Some(viewer) = self.viewer.as_mut().filter(|v| v.id == id) else { return };
                (viewer.stream, viewer.fresh) = (Some(shape), true);
                self.screen.reshape_viewer(shape);
                self.tell_viewer(ToViewer::Stream { width: info.width, height: info.height });
                self.tell_device();
            }
            UiEvent::PhoneEnded { id, reason } => {
                if let Some(viewer) = self.viewer.as_mut().filter(|v| v.id == id) {
                    (viewer.stream, viewer.ended) = (None, true);
                    self.tell_viewer(ToViewer::Ended { reason });
                }
            }
            UiEvent::FileProgress { transfer, id, name, sent, size, failed } => {
                self.files.retain(|f| f.transfer != transfer);
                let progress = FileProgress { transfer, id, name, sent, size, failed };
                if !failed && sent < size {
                    self.files.push(progress.clone());
                }
                if self.viewer.as_ref().is_some_and(|v| v.id == id) {
                    self.tell_viewer(ToViewer::File(progress.clone()));
                }
                self.tell(AppEvent::File(progress));
            }
            UiEvent::PowerCountdown { action, seconds, firmware } => {
                self.set_countdown((seconds > 0).then_some(Countdown { action, seconds, firmware }));
            }
            UiEvent::Diagnostics(report) => self.tell(AppEvent::Diagnostics { lines: report.lines }),
            UiEvent::Update(state) => {
                self.update = Some(state);
                self.tell_update();
                self.review_update();
            }
            UiEvent::Report { text } => self.save_report(text),
            UiEvent::Error { text } => self.tell_error(text),
            // El portapapeles de Windows lo pone el agente, que está siempre.
            // Ya se entregó por el camino corto.
            UiEvent::PhoneFrame { .. } => {}
        }
    }

    /// Falla en silencio solo con la ventana cerrada o el servicio caído, y de eso ya se avisa. Devuelve si
    /// el servicio lo recibió.
    fn ask(&mut self, request: UiRequest) -> bool {
        let sent = self.link.send(request);
        if !sent {
            self.tell_error(
                "Slipcast no está respondiendo en este PC. Vuelve a intentarlo en un momento.".into(),
            );
            // La página ya lo dio por hecho.
            self.tell(self.snapshot());
            self.tell_update();
        }
        sent
    }

    // --- Lo que se cuenta ---

    /// Bandeja, ventana y visor, solo si algo cambió para ellos.
    fn tell_state(&mut self) {
        let tray = self.model.tray();
        if tray != self.tray {
            self.tray = tray.clone();
            self.screen.show_tray(tray);
        }
        self.tell(self.snapshot());
        self.tell_device();
    }

    fn snapshot(&self) -> AppEvent {
        let Model { service, state, standard, .. } = &self.model;
        AppEvent::Snapshot { service: *service, state: state.clone(), standard: *standard }
    }

    fn tell_update(&self) {
        if let Some(update) = &self.update {
            self.tell(AppEvent::Update(update.clone()));
        }
    }

    fn tell(&self, event: AppEvent) {
        if let Some(page) = &self.page {
            let _ = page.send(event);
        }
    }

    fn tell_viewer(&self, message: ToViewer) {
        if let Some((_, channel)) = &*self.frames.lock() {
            channel.send(message);
        }
    }

    fn tell_device(&mut self) {
        let Some(viewer) = &mut self.viewer else { return };
        let device = self.model.device(viewer.id);
        if let Some(device) = device {
            viewer.name.clone_from(&device.name);
        }
        let (name, phone) = (viewer.name.clone(), device.and_then(|d| d.phone));
        let link = self.model.viewer_link(viewer.id, viewer.stream.is_some() && !viewer.fresh);
        let news = Some(ToViewer::Device { name, phone, link });
        if viewer.told != news {
            viewer.told = news.clone();
            news.into_iter().for_each(|news| self.tell_viewer(news));
        }
    }

    fn tell_error(&self, text: String) {
        self.tell_viewer(ToViewer::Error { text: text.clone() });
        self.tell(AppEvent::Error { text });
    }

    /// Con la ventana cerrada, espera a que alguien la abra.
    fn tell_halfway(&mut self) {
        if let Some(text) = self.page.as_ref().and_then(|_| self.halfway.take()) {
            self.tell(AppEvent::Error { text: text.into() });
        }
    }

    // --- La ventana principal ---

    fn greet(&mut self, page: Channel<AppEvent>) {
        self.page = Some(page);
        self.tell(self.snapshot());
        self.tell_update();
        if std::mem::take(&mut self.to_pairing) {
            self.tell(AppEvent::ShowPairing);
        }
        for file in self.files.clone() {
            self.tell(AppEvent::File(file));
        }
        if let Some((countdown, since)) = self.countdown {
            let seconds = countdown.seconds.saturating_sub(since.elapsed().as_secs() as u8);
            self.tell(AppEvent::Power { countdown: Some(Countdown { seconds, ..countdown }) });
        }
        self.tell_halfway();
        self.seek_phones();
    }

    /// Al suscribirse otra vez, el servicio cuenta todo de nuevo y pregunta quién está cerca.
    fn seek_phones(&mut self) {
        self.link.send(UiRequest::Subscribe);
        self.seek = after(SEEK_EVERY);
    }

    fn request(&mut self, request: AppRequest) {
        let request = match request {
            AppRequest::OpenPhone { id } => return self.open_phone(id),
            AppRequest::ClosePhone { id } if self.viewer.as_ref().is_some_and(|v| v.id == id) => {
                return self.close_viewer();
            }
            AppRequest::SendFiles { id } => return self.choose_files(id, false),
            AppRequest::PrepareByCable => return self.start_cable(Target::Phone),
            AppRequest::PrepareTelevision { address, code } => {
                return self.start_cable(Target::Television { address, code });
            }
            AppRequest::ConfirmCable => {
                if let Some(job) = &*self.app.cable.lock() {
                    let _ = job.confirm.send(());
                }
                return;
            }
            AppRequest::CancelCable => return self.stop_cable(),
            AppRequest::CancelPairing => {
                self.look = never();
                // Se puede salir de esa pantalla para preparar un celular por cable: esa puerta no es suya.
                if matches!(self.door, Door::Page) {
                    self.close_door();
                }
                return;
            }
            AppRequest::BeginPairing => {
                if self.ask(UiRequest::BeginPairing { cable: false }) {
                    (self.door, self.plugged) = (Door::Page, None);
                    self.look_for_phone();
                }
                return;
            }
            AppRequest::PairingNumber { digits } => UiRequest::PairingNumber { digits },
            AppRequest::Forget { id } => UiRequest::Forget { id },
            AppRequest::Rename { id, name } => UiRequest::Rename { id, name },
            AppRequest::SetSettings { settings } => UiRequest::SetSettings(settings),
            AppRequest::ClosePhone { id } => UiRequest::ClosePhone { id },
            AppRequest::EndSession { id } => UiRequest::EndSession { id },
            AppRequest::CancelFile { transfer } => UiRequest::CancelFile { transfer },
            AppRequest::CancelPower => UiRequest::CancelPower,
            AppRequest::RestartToFirmware => UiRequest::RestartToFirmware,
            AppRequest::Diagnostics => UiRequest::Diagnostics,
            AppRequest::Update { order } => UiRequest::Update(order),
            AppRequest::TestVideo => UiRequest::TestVideo,
            AppRequest::SaveReport => return self.screen.choose_report(),
            AppRequest::OpenLicenses => {
                let path = std::env::current_exe().unwrap_or_default().with_file_name(LICENSES);
                return self.open(
                    path.as_ref(),
                    "No se pudo abrir el archivo de licencias. Vuelve a instalar Slipcast.",
                );
            }
            AppRequest::OpenOptionalFeatures => {
                return self.open(
                    shell::OPTIONAL_FEATURES.as_ref(),
                    "No se pudo abrir la Configuración de Windows.",
                );
            }
        };
        self.ask(request);
    }

    fn open(&mut self, what: &OsStr, problem: &str) {
        if let Err(e) = self.screen.open(what) {
            log::warn!("no se pudo abrir algo fuera de la app: {e}");
            self.tell_error(problem.into());
        }
    }

    // --- La versión nueva ---

    /// Se está preparando un celular. Uno que se está dejando no cuenta: termina antes de que llegue nada.
    fn preparing(&self) -> bool {
        self.app.cable.lock().as_ref().is_some_and(|job| {
            !job.cancelled.load(Ordering::Relaxed) && job.ended.try_recv() != Err(TryRecvError::Disconnected)
        })
    }

    /// Cambiar de versión cierra la app, y dejaría a medias el celular que se esté preparando. Lo demás es avisar, una
    /// vez, de que hay una versión nueva o de que no funcionó.
    fn review_update(&mut self) {
        let preparing = self.preparing();
        let pc = self.model.state.as_ref().filter(|_| self.model.service == ServiceStatus::Ready);
        let notify = pc.is_some_and(|pc| pc.settings.notify_updates);
        let Some(update) = &mut self.update else { return };
        match update.step {
            UpdateStep::Downloading { .. } | UpdateStep::Waiting { .. } if preparing => {
                self.link.send(UiRequest::Update(UpdateOrder::Cancel));
            }
            UpdateStep::Available if notify && !preparing && !update.told && !update.later => {
                // Lo recuerda el servicio, pero hasta que lo cuente puede llegar otro estado.
                update.told = true;
                self.link.send(UiRequest::Update(UpdateOrder::Told));
                if !self.screen.is_watched() {
                    self.screen.announce_update();
                }
            }
            // La app volvió solo a la bandeja. Al servicio se lo dirá la persona, cuando lo lea en la ventana.
            UpdateStep::RolledBack if !update.told && !self.told_failure => {
                let (Some(failed), Some(pc)) = (&update.version, pc) else { return };
                self.told_failure = true;
                if !self.screen.is_watched() {
                    self.screen.announce_failure(failed, &pc.version);
                }
            }
            _ => {}
        }
    }

    // --- El informe ---

    fn make_report(&mut self, path: PathBuf) {
        self.report = Some(path);
        let window = report::window_log(self.model.state.as_ref());
        if self.link.send(UiRequest::Report { window }) {
            self.late_report = after(REPORT_PATIENCE);
        } else {
            self.save_own_report();
        }
    }

    fn save_own_report(&mut self) {
        self.save_report(report::without_service(self.model.state.as_ref()));
    }

    fn save_report(&mut self, text: String) {
        self.late_report = never();
        // Uno que llega tarde ya no hace falta.
        let Some(path) = self.report.take() else { return };
        let app = self.app.clone();
        // En una unidad de red apagada puede tardar medio minuto.
        thread::spawn(move || {
            let saved = std::fs::write(path, text);
            if let Err(e) = &saved {
                log::warn!("no se pudo guardar el informe: {e}");
            }
            app.push(Job::ReportSaved(saved.is_ok()));
        });
    }

    // --- Unirse ---

    /// El servicio deja de atender a quien quiera unirse.
    fn close_door(&mut self) {
        if !matches!(std::mem::replace(&mut self.door, Door::Closed), Door::Closed) {
            self.link.send(UiRequest::CancelPairing);
        }
    }

    fn tell_cable(&self, what: Joining) {
        if let Door::Cable(job) = &self.door {
            let _ = job.send(what);
        }
    }

    /// Enchufar el celular es lo natural con la pantalla de unir delante, y por cable queda mejor preparado.
    fn look_for_phone(&mut self) {
        let phone = (self.outside.plugged)();
        if self.plugged.replace(phone) != Some(phone) {
            self.tell(AppEvent::Plugged { phone });
        }
        self.look = after(LOOK_EVERY);
    }

    /// La cuenta atrás tiene que verse aunque la ventana esté cerrada o tapada.
    fn set_countdown(&mut self, countdown: Option<Countdown>) {
        let (before, after) = (self.countdown.is_some(), countdown.is_some());
        self.countdown = countdown.map(|c| (c, Instant::now()));
        if before != after {
            self.screen.keep_main_on_top(after);
            if after {
                self.screen.open_main();
            }
        }
        if before || after {
            self.tell(AppEvent::Power { countdown });
        }
    }

    // --- El visor ---

    fn open_phone(&mut self, id: DeviceId) {
        if self.viewer.as_ref().is_some_and(|v| v.id == id) {
            return self.screen.focus_viewer();
        }
        let Some(device) = self.model.device(id) else { return };
        if device.outdated.is_some() {
            // No se entenderían, y la ventana ya dice cuál hay que actualizar.
            return self.screen.open_main();
        }
        let name = device.name.clone();
        self.close_viewer();
        let url = match self.open_channel(id) {
            Ok(url) => url,
            Err(e) => return self.tell_error(format!("No se pudo preparar el visor: {e}")),
        };
        // Mientras la ventana se crea, el celular ya se está conectando.
        self.call_phone(id);
        self.viewers += 1;
        let label = format!("{VIEWER}{}", self.viewers);
        let shape = self.shapes.get(&id).copied().unwrap_or(USUAL_SHAPE);
        let opened = self.screen.open_viewer(&label, &name, shape);
        self.viewer = Some(Viewer {
            id,
            label,
            name,
            url: Some(url),
            stream: None,
            fresh: false,
            ended: false,
            asleep: false,
            told: None,
        });
        if let Err(e) = opened {
            log::error!("no se pudo abrir el visor: {e}");
            self.forget_viewer();
            return self.tell_error("No se pudo abrir la ventana del celular.".into());
        }
        self.tell_device();
    }

    fn call_phone(&self, id: DeviceId) {
        let (side, fps) = self.screen.wanted();
        let view = ViewRequest {
            max_width: side,
            max_height: side,
            max_fps: fps,
            ..ViewRequest::new(StreamKind::PhoneScreen)
        };
        self.link.send(UiRequest::OpenPhone { id, view });
    }

    fn open_channel(&self, id: DeviceId) -> std::io::Result<String> {
        let (link, app) = (self.link.clone(), self.app.clone());
        let channel = ViewerChannel::open(ORIGINS, move |event| {
            let request = match event {
                ChannelEvent::Said(FromViewer::Input { events }) => UiRequest::PhoneInput { id, events },
                ChannelEvent::Said(FromViewer::Move { touches }) => UiRequest::PhoneTouchMove { id, touches },
                ChannelEvent::Said(message) => return app.push(Job::ViewerSaid(message)),
                ChannelEvent::NeedsKeyframe => UiRequest::PhoneNeedsKeyframe { id },
                ChannelEvent::Report(report) => UiRequest::PhoneReport { id, report },
                ChannelEvent::Gone => UiRequest::PhoneInput { id, events: vec![InputEvent::ReleaseAll] },
            };
            link.send(request);
        })?;
        let url = channel.url().to_owned();
        *self.frames.lock() = Some((id, channel));
        Ok(url)
    }

    /// La primera vez entrega el canal que ya espera. Si la página lo perdió, abre otro.
    fn viewer_url(&mut self, label: &str, reply: Sender<String>) {
        let Some(viewer) = self.viewer.as_mut().filter(|v| v.label == label) else { return };
        if let Some(url) = viewer.url.take() {
            let _ = reply.send(url);
            return;
        }
        viewer.told = None;
        let (id, stream) = (viewer.id, viewer.stream);
        match self.open_channel(id) {
            Ok(url) => drop(reply.send(url)),
            Err(e) => return log::error!("no se pudo reabrir el canal del visor: {e}"),
        }
        self.tell_device();
        if let Some((width, height)) = stream {
            self.tell_viewer(ToViewer::Stream { width, height });
            // Con la pantalla quieta, el celular no manda nada si no se le pide.
            self.link.send(UiRequest::PhoneNeedsKeyframe { id });
        }
    }

    /// Nadie lo mira hace rato: que el celular pueda apagar la pantalla.
    fn rest_phone(&mut self) {
        if let Some(viewer) = self.viewer.as_mut().filter(|v| !v.ended) {
            viewer.asleep = true;
            self.link.send(UiRequest::ClosePhone { id: viewer.id });
        }
    }

    /// Dejó de estar minimizado.
    fn viewer_back(&mut self) {
        self.nap = never();
        let Some(viewer) = &mut self.viewer else { return };
        let (id, stream) = (viewer.id, viewer.stream);
        // Antes que nada: la persona ya está esperando la imagen.
        if std::mem::take(&mut viewer.asleep) && !viewer.ended {
            self.call_phone(id);
        }
        // Pudo girar mientras tanto.
        if let Some(shape) = stream {
            self.screen.reshape_viewer(shape);
        }
    }

    fn viewer_said(&mut self, message: FromViewer) {
        let Some(id) = self.viewer.as_ref().map(|v| v.id) else { return };
        match message {
            FromViewer::Retry => {
                self.viewer.iter_mut().for_each(|v| v.ended = false);
                self.call_phone(id);
            }
            FromViewer::SendFiles => self.choose_files(id, true),
            FromViewer::CancelFile { transfer } => _ = self.ask(UiRequest::CancelFile { transfer }),
            FromViewer::Close => self.close_viewer(),
            // Lo demás no pasa por aquí.
            _ => {}
        }
    }

    fn close_viewer(&mut self) {
        if self.viewer.is_some() {
            self.screen.close_viewer();
            self.forget_viewer();
        }
    }

    fn forget_viewer(&mut self) {
        self.nap = never();
        *self.frames.lock() = None;
        if let Some(viewer) = self.viewer.take() {
            // El servicio suelta lo que siguiera pulsado en el celular.
            self.link.send(UiRequest::ClosePhone { id: viewer.id });
        }
    }

    // --- Archivos ---

    fn choose_files(&mut self, id: DeviceId, over_viewer: bool) {
        if let Some(name) = self.model.device(id).map(|d| d.name.clone()) {
            self.screen.choose_files(id, &name, over_viewer);
        }
    }

    /// Mirar qué es cada uno puede tardar medio minuto si está en una unidad de red apagada, y
    /// este hilo no puede esperar tanto.
    fn send_files(&self, id: DeviceId, paths: Vec<PathBuf>) {
        let app = self.app.clone();
        let sendable = |path: PathBuf| path.is_file().then(|| path.into_os_string().into_string().ok())?;
        thread::spawn(move || app.push(Job::Send(id, paths.into_iter().map(sendable).collect())));
    }

    fn send(&mut self, id: DeviceId, files: Vec<Option<String>>) {
        let rejected = files.contains(&None);
        for path in files.into_iter().flatten() {
            self.ask(UiRequest::SendFile { id, path });
        }
        if rejected {
            self.tell_error("Las carpetas no se pueden enviar. Comprímelas en un archivo y envíalo.".into());
        }
    }

    // --- Preparar por cable, o por la red ---

    fn start_cable(&mut self, target: Target) {
        self.stop_cable();
        self.halfway = None;
        let cancelled = Arc::new(AtomicBool::new(false));
        let (confirm, confirmed) = unbounded();
        let (working, ended) = bounded(0);
        let television = target.is_television();
        let job = CableJob { cancelled: cancelled.clone(), television, confirm, ended };
        let previous = self.app.cable.lock().replace(job);
        let (reports, quiet) = (self.app.clone(), cancelled.clone());
        let (joins, joining) = (self.app.clone(), cancelled.clone());
        let (halfway, which) = (self.app.clone(), cancelled.clone());
        let context = CableContext {
            target,
            report: Box::new(move |status| {
                // Lo que diga un trabajo abandonado ya no interesa.
                if !quiet.load(Ordering::Relaxed) {
                    reports.push(Job::Cable(status));
                }
            }),
            join: Box::new(move || {
                let (news, heard) = unbounded();
                joins.push(Job::Join(joining.clone(), news));
                heard
            }),
            halfway: Box::new(move || halfway.push(Job::CableHalfway(which.clone()))),
            confirmed,
            cancelled,
        };
        let prepare = self.outside.prepare;
        let spawned = thread::Builder::new().name("cable".into()).spawn(move || {
            let _working: Sender<()> = working;
            // Dos a la vez se quitarían el celular el uno al otro.
            if let Some(previous) = previous {
                let _ = previous.ended.recv();
            }
            prepare(&context);
        });
        if let Err(e) = spawned {
            self.tell_error(format!("No se pudo empezar: {e}"));
        }
        self.review_update();
    }

    fn stop_cable(&mut self) {
        if let Some(job) = &*self.app.cable.lock() {
            job.cancelled.store(true, Ordering::Relaxed);
        }
        if matches!(self.door, Door::Cable(_)) {
            self.close_door();
        }
    }
}

// --- Lo que pueden llamar las páginas; quién, lo dice capabilities/ ---

#[tauri::command]
pub fn connect(app: State<'_, App>, events: Channel<AppEvent>) {
    app.push(Job::Page(events));
}

#[tauri::command]
pub fn request(app: State<'_, App>, request: AppRequest) {
    app.push(Job::Request(request));
}

/// Dirección del canal del visor que pregunta. Espera fuera del hilo principal.
#[tauri::command(async)]
pub fn viewer_channel<R: Runtime>(app: State<'_, App>, window: WebviewWindow<R>) -> Result<String, String> {
    let (reply, url) = bounded(1);
    app.push(Job::ViewerUrl(window.label().to_owned(), reply));
    url.recv_timeout(Duration::from_secs(10)).map_err(|_| "el visor ya no está abierto".into())
}

pub fn with_commands<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![connect, request, viewer_channel])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe::{tests::test_name, Pipe};
    use crossbeam_channel::RecvTimeoutError;
    use mirror_proto::ipc::{DeviceView, Outdated, PathKind, Settings, UiState, VideoPacket, WakeStatus};
    use mirror_proto::session::{Codec, PhoneState, StreamEndReason, StreamInfo};
    use mirror_proto::signal::PowerAction;
    use mirror_proto::DeviceKind;
    use serde_json::{json, Value};
    use std::net::TcpStream;
    use std::sync::atomic::AtomicU32;
    use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponseBody};
    use tauri::test::{get_ipc_response, mock_builder, MockRuntime, INVOKE_KEY};
    use tauri::webview::InvokeRequest;
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    use tungstenite::client::IntoClientRequest;
    use tungstenite::stream::MaybeTlsStream;
    use tungstenite::{Message, WebSocket};

    const PATIENCE: Duration = Duration::from_secs(10);
    const PHONE: DeviceId = DeviceId([1; 16]);
    const TABLET: DeviceId = DeviceId([2; 16]);

    // --- Una app entera entre un servicio y una pantalla de mentira ---

    struct FakeScreen {
        log: Sender<String>,
        /// La ventana está delante.
        watched: Arc<AtomicBool>,
    }

    impl FakeScreen {
        fn note(&self, what: String) {
            let _ = self.log.send(what);
        }
    }

    impl Screen for FakeScreen {
        fn show_tray(&mut self, tray: Tray) {
            self.note(format!("bandeja: {}", tray.status));
        }
        fn announce(&mut self, name: &str) {
            self.note(format!("aviso: {name}"));
        }
        fn announce_update(&mut self) {
            self.note("aviso: hay una versión nueva".into());
        }
        fn announce_failure(&mut self, failed: &str, current: &str) {
            self.note(format!("aviso: la {failed} no funcionó y sigue la {current}"));
        }
        fn is_watched(&self) -> bool {
            self.watched.load(Ordering::Relaxed)
        }
        fn open_main(&mut self) {
            self.note("abre la ventana".into());
        }
        fn keep_main_on_top(&mut self, on: bool) {
            self.note(format!("encima: {on}"));
        }
        fn open_viewer(&mut self, label: &str, name: &str, shape: Shape) -> anyhow::Result<()> {
            self.note(format!("abre {label} de {name}, {}x{}", shape.0, shape.1));
            Ok(())
        }
        fn focus_viewer(&mut self) {
            self.note("visor al frente".into());
        }
        fn reshape_viewer(&mut self, shape: Shape) {
            self.note(format!("visor de {}x{}", shape.0, shape.1));
        }
        fn close_viewer(&mut self) {
            self.note("cierra el visor".into());
        }
        fn choose_files(&mut self, _: DeviceId, name: &str, over_viewer: bool) {
            self.note(format!("elegir para {name}, sobre el visor: {over_viewer}"));
        }
        fn choose_report(&mut self) {
            self.note("elegir dónde guardar el informe".into());
        }
        fn open(&mut self, what: &OsStr) -> std::io::Result<()> {
            let path = std::path::Path::new(what);
            if path.is_absolute() {
                path.metadata()?;
            }
            self.note(format!("abre {}", path.display()));
            Ok(())
        }
        fn wanted(&self) -> (u16, u8) {
            (1560, 120)
        }
        fn remember(&mut self) {}
    }

    struct Bench {
        pipe_name: String,
        app: App,
        service: Arc<Pipe>,
        asked: Receiver<UiRequest>,
        screen: Receiver<String>,
        watched: Arc<AtomicBool>,
    }

    fn serve(name: &str) -> thread::JoinHandle<Pipe> {
        let name = name.to_owned();
        let server = thread::spawn(move || Pipe::serve(&name).unwrap());
        // Que la tubería exista antes del primer intento: el siguiente tarda un segundo.
        thread::sleep(Duration::from_millis(100));
        server
    }

    fn hear(service: &Arc<Pipe>) -> Receiver<UiRequest> {
        let (tx, asked) = unbounded();
        let service = service.clone();
        thread::spawn(move || {
            while let Ok(bytes) = service.receive() {
                let _ = tx.send(mirror_proto::decode(&bytes).unwrap());
            }
        });
        asked
    }

    impl Bench {
        fn new() -> Self {
            Self::preparing(cable::run)
        }

        fn preparing(prepare: fn(&CableContext)) -> Self {
            Self::with(Outside { prepare, plugged: || false })
        }

        fn with(outside: Outside) -> Self {
            let pipe_name = test_name();
            let server = serve(&pipe_name);
            let (log, screen) = unbounded();
            let watched = Arc::<AtomicBool>::default();
            let fake = FakeScreen { log, watched: watched.clone() };
            let app = launch(&pipe_name, outside, |_, _| Ok(fake)).unwrap();
            let service = Arc::new(server.join().unwrap());
            let asked = hear(&service);
            let bench = Self { pipe_name, app, service, asked, screen, watched };
            assert!(bench.subscribed());
            bench
        }

        fn tell(&self, event: UiEvent) {
            self.service.send(&mirror_proto::encode(&event)).unwrap();
        }

        /// Lo siguiente que pide. Volver a suscribirse, que lo hace sola, no cuenta.
        fn asked(&self) -> UiRequest {
            loop {
                match self.asked.recv_timeout(PATIENCE).expect("no pidió nada") {
                    UiRequest::Subscribe => {}
                    request => return request,
                }
            }
        }

        fn subscribed(&self) -> bool {
            self.asked.recv_timeout(SEEK_EVERY * 2).is_ok_and(|request| request == UiRequest::Subscribe)
        }

        fn shown(&self) -> String {
            self.screen.recv_timeout(PATIENCE).expect("no pasó nada en pantalla")
        }

        fn page(&self) -> Receiver<AppEvent> {
            let (tx, page) = unbounded();
            self.app.push(Job::Page(Channel::new(move |body| {
                let InvokeResponseBody::Json(text) = body else { panic!("se esperaba JSON") };
                let _ = tx.send(serde_json::from_str(&text).unwrap());
                Ok(())
            })));
            page
        }

        /// El servicio se cae y vuelve otro, que no sabe nada.
        fn restart_service(&mut self) {
            self.service.hang_up();
            self.service = Arc::new(serve(&self.pipe_name).join().unwrap());
            self.asked = hear(&self.service);
            assert!(self.subscribed());
        }

        fn viewer_url(&self, label: &str) -> String {
            let (reply, url) = unbounded();
            self.app.push(Job::ViewerUrl(label.into(), reply));
            url.recv_timeout(PATIENCE).expect("el visor no recibió su dirección")
        }
    }

    type Page = WebSocket<MaybeTlsStream<TcpStream>>;

    fn connect_viewer(url: &str) -> Page {
        let mut request = url.into_client_request().unwrap();
        request.headers_mut().insert("origin", ORIGINS[0].parse().unwrap());
        tungstenite::connect(request).unwrap().0
    }

    fn read(page: &mut Page) -> ToViewer {
        let Message::Text(text) = page.read().unwrap() else { panic!("se esperaba texto") };
        serde_json::from_str(&text).unwrap()
    }

    fn say(page: &mut Page, message: &FromViewer) {
        page.send(Message::text(serde_json::to_string(message).unwrap())).unwrap();
    }

    fn device(id: DeviceId, name: &str) -> DeviceView {
        DeviceView {
            id,
            name: name.into(),
            kind: DeviceKind::Phone,
            online: true,
            last_seen_ms: 0,
            viewing_pc: false,
            viewed_from_pc: false,
            path: None,
            rtt_us: None,
            phone: None,
            outdated: None,
            version: None,
        }
    }

    fn state(devices: Vec<DeviceView>) -> UiEvent {
        UiEvent::State(UiState {
            id: DeviceId([0; 16]),
            name: "PC".into(),
            version: "0.4.0".into(),
            devices,
            settings: Settings::default(),
            cloud_online: false,
            port_open: None,
            wake: WakeStatus::default(),
            cloud_refused: None,
            port_problem: None,
            no_picture: None,
        })
    }

    fn stream(id: DeviceId, width: u16, height: u16) -> UiEvent {
        let info = StreamInfo {
            stream: StreamKind::PhoneScreen,
            codec: Codec::H264,
            width,
            height,
            fps: 60,
            source_width: 1080,
            source_height: 2460,
            monitor: 0,
        };
        UiEvent::PhoneStream { id, info }
    }

    fn frame(id: DeviceId, frame_id: u32, keyframe: bool) -> UiEvent {
        let data = vec![frame_id as u8; 100];
        let frame = VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe,
            recovery: false,
            capture_us: 0,
            encoded_us: 0,
            data,
        };
        UiEvent::PhoneFrame { id, frame }
    }

    fn open_phone(bench: &Bench) {
        bench.tell(state(vec![device(PHONE, "moto g60"), device(TABLET, "tableta")]));
        assert_eq!(bench.shown(), "bandeja: Este PC está disponible");
        bench.app.push(Job::Request(AppRequest::OpenPhone { id: PHONE }));
        let UiRequest::OpenPhone { id, view } = bench.asked() else { panic!("no pidió el celular") };
        assert_eq!(
            (id, view.stream, view.max_width, view.max_height, view.max_fps),
            (PHONE, StreamKind::PhoneScreen, 1560, 1560, 120)
        );
        assert_eq!(bench.shown(), "abre viewer-1 de moto g60, 1080x2400");
    }

    #[test]
    fn ver_el_celular_de_principio_a_fin() {
        let bench = Bench::new();
        open_phone(&bench);
        // La imagen puede llegar antes que la página: la espera.
        bench.tell(stream(PHONE, 720, 1640));
        assert_eq!(bench.shown(), "visor de 720x1640");
        bench.tell(frame(PHONE, 0, true));
        bench.tell(frame(PHONE, 1, false));

        let mut page = connect_viewer(&bench.viewer_url("viewer-1"));
        assert_eq!(
            read(&mut page),
            ToViewer::Device { name: "moto g60".into(), phone: None, link: ViewerLink::Live }
        );
        assert_eq!(read(&mut page), ToViewer::Stream { width: 720, height: 1640 });
        for id in 0..2u32 {
            assert_eq!(page.read().unwrap().into_data()[4..8], id.to_le_bytes());
            say(&mut page, &FromViewer::Shown { frame: id, decode_us: 0 });
        }

        let events = vec![InputEvent::Text("ñ".into())];
        say(&mut page, &FromViewer::Input { events: events.clone() });
        loop {
            match bench.asked() {
                UiRequest::PhoneReport { id, .. } => assert_eq!(id, PHONE),
                other => break assert_eq!(other, UiRequest::PhoneInput { id: PHONE, events }),
            }
        }

        bench.tell(stream(PHONE, 1640, 720));
        assert_eq!(bench.shown(), "visor de 1640x720", "gira con el celular");
        assert_eq!(read(&mut page), ToViewer::Stream { width: 1640, height: 720 });
        bench.tell(UiEvent::PhoneEnded { id: PHONE, reason: StreamEndReason::StoppedLocally });
        assert_eq!(read(&mut page), ToViewer::Ended { reason: StreamEndReason::StoppedLocally });

        say(&mut page, &FromViewer::Retry);
        assert!(matches!(bench.asked(), UiRequest::OpenPhone { id: PHONE, .. }));
        say(&mut page, &FromViewer::SendFiles);
        assert_eq!(bench.shown(), "elegir para moto g60, sobre el visor: true");
        say(&mut page, &FromViewer::Close);
        assert_eq!(bench.shown(), "cierra el visor");
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: PHONE });
    }

    #[test]
    fn cerrar_la_ventana_del_visor_deja_de_pedir_el_video() {
        let bench = Bench::new();
        open_phone(&bench);
        bench.app.push(Job::ViewerClosed("viewer-0".into()));
        bench.app.push(Job::ViewerClosed("viewer-1".into()));
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: PHONE }, "una sola vez, y no por el de antes");
        bench.app.push(Job::Request(AppRequest::Diagnostics));
        assert_eq!(bench.asked(), UiRequest::Diagnostics);
    }

    #[test]
    fn pedir_el_mismo_trae_el_visor_y_pedir_otro_lo_cambia() {
        let bench = Bench::new();
        open_phone(&bench);
        bench.app.push(Job::Request(AppRequest::OpenPhone { id: PHONE }));
        assert_eq!(bench.shown(), "visor al frente");
        bench.app.push(Job::Request(AppRequest::OpenPhone { id: TABLET }));
        assert_eq!(bench.shown(), "cierra el visor");
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: PHONE });
        assert!(matches!(bench.asked(), UiRequest::OpenPhone { id: TABLET, .. }));
        assert_eq!(bench.shown(), "abre viewer-2 de tableta, 1080x2400");
        // «Desconectar» en la ventana principal cierra también el visor.
        bench.app.push(Job::Request(AppRequest::ClosePhone { id: TABLET }));
        assert_eq!(bench.shown(), "cierra el visor");
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: TABLET });
    }

    /// Si no, el visor pediría reintentarlo con un celular que ya no puede contestar.
    #[test]
    fn al_olvidar_un_celular_se_cierra_su_visor() {
        let bench = Bench::new();
        open_phone(&bench);
        bench.tell(UiEvent::PhoneEnded { id: PHONE, reason: StreamEndReason::Failed });
        bench.tell(state(vec![device(TABLET, "tableta")]));
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: PHONE });
        assert_eq!(bench.shown(), "cierra el visor");
    }

    #[test]
    fn si_la_pagina_pierde_su_canal_recibe_otro() {
        let bench = Bench::new();
        open_phone(&bench);
        bench.tell(stream(PHONE, 720, 1640));
        assert_eq!(bench.shown(), "visor de 720x1640");
        let first = bench.viewer_url("viewer-1");
        drop(connect_viewer(&first));
        let second = bench.viewer_url("viewer-1");
        assert_ne!(first, second);
        let mut page = connect_viewer(&second);
        assert!(matches!(read(&mut page), ToViewer::Device { .. }));
        assert_eq!(read(&mut page), ToViewer::Stream { width: 720, height: 1640 });
        // No puede empezar a mitad del video, y con el celular quieto no llegaría nada más.
        while bench.asked() != (UiRequest::PhoneNeedsKeyframe { id: PHONE }) {}
    }

    /// Como lo cuenta el servicio cuando ya se ve.
    fn viewed() -> DeviceView {
        DeviceView { viewed_from_pc: true, path: Some(PathKind::Local), ..device(PHONE, "moto g60") }
    }

    fn view_phone(bench: &Bench) -> Page {
        open_phone(bench);
        bench.tell(stream(PHONE, 720, 1640));
        assert_eq!(bench.shown(), "visor de 720x1640");
        bench.tell(state(vec![viewed()]));
        let mut page = connect_viewer(&bench.viewer_url("viewer-1"));
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::Live, .. }));
        assert!(matches!(read(&mut page), ToViewer::Stream { .. }));
        page
    }

    #[test]
    fn mientras_se_le_vuelve_a_llamar_la_imagen_es_de_antes() {
        let bench = Bench::new();
        let mut page = view_phone(&bench);
        let mut link = |device: DeviceView| {
            bench.tell(state(vec![device]));
            let ToViewer::Device { link, .. } = read(&mut page) else { panic!("se esperaba el celular") };
            link
        };
        assert_eq!(link(DeviceView { path: None, ..viewed() }), ViewerLink::Interrupted);
        // El servicio se cansó de esperar y lo llama otra vez.
        assert_eq!(link(device(PHONE, "moto g60")), ViewerLink::Calling);

        // Contesta, pero hasta que empiece su imagen sigue siendo la de antes.
        bench.tell(state(vec![DeviceView { path: Some(PathKind::Local), ..device(PHONE, "moto g60") }]));
        bench.tell(stream(PHONE, 720, 1640));
        assert!(matches!(read(&mut page), ToViewer::Stream { .. }));
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::Live, .. }));
        // El servicio tarda en contarlo como visto; que cambie otra cosa no la hace vieja.
        let phone = PhoneState { screen_on: true, ..PhoneState::default() };
        bench.tell(UiEvent::PhoneInfo { id: PHONE, state: phone });
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::Live, phone: Some(_), .. }));
    }

    #[test]
    fn minimizado_un_rato_el_celular_descansa_y_al_volver_se_le_llama_solo() {
        let mut bench = Bench::new();
        let mut page = view_phone(&bench);
        bench.app.push(Job::ViewerMinimized(true));
        bench.app.push(Job::Request(AppRequest::Diagnostics));
        assert_eq!(bench.asked(), UiRequest::Diagnostics, "no lo suelta enseguida");
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: PHONE });
        bench.tell(state(vec![device(PHONE, "moto g60")]));
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::Calling, .. }));

        // Que vuelva el servicio no es motivo para despertarlo.
        bench.restart_service();
        bench.tell(state(vec![device(PHONE, "moto g60")]));
        while bench.shown() != "bandeja: Conectando con el servicio" {}
        assert_eq!(bench.shown(), "bandeja: Este PC está disponible");
        assert!(bench.asked.try_recv().is_err());

        bench.app.push(Job::ViewerMinimized(false));
        assert!(matches!(bench.asked(), UiRequest::OpenPhone { id: PHONE, .. }));
        assert_eq!(bench.shown(), "visor de 720x1640", "pudo girar mientras tanto");
    }

    #[test]
    fn minimizar_el_visor_no_corta_nada_mas() {
        let bench = Bench::new();
        open_phone(&bench);
        let minimize = |on| bench.app.push(Job::ViewerMinimized(on));
        let quiet = |why| assert!(bench.asked.recv_timeout(NAP * 3 / 2).is_err(), "{why}");
        minimize(true);
        minimize(false);
        quiet("volvió antes");

        minimize(true);
        bench.app.push(Job::Request(AppRequest::OpenPhone { id: TABLET }));
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: PHONE });
        assert!(matches!(bench.asked(), UiRequest::OpenPhone { id: TABLET, .. }));
        quiet("el que se minimizó era otro");

        // Lo que corta el celular no vuelve sin que lo pida la persona, aunque se cruce con el descanso.
        minimize(true);
        assert_eq!(bench.asked(), UiRequest::ClosePhone { id: TABLET });
        bench.tell(UiEvent::PhoneEnded { id: TABLET, reason: StreamEndReason::StoppedLocally });
        let mut page = connect_viewer(&bench.viewer_url("viewer-2"));
        while !matches!(read(&mut page), ToViewer::Ended { .. }) {}
        minimize(false);
        quiet("lo cortó el celular");
        minimize(true);
        quiet("ya no se veía");
    }

    /// Desde la bandeja se puede pedir siempre. Llamarlo acabaría en «no responde», y sí que está.
    #[test]
    fn de_uno_que_hay_que_actualizar_lo_explica_la_ventana() {
        let bench = Bench::new();
        let old = DeviceView { outdated: Some(Outdated::Other), ..device(PHONE, "moto g60") };
        bench.tell(state(vec![old]));
        assert_eq!(bench.shown(), "bandeja: Este PC está disponible");
        bench.app.push(Job::Request(AppRequest::OpenPhone { id: PHONE }));
        assert_eq!(bench.shown(), "abre la ventana");
        assert!(bench.asked.try_recv().is_err());
    }

    #[test]
    fn si_el_servicio_se_reinicia_se_vuelve_a_pedir_el_celular() {
        let mut bench = Bench::new();
        open_phone(&bench);
        let mut page = connect_viewer(&bench.viewer_url("viewer-1"));
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::Live, .. }));

        bench.service.hang_up();
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::NoService, .. }));
        assert_eq!(bench.shown(), "bandeja: Conectando con el servicio");
        bench.service = Arc::new(serve(&bench.pipe_name).join().unwrap());
        bench.asked = hear(&bench.service);
        assert!(bench.subscribed());
        assert!(matches!(bench.asked(), UiRequest::OpenPhone { id: PHONE, .. }));
        bench.tell(state(vec![device(PHONE, "moto g60")]));
        assert!(matches!(read(&mut page), ToViewer::Device { link: ViewerLink::Live, .. }));
    }

    #[test]
    fn lo_que_corto_el_celular_no_vuelve_solo_con_el_servicio() {
        let mut bench = Bench::new();
        open_phone(&bench);
        bench.tell(UiEvent::PhoneEnded { id: PHONE, reason: StreamEndReason::StoppedLocally });
        let mut page = connect_viewer(&bench.viewer_url("viewer-1"));
        while !matches!(read(&mut page), ToViewer::Ended { .. }) {}
        bench.restart_service();
        say(&mut page, &FromViewer::SendFiles);
        while bench.shown() != "elegir para moto g60, sobre el visor: true" {}
        assert!(bench.asked.try_recv().is_err(), "llamó al celular sin que nadie lo pidiera");
        say(&mut page, &FromViewer::Retry);
        assert!(matches!(bench.asked(), UiRequest::OpenPhone { id: PHONE, .. }));
    }

    #[test]
    fn el_visor_solo_cuenta_los_archivos_de_su_celular() {
        let bench = Bench::new();
        open_phone(&bench);
        let mut page = connect_viewer(&bench.viewer_url("viewer-1"));
        assert!(matches!(read(&mut page), ToViewer::Device { .. }));
        for (transfer, id) in [(1, TABLET), (2, PHONE)] {
            let name = "a.jpg".into();
            bench.tell(UiEvent::FileProgress { transfer, id, name, sent: 1, size: 9, failed: false });
        }
        assert!(matches!(read(&mut page), ToViewer::File(f) if f.transfer == 2));
    }

    #[test]
    fn la_cuenta_atras_se_ve_aunque_la_ventana_este_cerrada() {
        let bench = Bench::new();
        let page = bench.page();
        assert_eq!(
            page.recv_timeout(PATIENCE).unwrap(),
            AppEvent::Snapshot { service: ServiceStatus::Connecting, state: None, standard: false }
        );
        for seconds in [10, 9] {
            bench.tell(UiEvent::PowerCountdown { action: PowerAction::Shutdown, seconds, firmware: false });
            let countdown = Some(Countdown { action: PowerAction::Shutdown, seconds, firmware: false });
            assert_eq!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Power { countdown });
        }
        assert_eq!(bench.shown(), "encima: true");
        assert_eq!(bench.shown(), "abre la ventana");
        // Quien abre la ventana a mitad de la cuenta también la ve.
        let late = bench.page();
        assert!(matches!(late.recv_timeout(PATIENCE).unwrap(), AppEvent::Snapshot { .. }));
        assert!(matches!(late.recv_timeout(PATIENCE).unwrap(), AppEvent::Power { countdown: Some(_) }));
        bench.app.push(Job::Request(AppRequest::CancelPower));
        assert_eq!(bench.asked(), UiRequest::CancelPower);
        bench.tell(UiEvent::PowerCountdown { action: PowerAction::Shutdown, seconds: 0, firmware: false });
        assert_eq!(late.recv_timeout(PATIENCE).unwrap(), AppEvent::Power { countdown: None });
        assert_eq!(bench.shown(), "encima: false", "abrirla una vez basta");
    }

    #[test]
    fn en_una_cuenta_corriente_la_ventana_lo_sabe_al_abrirse() {
        let bench = Bench::new();
        let page = greeted(&bench);
        for (admin, expected) in [(false, true), (true, false)] {
            bench.tell(UiEvent::Account { admin });
            bench.tell(state(vec![]));
            assert!(matches!(heard(&page), AppEvent::Snapshot { standard, .. } if standard == expected));
        }
    }

    #[test]
    fn el_reinicio_para_abrir_el_bios_se_pide_y_se_distingue() {
        let bench = Bench::new();
        let page = bench.page();
        page.recv_timeout(PATIENCE).unwrap();
        bench.app.push(Job::Request(AppRequest::RestartToFirmware));
        assert_eq!(bench.asked(), UiRequest::RestartToFirmware);
        bench.tell(UiEvent::PowerCountdown { action: PowerAction::Restart, seconds: 10, firmware: true });
        let countdown = Some(Countdown { action: PowerAction::Restart, seconds: 10, firmware: true });
        assert_eq!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Power { countdown });
    }

    #[test]
    fn avisa_quien_usa_el_pc_y_permite_cortarlo() {
        let bench = Bench::new();
        let using = DeviceView { viewing_pc: true, path: Some(PathKind::Local), ..device(PHONE, "moto g60") };
        bench.tell(state(vec![using]));
        assert_eq!(bench.shown(), "aviso: moto g60");
        assert_eq!(bench.shown(), "bandeja: moto g60 está usando este PC");
        bench.app.push(Job::Request(AppRequest::EndSession { id: PHONE }));
        assert_eq!(bench.asked(), UiRequest::EndSession { id: PHONE });
    }

    #[test]
    fn los_archivos_salen_uno_a_uno_y_las_carpetas_no() {
        let bench = Bench::new();
        let page = bench.page();
        page.recv_timeout(PATIENCE).unwrap();
        let file = std::env::current_exe().unwrap();
        let folder = file.parent().unwrap().to_owned();
        bench.app.push(Job::SendFiles(PHONE, vec![folder, file.clone()]));
        assert_eq!(bench.asked(), UiRequest::SendFile { id: PHONE, path: file.to_str().unwrap().into() });
        assert!(
            matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Error { text } if text.contains("carpetas"))
        );

        let progress = |sent, failed| UiEvent::FileProgress {
            transfer: 3,
            id: PHONE,
            name: "a.jpg".into(),
            sent,
            size: 10,
            failed,
        };
        bench.tell(progress(4, false));
        assert!(matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::File(f) if f.sent == 4));
        let late = bench.page();
        late.recv_timeout(PATIENCE).unwrap();
        assert!(
            matches!(late.recv_timeout(PATIENCE).unwrap(), AppEvent::File(f) if f.transfer == 3),
            "en curso"
        );
        bench.tell(progress(10, false));
        assert!(matches!(late.recv_timeout(PATIENCE).unwrap(), AppEvent::File(f) if f.sent == 10));
        let later = bench.page();
        later.recv_timeout(PATIENCE).unwrap();
        assert!(later.recv_timeout(Duration::from_millis(100)).is_err(), "lo terminado no se repite");
    }

    /// Lo siguiente que le llega a la página.
    fn heard(page: &Receiver<AppEvent>) -> AppEvent {
        page.recv_timeout(PATIENCE).expect("a la página no le llegó nada")
    }

    fn greeted(bench: &Bench) -> Receiver<AppEvent> {
        let page = bench.page();
        assert!(matches!(heard(&page), AppEvent::Snapshot { .. }));
        page
    }

    fn invite(text: &str, ended: Option<PairingProblem>) -> UiEvent {
        UiEvent::Invite { text: text.into(), ttl_secs: 120, ended }
    }

    /// Espera a que se atienda todo lo pedido hasta ahora.
    fn settle(bench: &Bench) {
        bench.app.push(Job::Request(AppRequest::Diagnostics));
        assert_eq!(bench.asked(), UiRequest::Diagnostics);
    }

    #[test]
    fn preparar_por_cable_informa_y_se_puede_dejar() {
        let bench = Bench::new();
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        let AppEvent::Cable(status) = heard(&page) else { panic!("no informó") };
        assert_eq!(status.steps.len(), 4);
    }

    #[test]
    fn la_pagina_se_entera_de_todo_lo_que_pasa_al_unirse() {
        let bench = Bench::new();
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::BeginPairing));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: false });
        assert_eq!(heard(&page), AppEvent::Plugged { phone: false });
        let name = || "moto g60".to_owned();
        for (told, seen) in [
            (
                invite("SLIPCAST1:A", None),
                AppEvent::Invite { text: "SLIPCAST1:A".into(), ttl_secs: 120, ended: None },
            ),
            (UiEvent::PairingAsk { name: name(), left: 3 }, AppEvent::PairingAsk { name: name(), left: 3 }),
            (UiEvent::PairingConfirm { name: name() }, AppEvent::PairingConfirm { name: name() }),
            (
                invite("SLIPCAST1:B", Some(PairingProblem::Declined)),
                AppEvent::Invite {
                    text: "SLIPCAST1:B".into(),
                    ttl_secs: 120,
                    ended: Some(PairingProblem::Declined),
                },
            ),
        ] {
            bench.tell(told);
            assert_eq!(heard(&page), seen);
        }
        let digits = || "048291".to_owned();
        bench.app.push(Job::Request(AppRequest::PairingNumber { digits: digits() }));
        assert_eq!(bench.asked(), UiRequest::PairingNumber { digits: digits() });
        let reason = Some(PairingProblem::TooManyAttempts);
        bench.tell(UiEvent::PairingEnded { paired: None, reason });
        assert_eq!(heard(&page), AppEvent::PairingEnded { paired: None, reason });
        // Al salir ya no hay nada que cerrar.
        bench.app.push(Job::Request(AppRequest::CancelPairing));
        settle(&bench);
        // Un código que no pidió nadie no se enseña, y no debe seguir valiendo.
        bench.tell(invite("SLIPCAST1:C", None));
        assert_eq!(bench.asked(), UiRequest::CancelPairing);
        assert!(page.try_recv().is_err());
    }

    /// Un trabajo del cable que pide unirse y va contando lo que oye, hasta que lo dejan.
    static OVERHEARD: Mutex<Vec<Joining>> = Mutex::new(Vec::new());
    fn joins(context: &CableContext) {
        let news = (context.join)();
        while !context.cancelled() {
            match news.recv_timeout(Duration::from_millis(20)) {
                Ok(what) => OVERHEARD.lock().push(what),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn overheard() -> Vec<Joining> {
        thread::sleep(Duration::from_millis(100));
        std::mem::take(&mut *OVERHEARD.lock())
    }

    /// La invitación del cable vale aunque se esté en otra red: solo la ve quien se la da al celular.
    #[test]
    fn por_cable_la_invitacion_no_pasa_por_la_pagina() {
        let bench = Bench::preparing(joins);
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.tell(invite("SLIPCAST1:CABLE", None));
        assert_eq!(overheard(), [Joining::Invited("SLIPCAST1:CABLE".into())]);
        assert!(page.try_recv().is_err());

        bench.tell(UiEvent::PairingConfirm { name: "moto g60".into() });
        assert_eq!(heard(&page), AppEvent::PairingConfirm { name: "moto g60".into() });
        let reason = Some(PairingProblem::Declined);
        bench.tell(UiEvent::PairingEnded { paired: None, reason });
        assert_eq!(heard(&page), AppEvent::PairingEnded { paired: None, reason });
        assert_eq!(overheard(), [Joining::Asking, Joining::Refused(PairingProblem::Declined)]);

        // Y si sale bien.
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.tell(UiEvent::PairingEnded { paired: Some("moto g60".into()), reason: None });
        assert_eq!(overheard(), [Joining::Joined]);
        settle(&bench);

        // La pantalla del código que se está cerrando no se lleva por delante la puerta del cable.
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.app.push(Job::Request(AppRequest::CancelPairing));
        settle(&bench);
        // Dejarlo sí.
        bench.app.push(Job::Request(AppRequest::CancelCable));
        assert_eq!(bench.asked(), UiRequest::CancelPairing);
    }

    /// Quien vuelve del cable al código ve un código que sirve, aunque el trabajo anterior aún no lo sepa.
    #[test]
    fn un_trabajo_abandonado_no_le_quita_la_puerta_a_nadie() {
        fn late(context: &CableContext) {
            context.report(CableStatus::default());
            while !context.cancelled() {
                thread::sleep(Duration::from_millis(5));
            }
            thread::sleep(Duration::from_millis(100));
            assert!((context.join)().recv().is_err(), "nadie le va a contestar");
            (context.halfway)();
        }
        let bench = Bench::preparing(late);
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert!(matches!(heard(&page), AppEvent::Cable(_)));
        bench.app.push(Job::Request(AppRequest::CancelCable));
        bench.app.push(Job::Request(AppRequest::BeginPairing));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: false });
        while !matches!(heard(&page), AppEvent::Error { .. }) {}
        settle(&bench);
        bench.tell(invite("SLIPCAST1:A", None));
        assert!(matches!(heard(&page), AppEvent::Invite { .. }));
    }

    /// El celular no llegó a usarla: que no siga valiendo dos minutos.
    #[test]
    fn al_terminar_el_cable_no_queda_una_invitacion_suelta() {
        fn fails(context: &CableContext) {
            let news = (context.join)();
            assert!(matches!(news.recv(), Ok(Joining::Invited(_))));
            context.report(CableStatus { finished: true, ..Default::default() });
            // El trabajo ya terminó, pero la persona sigue leyendo qué falló.
        }
        let bench = Bench::preparing(fails);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.tell(invite("SLIPCAST1:CABLE", None));
        assert_eq!(bench.asked(), UiRequest::CancelPairing);
        // Una sola vez.
        bench.app.push(Job::MainClosed);
        settle(&bench);
    }

    /// Al empezar se llama a la puerta para saber si en esta cuenta se puede unir uno.
    #[test]
    fn la_puerta_del_cable_no_se_queda_abierta_mientras_se_prepara() {
        fn knocks(context: &CableContext) {
            let step = |step| CableStatus { steps: vec![(step, StepState::Active)], ..Default::default() };
            assert!(matches!((context.join)().recv(), Ok(Joining::Invited(_))));
            context.report(step(CableStep::Install));
            context.report(step(CableStep::Pair));
            let news = (context.join)();
            assert!(matches!(news.recv(), Ok(Joining::Invited(_))));
            // Lo que se cuente mientras tanto no la cierra.
            context.report(step(CableStep::Pair));
            assert_eq!(news.recv(), Ok(Joining::Joined));
        }
        let bench = Bench::preparing(knocks);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.tell(invite("SLIPCAST1:A", None));
        assert_eq!(bench.asked(), UiRequest::CancelPairing);
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.tell(invite("SLIPCAST1:B", None));
        settle(&bench);
        bench.tell(UiEvent::PairingEnded { paired: Some("moto g60".into()), reason: None });
        settle(&bench);
    }

    #[test]
    fn si_el_servicio_cae_el_trabajo_del_cable_lo_sabe() {
        fn waits(context: &CableContext) {
            let news = (context.join)();
            let lost = news.recv().is_err();
            context.report(CableStatus { accepted: lost, ..Default::default() });
        }
        let mut bench = Bench::preparing(waits);
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: true });
        bench.restart_service();
        while !matches!(heard(&page), AppEvent::Cable(status) if status.accepted) {}
        // El que volvió no tiene ninguna puerta abierta: no hay nada que cerrarle.
        bench.app.push(Job::Request(AppRequest::CancelCable));
        settle(&bench);
    }

    /// Así la abre el instalador, y así queda aunque la app ya estuviera en la bandeja.
    #[test]
    fn se_puede_abrir_directamente_en_la_pantalla_de_unir() {
        let bench = Bench::new();
        bench.app.push(Job::OpenPairing);
        assert_eq!(bench.shown(), "abre la ventana");
        // La página aún no ha cargado: se lo encuentra al llegar, y una sola vez.
        let page = greeted(&bench);
        assert_eq!(heard(&page), AppEvent::ShowPairing);
        let page = greeted(&bench);
        assert!(page.recv_timeout(Duration::from_millis(100)).is_err());
        // Con la ventana ya abierta en otra pantalla.
        bench.app.push(Job::OpenPairing);
        assert_eq!(heard(&page), AppEvent::ShowPairing);
        assert_eq!(bench.shown(), "abre la ventana", "y viene al frente");
    }

    #[test]
    fn un_celular_enchufado_se_ofrece_solo_en_la_pantalla_de_unir() {
        static PLUGGED: AtomicBool = AtomicBool::new(true);
        static LOOKS: AtomicU32 = AtomicU32::new(0);
        let plugged = || {
            LOOKS.fetch_add(1, Ordering::Relaxed);
            PLUGGED.load(Ordering::Relaxed)
        };
        let bench = Bench::with(Outside { prepare: |_| {}, plugged });
        let page = greeted(&bench);
        settle(&bench);
        assert_eq!(LOOKS.load(Ordering::Relaxed), 0, "nadie lo necesita todavía");
        bench.app.push(Job::Request(AppRequest::BeginPairing));
        // El que ya estaba también cuenta.
        assert_eq!(heard(&page), AppEvent::Plugged { phone: true });
        for phone in [false, true] {
            PLUGGED.store(phone, Ordering::Relaxed);
            assert_eq!(heard(&page), AppEvent::Plugged { phone });
        }
        assert!(page.recv_timeout(LOOK_EVERY * 3).is_err(), "solo si cambia");
        // A los diez minutos el servicio deja de atender, pero la persona sigue en esa pantalla.
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: false });
        bench.tell(UiEvent::PairingEnded { paired: None, reason: Some(PairingProblem::Expired) });
        assert!(matches!(heard(&page), AppEvent::PairingEnded { .. }));
        PLUGGED.store(false, Ordering::Relaxed);
        assert_eq!(heard(&page), AppEvent::Plugged { phone: false });
        // Ni al salir de ella ni al cerrar la ventana, que deja la app en la bandeja, queda nada que mirar.
        for leave in [Job::Request(AppRequest::CancelPairing), Job::MainClosed] {
            bench.app.push(Job::Request(AppRequest::BeginPairing));
            assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: false });
            bench.app.push(leave);
            assert_eq!(bench.asked(), UiRequest::CancelPairing);
            let looks = LOOKS.load(Ordering::Relaxed);
            thread::sleep(LOOK_EVERY * 3);
            assert!(LOOKS.load(Ordering::Relaxed) <= looks + 1, "sigue mirando sin que haga falta");
        }
    }

    /// Dos a la vez se quitarían el celular el uno al otro.
    #[test]
    fn repetir_el_cable_espera_a_que_termine_el_anterior() {
        static LOG: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        fn slow(context: &CableContext) {
            LOG.lock().push("empieza");
            context.report(CableStatus::default());
            while !context.cancelled() {
                thread::sleep(Duration::from_millis(5));
            }
            thread::sleep(Duration::from_millis(150));
            LOG.lock().push("termina");
            (context.halfway)();
        }
        let bench = Bench::preparing(slow);
        let page = bench.page();
        page.recv_timeout(PATIENCE).unwrap();
        for _ in 0..2 {
            bench.app.push(Job::Request(AppRequest::PrepareByCable));
            assert!(matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Cable(_)));
        }
        assert_eq!(*LOG.lock(), ["empieza", "termina", "empieza"]);
        // El primero también se cortó a medias, pero ya se estaba repitiendo.
        assert!(page.try_recv().is_err());

        let start = Instant::now();
        bench.app.leave_cable();
        assert_eq!(LOG.lock().len(), 4, "al salir se espera a que suelte el celular");
        assert!(start.elapsed() < CABLE_GOODBYE);
        bench.app.leave_cable();
    }

    #[test]
    fn un_celular_a_medio_preparar_se_dice_aunque_la_ventana_este_cerrada() {
        fn halfway(context: &CableContext) {
            while !context.cancelled() {
                thread::sleep(Duration::from_millis(5));
            }
            (context.halfway)();
        }
        let bench = Bench::preparing(halfway);
        let told = |page: &Receiver<AppEvent>| {
            assert!(matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Snapshot { .. }));
            page.recv_timeout(Duration::from_millis(300)).ok()
        };
        let page = bench.page();
        assert_eq!(told(&page), None);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        bench.app.push(Job::Request(AppRequest::CancelCable));
        assert!(
            matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Error { text } if text.contains("medio"))
        );

        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        bench.app.push(Job::MainClosed);
        thread::sleep(Duration::from_millis(200));
        assert!(matches!(told(&bench.page()), Some(AppEvent::Error { text }) if text.contains("medio")));
        assert_eq!(told(&bench.page()), None, "una vez basta");
    }

    /// Lo escrito llega tal cual a quien lo comprueba, y lo que se cuenta después habla de un televisor.
    #[test]
    fn un_televisor_se_prepara_con_lo_que_se_copio_de_su_pantalla() {
        static TARGET: Mutex<Option<Target>> = Mutex::new(None);
        fn halfway(context: &CableContext) {
            *TARGET.lock() = Some(context.target.clone());
            context.report(CableStatus { accepted: true, ..Default::default() });
            while !context.cancelled() {
                thread::sleep(Duration::from_millis(5));
            }
            (context.halfway)();
        }
        let bench = Bench::preparing(halfway);
        let page = bench.page();
        page.recv_timeout(PATIENCE).unwrap();
        let (address, code) = ("192.168.1.86:37205".to_owned(), Some("482 924".to_owned()));
        let target = Target::Television { address: address.clone(), code: code.clone() };
        bench.app.push(Job::Request(AppRequest::PrepareTelevision { address, code }));
        assert!(matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Cable(status) if status.accepted));
        assert_eq!(*TARGET.lock(), Some(target));
        bench.app.push(Job::Request(AppRequest::CancelCable));
        assert!(
            matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Error { text } if text.contains("televisor quedó a medio"))
        );
    }

    #[test]
    fn cerrar_la_ventana_anula_el_codigo() {
        let bench = Bench::new();
        bench.app.push(Job::Request(AppRequest::BeginPairing));
        assert_eq!(bench.asked(), UiRequest::BeginPairing { cable: false });
        bench.app.push(Job::MainClosed);
        assert_eq!(bench.asked(), UiRequest::CancelPairing);
    }

    /// Contestar despierta a un celular que duerme: toda la noche, uno por minuto, gastaría su batería.
    #[test]
    fn solo_con_la_ventana_abierta_se_busca_a_los_celulares() {
        let bench = Bench::new();
        assert!(!bench.subscribed(), "la bandeja sola no los busca");
        let _page = bench.page();
        assert!((0..3).all(|_| bench.subscribed()), "al abrir la ventana y de vez en cuando");
        bench.app.push(Job::MainClosed);
        // La última pudo salir a la vez que se cerraba.
        bench.subscribed();
        assert!(!bench.subscribed());
    }

    #[test]
    fn sin_servicio_lo_dice_en_vez_de_callar() {
        let (log, _screen) = unbounded();
        let fake = FakeScreen { log, watched: Arc::default() };
        let app = launch(&test_name(), Outside::REAL, |_, _| Ok(fake)).unwrap();
        let (tx, page) = unbounded();
        app.push(Job::Page(Channel::new(move |body| {
            let InvokeResponseBody::Json(text) = body else { panic!() };
            let _ = tx.send(serde_json::from_str::<AppEvent>(&text).unwrap());
            Ok(())
        })));
        assert!(matches!(
            page.recv_timeout(PATIENCE).unwrap(),
            AppEvent::Snapshot { service: ServiceStatus::Connecting, .. }
        ));
        app.push(Job::Request(AppRequest::BeginPairing));
        assert!(matches!(page.recv_timeout(PATIENCE).unwrap(), AppEvent::Error { .. }));
        // Lo que la página dio por hecho vuelve a como está.
        assert!(matches!(
            page.recv_timeout(PATIENCE).unwrap(),
            AppEvent::Snapshot { service: ServiceStatus::Connecting, .. }
        ));
        assert!(matches!(
            page.recv_timeout(PATIENCE).unwrap(),
            AppEvent::Snapshot { service: ServiceStatus::Missing, .. }
        ));
    }

    #[test]
    fn un_servicio_que_no_dice_nada_no_deja_la_ventana_esperando_para_siempre() {
        let bench = Bench::new();
        assert_eq!(bench.shown(), "bandeja: Slipcast no está funcionando en este PC");
        bench.tell(state(vec![]));
        assert_eq!(bench.shown(), "bandeja: Aún no hay dispositivos unidos");
        assert!(bench.screen.recv_timeout(SILENCE * 2).is_err(), "callar después es normal");
    }

    // --- La versión nueva ---

    fn update(step: UpdateStep) -> UpdateState {
        UpdateState { step, version: Some("0.5.0".into()), ..UpdateState::default() }
    }

    /// Con un servicio que contesta, y la página abierta.
    fn at_work(bench: &Bench) -> Receiver<AppEvent> {
        bench.tell(state(vec![]));
        assert_eq!(bench.shown(), "bandeja: Aún no hay dispositivos unidos");
        greeted(bench)
    }

    /// Se lo cuenta y espera a que lo haya atendido.
    fn tell_update(bench: &Bench, page: &Receiver<AppEvent>, update: UpdateState) {
        bench.tell(UiEvent::Update(update.clone()));
        assert_eq!(heard(page), AppEvent::Update(update));
    }

    #[test]
    fn avisa_una_vez_de_que_hay_una_version_nueva() {
        let bench = Bench::new();
        let page = greeted(&bench);
        let quiet = |why: &str| {
            settle(&bench);
            assert!(bench.screen.try_recv().is_err(), "{why}");
        };
        let new = || update(UpdateStep::Available);
        let known = |notify_updates| {
            let UiEvent::State(mut known) = state(vec![]) else { unreachable!() };
            known.settings.notify_updates = notify_updates;
            bench.tell(UiEvent::State(known));
            assert!(matches!(heard(&page), AppEvent::Snapshot { .. }));
        };
        tell_update(&bench, &page, new());
        quiet("todavía no se sabe si quiere que se le avise");
        known(true);
        assert_eq!(bench.shown(), "bandeja: Aún no hay dispositivos unidos");
        assert_eq!(bench.shown(), "aviso: hay una versión nueva");
        assert_eq!(bench.asked(), UiRequest::Update(UpdateOrder::Told));
        known(true);
        quiet("el servicio aún no lo ha contado, pero ya se avisó");
        tell_update(&bench, &page, UpdateState { told: true, ..new() });
        quiet("ya se avisó, quizá antes de reiniciar el PC");
        tell_update(&bench, &page, UpdateState { later: true, ..new() });
        quiet("dijo que ahora no");
        tell_update(&bench, &page, update(UpdateStep::UpToDate));
        quiet("no hay nada que avisar");
        known(false);
        tell_update(&bench, &page, new());
        quiet("pidió que no se le avise");

        // Con la ventana delante ya lo está viendo. Tampoco hay que avisar después.
        bench.watched.store(true, Ordering::Relaxed);
        known(true);
        assert_eq!(bench.asked(), UiRequest::Update(UpdateOrder::Told));
        quiet("la ventana está delante");
    }

    /// Tras volver atrás, la app se queda en la bandeja: sin aviso, nadie sabría por qué sigue la de antes.
    #[test]
    fn avisa_una_vez_de_que_la_version_nueva_no_funciono() {
        let failed = || update(UpdateStep::RolledBack);
        let quiet = |bench: &Bench| {
            settle(bench);
            assert!(bench.screen.try_recv().is_err());
        };
        let bench = Bench::new();
        let page = greeted(&bench);
        tell_update(&bench, &page, failed());
        quiet(&bench);
        // Hasta saber cuál es la que sigue puesta.
        bench.tell(state(vec![]));
        assert_eq!(bench.shown(), "bandeja: Aún no hay dispositivos unidos");
        assert_eq!(bench.shown(), "aviso: la 0.5.0 no funcionó y sigue la 0.4.0");
        assert!(matches!(heard(&page), AppEvent::Snapshot { .. }));
        // `settle` comprueba también que al servicio no se le pidió nada: falta que la persona lo lea.
        tell_update(&bench, &page, failed());
        quiet(&bench);

        let bench = Bench::new();
        let page = at_work(&bench);
        tell_update(&bench, &page, UpdateState { told: true, ..failed() });
        quiet(&bench);
        // Con la ventana delante ya lo está leyendo.
        bench.watched.store(true, Ordering::Relaxed);
        tell_update(&bench, &page, failed());
        quiet(&bench);
        bench.watched.store(false, Ordering::Relaxed);
        tell_update(&bench, &page, failed());
        quiet(&bench);
    }

    #[test]
    fn quien_abre_la_ventana_se_entera_de_como_va_la_version_nueva() {
        let bench = Bench::new();
        let page = at_work(&bench);
        let downloading = update(UpdateStep::Downloading { done: 1, total: 9 });
        tell_update(&bench, &page, downloading.clone());
        let page = greeted(&bench);
        assert_eq!(heard(&page), AppEvent::Update(downloading.clone()));
        for order in [UpdateOrder::Check, UpdateOrder::Install, UpdateOrder::Cancel, UpdateOrder::Later] {
            bench.app.push(Job::Request(AppRequest::Update { order }));
            assert_eq!(bench.asked(), UiRequest::Update(order));
        }
        // Si el servicio no está, lo que la página dio por hecho vuelve a como estaba.
        bench.service.hang_up();
        assert_eq!(bench.shown(), "bandeja: Conectando con el servicio");
        bench.app.push(Job::Request(AppRequest::Update { order: UpdateOrder::Later }));
        while !matches!(heard(&page), AppEvent::Error { .. }) {}
        assert!(matches!(heard(&page), AppEvent::Snapshot { .. }));
        assert_eq!(heard(&page), AppEvent::Update(downloading));
    }

    /// Cambiar de versión cierra la app: dejaría a medias el celular.
    #[test]
    fn mientras_se_prepara_un_celular_no_se_cambia_de_version() {
        static DONE: AtomicBool = AtomicBool::new(false);
        fn until_done(context: &CableContext) {
            while !context.cancelled() && !DONE.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
            }
        }
        let bench = Bench::preparing(until_done);
        let page = at_work(&bench);
        let waiting = || update(UpdateStep::Waiting { by: None });
        let cancelled = || assert_eq!(bench.asked(), UiRequest::Update(UpdateOrder::Cancel));
        tell_update(&bench, &page, waiting());
        settle(&bench);

        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        cancelled();
        // La pudo pedir alguien desde otra sesión de Windows.
        tell_update(&bench, &page, update(UpdateStep::Downloading { done: 1, total: 9 }));
        cancelled();
        tell_update(&bench, &page, update(UpdateStep::Available));
        settle(&bench);
        assert!(bench.screen.try_recv().is_err(), "tampoco se avisa de que la hay");

        // Dejarlo, o que termine, permite otra vez cambiar de versión.
        bench.app.push(Job::Request(AppRequest::CancelCable));
        tell_update(&bench, &page, waiting());
        settle(&bench);
        bench.app.push(Job::Request(AppRequest::PrepareByCable));
        cancelled();
        DONE.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(100));
        tell_update(&bench, &page, waiting());
        settle(&bench);
    }

    // --- El informe y lo que se abre fuera ---

    #[test]
    fn el_informe_lo_hace_el_servicio_y_se_guarda_donde_diga_la_persona() {
        let folder = std::env::temp_dir().join(format!("mirror-informe-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Informe.txt");
        let bench = Bench::new();
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::SaveReport));
        assert_eq!(bench.shown(), "elegir dónde guardar el informe");
        // Si cierra el diálogo no pasa nada más.
        settle(&bench);

        let report = || UiEvent::Report { text: "Informe de Slipcast\n".into() };
        let make = |path: &std::path::Path| {
            bench.app.push(Job::SaveReport(path.to_owned()));
            assert!(matches!(bench.asked(), UiRequest::Report { window } if window.len() <= 64 * 1024));
        };
        make(&path);
        bench.tell(report());
        assert_eq!(heard(&page), AppEvent::ReportSaved { ok: true });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Informe de Slipcast\n");
        make(&folder.join("no-existe").join("Informe.txt"));
        bench.tell(report());
        assert_eq!(heard(&page), AppEvent::ReportSaved { ok: false });

        // Un servicio colgado no impide contar que está colgado.
        make(&path);
        assert_eq!(heard(&page), AppEvent::ReportSaved { ok: true });
        let own = std::fs::read_to_string(&path).unwrap();
        assert!(own.starts_with("Informe de Slipcast") && own.contains("Servicio: "), "{own}");
        bench.tell(report());
        thread::sleep(Duration::from_millis(100));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), own, "el que llega tarde no lo pisa");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn sin_servicio_el_informe_sale_igual() {
        let path = std::env::temp_dir().join(format!("mirror-informe-solo-{}.txt", std::process::id()));
        let bench = Bench::new();
        let page = at_work(&bench);
        bench.service.hang_up();
        assert_eq!(bench.shown(), "bandeja: Conectando con el servicio");
        let start = Instant::now();
        bench.app.push(Job::SaveReport(path.clone()));
        while !matches!(heard(&page), AppEvent::ReportSaved { ok: true }) {}
        assert!(start.elapsed() < REPORT_PATIENCE, "sabe que no está: no lo espera");
        assert!(std::fs::read_to_string(&path).unwrap().contains("Servicio: "));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn lo_que_no_es_de_la_app_lo_abre_windows() {
        let bench = Bench::new();
        let page = greeted(&bench);
        bench.app.push(Job::Request(AppRequest::OpenOptionalFeatures));
        assert_eq!(bench.shown(), "abre ms-settings:optionalfeatures");
        // Junto a la prueba no hay ningún archivo de licencias.
        bench.app.push(Job::Request(AppRequest::OpenLicenses));
        assert!(matches!(heard(&page), AppEvent::Error { text } if text.contains("licencias")));
    }

    // --- Permisos de las páginas ---

    fn call(window: &WebviewWindow<MockRuntime>, cmd: &str, body: Value) -> Result<Value, Value> {
        let request = InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "http://tauri.localhost".parse().unwrap(),
            body: InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        };
        get_ipc_response(window, request).map(|body| body.deserialize().unwrap())
    }

    /// Con los permisos y las páginas de verdad, sin abrir ninguna ventana.
    #[test]
    fn cada_pagina_solo_puede_pedir_lo_suyo() {
        let (app, queue) = App::new();
        let tauri = with_commands(mock_builder()).manage(app).build(tauri::generate_context!()).unwrap();
        let open =
            |label: &str| WebviewWindowBuilder::new(&tauri, label, WebviewUrl::default()).build().unwrap();
        let (main, viewer) = (open(MAIN), open("viewer-7"));

        let order = json!({ "request": { "t": "cancel_power" } });
        assert_eq!(call(&main, "request", order.clone()), Ok(Value::Null));
        assert!(matches!(queue.try_recv(), Ok(Job::Request(AppRequest::CancelPower))));
        assert_eq!(call(&main, "connect", json!({ "events": "__CHANNEL__:5" })), Ok(Value::Null));
        assert!(matches!(queue.try_recv(), Ok(Job::Page(_))));

        let answer = thread::spawn(move || {
            let Ok(Job::ViewerUrl(label, reply)) = queue.recv_timeout(PATIENCE) else { panic!() };
            assert_eq!(label, "viewer-7");
            reply.send("ws://127.0.0.1:1/clave".into()).unwrap();
            queue
        });
        assert_eq!(call(&viewer, "viewer_channel", json!({})), Ok("ws://127.0.0.1:1/clave".into()));
        let queue = answer.join().unwrap();

        for (window, cmd, body) in [
            (&main, "viewer_channel", json!({})),
            (&viewer, "request", order),
            (&viewer, "connect", json!({ "events": "__CHANNEL__:5" })),
            (
                &main,
                "plugin:event|listen",
                json!({ "event": "x", "target": { "kind": "Any" }, "handler": 0 }),
            ),
            (&main, "plugin:window|close", json!({})),
            (&viewer, "plugin:window|set_size", json!({})),
            (&main, "plugin:notification|notify", json!({})),
            (&viewer, "plugin:window-state|filename", json!({})),
        ] {
            assert!(call(window, cmd, body).is_err(), "{} pudo llamar a {cmd}", window.label());
        }
        assert!(queue.try_recv().is_err(), "nada de eso llegó a la app");
    }

    #[test]
    fn las_paginas_no_pueden_irse_a_otro_sitio() {
        for (url, own) in [
            ("http://tauri.localhost/index.html", true),
            ("http://tauri.localhost/viewer.html?x#y", true),
            ("https://pagina.ajena/?robado=1", false),
            ("http://tauri.localhost.pagina.ajena/", false),
            ("http://tauri.localhost:81/", false),
            ("file:///C:/secreto.txt", false),
            ("data:text/html,hola", false),
        ] {
            assert_eq!(is_own_page(&url.parse().unwrap()), own, "{url}");
        }
    }

    #[test]
    fn una_orden_que_no_esta_en_la_lista_se_rechaza() {
        for order in [
            json!({ "t": "send_file", "id": PHONE, "path": "C:/secreto.txt" }),
            json!({ "t": "forget", "id": "no es un identificador" }),
            json!({ "t": "subscribe" }),
            json!({}),
        ] {
            assert!(serde_json::from_value::<AppRequest>(order.clone()).is_err(), "{order}");
        }
    }
}
