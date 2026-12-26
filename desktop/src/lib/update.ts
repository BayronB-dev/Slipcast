import type { Settings, UiState, UpdateOrder, UpdateProblem, UpdateState } from "./contract";
import { say } from "./language.svelte";
import { phones } from "./model";
import type { Face } from "./scene";
import { dayText, isOlder, listText, momentText, type Notice } from "./texts";

type Action = [label: string, order: UpdateOrder];

export interface UpdateCard extends Notice {
  face: Face;
  /** Lo que dice cada botón y la orden que da. */
  actions: Action[];
  /** Todo lo que trae, si hay sitio para contarlo. */
  news: string[];
}

const search = (): Action => [say("Buscar ahora", "Check now"), "check"];
const cancel = (): Action => [say("Cancelar", "Cancel"), "cancel"];
const read = (): Action => [say("Entendido", "Got it"), "told"];

/**
 * Cómo va lo de la versión nueva, y qué se puede hacer. `stopped`: se estaba poniendo y no se pudo seguir. `whole`: en
 * Ajustes, con todo lo que trae y sin ofrecer quitarla de delante.
 */
export function updateCard(update: UpdateState, stopped: boolean, pc: UiState, at: number, whole = false): UpdateCard {
  const { step, version, problem, told } = update, name = `Slipcast ${version}`;
  // Una versión que solo trae en español lo que cuenta no se lo cuenta a quien lee en inglés.
  const news = say(update.news, update.news_en);
  const card = (face: Face, title: string, help: string, ...actions: Action[]): UpdateCard => ({ face, title, help, actions, news: [] });
  if (typeof step === "object") {
    if ("downloading" in step) {
      const [done, total] = [step.downloading.done, step.downloading.total].map((bytes) => Math.round(bytes / 1e6));
      return card("despierto", say(`Descargando ${name}`, `Downloading ${name}`), say(`${done} de ${total} MB`, `${done} of ${total} MB`), cancel());
    }
    const { by } = step.waiting;
    const when = by
      ? say(`«${by}» está usando este PC. Se instalará cuando termine.`, `“${by}” is using this PC. It will install once they're done.`)
      : say("Se instalará cuando nadie use Slipcast.", "It will install when no one is using Slipcast.");
    return card("despierto", say(`${name} ya está descargada`, `${name} is downloaded`), when, cancel());
  }
  if (step === "installing") {
    return card("despertando", say(`Instalando ${name}`, `Installing ${name}`),
      say("Slipcast se cerrará un momento y volverá solo.", "Slipcast will close for a moment and come back on its own."));
  }
  if (step === "updated" && !told) {
    return card("feliz", say("Slipcast está al día", "Slipcast is up to date"), say(`Ahora tienes la ${version}.`, `You now have ${version}.`) + behindText(pc), read());
  }
  const why = problem && problemText(problem, stopped, pc.version);
  if (step === "rolled_back" && (!told || !why || problem === "failed")) {
    return card("despierto", say(`La versión ${version} no funcionó en este PC`, `Version ${version} didn't work on this PC`),
      say(`Se volvió sola a la ${pc.version} y todo sigue como antes.`, `It went back to ${pc.version} on its own, and everything is as it was.`), told ? search() : read());
  }
  if (step === "available") {
    // Que hoy no se haya podido buscar no quita que esta siga ahí.
    const later: Action[] = whole ? [] : [[say("Ahora no", "Not now"), "later"]];
    if (why && (stopped || (problem !== "offline" && problem !== "clock"))) return card("preocupado", why.title, why.help, [say("Reintentar", "Try again"), "install"], ...later);
    const help = say("Tarda unos segundos y tus dispositivos siguen unidos.", "It takes a few seconds, and your devices stay paired.");
    const offer = card("despierto", say(`${name} está lista`, `${name} is ready`), whole ? help : [...news.slice(0, 1), help].join(" "),
      [say("Actualizar", "Update"), "install"], ...later);
    return whole ? { ...offer, news } : offer;
  }
  const current = `Slipcast ${pc.version}`;
  if (step === "checking") return card("despierto", current, say("Buscando una versión nueva.", "Looking for a new version."), search());
  if (why) return card("preocupado", why.title, why.help, search());
  return card(step === "unknown" || problem ? "despierto" : "feliz", current, checkedText(update, at), search());
}

function checkedText({ step, problem, checked_at_ms }: UpdateState, at: number): string {
  // Sin un aviso que valga no se sabe si hay otra: decir que es la última podría ser falso.
  if (problem === "expired") {
    if (!checked_at_ms) return say("Todavía no se ha podido comprobar si es la última.", "Slipcast hasn't been able to check if this is the latest version yet.");
    const since = momentText(checked_at_ms, at);
    return say(`No se ha podido comprobar desde ${since}.`, `Slipcast hasn't been able to check for a newer one since ${since}.`);
  }
  if (step === "unknown" || !checked_at_ms) return say("Todavía no se ha comprobado si es la última.", "Slipcast hasn't checked if this is the latest version yet.");
  const when = dayText(checked_at_ms, at);
  return say(`Es la última que hay. Se comprobó ${when}.`, `This is the latest version. Checked ${when}.`);
}

/** Qué pasó y qué hacer. Que el aviso caducara no es algo que se pueda arreglar: se cuenta donde dice la que hay. */
function problemText(problem: UpdateProblem, stopped: boolean, current: string): Notice | null {
  if (typeof problem === "object") {
    const { missing_mb } = problem.no_space;
    return {
      title: say(`Faltan ${missing_mb} MB libres en el disco de Windows`, `The Windows drive needs ${missing_mb} MB more free space`),
      help: say("Libera espacio y vuelve a intentarlo.", "Free up some space and try again."),
    };
  }
  switch (problem) {
    case "offline":
      return {
        title: stopped ? say("No se pudo descargar", "Couldn't download it") : say("No se pudo buscar", "Couldn't check for new versions"),
        help: say("Revisa la conexión a internet de este PC y vuelve a intentarlo.", "Check this PC's internet connection and try again."),
      };
    case "damaged":
      return { title: say("La descarga llegó dañada", "The download was damaged"), help: say("No se instaló nada. Vuelve a intentarlo.", "Nothing was installed. Try again.") };
    case "clock":
      return {
        title: say("La fecha de este PC no es correcta", "This PC's date is wrong"),
        help: say("Corrígela en Windows para poder buscar versiones nuevas.", "Fix it in Windows so Slipcast can check for new versions."),
      };
    case "failed":
      return {
        title: say("No se pudo instalar la versión nueva", "Couldn't install the new version"),
        help: say(`Sigues con la ${current}. Vuelve a intentarlo más tarde.`, `You still have ${current}. Try again later.`),
      };
    case "expired":
      return null;
  }
}

/** Los celulares que siguen con una de antes que la de este PC. Si uno no consigue ponérsela, él mismo dice qué hacer. */
function behindText(pc: UiState): string {
  const names = phones(pc).filter(({ version }) => version && isOlder(version, pc.version)).map(({ name }) => say(`«${name}»`, `“${name}”`));
  if (!names.length) return "";
  const list = listText(names);
  return names.length > 1
    ? say(` Faltan ${list}: abre Slipcast en ellos y toca Actualizar.`, ` ${list} don't have it yet: open Slipcast on them and tap Update.`)
    : say(` Falta ${list}: abre Slipcast en él y toca Actualizar.`, ` ${list} doesn't have it yet: open Slipcast on it and tap Update.`);
}

/** Si es noticia en el inicio. Lo demás se cuenta solo en Ajustes. */
export function isNews({ step, told, later }: UpdateState, { notify_updates }: Settings): boolean {
  if (step === "updated" || step === "rolled_back") return !told;
  if (step === "available") return notify_updates && !later;
  // Lo que está en marcha lo pidió la persona.
  return typeof step === "object" || step === "installing";
}
