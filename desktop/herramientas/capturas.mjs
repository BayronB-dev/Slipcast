// Fotografía el modo de demostración para revisar el aspecto sin abrir ventanas.
//   node herramientas/capturas.mjs <carpeta> [estado...]      (con `npm run dev` en marcha)
// «estado:botón», después de pulsar el que dice eso.
// ESCALA=1.5 imita la de Windows. LETRA=2, la del texto al 200 %. IDIOMA=en, en inglés. MEDIA='{"forced-colors":"active"}', su alto contraste.
import { mkdirSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { launch } from "./navegador.mjs";

const [folder, ...only] = process.argv.slice(2);
if (!folder) throw new Error("falta la carpeta de destino");
const base = process.env.DEMO ?? "http://127.0.0.1:4174";
const [scale, letters, media] = [Number(process.env.ESCALA ?? 1), Number(process.env.LETRA ?? 1), JSON.parse(process.env.MEDIA ?? "{}")];
const states = only.length ? only : ["conectando", "sin-servicio", "sin-dispositivos", "sin-dispositivos-corriente", "casa", "fuera", "rele", "disponible", "en-uso", "viendo",
  "interrumpido", "sin-conexion", "celular-antiguo", "celular-antiguo-corriente", "pc-antiguo", "sin-permiso", "sin-imagen", "sin-imagen-pieza", "sin-imagen-averia",
  "version-lista", "version-descargando", "version-esperando", "version-esperando-a-nadie", "version-instalando", "version-puesta", "version-puesta-y-falta",
  "version-que-fallo", "version-danada", "version-sin-espacio", "version-sin-instalar", "version-sin-red", "se-duerme",
  "unir", "unir-enchufado", "unir-numero", "unir-numero-mal", "unir-aceptar", "unir-fallo", "unir-dos-a-la-vez", "unir-cerrado", "unir-otra-ventana", "unir-corriente", "unido", "cable", "cable-sin-celular", "cable-corriente", "cable-guia", "cable-bloqueado", "cable-negado", "cable-listo", "cable-pregunta", "cable-incompleto", "televisor", "televisor-fallo", "televisor-direccion", "televisor-listo",
  "televisor-incompleto", "archivo", "archivo-enviado", "archivo-fallido", "recibiendo", "recibido", "recibido-fallido",
  "error", "energia", "ajustes", "ajustes-pc", "ajustes-conexion", "ajustes-conexion:Cambiar", "ajustes-conexion-router-callado", "ajustes-conexion-compartida",
  "ajustes-conexion-otro-router", "encendido", "encendido-con-ayudante", "encendido-incompleto", "encendido-quiza", "encendido-apagada",
  "encendido-oculta", "encendido-portatil", "encendido-msi", "encendido-gigabyte", "encendido-asrock", "encendido-hp", "encendido-lenovo", "ajustes-version",
  "ajustes-version-sin-buscar", "ajustes-version-buscando", "ajustes-version-lista", "ajustes-version-descargando", "ajustes-version-solo-en-casa",
  "ajustes-version-sin-red", "ajustes-version-fecha", "ajustes-version-caducada", "diagnostico", "diagnostico:Probar el video", "diagnostico:Guardar informe",
  "visor", "visor-horizontal", "visor-llamando", "visor-interrumpido", "visor-sin-permiso", "visor-apagado", "visor-archivo", "visor-recibiendo", "visor-soltar",
  "visor:Sonido", "visor-horizontal:Sonido", "visor:Captura de pantalla", "visor-horizontal:Captura de pantalla",
  "visor-grabando", "visor-horizontal-grabando", "visor-grabando-cortado", "visor-grabando:Grabar video", "visor-sin-sonido", "visor-sonido-imposible",
  "visor-falta-permiso", "visor-detenido", "visor-fallido", "visor-sin-servicio", "visor-energia"];
const sizes = (state) =>
  state.startsWith("visor-horizontal") ? [[1010, 440]] : state.startsWith("visor") ? [[430, 840]] : [[880, 580], [720, 520]];

mkdirSync(folder, { recursive: true });
const browser = await launch();
for (const which of states) {
  const [state, button] = which.split(":");
  for (const [width, height] of sizes(state)) {
    for (const dark of [false, true]) {
      // WebView2 agranda la letra ampliando la página: caben menos cosas en el mismo sitio.
      const seen = { width: Math.round(width / letters), height: Math.round(height / letters), scale: scale * letters };
      await browser.open(`${base}/?estado=${state}&idioma=${process.env.IDIOMA ?? "es"}`, { ...seen, dark, media });
      // El visor codifica y decodifica de verdad su imagen de ejemplo, y la escena cuenta su historia.
      await sleep(button ? 1500 : 2400);
      if (button) {
        await browser.evaluate(`[...document.querySelectorAll("button")].find((b) => (b.ariaLabel || b.innerText.trim()) === ${JSON.stringify(button)}).click()`);
        await sleep(900);
      }
      // Con el equipo ocupado, la letra puede llegar después que todo lo demás.
      if (!(await browser.evaluate("document.fonts.ready.then(() => !!document.querySelector('main'))"))) throw new Error(`${base} no sirve la página`);
      const name = which.toLowerCase().replaceAll(/[: ]+/g, "-");
      const size = `${width}x${height}${letters === 1 ? "" : `-letra${letters * 100}`}`;
      writeFileSync(`${folder}/${name}-${size}-${dark ? "oscuro" : "claro"}.png`, await browser.screenshot());
      for (const problem of browser.problems.splice(0)) console.log(`${state}: ${problem}`);
    }
  }
}
await browser.close();
