/**
 * Lo que se dicen la app y su página. La otra mitad está en
 * `src-tauri/src/contract.rs`; los tipos del servicio, en `mirror-proto/src/ipc.rs`.
 */
import type { Language } from "./language.svelte";

export type DeviceId = string;
export type DeviceKind = "pc" | "phone" | "watcher";
export type PathKind = "local" | "direct" | "relay";
export type PowerAction = "shutdown" | "restart" | "suspend" | "lock";
export type StreamEndReason = "requested" | "stopped_locally" | "permission_missing" | "failed";
/**
 * Por qué este PC no puede mostrar su pantalla:
 * - `no_screen`: no hay ninguna encendida.
 * - `no_encoder`: no queda ningún codificador que funcione.
 * - `missing_component`: a Windows le falta la pieza que codifica video.
 * - `other_gpu`: la pantalla es de una tarjeta gráfica que no deja capturarla.
 * - `broken`: cualquier otra avería.
 */
export type NoPicture = "no_screen" | "no_encoder" | "missing_component" | "other_gpu" | "broken";

export interface PhoneState {
  screen_on: boolean;
  locked: boolean;
  can_control: boolean;
  can_capture: boolean;
  can_type: boolean;
  battery: number;
  charging: boolean;
}

export interface DeviceView {
  id: DeviceId;
  name: string;
  kind: DeviceKind;
  online: boolean;
  /** Hora Unix en milisegundos; 0 si nunca se vio. */
  last_seen_ms: number;
  viewing_pc: boolean;
  viewed_from_pc: boolean;
  path: PathKind | null;
  rtt_us: number | null;
  phone: PhoneState | null;
  /** Está ahí, pero las versiones no se entienden: cuál hay que actualizar. */
  outdated: "this" | "other" | null;
  /** La que lleva, si ya la contó. */
  version: string | null;
}

/** Qué punto de encuentro se usa: el de Slipcast, el de `cloud_url` o ninguno. */
export type CloudChoice = "slipcast" | "own";

export interface Settings {
  lan_only: boolean;
  /** Solo viene, y solo se le hace caso, con `cloud` en `own`. */
  cloud_url: string | null;
  allow_control: boolean;
  share_audio: boolean;
  share_clipboard: boolean;
  max_fps: number;
  lock_after_session: boolean;
  allow_power: boolean;
  cloud: CloudChoice;
  /** Preguntar una vez al día si hay una versión nueva, y avisar. */
  notify_updates: boolean;
  /** Que Windows no suspenda solo este PC mientras esté enchufado. */
  keep_available: boolean;
  /** Ya se contó que este PC se duerme solo. */
  sleep_told: boolean;
  /** Enseñar en este PC las notificaciones que manden sus celulares. */
  phone_alerts: boolean;
}

/** Lo que Windows sabe de algo. */
export type Answer = "yes" | "no" | "unknown";
/** De quién son los pasos del BIOS que hay que enseñar; `other`, los generales. */
export type Board = "asus" | "msi" | "gigabyte" | "asrock" | "hp" | "lenovo" | "other";

/** Cuándo se duerme solo este PC, enchufado. */
export interface SleepPlan {
  /** Segundos sin usarlo; `null` si no se duerme solo. */
  after_s: number | null;
  /** Con suspensión moderna. */
  modern: boolean;
  battery: boolean;
}

export interface WakeStatus {
  adapter: string | null;
  mac: number[] | null;
  /** La tarjeta de red puede despertar este PC. */
  armed: Answer;
  /** Y también encenderlo cuando está apagado. */
  from_shutdown: Answer;
  /** Cómo se llama esa opción en Windows y el valor que la activa; `null` si su controlador no la enseña. */
  shutdown_option: [string, string] | null;
  fast_startup_off: boolean;
  wired: boolean;
  /** Windows puede reiniciar este PC y abrir su BIOS. */
  can_open_firmware: boolean;
  board: Board;
  /** El modelo del equipo o de su placa, para buscar su BIOS. */
  model: string;
  sleep: SleepPlan;
}

/** El punto de encuentro no deja entrar a este PC: por ahora no admite más, o lo apartaron. */
export type CloudRefusal = "closed" | "blocked";
/**
 * Por qué no se pudo abrir el puerto en el router:
 * - `silent`: no contesta, quizá con UPnP desactivado.
 * - `shared`: el proveedor de internet reparte una misma dirección entre varias casas.
 * - `nested`: hay otro router delante.
 * - `refused`: contestó que no.
 * - `taken`: otro equipo ocupa los puertos.
 * - `offline`: el router, o este PC, no tiene conexión.
 */
export type PortProblem = "silent" | "shared" | "nested" | "refused" | "taken" | "offline";

export interface UiState {
  id: DeviceId;
  name: string;
  version: string;
  devices: DeviceView[];
  settings: Settings;
  cloud_online: boolean;
  /** `null` mientras se comprueba. */
  port_open: boolean | null;
  wake: WakeStatus;
  cloud_refused: CloudRefusal | null;
  port_problem: PortProblem | null;
  no_picture: NoPicture | null;
}

/**
 * Lo que la persona decide sobre la versión nueva:
 * - `check`: buscar ahora.
 * - `install`: descargarla y ponerla en cuanto nadie use Slipcast.
 * - `cancel`: dejar de descargarla, o de esperar para ponerla.
 * - `later`: «Ahora no». Desde entonces esa versión solo se ofrece en Ajustes.
 * - `told`: ya se contó que hay una versión nueva, o cómo acabó el último cambio. No hay que repetirlo.
 */
export type UpdateOrder = "check" | "install" | "cancel" | "later" | "told";

export type UpdateStep =
  /** Todavía no se ha preguntado. */
  | "unknown"
  | "checking"
  | "up_to_date"
  | "available"
  /** En bytes. */
  | { downloading: { done: number; total: number } }
  /** Ya descargada, espera a que nadie use Slipcast. `by`: quién lo está usando. */
  | { waiting: { by: string | null } }
  /** Slipcast está a punto de cerrarse para cambiar de versión. */
  | "installing"
  | "updated"
  /** La nueva no funcionó y volvió la de antes. */
  | "rolled_back";

/**
 * Por qué no salió bien lo último que se intentó:
 * - `offline`: no se pudo llegar al servidor.
 * - `damaged`: lo que llegó no es lo que se publicó.
 * - `expired`: el último aviso caducó, así que puede haber una versión nueva que no se está contando.
 * - `clock`: la fecha de este PC está mal.
 * - `failed`: se intentó poner y no se pudo.
 */
export type UpdateProblem = "offline" | "damaged" | { no_space: { missing_mb: number } } | "expired" | "clock" | "failed";

export interface UpdateState {
  step: UpdateStep;
  /** La que se ofrece, se descarga o se puso; en `rolled_back`, la que falló. */
  version: string | null;
  /** Qué trae, en frases para la persona. */
  news: string[];
  /** La última vez que se pudo preguntar, hora Unix en milisegundos. */
  checked_at_ms: number | null;
  problem: UpdateProblem | null;
  /** Ya se avisó de ella fuera de la ventana. */
  told: boolean;
  /** La persona dijo «Ahora no»: solo se ofrece en Ajustes. */
  later: boolean;
  /** Lo de `news` en inglés. Vacío si esa versión solo lo trae en español. */
  news_en: string[];
}

export type ServiceStatus = "connecting" | "ready" | "missing";

export interface FileProgress {
  transfer: number;
  id: DeviceId;
  name: string;
  sent: number;
  size: number;
  failed: boolean;
  /** Viene del celular. */
  incoming: boolean;
}

export interface Countdown {
  action: PowerAction;
  seconds: number;
  /** Al volver se abrirá el BIOS: lo pidió alguien desde este PC. */
  firmware: boolean;
}

export type CableStep = "find" | "install" | "grant" | "pair";
export type StepState = "pending" | "active" | "done" | "failed";
export interface CableStatus {
  steps: [CableStep, StepState][];
  help: string | null;
  /** Lo que no quedó listo y cómo arreglarlo a mano. */
  problems: string[];
  /** Texto del botón, si hace falta un permiso para seguir. */
  confirm: string | null;
  finished: boolean;
  /** El televisor ya aceptó a este PC: para repetir no hace falta otro código. */
  accepted: boolean;
  /** Lo que hay que hacer en el celular, en orden, cuando no cabe en `help`. Vacío casi siempre. */
  guide: string[];
}

/**
 * Por qué no se unió un celular, o por qué se dejó de atender:
 * - `expired`: nadie contestó a tiempo el aviso de Windows, o la pantalla lleva diez minutos abierta.
 * - `too_many_attempts`: cinco peticiones fallidas.
 * - `no_answer`: el celular dejó de responder.
 * - `declined`: en Windows se contestó que no.
 * - `wrong_digits`: el número no coincidió ninguna de las tres veces.
 * - `unattended`: Windows no llegó a preguntar, porque la sesión estaba bloqueada o no había nadie en ella.
 * - `reused`: dos celulares usaron el mismo código, así que alguien más lo leyó. No entró ninguno.
 * - `not_admin`: la cuenta de Windows no es de administrador, y desde ella no se une ninguno. Llega en vez del código.
 */
export type PairingProblem =
  | "expired" | "too_many_attempts" | "no_answer" | "declined" | "wrong_digits" | "unattended" | "reused" | "not_admin";

/** El celular que se ve en la ventana. `number`, distinto cada vez, sirve para pedir la dirección de su canal. */
export interface Viewing {
  number: number;
  id: DeviceId;
  name: string;
}

export type AppEvent =
  /** En qué idioma se habla. Llega antes que nada al abrir la página, y en cada cambio. `chosen`: el que eligió la persona; `null`, el de Windows. */
  | { t: "language"; chosen: Language | null; now: Language }
  /** `standard`: esta cuenta de Windows no es de administrador, y con ella no se une ninguno. */
  | { t: "snapshot"; service: ServiceStatus; state: UiState | null; standard?: true }
  /** El código que vale ahora. Llega solo cada vez que cambia. Con `ended`, además terminó sin unirse el celular al que se atendía. */
  | { t: "invite"; text: string; ttl_secs: number; ended?: PairingProblem }
  /** Ya no se atiende a nadie, porque alguien se unió o por `reason`. Para seguir, otra vez `begin_pairing`. */
  | { t: "pairing_ended"; paired: string | null; reason?: PairingProblem }
  | ({ t: "file" } & FileProgress)
  | { t: "power"; countdown: Countdown | null }
  /** `testing`: la prueba de video está en marcha. */
  | { t: "diagnostics"; lines: [string, string][]; testing: boolean }
  | { t: "error"; text: string }
  | ({ t: "cable" } & CableStatus)
  /** Un celular cercano quiere unirse: pedir las seis cifras que enseña. Si no eran esas, llega otra vez con un intento menos (`left`: 3, 2 y 1). */
  | { t: "pairing_ask"; name: string; left: number }
  /** Falta que la persona acepte el aviso de Windows. Desde la página no se puede. */
  | { t: "pairing_confirm"; name: string }
  /** Con la pantalla de unir a la vista: si hay un celular enchufado, al que ofrecerle el cable. */
  | { t: "plugged"; phone: boolean }
  /** Ir a donde se une el primer celular, esté donde esté la persona: así abre la app el instalador. */
  | { t: "show_pairing" }
  /**
   * El celular que se ve, o ninguno. Llega al abrir la página, justo detrás del idioma, y en cada cambio. `room`: ancho y
   * alto por dentro, en píxeles físicos, que está tomando la ventana. Sin él ya los tiene, y no hay nada que animar.
   */
  | { t: "viewing"; phone: Viewing | null; room: [number, number] | null }
  /** Cómo va lo de la versión nueva. Llega al abrir la página y en cada cambio. */
  | ({ t: "update" } & UpdateState)
  /** El informe quedó donde eligió la persona, o no se pudo guardar. Si cerró el diálogo no llega nada. */
  | { t: "report_saved"; ok: boolean };

export type AppRequest =
  | { t: "begin_pairing" }
  | { t: "cancel_pairing" }
  | { t: "forget"; id: DeviceId }
  | { t: "rename"; id: DeviceId; name: string }
  | { t: "set_settings"; settings: Settings }
  /** `null`: el de Windows. Contesta `language`. */
  | { t: "set_language"; language: Language | null }
  | { t: "open_phone"; id: DeviceId }
  | { t: "close_phone"; id: DeviceId }
  | { t: "end_session"; id: DeviceId }
  | { t: "send_files"; id: DeviceId }
  | { t: "cancel_file"; transfer: number }
  | { t: "cancel_power" }
  | { t: "restart_to_firmware" }
  | { t: "diagnostics" }
  | { t: "prepare_by_cable" }
  | { t: "prepare_television"; address: string; code: string | null }
  | { t: "confirm_cable" }
  | { t: "cancel_cable" }
  /** Las seis cifras que se escribieron tras `pairing_ask`. */
  | { t: "pairing_number"; digits: string }
  | { t: "update"; order: UpdateOrder }
  /** Abre el diálogo de Windows para elegir dónde. Contesta `report_saved`. */
  | { t: "save_report" }
  /** Abre el archivo con las licencias de lo que Slipcast usa. */
  | { t: "open_licenses" }
  /** Probar los codificadores de este PC. Contesta `diagnostics`, ya y al terminar. */
  | { t: "test_video" }
  /** Abre la página de Windows donde se agrega lo que falta con `missing_component`. */
  | { t: "open_optional_features" };

// --- El celular que se ve ---

/** De 0 a 65535 sobre la imagen. */
export interface Point {
  x: number;
  y: number;
}
export interface TouchPoint {
  id: number;
  pos: Point;
}
export type TouchPhase = "down" | "up" | "cancel";
export type GlobalAction =
  | "back"
  | "home"
  | "recents"
  | "notifications"
  | "quick_settings"
  | "power_menu"
  | "lock_screen"
  | "wake_screen"
  | "volume_up"
  | "volume_down";

export type InputEvent =
  | { Touch: { id: number; phase: TouchPhase; pos: Point } }
  | { Wheel: { dx: number; dy: number } }
  | { Key: { code: number; down: boolean } }
  | { Text: string }
  | { Global: GlobalAction }
  | "ReleaseAll";

export type ViewerLink = "live" | "interrupted" | "no_service" | "calling";

/** `off`: no se pidió, y suena en el celular. `no_permission`: falta que la persona lo permita en él. `unavailable`: su Android no lo da. */
export type PhoneSound = "on" | "off" | "no_permission" | "unavailable" | "withheld";

export type ToViewer =
  | { t: "device"; name: string; phone: PhoneState | null; link: ViewerLink }
  | { t: "stream"; width: number; height: number }
  | { t: "ended"; reason: StreamEndReason }
  | { t: "drop_target"; over: boolean }
  /** Si el sonido del celular llega. Uno con una versión anterior no dice nada. */
  | { t: "sound"; state: PhoneSound }
  /** La captura quedó en Imágenes con ese nombre. */
  | { t: "saved"; name: string }
  /** Los segundos que lleva la grabación, o nada si no se está grabando. La cuenta la sigue la página. */
  | { t: "recording"; seconds: number | null }
  /** El video quedó en Videos con ese nombre. Si el celular giró son varios archivos, y este es el primero. */
  | { t: "video_saved"; name: string; parts: number };

/** Las capturas van aparte, en binario: un PNG cada una. */
export type FromViewer =
  | { t: "input"; events: InputEvent[] }
  | { t: "move"; touches: TouchPoint[] }
  | { t: "shown"; frame: number; decode_us: number }
  | { t: "skipped"; frame: number }
  | { t: "keyframe" }
  | { t: "retry" }
  /** Oír el celular en este PC, y a qué volumen, de 0 a 100. Al abrir y en cada cambio. */
  | { t: "sound"; volume: number }
  /** Abrir la carpeta de lo último que se guardó: una captura o un video. */
  | { t: "show_saved" }
  /** Empezar a grabar en video lo que se ve, o terminar y guardarlo. */
  | { t: "record"; on: boolean };

/** Delante de cada cuadro: indicadores, tres bytes libres y el número en u32 LE. */
export const FRAME_HEADER_LEN = 8;
export const FRAME_KEY = 1;
