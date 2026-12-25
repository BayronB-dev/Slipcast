//! Lo que entra y lo que sale del estado central. Todo lo que decide es una función de
//! lo que entra, así que se prueba sin red, sin agente y sin interfaz.

use super::consent::{Answer, Newcomer};
use super::files::{News, Piece};
use super::store::Saved;
use super::updates;
use mirror_core::{Command, Event};
use mirror_proto::ipc::{FromAgent, ToAgent, UiEvent, UiRequest, Via, WakeStatus};
use mirror_proto::session::Codec;
use mirror_proto::signal::{FarewellReason, PowerAction};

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
    /// Cómo fue la prueba de [`Output::TestVideo`], en líneas para Diagnóstico.
    VideoTested(Vec<(String, String)>),
    /// El informe de [`Output::Report`], ya limpio.
    Reported {
        ui: UiId,
        text: String,
    },
    /// Cómo va lo que se encargó con [`Output::Update`].
    Update(updates::News),
}

pub enum Output {
    Core(Command),
    Agent(ToAgent),
    RestartAgent,
    /// Los codificadores que no debe probar ningún agente que se lance desde ahora.
    Avoid(Vec<(Via, Codec)>),
    Ui(UiId, UiEvent),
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
        lines: Vec<(String, String)>,
        /// Los nombres propios que se conocen, y con qué cambiarlos.
        names: Vec<(String, String)>,
        /// El final del registro de la ventana.
        window: String,
    },
    /// Algo de las versiones nuevas. No espera: si hay algo que contar, contesta con [`Input::Update`].
    Update(updates::Job),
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
