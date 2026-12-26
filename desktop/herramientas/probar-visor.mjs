// Prueba el celular que se ve en la ventana, de punta a punta sin celular y sin abrir ventanas: un servicio de mentira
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
await browser.open(`${origin}/index.html?estado=visor-llamando`, { width: 540, height: 1000 });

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
/** Pulsa ese botón. Con el equipo ocupado, el que abre otro puede tardar en aparecer. */
const clickOn = async (label) => {
  const at = await browser.evaluate(`(async () => { const find = () => [...document.querySelectorAll("button")].find((b) => !b.closest("[inert]") && (b.ariaLabel || b.innerText.trim()) === ${JSON.stringify(label)});
    for (const end = performance.now() + 5000; !find() && performance.now() < end;) await new Promise((r) => setTimeout(r, 20));
    const r = find()?.getBoundingClientRect(); return r && { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!at) throw new Error(`no hay ningún botón «${label}» que se pueda pulsar`);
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
await browser.open(`${origin}/index.html?estado=visor-llamando`, { width: 540, height: 1000 });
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
await browser.open(`${origin}/index.html?estado=visor-llamando`, { width: 540, height: 1000 });
await sleep(1500);
await browser.evaluate(untilGrowing);
// Se mira en cuanto sale la nueva: lo que tarde en decodificarse depende de lo ocupado que esté el equipo.
const swung = await browser.evaluate(`(async () => { const image = document.querySelector("canvas"); play([[${HEIGHT}, ${WIDTH}]]);
  for (const end = performance.now() + 5000; image.width !== ${HEIGHT} && performance.now() < end;) await new Promise(requestAnimationFrame);
  await new Promise(requestAnimationFrame); return [image.width, ${growing}, !!document.querySelector(".cover")]; })()`);
check("si gira mientras crece, la imagen nueva sale ya en su sitio", swung.join() === `${HEIGHT},false,false`, swung.join());
await browser.send("Emulation.setFocusEmulationEnabled", { enabled: false });

// --- El celular gira a mitad de un arrastre y se queda quieto ---
// El aviso y la imagen viajan por caminos distintos: puede llegar antes cualquiera de los dos.
const [notice, image] = [`{ t: "stream", width: ${HEIGHT}, height: ${WIDTH} }`, `[${HEIGHT}, ${WIDTH}]`];
for (const [order, steps] of [["el aviso", [notice, image]], ["la imagen", [image, notice]]]) {
  await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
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
await browser.open(`${origin}/index.html?estado=visor-archivo`, { width: 540, height: 1000 });
await sleep(1200);
const reads = async (...words) => { const text = await browser.evaluate("document.body.innerText"); return words.every((one) => text.includes(one)); };
/** Todo eso está a la vista, o llega a estarlo: con el equipo ocupado tarda más. */
const shows = (...words) => browser.until(() => reads(...words), 5000);
/** Eso no está, o deja de estarlo. */
const lacks = (...words) => browser.until(async () => !(await reads(...words)), 5000);
const sending = await shows("Enviando");
const phone = (link) => `{ t: "device", name: "moto g60", phone: null, link: "${link}" }`;
await browser.evaluate(`tell([{ t: "snapshot", service: "connecting", state: null }]); play([${phone("no_service")}, ${phone("live")}])`);
await sleep(300);
check("si el servicio se reinicia no queda un envío eterno", sending && await lacks("Enviando"));

// --- Vuelve de un corte largo, o de estar minimizado: la imagen que quedaba es de antes ---
/** Cómo se ve la imagen y si al tocarla sale algo hacia el celular. */
async function imageAfter(step) {
  if (step) { await browser.evaluate(`play([${step}])`); await sleep(400); }
  const before = await browser.evaluate("sent.length");
  for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.5);
  return browser.evaluate(`(() => { const touches = sent.slice(${before}).filter((m) => m.t === "input").length;
    return (touches ? "se toca" : "no se toca") + (getComputedStyle(document.querySelector("canvas")).opacity === "1" ? ", nítida" : ", atenuada") + (document.body.innerText.includes("Volviendo a conectar") ? ", vuelve" : ""); })()`);
}
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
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
for (const [label, state, step] of [["Encender", "visor-apagado"], ["Cancelar", "visor-archivo"], ["Entendido", "visor-sin-permiso"], ["Entendido", "visor", { t: "error", text: "Algo salió mal." }]]) {
  await browser.open(`${origin}/index.html?estado=${state}`, { width: 540, height: 1000 });
  await sleep(1200);
  if (step) { await browser.evaluate(`tell([${JSON.stringify(step)}])`); await sleep(100); }
  await clickOn(label);
  // El aviso se va, y con él su botón.
  if (state !== "visor-sin-permiso") await browser.evaluate(`play([${phone("live")}])`);
  await sleep(100);
  check(`«${label}» quita su aviso`, !(await browser.evaluate(`!!document.querySelector(".strips .notice")`)));
  await typeLetters("x");
  const last = await lastInput();
  check(`tras «${label}» se sigue escribiendo en el celular`, last?.Text === "x", JSON.stringify(last));
}
await browser.open(`${origin}/index.html?estado=visor-archivo`, { width: 540, height: 1000 });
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

await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const keyboardAt = [];
for (const [name, code] of [["F6", 117], ["F6", 117], ["F6", 117], ["Escape", 27]]) { await press(name, name, code); keyboardAt.push(await browser.evaluate("document.activeElement.ariaLabel === 'Atrás' ? 'botones' : document.activeElement.tagName")); }
check("con F6 se va a los botones, y con F6 o con Esc se vuelve al celular", keyboardAt.join() === "botones,TEXTAREA,botones,TEXTAREA" && !(await lastInput()), keyboardAt.join());

// --- Un envío largo no tapa el celular mientras se usa ---
await browser.open(`${origin}/index.html?estado=visor-archivo`, { width: 540, height: 1000 });
await sleep(1200);
await look();
const covering = [await shows("Enviando")];
for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.3);
await sleep(100);
covering.push(await shows("Enviando"));
for (const sent of [2_400_000, 3_400_000]) {
  await browser.evaluate(`tell([{ t: "file", transfer: 1, id: "baaaaaaaaaaaaaaaaaaaaaaaaa", name: "foto.jpg", sent: ${sent}, size: 3_400_000, failed: false, incoming: false }])`);
  await sleep(100);
  covering.push(await shows("foto.jpg"));
}
check("al tocar la imagen, el aviso del envío se aparta aunque avance, y vuelve cuando termina", covering.join() === "true,false,false,true", covering.join());
// Mientras tanto terminó lo de otro celular, que aquí no se cuenta: que se vaya este no lo da por leído.
await browser.evaluate(`tell([{ t: "file", transfer: 2, id: "d", name: "otra.jpg", sent: 10, size: 10, failed: false, incoming: true }])`);
await sleep(3500);
const elsewhere = [!(await lacks("foto.jpg")), await shows("otra.jpg")];
await clickOn("Volver");
await sleep(800);
elsewhere.push(await shows("foto.jpg"), await shows("otra.jpg ya está en Descargas"));
check("lo que terminó de otro celular espera en el inicio", elsewhere.join() === "false,false,false,true", elsewhere.join());

// --- El volumen y las capturas ---
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await browser.evaluate("localStorage.clear()");
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
await look();
/** Lo que se pidió del sonido, y lo que enseña la tira. */
const volumes = () => browser.evaluate(`sent.filter((m) => m.t === "sound").map((m) => m.volume).join()`);
const level = () => browser.evaluate(`document.querySelector(".level")?.innerText.replace("\u00a0", " ") ?? "sin tira"`);
const atStart = await volumes();
await clickOn("Sonido");
const levels = [await level()];
for (const label of ["Bajar volumen", "Bajar volumen", "Subir volumen", "Silenciar"]) { await clickOn(label); levels.push(await level()); }
check("la primera vez se oye todo, y los botones lo cambian a la vista", atStart === "100" && levels.join() === "100 %,90 %,80 %,90 %,En silencio" && await volumes() === "100,90,80,90,0", `${levels.join()} | ${await volumes()}`);
for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.3);
await sleep(100);
check("al tocar la imagen, el volumen se aparta", await level() === "sin tira" && (await lastInput())?.Touch?.phase === "up", JSON.stringify(await lastInput()));
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const again = await volumes();
await clickOn("Sonido");
await clickOn("Quitar el silencio");
check("se recuerda de una vez a otra", again === "0" && await level() === "90 %", `${again}, ${await level()}`);
await press("Escape", "Escape", 27);
await typeLetters("x");
check("Esc cierra el volumen y se vuelve a escribir en el celular", await level() === "sin tira" && (await lastInput())?.Text === "x");

// Con el ratón, los botones no se quedan con el teclado: ni al abrir el volumen, ni al pulsar otro después, ni si se corta.
const focused = () => browser.evaluate("document.activeElement.ariaLabel?.split('.')[0] || document.activeElement.tagName");
const HANDS = "Lo que escribas va al celular";
const keys = [];
await clickOn("Sonido");
keys.push(await focused());
await clickOn("Atrás");
keys.push(await focused(), await level());
await clickOn("Sonido");
await browser.evaluate(`play([${phone("interrupted")}])`);
await sleep(100);
await browser.evaluate(`play([${phone("live")}])`);
await sleep(100);
keys.push(await level(), await focused());
await clickOn("Sonido");
await clickOn("Teclado");
await clickOn("Inicio");
keys.push(await focused());
await clickOn("Teclado");
check("con el ratón, el teclado sigue siendo del celular, o de la caja de texto", keys.join() === [HANDS, HANDS, "sin tira", "90 %", HANDS, "Texto para el celular"].join(), keys.join());
// Con el teclado se sigue en el volumen.
await press("F6", "F6", 117);
for (let i = 0; i < 4; i++) await press("Tab", "Tab", 9);
const reachedByKey = [await focused()];
await press("Enter", "Enter", 13, { text: "\r" });
await sleep(100);
reachedByKey.push(await focused());
await press("Enter", "Enter", 13, { text: "\r" });
reachedByKey.push(await level(), await focused());
await press("Escape", "Escape", 27);
await sleep(50);
reachedByKey.push(await focused());
check("con el teclado se llega al volumen, se cambia y se vuelve", reachedByKey.join() === ["Sonido", "Subir volumen", "100 %", "Subir volumen", HANDS].join(), reachedByKey.join());
await browser.evaluate("localStorage.clear()");

await browser.open(`${origin}/index.html?estado=visor-sin-sonido`, { width: 540, height: 1000 });
await sleep(1200);
const reasons = [await shows("Para oírlo aquí falta un permiso")];
await clickOn("Entendido");
reasons.push(await shows("Para oírlo aquí"));
await clickOn("Sonido");
reasons.push(await shows("Para oírlo aquí"));
await browser.evaluate(`play([{ t: "sound", state: "on" }])`);
await sleep(100);
check("si falta el permiso lo dice una vez, y otra a quien busca el volumen", reasons.join() === "true,false,true" && await level() === "100 %", `${reasons.join()}, ${await level()}`);

// Uno con una versión anterior no contesta. Actualizarlo no debe quitarle a la persona el aviso del permiso.
await browser.evaluate("localStorage.clear()");
await browser.open(`${origin}/index.html?estado=visor-sin-actualizar`, { width: 540, height: 1000 });
await sleep(1200);
const ancient = [await shows("actualiza Slipcast en el celular")];
await clickOn("Sonido");
ancient.push(await shows("actualiza Slipcast en el celular"), await level());
await clickOn("Entendido");
ancient.push(await shows("actualiza Slipcast en el celular"));
await browser.evaluate(`play([{ t: "sound", state: "no_permission" }])`);
await sleep(100);
ancient.push(await shows("Para oírlo aquí falta un permiso"));
check("si el celular es de antes del sonido, lo dice a quien busca el volumen", ancient.join() === "false,true,sin tira,false,true", ancient.join());
await browser.evaluate("localStorage.clear()");

await browser.open(`${origin}/index.html?estado=visor-apagado`, { width: 540, height: 1000 });
await sleep(1200);
await clickOn("Captura de pantalla");
await sleep(400);
const taken = await browser.evaluate(`(async () => { const picture = await createImageBitmap(pictures[0]); return [pictures.length, pictures[0].type, picture.width, picture.height].join(); })()`);
check("la captura es la imagen del celular a su tamaño, y avisa dónde quedó", taken === `1,image/png,${WIDTH},${HEIGHT}` && await shows("Captura guardada"), taken);
await clickOn("Ver");
check("«Ver» la enseña y quita el aviso", await browser.evaluate(`sent.at(-1).t`) === "show_saved" && await lacks("Captura guardada"));
await clickOn("Captura de pantalla");
const noted = await shows("Captura guardada");
check("y si no, se va solo", noted && await browser.until(() => reads("Captura guardada").then((there) => !there)) && await shows("Pantalla apagada"));

// --- Grabar en video ---
/** El botón de grabar: si está pulsado, si se puede pulsar, qué dice que hace y cuánto lleva. */
const recorder = () => browser.evaluate(`(() => { const b = document.querySelector('.column [aria-label="Grabar video"]'); return [b.ariaPressed, b.disabled ? "no se puede" : "se puede", b.title, b.innerText].join(); })()`);
const records = () => browser.evaluate(`sent.filter((m) => m.t === "record").map((m) => m.on).join()`);
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const pressed = [await recorder()];
const began = Date.now();
await clickOn("Grabar video");
pressed.push(await recorder());
await browser.until(async () => (await recorder()).endsWith("0:02"));
pressed.push(await recorder());
check("al grabar, el botón queda pulsado, dice cómo parar y cuenta el tiempo", Date.now() - began >= 2000 && pressed.join(" | ") === "false,se puede,Grabar video, | true,se puede,Detener la grabación,0:00 | true,se puede,Detener la grabación,0:02" && await records() === "true", pressed.join(" | "));
await typeLetters("x");
check("y se sigue escribiendo en el celular", (await lastInput())?.Text === "x");
await browser.evaluate(`play([${phone("interrupted")}])`);
await sleep(100);
const others = await browser.evaluate(`[...document.querySelectorAll(".column button:enabled")].map((b) => b.ariaLabel).join()`);
await clickOn("Grabar video");
await sleep(200);
const cut = [await records(), await shows("Video guardado", "moto g60 2026-12-25 22.40.05.mp4"), await recorder()];
check("durante un corte se puede parar, y dice dónde quedó", others === "Grabar video,Volver" && cut.join(" | ") === "true,false | true | false,no se puede,Grabar video,", `${others} | ${cut.join(" | ")}`);
await sleep(5200);
check("después se vuelve a contar que está cortado", await lacks("Video guardado") && await shows("Volviendo a conectar"));
await browser.evaluate(`play([${phone("live")}, { t: "video_saved", name: "uno.mp4", parts: 3 }]); tell([{ t: "error", text: "La grabación se detuvo." }])`);
await sleep(5600);
const stopped = [await shows("La grabación se detuvo."), await shows("Video guardado")];
await clickOn("Entendido");
stopped.push(await shows("Video guardado", "En 3 partes", "uno.mp4"));
await clickOn("Ver");
check("si se detuvo sola se lee antes por qué, y después se puede ver lo que quedó", stopped.join() === "true,false,true" && await browser.evaluate(`sent.at(-1).t`) === "show_saved" && await lacks("Video guardado"), stopped.join());
await browser.evaluate(`play([{ t: "recording", seconds: 3599 }])`);
check("si la página vuelve a cargar, sigue contando por donde iba", await browser.until(async () => (await recorder()).endsWith(",1:00:00")), await recorder());

// --- Un aviso que nadie aceptó no tapa que la imagen está parada ---
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const told = [];
for (const step of [`tell([{ t: "error", text: "No se pudo enviar." }]); play([${phone("interrupted")}])`, `play([${phone("live")}])`]) {
  await browser.evaluate(step);
  await sleep(100);
  told.push(await browser.evaluate(`document.querySelector(".strips .title")?.innerText`));
}
check("un corte se dice aunque quede un aviso por aceptar, que sigue ahí al volver", told.join(" | ") === "Se cortó. Volviendo a conectar | No se pudo enviar.", told.join(" | "));

// --- Con cualquier forma y cualquier letra se ve la imagen entera, y los botones se alcanzan ---
/** Lo que se sale de su sitio, o es demasiado pequeño para acertar. Uno pulsado se encoge un poco, y eso no cuenta. */
const outside = () => browser.evaluate(`[...document.querySelectorAll("main > canvas:not(.hidden), .column button, .message > *, .ways > *, .tune > *")].filter((e) => { const r = e.getBoundingClientRect(), right = e.closest("main")?.getBoundingClientRect().right ?? innerWidth;
  return r.top < 0 || r.left < 0 || r.bottom > innerHeight || r.right > right + 1 || e.scrollWidth > e.clientWidth + 1 || (e.matches(".column button, .tune button") && Math.min(e.offsetWidth, e.offsetHeight) < 24); }).map((e) => e.ariaLabel || e.innerText || "la imagen").join()`);
for (const [width, height, name] of [[430, 840, "en un monitor"], [303, 551, "en un portátil"], [215, 420, "con la letra al 200 %"]]) {
  const out = [];
  for (const steps of [`{ t: "ended", reason: "failed" }`, `{ t: "ended", reason: "permission_missing" }`, `{ t: "ended", reason: "stopped_locally" }`, phone("no_service")]) {
    await browser.open(`${origin}/index.html?estado=visor-llamando`, { width, height, still: true });
    await sleep(300);
    await browser.evaluate(`play([${steps}])`);
    await sleep(100);
    out.push(await outside());
  }
  await browser.open(`${origin}/index.html?estado=visor`, { width, height });
  await sleep(1200);
  await clickOn("Sonido");
  out.push(await outside());
  await browser.evaluate(`play([{ t: "recording", seconds: 3753 }])`);
  await sleep(500);
  out.push(await outside());
  check(`de pie ${name}, lo que se dice no se mete en los botones`, out.join("") === "", out.join(" | "));
}
// Tumbado, la ventana mide la mitad de alto.
for (const [width, height, name] of [[1010, 440, "en un monitor"], [740, 330, "a medio agrandar"], [660, 285, "algo más pequeño"], [601, 253, "en un portátil"], [571, 240, "en la ventana más pequeña"], [505, 220, "con la letra al 200 %"], [300, 126, "con la letra al 200 % en un portátil"]]) {
  await browser.open(`${origin}/index.html?estado=visor-horizontal`, { width, height });
  await sleep(1200);
  const out = [await outside()];
  await clickOn("Sonido");
  out.push(await outside());
  for (const seconds of [59, 3753]) {
    await browser.evaluate(`play([{ t: "recording", seconds: ${seconds} }])`);
    await sleep(500);
    out.push(await outside());
  }
  await browser.evaluate(`play([{ t: "ended", reason: "stopped_locally" }])`);
  await sleep(100);
  // Con tan poco sitio, las palabras se desplazan.
  if (height > 200) out.push(await outside());
  check(`tumbado ${name}, todo cabe`, out.join("") === "", out.join(" | "));
}

// --- Cuando ya no hay imagen, lo que cuenta la tira no tapa lo que hay que leer y pulsar ---
/** Lo que queda debajo de la tira, y si ella misma se sale. */
const buried = (what) => browser.evaluate(`(() => { const strip = document.querySelector(".strips").getBoundingClientRect();
  const under = [...document.querySelectorAll(${JSON.stringify(what)})].filter((e) => { const r = e.getBoundingClientRect(); return r.top < strip.bottom && r.bottom > strip.top && r.left < strip.right && r.right > strip.left; }).map((e) => e.innerText);
  return [...under, ...(strip.top < 0 || strip.bottom > innerHeight ? ["la tira se sale"] : []), ...(strip.height ? [] : ["no hay tira"])].join(); })()`);
const EVERYTHING = ".message h2, .message .nota, .ways > *";
// Con la letra muy grande no caben las dos cosas: al menos, los botones. Y si además la ventana es muy baja, ni eso: que se pueda leer.
for (const [state, width, height, name, what] of [["visor", 430, 840, "de pie", EVERYTHING], ["visor", 290, 521, "de pie en la ventana más pequeña", EVERYTHING], ["visor", 215, 420, "de pie con la letra al 200 %", ".ways > *"],
  ["visor-horizontal", 1010, 440, "tumbado", EVERYTHING], ["visor-horizontal", 571, 240, "tumbado en la ventana más pequeña", EVERYTHING], ["visor-horizontal", 505, 220, "tumbado con la letra al 200 %", "nada"], ["visor-horizontal", 300, 126, "tumbado con la letra al 200 % en un portátil", "nada"]]) {
  await browser.open(`${origin}/index.html?estado=${state}`, { width, height, still: true });
  await sleep(1200);
  await browser.evaluate(`play([{ t: "ended", reason: "requested" }, { t: "video_saved", name: "moto g60 2026-12-25 22.40.05.mp4", parts: 1 }]); tell([{ t: "error", text: "La grabación terminó porque el PC se bloqueó o se durmió. Lo grabado está en Videos." }])`);
  await sleep(200);
  const under = [await buried(what)];
  await browser.evaluate(`[...document.querySelectorAll(".strips button")].at(-1).click()`);
  await sleep(100);
  under.push(await buried(what));
  check(`si la grabación terminó sin imagen, el aviso no estorba ${name}`, under.join("") === "", under.join(" | "));
}

// --- Un programa que teclea un emoji lo entrega en dos mitades ---
await browser.open(`${origin}/index.html?estado=visor`, { width: 540, height: 1000 });
await sleep(1200);
const halves = await browser.evaluate(`(() => { const field = document.querySelector("textarea"), before = sent.length;
  for (const half of "🙂".split("")) { field.value += half; field.dispatchEvent(new InputEvent("input", { data: half, bubbles: true })); }
  return sent.slice(before).flatMap((m) => m.events).map((e) => e.Text === "🙂" ? "entero" : "medio"); })()`);
check("un emoji que llega en dos mitades sale entero", halves.join() === "entero", halves.join());

// --- Del inicio al celular y de vuelta, en la misma ventana ---
const HOME = [880, 580], TALL = [446, 860];
const resize = ([width, height]) => browser.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
/** La ventana cambia de forma en 300 ms, como en la app. */
async function glide(from, to) {
  for (const start = Date.now(), end = start + 300; ;) {
    const part = Math.min(1, (Date.now() - start) / (end - start)), way = part * part * (3 - 2 * part);
    await resize(from.map((side, i) => Math.round(side + (to[i] - side) * way)));
    if (part === 1) return;
  }
}
/** En el inicio, con un celular que solo contesta cuando se le dice, y anotando en cada cuadro dónde está el de arcilla, contado desde el centro. */
async function atHome(how = {}) {
  await browser.send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await browser.open(`${origin}/index.html?estado=casa&celular=visor-llamando`, { width: HOME[0], height: HOME[1], ...how });
  await browser.evaluate(`window.rooms = { phone: ${JSON.stringify(TALL)}, home: ${JSON.stringify(HOME)} }; window.track = [];
    const note = () => { const figure = [...document.querySelectorAll('.skin[src$="celular.webp"]')].find((e) => !e.closest(".leaving"))?.getBoundingClientRect();
      if (figure) track.push([figure.x + figure.width / 2 - innerWidth / 2, figure.y + figure.height / 2 - innerHeight / 2]); requestAnimationFrame(note); }; note()`);
  await sleep(1500);
}
const orders = () => browser.evaluate(`asked.map((r) => r.t).filter((t) => /_phone$/.test(t)).join()`);
/** Lo que queda en la página cuando ya no se mueve nada. */
const leftovers = () => browser.evaluate(`[...document.querySelectorAll(".leaving, .gliding, .entering, .stage > canvas")].map((e) => e.className || e.tagName).join()`);
/** Lo más que se movió de un cuadro al siguiente, y en cuántos se movió. */
const jump = () => browser.evaluate(`(() => { const steps = track.slice(1).map(([x, y], i) => Math.hypot(x - track[i][0], y - track[i][1])); return [Math.round(Math.max(0, ...steps)), steps.filter((step) => step > 1).length]; })()`);
/** Sin saltos. Con el equipo ocupado salen tan pocos cuadros que cada uno tiene que moverse mucho, y no dice nada. */
const smooth = ([most, drawn]) => most > 0 && (most < 60 || drawn < 10);
const answer = `play([{ t: "stream", width: ${WIDTH}, height: ${HEIGHT} }, [${WIDTH}, ${HEIGHT}]])`;
const visible = () => browser.evaluate(`!!document.querySelector("main > canvas:not(.hidden)")`);

await atHome();
await browser.evaluate("track.length = 0");
const before = clickOn("Ver celular");
await browser.evaluate(`new Promise((done) => { const look = () => document.querySelector(".viewer") ? done() : requestAnimationFrame(look); look(); })`);
const placed = await browser.evaluate(`(() => { const r = document.querySelector(".window:not(.leaving)").getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height), Math.round(r.x + r.width / 2 - innerWidth / 2)].join(); })()`);
check("al pulsar, lo que llega se coloca ya para la forma del celular, en el centro", placed === "446,860,0", placed);
await before;
await glide(HOME, TALL);
await sleep(500);
check("las palabras del inicio se van y se dice a quién se llama", await shows("Llamando a moto g60") && await lacks("Enviar archivo\n") && await leftovers() === "", await leftovers());
const moved = await jump();
check("el celular de arcilla llega a su sitio sin saltos", smooth(moved), `${moved[0]} px de un cuadro a otro, como mucho, en ${moved[1]}`);
await browser.evaluate(answer);
await sleep(1200);
check("y con la primera imagen se convierte en ella", await visible() && await leftovers() === "" && await orders() === "open_phone");

await browser.evaluate("track.length = 0");
const away = clickOn("Volver");
// En cuanto está, antes de que dé tiempo a moverla.
const returned = await browser.evaluate(`new Promise((done) => { const watch = new MutationObserver(() => look()); watch.observe(document.body, { childList: true, subtree: true });
  const look = () => { const image = document.querySelector(".stage > canvas"); if (image) { watch.disconnect(); done(Math.round(image.getBoundingClientRect().width)); } }; look(); })`);
check("al volver, la imagen sale de donde estaba", returned > 300, `${returned} px de ancho`);
await away;
await glide(TALL, HOME);
await sleep(1200);
check("encoge hasta el celular de arcilla y queda el inicio, sin nada de lo anterior", await shows("Ver celular") && await lacks("Llamando") && await leftovers() === "" && await orders() === "open_phone,close_phone", await leftovers());
check("con el foco en el título", await browser.evaluate("document.activeElement.innerText") === "moto g60");

// La imagen se adelanta a la ventana: espera, pero no se pierde ningún cuadro ni se queda sin salir.
await atHome();
const ahead = await browser.evaluate(`(async () => { const start = performance.now(), until = async (ready) => { while (!ready()) await new Promise(requestAnimationFrame); };
  [...document.querySelectorAll("button")].find((b) => b.innerText === "Ver celular").click();
  await until(() => document.querySelector(".viewer") && sent.length); await ${answer}; await until(() => sent.some((m) => m.t === "shown"));
  return { hidden: !!document.querySelector("main > canvas.hidden"), ms: Math.round(performance.now() - start) }; })()`);
await resize(TALL);
await sleep(100);
check("si la imagen se adelanta, espera a que la ventana termine", ahead.hidden && await visible(), JSON.stringify(ahead));
await atHome();
await clickOn("Ver celular");
await browser.evaluate(answer);
await sleep(700);
check("y si la ventana no llega a su forma, no espera más de medio segundo", await visible() && await browser.evaluate(`!document.querySelector(".gliding")`));

// Al contestar, la app cuenta otra vez el tamaño, casi siempre el mismo, y la imagen llega detrás. No se empieza nada de nuevo.
for (const [name, phone, wait] of [["con la ventana de camino", TALL, 150], ["maximizada", HOME, 700]]) {
  await atHome();
  await browser.evaluate(`rooms.phone = ${JSON.stringify(phone)}; window.scenes = new Set(); window.grown = 0;
    const count = () => { scenes.add(document.querySelector(".viewer .stage")); if (document.querySelector("canvas.entering")?.style.transform) grown++; requestAnimationFrame(count); }; count()`);
  await clickOn("Ver celular");
  if (phone === TALL) void glide(HOME, TALL);
  await sleep(wait);
  await browser.evaluate(`tell([{ t: "viewing", phone: { number: 2, id: "x", name: "moto g60" }, room: ${JSON.stringify(phone.map((side) => side + (phone === TALL ? 9 : 0)))} }]); ${answer}`);
  if (phone === TALL) await resize(TALL.map((side) => side + 9));
  await sleep(1300);
  const grew = await browser.evaluate(`[scenes.size - scenes.has(null), grown, !!document.querySelector("main > canvas:not(.hidden)")]`);
  check(`si contesta ${name}, la escena es la misma y la imagen crece desde ella`, grew[0] === 1 && grew[1] > 5 && grew[2], `escenas, cuadros y a la vista: ${grew.join()}`);
}

// Al contestar resulta que está tumbado: las figuras van a su sitio nuevo con la ventana, que todavía no tiene imagen.
const WIDE = [890, 392];
await atHome();
await clickOn("Ver celular");
await glide(HOME, TALL);
await sleep(500);
await browser.evaluate(`track.length = 0; tell([{ t: "viewing", phone: { number: 2, id: "x", name: "moto g60" }, room: ${JSON.stringify(WIDE)} }])`);
await glide(TALL, WIDE);
await sleep(500);
const turned = await jump();
await browser.evaluate(`play([{ t: "stream", width: ${HEIGHT}, height: ${WIDTH} }, [${HEIGHT}, ${WIDTH}]])`);
await sleep(900);
await look();
check("si al contestar está tumbado, todo se recoloca sin saltos", smooth(turned) && await visible() && await leftovers() === "" && Math.abs(box.width / box.height - HEIGHT / WIDTH) < 0.02, `${turned[0]} px, ${Math.round(box.width)}x${Math.round(box.height)}`);

// Se vuelve justo cuando la imagen empieza a crecer: lo que quedaba por hacer se olvida.
await atHome();
await clickOn("Ver celular");
await glide(HOME, TALL);
await sleep(400);
await browser.evaluate(answer);
await browser.evaluate(`new Promise((done) => { const look = () => document.querySelector("canvas.entering") ? done() : requestAnimationFrame(look); look(); })`);
await sleep(60);
await browser.evaluate(`document.querySelector(".back").click()`);
await glide(TALL, HOME);
await sleep(1200);
check("volver a mitad de crecer recoge la imagen desde donde iba", await shows("Ver celular") && await leftovers() === "", await leftovers());

// Cambiar de idea, varias veces seguidas y a mitad de cualquier cosa.
await atHome();
for (let i = 0; i < 5; i++) {
  for (const label of ["Ver celular", "Volver"]) {
    await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => !b.closest("[inert]") && (b.ariaLabel || b.innerText.trim()) === ${JSON.stringify(label)}).click()`);
    if (i % 2) browser.evaluate(answer).catch(() => {});
    await sleep(40 + 130 * i);
  }
}
await sleep(1500);
check("ir y volver sin esperar deja el inicio como estaba", await shows("moto g60", "Ver celular") && !(await browser.evaluate(`!!document.querySelector(".viewer")`)) && await leftovers() === "", await leftovers());
await browser.evaluate(`tell([{ t: "viewing", phone: { number: 90, id: "a", name: "moto g60" }, room: null }])`);
await sleep(100);
await browser.evaluate(`tell([{ t: "viewing", phone: { number: 91, id: "b", name: "Tableta" }, room: ${JSON.stringify(TALL)} }])`);
await sleep(900);
const channels = await browser.evaluate("channels.size");
check("de un celular a otro se pasa sin volver al inicio, y el canal del primero se cierra", await browser.evaluate(`document.querySelectorAll(".viewer").length`) === 1 && await leftovers() === "" && channels === 1, `${channels} canales`);

/** Pulsa, espera a que se cumpla `ready` y mira en ese mismo cuadro. */
const glance = (press, ready, look) => browser.evaluate(`(async () => { ${press}; while (!(${ready})) await new Promise(requestAnimationFrame); return ${look}; })()`);
const opacity = (selector) => `+getComputedStyle(document.querySelector(${JSON.stringify(selector)})).opacity`;
const enter = `[...document.querySelectorAll("button")].find((b) => b.innerText === "Ver celular").click()`;
const leaveNow = `document.querySelector(".viewer .back").click()`;
await atHome();
await glance(enter, `document.querySelector(".viewer")`, "0");
check("lo que aún no había aparecido no asoma al irse", await glance(leaveNow, `document.querySelector(".leaving .column")`, opacity(".leaving .column")) < 0.5);

await atHome();
await browser.evaluate(`tell([{ t: "file", transfer: 1, id: "baaaaaaaaaaaaaaaaaaaaaaaaa", name: "foto.jpg", sent: 1_200_000, size: 3_400_000, failed: false, incoming: false }])`);
await sleep(400);
const soon = await glance(enter, `document.querySelector(".viewer")`, opacity(".strips"));
await glide(HOME, TALL);
await sleep(400);
const strip = `document.querySelector(".strips .notice").getBoundingClientRect()`;
const uncovered = await glance(`void ${answer}`, `document.querySelector("canvas.entering")?.getBoundingClientRect().bottom > ${strip}.bottom`,
  `(() => { const r = ${strip}; return !!document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2).closest(".strips"); })()`);
check("un aviso no se monta sobre el inicio que se va, ni lo tapa la imagen al crecer", soon < 0.5 && uncovered, `${soon}, ${uncovered}`);

// De una vista sin figuras, y a otra que no las enseña porque la letra es muy grande.
const large = [607, 400];
await atHome();
await clickOn("Ajustes");
await sleep(500);
check("desde Ajustes, las figuras no salen encima de lo que se está yendo", await glance(`tell([{ t: "viewing", phone: { number: 2, id: "baaaaaaaaaaaaaaaaaaaaaaaaa", name: "moto g60" }, room: ${JSON.stringify(TALL)} }])`, `document.querySelector(".viewer .stage.ready")`, opacity(".viewer .stage")) < 0.5);
await browser.open(`${origin}/index.html?estado=visor`, { width: 300, height: 580 });
await browser.evaluate(`window.rooms = { phone: [300, 580], home: ${JSON.stringify(large)} }`);
await sleep(1500);
const fading = await glance(leaveNow, `document.querySelector(".window:not(.leaving) > main")`, `!!document.querySelector("body > canvas")`);
await glide([300, 580], large);
await sleep(300);
check("con la letra muy grande, al volver la imagen se funde en vez de desaparecer", fading && await shows("Ver celular") && !(await browser.evaluate(`!!document.querySelector("body > canvas")`)));

await atHome({ still: true });
await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => b.innerText === "Ver celular").click()`);
await sleep(40);
const still = [await leftovers(), await browser.moving(), await shows("Llamando a moto g60")];
await browser.evaluate(answer);
await sleep(100);
still.push(await visible(), await browser.evaluate(`document.querySelector("main > canvas").style.transform`));
await browser.evaluate(`document.querySelector(".back").click()`);
await sleep(60);
still.push(await shows("Ver celular"), await leftovers(), await browser.moving());
check("con movimiento reducido va directo", JSON.stringify(still) === JSON.stringify(["", 0, true, true, "", true, "", 0]), JSON.stringify(still));

// La app lo cuenta otra vez al girar: el celular y su canal son los mismos.
await browser.open(`${origin}/index.html?estado=visor`, { width: TALL[0], height: TALL[1] });
await sleep(1200);
await browser.evaluate(`window.first = sent; tell([{ t: "viewing", phone: { number: 1, id: "baaaaaaaaaaaaaaaaaaaaaaaaa", name: "moto g60" }, room: [890, 392] }])`);
await sleep(100);
await look();
const filled = Math.round(box.width);
for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, 0.5, 0.5);
check("que la ventana cambie de forma no le quita el canal", await browser.evaluate(`first === sent && sent.at(-1).t === "input"`));
await sleep(600);
await look();
check("mientras gira la imagen llena la ventana, y después cabe entera", filled === TALL[0] - 70 && Math.abs(box.width / box.height - WIDTH / HEIGHT) < 0.01, `${filled}, ${Math.round(box.width)}x${Math.round(box.height)}`);

// --- La cuenta atrás se ve por encima, sin cortar nada ---
await browser.open(`${origin}/index.html?estado=visor`, { width: TALL[0], height: TALL[1] });
await sleep(1200);
await browser.evaluate(`tell([{ t: "power", countdown: { action: "shutdown", seconds: 10, firmware: false } }])`);
await sleep(300);
const over = await browser.evaluate(`(() => { const top = document.elementFromPoint(innerWidth / 2, innerHeight / 3); return [!!top.closest(".over"), !!document.querySelector(".viewer"), document.activeElement.innerText, document.scrollingElement.scrollHeight <= innerHeight].join(); })()`);
check("la cuenta atrás de apagado tapa el celular sin cortarlo", over === "true,true,No apagar,true" && await shows("Este PC se apagará en"), over);
const reached = [];
for (let i = 0; i < 4; i++) { await press("Tab", "Tab", 9, { modifiers: 8 }); reached.push(await browser.evaluate(`!!document.activeElement.closest(".viewer")`)); }
check("y con el teclado no se llega a los botones tapados", !reached.includes(true));
await press("Escape", "Escape", 27);
await sleep(200);
await typeLetters("x");
check("con Esc se cancela, y se sigue escribiendo en el celular", await browser.evaluate(`asked.at(-1).t`) === "cancel_power" && await lacks("se apagará") && (await lastInput())?.Text === "x");
const afterwards = [];
for (const label of ["Teclado", "Sonido"]) {
  await clickOn(label);
  await browser.evaluate(`tell([{ t: "power", countdown: { action: "shutdown", seconds: 10, firmware: false } }])`);
  await sleep(300);
  await press("Escape", "Escape", 27);
  await sleep(200);
  afterwards.push(await focused());
}
check("y también con la caja de texto o el volumen abiertos", afterwards.join() === `Texto para el celular,${HANDS}`, afterwards.join());
await browser.send("Emulation.setFocusEmulationEnabled", { enabled: false });
// Lo de «Canvas2D» es por mirar la imagen desde aquí.
for (const [width, height, name] of [[923, 394, "tumbado"], [320, 582, "de pie, con Windows al 150 %"]]) {
  await browser.open(`${origin}/index.html?estado=visor-energia`, { width, height });
  await sleep(1200);
  const [above, below] = await browser.evaluate(`(() => { const r = document.querySelector(".over main > div").getBoundingClientRect(); return [r.y, innerHeight - r.bottom].map(Math.round); })()`);
  check(`con el celular ${name}, la cuenta atrás queda en medio`, above > 60 && below > 60, `${above} px arriba y ${below} abajo`);
}
const problems = browser.problems.filter((problem) => !problem.startsWith("Canvas2D"));
check("y en todo eso la página no dio errores", problems.length === 0, problems.join(" | "));

const service = spawn(example, [video], { stdio: ["ignore", "pipe", "inherit"] });
const heard = [];
const url = await new Promise((resolve) => {
  createInterface({ input: service.stdout }).on("line", (line) => {
    const message = JSON.parse(line);
    message.url ? resolve(message.url) : heard.push(message);
  });
});

browser.problems.length = 0;
await browser.open(`${origin}/index.html?estado=visor&canal=${encodeURIComponent(url)}`, { width: 540, height: 1000 });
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

// --- Lo nuevo, por el canal de verdad ---
heard.length = 0;
await clickOn("Captura de pantalla");
for (let i = 0; i < 100 && !heard.some((m) => m.picture); i++) await sleep(30);
check("una captura llega entera a la app", heard.find((m) => m.picture)?.picture.join() === `${WIDTH},${HEIGHT}`, JSON.stringify(heard.find((m) => m.picture)));
await clickOn("Sonido");
await clickOn("Silenciar");
await sleep(200);
check("silenciar no devuelve el sonido al celular: sigue pedido", heard.filter((m) => m.PhoneSound).every((m) => m.PhoneSound.enabled));
await clickOn("Sonido");

// --- Fluidez ---
heard.length = 0;
await sleep(seconds * 1000);
const reports = heard.map((m) => m.PhoneReport?.report).filter(Boolean);
const sum = (key) => reports.reduce((n, r) => n + r[key], 0);
const at = (key, p) => (reports.map((r) => r[key]).sort((a, b) => a - b)[Math.floor(p * (reports.length - 1))] / 1000).toFixed(1);
check("informa unas 10 veces por segundo", reports.length > seconds * 8 && reports.length < seconds * 11, `${reports.length} en ${seconds} s`);
// Los que llegaron se saben por su número: cuántos por segundo da el servicio de mentira depende del equipo.
const shown = sum("frames_shown") - reports[0].frames_shown, arrived = reports.at(-1).last_frame - reports[0].last_frame;
check("muestra todos los cuadros", shown === arrived && shown > seconds * 30 && sum("frames_dropped") === 0,
  `${shown} mostrados de ${arrived}, ${sum("frames_dropped")} descartados, ${Math.round(shown / seconds)} por segundo`);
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
