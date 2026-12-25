import type { Settings, UiState, UpdateOrder, UpdateProblem, UpdateState } from "./contract";
import { phones } from "./model";
import type { Face } from "./scene";
import { dayText, listText, momentText, type Notice } from "./texts";

type Action = [label: string, order: UpdateOrder];

export interface UpdateCard extends Notice {
  face: Face;
  /** Lo que dice cada botón y la orden que da. */
  actions: Action[];
  /** Todo lo que trae, si hay sitio para contarlo. */
  news: string[];
}

const SEARCH: Action = ["Buscar ahora", "check"], CANCEL: Action = ["Cancelar", "cancel"], LATER: Action = ["Ahora no", "later"], READ: Action = ["Entendido", "told"];

/**
 * Cómo va lo de la versión nueva, y qué se puede hacer. `stopped`: se estaba poniendo y no se pudo seguir. `whole`: en
 * Ajustes, con todo lo que trae y sin ofrecer quitarla de delante.
 */
export function updateCard(update: UpdateState, stopped: boolean, pc: UiState, at: number, whole = false): UpdateCard {
  const { step, version, news, problem, told } = update, name = `Slipcast ${version}`;
  const card = (face: Face, title: string, help: string, ...actions: Action[]): UpdateCard => ({ face, title, help, actions, news: [] });
  if (typeof step === "object") {
    if ("downloading" in step) {
      const [done, total] = [step.downloading.done, step.downloading.total].map((bytes) => Math.round(bytes / 1e6));
      return card("despierto", `Descargando ${name}`, `${done} de ${total} MB`, CANCEL);
    }
    const { by } = step.waiting;
    return card("despierto", `${name} ya está descargada`, by ? `«${by}» está usando este PC. Se instalará cuando termine.` : "Se instalará cuando nadie use Slipcast.", CANCEL);
  }
  if (step === "installing") return card("despertando", `Instalando ${name}`, "Slipcast se cerrará un momento y volverá solo.");
  if (step === "updated" && !told) return card("feliz", "Slipcast está al día", `Ahora tienes la ${version}.${behindText(pc)}`, READ);
  const why = problem && problemText(problem, stopped, pc.version);
  if (step === "rolled_back" && (!told || !why || problem === "failed")) {
    return card("despierto", `La versión ${version} no funcionó en este PC`, `Se volvió sola a la ${pc.version} y todo sigue como antes.`, told ? SEARCH : READ);
  }
  if (step === "available") {
    // Que hoy no se haya podido buscar no quita que esta siga ahí.
    const later = whole ? [] : [LATER];
    if (why && (stopped || (problem !== "offline" && problem !== "clock"))) return card("preocupado", why.title, why.help, ["Reintentar", "install"], ...later);
    const help = "Tarda unos segundos y tus dispositivos siguen unidos.";
    const offer = card("despierto", `${name} está lista`, whole ? help : [...news.slice(0, 1), help].join(" "), ["Actualizar", "install"], ...later);
    return whole ? { ...offer, news } : offer;
  }
  const current = `Slipcast ${pc.version}`;
  if (step === "checking") return card("despierto", current, "Buscando una versión nueva.", SEARCH);
  if (why) return card("preocupado", why.title, why.help, SEARCH);
  return card(step === "unknown" || problem ? "despierto" : "feliz", current, checkedText(update, at), SEARCH);
}

function checkedText({ step, problem, checked_at_ms }: UpdateState, at: number): string {
  // Sin un aviso que valga no se sabe si hay otra: decir que es la última podría ser falso.
  if (problem === "expired") return checked_at_ms ? `No se ha podido comprobar desde ${momentText(checked_at_ms, at)}.` : "Todavía no se ha podido comprobar si es la última.";
  if (step === "unknown" || !checked_at_ms) return "Todavía no se ha comprobado si es la última.";
  return `Es la última que hay. Se comprobó ${dayText(checked_at_ms, at)}.`;
}

/** Qué pasó y qué hacer. Que el aviso caducara no es algo que se pueda arreglar: se cuenta donde dice la que hay. */
function problemText(problem: UpdateProblem, stopped: boolean, current: string): Notice | null {
  if (typeof problem === "object") return { title: `Faltan ${problem.no_space.missing_mb} MB libres en el disco de Windows`, help: "Libera espacio y vuelve a intentarlo." };
  switch (problem) {
    case "offline":
      return { title: stopped ? "No se pudo descargar" : "No se pudo buscar", help: "Revisa la conexión a internet de este PC y vuelve a intentarlo." };
    case "damaged":
      return { title: "La descarga llegó dañada", help: "No se instaló nada. Vuelve a intentarlo." };
    case "clock":
      return { title: "La fecha de este PC no es correcta", help: "Corrígela en Windows para poder buscar versiones nuevas." };
    case "failed":
      return { title: "No se pudo instalar la versión nueva", help: `Sigues con la ${current}. Vuelve a intentarlo más tarde.` };
    case "expired":
      return null;
  }
}

/** Los celulares que siguen con una de antes que la de este PC. Si uno no consigue ponérsela, él mismo dice qué hacer. */
function behindText(pc: UiState): string {
  const names = phones(pc).filter(({ version }) => version && isOlder(version, pc.version)).map(({ name }) => `«${name}»`);
  if (!names.length) return "";
  const [missing, them] = names.length > 1 ? ["Faltan", "ellos"] : ["Falta", "él"];
  return ` ${missing} ${listText(names)}: abre Slipcast en ${them} y toca Actualizar.`;
}

const isOlder = (one: string, other: string) => one.localeCompare(other, "en", { numeric: true }) < 0;

/** Si es noticia en el inicio. Lo demás se cuenta solo en Ajustes. */
export function isNews({ step, told, later }: UpdateState, { notify_updates }: Settings): boolean {
  if (step === "updated" || step === "rolled_back") return !told;
  if (step === "available") return notify_updates && !later;
  // Lo que está en marcha lo pidió la persona.
  return typeof step === "object" || step === "installing";
}
