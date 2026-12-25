import { evictDurableObject, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { afterEach, describe, expect, it, vi } from "vitest";
import { forgetAll } from "../src/groups";
import { OFFLINE_AFTER_MS } from "../src/protocol";
import { Room } from "../src/room";
import { allow, connect, Device, group, request } from "./ayuda";

const HOUR_MS = 3_600_000;
const DAY_MS = 24 * HOUR_MS;
/** Cada cuánto se repasa quién sigue ahí. */
const REVIEW_MS = HOUR_MS / 6;

const closed = (code: number) => ({ t: "closed", code });
const alarmOf = (room: DurableObjectStub<Room>) => runInDurableObject(room, (_, state) => state.storage.getAlarm());

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("reenvia_solo_al_destinatario", () => {
  it("llega intacto, con el remitente real, y nadie más lo ve", async () => {
    const { phone, watcher, pc, pcWs, phoneWs, watcherWs } = await group();
    const d = "Zm9v-_".repeat(300);
    phoneWs.send({ t: "send", to: pc.id, d, from: watcher.id });
    expect(await pcWs.next()).toEqual({ t: "msg", from: phone.id, d });
    phoneWs.send({ t: "send", to: watcher.id, d: "abc" });
    expect(await watcherWs.next()).toEqual({ t: "msg", from: phone.id, d: "abc" });
    for (const ws of [pcWs, phoneWs, watcherWs]) expect(await ws.drain()).toEqual([]);
  });

  it("conserva el orden", async () => {
    const { phone, pcWs, phoneWs } = await group();
    for (let i = 0; i < 10; i++) pcWs.send({ t: "send", to: phone.id, d: `m${i}` });
    for (let i = 0; i < 10; i++) expect(await phoneWs.next()).toMatchObject({ d: `m${i}` });
  });

  it("los grupos no se ven entre sí", async () => {
    const a = await group();
    const b = await group();
    a.phoneWs.send({ t: "send", to: b.pc.id, d: "abc" });
    expect(await a.phoneWs.next()).toEqual({ t: "offline", id: b.pc.id });
    expect(await b.pcWs.drain()).toEqual([]);
  });
});

describe("destinatario_ausente_avisa", () => {
  it("al admitido que no está y al desconocido, igual", async () => {
    const { phone, watcher, pcWs, phoneWs } = await group();
    phoneWs.ws.close(1000);
    await pcWs.presenceOf(phone.id, false);
    pcWs.send({ t: "send", to: phone.id, d: "abc" });
    expect(await pcWs.next()).toEqual({ t: "offline", id: phone.id });
    const stranger = await Device.create("phone");
    pcWs.send({ t: "send", to: stranger.id, d: "abc" });
    expect(await pcWs.next()).toEqual({ t: "offline", id: stranger.id });
    pcWs.send({ t: "send", to: watcher.id, d: "abc" });
    expect(await pcWs.drain()).toEqual([]);
  });

  for (const { kind, silence } of [
    { kind: "watcher", silence: OFFLINE_AFTER_MS },
    { kind: "phone", silence: 30 * 60_000 },
  ] as const) {
    it(`${kind}: tras ${silence / 1000} s sin latir cuenta como ausente al primer envío`, async () => {
      const { pcWs, [kind]: silent } = await group();
      vi.setSystemTime(Date.now() + silence + 1000);
      pcWs.send({ t: "send", to: silent.id, d: "abc" });
      expect(await pcWs.presenceOf(silent.id, false)).toBeDefined();
      expect(await pcWs.next()).toEqual({ t: "offline", id: silent.id });
    });
  }
});

describe("celular_dormido", () => {
  // Vuelve solo cada 15 minutos, y Android puede retrasarlo otros 11.
  const ASLEEP_MS = 27 * 60_000;

  it("conserva su conexión, sigue en línea y le llega lo que le envían", async () => {
    const { pc, phone, watcher, pcWs, phoneWs, room } = await group();
    vi.setSystemTime(Date.now() + ASLEEP_MS);
    // Las tres ocasiones en que se revisa quién sigue vivo.
    pcWs.send({ t: "who" });
    await connect(watcher, pc);
    await runDurableObjectAlarm(room);
    pcWs.send({ t: "send", to: phone.id, d: "abc" });
    const received = await phoneWs.until((v) => v !== "pong" && v.t !== "presence");
    expect(received).toEqual({ t: "msg", from: pc.id, d: "abc" });
    for (const value of await pcWs.drain()) {
      const members = (value as { members: { id: string; online: boolean }[] }).members;
      expect(members.find((m) => m.id === phone.id)?.online).toBe(true);
    }
  });

  it("su silencio no deja la alarma en el pasado, donde saltaría sin parar", async () => {
    const { pcWs, room } = await group();
    vi.setSystemTime(Date.now() + 10 * 60_000);
    await pcWs.drain();
    await runDurableObjectAlarm(room);
    expect(await alarmOf(room)).toBe(Date.now() + REVIEW_MS);
  });

  it("la caída del PC se nota en cuanto alguien despierta al objeto, y si no, en el repaso", async () => {
    for (const how of ["pregunta", "repaso"] as const) {
      const { pc, phone, phoneWs, room } = await group();
      vi.setSystemTime(Date.now() + OFFLINE_AFTER_MS + 1000);
      if (how === "pregunta") phoneWs.send({ t: "who" });
      else {
        vi.setSystemTime((await alarmOf(room))!);
        phoneWs.send("ping");
        await runDurableObjectAlarm(room);
      }
      expect(await phoneWs.until((v) => typeof v !== "string" && v.t === "presence")).toBeDefined();
      phoneWs.send({ t: "who" });
      expect(await phoneWs.presenceOf(pc.id, false)).toMatchObject({ farewell: null });
      expect(phone.kind).toBe("phone");
      vi.useRealTimers();
    }
  });
});

describe("despedida_y_motivo_en_presencia", () => {
  for (const reason of ["shutdown", "restart", "suspend", "service_stop"]) {
    it(`${reason}: se ve al instante y se conserva tras cerrar`, async () => {
      const { pc, pcWs, phoneWs } = await group();
      pcWs.send({ t: "farewell", reason });
      expect(await phoneWs.presenceOf(pc.id, false)).toMatchObject({ farewell: reason });
      // Quien se despide también lo recibe: es la confirmación de que llegó.
      expect(await pcWs.presenceOf(pc.id, false)).toMatchObject({ farewell: reason });
      phoneWs.send({ t: "send", to: pc.id, d: "abc" });
      expect(await phoneWs.next()).toEqual({ t: "offline", id: pc.id });
      pcWs.ws.close(1000);
      phoneWs.send({ t: "who" });
      expect(await phoneWs.presenceOf(pc.id, false)).toMatchObject({ farewell: reason });
    });
  }

  it("caer sin despedirse no inventa motivo, y volver borra el anterior", async () => {
    const { pc, pcWs, phoneWs } = await group();
    pcWs.send({ t: "farewell", reason: "restart" });
    await phoneWs.presenceOf(pc.id, false);
    const back = await connect(pc, pc);
    expect(await phoneWs.presenceOf(pc.id, true)).toMatchObject({ farewell: null });
    back.ws.close(1000);
    expect(await phoneWs.presenceOf(pc.id, false)).toMatchObject({ farewell: null });
  });

  it("si tras despedirse sigue latiendo más de un minuto, vuelve a estar en línea", async () => {
    const { pc, pcWs, phoneWs, room } = await group();
    // La despedida ocurre hace 61 s; el latido es de ahora.
    vi.setSystemTime(Date.now() - 61_000);
    pcWs.send({ t: "farewell", reason: "shutdown" });
    await phoneWs.presenceOf(pc.id, false);
    vi.useRealTimers();
    for (const ws of [pcWs, phoneWs]) {
      ws.send("ping");
      await ws.until((v) => v === "pong");
    }
    expect(await runDurableObjectAlarm(room)).toBe(true);
    expect(await phoneWs.presenceOf(pc.id, true)).toMatchObject({ farewell: null });
  });
});

describe("presencia", () => {
  it("se recibe al conectar, al pedirla y cuando cambia; solo la pide uno, solo le llega a él", async () => {
    const { watcher, pcWs, phoneWs, watcherWs } = await group();
    phoneWs.send({ t: "who" });
    const all = await phoneWs.next();
    expect(all).toMatchObject({ t: "presence" });
    expect(await pcWs.drain()).toEqual([]);
    watcherWs.ws.close(1000);
    expect(await pcWs.presenceOf(watcher.id, false)).toMatchObject({ kind: "watcher" });
    expect(await phoneWs.presenceOf(watcher.id, false)).toBeDefined();
  });

  it("la alarma da por caído a quien no late y conserva su última señal", async () => {
    const { pc, phone, pcWs, phoneWs, room } = await group();
    const start = Date.now();
    for (const ws of [pcWs, phoneWs]) {
      ws.send("ping");
      await ws.until((v) => v === "pong");
    }
    vi.setSystemTime(start + OFFLINE_AFTER_MS - 5000);
    expect(await runDurableObjectAlarm(room)).toBe(true);
    phoneWs.send({ t: "who" });
    expect(await phoneWs.presenceOf(pc.id, true)).toBeDefined();

    // El celular acaba de hablar; el PC lleva demasiado en silencio.
    vi.setSystemTime(start + OFFLINE_AFTER_MS + 10_000);
    expect(await runDurableObjectAlarm(room)).toBe(true);
    const lost = await phoneWs.presenceOf(pc.id, false);
    expect(lost.farewell).toBeNull();
    // El latido lo fecha el sistema, y con el equipo ocupado su reloj no va a la par del de la prueba.
    expect(Math.abs(lost.last_seen_ms - start)).toBeLessThan(5000);
    expect(await pcWs.until((v) => typeof v !== "string" && v.t === "closed")).toEqual(closed(4000));
    phoneWs.send({ t: "who" });
    expect(await phoneWs.presenceOf(phone.id, true)).toBeDefined();
  });

  it("la última señal de quien sigue conectado se apunta cada seis horas, y no en cada repaso", async () => {
    const { pc, pcWs, phoneWs, room } = await group();
    const start = Date.now();
    const stored = () =>
      runInDurableObject(room, (_, state) =>
        state.storage.sql.exec<{ last_seen: number }>("SELECT last_seen FROM members WHERE id = ?", pc.id).one().last_seen,
      );
    const first = await stored();
    // El PC sigue hablando cada poco; el celular, dormido, también vuelve de vez en cuando.
    for (let later = REVIEW_MS / 2; later <= 7 * HOUR_MS; later += REVIEW_MS / 2) {
      vi.setSystemTime(start + later);
      for (const ws of [pcWs, phoneWs]) ws.send({ t: "who" });
      await phoneWs.presenceOf(pc.id, true);
      await runDurableObjectAlarm(room);
      const saved = await stored();
      if (later < 6 * HOUR_MS) expect(saved).toBe(first);
      else expect(saved).toBeGreaterThanOrEqual(start + 6 * HOUR_MS);
    }
  });

  it("solo se repasa si hay a quién avisar", async () => {
    const { pc, watcher, pcWs, phoneWs, watcherWs, room } = await group();
    const alarm = () => alarmOf(room);
    expect((await alarm())! - Date.now()).toBeLessThanOrEqual(REVIEW_MS);
    expect((await alarm())! - Date.now()).toBeGreaterThan(REVIEW_MS - 10_000);
    pcWs.ws.close(1000);
    await phoneWs.presenceOf(pc.id, false);
    watcherWs.ws.close(1000);
    await phoneWs.presenceOf(watcher.id, false);
    // La pendiente salta una vez más, y ya no se repite.
    await runDurableObjectAlarm(room);
    expect((await alarm())! - Date.now()).toBeGreaterThan(179 * DAY_MS);
    await connect(pc, pc);
    expect((await alarm())! - Date.now()).toBeLessThanOrEqual(REVIEW_MS);
  });
});

describe("caducidad", () => {
  const tables = (room: DurableObjectStub<Room>) =>
    runInDurableObject(room, (_, state) => state.storage.sql.exec("SELECT name FROM sqlite_master WHERE name = 'members'").toArray().length);

  it("a los 180 días sin su PC, el grupo se borra y el celular que quedaba se desconecta", async () => {
    const { pc, pcWs, phoneWs, watcherWs, room } = await group();
    pcWs.ws.close(1000);
    await phoneWs.presenceOf(pc.id, false);
    watcherWs.ws.close(1000);
    const start = Date.now();
    vi.setSystemTime(start + 179 * DAY_MS);
    phoneWs.send("ping");
    phoneWs.send({ t: "who" });
    await phoneWs.presenceOf(pc.id, false);
    await runDurableObjectAlarm(room);
    expect(await tables(room)).toBe(1);
    vi.setSystemTime(start + 180 * DAY_MS + 1);
    phoneWs.send({ t: "who" });
    await phoneWs.presenceOf(pc.id, false);
    await runDurableObjectAlarm(room);
    expect(await tables(room)).toBe(0);
    expect(await phoneWs.until((v) => v !== "pong" && v.t === "closed")).toEqual(closed(4010));
  });

  it("un PC que nunca unió a nadie, a los siete; si está conectado, nunca", async () => {
    const pc = await Device.create("pc");
    const room = env.ROOMS.getByName(pc.id);
    const ws = await connect(pc, pc);
    await ws.presenceOf(pc.id, true);
    const start = Date.now();
    vi.setSystemTime(start + 8 * DAY_MS);
    ws.send({ t: "who" });
    await ws.presenceOf(pc.id, true);
    await runDurableObjectAlarm(room);
    expect(await tables(room)).toBe(1);
    ws.ws.close(1000);
    await vi.waitFor(async () => expect(await runInDurableObject(room, (_, state) => state.getWebSockets().length)).toBe(0));
    vi.setSystemTime(start + 16 * DAY_MS);
    await runDurableObjectAlarm(room);
    expect(await tables(room)).toBe(0);
  });
});

describe("conexión repetida", () => {
  it("la nueva sustituye a la vieja sin que el equipo parezca desconectarse", async () => {
    const { pc, phone, pcWs, phoneWs } = await group();
    const fresh = await connect(phone, pc);
    expect(await phoneWs.until((v) => typeof v !== "string" && v.t === "closed")).toEqual(closed(4001));
    await fresh.presenceOf(phone.id, true);
    pcWs.send({ t: "send", to: phone.id, d: "abc" });
    expect(await fresh.next()).toEqual({ t: "msg", from: pc.id, d: "abc" });
    for (const value of await pcWs.drain()) {
      const members = (value as { members: { id: string; online: boolean }[] }).members;
      expect(members.find((m) => m.id === phone.id)?.online).toBe(true);
    }
  });
});

describe("revocar_cierra_su_conexion", () => {
  it("corta, desaparece de la presencia y no puede volver", async () => {
    const { pc, phone, pcWs, phoneWs, watcherWs } = await group();
    pcWs.send({ t: "revoke", id: phone.id });
    expect(await phoneWs.until((v) => typeof v !== "string" && v.t === "closed")).toEqual(closed(4003));
    const value = await watcherWs.next();
    expect(value).toMatchObject({ t: "presence" });
    expect(JSON.stringify(value)).not.toContain(phone.id);
    expect((await request(await phone.auth(pc))).status).toBe(403);
    // Admitirlo otra vez lo deja entrar. El Worker aún recuerda un rato que no.
    forgetAll();
    pcWs.send(allow(phone));
    await pcWs.drain();
    await connect(phone, pc);
  });

  it("lo que ya venía en camino del expulsado se descarta", async () => {
    const { pc, phone, pcWs, room } = await group();
    await runInDurableObject(room, (instance, state) => {
      const socket = (id: string) => state.getWebSockets().find((ws) => ws.deserializeAttachment().id === id)!;
      const late = socket(phone.id);
      instance.webSocketMessage(socket(pc.id), JSON.stringify({ t: "revoke", id: phone.id }));
      instance.webSocketMessage(late, JSON.stringify({ t: "send", to: pc.id, d: "abc" }));
    });
    expect((await pcWs.drain()).filter((v) => v !== "pong" && v.t === "msg")).toEqual([]);
  });

  it("solo el dueño admite y expulsa", async () => {
    const { phone, watcher, pc, phoneWs, watcherWs } = await group();
    const friend = await Device.create("phone");
    phoneWs.send(allow(friend));
    expect(await phoneWs.next()).toEqual({ t: "error", code: "not_allowed" });
    phoneWs.send({ t: "revoke", id: watcher.id });
    expect(await phoneWs.next()).toEqual({ t: "error", code: "not_allowed" });
    phoneWs.send({ t: "revoke", id: phone.id });
    expect(await phoneWs.next()).toEqual({ t: "error", code: "not_allowed" });
    expect(await watcherWs.drain()).toEqual([]);
    expect((await request(await friend.auth(pc))).status).toBe(403);
  });

  it("el dueño no puede expulsarse ni cambiarse a sí mismo", async () => {
    const { pc, pcWs } = await group();
    pcWs.send({ t: "revoke", id: pc.id });
    expect(await pcWs.next()).toEqual({ t: "error", code: "bad_message" });
    pcWs.send(allow(pc, { kind: "phone" }));
    expect(await pcWs.next()).toEqual({ t: "error", code: "bad_message" });
  });

  it("admitir de nuevo a quien ya estaba no molesta a nadie", async () => {
    const { phone, pcWs, phoneWs } = await group();
    pcWs.send(allow(phone));
    expect(await pcWs.drain()).toEqual([]);
    expect(await phoneWs.drain()).toEqual([]);
  });
});

describe("límites", () => {
  it("2 KB como máximo: cabe el sobre más largo, de 1.200 bytes", async () => {
    const { phone, pcWs, phoneWs } = await group();
    const frame = (size: number) => {
      const empty = JSON.stringify({ t: "send", to: phone.id, d: "" }).length;
      return JSON.stringify({ t: "send", to: phone.id, d: "a".repeat(size - empty) });
    };
    pcWs.send(frame(2048));
    expect(await phoneWs.next()).toMatchObject({ t: "msg" });
    pcWs.send(frame(2049));
    expect(await pcWs.next()).toEqual({ t: "error", code: "too_large" });
    // Cuentan los bytes, no los caracteres.
    pcWs.send("ñ".repeat(1025));
    expect(await pcWs.next()).toEqual({ t: "error", code: "too_large" });
    expect(await phoneWs.drain()).toEqual([]);
  });

  it("lo binario y lo deforme se rechazan sin cerrar", async () => {
    const { phone, pcWs, phoneWs } = await group();
    pcWs.ws.send(new Uint8Array([1, 2, 3]));
    expect(await pcWs.next()).toEqual({ t: "error", code: "bad_message" });
    pcWs.send('{"t":"nada"}');
    expect(await pcWs.next()).toEqual({ t: "error", code: "bad_message" });
    pcWs.send({ t: "send", to: phone.id, d: "abc" });
    expect(await phoneWs.next()).toMatchObject({ d: "abc" });
  });

  it("treinta de golpe al conectar, dos por segundo después, y sesenta como mucho", async () => {
    const { phone, pcWs, phoneWs } = await group();
    const start = Date.now() + 1000;
    const flood = async (at: number, count: number) => {
      vi.setSystemTime(at);
      for (let i = 0; i < count; i++) phoneWs.send("{}");
      const got = await phoneWs.drain().catch(() => []);
      return got.filter((v) => v !== "pong" && v.t === "error" && v.code === "bad_message").length;
    };
    // `drain` gasta uno: no se le contesta hasta que vuelva a haber sitio.
    vi.setSystemTime(start - 1000);
    for (let i = 0; i < 100; i++) phoneWs.send("{}");
    for (let i = 0; i < 30; i++) expect(await phoneWs.next()).toMatchObject({ code: "bad_message" });
    // Un solo aviso por segundo, para no contestar a una avalancha con otra.
    expect(await phoneWs.next()).toEqual({ t: "error", code: "rate_limited" });
    // El límite de uno no afecta a los demás.
    pcWs.send({ t: "send", to: phone.id, d: "abc" });
    expect(await phoneWs.next()).toMatchObject({ d: "abc" });
    // En tres segundos, seis: cinco y el que gasta `drain`.
    expect(await flood(start + 2_000, 5)).toBe(5);
    expect(await flood(start + 50_000, 59)).toBe(59);
  });

  it("a quien insiste pasado el límite se le cierra", async () => {
    const { phone, phoneWs, pcWs } = await group();
    vi.setSystemTime(Date.now() + 1000);
    for (let i = 0; i < 260; i++) phoneWs.send("{}");
    expect(await phoneWs.until((v) => typeof v !== "string" && v.t === "closed")).toEqual(closed(4008));
    await pcWs.presenceOf(phone.id, false);
  });

  it("pasado el cupo del día se va despacio, pero no se corta", async () => {
    const { pc, phone, phoneWs, pcWs, room } = await group();
    await runInDurableObject(room, (instance) => {
      const day = Math.floor(Date.now() / DAY_MS);
      (instance as unknown as { usage: unknown }).usage = { day, messages: 30_000, connections: 0, changes: 0 };
    });
    // El tiempo justo para que la conexión tenga su propio cupo lleno.
    vi.setSystemTime(Date.now() + 30_000);
    await pcWs.drain();
    await phoneWs.drain();
    for (let i = 0; i < 40; i++) phoneWs.send({ t: "send", to: pc.id, d: "abc" });
    expect(await phoneWs.until((v) => v !== "pong" && v.t === "error")).toEqual({ t: "error", code: "rate_limited" });
    // Preguntar quién hay no gasta ese cupo, y su respuesta dice que ya se atendió todo lo anterior.
    phoneWs.send({ t: "who" });
    await phoneWs.presenceOf(pc.id, true);
    vi.setSystemTime(Date.now() + 2_000);
    phoneWs.send({ t: "send", to: pc.id, d: "otro" });
    let passed = 0;
    await pcWs.until((v) => {
      if (v !== "pong" && v.t === "msg" && v.from === phone.id) passed += 1;
      return v !== "pong" && v.t === "msg" && v.d === "otro";
    });
    // De los cuarenta pasan unos treinta, y después uno cada dos segundos.
    expect(passed).toBeGreaterThanOrEqual(28);
    expect(passed).toBeLessThanOrEqual(31);
  });

  /** Cada fila escrita sale de las 100.000 diarias de todos: con un solo PC inventado bastaría para agotarlas. */
  it("pasado el cupo de cambios o de conexiones, insistir no escribe nada, aunque el objeto se duerma", async () => {
    const pc = await Device.create("pc");
    const pcWs = await connect(pc, pc);
    await pcWs.drain();
    const room = env.ROOMS.getByName(pc.id);
    const day = Math.floor(Date.now() / DAY_MS);
    await runInDurableObject(room, (_, { storage }) => storage.kv.put("uso", { day, messages: 0, connections: 1000, changes: 200 }));
    await evictDurableObject(room);
    const saved = new Set<string>();
    for (let round = 0; round < 3; round++) {
      vi.setSystemTime(Date.now() + 30_000);
      for (let i = 0; i < 20; i++) pcWs.send({ t: "farewell", reason: "shutdown" });
      pcWs.send(allow(await Device.create("phone")));
      expect(await pcWs.drain()).toContainEqual({ t: "error", code: "rate_limited" });
      const headers = { Upgrade: "websocket", "x-mirror-member": JSON.stringify({ id: pc.id, owner: true }) };
      expect(await (await room.fetch("https://room/", { headers })).text()).toBe("limit");
      // La cuenta de mensajes sube con cada uno: si algo se hubiera escrito, lo guardado sería otra cosa.
      saved.add(JSON.stringify(await runInDurableObject(room, (_, { storage }) => storage.kv.get("uso"))));
      if (round === 1) await evictDurableObject(room);
    }
    expect([...saved]).toHaveLength(1);
  });

  it("dieciséis equipos por grupo, con el PC", async () => {
    const pc = await Device.create("pc");
    const pcWs = await connect(pc, pc);
    for (let i = 0; i < 16; i++) {
      const d = await Device.create("phone");
      pcWs.send(allow(d));
    }
    expect(await pcWs.until((v) => v !== "pong" && v.t === "error")).toEqual({ t: "error", code: "full" });
  });
});

describe("sobrevive_a_la_hibernacion", () => {
  it("siguen las conexiones, las identidades, los permisos y la última señal", async () => {
    const { pc, phone, pcWs, phoneWs, room } = await group();
    await evictDurableObject(room);
    phoneWs.send({ t: "send", to: pc.id, d: "abc" });
    expect(await pcWs.next()).toEqual({ t: "msg", from: phone.id, d: "abc" });
    await evictDurableObject(room);
    phoneWs.send({ t: "revoke", id: pc.id });
    expect(await phoneWs.next()).toEqual({ t: "error", code: "not_allowed" });
    await evictDurableObject(room);
    pcWs.send({ t: "farewell", reason: "suspend" });
    await phoneWs.presenceOf(pc.id, false);
    await evictDurableObject(room);
    phoneWs.send({ t: "who" });
    expect(await phoneWs.presenceOf(pc.id, false)).toMatchObject({ farewell: "suspend" });
  });

  it("el latido se contesta sin despertar al objeto y cuenta como señal de vida", async () => {
    const { pc, pcWs, phoneWs, room } = await group();
    // El PC habló por última vez hace dos minutos; solo el latido lo mantiene vivo.
    vi.setSystemTime(Date.now() - 120_000);
    pcWs.send({ t: "who" });
    await pcWs.presenceOf(pc.id, true);
    vi.useRealTimers();
    await evictDurableObject(room);
    const handler = vi.spyOn(Room.prototype, "webSocketMessage");
    const before = Date.now();
    pcWs.send("ping");
    await pcWs.until((v) => v === "pong");
    expect(handler).not.toHaveBeenCalled();
    vi.setSystemTime(before + 40_000);
    phoneWs.send({ t: "who" });
    const alive = await phoneWs.presenceOf(pc.id, true);
    expect(alive.last_seen_ms).toBeGreaterThanOrEqual(before - 1000);
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("los miembros siguen admitidos aunque el objeto se reinicie y corte a todos", async () => {
    const { pc, phone, room } = await group();
    await evictDurableObject(room, { webSockets: "close" });
    const back = await connect(phone, pc);
    expect(await back.presenceOf(pc.id, false)).toBeDefined();
  });
});

it("no guarda contenidos, claves ni direcciones", async () => {
  const { pc, phone, pcWs, phoneWs } = await group();
  phoneWs.send({ t: "send", to: pc.id, d: "contenido-secreto" });
  await pcWs.next();
  const stored = await runInDurableObject(env.ROOMS.getByName(pc.id), async (_, state) => {
    const tables = state.storage.sql
      .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT GLOB '_cf_*'")
      .toArray();
    const rows = tables.flatMap(({ name }) => state.storage.sql.exec(`SELECT * FROM "${name}"`).toArray());
    return JSON.stringify([rows, [...(await state.storage.list())]]);
  });
  expect(stored).toContain(phone.id);
  for (const secret of ["contenido-secreto", phone.pk, pc.pk]) expect(stored).not.toContain(secret);
});
