// Prueba el visor de punta a punta sin celular y sin abrir ventanas: un servicio de mentira
// (`examples/visor_de_prueba.rs`), la tubería, el canal y la página ya compilada en un
// navegador del mismo motor que WebView2, con la misma CSP que la app.
//   npm run build && cargo build -p mirror-desktop --example visor_de_prueba
//   node herramientas/probar-visor.mjs [segundos]        (respeta CARGO_TARGET_DIR)
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";
import { launch } from "./navegador.mjs";
import { checklist, PORT, servePages } from "./paginas.mjs";

const seconds = Number(process.argv[2] ?? 6);
const WIDTH = 720;
const HEIGHT = 1640;
const example = `${process.env.CARGO_TARGET_DIR ?? "D:/dev/cargo-target/principal"}/debug/examples/visor_de_prueba.exe`;
if (!existsSync(example)) throw new Error(`falta compilar ${example}`);

const { check, finish } = checklist();
const pages = servePages();
const browser = await launch();
const origin = `http://127.0.0.1:${PORT}`;
await browser.open(`${origin}/viewer.html?estado=visor-llamando`, { width: 540, height: 1000 });

// Un minuto de pantalla en movimiento, sin la promesa de orden en el SPS si así se pide.
const recorded = await browser.evaluate(`(async () => {
  const frames = [];
  const encoder = new VideoEncoder({ error: console.error, output(chunk) {
    const data = new Uint8Array(chunk.byteLength); chunk.copyTo(data);
    frames.push([chunk.type === "key" ? 1 : 0, data]);
  } });
  encoder.configure({ codec: "avc1.640033", width: ${WIDTH}, height: ${HEIGHT}, bitrate: 8e6, framerate: 60, latencyMode: "realtime",
    hardwareAcceleration: "prefer-hardware", avc: { format: "annexb" } });
  const canvas = new OffscreenCanvas(${WIDTH}, ${HEIGHT}); const g = canvas.getContext("2d");
  for (let i = 0; i < 300; i++) {
    g.fillStyle = "#212131"; g.fillRect(0, 0, ${WIDTH}, ${HEIGHT}); g.font = "40px sans-serif";
    for (let y = -1; y < 30; y++) { g.fillStyle = "hsl(" + (y * 37 % 360) + " 60% 65%)"; g.fillText("Mensaje número " + (y + (i >> 3)), 40 + (y % 5) * 30, y * 60 + (i * 7.5) % 60); }
    const frame = new VideoFrame(canvas, { timestamp: Math.round(i * 1e6 / 60) });
    encoder.encode(frame, { keyFrame: i === 0 }); frame.close();
    while (encoder.encodeQueueSize > 4) await new Promise((r) => setTimeout(r, 2));
  }
  await encoder.flush();
  const total = frames.reduce((n, [, d]) => n + 5 + d.length, 0);
  const file = new Uint8Array(total); const view = new DataView(file.buffer); let at = 0;
  for (const [key, data] of frames) { view.setUint32(at, data.length, true); file[at + 4] = key; file.set(data, at + 5); at += 5 + data.length; }
  let text = ""; for (let i = 0; i < file.length; i += 32768) text += String.fromCharCode(...file.subarray(i, i + 32768));
  return btoa(text);
})()`);
const folder = mkdtempSync(join(tmpdir(), "mirror-visor-"));
const video = join(folder, "video.bin");
writeFileSync(video, Buffer.from(recorded, "base64"));

let box;
const look = async () => { const seen = JSON.parse(await browser.evaluate(`(() => { const c = document.querySelector("canvas"); const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
  let lit = 0; for (let i = 0; i < d.length; i += 4) if (d[i] + d[i + 1] + d[i + 2] > 300) lit++; return JSON.stringify({ width: c.width, height: c.height, lit, box: c.getBoundingClientRect() }); })()`)); box = seen.box; return seen; };
const mouse = (type, x, y, extra = {}) => browser.send("Input.dispatchMouseEvent", { type, x: box.left + box.width * x, y: box.top + box.height * y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
const clickOn = async (label) => {
  const at = await browser.evaluate(`(() => { const b = [...document.querySelectorAll("button")].find((b) => (b.innerText.trim() || b.ariaLabel) === ${JSON.stringify(label)});
    const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...at, button: "left", clickCount: 1 });
  await sleep(150);
};
const press = async (key, code, windowsVirtualKeyCode, { text, modifiers = 0, hold = 30 } = {}) => {
  const base = { key, code, windowsVirtualKeyCode, modifiers };
  await browser.send("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", text, ...base });
  await sleep(hold);
  await browser.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
};
/** Tecla a tecla. `Input.insertText` escribe aunque el campo ya no tenga el foco. */
const typeLetters = async (word) => { for (const text of word) await press(text, `Key${text.toUpperCase()}`, text.toUpperCase().charCodeAt(0), { text }); };

// --- Con la primera imagen, la pantalla del celular de arcilla crece hasta ser el video ---
// Solo si alguien mira: sin el foco no hay animación que valga.
await browser.send("Emulation.setFocusEmulationEnabled", { enabled: true });
await browser.open(`${origin}/viewer.html?estado=visor-llamando`, { width: 540, height: 1000 });
await sleep(1500);
const growing = `document.querySelector("canvas").style.transform !== ""`;
const untilGrowing = `(async () => { void play([{ t: "device", name: "moto g60", phone: null, link: "live" }, { t: "stream", width: ${WIDTH}, height: ${HEIGHT} }, [${WIDTH}, ${HEIGHT}]]);
  for (const end = performance.now() + 5000; !(${growing}) && performance.now() < end;) await new Promise(requestAnimationFrame); })()`;
await browser.evaluate(untilGrowing);
await look();
for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.5);
const touched = await browser.evaluate(`[${growing}, sent.flatMap((m) => m.events ?? []).map((e) => e.Touch?.phase).join()]`);
check("la imagen ya se toca mientras crece", touched[0] && touched[1] === "down,up", JSON.stringify(touched));
const small = box.width;
await sleep(1200);
await look();
check("y acaba en su sitio", box.width > small && !(await browser.evaluate(growing)), `de ${Math.round(small)} a ${Math.round(box.width)} px de ancho`);
await browser.open(`${origin}/viewer.html?estado=visor-llamando`, { width: 540, height: 1000 });
await sleep(1500);
await browser.evaluate(untilGrowing);
await browser.evaluate(`play([[${HEIGHT}, ${WIDTH}]])`);
check("si gira mientras crece, la imagen nueva sale ya en su sitio", !(await browser.evaluate(growing)) && !(await browser.evaluate(`!!document.querySelector(".cover")`)));
await browser.send("Emulation.setFocusEmulationEnabled", { enabled: false });

// --- El celular gira a mitad de un arrastre y se queda quieto ---
// El aviso y la imagen viajan por caminos distintos: puede llegar antes cualquiera de los dos.
const [notice, image] = [`{ t: "stream", width: ${HEIGHT}, height: ${WIDTH} }`, `[${HEIGHT}, ${WIDTH}]`];
for (const [order, steps] of [["el aviso", [notice, image]], ["la imagen", [image, notice]]]) {
  await browser.open(`${origin}/viewer.html?estado=visor`, { width: 540, height: 1000 });
  await sleep(1200);
  await look();
  await mouse("mousePressed", 0.5, 0.5);
  for (const step of steps) { await browser.evaluate(`play([${step}])`); await sleep(400); }
  const turned = await look();
  const last = await browser.evaluate("sent.flatMap((m) => m.events ?? []).at(-1)");
  check(`si gira y llega antes ${order}, se ve entera y suelta el dedo`, turned.width === HEIGHT && turned.height === WIDTH && turned.lit > 5000
    && Math.abs(box.width / box.height - HEIGHT / WIDTH) < 0.01 && last === "ReleaseAll", `${turned.width}x${turned.height}, ${turned.lit} píxeles claros, ${JSON.stringify(last)}`);
  await mouse("mouseReleased", 0.5, 0.5);
}

// --- El servicio se reinicia con un envío a medias ---
await browser.open(`${origin}/viewer.html?estado=visor-archivo`, { width: 540, height: 1000 });
await sleep(1200);
const shows = (words) => browser.evaluate(`document.body.innerText.includes(${JSON.stringify(words)})`);
const sending = await shows("Enviando");
const phone = (link) => `{ t: "device", name: "moto g60", phone: null, link: "${link}" }`;
await browser.evaluate(`play([${phone("no_service")}, ${phone("live")}])`);
await sleep(300);
check("si el servicio se reinicia no queda un envío eterno", sending && !(await shows("Enviando")));

// --- Vuelve de un corte largo, o de estar minimizado: la imagen que quedaba es de antes ---
/** Cómo se ve la imagen y si al tocarla sale algo hacia el celular. */
async function imageAfter(step) {
  if (step) { await browser.evaluate(`play([${step}])`); await sleep(400); }
  const before = await browser.evaluate("sent.length");
  for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.5);
  return browser.evaluate(`(() => { const touches = sent.slice(${before}).filter((m) => m.t === "input").length;
    return (touches ? "se toca" : "no se toca") + (getComputedStyle(document.querySelector("canvas")).opacity === "1" ? ", nítida" : ", atenuada") + (document.body.innerText.includes("Volviendo a conectar") ? ", vuelve" : ""); })()`);
}
await browser.open(`${origin}/viewer.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
await look();
const seen = [];
// El aviso llega con un cuadro todavía en el decodificador, que también es de antes.
for (const step of ["", `[${WIDTH}, ${HEIGHT}], ${phone("calling")}`, phone("live"), `[${WIDTH}, ${HEIGHT}]`]) seen.push(await imageAfter(step));
const gone = "no se toca, atenuada, vuelve";
check("la imagen de antes no pasa por actual hasta que llega la nueva", seen.join(" | ") === ["se toca, nítida", gone, gone, "se toca, nítida"].join(" | "), seen.join(" | "));
// Si la nueva se adelantó al aviso, con el celular quieto no llegaría otra.
check("y pide una completa por si ya había pasado", await browser.evaluate(`sent.filter((m) => m.t === "keyframe").length`) === 1);
await browser.evaluate(`play([${phone("calling")}, { t: "ended", reason: "failed" }])`);
await sleep(100);
check("si al volver a llamarlo no contesta, dice que no responde", await shows("no responde"));

// --- El teclado vuelve al celular al usar los avisos ---
const lastInput = () => browser.evaluate("sent.flatMap((m) => m.events ?? []).at(-1)");
for (const [label, state, step] of [["Encender", "visor-apagado"], ["Cancelar", "visor-archivo"], ["Entendido", "visor-sin-permiso"], ["Entendido", "visor", `{ t: "error", text: "Algo salió mal." }`]]) {
  await browser.open(`${origin}/viewer.html?estado=${state}`, { width: 540, height: 1000 });
  await sleep(1200);
  if (step) { await browser.evaluate(`play([${step}])`); await sleep(100); }
  await clickOn(label);
  // El aviso se va, y con él su botón.
  if (state !== "visor-sin-permiso") await browser.evaluate(`play([${phone("live")}])`);
  await sleep(100);
  check(`«${label}» quita su aviso`, !(await browser.evaluate(`!!document.querySelector(".strips .notice")`)));
  await typeLetters("x");
  const last = await lastInput();
  check(`tras «${label}» se sigue escribiendo en el celular`, last?.Text === "x", JSON.stringify(last));
}
await browser.open(`${origin}/viewer.html?estado=visor-archivo`, { width: 540, height: 1000 });
await sleep(1200);
await clickOn("Teclado");
await typeLetters("hola");
await press("Enter", "Enter", 13, { text: "\r" });
const written = await lastInput();
check("con un envío en marcha también se abre la caja de texto", written?.Text === "hola", JSON.stringify(written));
await press("Tab", "Tab", 9);
await press("Escape", "Escape", 27);
await typeLetters("x");
check("Esc la cierra, también desde su botón, y se vuelve a escribir directo", !(await browser.evaluate(`!!document.querySelector(".write")`)) && (await lastInput())?.Text === "x");

await browser.open(`${origin}/viewer.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const keyboardAt = [];
for (const [name, code] of [["F6", 117], ["F6", 117], ["F6", 117], ["Escape", 27]]) { await press(name, name, code); keyboardAt.push(await browser.evaluate("document.activeElement.ariaLabel === 'Atrás' ? 'botones' : document.activeElement.tagName")); }
check("con F6 se va a los botones, y con F6 o con Esc se vuelve al celular", keyboardAt.join() === "botones,TEXTAREA,botones,TEXTAREA" && !(await lastInput()), keyboardAt.join());

// --- Un envío largo no tapa el celular mientras se usa ---
await browser.open(`${origin}/viewer.html?estado=visor-archivo`, { width: 540, height: 1000 });
await sleep(1200);
await look();
const covering = [await shows("Enviando")];
for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.3);
await sleep(100);
covering.push(await shows("Enviando"));
await browser.evaluate(`play([{ t: "file", transfer: 1, id: "b", name: "foto.jpg", sent: 3_400_000, size: 3_400_000, failed: false }])`);
await sleep(100);
covering.push(await shows("foto.jpg ya está en el celular"));
check("al tocar la imagen, el aviso del envío se aparta, y vuelve cuando termina", covering.join() === "true,false,true", covering.join());

// --- Un aviso que nadie aceptó no tapa que la imagen está parada ---
await browser.open(`${origin}/viewer.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const told = [];
for (const step of [`{ t: "error", text: "No se pudo enviar." }, ${phone("interrupted")}`, phone("live")]) {
  await browser.evaluate(`play([${step}])`);
  await sleep(100);
  told.push(await browser.evaluate(`document.querySelector(".strips .title")?.innerText`));
}
check("un corte se dice aunque quede un aviso por aceptar, que sigue ahí al volver", told.join(" | ") === "Se cortó. Volviendo a conectar | No se pudo enviar.", told.join(" | "));

// --- Con cualquier forma y cualquier letra se ve la imagen entera, y los botones se alcanzan ---
/** Lo que se sale de su sitio, o es demasiado pequeño para acertar. */
const outside = () => browser.evaluate(`[...document.querySelectorAll("main > canvas:not(.hidden), .column button, .message > *")].filter((e) => { const r = e.getBoundingClientRect(), right = e.closest("main")?.getBoundingClientRect().right ?? innerWidth;
  return r.top < 0 || r.left < 0 || r.bottom > innerHeight || r.right > right + 1 || e.scrollWidth > e.clientWidth + 1 || (e.matches(".column button") && Math.min(r.width, r.height) < 24); }).map((e) => e.ariaLabel || e.innerText || "la imagen").join()`);
for (const [width, height, name] of [[430, 840, "en un monitor"], [303, 551, "en un portátil"], [215, 420, "con la letra al 200 %"]]) {
  const out = [];
  for (const steps of [`{ t: "ended", reason: "failed" }`, `{ t: "ended", reason: "permission_missing" }`, `{ t: "ended", reason: "stopped_locally" }`, phone("no_service")]) {
    await browser.open(`${origin}/viewer.html?estado=visor-llamando`, { width, height, still: true });
    await sleep(300);
    await browser.evaluate(`play([${steps}])`);
    await sleep(100);
    out.push(await outside());
  }
  check(`de pie ${name}, lo que se dice no se mete en los botones`, out.join("") === "", out.join(" | "));
}
// Tumbado, la ventana mide la mitad de alto.
for (const [width, height, name] of [[1010, 440, "en un monitor"], [601, 253, "en un portátil"], [571, 240, "en la ventana más pequeña"], [505, 220, "con la letra al 200 %"], [300, 126, "con la letra al 200 % en un portátil"]]) {
  await browser.open(`${origin}/viewer.html?estado=visor-horizontal`, { width, height });
  await sleep(1200);
  const out = [await outside()];
  await browser.evaluate(`play([{ t: "ended", reason: "stopped_locally" }])`);
  await sleep(100);
  // Con tan poco sitio, las palabras se desplazan.
  if (height > 200) out.push(await outside());
  check(`tumbado ${name}, todo cabe`, out.join("") === "", out.join(" | "));
}

// --- Un programa que teclea un emoji lo entrega en dos mitades ---
await browser.open(`${origin}/viewer.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const halves = await browser.evaluate(`(() => { const field = document.querySelector("textarea"), before = sent.length;
  for (const half of "🙂".split("")) { field.value += half; field.dispatchEvent(new InputEvent("input", { data: half, bubbles: true })); }
  return sent.slice(before).flatMap((m) => m.events).map((e) => e.Text === "🙂" ? "entero" : "medio"); })()`);
check("un emoji que llega en dos mitades sale entero", halves.join() === "entero", halves.join());

const service = spawn(example, [video], { stdio: ["ignore", "pipe", "inherit"] });
const heard = [];
const url = await new Promise((resolve) => {
  createInterface({ input: service.stdout }).on("line", (line) => {
    const message = JSON.parse(line);
    message.url ? resolve(message.url) : heard.push(message);
  });
});

browser.problems.length = 0;
await browser.open(`${origin}/viewer.html?canal=${encodeURIComponent(url)}`, { width: 540, height: 1000 });
await sleep(1500);

// --- Imagen ---
const picture = await look();
check("la imagen se ve con su tamaño", picture.width === WIDTH && picture.height === HEIGHT && picture.lit > 5000, `${picture.width}x${picture.height}, ${picture.lit} píxeles claros`);

// --- Entrada ---
const inputs = () => heard.flatMap((m) => m.PhoneInput?.events ?? []);
const near = (value, part) => Math.abs(value - part * 65535) < 200;
/** Lo que llega al servicio por `action`: espera a que lleguen `expected` y un poco más, por si sobra algo. */
async function during(action, expected = 1) {
  const before = inputs().length;
  await action();
  for (let i = 0; i < 100 && inputs().length < before + expected; i++) await sleep(30);
  await sleep(200);
  return inputs().slice(before);
}

const click = await during(async () => { await mouse("mousePressed", 0.25, 0.5); await mouse("mouseReleased", 0.25, 0.5); }, 2);
check("un clic es un toque en su sitio", click.length === 2 && click[0].Touch?.phase === "down" && click[1].Touch?.phase === "up" && near(click[0].Touch.pos.x, 0.25) && near(click[0].Touch.pos.y, 0.5), JSON.stringify(click));

heard.length = 0;
const drag = await during(async () => { await mouse("mousePressed", 0.5, 0.8); for (let i = 0; i < 20; i++) { await mouse("mouseMoved", 0.5, 0.8 - i * 0.02); await sleep(8); } await mouse("mouseReleased", 0.5, 0.4); }, 2);
const moves = heard.filter((m) => m.PhoneTouchMove).map((m) => m.PhoneTouchMove.touches[0].pos.y);
check("arrastrar mueve el dedo", moves.length >= 8 && moves.every((y, i) => i === 0 || y <= moves[i - 1]) && near(drag.at(-1).Touch.pos.y, 0.4), `${moves.length} movimientos`);

const pinch = await during(async () => { await mouse("mousePressed", 0.4, 0.4, { modifiers: 2 }); await mouse("mouseReleased", 0.2, 0.2, { modifiers: 2 }); }, 4);
check("Ctrl y arrastrar pellizca", pinch.length === 4 && near(pinch[1].Touch.pos.x, 0.6) && near(pinch[3].Touch.pos.y, 0.8), `${pinch.length} toques`);

const back = await during(async () => { await mouse("mousePressed", 0.5, 0.5, { button: "right", buttons: 2 }); await mouse("mouseReleased", 0.5, 0.5, { button: "right" }); });
const home = await during(async () => { await mouse("mousePressed", 0.5, 0.5, { button: "middle", buttons: 4 }); await mouse("mouseReleased", 0.5, 0.5, { button: "middle" }); });
check("derecho es Atrás y central es Inicio", back.length === 1 && back[0].Global === "back" && home.length === 1 && home[0].Global === "home");

heard.length = 0;
const wheel = await during(() => browser.send("Input.dispatchMouseEvent", { type: "mouseWheel", x: box.left + box.width * 0.3, y: box.top + box.height * 0.6, deltaX: 0, deltaY: 100 }));
const hover = heard.find((m) => m.PhoneTouchMove)?.PhoneTouchMove.touches[0].pos;
check("la rueda desplaza donde está el ratón", wheel.length === 1 && wheel[0].Wheel?.dy === -120 && hover && near(hover.x, 0.3) && near(hover.y, 0.6), JSON.stringify(wheel));

const CTRL = 2;
const typed = await during(async () => { for (const [key, code, vk] of [["h", "KeyH", 72], ["ñ", "Semicolon", 192], ["Á", "KeyA", 65], ["@", "Digit2", 50]]) await press(key, code, vk, { text: key }); }, 4);
check("letras, ñ y tildes van como texto", typed.map((e) => e.Text).join("") === "hñÁ@", JSON.stringify(typed));

const composed = await during(async () => {
  await browser.send("Input.imeSetComposition", { text: "´", selectionStart: 1, selectionEnd: 1 });
  await browser.send("Input.imeSetComposition", { text: "é", selectionStart: 1, selectionEnd: 1 });
  await browser.send("Input.insertText", { text: "é" });
});
check("una composición se envía una vez, ya terminada", composed.length === 1 && composed[0].Text === "é", JSON.stringify(composed));

const emoji = await during(() => browser.send("Input.insertText", { text: "🙂👨‍👩‍👧" }));
check("los emojis llegan enteros", emoji.map((e) => e.Text).join("") === "🙂👨‍👩‍👧", JSON.stringify(emoji));

const pasteLines = 20_000;
const pasted = await during(() => browser.evaluate(`(() => { const data = new DataTransfer(); data.setData("text/plain", "línea «ñ»\\r\\n".repeat(${pasteLines}));
  document.querySelector("textarea").dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, cancelable: true, bubbles: true })); })()`));
check("un texto largo se pega de una vez", pasted.length === 1 && pasted[0].Text === "línea «ñ»\n".repeat(pasteLines), `${pasted[0]?.Text?.length} letras`);

const since = Date.now();
let held = 0;
const erase = await during(async () => { await press("Backspace", "Backspace", 8, { hold: 400 }); held = Date.now() - since; }, 4);
const downs = erase.filter((e) => e.Key?.down).length;
check("una tecla mantenida se recuerda cada 150 ms", downs >= 3 && downs <= 1 + held / 150 && erase.at(-1).Key.down === false && erase.every((e) => e.Key?.code === 0x0e), `${downs} avisos en ${held} ms`);

const copy = await during(async () => {
  await browser.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Control", code: "ControlLeft", windowsVirtualKeyCode: 17, modifiers: CTRL });
  await press("c", "KeyC", 67, { modifiers: CTRL });
  await browser.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Control", code: "ControlLeft", windowsVirtualKeyCode: 17 });
}, 4);
check("Ctrl+C va como teclas y no deja nada pulsado", JSON.stringify(copy.map((e) => [e.Key?.code, e.Key?.down])) === "[[29,true],[46,true],[46,false],[29,false]]", JSON.stringify(copy));

const early = await during(async () => { await clickOn("Teclado"); await browser.send("Input.insertText", { text: "sin prisa, ñandú" }); }, 0);
const sentNow = await during(async () => { await press("Enter", "Enter", 13, { text: "\r" }); });
check("la caja de texto no envía nada hasta pulsar Entrar", early.length === 0 && sentNow.length === 1 && sentNow[0].Text === "sin prisa, ñandú", JSON.stringify([early, sentNow]));
await clickOn("Teclado");
const direct = await during(() => browser.send("Input.insertText", { text: "x" }));
check("al cerrarla se vuelve a escribir directo", direct.length === 1 && direct[0].Text === "x", JSON.stringify(direct));

const lost = await during(async () => { await mouse("mousePressed", 0.5, 0.5); await browser.evaluate("window.dispatchEvent(new Event('blur'))"); }, 2);
check("al perder el foco suelta todo", lost.length === 2 && lost[1] === "ReleaseAll", JSON.stringify(lost));
await mouse("mouseReleased", 0.5, 0.5);

// --- Fluidez ---
heard.length = 0;
await sleep(seconds * 1000);
const reports = heard.map((m) => m.PhoneReport?.report).filter(Boolean);
const sum = (key) => reports.reduce((n, r) => n + r[key], 0);
const at = (key, p) => (reports.map((r) => r[key]).sort((a, b) => a - b)[Math.floor(p * (reports.length - 1))] / 1000).toFixed(1);
check("informa unas 10 veces por segundo", reports.length > seconds * 8 && reports.length < seconds * 11, `${reports.length} en ${seconds} s`);
check("muestra todos los cuadros", sum("frames_shown") > seconds * 57 && sum("frames_dropped") === 0, `${sum("frames_shown")} mostrados, ${sum("frames_dropped")} descartados`);
console.log(`      del servicio a pintarlo: p50 ${at("total_us", 0.5)} ms, p95 ${at("total_us", 0.95)} ms, máximo ${at("total_us", 1)} ms (promedios de 100 ms); decodificar p50 ${at("decode_us", 0.5)} ms`);

// --- Una página atascada ---
heard.length = 0;
await browser.evaluate("(() => { const end = performance.now() + 900; while (performance.now() < end); })()");
await sleep(1200);
const after = heard.map((m) => m.PhoneReport?.report).filter(Boolean).slice(-5);
check("tras un atasco pide una imagen completa y se pone al día", heard.some((m) => m.PhoneNeedsKeyframe) && after.every((r) => r.frames_shown >= 4 && r.total_us < 50_000), `total ${after.map((r) => (r.total_us / 1000).toFixed(1)).join(", ")} ms`);

check("la página no tuvo errores ni la CSP bloqueó nada", browser.problems.length === 0, browser.problems.join(" | "));

await browser.close();
await sleep(300);
check("al cerrarse la página se suelta todo", inputs().at(-1) === "ReleaseAll");
service.kill();
pages.close();
rmSync(folder, { recursive: true, force: true });
finish();
