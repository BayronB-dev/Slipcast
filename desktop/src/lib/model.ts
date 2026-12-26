import type {
  AppEvent, AppRequest, CableStatus, CableStep, DeviceId, DeviceView, FileProgress, PairingProblem, PowerAction, ServiceStatus,
  StepState, UiState, UpdateState, Viewing,
} from "./contract";
import { say } from "./language.svelte";

/** Todo lo que sabe la ventana. */
export interface Model {
  /** El celular que se ve en ella, o ninguno. */
  viewing: Viewing | null;
  service: ServiceStatus;
  state: UiState | null;
  /** Esta cuenta de Windows no es de administrador: con ella no se une ninguno. */
  standard: boolean;
  /** El código que vale ahora. Se renueva solo, y sigue valiendo mientras alguien se une: conviene dejarlo a la vista. */
  invite: string | null;
  /** El celular que se está uniendo, y lo que le falta. */
  joining: Joining | null;
  /** Por qué no se unió el último que lo intentó, o por qué se dejó de atender. Se borra cuando lo intenta otro. */
  problem: PairingProblem | null;
  /** Hay un celular enchufado: se le puede ofrecer el cable. */
  plugged: boolean;
  /** Nombre del último dispositivo que se unió, hasta que se muestra otra cosa. */
  paired: string | null;
  files: FileProgress[];
  power: { action: PowerAction; endsAt: number; firmware: boolean } | null;
  diagnostics: [string, string][] | null;
  /** La prueba de video está en marcha: lo cuenta el servicio con el diagnóstico. */
  testing: boolean;
  /** El informe acaba de quedar guardado. */
  saved: boolean;
  error: string | null;
  cable: CableStatus | null;
  update: UpdateState;
  /** Se estaba poniendo la versión nueva y no se pudo seguir. El problema es de eso, y no de la búsqueda de cada día. */
  stopped: boolean;
}

export type Joining =
  /**
   * Hay que escribir las seis cifras que enseña. `left`: intentos que quedan, de tres. `checking`: ya se enviaron
   * y falta que conteste.
   */
  | { step: "number"; name: string; left: number; checking: boolean }
  /** Falta aceptar el aviso de Windows. */
  | { step: "accept"; name: string };

export const initialModel: Model = {
  viewing: null,
  service: "connecting",
  state: null,
  standard: false,
  invite: null,
  joining: null,
  problem: null,
  plugged: false,
  paired: null,
  files: [],
  power: null,
  diagnostics: null,
  testing: false,
  saved: false,
  error: null,
  cable: null,
  update: { step: "unknown", version: null, news: [], checked_at_ms: null, problem: null, told: false, later: false, news_en: [] },
  stopped: false,
};

export function reduce(model: Model, event: AppEvent, now: number): Model {
  switch (event.t) {
    case "snapshot":
      return {
        ...model,
        service: event.service,
        state: event.state ?? model.state,
        standard: !!event.standard,
        // Lo pedido a un servicio que se fue ya no llegará.
        ...(event.service === "ready" ? {} : { invite: null, joining: null, power: null, diagnostics: null, testing: false, files: model.files.filter(isOver) }),
      };
    case "invite":
      return {
        ...model,
        invite: event.text,
        paired: null,
        // Que cambie el código no interrumpe a quien se está uniendo, salvo que además diga que ya terminó.
        ...(event.ended && { joining: null, problem: event.ended }),
      };
    case "pairing_ask":
      return { ...model, joining: { step: "number", name: event.name, left: event.left, checking: false }, problem: null };
    case "pairing_confirm":
      return { ...model, joining: { step: "accept", name: event.name }, problem: null };
    case "pairing_ended":
      return { ...model, invite: null, joining: null, paired: event.paired, problem: event.reason ?? null };
    case "plugged":
      return { ...model, plugged: event.phone };
    // Son órdenes para la ventana, no algo que saber.
    case "language":
    case "show_pairing":
      return model;
    case "viewing": {
      const before = model.viewing, { state } = model;
      // Solo cuenta hacia qué tamaño va la ventana: el celular y su canal son los mismos.
      if (before?.number === event.phone?.number) return model;
      // El que se deja de ver ya no se está viendo: el servicio tarda un momento en contarlo, y el inicio llegaría diciendo que sí.
      const left = !!before && before.id !== event.phone?.id;
      return {
        ...model,
        viewing: event.phone,
        state: left && state ? { ...state, devices: state.devices.map((d) => (d.id === before.id ? { ...d, viewed_from_pc: false } : d)) } : state,
      };
    }
    case "update": {
      const { t: _, ...update } = event;
      const stopped = !!update.problem && !isUnderWay(update) && (isUnderWay(model.update) || model.stopped);
      return { ...model, update, stopped };
    }
    case "report_saved":
      return { ...model, saved: event.ok, error: event.ok ? model.error : say("No se pudo guardar. Elige otra carpeta.", "Couldn't save it. Choose another folder.") };
    case "file": {
      const { t: _, ...file } = event, at = model.files.findIndex((f) => f.transfer === file.transfer);
      // Mientras avanza se queda en su sitio: con dos a la vez, si no, se turnarían varias veces por segundo.
      const files = at < 0 || isOver(file) ? [...model.files.filter((f) => f.transfer !== file.transfer), file] : model.files.with(at, file);
      return { ...model, files };
    }
    case "power": {
      const { countdown } = event;
      return {
        ...model,
        power: countdown && { action: countdown.action, endsAt: now + countdown.seconds * 1000, firmware: countdown.firmware },
      };
    }
    case "diagnostics":
      return { ...model, diagnostics: event.lines, testing: event.testing };
    case "error":
      return { ...model, error: event.text };
    case "cable": {
      const { t: _, ...cable } = event;
      return { ...model, cable };
    }
  }
}

/**
 * Lo que se pidió, dado ya por hecho: se ve al instante y dos cambios seguidos no se pisan.
 * Si el servicio decide otra cosa, su próximo estado lo corrige.
 */
export function anticipate(model: Model, request: AppRequest): Model {
  const { state, joining } = model;
  if (request.t === "begin_pairing") return { ...model, invite: null, joining: null, problem: null, paired: null };
  if (request.t === "pairing_number") {
    return joining?.step === "number" ? { ...model, joining: { ...joining, checking: true } } : model;
  }
  if (request.t === "cancel_file") {
    return { ...model, files: model.files.filter((f) => f.transfer !== request.transfer) };
  }
  // Lo que se dijo de un intento anterior ya no vale.
  if (request.t === "prepare_by_cable" || request.t === "prepare_television") return { ...model, cable: null, problem: null, error: null };
  // Las demás órdenes las tiene que contar el servicio, que puede no hacerles caso.
  if (request.t === "update" && (request.order === "later" || request.order === "told")) {
    return { ...model, update: { ...model.update, [request.order]: true } };
  }
  if (!state) return model;
  switch (request.t) {
    case "set_settings":
      return { ...model, state: { ...state, settings: request.settings } };
    case "rename":
      return {
        ...model,
        state: { ...state, devices: state.devices.map((d) => (d.id === request.id ? { ...d, name: request.name } : d)) },
      };
    case "forget":
      return { ...model, state: { ...state, devices: state.devices.filter((d) => d.id !== request.id) } };
    default:
      return model;
  }
}

/** Se está descargando o poniendo, o espera su turno. */
function isUnderWay({ step }: UpdateState): boolean {
  return typeof step === "object" || step === "installing";
}

/** Hasta que llega el resultado. */
export function isTesting({ testing }: Model): boolean {
  return testing;
}

/** Hay que contar que este PC se duerme solo: hay un celular que ya no podrá entrar, y todavía no se ha dicho. */
export function sleepsAlone(state: UiState): boolean {
  const { wake, settings } = state;
  return wake.sleep.after_s !== null && !settings.keep_available && !settings.sleep_told && phones(state).length > 0;
}

export function isOver(file: FileProgress): boolean {
  return file.failed || file.sent >= file.size;
}

/** De cuál se cuenta algo, que solo hay sitio para uno: el que esté en camino, y el mismo hasta que termine. Sin ninguno, el último que terminó. */
export function pickFile(files: FileProgress[]): FileProgress | undefined {
  return files.find((f) => !isOver(f)) ?? files.at(-1);
}

/** Los que se pueden ver y manejar: el ayudante de encendido no tiene pantalla que mostrar. */
export function phones(state: UiState | null): DeviceView[] {
  return state?.devices.filter((d) => d.kind === "phone") ?? [];
}

/** Los que se quedan en casa para encender este PC. */
export function helpers(state: UiState | null): DeviceView[] {
  return state?.devices.filter((d) => d.kind === "watcher") ?? [];
}

const START: [CableStep, StepState][] = [["find", "active"], ["install", "pending"], ["grant", "pending"], ["pair", "pending"]];

/** Cómo va una preparación, por cable o por la red. */
export function preparation(cable: CableStatus | null) {
  const steps = cable?.steps.length ? cable.steps : START;
  const is = (step: CableStep, state: StepState) => steps.some((s) => s[0] === step && s[1] === state);
  const failed = steps.some(([, state]) => state === "failed");
  return {
    steps,
    failed,
    /** Ni siquiera se llegó a él. */
    notFound: is("find", "failed"),
    found: is("find", "done"),
    paired: is("pair", "done"),
    finished: !!cable?.finished && !failed,
  };
}

/** El que se muestra: el elegido si sigue ahí; si no, el que esté en uso, en línea o visto más tarde. */
export function pickDevice(state: UiState | null, chosen: DeviceId | null): DeviceView | null {
  const all = phones(state);
  const rank = (d: DeviceView) => (d.viewing_pc ? 4 : 0) + (d.viewed_from_pc ? 2 : 0) + (d.online ? 1 : 0);
  return (
    all.find((d) => d.id === chosen) ??
    all.toSorted((a, b) => rank(b) - rank(a) || b.last_seen_ms - a.last_seen_ms)[0] ??
    null
  );
}
