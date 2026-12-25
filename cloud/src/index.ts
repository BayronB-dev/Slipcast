import { type Caller, verifyAuth } from "./auth";
import { enroll, hush, hushedFor, isKnown, readSwitches } from "./groups";
import { AUTH_HEADER, PING_HEADER, PING_SECS, refuse, WHY_HEADER } from "./protocol";
import { MEMBER_HEADER, type Member } from "./room";

export { Room } from "./room";

/** Corto, porque el PC puede unirlo otra vez enseguida. */
const REVOKED_QUIET_MS = 60_000;

export default {
  async fetch(request, env): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname !== "/v2/ws") return new Response(null, { status: 404 });
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") return new Response(null, { status: 426 });
    return enter(request, env, url.host);
  },
} satisfies ExportedHandler<Env>;

async function enter(request: Request, env: Env, server: string): Promise<Response> {
  const now = Date.now();
  const result = await verifyAuth(request.headers.get(AUTH_HEADER), server, now);
  if (!result.ok) return refuse(result.reason);
  const { group, id } = result.auth;

  // Desde aquí se sabe quién es, así que cada límite cae sobre quien lo gasta y no sobre otro.
  const place = `${group}|${id}`;
  const wait = Math.max(hushedFor(group, now), hushedFor(place, now));
  if (wait > 0) return refuse("limit", Math.ceil(wait / 1000));
  if (!(await allows(env.EQUIPO, id))) return refuse("limit");
  const { altas, bloqueados } = await readSwitches(env, now);
  if (bloqueados.includes(id) || bloqueados.includes(group)) return refuse("blocked");

  const known = await isKnown(env, group);
  if (known === false) {
    // A un celular cuyo PC no existe no se le abre nada: su PC tiene que llegar primero.
    if (id !== group) return refuse("group");
    if (!altas) return refuse("closed");
    if (!(await allows(env.ALTAS, network(request))) || !(await enroll(env, group))) return refuse("busy");
  } else if (known === null && !(await allows(env.ALTAS, "sin-respuesta"))) {
    // KV no contesta: se deja pasar a unos pocos por minuto, para que un extraño no lo aproveche.
    return refuse("busy");
  }

  const answer = await visit(env, result.auth);
  if (answer.webSocket) {
    const headers = { [PING_HEADER]: String(PING_SECS) };
    return new Response(null, { status: 101, webSocket: answer.webSocket, headers });
  }
  // A quien su objeto ya le dijo que no, se le repite desde aquí un rato, sin volver a despertarlo.
  if (answer.status === 429) hush(group, now + Number(answer.headers.get("retry-after")) * 1000);
  else if (answer.headers.get(WHY_HEADER) === "revoked") hush(place, now + REVOKED_QUIET_MS);
  return answer;
}

/** Petición nueva: nada de lo que mandó el cliente llega al objeto. */
async function visit(env: Env, { group, id }: Caller): Promise<Response> {
  const member: Member = { id, owner: id === group };
  const headers = { Upgrade: "websocket", [MEMBER_HEADER]: JSON.stringify(member) };
  const call = () => env.ROOMS.getByName(group).fetch("https://room/", { headers });
  try {
    return await call();
  } catch (e) {
    // Al publicar o al mover el objeto falla una llamada, y Cloudflare avisa de que la siguiente ya encuentra al nuevo.
    const { retryable, overloaded } = e as { retryable?: boolean; overloaded?: boolean };
    if (retryable && !overloaded) return call().catch(() => refuse("busy"));
    // Agotado el cupo diario fallan todas. Sin un plazo, las apps insistirían a la vez y gastarían también el del Worker.
    return refuse("busy");
  }
}

/** Sin el límite configurado, o si falla, se deja pasar: es un freno, no una puerta. */
async function allows(limiter: RateLimit | undefined, key: string): Promise<boolean> {
  try {
    return (await limiter?.limit({ key }))?.success ?? true;
  } catch {
    return true;
  }
}

/** De qué casa viene, a bulto: una dirección IPv4 o una red /64 de IPv6. No se guarda. */
function network(request: Request): string {
  const ip = request.headers.get("cf-connecting-ip") ?? "";
  if (!ip.includes(":")) return ip;
  // «::» son los ceros que falten: sin contarlos, dentro de una misma red se podrían elegir muchas direcciones.
  const [start = [], end] = ip.split("::").map((part) => part.split(":").filter(Boolean));
  const zeros = Array<string>(end ? Math.max(0, 8 - start.length - end.length) : 0).fill("0");
  return [...start, ...zeros, ...(end ?? [])].slice(0, 4).join(":");
}
