// Prueba el punto de encuentro publicado con equipos de usar y tirar:
//   node herramientas/probar.mjs slipcast-encuentro.<cuenta>.workers.dev
// Antes de publicar, con el emulador de aquí en lugar de Cloudflare:
//   npx wrangler dev --local-protocol https --port 8790
//   NODE_TLS_REJECT_UNAUTHORIZED=0 node herramientas/probar.mjs 127.0.0.1:8790
const HOST = process.argv[2], enc = new TextEncoder(), S = crypto.subtle;
const b64 = (b) => Buffer.from(b).toString("base64url");
const ABC = "abcdefghijklmnopqrstuvwxyz234567";
const id32 = (bytes) => { let o = "", p = 0, n = 0; for (const b of bytes) { p = (p << 8) | b; n += 8; while (n >= 5) { n -= 5; o += ABC[(p >> n) & 31]; } p &= (1 << n) - 1; } return n ? o + ABC[(p << (5 - n)) & 31] : o; };
async function equipo(kind) {
  const k = await S.generateKey("Ed25519", true, ["sign", "verify"]), raw = new Uint8Array(await S.exportKey("raw", k.publicKey));
  return { kind, raw, pk: b64(raw), id: id32(new Uint8Array(await S.digest("SHA-256", raw)).slice(0, 16)), sign: async (t) => b64(await S.sign("Ed25519", k.privateKey, enc.encode(t))) };
}
async function auth(yo, pc, cambios = {}) {
  const ts_ms = Date.now(), a = { v: 2, kind: yo.kind, pk: yo.pk, ts_ms, sig: await yo.sign(`mirror-ws2|${HOST}|${pc.id}|${yo.id}|${yo.kind}|${ts_ms}`) };
  if (yo !== pc) Object.assign(a, { pc: pc.pk, pass: await pc.sign(`mirror-pase|${pc.id}|${yo.id}`) });
  return b64(enc.encode(JSON.stringify({ ...a, ...cambios })));
}
import https from "node:https"; import { randomBytes } from "node:crypto";
// El saludo a mano, para ver el estado y las cabeceras cuando no deja entrar.
const saluda = (path, h = {}) => new Promise((ok, no) => {
  const r = https.request(`https://${HOST}${path}`, { headers: { Connection: "Upgrade", Upgrade: "websocket", "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": randomBytes(16).toString("base64"), ...h } });
  r.on("response", (x) => { x.resume(); ok({ estado: x.statusCode, why: x.headers["x-mirror-why"], espera: x.headers["retry-after"] }); }); r.on("upgrade", (x, s) => { s.destroy(); ok({ estado: 101, ping: x.headers["x-mirror-ping"] }); }); r.on("error", no); r.end();
});
class Cliente {
  constructor(ws) { this.ws = ws; this.cola = []; this.espera = []; ws.onmessage = ({ data }) => { const m = data === "pong" ? data : JSON.parse(data), w = this.espera.shift(); w ? w(m) : this.cola.push(m); }; this.cierre = new Promise((r) => (ws.onclose = (e) => r(e.code))); }
  static async entra(yo, pc) { const ws = new WebSocket(`wss://${HOST}/v2/ws`, { headers: { "x-mirror-auth": await auth(yo, pc) } }); await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error("no dejó entrar")); }); return new Cliente(ws); }
  manda(m) { this.ws.send(typeof m === "string" ? m : JSON.stringify(m)); }
  lee() { return this.cola.length ? Promise.resolve(this.cola.shift()) : Promise.race([new Promise((r) => this.espera.push(r)), new Promise((_, no) => setTimeout(() => no(new Error("no llegó nada en 8 s")), 8000))]); }
  async hasta(f) { for (;;) { const m = await this.lee(); if (f(m)) return m; } }
}
let mal = 0; const ve = (que, bien, dato = "") => { if (!bien) mal++; console.log(bien ? "bien " : "MAL  ", que, typeof dato === "string" ? dato : JSON.stringify(dato)); };
const pc = await equipo("pc"), cel = await equipo("phone"), otro = await equipo("phone");
let r = await fetch(`https://${HOST}/`); ve("la portada no existe", r.status === 404, r.status + "");
r = await fetch(`https://${HOST}/v2/ws`); ve("sin pedir conexión", r.status === 426, r.status + "");
let s = await saluda("/v1/ws"); ve("ninguna otra ruta existe", s.estado === 404, s);
s = await saluda("/v2/ws"); ve("sin firma", s.estado === 401 && s.why === "auth", s);
s = await saluda("/v2/ws", { "x-mirror-auth": await auth(pc, pc, { ts_ms: Date.now() - 1 }) }); ve("con la firma cambiada", s.estado === 401 && s.why === "auth", s);
s = await saluda("/v2/ws", { "x-mirror-auth": await auth(cel, pc) }); ve("un celular cuyo PC no existe", s.estado === 403 && s.why === "group", s);
let t = performance.now(); const P = await Cliente.entra(pc, pc); ve("entra el PC", true, `${Math.round(performance.now() - t)} ms`);
ve("y se ve en línea", (await P.hasta((m) => m.t === "presence")).members[0].online === true);
s = await saluda("/v2/ws", { "x-mirror-auth": await auth(cel, pc) }); ve("un celular con pase, sin admitir todavía", s.estado === 403 && s.why === "member", s);
P.manda({ t: "allow", id: cel.id, pk: cel.pk, kind: "phone", pair: b64(randomBytes(8)) }); await P.hasta((m) => m.t === "presence" && m.members.length === 2);
t = performance.now(); const C = await Cliente.entra(cel, pc); ve("admitido, entra", true, `${Math.round(performance.now() - t)} ms`);
await C.hasta((m) => m.t === "presence" && m.members.length === 2);
const tiempos = []; for (let i = 0; i < 12; i++) { t = performance.now(); C.manda({ t: "send", to: pc.id, d: "ida" + i }); await P.hasta((m) => m.t === "msg" && m.from === cel.id && m.d === "ida" + i); P.manda({ t: "send", to: cel.id, d: "vuelta" + i }); await C.hasta((m) => m.t === "msg" && m.d === "vuelta" + i); tiempos.push(performance.now() - t); }
tiempos.sort((a, b) => a - b); ve("doce mensajes de ida y vuelta", true, `mitad ${Math.round(tiempos[6])} ms, el peor ${Math.round(tiempos[11])} ms`);
C.manda("ping"); ve("late sin despertar a nadie", (await C.hasta((m) => m === "pong")) === "pong");
s = await saluda("/v2/ws", { "x-mirror-auth": await auth(otro, pc) }); ve("otro celular con pase, sin admitir", s.why === "member", s);
const veces = []; for (let i = 0; i < 16; i++) veces.push((await saluda("/v2/ws", { "x-mirror-auth": await auth(otro, pc) })).estado); ve("si insiste, se le hace esperar", veces.includes(429), veces.join(" "));
P.manda({ t: "farewell", reason: "shutdown" }); ve("el PC avisa de que se apaga", (await C.hasta((m) => m.t === "presence" && m.members[0].farewell === "shutdown")).members[0].online === false);
P.manda({ t: "erase" }); await P.hasta((m) => m.t === "erased"); ve("el PC pide borrar todo lo suyo", (await C.cierre) === 4010);
await new Promise((r) => setTimeout(r, 1500)); console.log(mal ? `${mal} MAL` : "todo bien"); process.exit(mal ? 1 : 0);
