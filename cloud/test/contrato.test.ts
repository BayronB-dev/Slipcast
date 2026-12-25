import { exports } from "cloudflare:workers";
import { afterEach, describe, expect, it, vi } from "vitest";
import { verifyAuth } from "../src/auth";
import { deviceIdFromPublicKey, formatDeviceId, isDeviceId } from "../src/ids";
import * as protocol from "../src/protocol";
import { allow, Client, connect, Device, fromHex, group } from "./ayuda";
import vectors from "./vectores.json";

const { pc, phone, watcher } = vectors.devices;
const TS_MS = vectors.now_ms;

afterEach(() => void vi.useRealTimers());

describe("identificadores iguales a los de Rust", () => {
  it("texto a partir de los bytes", () => {
    expect(vectors.ids.length).toBeGreaterThan(128);
    for (const { hex, text } of vectors.ids) {
      expect(formatDeviceId(fromHex(hex)), hex).toBe(text);
      expect(isDeviceId(text), text).toBe(true);
    }
  });

  it("acepta y rechaza los mismos textos", () => {
    for (const { text, valid } of vectors.parse) expect(isDeviceId(text), JSON.stringify(text)).toBe(valid);
    for (const other of [null, undefined, 5, {}, ["a".repeat(26)]]) expect(isDeviceId(other)).toBe(false);
  });

  it("a partir de la clave pública", async () => {
    for (const { seed, id, auth } of [pc, phone, watcher]) {
      const device = await Device.create("pc", fromHex(seed));
      expect([device.pk, device.id]).toEqual([auth.pk, id]);
    }
    expect(await deviceIdFromPublicKey(new Uint8Array(32))).toHaveLength(26);
  });
});

describe("contrato de mirror_proto::cloud", () => {
  it("nombres, códigos y constantes", () => {
    const { AUTH_HEADER, TIME_HEADER, WHY_HEADER, PING_HEADER, PING, PONG, MAX_CLOCK_SKEW_MS } = protocol;
    expect([AUTH_HEADER, TIME_HEADER, WHY_HEADER, PING_HEADER, PING, PONG, MAX_CLOCK_SKEW_MS]).toEqual([
      vectors.auth_header,
      vectors.time_header,
      vectors.why_header,
      vectors.ping_header,
      vectors.ping,
      vectors.pong,
      vectors.max_clock_skew_ms,
    ]);
    const { STALE, REPLACED, REVOKED, FLOOD, ERASED } = protocol.CLOSE;
    expect({ stale: STALE, replaced: REPLACED, revoked: REVOKED, flood: FLOOD, erased: ERASED }).toEqual(vectors.close);
  });

  it("entiende todo lo que envía Rust, sin perder campos", () => {
    expect(vectors.up).toHaveLength(11);
    for (const text of vectors.up) expect(JSON.stringify(protocol.parseUp(text))).toBe(text);
  });

  it("rechaza lo que no cumple el contrato", () => {
    const { id } = phone;
    const { pair } = vectors.gone;
    const bad = [
      "",
      "{",
      "null",
      "5",
      "[]",
      '"who"',
      "{}",
      '{"t":"Who"}',
      '{"t":"toString"}',
      '{"t":"send"}',
      `{"t":"send","to":"${id}"}`,
      `{"t":"send","to":"${id}","d":5}`,
      `{"t":"send","to":"${id}","d":""}`,
      `{"t":"send","to":"${id}","d":"a b"}`,
      `{"t":"send","to":"${id.toUpperCase()}","d":"abc"}`,
      `{"t":"allow","id":"${id}","pk":"${phone.auth.pk}","pair":"${pair}"}`,
      `{"t":"allow","id":"${id}","pk":"${phone.auth.pk}","kind":"phone"}`,
      `{"t":"allow","id":"${id}","pk":"${phone.auth.pk}","kind":"phone","pair":"corta"}`,
      `{"t":"allow","id":"${id}","pk":"${phone.auth.pk}","kind":"tv","pair":"${pair}"}`,
      `{"t":"allow","id":"${id}","pk":"corta","kind":"phone","pair":"${pair}"}`,
      '{"t":"revoke","id":"x"}',
      '{"t":"farewell"}',
      '{"t":"farewell","reason":"Shutdown"}',
    ];
    for (const text of bad) expect(protocol.parseUp(text), text).toBeNull();
  });

  it("lo que envía el servidor es byte a byte lo que escribe Rust", async () => {
    vi.setSystemTime(TS_MS);
    // Mismas claves que en los vectores, así los identificadores coinciden.
    const owner = await Device.create("pc", fromHex(pc.seed));
    const guest = await Device.create("phone", fromHex(phone.seed));
    const pcWs = await connect(owner, owner);
    pcWs.send(allow(guest, { pair: vectors.gone.pair }));
    await pcWs.drain();
    const phoneWs = await connect(guest, owner);
    await phoneWs.presenceOf(guest.id, true);
    await pcWs.presenceOf(guest.id, true);

    const raw: string[] = [];
    phoneWs.ws.addEventListener("message", (e) => void raw.push(e.data as string));
    pcWs.ws.addEventListener("message", (e) => void raw.push(e.data as string));
    pcWs.send({ t: "send", to: guest.id, d: "abc-_9" });
    await phoneWs.next();
    expect(raw).toEqual([vectors.down.msg]);

    raw.length = 0;
    phoneWs.send({ t: "revoke", id: guest.id });
    await phoneWs.next();
    phoneWs.send("no es json");
    await phoneWs.next();
    phoneWs.send("x".repeat(2049));
    await phoneWs.next();
    expect(raw).toEqual(vectors.down.errors.slice(0, 3));

    phoneWs.ws.close(1000);
    await pcWs.presenceOf(guest.id, false);
    raw.length = 0;
    pcWs.send({ t: "send", to: guest.id, d: "abc" });
    await pcWs.next();
    expect(raw).toEqual([vectors.down.offline]);

    // Misma forma y orden de campos que la presencia escrita por Rust.
    raw.length = 0;
    pcWs.send({ t: "who" });
    await pcWs.next();
    const expected = JSON.parse(vectors.down.presence);
    Object.assign(expected.members[0], { online: true, last_seen_ms: TS_MS, farewell: null });
    Object.assign(expected.members[1], { online: false, last_seen_ms: TS_MS, farewell: null });
    expect(raw).toEqual([JSON.stringify(expected)]);

    // Olvidarlo, y volver a admitirlo con esa misma unión.
    const { pair, sig } = vectors.gone;
    pcWs.send({ t: "revoke", id: guest.id, pair, sig });
    await pcWs.drain();
    raw.length = 0;
    pcWs.send(allow(guest, { pair }));
    await pcWs.next();
    pcWs.send({ t: "erase" });
    await pcWs.next();
    expect(raw).toEqual([vectors.down.gone, vectors.down.erased]);
  });
});

describe("quién entra, con los mismos vectores que Rust", () => {
  const { server, now_ms: now } = vectors;

  it("acepta lo que firma Rust, y firma lo mismo", async () => {
    const owner = await Device.create("pc", fromHex(pc.seed));
    for (const [kind, device] of Object.entries(vectors.devices)) {
      const { group, id, header, auth } = device;
      expect(await verifyAuth(header, server, now), kind).toEqual({ ok: true, auth: { group, id } });
      const same = kind === "pc" ? owner : await Device.create(kind as protocol.DeviceKind, fromHex(device.seed));
      expect(await same.sign(device.signed_text)).toBe(auth.sig);
      if ("pass_text" in device) expect(await owner.sign(device.pass_text)).toBe((auth as { pass: string }).pass);
      // La cabecera, letra por letra.
      expect(await same.auth(owner, { server, tsMs: now })).toBe(header);
    }
  });

  it("rechaza lo demás, y por el mismo motivo", async () => {
    expect(vectors.rejected.length).toBe(14);
    for (const { name, why, header } of vectors.rejected) {
      expect(await verifyAuth(header, server, now), name).toEqual({ ok: false, reason: why });
    }
  });

  it("entra por el Worker publicado", async () => {
    vi.setSystemTime(now);
    const headers = { Upgrade: "websocket", [vectors.auth_header]: pc.header };
    const response = await exports.default.fetch(`https://${server}/v2/ws`, { headers });
    expect(response.status).toBe(101);
    const ws = new Client(response.webSocket!);
    expect(await ws.presenceOf(pc.id, true)).toMatchObject({ kind: "pc", farewell: null });
  });

  it("el nombre del servidor es el que ve el Worker", () => {
    for (const { url, server: name, socket } of vectors.addresses) {
      if (name === null) continue;
      expect(new URL(url.trim()).host, url).toBe(name);
      expect(new URL(socket!.replace(/^ws/, "http")).host, url).toBe(name);
      expect(new URL(socket!).pathname, url).toBe("/v2/ws");
    }
  });
});

it("la constancia de un olvido la firma igual que Rust", async () => {
  const owner = await Device.create("pc", fromHex(pc.seed));
  expect(await owner.sign(vectors.gone.text)).toBe(vectors.gone.sig);
});

it("el grupo de prueba queda completo", async () => {
  const { phoneWs, pc, phone, watcher } = await group();
  phoneWs.send({ t: "who" });
  const value = await phoneWs.next();
  expect(value).toMatchObject({ t: "presence" });
  const members = (value as { members: { id: string; online: boolean }[] }).members;
  expect(members.map((m) => [m.id, m.online])).toEqual([pc, phone, watcher].map((d) => [d.id, true]));
});
