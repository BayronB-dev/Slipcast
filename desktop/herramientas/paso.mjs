// Fotografía, paso a paso, cómo el inicio se convierte en el celular y cómo vuelve, con la ventana cambiando de forma a la
// vez, igual que en la app. El reloj de la página se para entre una foto y otra: sale lo mismo con el equipo ocupado.
//   npm run build && node herramientas/paso.mjs <carpeta> [historia...]
// OSCURO=1, de noche. PASO=40, los milisegundos entre fotos. Cada foto lleva en su nombre el momento y dónde está la ventana.
import { mkdirSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { launch } from "./navegador.mjs";
import { PORT, servePages } from "./paginas.mjs";

const [folder, ...only] = process.argv.slice(2);
if (!folder) throw new Error("falta la carpeta de destino");
const EVERY = Number(process.env.PASO ?? 40), FRAME = 20, dark = !!process.env.OSCURO;
/** Lo que tarda la ventana: `GLIDE`, en window.rs. */
const GLIDE = 300;
const HOME = [880, 580], TALL = [446, 860], WIDE = [890, 392];
const picture = (width, height) => `[{ t: "stream", width: ${width}, height: ${height} }, [${width}, ${height}]]`;

/** `at`: lo que pasa en ese momento, en milisegundos. `phone`: cómo queda la ventana con el celular. */
const STORIES = {
  entrar: { from: "casa", press: "Ver celular", at: { 700: picture(720, 1640) }, until: 1300 },
  "entrar-ya": { from: "casa", press: "Ver celular", at: { 60: picture(720, 1640) }, until: 900 },
  "entrar-conectado": { from: "casa", path: "local", press: "Ver celular", at: { 500: picture(720, 1640) }, until: 1100 },
  "entrar-tumbado": { from: "casa", press: "Ver celular", at: { 600: picture(1640, 720) }, until: 1200, phone: WIDE },
  "resulta-tumbado": { from: "casa", press: "Ver celular", at: { 500: "turn", 900: picture(1640, 720) }, until: 1400, turn: WIDE },
  salir: { from: "visor", press: "Volver", at: {}, until: 900 },
  "salir-tumbado": { from: "visor-horizontal", press: "Volver", at: {}, until: 900, phone: WIDE },
  "salir-llamando": { from: "visor-llamando", press: "Volver", at: {}, until: 800 },
  arrepentirse: { from: "casa", press: "Ver celular", at: { 280: "Volver", 440: "Ver celular", 1000: picture(720, 1640), 1160: "Volver" }, until: 1800 },
  girar: { from: "visor", at: { 0: "turn", 100: picture(1640, 720) }, until: 600, turn: WIDE },
  energia: { from: "visor", at: { 40: `tell` }, until: 500 },
};

/** Mientras está parado, el tiempo de la página solo pasa con `clock.step`. */
const CLOCK = `(() => {
  const real = { now: performance.now.bind(performance), frame: requestAnimationFrame.bind(window), later: setTimeout.bind(window), forget: clearTimeout.bind(window) };
  let at = null, last = 1e6;
  const frames = new Map(), timers = new Map(), moving = new Map();
  performance.now = () => at ?? real.now();
  window.requestAnimationFrame = (run) => at === null ? real.frame(run) : (frames.set(++last, run), last);
  window.setTimeout = (run, ms = 0, ...more) => at === null ? real.later(run, ms, ...more) : (timers.set(++last, { at: at + ms, run: () => run(...more) }), last);
  window.clearTimeout = (id) => timers.delete(id) || real.forget(id);
  const hold = () => { for (const one of document.getAnimations()) if (!moving.has(one)) { moving.set(one, at - (one.currentTime ?? 0)); one.pause(); } };
  window.clock = {
    stop() { at = real.now(); hold(); },
    async step(ms) {
      hold();
      at += ms;
      for (const [id, timer] of [...timers].sort((a, b) => a[1].at - b[1].at)) if (timer.at <= at && timers.delete(id)) timer.run();
      const now = [...frames.values()]; frames.clear();
      for (const run of now) run(at);
      for (const [one, since] of moving) { try { one.currentTime = at - since; } catch { moving.delete(one); } }
      await new Promise((done) => real.later(done));
      hold();
    },
  };
})()`;

mkdirSync(folder, { recursive: true });
const pages = servePages();
const browser = await launch();
await browser.send("Page.addScriptToEvaluateOnNewDocument", { source: CLOCK });
await browser.send("Emulation.setFocusEmulationEnabled", { enabled: true });
const shape = async ([width, height]) => {
  await browser.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  for (let i = 0; i < 100 && (await browser.evaluate("innerWidth + ',' + innerHeight")) !== `${width},${height}`; i++) await sleep(5);
};
const press = async (label) => {
  const at = await browser.evaluate(`(() => { const r = [...document.querySelectorAll("button")].find((b) => !b.closest("[inert]") && (b.innerText.trim() || b.ariaLabel) === ${JSON.stringify(label)})?.getBoundingClientRect();
    return r && { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!at) throw new Error(`no hay ningún botón «${label}»: ${await browser.evaluate("document.body.innerText")}`);
  for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...at, button: "left", clickCount: 1 });
};

for (const [name, story] of Object.entries(STORIES)) {
  if (only.length && !only.includes(name)) continue;
  const phone = story.phone ?? TALL, seen = story.from.startsWith("visor");
  let size = seen ? phone : HOME;
  await browser.open(`http://127.0.0.1:${PORT}/index.html?estado=${story.from}&celular=${seen ? story.from : "visor-llamando"}`, { width: size[0], height: size[1], dark });
  await browser.evaluate(`window.rooms = { phone: ${JSON.stringify(phone)}, home: ${JSON.stringify(HOME)} }`);
  await sleep(4000);
  await browser.evaluate("clock.stop()");
  let asked = await browser.evaluate("asked.length"), going = null;
  if (story.press) await press(story.press);
  for (let now = 0; now <= story.until; now += FRAME) {
    const what = story.at[now];
    if (what === "turn") {
      going = { from: size, to: story.turn, since: now };
      await browser.evaluate(`tell([{ t: "viewing", phone: { number: ${seen ? 1 : 2}, id: "", name: "" }, room: ${JSON.stringify(story.turn)} }])`);
    } else if (what?.startsWith("[")) {
      await browser.evaluate(`play(${what})`);
      await sleep(150);
    } else if (what === "tell") await browser.evaluate(`tell([{ t: "power", countdown: { action: "shutdown", seconds: 10, firmware: false } }])`);
    else if (what) await press(what);
    const orders = await browser.evaluate(`asked.slice(${asked}).map((r) => r.t)`);
    asked += orders.length;
    for (const order of orders) if (/^(open|close)_phone$/.test(order)) going = { from: size, to: order === "open_phone" ? phone : HOME, since: now };
    if (going) {
      const part = Math.min(1, (now - going.since) / GLIDE), way = part * part * (3 - 2 * part);
      const next = going.from.map((from, i) => Math.round(from + (going.to[i] - from) * way));
      if (next.join() !== size.join()) await shape(size = next);
      if (part === 1) going = null;
    }
    await browser.evaluate(`clock.step(${now ? FRAME : 0})`);
    if (now % EVERY === 0) writeFileSync(`${folder}/${name}-${String(now).padStart(4, "0")}-${size.join("x")}.png`, await browser.screenshot());
  }
  console.log(`${name}: ${browser.problems.splice(0).join(" | ") || "sin avisos"}`);
}
await browser.close();
pages.close();
