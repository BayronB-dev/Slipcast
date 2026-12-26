//! Lo que se dicen la app y su página, en JSON.
//!
//! La otra mitad está en `desktop/src/lib/contract.ts`. Ambas comprueban los mismos
//! ejemplos (`contract.examples.ts`): si una cambia sin la otra, algo falla.

use mirror_proto::ipc::{PairingProblem, Settings, UiState, UpdateOrder, UpdateState};
use mirror_proto::session::{InputEvent, PhoneSound, PhoneState, StreamEndReason, TouchPoint};
use mirror_proto::signal::PowerAction;
use mirror_proto::{DeviceId, Language};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    /// Todavía no se sabe si está.
    #[default]
    Connecting,
    Ready,
    /// Lleva unos segundos sin responder.
    Missing,
}

/// De la app a la ventana.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AppEvent {
    /// En qué idioma se habla. Llega antes que nada al abrir la página, y en cada cambio.
    Language {
        /// El que eligió la persona; `None`, el de Windows.
        chosen: Option<Language>,
        now: Language,
    },
    /// Todo lo que se sabe. Llega al abrir la página y en cada cambio.
    Snapshot {
        service: ServiceStatus,
        state: Option<UiState>,
        /// Esta cuenta de Windows no es de administrador: con ella no se une ninguno.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        standard: bool,
    },
    /// El código que vale ahora. Llega solo cada vez que cambia. Con `ended`, además terminó sin unirse el
    /// celular al que se atendía.
    Invite {
        text: String,
        ttl_secs: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended: Option<PairingProblem>,
    },
    /// Ya no se atiende a nadie, porque alguien se unió o por `reason`.
    PairingEnded {
        paired: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<PairingProblem>,
    },
    File(FileProgress),
    /// `None` cuando ya no hay nada programado.
    Power {
        countdown: Option<Countdown>,
    },
    Diagnostics {
        lines: Vec<(String, String)>,
        /// La prueba de video está en marcha.
        testing: bool,
    },
    Error {
        text: String,
    },
    Cable(CableStatus),
    /// Un celular cercano quiere unirse: pedir las seis cifras que enseña. Si no eran esas, llega otra vez
    /// con un intento menos (`left`: 3, 2 y 1).
    PairingAsk {
        name: String,
        left: u8,
    },
    /// Falta que la persona acepte el aviso de Windows. Desde la página no se puede.
    PairingConfirm {
        name: String,
    },
    /// Con la pantalla de unir a la vista: si hay un celular enchufado, al que ofrecerle el cable.
    Plugged {
        phone: bool,
    },
    /// Ir a donde se une el primer celular, esté donde esté la persona.
    ShowPairing,
    /// El celular que se ve en la ventana, o ninguno. Llega al abrir la página y en cada cambio.
    Viewing {
        phone: Option<Viewing>,
        /// Ancho y alto por dentro, en píxeles físicos, que está tomando la ventana. Sin él ya los tiene, y no hay
        /// nada que animar.
        room: Option<(u32, u32)>,
    },
    /// Cómo va lo de la versión nueva. Llega al abrir la página y en cada cambio.
    Update(UpdateState),
    /// El informe quedó donde eligió la persona, o no se pudo guardar. Si cerró el diálogo no llega nada.
    ReportSaved {
        ok: bool,
    },
}

/// De la ventana a la app. Lo que no esté aquí, la página no lo puede pedir.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AppRequest {
    /// La pantalla de unir está a la vista. La invitación para el cable no se pide aquí: vale desde otra
    /// red, y solo la consigue quien prepara un celular con [`Self::PrepareByCable`].
    BeginPairing,
    CancelPairing,
    Forget {
        id: DeviceId,
    },
    Rename {
        id: DeviceId,
        name: String,
    },
    SetSettings {
        settings: Settings,
    },
    /// `None`: el de Windows. Contesta [`AppEvent::Language`].
    SetLanguage {
        language: Option<Language>,
    },
    OpenPhone {
        id: DeviceId,
    },
    ClosePhone {
        id: DeviceId,
    },
    EndSession {
        id: DeviceId,
    },
    /// Abre el diálogo de Windows. La página nunca ve ni propone rutas.
    SendFiles {
        id: DeviceId,
    },
    CancelFile {
        transfer: u32,
    },
    CancelPower,
    /// Reiniciar este PC y abrir su BIOS, después de la cuenta atrás de siempre.
    RestartToFirmware,
    Diagnostics,
    PrepareByCable,
    /// Por la red, con lo que la persona copió de la pantalla del televisor. Sin código, uno que ya
    /// aceptó a este PC.
    PrepareTelevision {
        address: String,
        code: Option<String>,
    },
    /// También para el televisor, igual que la siguiente.
    ConfirmCable,
    CancelCable,
    /// Lo que se escribió tras [`AppEvent::PairingAsk`].
    PairingNumber {
        digits: String,
    },
    Update {
        order: UpdateOrder,
    },
    /// Abre el diálogo de Windows para elegir dónde. Contesta [`AppEvent::ReportSaved`].
    SaveReport,
    /// Abre el archivo con las licencias de lo que Slipcast usa.
    OpenLicenses,
    /// Probar los codificadores de este PC. Contesta [`AppEvent::Diagnostics`], ya y al terminar.
    TestVideo,
    /// Abre la página de Windows donde se agrega lo que falta con `NoPicture::MissingComponent`.
    OpenOptionalFeatures,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewing {
    /// Distinto cada vez que se empieza a ver uno. Con él se pide la dirección de su canal.
    pub number: u32,
    pub id: DeviceId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileProgress {
    pub transfer: u32,
    pub id: DeviceId,
    pub name: String,
    pub sent: u64,
    pub size: u64,
    pub failed: bool,
    /// Viene del celular.
    pub incoming: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Countdown {
    pub action: PowerAction,
    pub seconds: u8,
    /// Al volver se abrirá el BIOS: lo pidió alguien desde este PC.
    pub firmware: bool,
}

/// Preparación del celular por cable, o de un televisor por la red, siempre completa: cada aviso
/// reemplaza al anterior.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CableStatus {
    pub steps: Vec<(CableStep, StepState)>,
    /// Qué pasa o qué debe hacer la persona ahora mismo.
    pub help: Option<String>,
    /// Lo que no quedó listo y cómo arreglarlo a mano, uno por línea.
    pub problems: Vec<String>,
    /// Texto del botón, si hace falta un permiso de la persona para seguir. Contesta con
    /// [`AppRequest::ConfirmCable`].
    pub confirm: Option<String>,
    pub finished: bool,
    /// El televisor ya aceptó a este PC: para repetir no hace falta otro código.
    pub accepted: bool,
    /// Lo que hay que hacer en el celular, en orden, cuando no cabe en `help`. Vacío casi siempre.
    pub guide: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CableStep {
    /// Encontrar el celular conectado y con permiso para depurar, o llegar al televisor.
    Find,
    Install,
    Grant,
    Pair,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Pending,
    Active,
    Done,
    Failed,
}

/// De la app a la página, por el canal del celular que se ve. Los cuadros van aparte, en binario.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToViewer {
    Device {
        name: String,
        phone: Option<PhoneState>,
        link: ViewerLink,
    },
    Stream {
        width: u16,
        height: u16,
    },
    Ended {
        reason: StreamEndReason,
    },
    /// Hay archivos sobre la ventana, a punto de soltarse.
    DropTarget {
        over: bool,
    },
    /// Si el sonido del celular llega. Uno con una versión anterior no dice nada.
    Sound {
        state: PhoneSound,
    },
    /// La captura quedó en Imágenes con ese nombre.
    Saved {
        name: String,
    },
    /// Los segundos que lleva la grabación, o nada si no se está grabando. Llega al empezar, al terminar y al abrir la
    /// página; la cuenta la sigue ella.
    Recording {
        seconds: Option<u32>,
    },
    /// El video quedó en Videos con ese nombre. Si el celular giró son varios archivos, y este es el primero.
    VideoSaved {
        name: String,
        parts: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewerLink {
    Live,
    Interrupted,
    /// El servicio de este PC no responde.
    NoService,
    /// Se le dejó de ver y hay que volver a llamarlo: la imagen que tenga la página es de antes.
    Calling,
}

/// De la página a la app, por ese canal. No nombra al celular: el canal pertenece a uno solo. Las capturas van aparte,
/// en binario: un PNG cada una.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromViewer {
    Input {
        events: Vec<InputEvent>,
    },
    Move {
        touches: Vec<TouchPoint>,
    },
    Shown {
        frame: u32,
        decode_us: u32,
    },
    Skipped {
        frame: u32,
    },
    /// El decodificador necesita empezar de nuevo.
    Keyframe,
    /// Volver a pedir la pantalla del celular.
    Retry,
    /// Oír el celular en este PC, y a qué volumen, de 0 a 100. Al abrir y en cada cambio.
    Sound {
        volume: u8,
    },
    /// Abrir la carpeta de lo último que se guardó: una captura o un video.
    ShowSaved,
    /// Empezar a grabar en video lo que se ve, o terminar y guardarlo.
    Record {
        on: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::Value;
    use std::collections::BTreeSet;

    const EXAMPLES: &str = include_str!("../../src/lib/contract.examples.ts");

    /// Lee cada ejemplo y lo vuelve a escribir: debe quedar igual, sin campos de más ni de menos.
    fn check<T: Serialize + DeserializeOwned>(section: &str) -> BTreeSet<String> {
        let start = format!("export const {section} = [");
        let from = EXAMPLES.find(&start).unwrap_or_else(|| panic!("falta {section}")) + start.len() - 1;
        let to = from + EXAMPLES[from..].find("\n] satisfies").expect("sección sin cerrar") + 2;
        let examples: Vec<Value> =
            serde_json::from_str(&EXAMPLES[from..to]).expect("los ejemplos deben ser JSON");
        let mut tags = BTreeSet::new();
        for example in examples {
            let parsed: T =
                serde_json::from_value(example.clone()).unwrap_or_else(|e| panic!("{example}: {e}"));
            assert_eq!(serde_json::to_value(&parsed).unwrap(), example);
            tags.insert(example["t"].as_str().unwrap().to_owned());
        }
        tags
    }

    #[test]
    fn los_ejemplos_coinciden_y_cubren_todo() {
        // Quien añada una variante debe añadir también su ejemplo.
        assert_eq!(check::<AppEvent>("appEvents").len(), 16);
        assert_eq!(check::<AppRequest>("appRequests").len(), 24);
        assert_eq!(check::<ToViewer>("toViewer").len(), 8);
        assert_eq!(check::<FromViewer>("fromViewer").len(), 9);
    }
}
