import { env } from "cloudflare:workers";
import { deviceIdFromPublicKey, formatDeviceId } from "../src/ids";
import worker from "../src/index";
import { AUTH_HEADER, type CloudDown, type DeviceKind } from "../src/protocol";

export const encoder = new TextEncoder();

export function base64url(data: Uint8Array | string): string {
  const bytes = typeof data === "string" ? encoder.encode(data) : data;
  return btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

export function fromHex(hex: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.from(hex.match(/../g) ?? [], (pair) => parseInt(pair, 16));
}

/** Un dispositivo de prueba con su propia clave Ed25519. */
export class Device {
  private constructor(
    readonly kind: DeviceKind,
    readonly id: string,
    readonly pk: string,
    private readonly key: CryptoKey,
  ) {}

  static async create(kind: DeviceKind, seed = crypto.getRandomValues(new Uint8Array(32))): Promise<Device> {
    const pkcs8 = new Uint8Array([...fromHex("302e020100300506032b657004220420"), ...seed]);
    const key = await crypto.subtle.importKey("pkcs8", pkcs8, "Ed25519", true, ["sign"]);
    const { x } = (await crypto.subtle.exportKey("jwk", key)) as JsonWebKey;
    const raw = Uint8Array.from(atob(x!.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));
    return new Device(kind, await deviceIdFromPublicKey(raw), x!, key);
  }

  async sign(text: string): Promise<string> {
    return base64url(new Uint8Array(await crypto.subtle.sign("Ed25519", this.key, encoder.encode(text))));
  }

  /** El permiso que este PC le da a otro equipo para entrar en su grupo. */
  passFor(guest: Device): Promise<string> {
    return this.sign(`mirror-pase|${this.id}|${guest.id}`);
  }

  /**
   * Con qué entra en el grupo de `owner`; si no es él mismo, lleva su pase. `changes`: lo que se cambia después de
   * firmar.
   */
  async auth(owner: Device, options: { server?: string; tsMs?: number; changes?: Record<string, unknown> } = {}): Promise<string> {
    const { server = SERVER, tsMs = Date.now(), changes = {} } = options;
    const sig = await this.sign(`mirror-ws2|${server}|${owner.id}|${this.id}|${this.kind}|${tsMs}`);
    const guest = owner === this ? {} : { pc: owner.pk, pass: await owner.passFor(this) };
    return base64url(JSON.stringify({ v: 2, kind: this.kind, pk: this.pk, ts_ms: tsMs, sig, ...guest, ...changes }));
  }
}

export const SERVER = "encuentro.test";

/** Cada una de una red distinta, para que las pruebas no gasten el cupo de altas unas de otras. */
const anyIp = () => `10.${[...crypto.getRandomValues(new Uint8Array(3))].join(".")}`;

interface Asking {
  server?: string;
  path?: string;
  ip?: string;
  headers?: Record<string, string>;
  env?: Partial<Env>;
}

/** Pasa por el Worker real. */
export async function request(auth: string | null, options: Asking = {}): Promise<Response> {
  const { server = SERVER, path = "/v2/ws", ip = anyIp() } = options;
  const headers: Record<string, string> = { Upgrade: "websocket", "cf-connecting-ip": ip, ...options.headers };
  if (auth !== null) headers[AUTH_HEADER] = auth;
  const incoming = new Request<unknown, IncomingRequestCfProperties>(`https://${server}${path}`, { headers });
  return worker.fetch(incoming, { ...env, ...options.env });
}

export async function connect(device: Device, owner: Device): Promise<Client> {
  const response = await request(await device.auth(owner));
  if (!response.webSocket) throw new Error(`sin conexión: ${response.status} ${await response.text()}`);
  return new Client(response.webSocket);
}

type Received = CloudDown | "pong" | { t: "closed"; code: number };

/** Lado cliente de una conexión: guarda lo recibido y permite esperarlo en orden. */
export class Client {
  private readonly queue: Received[] = [];
  private waiting: ((value: Received) => void) | null = null;

  constructor(readonly ws: WebSocket) {
    ws.addEventListener("message", (e) => {
      this.push(e.data === "pong" ? "pong" : (JSON.parse(e.data as string) as CloudDown));
    });
    ws.addEventListener("close", (e) => this.push({ t: "closed", code: e.code }));
    ws.accept();
  }

  private push(value: Received): void {
    const waiting = this.waiting;
    this.waiting = null;
    if (waiting) waiting(value);
    else this.queue.push(value);
  }

  send(message: unknown): void {
    this.ws.send(typeof message === "string" ? message : JSON.stringify(message));
  }

  async next(): Promise<Received> {
    const ready = this.queue.shift();
    if (ready !== undefined) return ready;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("no llegó nada en 3 s")), 3000);
      this.waiting = (value) => {
        clearTimeout(timer);
        resolve(value);
      };
    });
  }

  /** Descarta mensajes hasta el primero que cumpla la condición. */
  async until<T extends Received>(match: (value: Received) => value is T): Promise<T>;
  async until(match: (value: Received) => boolean): Promise<Received>;
  async until(match: (value: Received) => boolean): Promise<Received> {
    for (;;) {
      const value = await this.next();
      if (match(value)) return value;
    }
  }

  /** Espera a que la presencia del dispositivo cumpla la condición. */
  async presenceOf(id: string, online: boolean) {
    for (;;) {
      const value = await this.next();
      if (typeof value === "string" || value.t !== "presence") continue;
      const member = value.members.find((m) => m.id === id);
      if (member?.online === online) return member;
    }
  }

  /**
   * Todo lo que llegó antes de este momento. Se apoya en que el objeto procesa
   * en orden: envía algo a un equipo inexistente y espera ese aviso concreto.
   */
  async drain(): Promise<Received[]> {
    const nobody = formatDeviceId(crypto.getRandomValues(new Uint8Array(16)));
    this.send({ t: "send", to: nobody, d: "x" });
    const seen: Received[] = [];
    for (;;) {
      const value = await this.next();
      if (typeof value !== "string" && value.t === "offline" && value.id === nobody) return seen;
      seen.push(value);
    }
  }
}

/** Una unión cualquiera: el nombre de 8 bytes que le pone el PC. */
export const PAIR = "nombre-de-u";

/** Lo que manda el PC para admitir a ese equipo. */
export function allow({ id, pk, kind }: Device, changes: { kind?: DeviceKind; pair?: string } = {}) {
  return { t: "allow", id, pk, kind, pair: PAIR, ...changes };
}

/** Un PC conectado con un celular y un ayudante ya admitidos y conectados. */
export async function group() {
  const pc = await Device.create("pc");
  const phone = await Device.create("phone");
  const watcher = await Device.create("watcher");
  const pcWs = await connect(pc, pc);
  for (const d of [phone, watcher]) pcWs.send(allow(d));
  await pcWs.drain();
  const phoneWs = await connect(phone, pc);
  const watcherWs = await connect(watcher, pc);
  for (const ws of [pcWs, phoneWs, watcherWs]) await ws.presenceOf(watcher.id, true);
  return { pc, phone, watcher, pcWs, phoneWs, watcherWs, room: env.ROOMS.getByName(pc.id) };
}
