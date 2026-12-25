import { DurableObject } from "cloudflare:workers";
import { strike } from "./groups";
import {
  CLOSE,
  type CloudDown,
  type CloudUp,
  type DeviceKind,
  type ErrorCode,
  type FarewellReason,
  MAX_MEMBERS,
  MAX_MESSAGE_BYTES,
  type MemberPresence,
  OFFLINE_AFTER_MS,
  parseUp,
  PING,
  PONG,
  refuse,
  type Why,
} from "./protocol";

/** Identidad ya verificada que el Worker entrega al objeto. */
export const MEMBER_HEADER = "x-mirror-member";

export interface Member {
  id: string;
  owner: boolean;
}

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;

/** Mensajes de una conexión: de golpe al entrar, los que puede llegar a acumular y cuántos recupera por segundo. */
const FIRST_TOKENS = 30;
const MAX_TOKENS = 60;
const TOKENS_PER_SECOND = 2;
/** Los que se le toleran de más antes de cerrarla. */
const MAX_DROPPED = 200;

/** De un grupo entero al día. Pasados los mensajes se va despacio, y pasadas las conexiones hay que espaciarlas. */
const DAILY = { messages: 30_000, connections: 1_000, changes: 200 };
const SLOW_BURST = 30;
const SLOW_PER_SECOND = 0.5;
const SLOW_RETRY_SECS = 900;
/** Cada cuántos mensajes se apunta la cuenta, para no escribir una fila por cada uno. */
const SAVE_MESSAGES_EVERY = 500;

/**
 * Un celular dormido no late, pero sigue alcanzable: lo que le llega lo despierta. También lo despierta
 * que le cierren la conexión, y abre otra al momento; con el plazo de los demás, una cada minuto.
 * Por su cuenta vuelve cada 15, con hasta 11 de retraso.
 */
const PHONE_SILENCE_MS = 30 * MINUTE_MS;
/** Quien sigue latiendo esto después de despedirse, no se fue. */
const STILL_HERE_MS = MINUTE_MS;

/**
 * Cada cuánto se repasa quién sigue ahí aunque nadie pregunte. Cualquier mensaje o conexión ya lo repasa, y la app
 * pregunta al encender la pantalla: es para el celular que nadie mira y cuyo PC se quedó sin luz. Es casi todo lo que
 * gasta un día; `test/gasto.test.ts` lo cuenta.
 */
const REVIEW_MS = 10 * MINUTE_MS;
/** Cada cuánto se apunta la última señal de quien sigue conectado, por si un reinicio corta sin avisar. */
const SAVE_SEEN_MS = 6 * HOUR_MS;
/** Quien va y viene no escribe una fila cada vez. */
const SEEN_SLACK_MS = 10 * MINUTE_MS;
/** Un grupo cuyo PC no vuelve se borra; antes, si nunca llegó a unir a nadie. */
const KEEP_MS = 180 * DAY_MS;
const KEEP_ALONE_MS = 7 * DAY_MS;
/** Olvidos que se recuerdan de cada grupo. */
const MAX_GONE = 32;

/**
 * Estado de una conexión. Vive en el propio WebSocket para sobrevivir a la hibernación, y sobrevive también a
 * publicar otra versión: un campo que se añada tiene que poder faltar.
 */
interface Conn {
  id: string;
  kind: DeviceKind;
  owner: boolean;
  /** Último mensaje recibido. Los latidos se consultan aparte: no despiertan al objeto. */
  seen: number;
  farewellAt: number | null;
  /** Ya no cuenta, aunque el cierre siga en curso y el sistema aún la enumere. */
  gone: boolean;
  tokens: number;
  warnedAt: number;
  dropped: number;
}

type Row = { id: string; kind: DeviceKind; last_seen: number; farewell: FarewellReason | null };
/**
 * El PC olvidó a un equipo. Si dijo qué unión era, con su firma, se le recuerda cuando vuelva a admitir esa misma:
 * es que se restauró de una copia.
 */
type Gone = { at: number; pair?: string; sig?: string };
type Usage = { day: number; messages: number; connections: number; changes: number };

/** Un grupo: un PC y los equipos que admitió. Solo guarda quiénes son y cuándo se les vio. */
export class Room extends DurableObject<Env> {
  private usage: Usage | null = null;
  private slow = { tokens: SLOW_BURST, at: 0 };

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    // Aquí no se escribe nada: solo existe de verdad el grupo cuyo PC entró.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair(PING, PONG));
  }

  override async fetch(request: Request): Promise<Response> {
    const member = JSON.parse(request.headers.get(MEMBER_HEADER) ?? "") as Member;
    const now = Date.now();
    if (member.owner) this.create(member.id, now);
    const row = this.row(member.id);
    if (!row) return refuse(this.whyNot(member.id));
    if (this.count("connections", now) > DAILY.connections) return refuse("limit", SLOW_RETRY_SECS);

    const changed = this.sweep(now);
    // La nueva sustituye a la vieja: tras un cambio de red, la anterior puede parecer viva.
    const before = this.connections(member.id);
    for (const [ws, conn] of before) this.drop(ws, conn, CLOSE.REPLACED, now);

    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server);
    save(server, {
      id: member.id,
      // Lo que cada uno es lo dice el PC, no él.
      kind: row.kind,
      owner: member.owner,
      seen: now,
      farewellAt: null,
      gone: false,
      tokens: FIRST_TOKENS,
      warnedAt: 0,
      dropped: 0,
    });
    this.sql(
      `UPDATE members SET last_seen = ?1, farewell = NULL
       WHERE id = ?2 AND (farewell IS NOT NULL OR last_seen < ?1 - ?3)`,
      now,
      member.id,
      SEEN_SLACK_MS,
    );
    // Si ya se le daba por presente, para los demás no cambia nada: avisar despertaría a un celular dormido.
    if (!changed && before.some(([, conn]) => conn.farewellAt === null)) send(server, this.presence());
    else this.broadcastPresence();
    await this.schedule(now);
    return new Response(null, { status: 101, webSocket: client });
  }

  // Sin esperas asíncronas, salvo al borrar: dos mensajes seguidos (admitir y expulsar) nunca se entrelazan.
  override webSocketMessage(ws: WebSocket, raw: string | ArrayBuffer): void | Promise<void> {
    const conn = load(ws);
    if (!conn || conn.gone) return;

    const now = Date.now();
    const refill = (Math.max(0, now - conn.seen) * TOKENS_PER_SECOND) / 1000;
    conn.tokens = Math.min(MAX_TOKENS, conn.tokens + refill);
    conn.seen = now;
    const limited = conn.tokens < 1;
    const warn = limited && now - conn.warnedAt >= 1000;
    if (limited) conn.dropped += 1;
    else conn.tokens -= 1;
    if (warn) conn.warnedAt = now;
    save(ws, conn);

    const used = this.count("messages", now);
    if (this.sweep(now)) this.broadcastPresence();
    if (limited) {
      if (conn.dropped >= MAX_DROPPED) {
        this.drop(ws, conn, CLOSE.FLOOD, now);
        this.broadcastPresence();
      } else if (warn) fail(ws, "rate_limited");
      return;
    }
    if (byteLength(raw) > MAX_MESSAGE_BYTES) return fail(ws, "too_large");
    const message = typeof raw === "string" ? parseUp(raw) : null;
    if (!message) return fail(ws, "bad_message");
    if (used > DAILY.messages && message.t === "send" && !this.slowly(now)) return fail(ws, "rate_limited");
    return this.handle(ws, conn, message, now);
  }

  private handle(ws: WebSocket, conn: Conn, message: CloudUp, now: number): void | Promise<void> {
    switch (message.t) {
      case "send": {
        const target = this.connections(message.to).find(([, c]) => c.farewellAt === null);
        if (!target || !send(target[0], { t: "msg", from: conn.id, d: message.d })) {
          send(ws, { t: "offline", id: message.to });
        }
        return;
      }
      case "allow":
      case "revoke":
        if (!conn.owner) return fail(ws, "not_allowed");
        if (message.id === conn.id) return fail(ws, "bad_message");
        return message.t === "allow" ? this.allow(ws, message, now) : this.revoke(message, now);
      case "farewell":
        if (this.count("changes", now) > DAILY.changes) return fail(ws, "rate_limited");
        conn.farewellAt = now;
        save(ws, conn);
        this.sql("UPDATE members SET farewell = ?, last_seen = ? WHERE id = ?", message.reason, now, conn.id);
        this.broadcastPresence();
        return;
      case "who":
        send(ws, this.presence());
        return;
      case "erase":
        // Falla si hoy ya no quedan borrados en KV. Lo que quede caduca solo.
        return conn.owner ? this.erase(ws).catch(() => fail(ws, "rate_limited")) : fail(ws, "not_allowed");
    }
  }

  private allow(ws: WebSocket, message: CloudUp & { t: "allow" }, now: number): void {
    const { kv } = this.ctx.storage;
    const { id, kind, pair } = message;
    const row = this.row(id);
    // Lo de siempre: en cada conexión el PC repite a quién conoce.
    if (row?.kind === kind) return;
    const gone = kv.get<Gone>(goneKey(id));
    if (gone?.sig && gone.pair === pair) {
      send(ws, { t: "gone", id, pair, sig: gone.sig });
      return;
    }
    if (!row && this.size() >= MAX_MEMBERS) return fail(ws, "full");
    if (this.count("changes", now) > DAILY.changes) return fail(ws, "rate_limited");
    if (gone) kv.delete(goneKey(id));
    // La clave no se guarda: el identificador es su resumen y se comprueba al conectar.
    this.sql("INSERT INTO members (id, kind) VALUES (?, ?) ON CONFLICT DO UPDATE SET kind = excluded.kind", id, kind);
    this.broadcastPresence();
  }

  private revoke({ id, pair, sig }: CloudUp & { t: "revoke" }, now: number): void {
    const { kv } = this.ctx.storage;
    const known = this.row(id) !== null;
    // Sin límite: olvidar a alguien tiene que valer siempre, y no puede haber más olvidos que admisiones.
    if (known) {
      this.sql("DELETE FROM members WHERE id = ?", id);
      const all = [...kv.list<Gone>({ prefix: goneKey("") })].sort(([, a], [, b]) => a.at - b.at);
      if (all[0] && all.length >= MAX_GONE) kv.delete(all[0][0]);
      kv.put(goneKey(id), { at: now, ...(pair && sig ? { pair, sig } : {}) } satisfies Gone);
    }
    for (const [other, c] of this.connections(id)) this.drop(other, c, CLOSE.REVOKED, now);
    if (known) this.broadcastPresence();
  }

  /** Borra el grupo entero. `asker`: el PC que lo pidió. */
  private async erase(asker?: WebSocket): Promise<void> {
    // Primero lo de fuera: si falla, aquí queda todo como estaba y se puede repetir.
    const owner = this.owner();
    if (owner) await strike(this.env, owner.id);
    // Desde aquí ya no se atiende a nadie: lo que llegue mientras se borra no encontraría su tabla.
    const everyone = this.connections();
    for (const [ws, conn] of everyone) {
      conn.gone = true;
      save(ws, conn);
    }
    await this.ctx.storage.deleteAll();
    this.usage = null;
    if (asker) send(asker, { t: "erased" });
    for (const [ws] of everyone) close(ws, CLOSE.ERASED);
  }

  override async webSocketClose(ws: WebSocket, _code: number, _reason: string, wasClean: boolean): Promise<void> {
    this.closed(ws, wasClean);
    // Con conexiones hibernables hay que contestar al cierre; si ya se cerró, no hace nada.
    ws.close();
  }

  override async webSocketError(ws: WebSocket): Promise<void> {
    this.closed(ws, false);
  }

  private closed(ws: WebSocket, alive: boolean): void {
    const conn = load(ws);
    if (!conn || conn.gone) return;
    this.forget(ws, conn, alive ? Date.now() : this.lastSeen(ws, conn));
    this.broadcastPresence();
  }

  override async alarm(): Promise<void> {
    if (!this.exists()) return;
    const now = Date.now();
    if (this.sweep(now)) this.broadcastPresence();
    for (const [ws, conn] of this.connections()) this.saveSeen(conn.id, this.lastSeen(ws, conn), SAVE_SEEN_MS);
    if (now >= this.keepUntil(now)) return this.erase();
    await this.schedule(now);
  }

  /**
   * Con dos o más conectados hay a quién avisar de que otro cayó, y se repasa cada poco. Con uno solo no,
   * y la alarma queda para el día en que el grupo sobre. Solo se escribe si hay que adelantarla.
   */
  private async schedule(now: number): Promise<void> {
    const due = this.connections().length >= 2 ? now + REVIEW_MS : this.keepUntil(now);
    const pending = await this.ctx.storage.getAlarm();
    if (pending === null || pending > due) await this.ctx.storage.setAlarm(due);
  }

  /** Hasta cuándo se guarda el grupo si su PC no vuelve. */
  private keepUntil(now: number): number {
    const owner = this.owner();
    if (!owner) return now;
    const here = this.connections(owner.id).length > 0;
    return (here ? now : owner.last_seen) + (this.size() > 1 ? KEEP_MS : KEEP_ALONE_MS);
  }

  /** Pone al día quién sigue vivo. Devuelve si cambió la presencia. */
  private sweep(now: number): boolean {
    let changed = false;
    for (const [ws, conn] of this.connections()) {
      const seen = this.lastSeen(ws, conn);
      if (now - seen >= silenceLimit(conn)) {
        this.drop(ws, conn, CLOSE.STALE, seen);
        changed = true;
      } else if (conn.farewellAt !== null && seen - conn.farewellAt >= STILL_HERE_MS) {
        // Se despidió pero sigue latiendo: el apagado se canceló o ya volvió de suspensión.
        conn.farewellAt = null;
        save(ws, conn);
        this.sql("UPDATE members SET farewell = NULL WHERE id = ?", conn.id);
        changed = true;
      }
    }
    return changed;
  }

  private drop(ws: WebSocket, conn: Conn, code: number, seen: number): void {
    this.forget(ws, conn, seen);
    close(ws, code);
  }

  private forget(ws: WebSocket, conn: Conn, seen: number): void {
    conn.gone = true;
    save(ws, conn);
    this.saveSeen(conn.id, seen, SEEN_SLACK_MS);
  }

  private saveSeen(id: string, seen: number, slack: number): void {
    this.sql("UPDATE members SET last_seen = ?1 WHERE id = ?2 AND last_seen < ?1 - ?3", seen, id, slack);
  }

  // --- Quién hay

  /** Hasta que entra su PC, un grupo no tiene ni tabla. */
  private exists(): boolean {
    return this.sql("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'members'").toArray().length > 0;
  }

  private create(id: string, now: number): void {
    this.sql(
      `CREATE TABLE IF NOT EXISTS members (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        last_seen INTEGER NOT NULL DEFAULT 0,
        farewell TEXT
      )`,
    );
    this.sql("INSERT INTO members (id, kind, last_seen) VALUES (?, 'pc', ?) ON CONFLICT DO NOTHING", id, now);
  }

  private row(id: string): Row | null {
    if (!this.exists()) return null;
    return this.sql<Row>("SELECT * FROM members WHERE id = ?", id).toArray()[0] ?? null;
  }

  /** El PC del grupo: el primero en entrar en la tabla, y el único que no puede salir. */
  private owner(): Row | null {
    return this.sql<Row>("SELECT * FROM members ORDER BY rowid LIMIT 1").toArray()[0] ?? null;
  }

  private size(): number {
    return this.sql<{ n: number }>("SELECT count(*) AS n FROM members").one().n;
  }

  private whyNot(id: string): Why {
    if (!this.exists()) return "group";
    return this.ctx.storage.kv.get(goneKey(id)) ? "revoked" : "member";
  }

  private connections(id?: string): [WebSocket, Conn][] {
    const found: [WebSocket, Conn][] = [];
    for (const ws of this.ctx.getWebSockets()) {
      const conn = load(ws);
      if (conn && !conn.gone && (id === undefined || conn.id === id)) found.push([ws, conn]);
    }
    return found;
  }

  private lastSeen(ws: WebSocket, conn: Conn): number {
    return Math.max(conn.seen, this.ctx.getWebSocketAutoResponseTimestamp(ws)?.getTime() ?? 0);
  }

  private presence(): CloudDown {
    const connected = new Map(this.connections().map(([ws, conn]) => [conn.id, { ws, conn }]));
    const rows = this.sql<Row>("SELECT id, kind, last_seen, farewell FROM members ORDER BY rowid");
    const members = rows.toArray().map((row): MemberPresence => {
      const live = connected.get(row.id);
      return {
        id: row.id,
        kind: row.kind,
        online: live !== undefined && live.conn.farewellAt === null,
        last_seen_ms: live ? this.lastSeen(live.ws, live.conn) : row.last_seen,
        farewell: row.farewell,
      };
    });
    return { t: "presence", members };
  }

  private broadcastPresence(): void {
    const presence = this.presence();
    for (const [ws] of this.connections()) send(ws, presence);
  }

  // --- Cuánto gasta

  /**
   * Suma uno y devuelve cuántos van hoy. Las conexiones y los cambios se apuntan siempre: una red que corta cada poco
   * deja que el objeto se duerma entre una y otra, y al despertar no recordaría la anterior. Los mensajes, de tanto en
   * tanto: quien habla tan poco que el objeto se duerme no llega al tope. Pasado el cupo ya no se apuntan: quien
   * insistiera gastaría una fila cada vez, y las filas son de todos.
   */
  private count(what: "messages" | "connections" | "changes", now: number): number {
    const { kv } = this.ctx.storage;
    const day = Math.floor(now / DAY_MS);
    this.usage ??= kv.get<Usage>("uso") ?? null;
    if (this.usage?.day !== day) this.usage = { day, messages: 0, connections: 0, changes: 0 };
    this.usage[what] += 1;
    const used = this.usage[what];
    if (what === "messages" ? used % SAVE_MESSAGES_EVERY === 0 : used <= DAILY[what] + 1) kv.put("uso", this.usage);
    return used;
  }

  /** Pasado el cupo del día, si toca dejar pasar uno. */
  private slowly(now: number): boolean {
    const { tokens, at } = this.slow;
    const filled = Math.min(SLOW_BURST, tokens + (Math.max(0, now - at) * SLOW_PER_SECOND) / 1000);
    this.slow = { tokens: filled < 1 ? filled : filled - 1, at: now };
    return filled >= 1;
  }

  private sql<T extends Record<string, SqlStorageValue>>(query: string, ...args: SqlStorageValue[]) {
    return this.ctx.storage.sql.exec<T>(query, ...args);
  }
}

const goneKey = (id: string) => `gone:${id}`;

/**
 * Cuánto puede callar un equipo antes de darlo por caído. El ayudante, enchufado, no duerme, y su
 * silencio le dice al celular que en casa no hay luz o internet: conviene notarlo pronto.
 */
function silenceLimit({ kind }: Conn): number {
  return kind === "phone" ? PHONE_SILENCE_MS : OFFLINE_AFTER_MS;
}

function load(ws: WebSocket): Conn | null {
  return ws.deserializeAttachment() as Conn | null;
}

function save(ws: WebSocket, conn: Conn): void {
  ws.serializeAttachment(conn);
}

function close(ws: WebSocket, code: number): void {
  try {
    ws.close(code);
  } catch {
    // El otro extremo ya la había cerrado.
  }
}

function send(ws: WebSocket, message: CloudDown): boolean {
  try {
    ws.send(JSON.stringify(message));
    return true;
  } catch {
    // Se cerró entre medias; el aviso de cierre actualizará la presencia.
    return false;
  }
}

function fail(ws: WebSocket, code: ErrorCode): void {
  send(ws, { t: "error", code });
}

function byteLength(raw: string | ArrayBuffer): number {
  if (typeof raw !== "string") return raw.byteLength;
  // Cada unidad UTF-16 ocupa al menos un byte: evita codificar textos enormes.
  return raw.length > MAX_MESSAGE_BYTES ? raw.length : new TextEncoder().encode(raw).length;
}
