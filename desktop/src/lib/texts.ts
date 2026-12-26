import type {
  DeviceView, NoPicture, PairingProblem, PathKind, PhoneSound, PhoneState, PortProblem, PowerAction, SleepPlan, StepState, StreamEndReason, UiState, WakeStatus,
} from "./contract";
import { language, say } from "./language.svelte";
import { neverPrepared, type Situation } from "./scene";

// Las tablas son funciones, y no constantes: una constante se quedaría con el idioma del principio.

const paths = (): Record<PathKind, string> => ({
  local: say("conexión directa en casa", "direct connection at home"),
  direct: say("conexión directa", "direct connection"),
  relay: say("conexión por relé, algo más lenta", "relayed connection, a bit slower"),
});

/** La línea que acompaña al nombre del celular. `standard`: con esta cuenta de Windows no se une ninguno. */
export function statusText(now: Situation, device: DeviceView | null, at: number, standard = false): string {
  if (now === "no_service") return say("El servicio no responde. Se sigue intentando.", "The service isn't responding. Still trying.");
  if (now === "connecting") return say("Conectando con el servicio", "Connecting to the service");
  if (!device && standard) return pairing().not_admin.help;
  if (!device) {
    return say(
      "Escanea un código con el celular para descargar Slipcast en él y unirlo a este PC. No necesitas cable.",
      "Scan a code with your phone to download Slipcast on it and pair it with this PC. No cable needed.",
    );
  }
  switch (now) {
    case "outdated":
      if (device.outdated === "this") {
        return say("Su versión de Slipcast es más nueva. Actualiza este PC en Ajustes, Versión.", "Its version of Slipcast is newer. Update this PC in Settings, Version.");
      }
      return standard
        ? say("Su versión de Slipcast es antigua. Para actualizarla, entra en Windows con una cuenta de administrador.",
          "Its version of Slipcast is out of date. To update it, sign in to Windows with an administrator account.")
        : say("Su versión de Slipcast es antigua. Actualízala para volver a conectarlo.", "Its version of Slipcast is out of date. Update it to reconnect.");
    case "interrupted":
      return say("Se cortó. Volviendo a conectar", "Connection lost. Reconnecting");
    case "joined":
      return say("Unidos", "Paired");
    case "in_use": {
      const path = paths()[device.path ?? "direct"];
      return device.viewed_from_pc
        ? say("Está usando este PC y también lo estás viendo", "Using this PC, and you're viewing it too")
        : say(`Está usando este PC, ${path}`, `Using this PC, ${path}`);
    }
    case "viewing": {
      const path = paths()[device.path ?? "direct"];
      return say(`Lo estás viendo, ${path}`, `You're viewing it, ${path}`);
    }
    case "connected":
      return {
        local: say("Conectado en casa", "Connected at home"),
        direct: say("Conectado fuera de casa", "Connected away from home"),
        relay: say("Conectado por relé, algo más lento", "Connected through a relay, a bit slower"),
      }[device.path ?? "direct"] + batteryText(device.phone);
    case "available":
      return say("Disponible", "Available") + batteryText(device.phone);
    default: {
      if (!device.last_seen_ms) return say("Sin conexión", "Offline");
      const since = momentText(device.last_seen_ms, at);
      return say(`Sin conexión desde ${since}`, `Offline since ${since}`);
    }
  }
}

export function batteryText(phone: PhoneState | null): string {
  if (!phone) return "";
  const { battery, charging } = phone;
  return say(`, batería ${battery}\u00a0%${charging ? " y cargando" : ""}`, `, battery ${battery}%${charging ? " and charging" : ""}`);
}

/** «las 22:40», «ayer a las 9:05» o «el 3 de marzo», según lo lejos que esté. En inglés, «10:40 PM» o «March 3». */
export function momentText(ms: number, now: number): string {
  const date = new Date(ms), hour = date.getHours(), minutes = String(date.getMinutes()).padStart(2, "0");
  const clock = say(`${hour === 1 ? "la" : "las"} ${hour}:${minutes}`, `${hour % 12 || 12}:${minutes}\u00a0${hour < 12 ? "AM" : "PM"}`);
  if (ms >= midnight(now)) return clock;
  if (ms >= midnight(now, 1)) return say(`ayer a ${clock}`, `yesterday at ${clock}`);
  const day = date.toLocaleDateString(language(), { day: "numeric", month: "long" });
  return say(`el ${day}`, day);
}

/** Lo mismo, cuando no basta con la hora: «hoy a las 22:40». */
export function dayText(ms: number, now: number): string {
  const moment = momentText(ms, now);
  if (ms >= midnight(now)) return say(`hoy a ${moment}`, `today at ${moment}`);
  return ms >= midnight(now, 1) ? moment : say(moment, `on ${moment}`);
}

export const isOlder = (one: string, other: string) => one.localeCompare(other, "en", { numeric: true }) < 0;

/** La primera que envía el sonido del celular. Una anterior ni contesta. */
const SOUND_SINCE = "0.4.2";

/** Por qué no se oye en este PC el celular que se está viendo. */
export function soundProblem(state: PhoneSound | null, version: string | null): { title: string; help?: string } | null {
  if (!state && version && isOlder(version, SOUND_SINCE)) {
    return {
      title: say("Para oírlo aquí, actualiza Slipcast en el celular", "To hear it here, update Slipcast on the phone"),
      help: say("Ábrelo en él y toca Actualizar.", "Open it there and tap Update."),
    };
  }
  if (state === "no_permission") return { title: say("Para oírlo aquí falta un permiso", "To hear it here, a permission is missing"), help: permissionsText() };
  if (state === "unavailable") {
    return {
      title: say("Este celular no deja oír su sonido desde aquí", "This phone doesn't let you hear its sound from here"),
      help: say("Seguirá sonando en él.", "It will keep playing on the phone."),
    };
  }
  return null;
}

/** Dónde se arregla cualquier permiso que falte. */
export const permissionsText = () => say("Abre Slipcast en el celular y entra en Ajustes > Permisos.", "Open Slipcast on the phone and go to Settings > Permissions.");

/** Cuándo empezó el día, o el de hace `ago` días. */
function midnight(now: number, ago = 0): number {
  const date = new Date(now);
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() - ago).getTime();
}

/** Quién está usando este PC, para el pie de la ventana. */
export function thisPcText(state: UiState): string {
  const users = state.devices.filter((d) => d.viewing_pc).map((d) => d.name);
  if (users.length) return say(`Este PC: lo usa ${listText(users)}`, `This PC: in use by ${listText(users)}`);
  if (!state.settings.allow_control) return say("Este PC: solo se puede mirar", "This PC: view only");
  return reachableOutside(state)
    ? say("Este PC: disponible en casa y fuera", "This PC: available at home and away")
    : say("Este PC: disponible solo en casa", "This PC: available only at home");
}

export function reachableOutside(state: UiState): boolean {
  return !state.settings.lan_only && (state.cloud_online || state.port_open === true);
}

export function listText(names: string[]): string {
  return new Intl.ListFormat(language(), { type: "conjunction" }).format(names);
}

/** Qué le falta al celular para poder verlo y manejarlo, y cómo arreglarlo. */
export function phoneProblem(phone: PhoneState | null, standard = false): string | null {
  if (!phone || neverPrepared(phone)) return null;
  if (!phone.can_capture) {
    return say(
      `Para ver este celular sin tocarlo, prepáralo por cable una vez${standard ? ", desde una cuenta de administrador" : ""}.`,
      `To view this phone without touching it, set it up with a cable once${standard ? ", from an administrator account" : ""}.`,
    );
  }
  if (!phone.can_control) {
    return say(
      "Para manejar este celular desde el PC, abre Slipcast en él y entra en Ajustes > Permisos.",
      "To control this phone from the PC, open Slipcast on it and go to Settings > Permissions.",
    );
  }
  if (!phone.can_type) {
    return say(
      "Para escribir en este celular desde el PC, abre Slipcast en él y entra en Ajustes > Permisos.",
      "To type on this phone from the PC, open Slipcast on it and go to Settings > Permissions.",
    );
  }
  return null;
}

/** «Este PC se apagará en 8 segundos». */
export function powerText(action: PowerAction, seconds: number, firmware = false): string {
  const what = {
    shutdown: say("apagará", "shut down"), restart: say("reiniciará", "restart"), suspend: say("suspenderá", "go to sleep"), lock: say("bloqueará", "lock"),
  }[action];
  const when = seconds <= 0 ? say("ahora", "now")
    : say(`en ${seconds} ${seconds === 1 ? "segundo" : "segundos"}`, `in ${seconds} ${seconds === 1 ? "second" : "seconds"}`);
  return say(`Este PC se ${what} ${when}${firmware ? " y abrirá el BIOS" : ""}`, `This PC will ${what} ${when}${firmware ? " and open the BIOS" : ""}`);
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
      return {
        title: say("Slipcast no puede mostrar la pantalla de este PC en el celular", "Slipcast can't show this PC's screen on the phone"),
        help: say("Sí puedes ver y manejar el celular desde aquí.", "You can still view and control the phone from here."),
      };
    case "missing_component":
      return {
        title: say("A este Windows le falta una pieza para mostrar su pantalla en el celular", "This Windows is missing a component needed to show its screen on the phone"),
        help: say(
          "En Configuración, busca «Características opcionales», agrega «Media Feature Pack» y reinicia el PC.",
          "In Settings, search for “Optional features”, add “Media Feature Pack”, and restart the PC.",
        ),
      };
    case "broken":
      return { title: say("La pantalla de este PC no llega al celular", "This PC's screen isn't reaching the phone"), help: say("Reinicia el PC.", "Restart the PC.") };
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

const ports = (): Record<PortProblem, Fact> => ({
  silent: {
    state: "failed",
    help: say("Tu router no contestó. Activa en él la opción UPnP para conectar más rápido desde fuera.", "Your router didn't answer. Turn on its UPnP option to connect faster from away."),
  },
  shared: {
    help: say(
      "Tu proveedor de internet no deja abrirlo. No tienes que hacer nada: Slipcast busca otro camino, aunque con algunas redes puede no encontrarlo.",
      "Your internet provider doesn't allow opening it. You don't have to do anything: Slipcast looks for another way, though on some networks it may not find one.",
    ),
  },
  nested: {
    help: say("Hay otro router delante del tuyo. Si no conecta desde fuera, conecta este PC a ese otro.", "There's another router in front of yours. If you can't connect from away, connect this PC to that one."),
  },
  refused: { state: "failed", help: say("Tu router no deja abrirlo. Revisa en él la opción UPnP.", "Your router doesn't allow opening it. Check its UPnP option.") },
  taken: { state: "failed", help: say("Los puertos que usa Slipcast están ocupados en tu router. Reinícialo.", "The ports Slipcast uses are taken on your router. Restart it.") },
  offline: { state: "failed", help: say("Tu router no tiene internet ahora.", "Your router has no internet right now.") },
});

export function portText({ port_open, port_problem }: UiState): Fact {
  if (port_open === null) return { state: "pending", help: say("Comprobando si está abierto.", "Checking whether it's open.") };
  return port_open ? { state: "done", help: say("Abierto. La conexión desde fuera es directa.", "Open. Connections from away are direct.") } : ports()[port_problem ?? "silent"];
}

export function cloudText({ cloud_online, cloud_refused }: UiState): Fact {
  if (cloud_online) {
    return {
      state: "done",
      help: say(
        "Conectado. Ayuda a que tus equipos se encuentren fuera de casa y no ve lo que envías.",
        "Connected. It helps your devices find each other away from home and can't see what you send.",
      ),
    };
  }
  if (cloud_refused === "closed") {
    return {
      state: "failed",
      help: say(
        "Hoy no admite más conexiones. Se vuelve a intentar solo. En tu red todo funciona.",
        "It isn't taking more connections today. Slipcast will try again on its own. Everything works on your network.",
      ),
    };
  }
  if (cloud_refused === "blocked") return { state: "failed", help: say("Este PC no puede usarlo. En tu red todo funciona.", "This PC can't use it. Everything works on your network.") };
  return { state: "failed", help: say("Sin conexión. Se sigue intentando.", "No connection. Still trying.") };
}

/** Cuánto tarda en dormirse solo: «a los 15 minutos». */
export function sleepText(seconds: number): string {
  const minutes = Math.max(1, Math.round(seconds / 60)), hours = minutes / 60;
  if (minutes === 1) return say("al minuto", "after 1 minute");
  if (hours === 1) return say("a la hora", "after 1 hour");
  return Number.isInteger(hours) ? say(`a las ${hours} horas`, `after ${hours} hours`) : say(`a los ${minutes} minutos`, `after ${minutes} minutes`);
}

/** Qué cambia en este PC «Mantener este PC disponible». */
export function availableText({ after_s, battery }: SleepPlan): string {
  if (after_s === null) return say("Este PC no se duerme solo, así que no hace falta.", "This PC doesn't go to sleep on its own, so there's no need.");
  return battery
    ? say("Enchufado y con la tapa abierta, no se dormirá solo. La pantalla sí se apaga.", "Plugged in with the lid open, it won't go to sleep on its own. The screen still turns off.")
    : say("No se dormirá solo. La pantalla sí se apaga. Gasta algo más de luz.", "It won't go to sleep on its own. The screen still turns off. Uses a little more power.");
}

/** Por qué no se unió un celular y qué hacer, mientras se siga atendiendo. */
const pairing = (): Record<PairingProblem, Notice> => ({
  expired: {
    title: say("Nadie lo aceptó a tiempo", "No one accepted it in time"),
    help: say(
      "Si es tu celular, empieza otra vez en él y acepta el aviso de Windows en cuanto salga.",
      "If it's your phone, start again on it and accept the Windows message as soon as it appears.",
    ),
  },
  no_answer: {
    title: say("El celular dejó de responder", "The phone stopped responding"),
    help: say("Comprueba que siga en la misma red que este PC y empieza otra vez en él.", "Make sure it's still on the same network as this PC and start again on it."),
  },
  declined: {
    title: say("En Windows se contestó que no", "Someone answered No to the Windows message"),
    help: say("Si fue sin querer, empieza otra vez en el celular y pulsa Sí.", "If that was by mistake, start again on the phone and click Yes."),
  },
  wrong_digits: {
    title: say("El número no coincidió", "The number didn't match"),
    help: say("Se acabaron los tres intentos. Empieza otra vez en el celular: te dará otro número.", "You're out of attempts. Start again on the phone: it will give you a new number."),
  },
  unattended: {
    title: say("Windows no pudo preguntarte", "Windows couldn't ask you"),
    help: say("La sesión de este PC estaba bloqueada o sin nadie. Ábrela y empieza otra vez en el celular.", "This PC was locked or no one was signed in. Unlock it and start again on the phone."),
  },
  reused: {
    title: say("Dos celulares usaron el mismo código", "Two phones used the same code"),
    help: say(
      "No entró ninguno, porque no se sabe cuál es el tuyo. Lee el código nuevo y cuida que nadie más lo vea.",
      "Neither was paired, because there's no telling which one is yours. Scan the new code and make sure no one else sees it.",
    ),
  },
  too_many_attempts: {
    title: say("Hubo demasiados intentos", "Too many attempts"),
    help: say("Por seguridad, este PC dejó de atender.", "For safety, this PC stopped accepting phones."),
  },
  not_admin: {
    title: say("Hace falta un administrador", "An administrator is needed"),
    help: say(
      "Para unir un celular, entra en Windows con una cuenta de administrador. Después podrás usarlo también en esta.",
      "To pair a phone, sign in to Windows with an administrator account. After that, you can use it from this one too.",
    ),
  },
});

/** `closed`: además ya no se atiende a nadie, y para seguir hace falta otro código. Sin motivo, es que se abrió en otra ventana. */
export function pairingText(why: PairingProblem | null, closed: boolean): Notice {
  if (!why) return { title: say("Se está uniendo en otra ventana", "Pairing in another window"), help: say("Pide otro código para seguir en esta.", "Get a new code to continue in this one.") };
  const { title, help } = pairing()[why], another = say("Pide otro código para seguir.", "Get a new code to continue.");
  // En esta cuenta otro código tampoco serviría.
  if (!closed || why === "not_admin") return { title, help };
  // Sin que nadie lo intente, se cierra a los diez minutos.
  if (why === "expired") return { title: say("Se acabó el tiempo", "Time ran out"), help: another };
  return { title, help: why === "too_many_attempts" ? `${help} ${another}` : another };
}

/** El número que se escribió no era el del celular. */
export function wrongNumberText(left: number): string {
  return left === 1 ? say("No coincide. Te queda 1 intento.", "It doesn't match. You have 1 attempt left.")
    : say(`No coincide. Te quedan ${left} intentos.`, `It doesn't match. You have ${left} attempts left.`);
}

export function noAnswerText(name: string): Notice {
  return {
    title: say(`${name} no responde`, `${name} isn't responding`),
    help: say("Comprueba que esté encendido, con internet y con Slipcast instalado.", "Make sure it's on, connected to the internet, and has Slipcast installed."),
  };
}

/**
 * Por qué dejó de verse el celular y qué hacer. `seen`: si llegó a verse. `asking`: si
 * contestó, pero le faltaba el permiso para compartir la pantalla.
 */
export function endedText(reason: StreamEndReason, name: string, seen: boolean, asking = false): Notice {
  switch (reason) {
    case "requested":
      return { title: say(`Dejaste de ver ${name}`, `You stopped viewing ${name}`), help: say("Puedes volver cuando quieras.", "You can come back whenever you like.") };
    case "stopped_locally":
      return {
        title: say(`${name} dejó de compartir su pantalla`, `${name} stopped sharing its screen`),
        help: say("La detuvieron en el celular, o Android la cortó al bloquearse.", "It was stopped on the phone, or Android ended it when the phone locked."),
      };
    case "permission_missing":
      return {
        title: say(`A ${name} le falta un permiso`, `${name} is missing a permission`),
        help: say("Abre Slipcast en el celular: ahí se indica cuál es y cómo darlo.", "Open Slipcast on the phone: it shows which one and how to allow it."),
      };
    case "failed":
      if (!seen && asking) {
        return {
          title: say(`Falta tu permiso en ${name}`, `${name} needs your permission`),
          help: say("Acepta en el celular el aviso para compartir la pantalla y vuelve a intentarlo.", "On the phone, accept the request to share the screen, then try again."),
        };
      }
      if (!seen) return noAnswerText(name);
      return {
        title: say(`${name} no pudo mostrar su pantalla`, `${name} couldn't show its screen`),
        help: say("Vuelve a intentarlo. Si se repite, cierra y abre Slipcast en el celular.", "Try again. If it keeps happening, close and reopen Slipcast on the phone."),
      };
  }
}

/** Lo que le falta a Windows para que este PC se pueda encender por la red, y cómo arreglarlo. */
export function wakeMissing(wake: WakeStatus): Notice[] {
  const missing: Notice[] = [];
  if (!wake.wired) {
    missing.push({
      title: say("Este PC no está conectado por cable de red", "This PC isn't connected with a network cable"),
      help: say("Apagado, el Wi-Fi no recibe la orden. Conéctalo al router con un cable.", "Wi-Fi can't receive the signal while the PC is off. Connect it to the router with a cable."),
    });
  } else {
    // Sin cable, lo que se sabe es de la tarjeta Wi-Fi, que no sirve para esto.
    if (wake.armed === "no") {
      missing.push({
        title: say("La tarjeta de red no puede encender el PC", "The network adapter can't turn on the PC"),
        help: say(
          "En el Administrador de dispositivos, abre la tarjeta de red y, en Administración de energía, permite que reactive el equipo.",
          "In Device Manager, open the network adapter and, under Power Management, allow it to wake the computer.",
        ),
      });
    }
    if (wake.from_shutdown === "no") {
      const [name, value] = wake.shutdown_option ?? [];
      missing.push({
        title: say("La tarjeta de red no atiende con el PC apagado", "The network adapter doesn't listen while the PC is off"),
        help: name
          ? say(
            `En el Administrador de dispositivos, abre la tarjeta de red y, en Opciones avanzadas, pon «${name}» en «${value}».`,
            `In Device Manager, open the network adapter and, under Advanced, set “${name}” to “${value}”.`,
          )
          : say(
            "Su controlador no deja cambiarlo. Instala el de la página del fabricante de tu PC y vuelve a mirar aquí.",
            "Its driver doesn't let you change this. Install the one from your PC maker's website and check here again.",
          ),
      });
    }
  }
  if (!wake.fast_startup_off) {
    missing.push({
      title: say("El inicio rápido de Windows está activado", "Windows fast startup is on"),
      help: say(
        "Con él, el PC no se apaga del todo. Desactívalo en Panel de control > Opciones de energía > Elegir el comportamiento de los botones.",
        "With it on, the PC doesn't shut down completely. Turn it off in Control Panel > Power Options > Choose what the power buttons do.",
      ),
    });
  }
  return missing;
}

/** Si este PC se puede encender por la red, hasta donde Windows lo sabe. */
export function wakeSummary(wake: WakeStatus): Notice {
  const missing = wakeMissing(wake).length;
  if (!missing && (wake.armed === "unknown" || wake.from_shutdown === "unknown")) {
    return {
      title: say("Quizá este PC se pueda encender por la red", "This PC might be able to turn on over the network"),
      help: say(
        "Windows no lo dice todo. Sigue los pasos del BIOS y pruébalo: apágalo y pulsa Despertar en tu celular, en el Wi-Fi de casa.",
        "Windows doesn't tell the whole story. Follow the BIOS steps and try it: shut it down and tap Wake on your phone, on your home Wi-Fi.",
      ),
    };
  }
  if (!missing) {
    return {
      title: say("Windows deja encender este PC por la red", "Windows allows turning on this PC over the network"),
      // Windows no ve el BIOS: decir que falta seguiría ahí después de haberlo ajustado.
      help: say(
        "Lo demás depende del BIOS, que se ajusta una sola vez. Con eso, tu celular puede encenderlo desde el Wi-Fi de casa.",
        "The rest is up to the BIOS, which you set up only once. After that, your phone can turn it on from your home Wi-Fi.",
      ),
    };
  }
  return {
    title: say("Este PC todavía no se puede encender por la red", "This PC can't be turned on over the network yet"),
    help: missing === 1 ? say("Falta arreglar una cosa.", "There's one thing left to fix.") : say(`Falta arreglar ${missing} cosas.`, `There are ${missing} things left to fix.`),
  };
}

/** Quién puede encender este PC cuando no hay nadie en casa. */
export function helpersText(all: DeviceView[], at: number): string {
  if (!all.length) {
    return say(
      "Con este PC apagado, lo enciende otro equipo que se quede en casa: un televisor o un celular viejo.",
      "When this PC is off, another device that stays at home turns it on: a TV or an old phone.",
    );
  }
  const online = all.filter((d) => d.online).map((d) => d.name), names = listText(online);
  if (online.length === 1) return say(`${names} está en línea y puede encenderlo.`, `${names} is online and can turn it on.`);
  if (online.length) return say(`${names} están en línea y pueden encenderlo.`, `${names} are online and can turn it on.`);
  const last = all.toSorted((a, b) => b.last_seen_ms - a.last_seen_ms)[0], moment = momentText(last.last_seen_ms, at);
  const how = last.last_seen_ms ? say(`no está en línea desde ${moment}`, `has been offline since ${moment}`) : say("no está en línea", "is offline");
  return say(`${last.name} ${how}. Revisa que tenga corriente y red.`, `${last.name} ${how}. Check that it has power and a network connection.`);
}

/** La línea que acompaña al nombre de un ayudante. */
export function helperText(helper: DeviceView, at: number): string {
  const now = helper.online ? say("En línea", "Online") : statusText("offline", helper, at);
  return say(`${now}. Enciende este PC cuando estás fuera de casa.`, `${now}. Turns on this PC when you're away from home.`);
}

/** Lo que falla en la dirección que se copió del televisor; `null` si se puede probar. */
export function addressProblem(text: string): string | null {
  const [, ip, port] = /^(\d{1,3}(?:\.\d{1,3}){3})(?::(\d*))?$/.exec(text.replace(/\s/g, "")) ?? [];
  const parts = ip?.split(".").map(Number) ?? [];
  if (!ip || parts.some((part) => part > 255)) {
    return say(
      "La dirección son cuatro números separados por puntos, y otro después de dos puntos.",
      "The address is four numbers separated by periods, and one more after a colon.",
    );
  }
  if (!port) return say("Faltan los números que van después de los dos puntos.", "The numbers after the colon are missing.");
  const [a, b] = parts;
  const home = a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254);
  return home && +port > 0 && +port < 65536 ? null
    : say("Esa no es la dirección de un televisor de casa. Cópiala otra vez.", "That isn't the address of a TV at home. Copy it again.");
}

export const isCode = (text: string) => /^\d{6}$/.test(text.replace(/\s/g, ""));

export function macText(mac: number[] | null): string {
  return mac ? mac.map((b) => b.toString(16).padStart(2, "0").toUpperCase()).join(":") : "";
}

/** «3,4 MB»; en inglés, «3.4 MB». */
export function sizeText(bytes: number): string {
  const units = ["bytes", "KB", "MB", "GB"];
  let unit = 0;
  while (bytes >= 1000 && unit < units.length - 1) {
    bytes /= 1000;
    unit++;
  }
  return `${bytes.toLocaleString(language(), { maximumFractionDigits: unit > 1 && bytes < 100 ? 1 : 0 })} ${units[unit]}`;
}
