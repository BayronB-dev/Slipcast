import { listDurableObjectIds } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { MAX_CLOCK_SKEW_MS } from "../src/protocol";
import { base64url, connect, Device, request, SERVER } from "./ayuda";

const MIN = 60_000;
const why = (response: Response) => [response.status, response.headers.get("x-mirror-why")];

describe("firma_o_hora_mala_no_entra", () => {
  it("rechaza cabeceras ausentes o deformes", async () => {
    const pc = await Device.create("pc");
    const good = await pc.auth(pc);
    const bad = [null, "", "!!!", "%C3%B1", base64url("null"), base64url("{}"), base64url("{"), good.slice(4), "A".repeat(5000)];
    for (const header of bad) {
      const response = await request(header);
      expect(why(response), String(header).slice(0, 20)).toEqual([401, "auth"]);
      expect(response.webSocket).toBeNull();
      expect(response.headers.has("x-mirror-time")).toBe(false);
    }
  });

  it("rechaza cualquier campo cambiado después de firmar, o que no sea lo que debe", async () => {
    const pc = await Device.create("pc");
    const other = await Device.create("pc");
    const tsMs = Date.now();
    const { sig } = JSON.parse(atob((await pc.auth(pc, { tsMs })).replaceAll("-", "+").replaceAll("_", "/"))) as { sig: string };
    const wrong: Record<string, unknown>[] = [
      { ts_ms: tsMs + 1 },
      { ts_ms: String(tsMs) },
      { ts_ms: tsMs + 0.5 },
      { ts_ms: -1 },
      { pk: other.pk },
      { pk: pc.pk.slice(1) },
      { kind: "tv" },
      { v: "2" },
      { sig: (sig[0] === "A" ? "B" : "A") + sig.slice(1) },
      { sig: "" },
      { sig: undefined },
    ];
    for (const changes of wrong) {
      expect(why(await request(await pc.auth(pc, { tsMs, changes }))), JSON.stringify(changes)).toEqual([401, "auth"]);
    }
  });

  it("nadie puede presentarse como otro firmando con su propia clave", async () => {
    const pc = await Device.create("pc");
    const intruder = await Device.create("pc");
    const tsMs = Date.now();
    const sig = await intruder.sign(`mirror-ws2|${SERVER}|${pc.id}|${pc.id}|pc|${tsMs}`);
    for (const pk of [intruder.pk, pc.pk]) {
      const header = await intruder.auth(intruder, { tsMs, changes: { pk, sig } });
      expect(why(await request(header))).toEqual([401, "auth"]);
    }
  });

  it("tolera un reloj con 9 minutos de diferencia en ambos sentidos", async () => {
    const pc = await Device.create("pc");
    for (const skew of [-9 * MIN, 9 * MIN]) {
      expect((await request(await pc.auth(pc, { tsMs: Date.now() + skew }))).status).toBe(101);
    }
  });

  it("una hora mala se distingue y viene con la hora buena para corregirla", async () => {
    const pc = await Device.create("pc");
    for (const skew of [-MAX_CLOCK_SKEW_MS - MIN, MAX_CLOCK_SKEW_MS + MIN]) {
      const response = await request(await pc.auth(pc, { tsMs: Date.now() + skew }));
      expect(why(response)).toEqual([401, "clock"]);
      expect(response.headers.has("retry-after")).toBe(false);
      const serverTime = Number(response.headers.get("x-mirror-time"));
      expect(Math.abs(serverTime - Date.now())).toBeLessThan(5000);
      expect((await request(await pc.auth(pc, { tsMs: serverTime }))).status).toBe(101);
    }
  });
});

it("no se pueden fabricar por fuera los datos internos del objeto", async () => {
  const pc = await Device.create("pc");
  await connect(pc, pc);
  const stranger = await Device.create("phone");
  const member = JSON.stringify({ id: pc.id, owner: true });
  const response = await request(await stranger.auth(pc), { headers: { "x-mirror-member": member } });
  expect(why(response)).toEqual([403, "member"]);
});

it("otras rutas no existen, y sin WebSocket no hay nada; tampoco se despierta ningún objeto", async () => {
  const pc = await Device.create("pc");
  const auth = await pc.auth(pc);
  const before = (await listDurableObjectIds(env.ROOMS)).length;
  for (const path of ["/", "/ws", "/v1/ws", "/V2/ws", "//v2/ws", "/v2/ws/", "/v2/ws/x", "/x/v2/ws", "/v2/ws%20"]) {
    const response = await request(auth, { path });
    expect([response.status, await response.text(), [...response.headers]], path).toEqual([404, "", []]);
  }
  expect((await request(auth, { headers: { Upgrade: "" } })).status).toBe(426);
  expect((await listDurableObjectIds(env.ROOMS)).length).toBe(before);
});
