// Prueba la página de descarga (cloud/descargas/pagina) como la verá un celular o un PC: con sus archivos y su CSP, en
// los dos idiomas, con JavaScript y sin él. No hay que compilar nada.
//   node herramientas/probar-pagina.mjs [carpeta]     con una carpeta, deja en ella las capturas
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { extname } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { launch } from "./navegador.mjs";
import { checklist } from "./paginas.mjs";

const { check, finish } = checklist();
const root = new URL("../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root));

/** De dónde sale cada archivo: lo mismo que junta `pone_pagina` en scripts/publicar.sh. */
const [, recipe] = /pone_pagina\(\)[^\n]*\n([\s\S]*?)\n\}/.exec(read("scripts/publicar.sh").toString());
const shared = Object.fromEntries([...recipe.matchAll(/cp (\S+) "\$1\/(\S+)"/g)].map(([, from, to]) => [to, from]));
const [, csp] = /Content-Security-Policy: (.+)/.exec(read("cloud/descargas/_headers").toString());
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".webp": "image/webp", ".png": "image/png" };
const server = createServer((request, response) => {
  const name = new URL(request.url, "http://x").pathname.slice(1) || "index.html";
  if (name === "favicon.ico") return void response.writeHead(204).end();
  try {
    const body = read(shared[name] ?? `cloud/descargas/pagina/${name}`);
    response.writeHead(200, { "content-type": types[extname(name)] ?? "application/octet-stream", "content-security-policy": csp }).end(body);
  } catch {
    response.writeHead(404).end();
  }
}).listen(0, "127.0.0.1");
await new Promise((resolve) => server.once("listening", resolve));
const base = `http://127.0.0.1:${server.address().port}/`;

const AGENTS = {
  android: "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36",
  iphone: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
  pc: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
};
const browser = await launch();
/** `languages`: los que tiene puestos el navegador, del que más usa la persona al que menos. */
const open = async (device, languages, { hash = "", scripts = true, width = 360, height = 640, ...how } = {}) => {
  await browser.send("Emulation.setUserAgentOverride", { userAgent: AGENTS[device], acceptLanguage: languages });
  await browser.send("Emulation.setScriptExecutionDisabled", { value: !scripts });
  // Si solo cambia lo que va detrás de «#», el navegador no la vuelve a cargar.
  await browser.send("Page.navigate", { url: "about:blank" });
  await browser.open(base + hash, { width, height, ...how });
  await browser.evaluate("document.fonts.ready.then(() => 0)");
};
const VISIBLE = `[...document.querySelectorAll("body *")].filter((e) => e.checkVisibility())`;
/** Lo que se lee: cada elemento con texto propio, y el idioma en que dice que está. */
const texts = () => browser.evaluate(`${VISIBLE}.filter((e) => !e.closest("nav")).flatMap((e) => [...e.childNodes].filter((n) => n.nodeType === 3 && n.data.trim())
  .map((n) => ({ text: n.data.trim(), lang: e.closest("[lang]").lang })))`);
const seen = () => browser.evaluate(`({ lang: document.documentElement.lang, title: document.title, h1: ${VISIBLE}.filter((e) => e.matches("h1")).map((e) => e.innerText).join(" + "),
  link: ${VISIBLE}.filter((e) => e.matches("nav a")).map((e) => e.innerText).join(" + "), hash: location.hash })`);
/** Pulsa de verdad, con el ratón: sin JavaScript también tiene que valer. */
const click = async (selector) => {
  const box = await browser.evaluate(`(() => { const r = ${VISIBLE}.find((e) => e.matches(${JSON.stringify(selector)})).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  for (const type of ["mousePressed", "mouseReleased"]) await browser.send("Input.dispatchMouseEvent", { type, ...box, button: "left", clickCount: 1 });
  await sleep(200);
};

const HEADINGS = {
  android: ["Instala Slipcast en este celular", "Install Slipcast on this phone"],
  iphone: ["Slipcast no está para iPhone", "Slipcast isn't available for iPhone"],
  pc: ["Slipcast para tu PC", "Slipcast for your PC"],
};
/** Letras que el inglés no tiene, y palabras que solo son del español. */
const SPANISH = /[áéíóúñ¿¡«»]|\b(?:el|la|los|las|de|en|que|para|con|tu|tus|este|esta|su|y|se|por|celular|equipo|pantalla)\b/i;

// --- Cada uno ve lo suyo, en su idioma
for (const [device, [spanish, english]] of Object.entries(HEADINGS)) {
  await open(device, "es-CO,es,en");
  const es = await seen(), inSpanish = await texts();
  check(`${device}: con el español primero, en español`, es.h1 === spanish && es.lang === "es" && es.title === "Descargar Slipcast" && es.link === "English", JSON.stringify(es));
  await open(device, "en-US,en,es");
  const en = await seen(), inEnglish = await texts();
  check(`${device}: con el inglés primero, en inglés`, en.h1 === english && en.lang === "en" && en.title === "Download Slipcast" && en.link === "Español", JSON.stringify(en));
  const mixed = inEnglish.filter(({ text, lang }) => lang !== "en" || SPANISH.test(text) || inSpanish.some((other) => other.text === text && /[a-z]{3}/i.test(text)));
  check(`${device}: nada se queda sin traducir`, mixed.length === 0 && inSpanish.length === inEnglish.length && inSpanish.every(({ lang }) => lang === "es"), mixed.map(({ text }) => text).join(" | ") || `${inSpanish.length} y ${inEnglish.length}`);
}
for (const [languages, heading] of [["fr-FR,fr", 1], ["ca,es,en", 0], ["pt-BR,pt,en,es", 1], ["et", 1], ["es-419", 0]]) {
  await open("android", languages);
  const { h1 } = await seen();
  check(`con «${languages}» se lee en ${["español", "inglés"][heading]}`, h1 === HEADINGS.android[heading], h1);
}

// --- Los dos idiomas dicen lo mismo
const parts = await browser.evaluate(`[...document.querySelectorAll("section.es")].map((es) => { const kind = es.classList[0], en = document.querySelector("section.en." + kind);
  const shape = (e) => [...e.querySelectorAll("*")].map((child) => child.tagName + (child.className ? "." + child.className : "") + (child.href ?? "")).join(" ");
  const quoted = (e, marks) => [...e.innerHTML.matchAll(marks)].map(([, text]) => text);
  return { kind, same: shape(es) === shape(en), es: quoted(es, /«([^»]+)»/g), en: quoted(en, /“([^”]+)”/g) }; })`);
/** Los botones y ajustes que nombra la página. Los de Slipcast tienen que ser los que la persona va a encontrar. */
const NAMES = { "Unir con": "Pair with", "Escanear el código": "Scan the code", "Unir otro PC": "Pair another PC", "Preparar por cable": "Set up with a cable",
  "Aplicaciones instaladas": "Installed apps", "descargadas": "Downloaded apps", "Permitir configuración restringida": "Allow restricted settings", "Bloqueador automático": "Auto Blocker" };
for (const { kind, same, es, en } of parts) {
  check(`${kind}: los mismos párrafos, pasos y enlaces en los dos`, same);
  check(`${kind}: y los botones se llaman igual que en Slipcast`, es.map((name) => NAMES[name]).join() === en.join(), `${es} / ${en}`);
}

// --- El idioma se puede cambiar, y sin JavaScript también
await open("android", "es");
await click("nav a");
const changed = await seen();
check("el enlace de arriba pasa al inglés sin recargar ni tocar la dirección", changed.h1 === HEADINGS.android[1] && changed.lang === "en" && changed.hash === "", JSON.stringify(changed));
check("y el foco queda en el que vuelve", await browser.evaluate("document.activeElement.innerText") === "Español");
await click("nav a");
check("que devuelve al español", (await seen()).h1 === HEADINGS.android[0]);
// La dirección sigue pidiendo el inglés: manda lo que se pulsó después.
await open("android", "es", { hash: "#en" });
check("un enlace directo al inglés abre en inglés", (await seen()).h1 === HEADINGS.android[1]);
await click("nav a");
const back = await seen();
check("y desde él también se pasa al español", back.h1 === HEADINGS.android[0] && back.lang === "es" && back.link === "English", JSON.stringify(back));
await click("nav a");
check("y se vuelve", (await seen()).h1 === HEADINGS.android[1]);
await open("pc", "en", { scripts: false });
const plain = await seen();
check("sin JavaScript se ve lo de Android, entero y en un solo idioma", plain.h1 === HEADINGS.android[0] && plain.link === "English", JSON.stringify(plain));
await click("nav a");
const plainEnglish = await seen();
check("y el enlace lleva al inglés", plainEnglish.h1 === HEADINGS.android[1] && plainEnglish.link === "Español", JSON.stringify(plainEnglish));
await click("nav a");
check("y vuelve", (await seen()).h1 === HEADINGS.android[0]);
await open("android", "en", { hash: "#SLIPCAST1:ABC" });
check("el código para unirse no se queda en la dirección, tampoco en inglés", (await seen()).hash === "" && (await seen()).h1 === HEADINGS.android[1]);

// --- No se ve primero en un idioma y luego en otro
const page = read("cloud/descargas/pagina/index.html").toString();
check("el idioma se elige antes de dibujar nada", /<script src="equipo\.js"><\/script>\s*<\/head>/.test(page));

// --- Todo cabe
const SIZES = [[320, 533, "en un celular mínimo"], [360, 640, "en uno pequeño"], [412, 915, "en uno grande"], [180, 320, "con la letra al 200 %"], [640, 360, "tumbado"], [1280, 800, "en un PC"]];
for (const [width, height, name] of SIZES) {
  const wrong = [];
  for (const [device, language] of Object.keys(HEADINGS).flatMap((device) => [[device, "es"], [device, "en"]])) {
    await open(device, language, { width, height });
    wrong.push(...(await browser.evaluate(`(() => { const page = document.scrollingElement, wrong = [];
      if (page.scrollWidth > innerWidth) wrong.push("a lo ancho");
      const all = ${VISIBLE}.filter((e) => e.matches("h1, h2, p, li, a"));
      for (const e of all) { const r = e.getBoundingClientRect(); if (r.left < 0 || r.right > innerWidth + 1 || e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== "inline") wrong.push(e.innerText); }
      const link = all.find((e) => e.closest("nav")).getBoundingClientRect(), title = all.find((e) => e.matches("h1")).getBoundingClientRect(), button = all.find((e) => e.matches(".boton"));
      if (link.bottom > title.top && link.left < title.right && link.top < title.bottom && link.right > title.left) wrong.push("el idioma, encima del título");
      if (link.width < 40 || link.height < 36) wrong.push("el idioma, difícil de tocar");
      if (button && innerWidth >= 320 && button.getBoundingClientRect().bottom > innerHeight) wrong.push("el botón no se ve sin desplazarse");
      return wrong; })()`)).map((what) => `${device}, ${language}: ${what}`));
  }
  check(`se lee y se alcanza todo ${name}`, wrong.length === 0, wrong.join(" | "));
}

check("sin errores, y la CSP no bloquea nada", browser.problems.length === 0, browser.problems.join(" | "));

const [folder] = process.argv.slice(2);
if (folder) {
  mkdirSync(folder, { recursive: true });
  for (const [device, width, height] of [["android", 360, 640], ["iphone", 390, 844], ["pc", 1280, 800], ["android", 640, 360]]) {
    for (const [language, dark] of [["es", false], ["en", false], ["en", true]]) {
      await open(device, language, { width, height, dark, scale: 2 });
      // Entera, salvo tumbado: al hacerla más alta dejaría de estarlo.
      const { cssContentSize } = await browser.send("Page.getLayoutMetrics");
      if (width < height || width > 1000) await browser.send("Emulation.setDeviceMetricsOverride", { width, height: Math.ceil(cssContentSize.height), deviceScaleFactor: 2, mobile: false });
      await sleep(300);
      writeFileSync(`${folder}/${device}-${width}-${language}${dark ? "-oscuro" : ""}.png`, await browser.screenshot());
    }
  }
}
await browser.close();
server.close();
finish();
