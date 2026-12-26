// Recorre la ventana principal ya compilada con los datos de ejemplo, en un navegador sin
// ventana del mismo motor que WebView2 y con la CSP de la app.
//   npm run build && node herramientas/probar-ventana.mjs
// Los ayudantes están ocultos (src/lib/features.ts): con `npm run build -- --mode ayudantes` los prueba también.
import { readFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { launch } from "./navegador.mjs";
import { checklist, PORT, servePages } from "./paginas.mjs";

const { check, finish } = checklist();
const asked = [];
const pages = servePages((path) => asked.push(path));
const browser = await launch();
/** El idioma en que se abre lo siguiente. */
let spoken = "es";
const open = async (state, how = {}) => {
  await browser.open(`http://127.0.0.1:${PORT}/index.html?estado=${state}&idioma=${spoken}`, { width: 880, height: 580, ...how });
  await sleep(400);
};
const text = () => browser.evaluate("document.body.innerText");
const reads = async (...parts) => { const all = await text(); return parts.every((part) => all.includes(part)); };
/** Todo eso está a la vista, o llega a estarlo: con el equipo ocupado tarda más. */
const shows = (...parts) => browser.until(() => reads(...parts), 5000);
/** Eso no está, o deja de estarlo. */
const lacks = (...parts) => browser.until(async () => !(await reads(...parts)), 5000);
/** Pulsa de verdad, con el ratón, el botón que dice `label` (el número `nth` si hay varios), y espera a que pase. */
const click = async (label, nth = 0, wait = 350) => {
  const box = await browser.evaluate(`(async () => { const find = () => [...document.querySelectorAll("button")].filter((b) => !b.closest("[inert]") && (b.innerText.trim() || b.ariaLabel) === ${JSON.stringify(label)})[${nth}];
    for (const end = performance.now() + 5000; (find()?.disabled ?? true) && performance.now() < end;) await new Promise((r) => setTimeout(r, 20));
    const b = find(); b?.scrollIntoView({ block: "nearest" }); const r = b?.getBoundingClientRect(); return r && !b.disabled ? { x: r.x + r.width / 2, y: r.y + r.height / 2 } : null; })()`);
  if (!box) throw new Error(`no hay ningún botón «${label}» que se pueda pulsar`);
  for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...box, button: "left", clickCount: 1 });
  await sleep(wait);
};
const key = async (name, code) => {
  for (const type of ["rawKeyDown", "keyUp"]) await browser.send("Input.dispatchKeyEvent", { type, key: name, code: name, windowsVirtualKeyCode: code });
  await sleep(300);
};
const type = (what) => browser.send("Input.insertText", { text: what });
/** Hace que lleguen esos avisos del servicio, seguidos. */
const tell = async (...events) => { await browser.evaluate(`tell(${JSON.stringify(events)})`); await sleep(400); };
/** Lo que la ventana ha pedido de ese tipo, lo último al final. */
const requests = (type) => browser.evaluate(`asked.filter((r) => r.t === ${JSON.stringify(type)})`);
/** Lo que dice el botón principal. */
const main = () => browser.evaluate(`[...document.querySelectorAll("main .boton")].map((b) => b.innerText.trim()).join()`);
/** Lo que se mide se mide en los dos idiomas: ninguno es siempre el más largo. */
const LANGUAGES = [["es", ""], ["en", ", en inglés"]];

await open("sin-dispositivos");
check("sin dispositivos, lo primero es el código, que también descarga la app", await shows("Une tu PC con tu celular", "Escanea un código con el celular para descargar Slipcast en él", "No necesitas cable.", "Preparar por cable") && await main() === "Unir sin cable");
await click("Preparar por cable");
check("el cable muestra sus pasos", await shows("Prepara el celular por cable", "Instalar Slipcast", "Unir los dos"));
await key("Escape", 27);
check("Escape vuelve de donde se vino", await main() === "Unir sin cable");
await click("Unir sin cable", 0, 600);
check("el código aparece, y dice qué hacer con la app y sin ella", await shows("Escanea este código con la cámara del celular y descarga Slipcast.", "Si ya la tiene, ábrela", "Preparar por cable", "Este PC se llama PC de la sala") && await browser.evaluate(`!!document.querySelector('.code[role="img"] path')`));
await click("Preparar por cable");
await key("Escape", 27);
check("también desde el cable, si se vino del código", await shows("Escanea este código"));
await tell({ t: "invite", text: "SLIPCAST1:D60JR3TECT3S.1L3+MV-V/GSN5K4QLXZNGYCY321CDCLBYALA0", ttl_secs: 120 });
check("si el código no lleva a la página, no promete descargar nada", await shows("Abre Slipcast en el celular y escanea este código.", "elige este PC en el celular") && await lacks("descarga Slipcast"));
await click("Preparar por cable");
await click("Usar el código");
await key("Escape", 27);
check("y desde el código, al inicio", await shows("Une tu PC con tu celular"));

/** Cómo va el cable: cada paso, y si terminó. */
const wire = (grant, pair, more) => ({ t: "cable", steps: [["find", "done"], ["install", "done"], ["grant", grant], ["pair", pair]], help: null, problems: [], confirm: null, finished: false, guide: [], ...more });
const SETTINGS = { lan_only: false, cloud_url: null, allow_control: true, share_audio: true, share_clipboard: true, max_fps: 120, lock_after_session: false, allow_power: true,
  cloud: "slipcast", notify_updates: true, keep_available: false, sleep_told: false, phone_alerts: true };
const WAKE = { adapter: null, mac: null, armed: "yes", from_shutdown: "yes", shutdown_option: null, fast_startup_off: true, wired: true, can_open_firmware: true,
  board: "other", model: "", sleep: { after_s: null, modern: false, battery: false } };
/** Un estado del servicio con esos dispositivos, y con lo que cambie en el resto. */
const state = (part, ...devices) => ({ t: "snapshot", service: "ready", state: { id: "a", name: "PC", version: "0.4.2", cloud_online: true, port_open: true, settings: SETTINGS, wake: WAKE,
  cloud_refused: null, port_problem: null, no_picture: null, ...part,
  devices: devices.map((d) => ({ kind: "phone", online: false, last_seen_ms: Date.now(), viewing_pc: false, viewed_from_pc: false, path: null, rtt_us: null, phone: null, outdated: null, version: null, ...d })) } });
const having = (...devices) => state({}, ...devices);
const joined = { t: "pairing_ended", paired: "moto g60" };
await open("cable");
await tell({ t: "pairing_confirm", name: "Otro" }, wire("done", "active"));
check("por cable, lo que pidió otro con el código ya no cuenta", await shows("Prepara el celular por cable") && await lacks("Otro"));
await tell({ t: "pairing_confirm", name: "moto g60" });
check("en el último paso, lo que hay que hacer es aceptar en Windows", await shows("Acepta el aviso de Windows", "“moto g60” espera tu respuesta"));
await tell(having({ id: "e", name: "moto g60" }), joined);
check("al unirse por cable sigue ahí para contar cómo quedó", await shows("Prepara el celular por cable"));
await tell(wire("done", "done", { finished: true }));
await click("Terminar");
check("y al terminar, en el inicio no parece que se haya perdido", await shows("moto g60", "Unidos") && await lacks("Sin conexión"));
await open("cable");
await tell(wire("failed", "done", { help: "Falta algo.", problems: ["Batería"], finished: true }));
check("y dice lo que falta", await shows("El celular no quedó listo", "Batería", "Dejarlo así"));
await click("Usar el código");
check("al cambiar de vista el foco va al título, no se pierde", await browser.evaluate("document.activeElement.innerText") === "Une tu celular");
await click("Preparar por cable");
check("y la preparación anterior ya no se ve", await lacks("Batería"));
await key("Escape", 27);
check("con el teclado también, y sin contorno: el título no se pulsa", await browser.evaluate("document.activeElement.tagName + getComputedStyle(document.activeElement).outlineStyle") === "H1none");

// --- Unir un celular
/** Las casillas: qué cifras tienen, sin las que se están yendo, dónde están y si el teclado escribe en ellas. */
const slots = () => browser.evaluate(`(() => { const field = document.querySelector(".field"), all = [...document.querySelectorAll(".slot")];
  return { digits: all.map((s) => s.querySelector(".tile:not([inert])")?.innerText ?? "_").join(""), value: field?.value, focused: !!field && document.activeElement === field,
    at: all.map((s) => { const r = s.getBoundingClientRect(); return [r.x, r.y, r.width].map(Math.round).join(); }).join(" ") }; })()`);
const keys = async (what, wait = 350) => {
  for (const text of what) {
    const key = { key: text, code: `Digit${text}`, windowsVirtualKeyCode: text.charCodeAt(0) };
    await browser.send("Input.dispatchKeyEvent", { type: "keyDown", ...key, text });
    await browser.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
  }
  await sleep(wait);
};
const sent = () => browser.evaluate(`asked.filter((r) => r.t === "pairing_number").map((r) => r.digits).join()`);
const focused = () => browser.evaluate("document.activeElement.innerText");
const said = () => browser.evaluate(`document.querySelector("[role=status]").innerText`);
const drawn = () => browser.evaluate(`[...document.querySelectorAll(".code path")].map((path) => path.getAttribute("d").length).join()`);
const NEW = "moto g(60)", ask = (left) => ({ t: "pairing_ask", name: NEW, left });
const invite = (ended) => ({ t: "invite", text: "SLIPCAST1:VD0WQL1K2HO5 8LDB7GP9T%0/XK4QLXZNGYCY321CDCLBYAL5C100070", ttl_secs: 120, ...(ended && { ended }) });

await open("unir&callado");
const first = await drawn();
await tell(ask(3));
await sleep(300);
let now = await slots();
check("si lo pide uno de cerca, dice quién y ya se puede escribir", await shows(`“${NEW}”`, "quiere unirse", "Escribe el número que ves en él.") && now.focused && await lacks("Preparar por cable"));
const place = now.at;
await keys("0a4 8");
now = await slots();
check("cada cifra cae en su casilla, y lo que no es una cifra no cuenta", now.digits === "048___");
check("un lector de pantalla las dice una a una", now.value === "0 4 8");
await tell(invite());
now = await slots();
check("que el código cambie no quita el foco, ni mueve las casillas, ni borra lo escrito", await drawn() !== first && now.focused && now.at === place && now.digits === "048___");
await tell({ t: "plugged", phone: true });
check("ni que se enchufe un celular", (await slots()).focused && (await slots()).at === place && await shows("Escribe el número"));
await keys("299");
check("a la sexta se envía solo, y una vez", await sent() === "048299");
await tell(ask(2));
now = await slots();
check("si no era, lo dice y se puede escribir otra vez en el mismo sitio", await shows("No coincide. Te quedan 2 intentos.") && now.digits === "______" && now.focused && now.at === place);
check("y un lector de pantalla se entera", await said() === "No coincide. Te quedan 2 intentos.");

await keys("0482");
await key("Backspace", 8);
check("se puede borrar", (await slots()).digits === "048___");
const second = await browser.evaluate(`(() => { const r = document.querySelectorAll(".slot")[1].getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...second, button: "left", clickCount: 1 });
await keys("7");
check("y cambiar una de en medio pulsándola", (await slots()).digits === "078___");
// Como al pegar, pero sin tocar el portapapeles del equipo.
await browser.evaluate(`document.querySelector(".field").dispatchEvent(new InputEvent("beforeinput", { inputType: "insertFromPaste", data: "048 291", bubbles: true, cancelable: true }))`);
await sleep(350);
check("y pegarlo entero, como venga", await sent() === "048299,048291");
await key("Enter", 13);
await keys("5");
check("lo que se pulse de más no lo envía otra vez", await sent() === "048299,048291" && await shows("quiere unirse"));

await tell({ t: "pairing_confirm", name: NEW });
check("después falta aceptar en Windows, y desde aquí no se puede", await shows("Acepta el aviso de Windows", `“${NEW}” espera tu respuesta. Comprueba que en él diga que falta aceptar.`)
  && await browser.evaluate(`[...document.querySelectorAll("button")].map((b) => b.innerText).join()`) === "Volver");
check("el foco queda en el título, no en un botón", (await focused()).startsWith("Acepta el aviso") && (await said()).includes("espera tu respuesta"));
await key("Enter", 13);
check("así el Intro de más no hace nada", await shows("Acepta el aviso de Windows") && await sent() === "048299,048291");
// El mismo celular, de antes de reinstalar Slipcast en él, sigue en la lista. El servicio los ordena por su clave.
await tell(having({ id: "e", name: NEW }, { id: "z", name: NEW, last_seen_ms: Date.now() - 86_400_000 }), { t: "pairing_ended", paired: NEW });
check("al unirse vuelve al inicio, y ahí está el celular", await shows(NEW, "Unidos", `${NEW} ya está unido a este PC`) && await lacks("Sin conexión"));
check("y del código no queda nada", await browser.evaluate(`!document.querySelector(".code")`));
await click("Entendido", 0, 800);
check("quitar el aviso no dice que se perdió", await shows("Unidos") && await lacks("ya está unido"));
await click("Ver celular");
check("y el que se ve es el que se acaba de unir, no otro con su nombre", (await requests("open_phone")).map((r) => r.id).join() === "e" && await browser.evaluate(`!!document.querySelector(".viewer")`));
await click("Volver", 0, 800);
await tell(having({ id: "e", name: NEW }));
await click("Ajustes");
await sleep(12_000);
await click("Volver");
check("mientras el servicio no lo haya buscado, no se dice que no está", await shows("Unidos") && await lacks("Sin conexión"));
await tell(having({ id: "e", name: NEW, online: true }));
check("y en cuanto aparece, se dice cómo está", await shows("Disponible"));

await open("unir-numero");
const wall = { x: 860, y: 300 };
for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...wall, button: "left", clickCount: 1 });
check("pulsar la pared no le quita el foco al número", (await slots()).focused);
await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => b.innerText === "Volver").focus()`);
await keys("04");
check("y si está en otro sitio, las cifras van igual a su casilla", (await slots()).digits === "04____");
await tell(invite("no_answer"), ask(3));
check("si el celular empieza de nuevo, lo escrito para el número anterior no se queda", (await slots()).digits === "______" && (await slots()).focused);

await open("unir");
await browser.evaluate(`window.titles = []; new MutationObserver(() => titles.push(document.querySelector("h1")?.innerText)).observe(document.body, { subtree: true, childList: true, characterData: true })`);
await tell(ask(3));
await tell(invite("no_answer"), { t: "pairing_confirm", name: "Otro celular" });
check("si uno le quita el sitio a otro, no se enseña un motivo entre los dos", await shows("“Otro celular” espera tu respuesta") && !(await browser.evaluate(`titles.some((title) => title?.includes("dejó de responder"))`)));
await tell(invite("declined"));
check("si termina mal dice por qué, con el código nuevo ya a la vista", await shows("En Windows se contestó que no", "Preparar por cable") && await browser.evaluate(`!!document.querySelector(".code path")`) && (await focused()).startsWith("En Windows"));

// Las casillas se van en medio segundo largo: lo que se pegue mientras tanto no es para nadie.
await open("unir-numero&callado");
await keys("111111", 0);
await tell(invite("wrong_digits"));
await browser.evaluate(`(() => { const clipboardData = new DataTransfer(); clipboardData.setData("text/plain", "048291");
  document.activeElement.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true })); })()`);
await keys("5");
check("a la tercera se acaba, y lo que se pegue o se pulse después no va a ningún sitio", await shows("El número no coincidió") && await sent() === "111111" && (await focused()).startsWith("El número"));

await open("unir-numero");
await tell({ t: "snapshot", service: "missing", state: null });
check("si el servicio se va, lo dice, con el foco en el título", await focused() === "Slipcast no está funcionando en este PC");
await tell(having());
check("y cuando vuelve hay otro código, sin nada de lo de antes, y el foco también", await focused() === "Une tu celular" && await lacks("quiere unirse") && await browser.evaluate(`!!document.querySelector(".code path")`));

await open("unir-cerrado");
check("si se cerró, hay que pedir otro código", await shows("Hubo demasiados intentos", "Pide otro código para seguir.") && !(await browser.evaluate(`!!document.querySelector(".code path")`)));
await click("Otro código", 0, 600);
check("y sale otro", await shows("Une tu celular") && await browser.evaluate(`!!document.querySelector(".code path")`));
await open("unir-otra-ventana");
check("si se pidió en otra ventana lo dice, y se puede traer a esta", await shows("Se está uniendo en otra ventana", "Otro código"));

// Solo un administrador une un celular: se dice en vez de enseñar un código o de empezar con el cable.
const ADMIN = "Para unir un celular, entra en Windows con una cuenta de administrador. Después podrás usarlo también en esta.";
const DENIED = ["Hace falta un administrador", ADMIN];
/** Los botones que hay, sin contar el de volver ni el de los ajustes. */
const offers = () => browser.evaluate(`[...document.querySelectorAll("button")].map((b) => b.innerText.trim()).filter((label) => !["Volver", "Ajustes"].includes(label)).join()`);
await open("sin-dispositivos-corriente");
check("en una cuenta corriente, sin ninguno unido, el inicio ya lo dice y no ofrece nada", await shows("Une tu PC con tu celular", ADMIN) && await offers() === "" && await lacks("Escanea un código"));
await open("celular-antiguo-corriente");
check("ni ofrece actualizar por cable el que ya está unido", await shows("Para actualizarla, entra en Windows con una cuenta de administrador.") && await lacks("Actualizar por cable"));
await open("unir-corriente");
check("en una cuenta corriente lo dice, sin código y sin ofrecer nada que no vaya a servir", await shows(...DENIED) && await offers() === "" && !(await browser.evaluate(`!!document.querySelector(".code path")`)));
check("y un lector de pantalla se entera", (await focused()).startsWith(DENIED[0]) || (await said()).startsWith(DENIED[0]));
await click("Volver");
check("y se vuelve al inicio, con los que ya están unidos", await shows("moto g60", "Ver celular"));
await open("cable-corriente");
check("por cable también, antes de empezar", await shows(...DENIED) && await offers() === "" && await lacks("Instalar Slipcast"));

await open("unir");
check("sin nada enchufado, el cable es la segunda opción", await main() === "" && await shows("Preparar por cable"));
await tell({ t: "plugged", phone: true });
check("al enchufar un celular se ofrece, y pasa a ser lo principal", await main() === "Preparar por cable" && await shows("Hay un celular enchufado") && (await said()).startsWith("Hay un celular enchufado"));
await tell({ t: "plugged", phone: false });
check("y si se quita, vuelve a su sitio", await main() === "" && await shows("Escanea este código"));

await open("unir", { still: true });
const moves = [];
for (const event of [invite(), ask(3), ask(2), { t: "pairing_confirm", name: NEW }, invite("declined")]) {
  await browser.evaluate(`tell([${JSON.stringify(event)}])`);
  await sleep(60);
  moves.push(await browser.moving());
}
await sleep(300);
check("con movimiento reducido no se mueve nada, y todo se ve igual", moves.every((count) => count === 0) && await shows("En Windows se contestó que no")
  && await browser.evaluate(`document.querySelectorAll(".code path").length`) === 1, moves.join());

// Cuanto más grande el cuadro, de más lejos se lee. Lo que da de sí un código que además es un enlace: 41 cuadros.
for (const [width, height, least] of [[720, 520, 7.5], [880, 580, 8.5]]) {
  await open("unir", { width, height });
  const side = await browser.evaluate(`(() => { const svg = document.querySelector(".code svg"); return svg.getBoundingClientRect().width / svg.viewBox.baseVal.width; })()`);
  check(`en una ventana de ${width} x ${height}, cada cuadro del código mide al menos ${least} px`, side >= least, side.toFixed(2));
}
/**
 * Lo que no cabe: a lo ancho, o el texto en su botón. Las acciones empiezan un poco antes que el texto. A lo alto, solo
 * si tampoco se puede llegar a ello.
 */
const cut = (tall) => browser.evaluate(`(() => { const main = document.querySelector("main"), box = main.getBoundingClientRect(), foot = document.querySelector("footer").getBoundingClientRect().top;
  const { paddingLeft, paddingRight } = getComputedStyle(main), left = box.left + parseFloat(paddingLeft), right = box.right - parseFloat(paddingRight), inside = document.createRange();
  return [...main.querySelectorAll("h1, p, li, button, .slots")].filter((e) => { const r = e.getBoundingClientRect(); inside.selectNodeContents(e); const text = inside.getBoundingClientRect();
    return r.right > right + 1 || r.left < left - 13 || e.scrollWidth > e.clientWidth + 1 || (e.matches("button") && (text.top < r.top || text.bottom > r.bottom))
      || (${tall} && (r.top < 0 || r.bottom > foot)); }).map((e) => e.innerText || e.className); })()`);
const long = "Samsung Galaxy S24 Ultra de María Fernanda Rodríguez de la Oficina";
const TIGHT = [[720, 520, "en la ventana más pequeña"], [440, 290, "con la letra al 200 %"], [360, 260, "con la letra al 200 % en la más pequeña"],
  [480, 520, "con la letra al 200 % en media pantalla"], [360, 520, "con la letra al 200 % en la más estrecha"]];
for (const [language, how] of LANGUAGES) for (const [width, height, name] of TIGHT) {
  spoken = language;
  const missing = [];
  for (const events of [[], [{ t: "plugged", phone: true }], [{ ...ask(3), name: long }], [{ ...ask(3), name: long }, { ...ask(2), name: long }], [{ t: "pairing_confirm", name: long }], ...["expired", "no_answer", "declined", "wrong_digits", "unattended", "reused"].map((why) => [invite(why)]),
    [{ t: "pairing_ended", paired: null, reason: "too_many_attempts" }], [{ t: "pairing_ended", paired: null, reason: "not_admin" }]]) {
    await open("unir", { width, height });
    if (events.length) await tell(...events);
    missing.push(...await cut(height > 300));
  }
  for (const denied of ["cable-corriente", "sin-dispositivos-corriente", "celular-antiguo-corriente"]) {
    await open(denied, { width, height });
    missing.push(...await cut(height > 300));
  }
  check(`${name} no se corta nada${how}`, missing.length === 0, missing.join(" | "));
}
spoken = "es";

// --- La guía de cada marca, por cable
const brands = (folder) => JSON.parse(readFileSync(new URL(`../../android/app/src/main/res/${folder}/marcas.json`, import.meta.url), "utf8"));
const BRANDS = brands("raw-es");
/** Buscando el celular, con el que se bloqueó la instalación, y con el que se unió pero negó los permisos. */
const SEARCHING = { steps: [["find", "active"], ["install", "pending"], ["grant", "pending"], ["pair", "pending"]], finished: false };
const REFUSED = { steps: [["find", "done"], ["install", "failed"], ["grant", "pending"], ["pair", "pending"]], finished: true };
const guided = (how, help, guide) => ({ ...wire("failed", "done", { finished: true }), ...how, help, guide });
/** Lo que presenta cada guía: activar la depuración, el controlador, la instalación y los permisos. */
const INTROS = { es: ["El celular está conectado, pero falta activar la depuración. Haz esto en él; si algo no aparece, búscalo con la lupa de Ajustes:",
  "Windows no tiene el controlador de este celular. Espera un minuto por si lo está instalando; si no cambia nada, haz esto:",
  "El celular bloqueó la instalación. Haz esto:", "Ya está unido a este PC, pero el celular no dejó dar los permisos. Haz esto en él:"],
en: ["The phone is connected, but debugging is still off. Do this on it; if you can't find something, use the search in Settings:",
  "Windows doesn't have the driver for this phone. Wait a minute in case it's being installed; if nothing changes, do this:",
  "The phone blocked the installation. Do this:", "It's paired with this PC, but the phone didn't allow granting the permissions. Do this on it:"] };
const guides = Object.entries({ es: BRANDS, en: brands("raw") }).flatMap(([language, all]) => Object.entries(all).flatMap(([brand, { depurar = [], controlador = [], instalar = [], permitir = [] }]) => [
  [`${brand}, depurar, ${language}`, SEARCHING, INTROS[language][0], depurar],
  [`${brand}, controlador, ${language}`, SEARCHING, INTROS[language][1], controlador],
  [`${brand}, instalar, ${language}`, REFUSED, INTROS[language][2], instalar],
  [`${brand}, permitir, ${language}`, {}, INTROS[language][3], permitir],
])).filter(([, , , steps]) => steps.length);
for (const [width, height, name] of [[880, 580, "en la ventana de siempre"], ...TIGHT]) {
  await open("cable", { width, height });
  const missing = [];
  for (const [which, how, help, steps] of guides) {
    await browser.evaluate(`tell(${JSON.stringify([guided(how, help, steps)])})`);
    await sleep(60);
    if (!(await shows(help, ...steps))) missing.push(`${which}: falta algo`);
    missing.push(...(await cut(height > 300 && width > 700)).map((what) => `${which}: ${what}`));
    // Lo que no cabe a lo alto se tiene que poder alcanzar, y la salida seguir a la vista.
    const reach = await browser.evaluate(`(() => { const main = document.querySelector("main"), foot = document.querySelector("footer").getBoundingClientRect();
      main.scrollTop = 1e6; const last = [...main.querySelectorAll("li, button")].at(-1).getBoundingClientRect(), ok = last.bottom <= foot.top + 1 && foot.bottom <= innerHeight + 1 && document.scrollingElement.scrollHeight <= innerHeight;
      main.scrollTop = 0; return ok; })()`);
    if (!reach) missing.push(`${which}: no se llega al final`);
  }
  check(`las ${guides.length} guías caben ${name}`, missing.length === 0, missing.slice(0, 6).join(" | "));
}
await open("cable");
await tell(guided(SEARCHING, "Haz esto en él:", BRANDS.samsung.depurar));
check("un lector de pantalla oye la frase y sus pasos juntos", await browser.evaluate(`(() => { const said = document.querySelector("main [aria-live]"); return said.innerText.includes("Haz esto en él:") && said.querySelectorAll("ol > li").length === 3; })()`));
await tell({ ...guided(SEARCHING, "Haz esto en él:", ["Lo mismo.", "Lo mismo."]), problems: ["Y lo mismo.", "Y lo mismo."] });
check("una guía que repite una frase no estropea la página", await browser.evaluate(`document.querySelectorAll("main :is([aria-live] ol, ul) > li").length`) === 4);
await tell({ ...guided(SEARCHING, null, []), steps: [["find", "done"], ["install", "active"], ["grant", "pending"], ["pair", "pending"]] });
check("y al dejar de hacer falta, la guía se va", await lacks("Número de compilación") && await shows("No desconectes el cable hasta que termine"));

await open("recien-instalado");
check("así la abre el instalador: con el código delante, sin moverse ni poner el foco en nada", await shows("Une tu PC con tu celular") && await main() === "Unir sin cable"
  && await browser.evaluate("document.activeElement === document.body && !document.querySelector('.moved')"));
await open("ajustes");
await tell({ t: "show_pairing" });
check("si estaba abierta en otra pantalla, viene al inicio, y entonces el foco sí", await focused() === "moto g60");
for (const [state, title] of [["cable", "Prepara el celular por cable"], ["unir", "Une tu celular"]]) {
  await open(state);
  await tell({ t: "show_pairing" });
  check(`pero no deja a medias a quien ya se está uniendo, en «${state}»`, await shows(title));
}

// Al abrir, todo está ya en su sitio: si la primera imagen saliera vacía, Chromium tiraría los clics.
await browser.send("Page.addScriptToEvaluateOnNewDocument", { source: "window.arrivals = []; addEventListener('animationstart', (e) => arrivals.push(e.animationName));" });
await open("casa");
check("la ventana sale ya puesta", !(await browser.evaluate("arrivals.some((name) => /arrive|appear/.test(name))")));
// Y nada espera a una animación: se pulsa lo que todavía está entrando.
await click("Ajustes", 0, 40);
const arriving = await browser.evaluate("document.getAnimations().some((a) => a.playState === 'running')");
await click("Volver", 0, 40);
check("una vista se puede usar antes de que termine de entrar", arriving && await shows("Ver celular") && await lacks("Dispositivos"));

await open("sin-dispositivos");
await click("Unir sin cable");
if (await shows("Preparar un televisor")) {
  await click("Preparar un televisor");
  check("el televisor se prepara en tres pasos, con los nombres de sus menús", await shows("Prepara un televisor", "Compilación del SO de Android TV", "Depuración inalámbrica", "código de vinculación"));
  const disabled = (label) => browser.evaluate(`[...document.querySelectorAll("button")].find((b) => b.innerText === ${JSON.stringify(label)}).disabled`);
  await type("192.168.1.86");
  await sleep(200);
  check("si a la dirección le falta el final, lo dice", await shows("después de los dos puntos") && await disabled("Preparar"));
  await type(":37205");
  await key("Tab", 9);
  await type("48292");
  await sleep(200);
  check("con el código a medias todavía no se puede", await disabled("Preparar"));
  await type("4");
  await browser.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
  await sleep(400);
  check("Intro basta para empezar", await shows("Preparando el televisor", "Conectar", "Dejarlo de ayudante"));
  await click("Volver");
  check("volver lleva al código", await shows("Une tu celular"));

  await open("televisor-direccion");
  await type("192.168.1.86:37205");
  await key("Tab", 9);
  await type("482924");
  await click("Preparar");
  check("si ya lo aceptó, solo pide el otro número", await shows("Falta un número", "No hace falta otro código") && await browser.evaluate("document.querySelectorAll('input').length") === 1);
  check("y deja escrito lo que no cambia", await browser.evaluate("document.querySelector('input').value") === "192.168.1.86:");
  await open("encendido");
  await click("Preparar un televisor");
  await click("Volver");
  check("al televisor también se llega desde el encendido, y se vuelve ahí", await shows("ErP Ready"));
} else {
  for (const state of ["sin-dispositivos", "casa", "unir", "unir-cerrado", "encendido", "encendido-incompleto"]) {
    await open(state);
    const all = (await text()).toLowerCase();
    check(`sin ayudantes, «${state}» no los menciona`, !["televisor", "ayudante", "fuera de casa"].some((word) => all.includes(word)));
  }
}

await open("en-uso");
check("en uso dice quién usa el PC", await shows("Está usando este PC", "lo usa moto g60", "Desconectar"));
await click("Desconectar");
check("y se puede cortar", await lacks("Desconectar") && await shows("disponible en casa y fuera"));
await click("Enviar archivo");
check("un envío muestra su avance", await shows("Enviando", "12 MB de 84 MB"));
await click("Cancelar");
check("cancelarlo no es un fallo", await lacks("Enviando") && await lacks("No se pudo"));

// --- Lo que envía el celular
await open("recibiendo");
check("lo que llega del celular se ve llegar, y no se confunde con un envío", await shows("Recibiendo Vacaciones en la playa.mp4", "31 MB de 84 MB") && await lacks("Enviando") && await browser.evaluate(`!!document.querySelector(".strip progress")`));
await click("Cancelar");
check("y se puede cancelar como los demás", await lacks("Recibiendo") && JSON.stringify(await requests("cancel_file")) === '[{"t":"cancel_file","transfer":1}]');
await tell({ t: "file", transfer: 1, id: "e", name: "Vacaciones en la playa.mp4", sent: 9, size: 10, failed: true, incoming: true });
check("sin que después parezca un fallo", await lacks("No se pudo"));
// Una foto llega en menos de lo que se tarda en soltar el botón, y la tira pasa a la siguiente.
await open("recibiendo");
const stop = await browser.evaluate(`(() => { const r = [...document.querySelectorAll(".strip button")].find((b) => b.innerText.trim() === "Cancelar").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
await browser.send("Input.dispatchMouseEvent", { type: "mousePressed", ...stop, button: "left", clickCount: 1 });
await tell({ t: "file", transfer: 1, id: "e", name: "uno.jpg", sent: 10, size: 10, failed: false, incoming: true }, { t: "file", transfer: 2, id: "e", name: "dos.jpg", sent: 1, size: 10, failed: false, incoming: true });
await browser.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...stop, button: "left", clickCount: 1 });
check("cancelar vale aunque la foto termine antes de soltar el botón, y una sola vez", JSON.stringify(await requests("cancel_file")) === '[{"t":"cancel_file","transfer":1}]');
// En los dos sentidos a la vez, y solo hay sitio para uno.
await open("recibiendo");
const both = [];
for (const [sent, coming] of [[5, 40], [6, 50], [7, 60]]) {
  await tell({ t: "file", transfer: 2, id: "e", name: "a.mp4", sent, size: 10, failed: false, incoming: false });
  both.push(await shows("Recibiendo Vacaciones", "Cancelar") && await lacks("Enviando"));
  await tell({ t: "file", transfer: 1, id: "e", name: "Vacaciones en la playa.mp4", sent: coming * 1e6, size: 84e6, failed: false, incoming: true });
  both.push(await shows("Recibiendo Vacaciones", `${coming} MB de 84 MB`) && await lacks("Enviando"));
}
check("con dos en camino, el aviso no salta de uno a otro", !both.includes(false), both.join());
await click("Cancelar");
check("cancelar para el que se está leyendo, y se pasa al otro", JSON.stringify(await requests("cancel_file")) === '[{"t":"cancel_file","transfer":1}]' && await shows("Enviando a.mp4"));
await open("recibido");
check("al terminar dice dónde quedó", await shows("Vacaciones en la playa.mp4 ya está en Descargas", "En la carpeta Slipcast, 84 MB"));
await click("Entendido");
check("y se quita al leerlo", await lacks("ya está en Descargas"));
await open("recibido-fallido", { width: 440, height: 420 });
check("si no llegó, dice qué mirar, también en una ventana pequeña", await shows("No se pudo recibir", "que quede espacio en este PC", "Entendido")
  && await browser.evaluate("document.documentElement.scrollWidth <= innerWidth"));

// --- Los avisos del inicio: uno solo a la vez
const SLEEPY = { ...WAKE, sleep: { after_s: 900, modern: false, battery: false } };
const PHONE = { id: "e", name: "moto g60", online: true, phone: { screen_on: true, locked: false, can_control: true, can_capture: true, can_type: true, battery: 82, charging: false } };
const LIMITED = { ...PHONE, phone: { ...PHONE.phone, can_control: false } };
const update = (step, more) => ({ t: "update", step, version: "0.5.0", news: ["Conecta más rápido."], news_en: ["Connects faster."], checked_at_ms: Date.now(), problem: null, told: false, later: false, ...more });
const sending = (sent) => ({ t: "file", transfer: 1, id: "e", name: "a.mp4", sent, size: 10, failed: false, incoming: false });
await open("casa");
await tell(state({ no_picture: "no_encoder", wake: SLEEPY }, LIMITED), update("available"), { t: "pairing_ended", paired: "Tableta" }, sending(5));
const seen = [];
const look = async () => seen.push(await browser.evaluate(`[...document.querySelectorAll(".strip .title")].map((title) => title.innerText).join(" Y ")`));
await look();
await tell(sending(10));
await click("Entendido");
await look();
await click("Entendido");
await look();
await tell(state({ wake: SLEEPY }, LIMITED));
await look();
await tell(state({ wake: SLEEPY }, PHONE));
await look();
await click("Ahora no");
await look();
await click("Ahora no");
await look();
const EXPECTED = ["Enviando a.mp4", "Tableta ya está unido a este PC", "Slipcast no puede mostrar la pantalla de este PC en el celular",
  "Para manejar este celular desde el PC, abre Slipcast en él y entra en Ajustes > Permisos.", "Slipcast 0.5.0 está lista", "Este PC se duerme solo a los 15 minutos", ""];
check("en el inicio se ve un solo aviso, y al quitarlo sale el siguiente, en su orden", seen.join() === EXPECTED.join(), seen.join(" | "));
check("y lo que se contestó se pide una vez", JSON.stringify(await requests("update")) === '[{"t":"update","order":"later"}]'
  && await browser.evaluate(`asked.filter((r) => r.t === "set_settings").map(({ settings: s }) => [s.keep_available, s.sleep_told]).join(";")`) === "false,true");

await open("se-duerme");
await click("Mantenerlo disponible");
check("mantenerlo disponible enciende el ajuste, y no se vuelve a preguntar", (await requests("set_settings")).at(-1)?.settings.keep_available === true && await lacks("se duerme solo"));
await click("Ajustes");
await click("Encendido");
check("y en Ajustes se ve encendido", await browser.evaluate(`document.querySelector('[aria-label="Mantener este PC disponible"]').ariaChecked`) === "true");

await open("sin-imagen-pieza");
await click("Abrir Configuración");
check("si a Windows le falta una pieza, lleva a donde se agrega", await shows("Media Feature Pack") && (await requests("open_optional_features")).length === 1);
await open("sin-imagen");
check("si no tiene arreglo, no se ofrece ninguno", await shows("Sí puedes ver y manejar el celular desde aquí.") && await lacks("Abrir Configuración"));

await open("version-lista");
await click("Actualizar");
check("actualizar empieza a descargar, y se ve cuánto falta", await shows("Descargando Slipcast 0.5.0", "0 de 23 MB") && await browser.evaluate(`!!document.querySelector(".strip progress")`));
await click("Cancelar");
check("y se puede dejar", await shows("Slipcast 0.5.0 está lista"));
/** Como quien pulsa dos veces: el segundo clic cae donde estaba el botón. */
const twice = async (label) => {
  const at = await browser.evaluate(`(() => { const r = [...document.querySelectorAll("button")].find((b) => b.innerText.trim() === ${JSON.stringify(label)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  for (const clickCount of [1, 2]) {
    for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...at, button: "left", clickCount });
    await sleep(80);
  }
  await sleep(300);
};
await open("ajustes-version-lista");
await twice("Actualizar");
check("pulsar dos veces no la cancela", await shows("Descargando Slipcast 0.5.0", "Cancelar") && (await requests("update")).map((r) => r.order).join() === "install");
await open("version-instalando");
await tell({ t: "snapshot", service: "connecting", state: null });
check("mientras se instala, que el servicio no conteste es lo esperado", await shows("Instalando Slipcast 0.5.0", "Slipcast se cerrará un momento y volverá solo."));
await open("version-que-fallo");
await click("Entendido");
check("cómo acabó se cuenta una vez", await lacks("no funcionó en este PC") && (await requests("update")).at(-1)?.order === "told");

await open("sin-servicio");
check("sin servicio solo se habla de eso", !(await browser.evaluate(`!!document.querySelector(".strip")`)));
await click("Guardar informe");
check("y se puede guardar el informe para contarlo", (await requests("save_report")).length === 1 && await shows("Guardado"));
await tell({ t: "report_saved", ok: false });
check("si no se pudo, dice qué hacer", await shows("No se pudo guardar. Elige otra carpeta."));

/** Con el teclado, Esc deja la pregunta o lo que se estaba escribiendo: sigue en la misma pantalla y en el botón de donde salió. */
for (const [which, button, title] of [["ajustes", "Renombrar", "Dispositivos"], ["ajustes", "Olvidar", "Dispositivos"], ["ajustes-conexion", "Cambiar", "Conexión"], ["encendido", "Reiniciar y abrir el BIOS", "Encendido"]]) {
  await open(which);
  await click(button);
  const asked = await focused();
  await key("Escape", 27);
  check(`Esc deja «${button}» sin salir de «${title}»`, asked !== button && await browser.evaluate(`document.querySelector("h1").innerText`) === title && await focused() === button, await focused());
}
await open("ajustes-conexion");
await click("Cambiar");
await click("Guardar");
check("y al guardar, el foco vuelve también a su botón", await focused() === "Cambiar");
await open("ajustes");
await click("Renombrar");
check("al renombrar ya se puede escribir", await browser.evaluate("document.activeElement.tagName") === "INPUT");
await browser.evaluate("document.activeElement.select()");
await type("Mi celular ñandú");
await key("Enter", 13);
await click("Guardar").catch(() => {});
check("renombrar cambia el nombre", await shows("Mi celular ñandú"));
await click("Olvidar");
check("olvidar pide confirmación", await shows("¿Olvidar Mi celular ñandú?", "Conservar"));
await click("Olvidar", 0, 600);
check("y entonces lo quita", await lacks("Mi celular ñandú"));
await click("Este PC");
const toggle = "document.querySelector('[role=switch][aria-label=\"Bloquear Windows al terminar\"]').ariaChecked";
const before = await browser.evaluate(toggle);
await click("Bloquear Windows al terminar");
check("un interruptor cambia", before === "false" && await browser.evaluate(toggle) === "true");
check("las notificaciones del celular vienen permitidas, y dice que se encienden en él", await browser.evaluate(`document.querySelector('[aria-label="Mostrar las notificaciones del celular"]').ariaChecked`) === "true"
  && await shows("Se encienden en el celular: Ajustes, Desde el PC. Con este PC bloqueado no se ven."));
await click("Mostrar las notificaciones del celular");
check("y se pueden apagar aquí", (await requests("set_settings")).at(-1).settings.phone_alerts === false);
await click("60");
check("la fluidez cambia", await browser.evaluate("document.querySelector('.fichas [aria-pressed=true]').innerText") === "60");
/** Si la ficha de arcilla quedó justo debajo de lo elegido. */
const under = (piece, chosen) => browser.evaluate(`(() => { const [a, b] = [${JSON.stringify(piece)}, ${JSON.stringify(chosen)}].map((s) => document.querySelector(s).getBoundingClientRect());
  return ["x", "y", "width", "height"].every((side) => Math.abs(a[side] - b[side]) < 1); })()`);
check("y la ficha se desliza hasta ella", await under(".fichas > .arcilla", ".fichas [aria-pressed=true]"));
check("la losa de las secciones, también", await under("nav .arcilla", "nav [aria-current=page]"));
await click("Conexión");
await tell(state({ settings: { ...SETTINGS, cloud: "own", cloud_url: "https://el-mio.ejemplo.workers.dev" } }, PHONE));
await click("Cambiar");
check("el punto de encuentro que hay no se enseña nunca", await browser.evaluate(`document.activeElement.value === "" && !document.body.innerHTML.includes("el-mio")`));
for (const [what, bad] of [["sin https", "http://sin-cifrar.ejemplo"], ["con algo detrás del servidor", "https://otro.ejemplo.dev/algo"]]) {
  await type(bad);
  await sleep(200);
  check(`una dirección ${what} no se puede guardar`, await browser.evaluate("[...document.querySelectorAll('button')].find((b) => b.innerText === 'Guardar').disabled"));
  await browser.evaluate("document.activeElement.select()");
}
await type("https://otro.ejemplo.dev");
await click("Guardar");
const cloud = async () => { const { cloud, cloud_url } = (await requests("set_settings")).at(-1).settings; return `${cloud} ${cloud_url}`; };
check("con otra, se usa esa", await cloud() === "own https://otro.ejemplo.dev");
await click("Cambiar");
await click("Guardar");
check("y dejándolo vacío, el de Slipcast", await cloud() === "slipcast null");
await open("ajustes-conexion-compartida");
check("lo que no se puede arreglar no se pinta como un fallo", await shows("No tienes que hacer nada") && await browser.evaluate(`document.querySelectorAll(".mark.failed").length`) === 1);
await open("encendido");
check("el encendido se explica en una frase y tres pasos", await shows("Windows deja encender este PC por la red", "se abren antes que Windows. El tuyo es PRIME Z690-P", "ErP Ready", "F10") && await browser.evaluate("document.querySelectorAll('ol li').length") === 3);
check("y no pide que el PC se encienda solo al volver la luz", await shows("Deja apagada la opción de encenderse al volver la luz"));
check("si no se duerme solo, no hay nada que encender", await shows("Este PC no se duerme solo") && await browser.evaluate(`document.querySelector('[aria-label="Mantener este PC disponible"]').disabled`));
await click("Reiniciar y abrir el BIOS");
check("abrir el BIOS se pregunta, con el foco en no hacerlo", await shows("¿Reiniciar este PC ahora?") && await browser.evaluate("document.activeElement.innerText") === "Ahora no");
await click("Reiniciar");
check("y usa la cuenta atrás de siempre", await shows("y abrirá el BIOS", "No reiniciar") && await lacks("uno de tus dispositivos"));
await click("No reiniciar");
for (const [board, steps, own] of [["msi", 4, "Resume By"], ["gigabyte", 3, "Platform Power"], ["asrock", 3, "PCIE Devices Power On"], ["hp", 3, "S5 Maximum Power Savings"], ["lenovo", 3, "Automatic Power On"]]) {
  await open(`encendido-${board}`);
  check(`los pasos del BIOS son los de ${board}`, await shows(own) && await lacks("APM Configuration") && await browser.evaluate("document.querySelectorAll('ol li').length") === steps);
}
await open("encendido-quiza");
check("lo que Windows no sabe se dice, y se propone probarlo", await shows("Quizá este PC se pueda encender por la red", "pruébalo", "Reinicia el PC y pulsa Supr o F2 varias veces"));
await open("encendido-apagada");
check("la opción de la tarjeta se nombra como la enseña Windows", await shows("pon «Shutdown Wake-On-Lan» en «Enabled»"));

await open("ajustes-version");
check("dice qué versión hay y cuándo se comprobó", await shows("Slipcast 0.4.2", "Es la última que hay. Se comprobó hoy a la"));
await click("Buscar ahora");
check("al buscar otra, el botón espera", await shows("Buscando una versión nueva.") && await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => b.innerText === "Buscar ahora").disabled`));
await sleep(1200);
check("y cuenta lo que encontró", await shows("Es la última que hay"));
await click("Avisarme cuando haya una versión nueva");
check("se puede pedir que no avise", (await requests("set_settings")).at(-1).settings.notify_updates === false);
await open("ajustes-version-lista");
check("la que se dejó para después sigue ahí, con todo lo que trae", await shows("Slipcast 0.5.0 está lista", "Conecta más rápido fuera de casa.", "El sonido ya no se corta", "Ahora tienes la 0.4.2.") && await lacks("Ahora no"));
await tell(update("available", { news: ["Lo mismo.", "Lo mismo."] }));
check("un aviso que repite una frase no estropea la página", await browser.evaluate(`document.querySelectorAll("main ul li").length`) === 2 && await shows("Lo mismo."));

await open("diagnostico");
check("el diagnóstico se lee, y el informe explica qué lleva", await shows("Puede mostrar su pantalla", "nadie lo recibe si no lo envías tú"));
await click("Probar el video");
check("la prueba de video dice que está en marcha, y no se puede pedir dos veces", await shows("Probando. Tarda menos de un minuto.") && await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => b.innerText === "Probar el video").disabled`));
await sleep(3000);
check("y cuándo termina", await shows("Prueba terminada. El resultado está en esta lista."));
await click("Licencias");
await click("Guardar informe");
check("se ven las licencias y se guarda el informe", (await requests("open_licenses")).length === 1 && await shows("Guardado"));
await sleep(3000);
check("el botón vuelve a ser el de siempre", await shows("Guardar informe"));
await tell({ t: "snapshot", service: "missing", state: null });
check("sin servicio no se queda esperando la lista", await shows("Slipcast no está respondiendo en este PC.") && await lacks("Puede mostrar su pantalla"));
await tell(having(PHONE));
check("y cuando vuelve, la pide otra vez", await shows("Puede mostrar su pantalla"));

// --- Todo se lee y se alcanza, por grande que sea la letra
/** Lo que se sale a lo ancho, lo que se corta y lo que no aparece ni desplazando. */
const beyond = () => browser.evaluate(`(() => { const main = document.querySelector("main"), box = main.getBoundingClientRect(), foot = document.querySelector("footer")?.getBoundingClientRect(), wrong = [];
  if (document.scrollingElement.scrollHeight > innerHeight || document.scrollingElement.scrollWidth > innerWidth || (foot && foot.bottom > innerHeight + 1)) wrong.push("la ventana");
  if (main.scrollWidth > main.clientWidth + 1) wrong.push("lo ancho");
  const all = [...main.querySelectorAll("h1, p, li, dt, dd, button, progress")].filter((e) => !e.closest(".oculto") && e.offsetWidth > 1);
  for (const e of all) { const r = e.getBoundingClientRect(); if (r.right > box.right + 1 || r.left < box.left - 1 || e.scrollWidth > e.clientWidth + 1) wrong.push(e.innerText || e.tagName); }
  for (const part of [main, document.querySelector("nav")].filter(Boolean)) { part.scrollTop = 1e6; const last = [...part.querySelectorAll("p, li, dd, button")].filter((e) => !e.closest(".oculto") && e.offsetWidth > 1).at(-1).getBoundingClientRect();
    if (last.bottom > (part === main && foot ? foot.top : innerHeight) + 1) wrong.push("el final de " + part.tagName); part.scrollTop = 0; }
  return wrong; })()`);
const NEW_STATES = ["sin-dispositivos", "sin-servicio", "sin-permiso", "sin-imagen", "sin-imagen-pieza", "version-lista", "version-descargando", "version-esperando", "version-puesta-y-falta",
  "version-sin-espacio", "se-duerme", "ajustes", "ajustes-pc", "ajustes-conexion-compartida", "encendido-quiza", "encendido-oculta", "encendido-hp", "ajustes-version-lista",
  "ajustes-version-descargando", "ajustes-version-solo-en-casa", "diagnostico"];
const SIZES = [[880, 580, "en la ventana de siempre"], ...TIGHT, [587, 387, "con la letra al 150 %"], [480, 347, "con la letra al 150 % en la más pequeña"]];
/** Lo que sigue mal cuando ya está todo en su sitio: al cambiar de tamaño, y más con el equipo ocupado, tarda unos cuadros. */
const settled = async () => { for (let i = 0; ; i++) { const wrong = await beyond(); if (!wrong.length || i === 20) return wrong; await sleep(50); } };
/** Y los que salen al pulsar un botón. */
const NEW_FORMS = [["ajustes-conexion", { es: "Cambiar", en: "Change" }], ["encendido", { es: "Reiniciar y abrir el BIOS", en: "Restart and open the BIOS" }],
  ["ajustes", { es: "Renombrar", en: "Rename" }], ["ajustes", { es: "Olvidar", en: "Forget" }]];
for (const [language, how] of LANGUAGES) {
  spoken = language;
  const missing = SIZES.map(() => []);
  for (const [which, button] of [...NEW_STATES.map((which) => [which]), ...NEW_FORMS]) {
    await open(which, { still: true });
    if (button) await click(button[language]);
    for (const [i, [width, height]] of SIZES.entries()) {
      await browser.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
      await sleep(60);
      missing[i].push(...(await settled()).map((what) => `${which}: ${what}`));
    }
  }
  SIZES.forEach(([, , name], i) => check(`las ${NEW_STATES.length + NEW_FORMS.length} pantallas nuevas caben ${name}${how}`, missing[i].length === 0, missing[i].slice(0, 8).join(" | ")));
}
spoken = "es";
/** Los botones que se salen, o a los que se les parte el texto en varias líneas. */
const broken = () => browser.evaluate(`[...document.querySelectorAll("main button, footer button")].filter((e) => { const text = document.createRange(); text.selectNodeContents(e.lastChild);
  return new Set([...text.getClientRects()].map((line) => line.top)).size > 1 || e.getBoundingClientRect().right > innerWidth; }).map((e) => e.innerText)`);
/** Un nombre de archivo no tiene por qué llevar espacios donde partirse. */
const overflowing = [];
for (const [width, height, name] of SIZES) {
  await open("casa", { width, height, still: true });
  await tell({ ...sending(5), name: "Screenshot_2026-12-24-16-05-33-123_com.android.chrome_captura_completa.jpg" });
  overflowing.push(...(await settled()).map((what) => `${name}: ${what}`));
}
check("un archivo de nombre larguísimo no se sale de su aviso", overflowing.length === 0, overflowing.join(" | "));
const NAMES = ["Samsung Galaxy S24 Ultra de María Fernan", "Tableta de la sala de Luis Alberto Pérez", "El celular viejo que se quedó en la casa"];
for (const [width, height, name] of SIZES) {
  await open("casa", { width, height, still: true });
  await tell(state({}, ...NAMES.map((name, i) => ({ ...PHONE, id: `${i}`, name, viewing_pc: !i, path: i ? null : "local" }))));
  const wrong = await broken();
  check(`y tres nombres largos no descolocan nada ${name}`, wrong.length === 0, wrong.join(" | "));
}

await open("ajustes");
check("un ayudante dice para qué sirve", await shows("Enciende este PC cuando estás fuera de casa"));
await click("Olvidar", 1);
check("y qué se pierde al olvidarlo", await shows("¿Olvidar Celular viejo?", "Ya no podrá encender este PC"));
await open("encendido-incompleto");
check("si a Windows le falta algo, dice qué hacer", await shows("todavía no se puede encender", "Administrador de dispositivos", "inicio rápido"));
check("y si el equipo no admite abrir el BIOS, no lo ofrece", await lacks("Reiniciar y abrir") && await shows("Reinicia el PC y pulsa Supr varias veces"));

await open("energia");
check("la cuenta atrás ocupa la ventana", await shows("Este PC se apagará en", "No apagar"));
check("y el botón de cancelar ya tiene el foco", await browser.evaluate("document.activeElement.innerText") === "No apagar");
await click("No apagar");
check("cancelarla vuelve al inicio", await shows("moto g60", "Ver celular"));
await open("energia");
await key("Escape", 27);
check("con Esc también se cancela", await shows("moto g60", "Ver celular") && (await requests("cancel_power")).length === 1);

// --- En inglés
/** Palabras que en una frase en inglés no salen, y lo que solo se escribe en español. */
const ONLY_SPANISH = /[áéíóúñ¿¡«»]|\b(el|la|los|las|lo|de|que|para|por|con|sin|en|un|una|se|su|tu|este|esta|ya|hay|más|celular|equipo|dispositivo|ajustes|volver)\b/i;
/** Lo que se lee y lo que oye quien usa un lector de pantalla. */
const everything = () => browser.evaluate(`[document.body.innerText, ...[...document.querySelectorAll("*")].flatMap((e) =>
  ["title", "aria-label", "aria-description", "placeholder", "alt"].map((name) => e.getAttribute(name) ?? ""))].join("\\n")`);
/** Las líneas que se quedaron en español. El nombre del idioma va siempre en el suyo. */
const foreign = async () => (await everything()).split("\n").filter((line) => line !== "Español" && ONLY_SPANISH.test(line));
spoken = "en";
await open("casa");
const STATES = await browser.evaluate("states");
const left = [];
for (const state of STATES) {
  await open(state, { still: true });
  // La pantalla de unir no tiene márgenes propios: se mide como arriba.
  const wrong = state.startsWith("unir") ? await cut(true) : await settled();
  left.push(...(await foreign()).map((line) => `${state}: ${line}`), ...wrong.map((what) => `${state}: no cabe ${what}`));
  const buttons = await broken();
  if (buttons.length) left.push(`${state}: se parte ${buttons}`);
}
check(`en inglés, en los ${STATES.length} estados no queda nada en español, y todo cabe`, STATES.length > 80 && left.length === 0, left.slice(0, 12).join(" | "));
await open("version-lista");
check("lo que trae la versión nueva se cuenta en inglés", await shows("Slipcast 0.5.0 is ready", "Connects faster away from home."));
await tell(update("available", { news: ["Conecta más rápido."], news_en: [] }));
check("y si solo vino en español, no se mezcla", await shows("Slipcast 0.5.0 is ready", "It takes a few seconds") && (await foreign()).length === 0);
await open("ajustes-pc");
check("«Automático» es el de Windows", await browser.evaluate(`document.querySelector(".languages [aria-pressed=true]").innerText`) === "Automatic");
await click("Español");
check("y se puede elegir otro", await shows("Permitir que manejen este PC", "Automático"));

spoken = "es";
await open("diagnostico");
check("el diagnóstico llega en el idioma de la ventana", await shows("Puede mostrar su pantalla"));
await click("Este PC");
const inSpanish = await everything();
await click("English");
check("al elegir otro idioma cambia todo en el acto, y el foco no se mueve", (await foreign()).length === 0 && await focused() === "English" && await browser.evaluate("document.documentElement.lang") === "en",
  (await foreign()).join(" | "));
check("la losa va con lo elegido", await under(".languages > .arcilla", ".languages [aria-pressed=true]"));
const remains = [];
for (const section of ["Devices", "Connection", "Power", "Version", "Diagnostics"]) {
  await click(section);
  remains.push(...(await foreign()).map((line) => `${section}: ${line}`));
}
check("y las demás secciones, y lo que cuenta el servicio", remains.length === 0 && await shows("Can show its screen"), remains.join(" | "));
await click("Back");
check("y el inicio", (await foreign()).length === 0 && await shows("View phone", "This PC: available at home and away"));
await click("Settings");
await click("This PC");
await click("Español");
check("de vuelta al español, está como estaba", await everything() === inSpanish);
check("cada cambio se pide una vez", JSON.stringify((await requests("set_language")).map((r) => r.language)) === '["en","es"]');

// --- El instalador: su ventana mide siempre lo mismo, y con la letra grande cabe la mitad
const [, all] = /`([^`]+)`/.exec(readFileSync(new URL("../instalador/ui/demo.html", import.meta.url), "utf8"));
const openInstaller = (state, language, how) => browser.open(`http://127.0.0.1:${PORT}/instalador/index.html?estado=${state}&idioma=${language}`, { width: 440, height: 560, still: true, ...how });
/** Todo lo que dice, también a un lector de pantalla: lo que se ve, una cosa por elemento, y los nombres. */
const everyText = () => browser.evaluate(`[...document.querySelectorAll("body *")].filter((e) => e.checkVisibility()).flatMap((e) => [e.ariaLabel, e.title, e.alt,
  ...[...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data)]).map((text) => (text ?? "").trim()).filter(Boolean)`);
/** Letras que el inglés no tiene, y palabras que solo son del español. */
const SPANISH = /[áéíóúñ¿¡«»]|\b(?:el|la|los|las|de|en|que|para|con|tu|tus|este|esta|su|y|se|por|celular|dispositivos|instalar|cerrar)\b/i;
const mixed = [];
for (const state of all.split(/\s+/)) {
  await openInstaller(state, "es");
  const spanish = await everyText();
  await openInstaller(state, "en");
  const english = await everyText();
  mixed.push(...english.filter((text) => SPANISH.test(text)).map((text) => `${state}: ${text}`));
  // Una frase igual en los dos es que está sin traducir. Lo que solo lleva cifras es igual en todas partes.
  mixed.push(...english.filter((text) => /[a-z]{3}/i.test(text) && spanish.includes(text)).map((text) => `${state}, sin traducir: ${text}`));
  if (english.length !== spanish.length) mixed.push(`${state}: dice ${spanish.length} cosas en español y ${english.length} en inglés`);
  if (await browser.evaluate("document.documentElement.lang") !== "en") mixed.push(`${state}: la página no dice que está en inglés`);
}
check("el instalador habla un solo idioma, el que se le dice", mixed.length === 0, mixed.join(" | "));
for (const [width, height, name] of [[440, 560, "con la letra normal"], [293, 373, "con la letra al 150 %"], [220, 280, "con la letra al 200 %"]]) {
  const wrong = [];
  for (const [state, language] of all.split(/\s+/).flatMap((state) => [[state, "es"], [state, "en"]])) {
    await openInstaller(state, language, { width, height });
    wrong.push(...(await browser.evaluate(`(() => { const page = document.scrollingElement, wrong = [], inside = document.createRange();
      if (page.scrollWidth > innerWidth) wrong.push("a lo ancho");
      if (innerWidth === 440 && page.scrollHeight > innerHeight) wrong.push("a lo alto");
      inside.selectNodeContents(document.querySelector("h1")); if (innerWidth === 440 && new Set([...inside.getClientRects()].map((line) => line.top)).size > 1) wrong.push("el título, en dos renglones");
      const shown = [...document.querySelectorAll("button, .avance")].filter((e) => !e.hidden && e.offsetWidth);
      for (const e of shown) { const r = e.getBoundingClientRect(); inside.selectNodeContents(e); const text = inside.getBoundingClientRect(); if (r.right > innerWidth || text.top < r.top - 1 || text.bottom > r.bottom + 1) wrong.push(e.innerText); }
      page.scrollTop = 1e6; if (shown.at(-1)?.getBoundingClientRect().bottom > innerHeight) wrong.push("no se llega al final");
      return wrong; })()`)).map((what) => `${state}, ${language}: ${what}`));
  }
  check(`en el instalador se lee y se alcanza todo ${name}`, wrong.length === 0, wrong.join(" | "));
}

// --- Ir y venir no cuesta memoria
await open("ajustes");
for (let i = 0; i < 4; i++) {
  await click("Volver", 0, 150);
  // Con el equipo ocupado tardan más, y si la vista se va antes de que lleguen no hay nada que guardar.
  for (let j = 0; j < 60 && !(await browser.evaluate("[...document.images].every((image) => image.complete)")); j++) await sleep(50);
  await browser.send("HeapProfiler.collectGarbage");
  await click("Ajustes", 0, 150);
  // La primera vuelta es la que las trae.
  if (!i) asked.length = 0;
}
check("al volver a una vista no se cargan otra vez sus imágenes", asked.length === 0, asked.join(" "));

// --- Lo que gasta quieta
/** Cuántas veces se dibuja en ese rato, y si queda algo animándose. */
const draws = (ms) => browser.evaluate(`new Promise((done) => { const real = requestAnimationFrame; let count = 0;
  window.requestAnimationFrame = (run) => real((now) => { count++; run(now); });
  setTimeout(() => { window.requestAnimationFrame = real; done([count, document.getAnimations().filter((a) => a.playState === "running").length]); }, ${ms}); })`);
for (const state of ["casa", "unir", "unir-numero", "unir-aceptar", "cable"]) {
  await open(state);
  await sleep(6000);
  const [count, moving] = await draws(1500);
  check(`sin el foco, «${state}» no dibuja nada`, count === 0 && moving === 0, `${count} dibujos, ${moving} animaciones`);
}
await browser.send("Emulation.setFocusEmulationEnabled", { enabled: true });
await open("casa");
await sleep(6000);
const [blinks] = await draws(5000);
check("con el foco y en reposo solo parpadea", blinks > 0 && blinks < 60, `${blinks} dibujos en 5 s`);

check("la página no tuvo errores ni la CSP bloqueó nada", browser.problems.length === 0, browser.problems.join(" | "));
await browser.close();
pages.close();
finish();
