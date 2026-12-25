// Pasa el ratón por encima de cada botón, y lo aprieta, y mira que solo cambie él: que su sombra no se monte en los de
// al lado ni en los textos.
//   npm run build && node herramientas/probar-cursor.mjs [carpeta] [estado]
// Con carpeta, guarda antes y después de lo que falle. Con estado, solo los que empiecen así.
import { mkdirSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { inflateSync } from "node:zlib";
import { launch } from "./navegador.mjs";
import { checklist, PORT, servePages } from "./paginas.mjs";

const [folder, only = ""] = process.argv.slice(2);
if (folder) mkdirSync(folder, { recursive: true });
const { check, finish } = checklist();
const pages = servePages();
const browser = await launch();

const WINDOW = [880, 580], VIEWER = [430, 840], LYING = [1010, 440];
/** Estado, tamaño y lo que hay que pulsar antes. */
const PLACES = [
  ...["sin-dispositivos", "casa", "en-uso", "viendo", "version-lista", "archivo", "se-duerme", "unir", "unir-enchufado", "unir-fallo", "cable-bloqueado", "cable-listo", "cable-pregunta", "energia",
    "ajustes", "ajustes-pc", "ajustes-conexion", "encendido", "ajustes-version-lista", "diagnostico", "error"].map((state) => [state, WINDOW]),
  ["ajustes-conexion", WINDOW, "Cambiar"],
  ["visor", VIEWER], ["visor", VIEWER, "Sonido"], ["visor", VIEWER, "Teclado"], ["visor-horizontal", LYING], ["visor-horizontal", LYING, "Sonido"],
  ["visor-falta-permiso", VIEWER], ["visor-detenido", VIEWER], ["visor-archivo", VIEWER], ["visor-energia", VIEWER],
];

const mouse = (type, x, y, extra = {}) => browser.send("Input.dispatchMouseEvent", { type, x, y, ...extra });
const picture = async ({ x, y, width, height }) =>
  (await browser.send("Page.captureScreenshot", { format: "png", clip: { x, y, width, height, scale: 1 } })).data;

/** Los puntos de un PNG de 8 bits sin entrelazar, que es como los da Chrome. */
function pixels(base64) {
  const file = Buffer.from(base64, "base64"), parts = [];
  const [width, height] = [file.readUInt32BE(16), file.readUInt32BE(20)], depth = file[25] === 6 ? 4 : 3, row = width * depth;
  for (let at = 8; at < file.length; at += 12 + file.readUInt32BE(at)) {
    if (file.toString("latin1", at + 4, at + 8) === "IDAT") parts.push(file.subarray(at + 8, at + 8 + file.readUInt32BE(at)));
  }
  const raw = inflateSync(Buffer.concat(parts)), out = new Uint8Array(row * height);
  for (let y = 0; y < height; y++) {
    const kind = raw[y * (row + 1)];
    for (let x = 0; x < row; x++) {
      const left = x >= depth ? out[y * row + x - depth] : 0, up = y ? out[(y - 1) * row + x] : 0, corner = x >= depth && y ? out[(y - 1) * row + x - depth] : 0;
      const guess = left + up - corner, [a, b, c] = [left, up, corner].map((v) => Math.abs(guess - v));
      out[y * row + x] = raw[y * (row + 1) + 1 + x] + [0, left, up, (left + up) >> 1, a <= b && a <= c ? left : b <= c ? up : corner][kind];
    }
  }
  return { out, depth };
}

/** Cuántos puntos cambian de verdad: lo que no se ve, como un redondeo del dibujo, no cuenta. */
function changed(before, after) {
  if (before === after) return 0;
  const [a, b] = [pixels(before), pixels(after)];
  let count = 0;
  for (let i = 0; i < a.out.length; i += a.depth) if ([0, 1, 2].some((c) => Math.abs(a.out[i + c] - b.out[i + c]) > VISIBLE)) count++;
  return count;
}
const VISIBLE = 5, ENOUGH = 12;

/** Lo que se pulsa y, por cada uno, lo que tiene cerca: otros que se pulsan y textos que no son suyos. */
const SURVEY = `(() => {
  const seen = (e) => { const r = e.getBoundingClientRect(); return r.width > 8 && r.height > 8 && r.x >= 0 && r.y >= 0 && r.right <= innerWidth && r.bottom <= innerHeight
    && (() => { const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return top && (e.contains(top) || top.contains(e)); })(); };
  const box = (e, inset) => { const r = e.getBoundingClientRect(); return { x: r.x + inset, y: r.y + inset, width: r.width - 2 * inset, height: r.height - 2 * inset }; };
  const name = (e) => (e.innerText?.trim() || e.ariaLabel || e.className).slice(0, 40).replace(/\\s+/g, " ");
  const buttons = [...document.querySelectorAll("button")].filter(seen);
  const words = [...document.querySelectorAll("h1, h2, p, li, label, output")].filter(seen);
  const near = (a, b) => a.x < b.right + 24 && b.x < a.right + 24 && a.y < b.bottom + 24 && b.y < a.bottom + 24;
  return buttons.filter((b) => !b.disabled).map((b) => ({ name: name(b), ...box(b, 0),
    around: [...buttons, ...words].filter((o) => !o.contains(b) && !b.contains(o) && near(b.getBoundingClientRect(), o.getBoundingClientRect()))
      // Las esquinas redondas dejan ver la pared, y ahí sí puede caer sombra.
      .map((o) => ({ name: name(o), ...box(o, o.tagName === "BUTTON" ? 5 : 0) })).filter((o) => o.width > 2 && o.height > 2) }));
})()`;

for (const [state, [width, height], press] of PLACES) {
  if (!state.startsWith(only)) continue;
  await browser.open(`http://127.0.0.1:${PORT}/index.html?estado=${state}`, { width, height });
  await sleep(1300);
  // Lo que se mueve solo no lo mueve el ratón.
  await browser.evaluate(`document.body.classList.add("calma")`);
  if (press) {
    await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => (b.innerText.trim() || b.ariaLabel) === ${JSON.stringify(press)}).click()`);
    await sleep(700);
  }
  const spots = await browser.evaluate(SURVEY);
  const bad = [];
  for (const { name, around, ...at } of spots) {
    const x = at.x + at.width / 2, y = at.y + at.height / 2;
    await mouse("mouseMoved", 1, height - 1);
    await sleep(520);
    const before = [];
    for (const other of around) before.push(await picture(other));
    for (const how of ["al pasar", "al apretar"]) {
      if (how === "al pasar") await mouse("mouseMoved", x, y);
      else await mouse("mousePressed", x, y, { button: "left", buttons: 1, clickCount: 1 });
      await sleep(how === "al pasar" ? 520 : 160);
      for (const [i, other] of around.entries()) {
        const after = await picture(other);
        const count = changed(before[i], after);
        if (count < ENOUGH) continue;
        bad.push(`${how} por «${name}» cambia «${other.name}» (${count})`);
        if (folder) for (const [when, data] of [["antes", before[i]], ["despues", after]]) writeFileSync(`${folder}/${state}-${bad.length}-${when}.png`, Buffer.from(data, "base64"));
      }
    }
    // Se suelta fuera: no se pulsa nada.
    await mouse("mouseMoved", 1, height - 1, { button: "left", buttons: 1 });
    await mouse("mouseReleased", 1, height - 1, { button: "left", clickCount: 1 });
  }
  check(`${state}${press ? `, con ${press}` : ""}: ${spots.length} botones`, bad.length === 0, bad.join("; "));
}

pages.close();
await browser.close();
finish();
