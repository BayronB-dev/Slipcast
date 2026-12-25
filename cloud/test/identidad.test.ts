import { evictDurableObject, listDurableObjectIds, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { forgetAll } from "../src/groups";
import { PING_SECS } from "../src/protocol";
import { Room } from "../src/room";
import { allow, base64url, Client, connect, Device, PAIR, request, SERVER } from "./ayuda";

const MIN = 60_000;

beforeEach(async () => {
  forgetAll();
  await env.GRUPOS.delete("ajustes");
});
afterEach(() => void vi.useRealTimers());

const why = (response: Response) => [response.status, response.headers.get("x-mirror-why")];
/** Cuántos objetos hay y cuántas veces se ha llamado a alguno. */
const visits = vi.spyOn(Room.prototype, "fetch");
const objects = async () => [(await listDurableObjectIds(env.ROOMS)).length, visits.mock.calls.length];

/** Un PC conectado con un celular ya admitido. */
async function pair() {
  const pc = await Device.create("pc");
  const phone = await Device.create("phone");
  const pcWs = await connect(pc, pc);
  pcWs.send(allow(phone));
  await pcWs.drain();
  return { pc, phone, pcWs, room: env.ROOMS.getByName(pc.id) };
}

describe("cada uno entra con lo suyo", () => {
  it("el PC se da de alta solo y le dicen cada cuánto latir", async () => {
    const pc = await Device.create("pc");
    const response = await request(await pc.auth(pc));
    expect(response.status).toBe(101);
    expect(response.headers.get("x-mirror-ping")).toBe(String(PING_SECS));
    await new Client(response.webSocket!).presenceOf(pc.id, true);
    expect(await env.GRUPOS.get(`g:${pc.id}`)).toBe("1");
  });

  it("el celular entra con el pase de su PC, y habla con él", async () => {
    const { pc, phone, pcWs } = await pair();
    const phoneWs = await connect(phone, pc);
    await phoneWs.presenceOf(pc.id, true);
    await pcWs.presenceOf(phone.id, true);
    phoneWs.send({ t: "send", to: pc.id, d: "abc" });
    expect(await pcWs.next()).toEqual({ t: "msg", from: phone.id, d: "abc" });
  });
});

describe("a un extraño se le contesta sin despertar a nadie", () => {
  it("sin pase, con el de otro PC o con el de otro equipo", async () => {
    const { pc, phone } = await pair();
    const stranger = await Device.create("phone");
    const otherPc = await Device.create("pc");
    const before = await objects();
    for (const changes of [
      { pass: undefined },
      { pass: await otherPc.passFor(stranger) },
      { pass: await pc.passFor(phone) },
      { pass: "A".repeat(86) },
    ]) {
      expect(why(await request(await stranger.auth(pc, { changes })))).toEqual([401, "pass"]);
    }
    expect(await objects()).toEqual(before);
  });

  it("un grupo inventado, con su pase bien firmado, tampoco", async () => {
    const [fake, phone] = [await Device.create("pc"), await Device.create("phone")];
    const before = await objects();
    const response = await request(await phone.auth(fake));
    expect(why(response)).toEqual([403, "group"]);
    expect(await objects()).toEqual(before);
  });

  it("la firma vale para un servidor y un tipo de equipo", async () => {
    const { pc, phone } = await pair();
    const now = Date.now();
    const good = await phone.auth(pc, { tsMs: now });
    const bad = [
      await phone.auth(pc, { server: "otro.test" }),
      await phone.auth(pc, { changes: { kind: "watcher" } }),
      await phone.auth(pc, { changes: { kind: "pc" } }),
      await phone.auth(pc, { tsMs: now, changes: { ts_ms: now + 1 } }),
      await phone.auth(pc, { changes: { v: 1 } }),
      await phone.auth(pc, { changes: { pc: phone.pk } }),
      base64url("{}"),
      "%",
      null,
    ];
    for (const header of bad) expect(why(await request(header)), String(header).slice(0, 30)).toEqual([401, "auth"]);
    expect(why(await request(good, { server: "otro.test" }))).toEqual([401, "auth"]);
  });
});

it("quien vuelve a entrar no molesta a los demás, salvo que de paso se note que otro cayó", async () => {
  const { pc, phone, pcWs } = await pair();
  const other = await Device.create("phone");
  pcWs.send(allow(other));
  await pcWs.drain();
  await connect(phone, pc);
  const otherWs = await connect(other, pc);
  await otherWs.presenceOf(phone.id, true);
  await pcWs.presenceOf(other.id, true);
  await connect(phone, pc);
  expect(await otherWs.drain()).toEqual([]);
  expect(await pcWs.drain()).toEqual([]);
  // El PC lleva más de dos minutos callado.
  vi.setSystemTime(Date.now() + 131_000);
  await connect(phone, pc);
  expect(await otherWs.presenceOf(pc.id, false)).toMatchObject({ farewell: null });
});

describe("quién puede entrar lo decide el PC", () => {
  it("con pase pero sin admitir, no; admitido, sí; olvidado, nunca más", async () => {
    const { pc, pcWs, phone } = await pair();
    const friend = await Device.create("phone");
    const early = await request(await friend.auth(pc));
    // Sin plazo: quien se acaba de unir puede llegar un instante antes que el aviso de su PC.
    expect([...why(early), early.headers.get("retry-after")]).toEqual([403, "member", null]);
    const sig = await pc.sign(`mirror-fuera|${pc.id}|${phone.id}|${PAIR}`);
    pcWs.send({ t: "revoke", id: phone.id, pair: PAIR, sig });
    await pcWs.drain();
    const refused = await request(await phone.auth(pc));
    expect([...why(refused), refused.headers.get("retry-after")]).toEqual([403, "revoked", "21600"]);
    const before = await objects();
    expect(why(await request(await phone.auth(pc)))).toEqual([429, "limit"]);
    expect(await objects()).toEqual(before);
  });

  it("un PC restaurado de una copia vieja se entera de a quién había olvidado", async () => {
    const { pc, pcWs, phone } = await pair();
    const sig = await pc.sign(`mirror-fuera|${pc.id}|${phone.id}|${PAIR}`);
    pcWs.send({ t: "revoke", id: phone.id, pair: PAIR, sig });
    await pcWs.drain();
    // La copia aún lo tiene por unido, desde antes de olvidarlo.
    const restored = await connect(pc, pc);
    restored.send(allow(phone));
    expect(await restored.until((v) => typeof v !== "string" && v.t === "gone")).toEqual({ t: "gone", id: phone.id, pair: PAIR, sig });
    expect(why(await request(await phone.auth(pc)))).toEqual([403, "revoked"]);
    // Unirse otra vez es otra unión, y vale.
    restored.send(allow(phone, { pair: "otra-unionx" }));
    await restored.drain();
    vi.setSystemTime(Date.now() + 61_000);
    await connect(phone, pc);
  });

  it("que un PC lo olvide no le cierra la puerta de otro, ni la de ese PC a los suyos", async () => {
    const { pc, phone, pcWs } = await pair();
    const office = await Device.create("pc");
    const officeWs = await connect(office, office);
    officeWs.send(allow(phone));
    await officeWs.drain();
    pcWs.send({ t: "revoke", id: phone.id });
    await pcWs.drain();
    expect(why(await request(await phone.auth(pc)))).toEqual([403, "revoked"]);
    await connect(phone, office);
    await connect(pc, pc);
  });

  it("lo que cada uno es lo dice el PC", async () => {
    const { pc, pcWs } = await pair();
    const helper = await Device.create("watcher");
    pcWs.send(allow(helper, { kind: "phone" }));
    await pcWs.drain();
    await connect(helper, pc);
    expect(await pcWs.presenceOf(helper.id, true)).toMatchObject({ kind: "phone" });
  });
});

describe("altas e interruptores", () => {
  const set = async (value: unknown) => {
    await env.GRUPOS.put("ajustes", JSON.stringify(value));
    forgetAll();
  };

  it("en pausa no entra ningún PC nuevo, y los de antes no lo notan", async () => {
    const { pc, phone } = await pair();
    await set({ altas: false });
    const before = await objects();
    const newcomer = await Device.create("pc");
    const response = await request(await newcomer.auth(newcomer));
    expect([...why(response), response.headers.get("retry-after")]).toEqual([503, "closed", "3600"]);
    expect(await objects()).toEqual(before);
    await connect(pc, pc);
    await connect(phone, pc);
  });

  it("una errata al escribirlos no deja a todos fuera", async () => {
    const { pc } = await pair();
    for (const text of ["", "{altas:false}", "null", "5", '"si"', '{"bloqueados":null}', '{"bloqueados":{"id":1}}', '{"altas":"no"}']) {
      await env.GRUPOS.put("ajustes", text);
      forgetAll();
      expect((await request(await pc.auth(pc))).status, text).toBe(101);
    }
  });

  it("un bloqueado no entra, sea el grupo o un equipo", async () => {
    const { pc, phone } = await pair();
    await set({ bloqueados: [phone.id] });
    expect(why(await request(await phone.auth(pc)))).toEqual([403, "blocked"]);
    await connect(pc, pc);
    await set({ bloqueados: [pc.id] });
    expect(why(await request(await pc.auth(pc)))).toEqual([403, "blocked"]);
  });

  it("desde una misma red, cinco PC nuevos por minuto; desde otra, no estorba", async () => {
    const enter = async (ip: string) => {
      const pc = await Device.create("pc");
      return (await request(await pc.auth(pc), { ip })).status;
    };
    for (const sameNetwork of [
      Array<string>(6).fill("203.0.113.7"),
      // Una red /64 se escribe de muchas formas, y dentro de ella cada uno elige su dirección.
      ["2001:db8:1:2::1", "2001:db8:1:2:a::", "2001:db8:1:2:a:b:c:d", "2001:db8:1:2:0:1::", "2001:db8:1:2::9:9", "2001:db8:1:2:f::1"],
      ["2001:db8::1", "2001:db8::a:0:0:2", "2001:db8:0:0:3::", "2001:db8::4:0:0:5", "2001:db8::6", "2001:db8:0:0:7::8"],
    ]) {
      const answers: number[] = [];
      for (const ip of sameNetwork) answers.push(await enter(ip));
      expect(answers, sameNetwork[0]).toEqual([101, 101, 101, 101, 101, 503]);
    }
    const elsewhere = await Device.create("pc");
    expect((await request(await elsewhere.auth(elsewhere), { ip: "198.51.100.9" })).status).toBe(101);
  });

  it("agotado el cupo de KV no hay altas, pero quien estaba entra aunque KV no conteste", async () => {
    const { pc, phone } = await pair();
    const broken = { get: () => Promise.reject(new Error("límite")), put: () => Promise.reject(new Error("límite")) };
    forgetAll();
    const down = { env: { GRUPOS: broken as unknown as KVNamespace } };
    expect((await request(await phone.auth(pc), down)).status).toBe(101);
    const answers: number[] = [];
    for (let i = 0; i < 6; i++) {
      forgetAll();
      const stranger = await Device.create("pc");
      answers.push((await request(await stranger.auth(stranger), down)).status);
    }
    expect(answers).toEqual([101, 101, 101, 101, 503, 503]);
    const full = { env: { GRUPOS: { ...broken, get: () => Promise.resolve(null) } as unknown as KVNamespace } };
    forgetAll();
    const newcomer = await Device.create("pc");
    expect(why(await request(await newcomer.auth(newcomer), full))).toEqual([503, "busy"]);
  });
});

describe("a quien insiste se le hace esperar", () => {
  it("doce conexiones por minuto y equipo", async () => {
    const { pc } = await pair();
    const answers: number[] = [];
    for (let i = 0; i < 12; i++) answers.push((await request(await pc.auth(pc))).status);
    expect(answers.filter((s) => s === 101)).toHaveLength(11);
    const last = await request(await pc.auth(pc));
    expect([...why(last), last.headers.get("retry-after")]).toEqual([429, "limit", "60"]);
  });

  it("las del día se cuentan aunque el objeto se duerma entre una y otra", async () => {
    // Una red que corta cada poco la conexión: siempre pasa tiempo de sobra para que se duerma.
    const { pc, room } = await pair();
    for (let i = 0; i < 3; i++) {
      await evictDurableObject(room);
      await connect(pc, pc);
    }
    const usage = await runInDurableObject(room, (_, state) => state.storage.kv.get<{ connections: number }>("uso"));
    expect(usage?.connections).toBe(4);
  });

  it("mil al día por grupo, y después ni siquiera se molesta a su objeto", async () => {
    const { pc, room } = await pair();
    await runInDurableObject(room, (instance, state) => {
      const usage = { day: Math.floor(Date.now() / 86_400_000), messages: 0, connections: 1000, changes: 0 };
      state.storage.kv.put("uso", usage);
      (instance as unknown as { usage: unknown }).usage = null;
    });
    const first = await request(await pc.auth(pc));
    expect([...why(first), first.headers.get("retry-after")]).toEqual([429, "limit", "900"]);
    const before = await objects();
    expect((await request(await pc.auth(pc))).status).toBe(429);
    expect(await objects()).toEqual(before);
  });
});

it("si el objeto falla, porque se acabó su cupo del día, se les pide calma a todos", async () => {
  const { pc, phone } = await pair();
  for (const who of [pc, phone]) {
    visits.mockRejectedValueOnce(new Error("Exceeded allowed rows written in Durable Objects free tier."));
    const response = await request(await who.auth(pc));
    expect([...why(response), response.headers.get("retry-after")]).toEqual([503, "busy", "600"]);
  }
  await connect(pc, pc);
});

it("si el objeto se estaba reiniciando, a la segunda va", async () => {
  const { pc } = await pair();
  /** Las primeras llamadas a cualquier objeto fallan así. */
  const restarting = (failures: number) => {
    const real = env.ROOMS;
    const fetch = () => Promise.reject(Object.assign(new Error("Durable Object reset"), { retryable: true }));
    const getByName = (name: string) => (failures-- > 0 ? { fetch } : real.getByName(name));
    return { env: { ROOMS: { getByName } as unknown as typeof env.ROOMS } };
  };
  expect((await request(await pc.auth(pc), restarting(1))).status).toBe(101);
  expect(why(await request(await pc.auth(pc), restarting(2)))).toEqual([503, "busy"]);
});

describe("no queda nada de quien se va", () => {
  const empty = [[], null];
  const left = (room: DurableObjectStub<Room>) =>
    runInDurableObject(room, async (_, state) => [
      state.storage.sql.exec("SELECT name FROM sqlite_master WHERE name NOT GLOB '_cf_*'").toArray(),
      await state.storage.getAlarm(),
    ]);

  it("el PC puede borrar su grupo; el celular no", async () => {
    const { pc, phone, pcWs, room } = await pair();
    const phoneWs = await connect(phone, pc);
    await phoneWs.presenceOf(pc.id, true);
    phoneWs.send({ t: "erase" });
    expect(await phoneWs.next()).toEqual({ t: "error", code: "not_allowed" });
    pcWs.send({ t: "erase" });
    expect(await pcWs.until((v) => typeof v !== "string" && v.t === "erased")).toEqual({ t: "erased" });
    expect(await phoneWs.until((v) => typeof v !== "string" && v.t === "closed")).toEqual({ t: "closed", code: 4010 });
    expect(await env.GRUPOS.get(`g:${pc.id}`)).toBeNull();
    expect(await left(room)).toEqual(empty);
    expect(why(await request(await phone.auth(pc)))).toEqual([403, "group"]);
    // Si se arrepiente, vuelve a empezar.
    const back = await connect(pc, pc);
    await back.presenceOf(pc.id, true);
  });

  it("lo que llegue mientras se borra ni falla ni lo vuelve a crear", async () => {
    const { pc, phone, room } = await pair();
    await connect(phone, pc);
    await runInDurableObject(room, async (instance, state) => {
      const [pcSide, phoneSide] = [pc, phone].map(({ id }) => state.getWebSockets().find((ws) => ws.deserializeAttachment().id === id)!);
      const say = (ws: WebSocket, message: unknown) => instance.webSocketMessage(ws, JSON.stringify(message));
      const erased = say(pcSide!, { t: "erase" });
      say(pcSide!, { t: "who" });
      say(pcSide!, allow(phone, { kind: "watcher" }));
      say(phoneSide!, { t: "farewell", reason: "suspend" });
      await erased;
      // Y lo que aún venía en camino cuando se cerraron sus conexiones.
      for (const side of [pcSide!, phoneSide!]) for (const message of [{ t: "who" }, { t: "erase" }]) say(side, message);
    });
    expect(await left(room)).toEqual(empty);
    expect(await env.GRUPOS.get(`g:${pc.id}`)).toBeNull();
  });

  it("al caducar se borra también de la lista de grupos, aunque el objeto lleve meses dormido", async () => {
    const pc = await Device.create("pc");
    const ws = await connect(pc, pc);
    ws.ws.close(1000);
    const room = env.ROOMS.getByName(pc.id);
    await vi.waitFor(async () => expect(await runInDurableObject(room, (_, state) => state.getWebSockets().length)).toBe(0));
    expect(await env.GRUPOS.get(`g:${pc.id}`)).toBe("1");
    await evictDurableObject(room);
    vi.setSystemTime(Date.now() + 8 * 24 * 60 * MIN);
    await runDurableObjectAlarm(room);
    expect(await left(room)).toEqual(empty);
    expect(await env.GRUPOS.get(`g:${pc.id}`)).toBeNull();
  });
});

/**
 * El PC se quedó sin luz y nadie lo ha notado: el repaso va cada diez minutos. Cuando la persona enciende el celular, este
 * pregunta quién hay.
 */
describe("al mirar el celular se sabe si el PC sigue ahí", () => {
  const lookAfter = async (silence: number) => {
    const { pc, phone, room } = await pair();
    const pcWs = await connect(pc, pc);
    const phoneWs = await connect(phone, pc);
    await phoneWs.presenceOf(pc.id, true);
    await phoneWs.drain();
    // Entretanto el objeto se durmió.
    await evictDurableObject(room);
    vi.setSystemTime(Date.now() + silence);
    const asked = performance.now();
    phoneWs.send({ t: "who" });
    phoneWs.send("ping");
    const answer = await phoneWs.until((v) => typeof v !== "string" && v.t === "presence");
    const online = (answer as { members: { id: string; online: boolean }[] }).members.find((m) => m.id === pc.id)?.online;
    return { online, took: performance.now() - asked, pcWs };
  };

  it("callado más de 130 segundos, no; se le contesta enseguida y a su conexión se la despide", async () => {
    const { online, took, pcWs } = await lookAfter(130_000);
    expect(online).toBe(false);
    expect(took).toBeLessThan(2_000);
    expect(await pcWs.until((v) => typeof v !== "string" && v.t === "closed")).toEqual({ t: "closed", code: 4000 });
  });

  it("con dos latidos perdidos, todavía sí", async () => {
    expect(await lookAfter(129_000)).toMatchObject({ online: true });
  });
});

it("la firma es para el nombre con el que se llega: un dominio nuevo no deja fuera al viejo", async () => {
  const { pc, phone, pcWs } = await pair();
  const server = "encuentro.ejemplo.app";
  const response = await request(await phone.auth(pc, { server }), { server });
  expect(response.status).toBe(101);
  await pcWs.presenceOf(phone.id, true);
  expect(SERVER).not.toBe(server);
});
