/**
 * Lo que escribe un día cualquiera. Es lo primero que se agota del plan gratuito: 100.000 filas para todos. El objeto
 * es el de verdad y el reloj, simulado; entre una cosa y otra se le duerme, como hace Cloudflare a los diez segundos.
 */
import { evictDurableObject, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { afterEach, expect, it, vi } from "vitest";
import { PING_SECS } from "../src/protocol";
import { allow, type Client, connect, Device } from "./ayuda";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;

afterEach(() => void vi.useRealTimers());

/** Lo que se cobra: cada fila escrita, y también cada alarma puesta y cada clave guardada o borrada. */
let rows = 0;

/** El mismo objeto, con algunas de sus funciones cambiadas. */
function wrap<T extends object>(real: T, changed: Record<string, unknown>): T {
  return new Proxy(real, {
    get(target, key) {
      if (typeof key === "string" && key in changed) return changed[key];
      const value: unknown = Reflect.get(target, key, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}

/** Pone un contador a lo que escribe el objeto, que se acaba de despertar. `lastPing`: cuándo latió cada equipo. */
async function watch(room: DurableObjectStub, lastPing: Map<string, () => number>): Promise<void> {
  await runInDurableObject(room, (instance) => {
    const holder = instance as unknown as { ctx: DurableObjectState };
    const real = holder.ctx;
    const { storage } = real;
    const billed = (target: object, name: string) => (...args: unknown[]) => {
      rows += 1;
      return (Reflect.get(target, name, target) as (...a: unknown[]) => unknown).apply(target, args);
    };
    const exec = (query: string, ...args: SqlStorageValue[]) => {
      const found = storage.sql.exec(query, ...args);
      // Se leen todas ya: hasta entonces no se sabe cuántas escribió.
      const all = found.toArray();
      rows += found.rowsWritten;
      return { toArray: () => all, one: () => all[0] };
    };
    holder.ctx = wrap(real, {
      storage: wrap(storage, {
        sql: wrap(storage.sql, { exec }),
        kv: wrap(storage.kv, { put: billed(storage.kv, "put"), delete: billed(storage.kv, "delete") }),
        setAlarm: billed(storage, "setAlarm"),
        deleteAlarm: billed(storage, "deleteAlarm"),
      }),
      getWebSocketAutoResponseTimestamp: (ws: WebSocket) => {
        const at = lastPing.get((ws.deserializeAttachment() as { id: string }).id)?.();
        return at === undefined ? null : new Date(at);
      },
    });
  });
}

it("un PC encendido todo el día y su celular, dormido salvo veinte minutos, no pasan de 160 filas", async () => {
  const [pc, phone] = [await Device.create("pc"), await Device.create("phone")];
  const room = env.ROOMS.getByName(pc.id);
  // Unirse no es de cada día.
  const first = await connect(pc, pc);
  first.send(allow(phone));
  await first.drain();
  first.ws.close(1000);
  await vi.waitFor(async () => expect(await runInDurableObject(room, (_, state) => state.getWebSockets().length)).toBe(0));

  const start = Date.now();
  const sockets = new Map<Device, Client>();
  const beats = (every: number) => () => start + Math.floor((Date.now() - start) / every) * every;
  const enter = (who: Device) => async () => void sockets.set(who, await connect(who, pc));
  const say = (who: Device, ...messages: unknown[]) => async () => {
    for (const message of messages) sockets.get(who)!.send(message);
    await sockets.get(who)!.drain();
  };

  const plan: { at: number; act: () => Promise<void> }[] = [
    { at: 0, act: enter(pc) },
    { at: 1000, act: enter(phone) },
  ];
  // Android despierta la app cada quince minutos, con hasta once de retraso, y ella comprueba su conexión.
  for (let i = 0, at = 16 * MINUTE; at < DAY; i++, at += 15 * MINUTE + ((i * 7) % 12) * MINUTE) {
    plan.push({ at, act: say(phone, { t: "who" }) });
  }
  // Cuatro ratos de cinco minutos con la app abierta fuera de casa: cada cinco segundos, una pregunta y su respuesta.
  const ask = { t: "send", to: pc.id, d: "a".repeat(200) };
  const answer = { t: "send", to: phone.id, d: "a".repeat(400) };
  for (const hour of [8, 11, 14, 17]) {
    for (let s = 0; s < 300; s += 5) {
      const at = hour * 60 * MINUTE + s * 1000;
      plan.push({ at, act: say(phone, ask) }, { at: at + 100, act: say(pc, answer) });
    }
  }
  plan.sort((a, b) => a.at - b.at);

  let [alarms, asleepAt] = [0, 0];
  rows = 0;
  for (;;) {
    const alarm = await runInDurableObject(room, (_, state) => state.storage.getAlarm());
    const next = plan[0];
    const ringing = alarm !== null && alarm < start + DAY && (!next || alarm <= start + next.at);
    if (!ringing && !next) break;
    const at = ringing ? alarm : start + next!.at;
    vi.setSystemTime(at);
    if (at >= asleepAt) {
      await evictDurableObject(room);
      await watch(room, new Map([[pc.id, beats(PING_SECS * 1000)]]));
    }
    asleepAt = at + 10_000;
    if (ringing) {
      alarms += 1;
      await runDurableObjectAlarm(room);
    } else await plan.shift()!.act();
  }

  // Si no los viera a los dos todo el día, o si algo escribiera sin pasar por el contador, saldría poco sin serlo.
  sockets.get(phone)!.send({ t: "who" });
  await sockets.get(phone)!.presenceOf(pc.id, true);
  expect(alarms).toBeGreaterThan(140);
  expect(rows).toBeGreaterThan(alarms);
  console.log(`gasto de un día: ${rows} filas, con ${alarms} repasos`);
  expect(rows).toBeLessThanOrEqual(160);
}, 120_000);
