//! Lo que entra y lo que sale del estado central. Todo lo que decide es una función de
//! lo que entra, así que se prueba sin red, sin agente y sin interfaz.

use super::arrivals::Place;
use super::consent::{Answer, Newcomer};
use super::files::{News, Piece};
use super::store::Saved;
use super::untold::Arrived;
use super::updates;
use crate::agent::video::trial::Note;
use mirror_core::files::Effect;
use mirror_core::{Command, Event};
use mirror_proto::ipc::{FromAgent, ToAgent, UiEvent, UiRequest, Via, WakeStatus};
use mirror_proto::session::{BulkMsg, Codec};
use mirror_proto::signal::{FarewellReason, PowerAction};
use mirror_proto::{DeviceId, Language};

/// Una conexión de la interfaz. No se repite mientras el servicio vive.
pub type UiId = u32;

pub enum Input {
    Core(Event),
    Agent(FromAgent),
    /// Ya no hay agente.
    AgentGone {
        /// Se cerró solo, o no llegó a arrancar. Ni lo pidió el servicio ni cambió la sesión de Windows.
        by_itself: bool,
    },
    Ui(UiId, UiRequest),
    /// Esa ventana quiso empezar a unir un celular en la sesión de una cuenta corriente.
    NotAdmin(UiId),
    UiGone(UiId),
    /// La interfaz no da abasto: se descartó video del celular.
    PhoneVideoDropped(UiId),
    File {
        transfer: u32,
        news: News,
    },
    /// Lo que cuenta quien escribe los archivos que envían los celulares.
    Arriving(Effect),
    /// Contesta a [`Output::SaveFile`]: dónde se está dejando. Si no se pudo, en qué sesión se intentó, si había alguien.
    Landed {
        peer: DeviceId,
        id: u32,
        place: Result<Place, Option<u32>>,
    },
    /// Estado de la sesión de Windows, haya o no agente.
    Desktop {
        user_session: bool,
        locked: bool,
    },
    Wake(WakeStatus),
    /// El servicio o el equipo se van.
    Leaving(FarewellReason),
    /// Cambiaron las direcciones del equipo.
    NetworkChanged,
    /// Si está enchufado. Al empezar y cada vez que pueda haber cambiado.
    Mains(bool),
    /// El equipo acaba de despertar.
    Awake,
    /// Lo que la persona contestó a [`Output::AskWindows`].
    Answered {
        token: u32,
        answer: Answer,
    },
    /// Lo que dejó escrito la prueba de [`Output::TestVideo`].
    VideoTested(Vec<Note>),
    /// El informe de [`Output::Report`], ya limpio.
    Reported {
        ui: UiId,
        text: String,
    },
    /// Cómo va lo que se encargó con [`Output::Update`].
    Update(updates::News),
    /// De qué celular y con qué clave son las notificaciones de [`Output::Attended`] que no vio nadie.
    Unseen(Vec<(DeviceId, u64)>),
    /// No hubo ventana que oyera lo de [`Output::Arrived`].
    Untold(Box<Arrived>),
}

pub enum Output {
    Core(Command),
    Agent(ToAgent),
    RestartAgent,
    /// Los codificadores que no debe probar ningún agente que se lance desde ahora.
    Avoid(Vec<(Via, Codec)>),
    Ui(UiId, UiEvent),
    /// Solo a las que estén en esa sesión de Windows, la tenga alguien delante o no. Si no hay ninguna, no se guarda.
    InSession {
        session: u32,
        uis: Vec<UiId>,
        event: UiEvent,
    },
    Save(Box<Saved>),
    /// Abrir el archivo con la identidad de quien lo pide.
    OpenFile {
        transfer: u32,
        ui: UiId,
        path: String,
    },
    /// Abrir la app para el celular que lleva este mismo PC.
    OpenApp {
        transfer: u32,
    },
    ReadFile {
        transfer: u32,
        piece: Piece,
    },
    CloseFile {
        transfer: u32,
    },
    /// Lo que dice un celular de un archivo que envía. Lo que pase se cuenta con [`Input::Arriving`].
    Receive(DeviceId, BulkMsg),
    /// Abrir dónde dejar un archivo que ofrece un celular, y aceptarlo o decirle que no. Siempre contesta con
    /// [`Input::Landed`].
    SaveFile {
        peer: DeviceId,
        id: u32,
        name: String,
        size: u64,
    },
    /// La persona ya no lo quiere: se le dice al celular, y no queda nada de él.
    DropFile {
        peer: DeviceId,
        id: u32,
    },
    /// Ese celular se fue: lo que tuviera a medias ya no va a llegar.
    DropFiles(DeviceId),
    /// Que Windows no suspenda solo este PC, o que vuelva a poder. Con `true` otra vez, hay que pedírselo de
    /// nuevo.
    StayAwake(bool),
    /// Ctrl+Alt+Supr.
    SecureAttention,
    Power {
        action: PowerAction,
        force: bool,
    },
    /// Que el próximo arranque abra el BIOS.
    OpenFirmware,
    /// Que Windows pregunte si ese celular puede unirse. No espera: contesta con [`Input::Answered`].
    AskWindows {
        token: u32,
        newcomer: Newcomer,
    },
    /// Probar los codificadores de este PC en la sesión de la persona. No espera: contesta con
    /// [`Input::VideoTested`].
    TestVideo,
    /// Juntar el informe para contar un problema. No espera: contesta con [`Input::Reported`].
    Report {
        ui: UiId,
        /// En el que ya van las líneas, y en el que hay que escribir lo demás.
        language: Language,
        lines: Vec<(String, String)>,
        /// Los nombres propios que se conocen, y con qué cambiarlos.
        names: Vec<(String, String)>,
        /// El final del registro de la ventana.
        window: String,
    },
    /// Algo de las versiones nuevas. No espera: si hay algo que contar, contesta con [`Input::Update`].
    Update(updates::Job),
    /// Contar a esas ventanas lo de las notificaciones de los celulares, en orden. Lo que dice una solo llega a las de
    /// la sesión que esté delante, sin bloquear y de un administrador. No espera: si alguna no llegó a ninguna,
    /// contesta con [`Input::Unseen`].
    Attended {
        uis: Vec<UiId>,
        events: Vec<UiEvent>,
    },
    /// Contar que llegó algo de un celular a las ventanas de quien lo recibió, si su sesión es la que está delante,
    /// también bloqueada. No espera: si no lo oyó ninguna, contesta con [`Input::Untold`].
    Arrived {
        uis: Vec<UiId>,
        arrived: Arrived,
    },
}

/// Lo decidido, en orden.
#[derive(Default)]
pub struct Orders(Vec<Output>);

impl Orders {
    pub fn core(&mut self, command: Command) {
        self.0.push(Output::Core(command));
    }

    pub fn agent(&mut self, message: ToAgent) {
        self.0.push(Output::Agent(message));
    }

    pub fn ui(&mut self, ui: UiId, event: UiEvent) {
        self.0.push(Output::Ui(ui, event));
    }

    pub fn push(&mut self, output: Output) {
        self.0.push(output);
    }

    pub fn take(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.0)
    }
}
