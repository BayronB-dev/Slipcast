import type {
  DeviceView, NoPicture, PairingProblem, PathKind, PhoneSound, PhoneState, PortProblem, PowerAction, SleepPlan, StepState, StreamEndReason, UiState, WakeStatus,
} from "./contract";
import { neverPrepared, type Situation } from "./scene";

const PATHS: Record<PathKind, string> = {
  local: "conexión directa en casa",
  direct: "conexión directa",
  relay: "conexión por relé, algo más lenta",
};

/** La línea que acompaña al nombre del celular. `standard`: con esta cuenta de Windows no se une ninguno. */
export function statusText(now: Situation, device: DeviceView | null, at: number, standard = false): string {
  if (now === "no_service") return "El servicio no responde. Se sigue intentando.";
  if (now === "connecting") return "Conectando con el servicio";
  if (!device && standard) return PAIRING.not_admin.help;
  if (!device) return "Necesitas un cable USB y la depuración por USB activada en el celular. Te decimos cómo, y Slipcast se instala solo en él.";
  switch (now) {
    case "outdated":
      if (device.outdated === "this") return "Su versión de Slipcast es más nueva. Actualiza este PC en Ajustes, Versión.";
      return `Su versión de Slipcast es antigua. ${standard ? "Para actualizarla, entra en Windows con una cuenta de administrador." : "Actualízala para volver a conectarlo."}`;
    case "interrupted":
      return "Se cortó. Volviendo a conectar";
    case "joined":
      return "Unidos";
    case "in_use":
      return device.viewed_from_pc
        ? "Está usando este PC y también lo estás viendo"
        : `Está usando este PC, ${PATHS[device.path ?? "direct"]}`;
    case "viewing":
      return `Lo estás viendo, ${PATHS[device.path ?? "direct"]}`;
    case "connected":
      return { local: "Conectado en casa", direct: "Conectado fuera de casa", relay: "Conectado por relé, algo más lento" }[
        device.path ?? "direct"
      ] + batteryText(device.phone);
    case "available":
      return `Disponible${batteryText(device.phone)}`;
    default:
      return device.last_seen_ms ? `Sin conexión desde ${momentText(device.last_seen_ms, at)}` : "Sin conexión";
  }
}

export function batteryText(phone: PhoneState | null): string {
  return phone ? `, batería ${phone.battery}\u00a0%${phone.charging ? " y cargando" : ""}` : "";
}

/** «las 22:40», «ayer a las 9:05» o «el 3 de marzo», según lo lejos que esté. */
export function momentText(ms: number, now: number): string {
  const date = new Date(ms);
  const hour = date.getHours();
  const clock = `${hour === 1 ? "la" : "las"} ${hour}:${String(date.getMinutes()).padStart(2, "0")}`;
  if (ms >= midnight(now)) return clock;
  if (ms >= midnight(now, 1)) return `ayer a ${clock}`;
  return `el ${date.toLocaleDateString("es", { day: "numeric", month: "long" })}`;
}

/** Lo mismo, cuando no basta con la hora: «hoy a las 22:40». */
export const dayText = (ms: number, now: number) => (ms >= midnight(now) ? "hoy a " : "") + momentText(ms, now);

export const isOlder = (one: string, other: string) => one.localeCompare(other, "en", { numeric: true }) < 0;

/** La primera que envía el sonido del celular. Una anterior ni contesta. */
const SOUND_SINCE = "0.4.2";

/** Por qué no se oye en este PC el celular que se está viendo. */
export function soundProblem(state: PhoneSound | null, version: string | null): { title: string; help?: string } | null {
  if (!state && version && isOlder(version, SOUND_SINCE)) return { title: "Para oírlo aquí, actualiza Slipcast en el celular", help: "Ábrelo en él y toca Actualizar." };
  if (state === "no_permission") return { title: "Para oírlo aquí falta un permiso", help: PERMISSIONS };
  if (state === "unavailable") return { title: "Este celular no deja oír su sonido desde aquí", help: "Seguirá sonando en él." };
  return null;
}

/** Dónde se arregla cualquier permiso que falte. */
export const PERMISSIONS = "Abre Slipcast en el celular y entra en Ajustes > Permisos.";

/** Cuándo empezó el día, o el de hace `ago` días. */
function midnight(now: number, ago = 0): number {
  const date = new Date(now);
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() - ago).getTime();
}

/** Quién está usando este PC, para el pie de la ventana. */
export function thisPcText(state: UiState): string {
  const users = state.devices.filter((d) => d.viewing_pc).map((d) => d.name);
  if (users.length) return `Este PC: lo usa ${listText(users)}`;
  if (!state.settings.allow_control) return "Este PC: solo se puede mirar";
  return reachableOutside(state) ? "Este PC: disponible en casa y fuera" : "Este PC: disponible solo en casa";
}

export function reachableOutside(state: UiState): boolean {
  return !state.settings.lan_only && (state.cloud_online || state.port_open === true);
}

export function listText(names: string[]): string {
  return new Intl.ListFormat("es", { type: "conjunction" }).format(names);
}

/** Qué le falta al celular para poder verlo y manejarlo, y cómo arreglarlo. */
export function phoneProblem(phone: PhoneState | null, standard = false): string | null {
  if (!phone || neverPrepared(phone)) return null;
  if (!phone.can_capture) return `Para ver este celular sin tocarlo, prepáralo por cable una vez${standard ? ", desde una cuenta de administrador" : ""}.`;
  if (!phone.can_control) return "Para manejar este celular desde el PC, abre Slipcast en él y entra en Ajustes > Permisos.";
  if (!phone.can_type) return "Para escribir en este celular desde el PC, abre Slipcast en él y entra en Ajustes > Permisos.";
  return null;
}

/** «Este PC se apagará en 8 segundos». */
export function powerText(action: PowerAction, seconds: number, firmware = false): string {
  const what = { shutdown: "apagará", restart: "reiniciará", suspend: "suspenderá", lock: "bloqueará" }[action];
  const when = seconds <= 0 ? "ahora" : `en ${seconds} ${seconds === 1 ? "segundo" : "segundos"}`;
  return `Este PC se ${what} ${when}${firmware ? " y abrirá el BIOS" : ""}`;
}

export interface Notice {
  title: string;
  help: string;
}

/** Por qué este PC no puede mostrar su pantalla, y qué se puede hacer. */
export function noPictureText(why: NoPicture): Notice | null {
  switch (why) {
    case "no_encoder":
    case "other_gpu":
      return { title: "Slipcast no puede mostrar la pantalla de este PC en el celular", help: "Sí puedes ver y manejar el celular desde aquí." };
    case "missing_component":
      return {
        title: "A este Windows le falta una pieza para mostrar su pantalla en el celular",
        help: "En Configuración, busca «Características opcionales», agrega «Media Feature Pack» y reinicia el PC.",
      };
    case "broken":
      return { title: "La pantalla de este PC no llega al celular", help: "Reinicia el PC." };
    case "no_screen":
      // Quien lee esto la tiene encendida.
      return null;
  }
}

/** Lo que cuenta una fila de Ajustes. Sin `state`, no hay nada que esté bien ni mal. */
export interface Fact {
  state?: StepState;
  help: string;
}

const PORT: Record<PortProblem, Fact> = {
  silent: { state: "failed", help: "Tu router no contestó. Activa en él la opción UPnP para conectar más rápido desde fuera." },
  shared: { help: "Tu proveedor de internet no deja abrirlo. No tienes que hacer nada: Slipcast busca otro camino, aunque con algunas redes puede no encontrarlo." },
  nested: { help: "Hay otro router delante del tuyo. Si no conecta desde fuera, conecta este PC a ese otro." },
  refused: { state: "failed", help: "Tu router no deja abrirlo. Revisa en él la opción UPnP." },
  taken: { state: "failed", help: "Los puertos que usa Slipcast están ocupados en tu router. Reinícialo." },
  offline: { state: "failed", help: "Tu router no tiene internet ahora." },
};

export function portText({ port_open, port_problem }: UiState): Fact {
  if (port_open === null) return { state: "pending", help: "Comprobando si está abierto." };
  return port_open ? { state: "done", help: "Abierto. La conexión desde fuera es directa." } : PORT[port_problem ?? "silent"];
}

export function cloudText({ cloud_online, cloud_refused }: UiState): Fact {
  if (cloud_online) return { state: "done", help: "Conectado. Ayuda a que tus equipos se encuentren fuera de casa y no ve lo que envías." };
  if (cloud_refused === "closed") return { state: "failed", help: "Hoy no admite más conexiones. Se vuelve a intentar solo. En tu red todo funciona." };
  if (cloud_refused === "blocked") return { state: "failed", help: "Este PC no puede usarlo. En tu red todo funciona." };
  return { state: "failed", help: "Sin conexión. Se sigue intentando." };
}

/** Cuánto tarda en dormirse solo: «a los 15 minutos». */
export function sleepText(seconds: number): string {
  const minutes = Math.max(1, Math.round(seconds / 60)), hours = minutes / 60;
  if (minutes === 1) return "al minuto";
  if (hours === 1) return "a la hora";
  return Number.isInteger(hours) ? `a las ${hours} horas` : `a los ${minutes} minutos`;
}

/** Qué cambia en este PC «Mantener este PC disponible». */
export function availableText({ after_s, battery }: SleepPlan): string {
  if (after_s === null) return "Este PC no se duerme solo, así que no hace falta.";
  return battery ? "Enchufado y con la tapa abierta, no se dormirá solo. La pantalla sí se apaga."
    : "No se dormirá solo. La pantalla sí se apaga. Gasta algo más de luz.";
}

/** Por qué no se unió un celular y qué hacer, mientras se siga atendiendo. */
const PAIRING: Record<PairingProblem, Notice> = {
  expired: { title: "Nadie lo aceptó a tiempo", help: "Si es tu celular, empieza otra vez en él y acepta el aviso de Windows en cuanto salga." },
  no_answer: { title: "El celular dejó de responder", help: "Comprueba que siga en la misma red que este PC y empieza otra vez en él." },
  declined: { title: "En Windows se contestó que no", help: "Si fue sin querer, empieza otra vez en el celular y pulsa Sí." },
  wrong_digits: { title: "El número no coincidió", help: "Se acabaron los tres intentos. Empieza otra vez en el celular: te dará otro número." },
  unattended: { title: "Windows no pudo preguntarte", help: "La sesión de este PC estaba bloqueada o sin nadie. Ábrela y empieza otra vez en el celular." },
  reused: { title: "Dos celulares usaron el mismo código", help: "No entró ninguno, porque no se sabe cuál es el tuyo. Lee el código nuevo y cuida que nadie más lo vea." },
  too_many_attempts: { title: "Hubo demasiados intentos", help: "Por seguridad, este PC dejó de atender." },
  not_admin: { title: "Hace falta un administrador", help: "Para unir un celular, entra en Windows con una cuenta de administrador. Después podrás usarlo también en esta." },
};

/** `closed`: además ya no se atiende a nadie, y para seguir hace falta otro código. Sin motivo, es que se abrió en otra ventana. */
export function pairingText(why: PairingProblem | null, closed: boolean): Notice {
  if (!why) return { title: "Se está uniendo en otra ventana", help: "Pide otro código para seguir en esta." };
  const { title, help } = PAIRING[why], another = "Pide otro código para seguir.";
  // En esta cuenta otro código tampoco serviría.
  if (!closed || why === "not_admin") return { title, help };
  // Sin que nadie lo intente, se cierra a los diez minutos.
  if (why === "expired") return { title: "Se acabó el tiempo", help: another };
  return { title, help: why === "too_many_attempts" ? `${help} ${another}` : another };
}

/** El número que se escribió no era el del celular. */
export function wrongNumberText(left: number): string {
  return `No coincide. ${left === 1 ? "Te queda 1 intento" : `Te quedan ${left} intentos`}.`;
}

export function noAnswerText(name: string): Notice {
  return { title: `${name} no responde`, help: "Comprueba que esté encendido, con internet y con Slipcast instalado." };
}

/**
 * Por qué dejó de verse el celular y qué hacer. `seen`: si llegó a verse. `asking`: si
 * contestó, pero le faltaba el permiso para compartir la pantalla.
 */
export function endedText(reason: StreamEndReason, name: string, seen: boolean, asking = false): Notice {
  switch (reason) {
    case "requested":
      return { title: `Dejaste de ver ${name}`, help: "Puedes volver cuando quieras." };
    case "stopped_locally":
      return { title: `${name} dejó de compartir su pantalla`, help: "La detuvieron en el celular, o Android la cortó al bloquearse." };
    case "permission_missing":
      return { title: `A ${name} le falta un permiso`, help: "Abre Slipcast en el celular: ahí se indica cuál es y cómo darlo." };
    case "failed":
      if (!seen && asking) {
        return { title: `Falta tu permiso en ${name}`, help: "Acepta en el celular el aviso para compartir la pantalla y vuelve a intentarlo." };
      }
      if (!seen) return noAnswerText(name);
      return { title: `${name} no pudo mostrar su pantalla`, help: "Vuelve a intentarlo. Si se repite, cierra y abre Slipcast en el celular." };
  }
}

/** Lo que le falta a Windows para que este PC se pueda encender por la red, y cómo arreglarlo. */
export function wakeMissing(wake: WakeStatus): Notice[] {
  const missing: Notice[] = [];
  if (!wake.wired) {
    missing.push({
      title: "Este PC no está conectado por cable de red",
      help: "Apagado, el Wi-Fi no recibe la orden. Conéctalo al router con un cable.",
    });
  } else {
    // Sin cable, lo que se sabe es de la tarjeta Wi-Fi, que no sirve para esto.
    if (wake.armed === "no") {
      missing.push({
        title: "La tarjeta de red no puede encender el PC",
        help: "En el Administrador de dispositivos, abre la tarjeta de red y, en Administración de energía, permite que reactive el equipo.",
      });
    }
    if (wake.from_shutdown === "no") {
      const [name, value] = wake.shutdown_option ?? [];
      missing.push({
        title: "La tarjeta de red no atiende con el PC apagado",
        help: name ? `En el Administrador de dispositivos, abre la tarjeta de red y, en Opciones avanzadas, pon «${name}» en «${value}».`
          : "Su controlador no deja cambiarlo. Instala el de la página del fabricante de tu PC y vuelve a mirar aquí.",
      });
    }
  }
  if (!wake.fast_startup_off) {
    missing.push({
      title: "El inicio rápido de Windows está activado",
      help: "Con él, el PC no se apaga del todo. Desactívalo en Panel de control > Opciones de energía > Elegir el comportamiento de los botones.",
    });
  }
  return missing;
}

/** Si este PC se puede encender por la red, hasta donde Windows lo sabe. */
export function wakeSummary(wake: WakeStatus): Notice {
  const missing = wakeMissing(wake).length;
  if (!missing && (wake.armed === "unknown" || wake.from_shutdown === "unknown")) {
    return {
      title: "Quizá este PC se pueda encender por la red",
      help: "Windows no lo dice todo. Sigue los pasos del BIOS y pruébalo: apágalo y pulsa Despertar en tu celular, en el Wi-Fi de casa.",
    };
  }
  if (!missing) {
    return {
      title: "Windows deja encender este PC por la red",
      // Windows no ve el BIOS: decir que falta seguiría ahí después de haberlo ajustado.
      help: "Lo demás depende del BIOS, que se ajusta una sola vez. Con eso, tu celular puede encenderlo desde el Wi-Fi de casa.",
    };
  }
  return {
    title: "Este PC todavía no se puede encender por la red",
    help: missing === 1 ? "Falta arreglar una cosa." : `Falta arreglar ${missing} cosas.`,
  };
}

/** Quién puede encender este PC cuando no hay nadie en casa. */
export function helpersText(all: DeviceView[], at: number): string {
  if (!all.length) return "Con este PC apagado, lo enciende otro equipo que se quede en casa: un televisor o un celular viejo.";
  const online = all.filter((d) => d.online).map((d) => d.name);
  if (online.length) return `${listText(online)} ${online.length === 1 ? "está en línea y puede" : "están en línea y pueden"} encenderlo.`;
  const last = all.toSorted((a, b) => b.last_seen_ms - a.last_seen_ms)[0];
  const since = last.last_seen_ms ? ` desde ${momentText(last.last_seen_ms, at)}` : "";
  return `${last.name} no está en línea${since}. Revisa que tenga corriente y red.`;
}

/** La línea que acompaña al nombre de un ayudante. */
export function helperText(helper: DeviceView, at: number): string {
  const now = helper.online ? "En línea" : statusText("offline", helper, at);
  return `${now}. Enciende este PC cuando estás fuera de casa.`;
}

/** Lo que falla en la dirección que se copió del televisor; `null` si se puede probar. */
export function addressProblem(text: string): string | null {
  const [, ip, port] = /^(\d{1,3}(?:\.\d{1,3}){3})(?::(\d*))?$/.exec(text.replace(/\s/g, "")) ?? [];
  const parts = ip?.split(".").map(Number) ?? [];
  if (!ip || parts.some((part) => part > 255)) return "La dirección son cuatro números separados por puntos, y otro después de dos puntos.";
  if (!port) return "Faltan los números que van después de los dos puntos.";
  const [a, b] = parts;
  const home = a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254);
  return home && +port > 0 && +port < 65536 ? null : "Esa no es la dirección de un televisor de casa. Cópiala otra vez.";
}

export const isCode = (text: string) => /^\d{6}$/.test(text.replace(/\s/g, ""));

export function macText(mac: number[] | null): string {
  return mac ? mac.map((b) => b.toString(16).padStart(2, "0").toUpperCase()).join(":") : "";
}

/** «3,4 MB». */
export function sizeText(bytes: number): string {
  const units = ["bytes", "KB", "MB", "GB"];
  let unit = 0;
  while (bytes >= 1000 && unit < units.length - 1) {
    bytes /= 1000;
    unit++;
  }
  return `${bytes.toLocaleString("es", { maximumFractionDigits: unit > 1 && bytes < 100 ? 1 : 0 })} ${units[unit]}`;
}
