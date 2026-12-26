/** Datos de ejemplo para revisar la ventana en un navegador: `?estado=...`. Con `&callado`, a los números no contesta nadie; con `&idioma=en`, en inglés. */
import type { Bridge } from "../lib/bridge";
import { demoPort, pictured } from "./viewer";
import type {
  AppEvent, AppRequest, Board, CableStatus, DeviceView, NoPicture, PairingProblem, PhoneState, Settings, UiState, UpdateOrder, UpdateState, UpdateStep,
  Viewing, WakeStatus,
} from "../lib/contract";
import { say, speak, type Language } from "../lib/language.svelte";
import type { Section } from "../views/Settings.svelte";

/** El de Windows. Se habla en él desde ya, porque los ejemplos se escriben al cargar este archivo, y no cambian después: son lo que ya dijo otro. */
const WINDOWS: Language = new URLSearchParams(location.search).get("idioma") === "en" ? "en" : "es";
speak(WINDOWS);

const MINUTE = 60_000;
/** La página de la que un celular descarga la app: tan larga como la de verdad, para que el código tenga los mismos cuadros. */
const PAGE = "https://descargas-de-slipcast.para-ejemplos.app/#";
/** De verdad, hechos con `PairInvite::to_text` e `invite_link`: del mismo PC, en 192.168.1.10. El segundo, además en 10.0.0.7. */
const CODES = [
  `${PAGE}SLIPCAST1:D60JR3TECT3S.1L3+MV-V/GSN5K4QLXZNGYCY321CDCLBYALA0`,
  `${PAGE}SLIPCAST1:VD0WQL1K2HO5%208LDB7GP9T%250/XK4QLXZNGYCY321CDCLBYAL5C100070`,
  `${PAGE}SLIPCAST1:D70QS18BP9VJPSV10N3O8/T08RT4QLXZNGYCY321CDCLBYALA0`,
];
/** El número que enseña el celular de ejemplo. */
const DIGITS = "048291";

const phoneState: PhoneState = {
  screen_on: true, locked: false, can_control: true, can_capture: true, can_type: true, battery: 82, charging: false,
};

function phone(extra: Partial<DeviceView> = {}): DeviceView {
  return {
    id: "baaaaaaaaaaaaaaaaaaaaaaaaa", name: "moto g60", kind: "phone", online: true, last_seen_ms: Date.now(),
    viewing_pc: false, viewed_from_pc: false, path: null, rtt_us: null, phone: phoneState, outdated: null, version: "0.4.2", ...extra,
  };
}

function base(devices: DeviceView[]): UiState {
  return {
    id: "aaaaaaaaaaaaaaaaaaaaaaaaaa", name: say("PC de la sala", "Living room PC"), version: "0.4.2", devices,
    settings: {
      lan_only: false, cloud_url: null, allow_control: true, share_audio: true,
      share_clipboard: true, max_fps: 120, lock_after_session: false, allow_power: true,
      cloud: "slipcast", notify_updates: true, keep_available: false, sleep_told: false, phone_alerts: true,
    },
    cloud_online: true,
    port_open: true,
    wake: {
      adapter: "Realtek PCIe GbE Family Controller", mac: [0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f],
      armed: "yes", from_shutdown: "yes", shutdown_option: null, fast_startup_off: true, wired: true, can_open_firmware: true,
      board: "asus", model: "PRIME Z690-P", sleep: { after_s: null, modern: false, battery: false },
    },
    cloud_refused: null, port_problem: null, no_picture: null,
  };
}

const helper = phone({
  id: "caaaaaaaaaaaaaaaaaaaaaaaaa", name: say("Celular viejo", "Old phone"), kind: "watcher", phone: null, online: false,
  last_seen_ms: Date.now() - 26 * 60 * MINUTE,
});
const ready = (state: UiState): AppEvent => ({ t: "snapshot", service: "ready", state });
/** Con un celular, y lo que cambie en el resto. */
const having = (part: Partial<UiState>, settings: Partial<Settings> = {}): AppEvent => {
  const state = { ...base([phone()]), ...part };
  return ready({ ...state, settings: { ...state.settings, ...settings } });
};
const wake = (part: Partial<WakeStatus>): AppEvent => having({ wake: { ...base([]).wake, ...part } });
const bios = (board: Board, model: string): Example => ({ start: "settings", section: "wake", events: [wake({ board, model })] });
const unseen = (no_picture: NoPicture): Example => ({ events: [having({ no_picture })] });

const NEWS = ["Conecta más rápido fuera de casa.", "Los pasos del BIOS cambian según la marca de tu PC.", "El sonido ya no se corta al cambiar de red."];
const NEWS_EN = ["Connects faster away from home.", "BIOS steps now match your PC brand.", "Sound no longer drops when you switch networks."];
const updated = (step: UpdateStep, extra: Partial<UpdateState> = {}): AppEvent & UpdateState =>
  ({ t: "update", step, version: "0.5.0", news: NEWS, checked_at_ms: Date.now() - 20 * MINUTE, problem: null, told: false, later: false, news_en: NEWS_EN, ...extra });
/** Lo de la versión nueva, en el inicio y en su sección. `version`: la que hay puesta. */
const home = (step: UpdateStep, extra?: Partial<UpdateState>, state: Partial<UiState> = {}): Example => ({ events: [having(state), updated(step, extra)] });
const section = (step: UpdateStep, extra?: Partial<UpdateState>, settings?: Partial<Settings>): Example =>
  ({ start: "settings", section: "version", events: [having({}, settings), updated(step, extra)] });
const BYTES = 23_003_724;
const file = { t: "file", transfer: 1, id: phone().id, name: say("Vacaciones en la playa.mp4", "Beach vacation.mp4"), size: 84_000_000, failed: false, incoming: false } as const;

const INSTALLING: CableStatus = {
  steps: [["find", "done"], ["install", "active"], ["grant", "pending"], ["pair", "pending"]],
  help: null, problems: [], confirm: null, finished: false, accepted: false, guide: [],
};
const LOST: CableStatus = {
  steps: [["find", "failed"], ["install", "pending"], ["grant", "pending"], ["pair", "pending"]],
  help: say(
    "El televisor no aceptó el código. Compruébalo. Si cerraste esa pantalla, copia otra vez los dos datos: cambian cada vez que se abre.",
    "The TV didn't accept the code. Check it. If you closed that screen, copy both again: they change every time it opens.",
  ),
  problems: [], confirm: null, finished: true, accepted: false, guide: [],
};

/** Con los pasos de Xiaomi, que son los más largos, y de otras marcas. Los de verdad salen de `marcas.json`, el de la app del celular. */
const GUIDED: CableStatus = {
  steps: [["find", "active"], ["install", "pending"], ["grant", "pending"], ["pair", "pending"]],
  help: say(
    "El celular está conectado, pero falta activar la depuración. Haz esto en él; si algo no aparece, búscalo con la lupa de Ajustes:",
    "The phone is connected, but debugging is still off. Do this on it; if you can't find something, use the search in Settings:",
  ),
  guide: say([
    "Para preparar este celular hacen falta una tarjeta SIM y una cuenta de Xiaomi. Abre Ajustes > Acerca del teléfono y toca siete veces la versión del sistema: «Versión de OS», «Versión del SO» o «Versión de MIUI».",
    "Abre Ajustes > Ajustes adicionales > Opciones de desarrollador y activa «Depuración USB», «Instalar vía USB» y «Depuración USB (ajustes de seguridad)».",
    "Las dos últimas piden esa cuenta, la tarjeta SIM e internet. Cuando estén, reinicia el celular y vuelve a conectarlo.",
  ], [
    "To set up this phone you need a SIM card and a Xiaomi account. Open Settings > About phone and tap the system version seven times: “OS version” or “MIUI version”.",
    "Open Settings > Additional settings > Developer options and turn on “USB debugging”, “Install via USB”, and “USB debugging (Security settings)”.",
    "The last two ask for that account, the SIM card, and internet. Once they're on, restart the phone and connect it again.",
  ]),
  problems: [], confirm: null, finished: false, accepted: false,
};
/** Lo primero que se ve, sin nada enchufado. */
const FIRST: CableStatus = {
  ...GUIDED,
  help: say(
    "Necesitas un cable USB y la depuración por USB activada en el celular. Si ya lo está, basta con el primer paso:",
    "You need a USB cable and USB debugging turned on in the phone. If it's already on, the first step is enough:",
  ),
  guide: say([
    "Conecta el celular a este PC con un cable USB y desbloquéalo. Si aquí no cambia nada, prueba con otro cable: algunos solo cargan.",
    "Abre Ajustes o Configuración, entra en Acerca del teléfono y toca siete veces «Número de compilación» o la versión del sistema.",
    "Busca «Opciones de desarrollador» con la lupa de Ajustes y activa ahí «Depuración por USB».",
  ], [
    "Connect the phone to this PC with a USB cable and unlock it. If nothing changes here, try another cable: some only charge.",
    "Open Settings, go to About phone, and tap “Build number” or the system version seven times.",
    "Search for “Developer options” in Settings and turn on “USB debugging” there.",
  ]),
};
const BLOCKED: CableStatus = {
  ...GUIDED, finished: true, steps: [["find", "done"], ["install", "failed"], ["grant", "pending"], ["pair", "pending"]],
  help: say("El celular bloqueó la instalación. Haz esto:", "The phone blocked the installation. Do this:"),
  guide: say([
    "Desbloquea el celular, pulsa Reintentar y acepta el aviso que aparezca en él.",
    "Si no aparece ninguno, apaga antes «Bloqueador automático», en Ajustes > Seguridad y privacidad.",
  ], [
    "Unlock the phone, click Try again, and accept the message that appears on it.",
    "If none appears, first turn off “Auto Blocker” in Settings > Security and privacy.",
  ]),
};
const DENIED: CableStatus = {
  ...GUIDED, finished: true, steps: [["find", "done"], ["install", "done"], ["grant", "failed"], ["pair", "done"]],
  help: say(
    "Ya está unido a este PC, pero el celular no dejó dar los permisos. Haz esto en él:",
    "It's paired with this PC, but the phone didn't allow granting the permissions. Do this on it:",
  ),
  guide: say([
    "Al final de Opciones de desarrollador, activa «Desactivar supervisión de permisos». Si no aparece, pon el celular en inglés un momento: ahí se llama «Disable permission monitoring» o «Disable system optimization».",
    "Apaga y enciende «Depuración USB», y pulsa Reintentar. Después puedes dejar todo como estaba.",
  ], [
    "At the end of Developer options, turn on “Disable permission monitoring”. On some phones it's called “Disable system optimization”.",
    "Turn “USB debugging” off and on again, and click Try again. Afterward you can put everything back the way it was.",
  ]),
};

const NEW = "moto g(60)";
const ask = (left: number): AppEvent => ({ t: "pairing_ask", name: NEW, left });
const invite = (code: number, ended?: PairingProblem): AppEvent =>
  ({ t: "invite", text: CODES[code % CODES.length], ttl_secs: 120, ...(ended && { ended }) });
const NOT_ADMIN: AppEvent = { t: "pairing_ended", paired: null, reason: "not_admin" };
/** Como lo cuenta el servicio: el celular ya está en la lista, y de él todavía no se sabe nada. */
const joined = (others: DeviceView[]): AppEvent[] =>
  [ready(base([...others, phone({ id: "e", name: NEW, online: false, phone: null })])), { t: "pairing_ended", paired: NEW }];

interface Example {
  start?: "home" | "pair" | "cable" | "television" | "settings";
  section?: Section;
  events: AppEvent[];
  /** Lo que pasa nada más enseñar el primer código. */
  joining?: AppEvent[];
  cable?: CableStatus;
  /** La cuenta de Windows no es de administrador: no se une ninguno, ni con el código ni por cable. */
  standard?: true;
}

const examples: Record<string, Example> = {
  "conectando": { events: [{ t: "snapshot", service: "connecting", state: null }] },
  /** Como la abre el instalador. */
  "recien-instalado": { events: [ready(base([])), { t: "show_pairing" }] },
  "sin-servicio": { events: [ready(base([phone()])), { t: "snapshot", service: "missing", state: null }] },
  "sin-dispositivos": { events: [ready(base([]))] },
  "sin-dispositivos-corriente": { events: [ready(base([]))], standard: true },
  "casa": { events: [ready(base([phone({ path: "local", rtt_us: 4200 })]))] },
  "fuera": { events: [ready(base([phone({ path: "direct", rtt_us: 48_000 })]))] },
  "rele": { events: [ready(base([phone({ path: "relay", rtt_us: 120_000 })]))] },
  "disponible": { events: [ready(base([phone(), phone({ id: "d", name: say("Tableta", "Tablet") })]))] },
  "en-uso": { events: [ready(base([phone({ viewing_pc: true, path: "local", rtt_us: 4200 })]))] },
  "viendo": { events: [ready(base([phone({ viewed_from_pc: true, path: "direct" })]))] },
  "interrumpido": { events: [ready(base([phone({ viewing_pc: true })]))] },
  "sin-conexion": { events: [ready(base([phone({ online: false, last_seen_ms: Date.now() - 95 * MINUTE })]))] },
  "celular-antiguo": { events: [ready({ ...base([phone({ outdated: "other" })]), version: "0.5.0" })] },
  "celular-antiguo-corriente": { events: [ready({ ...base([phone({ outdated: "other" })]), version: "0.5.0" })], standard: true },
  "pc-antiguo": { events: [ready(base([phone({ outdated: "this", version: "0.5.0" })]))] },
  "sin-imagen": unseen("no_encoder"),
  "sin-imagen-pieza": unseen("missing_component"),
  "sin-imagen-averia": unseen("broken"),
  "version-lista": home("available"),
  "version-descargando": home({ downloading: { done: 12_100_000, total: BYTES } }),
  "version-esperando": { events: [having({ devices: [phone({ viewing_pc: true, path: "local", rtt_us: 4200 })] }), updated({ waiting: { by: "moto g60" } })] },
  "version-esperando-a-nadie": home({ waiting: { by: null } }),
  "version-instalando": home("installing"),
  "version-puesta": home("updated", {}, { version: "0.5.0", devices: [phone({ version: "0.5.0" })] }),
  "version-puesta-y-falta": home("updated", {}, { version: "0.5.0" }),
  "version-que-fallo": home("rolled_back", { problem: "failed" }),
  "version-danada": home("available", { problem: "damaged" }),
  "version-sin-espacio": home("available", { problem: { no_space: { missing_mb: 120 } } }),
  "version-sin-instalar": home("available", { problem: "failed" }),
  "version-sin-red": { events: [having({}), updated({ downloading: { done: 9_000_000, total: BYTES } }), updated("available", { problem: "offline" })] },
  "se-duerme": { events: [wake({ sleep: { after_s: 900, modern: false, battery: false } })] },
  "sin-permiso": { events: [ready(base([phone({ path: "local", phone: { ...phoneState, can_control: false } })]))] },
  "unir": { start: "pair", events: [ready(base([]))] },
  "unir-enchufado": { start: "pair", events: [ready(base([]))], joining: [{ t: "plugged", phone: true }] },
  "unir-numero": { start: "pair", events: [ready(base([]))], joining: [ask(3)] },
  "unir-numero-mal": { start: "pair", events: [ready(base([]))], joining: [ask(3), ask(2)] },
  "unir-aceptar": { start: "pair", events: [ready(base([]))], joining: [{ t: "pairing_confirm", name: NEW }] },
  "unir-fallo": { start: "pair", events: [ready(base([]))], joining: [invite(1, "no_answer")] },
  "unir-dos-a-la-vez": { start: "pair", events: [ready(base([]))], joining: [{ t: "pairing_confirm", name: NEW }, invite(1, "reused")] },
  "unir-cerrado": { start: "pair", events: [ready(base([]))], joining: [{ t: "pairing_ended", paired: null, reason: "too_many_attempts" }] },
  "unir-otra-ventana": { start: "pair", events: [ready(base([]))], joining: [{ t: "pairing_ended", paired: null }] },
  "unir-corriente": { start: "pair", events: [ready(base([phone()]))], standard: true },
  "unido": { events: joined([]) },
  "cable": { start: "cable", events: [ready(base([]))] },
  "cable-corriente": { start: "cable", events: [ready(base([phone()]))], standard: true },
  "cable-sin-celular": { start: "cable", events: [ready(base([]))], cable: FIRST },
  "cable-guia": { start: "cable", events: [ready(base([]))], cable: GUIDED },
  "cable-bloqueado": { start: "cable", events: [ready(base([]))], cable: BLOCKED },
  "cable-negado": { start: "cable", events: [ready(base([]))], cable: DENIED },
  "cable-listo": {
    start: "cable", events: [ready(base([]))],
    cable: {
      ...GUIDED, guide: [], finished: true, steps: [["find", "done"], ["install", "done"], ["grant", "done"], ["pair", "done"]],
      help: say(
        "Ya puedes desconectar el cable. Si apagaste el Bloqueador automático, ya puedes encenderlo otra vez. Para actualizar Slipcast habrá que volver a apagarlo.",
        "You can unplug the cable now. If you turned off Auto Blocker, you can turn it back on now. To update Slipcast, you'll have to turn it off again.",
      ),
    },
  },
  "cable-pregunta": {
    start: "cable", events: [ready(base([]))],
    cable: {
      steps: [["find", "done"], ["install", "active"], ["grant", "pending"], ["pair", "pending"]],
      help: say(
        "El celular tiene otra copia de Slipcast, firmada con una clave distinta. Para instalar esta hay que borrarla, con sus ajustes.",
        "The phone has another copy of Slipcast, signed with a different key. To install this one, that copy has to be deleted along with its settings.",
      ),
      problems: [], confirm: say("Borrar la otra copia", "Delete the other copy"), finished: false, accepted: false, guide: [],
    },
  },
  "cable-incompleto": {
    start: "cable", events: [ready(base([]))],
    cable: {
      steps: [["find", "done"], ["install", "done"], ["grant", "failed"], ["pair", "done"]],
      help: say("Ya está unido, pero falta algo que hay que hacer a mano en el celular.", "It's paired, but something still has to be done by hand on the phone."),
      problems: [say("En Ajustes > Batería, quita a Slipcast el ahorro de energía.", "In Settings > Battery, turn off battery saving for Slipcast.")], confirm: null, finished: true, accepted: false, guide: [],
    },
  },
  "televisor": { start: "television", events: [ready(base([phone()]))] },
  "televisor-fallo": { start: "television", events: [ready(base([phone()]))], cable: LOST },
  "televisor-direccion": {
    start: "television", events: [ready(base([phone()]))],
    cable: {
      ...LOST, accepted: true,
      help: say(
        "Falta la otra dirección del televisor: la que se ve ahora en «Depuración inalámbrica», en «Dirección IP y puerto». No hace falta otro código.",
        "The TV's other address is missing: the one now shown in “Wireless debugging”, under “IP address & Port”. You don't need another code.",
      ),
    },
  },
  "televisor-listo": {
    start: "television", events: [ready(base([phone(), { ...helper, name: say("Televisor", "TV"), online: true }]))],
    cable: { ...INSTALLING, steps: [["find", "done"], ["install", "done"], ["grant", "done"], ["pair", "done"]], finished: true, accepted: true },
  },
  "televisor-incompleto": {
    start: "television", events: [ready(base([phone(), { ...helper, name: say("Televisor", "TV"), online: true }]))],
    cable: {
      steps: [["find", "done"], ["install", "done"], ["grant", "failed"], ["pair", "done"]],
      help: say("Ya está unido a este PC, pero falta algo que hay que hacer a mano en el televisor.", "It's paired with this PC, but something still has to be done by hand on the TV."),
      problems: [say(
        "El televisor se queda sin red al apagarse, y así no puede encender el PC. En él, abre Configuración > Sistema > Encendido y energía y permite la conexión de red en modo en espera.",
        "The TV loses its network connection when it turns off, so it can't turn on the PC. On it, open Settings > System > Power & Energy and allow the network connection in standby.",
      )],
      confirm: null, finished: true, accepted: true, guide: [],
    },
  },
  "archivo": { events: [ready(base([phone({ path: "local" })])), { ...file, sent: 31_000_000 }] },
  "archivo-enviado": { events: [ready(base([phone({ path: "local" })])), { ...file, sent: file.size }] },
  "archivo-fallido": { events: [ready(base([phone({ path: "local" })])), { ...file, sent: 31_000_000, failed: true }] },
  "recibiendo": { events: [ready(base([phone({ path: "local" })])), { ...file, sent: 31_000_000, incoming: true }] },
  "recibido": { events: [ready(base([phone({ path: "local" })])), { ...file, sent: file.size, incoming: true }] },
  "recibido-fallido": { events: [ready(base([phone({ path: "local" })])), { ...file, sent: 31_000_000, failed: true, incoming: true }] },
  "error": { events: [ready(base([phone({ path: "local" })])), { t: "error", text: say("Las carpetas no se pueden enviar. Comprímelas en un archivo y envíalo.", "Folders can't be sent. Compress them into one file and send that.") }] },
  "energia": { events: [ready(base([phone({ path: "local" })])), { t: "power", countdown: { action: "shutdown", seconds: 10, firmware: false } }] },
  "ajustes": { start: "settings", events: [ready(base([phone({ path: "local" }), helper]))] },
  "ajustes-pc": { start: "settings", section: "pc", events: [ready(base([phone()]))] },
  "ajustes-conexion": { start: "settings", section: "network", events: [having({})] },
  "ajustes-conexion-router-callado": { start: "settings", section: "network", events: [having({ port_open: false, port_problem: "silent", cloud_online: false })] },
  "ajustes-conexion-compartida": { start: "settings", section: "network", events: [having({ port_open: false, port_problem: "shared", cloud_online: false, cloud_refused: "closed" })] },
  "ajustes-conexion-otro-router": { start: "settings", section: "network", events: [having({ port_open: false, port_problem: "nested", cloud_online: false, cloud_refused: "blocked" })] },
  "encendido": { start: "settings", section: "wake", events: [ready(base([phone()]))] },
  "encendido-quiza": { start: "settings", section: "wake", events: [wake({ from_shutdown: "unknown", board: "other", model: "OptiPlex 7090", can_open_firmware: false, sleep: { after_s: 900, modern: false, battery: false } })] },
  "encendido-apagada": { start: "settings", section: "wake", events: [wake({ from_shutdown: "no", shutdown_option: ["Shutdown Wake-On-Lan", "Enabled"] })] },
  "encendido-oculta": { start: "settings", section: "wake", events: [wake({ from_shutdown: "no" })] },
  "encendido-portatil": { start: "settings", section: "wake", events: [wake({ wired: false, armed: "unknown", from_shutdown: "unknown", sleep: { after_s: 300, modern: true, battery: true }, board: "lenovo", model: "ThinkPad E14 Gen 5" })] },
  "encendido-msi": bios("msi", "PRO B650-P WIFI (MS-7D78)"),
  "encendido-gigabyte": bios("gigabyte", "Z790 AORUS ELITE AX"),
  "encendido-asrock": bios("asrock", "B650M Pro RS"),
  "encendido-hp": bios("hp", "HP EliteDesk 800 G4 SFF"),
  "encendido-lenovo": bios("lenovo", "ThinkCentre M70s Gen 3"),
  "encendido-con-ayudante": { start: "settings", section: "wake", events: [ready(base([phone(), { ...helper, name: say("Televisor", "TV"), online: true }]))] },
  "encendido-incompleto": {
    start: "settings", section: "wake",
    events: [ready({ ...base([phone(), helper]), wake: { ...base([]).wake, armed: "no", fast_startup_off: false, can_open_firmware: false } })],
  },
  "ajustes-version": section("up_to_date"),
  "ajustes-version-sin-buscar": section("unknown", { version: null, news: [], checked_at_ms: null }, { notify_updates: false }),
  "ajustes-version-buscando": section("checking"),
  "ajustes-version-lista": section("available", { later: true }),
  "ajustes-version-descargando": section({ downloading: { done: 12_100_000, total: BYTES } }),
  "ajustes-version-solo-en-casa": section("up_to_date", {}, { lan_only: true }),
  "ajustes-version-sin-red": section("up_to_date", { problem: "offline" }),
  "ajustes-version-fecha": section("up_to_date", { problem: "clock" }),
  "ajustes-version-caducada": section("up_to_date", { problem: "expired", checked_at_ms: Date.now() - 200 * 24 * 60 * MINUTE }),
  "diagnostico": { start: "settings", section: "diagnostics", events: [ready(base([phone()]))] },
};

declare global {
  interface Window {
    /** Para las pruebas en el navegador: hacer que llegue algo más del servicio. */
    tell(events: AppEvent[]): void;
    /** Y todo lo que la ventana pidió. */
    asked: AppRequest[];
    /** Los estados que se pueden abrir, sin los del visor. */
    states: string[];
    /** Lo que mide la ventana con un celular y en el inicio. Sin esto, no cambia de tamaño. */
    rooms?: Record<"phone" | "home", [number, number]>;
  }
}

export function demoProps(search: string) {
  const query = new URLSearchParams(search);
  const name = query.get("estado") ?? "casa", seen = pictured[name];
  const example: Example = seen ? { events: [viewing({ number: 1, id: phone().id, name: phone().name }, null), ready(base([phone(seen.version ? { version: seen.version } : {})])), ...seen.events ?? []] } : (examples[name] ?? examples.casa);
  return { bridge: new DemoBridge(example, query.has("callado")), start: example.start, startSection: example.section };
}

const viewing = (phone: Viewing | null, room: [number, number] | null): AppEvent => ({ t: "viewing", phone, room });

/** Contesta como lo haría el servicio, para poder recorrer la ventana entera. */
class DemoBridge implements Bridge {
  private emit: (event: AppEvent) => void = () => {};
  private state = base([]);
  private update: UpdateState = updated("unknown");
  private testing = false;
  private codes = 0;
  /** Veces que se ha visto el celular. */
  private views = 1;
  /** Intentos que quedan de escribir el número. */
  private left = 3;
  private readonly example: Example;
  private readonly quiet: boolean;

  constructor(example: Example, quiet: boolean) {
    this.example = example;
    this.quiet = quiet;
  }

  connect(handler: (event: AppEvent) => void) {
    // Como el servicio de verdad, nunca contesta antes de que termine la pregunta.
    this.emit = (event) => {
      if (event.t === "snapshot" && event.state) this.state = event.state;
      if (event.t === "snapshot" && this.example.standard) event = { ...event, standard: true };
      if (event.t === "update") this.update = event;
      setTimeout(() => handler(event));
    };
    for (const event of [{ t: "language", chosen: null, now: WINDOWS } as const, ...this.example.events]) this.emit(event);
    window.tell = (events) => events.forEach(this.emit);
    window.asked = [];
    window.states = Object.keys(examples);
  }

  viewer() {
    return demoPort(location.search);
  }

  request(request: AppRequest) {
    window.asked.push(request);
    const devices = (change: (list: DeviceView[]) => DeviceView[]) =>
      this.emit(ready({ ...this.state, devices: change(this.state.devices) }));
    const change = (id: string, part: Partial<DeviceView>) =>
      devices((list) => list.map((d) => (d.id === id ? { ...d, ...part } : d)));
    switch (request.t) {
      case "begin_pairing":
        if (this.example.standard) return this.emit(NOT_ADMIN);
        this.left = 3;
        for (const event of [invite(this.codes++), { t: "plugged", phone: false } as const, ...(this.example.joining ?? [])]) this.emit(event);
        this.example.joining = undefined;
        return;
      case "pairing_number":
        if (this.quiet) return;
        return void setTimeout(() => {
          if (request.digits !== DIGITS) return this.emit(--this.left ? ask(this.left) : invite(this.codes++, "wrong_digits"));
          this.emit({ t: "pairing_confirm", name: NEW });
          // Aquí la persona acepta en Windows.
          setTimeout(() => joined(this.state.devices).forEach(this.emit), 3000);
        }, 60);
      case "forget":
        return devices((list) => list.filter((d) => d.id !== request.id));
      case "rename":
        return change(request.id, { name: request.name });
      case "set_settings":
        return this.emit(ready({ ...this.state, settings: request.settings }));
      case "set_language":
        return this.emit({ t: "language", chosen: request.language, now: request.language ?? WINDOWS });
      case "open_phone":
      case "close_phone": {
        const { id } = request, open = request.t === "open_phone", own: [number, number] = [innerWidth * devicePixelRatio, innerHeight * devicePixelRatio];
        const name = this.state.devices.find((d) => d.id === id)?.name ?? "";
        this.emit(viewing(open ? { number: ++this.views, id, name } : null, window.rooms?.[open ? "phone" : "home"] ?? own));
        return change(id, { viewed_from_pc: open, path: open ? "local" : null });
      }
      case "end_session":
        return change(request.id, { viewing_pc: false });
      case "send_files":
        return this.emit({ ...file, sent: 12_000_000 });
      case "cancel_file":
        return this.emit({ ...file, sent: 12_000_000, failed: true });
      case "cancel_power":
        return this.emit({ t: "power", countdown: null });
      case "restart_to_firmware":
        return this.emit({ t: "power", countdown: { action: "restart", seconds: 10, firmware: true } });
      case "diagnostics":
        return this.diagnose();
      case "test_video":
        this.testing = true;
        this.diagnose();
        return void setTimeout(() => {
          this.testing = false;
          this.diagnose();
        }, 3000);
      case "update":
        return this.obey(request.order);
      case "save_report":
        return void setTimeout(() => this.emit({ t: "report_saved", ok: true }), 200);
      case "prepare_by_cable":
      case "prepare_television":
      case "confirm_cable":
        if (this.example.standard) return [NOT_ADMIN, { t: "cable", ...LOST, help: say("Para unir un celular, entra en Windows con una cuenta de administrador.", "To pair a phone, sign in to Windows with an administrator account.") } as const].forEach(this.emit);
        return this.emit({ t: "cable", ...(request.t !== "confirm_cable" && this.example.cable ? this.example.cable : INSTALLING) });
      case "cancel_pairing":
      case "cancel_cable":
      case "open_licenses":
      case "open_optional_features":
        return;
    }
  }

  /** Las filas son las que manda el servicio. */
  private diagnose() {
    this.emit({
      t: "diagnostics",
      testing: this.testing,
      lines: say<[string, string][]>([
        ["Versión", "0.4.2"], ["Windows", "11 IoT Enterprise LTSC, compilación 26200"], ["Equipo", "PRIME Z690-P"], ["En marcha desde hace", "3 horas y 12 minutos"],
        ["Puerto", "UDP 47822; el habitual, 47820, lo tiene otro programa"], ["Puerto en el router", "abierto"], ["Punto de encuentro", "conectado"],
        ["Puede mostrar su pantalla", "sí, HEVC y H.264 hasta 120 cuadros por segundo"], ["Tarjeta gráfica", "NVIDIA GeForce RTX 3060"], ["Controlador de video", "32.0.15.9186"],
        ["Codificador en uso", "HEVC, directo de NVIDIA"], ["Prueba de video", this.testing ? "en marcha" : "24 de diciembre, 60 cuadros por segundo, 1,8 ms"],
        ["moto g60", "red local, Slipcast 0.4.0"], ["moto g60: red", "4,2 ms ida y vuelta, 0,0 % perdido, 20,0 Mbps"],
      ], [
        ["Version", "0.4.2"], ["Windows", "11 IoT Enterprise LTSC, build 26200"], ["Computer", "PRIME Z690-P"], ["Running for", "3 hours and 12 minutes"],
        ["Port", "UDP 47822; the usual one, 47820, is used by another program"], ["Router port", "open"], ["Meeting point", "connected"],
        ["Can show its screen", "yes, HEVC and H.264 up to 120 frames per second"], ["Graphics card", "NVIDIA GeForce RTX 3060"], ["Video driver", "32.0.15.9186"],
        ["Encoder in use", "HEVC, straight from NVIDIA"], ["Video test", this.testing ? "running" : "December 24, 60 frames per second, 1.8 ms"],
        ["moto g60", "local network, Slipcast 0.4.0"], ["moto g60: network", "4.2 ms round trip, 0.0% lost, 20.0 Mbps"],
      ]),
    });
  }

  private obey(order: UpdateOrder) {
    const now = (step: UpdateStep, extra: Partial<UpdateState> = {}) => this.emit({ t: "update", ...this.update, step, ...extra });
    switch (order) {
      case "check":
        now("checking");
        return void setTimeout(() => now("up_to_date", { checked_at_ms: Date.now(), problem: null }), 1200);
      case "install":
        return now({ downloading: { done: 0, total: BYTES } }, { version: "0.5.0", problem: null });
      case "cancel":
        return now("available");
      case "later":
        return now(this.update.step, { later: true });
      case "told":
        return now(this.update.step, { told: true });
    }
  }
}
