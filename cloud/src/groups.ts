/**
 * Qué grupos existen y los interruptores del servicio. Vive en KV para poder contestar a un desconocido sin
 * despertar a ningún objeto, y para cambiar los interruptores sin publicar nada:
 *   npx wrangler kv key put --remote --binding GRUPOS ajustes '{"altas":false}'
 * KV tarda hasta un minuto en contar un cambio en todas partes. Aquí no importa.
 */

export interface Switches {
  /** Si se admiten PC nuevos. Los que ya están no lo notan. */
  altas: boolean;
  /** Grupos o equipos a los que no se atiende. */
  bloqueados: string[];
}

const SWITCHES_KEY = "ajustes";
const SWITCHES_FOR_MS = 60_000;
const MAX_REMEMBERED = 10_000;

const groupKey = (group: string) => `g:${group}`;

/** Memoria de este proceso: ahorra preguntas, y si se pierde no pasa nada. */
const known = new Set<string>();
const quiet = new Map<string, number>();
let switches: { until: number; value: Switches };
forgetAll();

/** Solo para las pruebas: cada una empieza sin recuerdos. */
export function forgetAll(): void {
  known.clear();
  quiet.clear();
  switches = { until: 0, value: { altas: true, bloqueados: [] } };
}

export async function readSwitches(env: Env, now: number): Promise<Switches> {
  if (now < switches.until) return switches.value;
  let { value } = switches;
  try {
    // Se escriben a mano, en una consola: una errata no puede dejar a todos fuera.
    const saved = await env.GRUPOS.get<Partial<Switches>>(SWITCHES_KEY, "json");
    const blocked = saved?.bloqueados;
    value = { altas: saved?.altas !== false, bloqueados: Array.isArray(blocked) ? blocked : [] };
  } catch {
    // Sin KV, o con algo que no es JSON, se sigue con lo último que se supo: estar disponible importa más.
  }
  switches = { until: now + SWITCHES_FOR_MS, value };
  return value;
}

/** Si ese PC ya se dio de alta. `null`: no se pudo saber. */
export async function isKnown(env: Env, group: string): Promise<boolean | null> {
  if (known.has(group)) return true;
  try {
    const found = (await env.GRUPOS.get(groupKey(group))) !== null;
    if (found) remember(group);
    return found;
  } catch {
    return null;
  }
}

/**
 * Apunta un PC nuevo antes de crear nada suyo. Falla si el cupo diario de escrituras de KV se agotó (1.000 en
 * el plan gratuito): es también el tope de altas de un día.
 */
export async function enroll(env: Env, group: string): Promise<boolean> {
  try {
    await env.GRUPOS.put(groupKey(group), "1");
  } catch {
    return false;
  }
  remember(group);
  return true;
}

export async function strike(env: Env, group: string): Promise<void> {
  await env.GRUPOS.delete(groupKey(group));
  known.delete(group);
}

function remember(group: string): void {
  if (known.size >= MAX_REMEMBERED) known.clear();
  known.add(group);
}

/** `who` ya sabe que tiene que esperar: hasta entonces se le contesta sin molestar a su objeto. */
export function hush(who: string, until: number): void {
  if (quiet.size >= MAX_REMEMBERED) quiet.clear();
  quiet.set(who, until);
}

/** Cuánto le queda por esperar. */
export function hushedFor(who: string, now: number): number {
  const until = quiet.get(who) ?? 0;
  if (until <= now) quiet.delete(who);
  return Math.max(0, until - now);
}
