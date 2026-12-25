// Demostración en el navegador, sin instalar nada.
//   index.html?estado=instalar    y el recorrido entero al pulsar el botón
//   index.html?estado=desinstalar-hecho&queda=resto|datos
//   demo.html                     todos los estados a la vez
"use strict";

const BASE = { version: "0.5.0", installed: null, size_mb: 54 };
const START = {
  instalar: { ...BASE, action: "install" },
  actualizar: { ...BASE, action: "update", installed: "0.4.0" },
  reparar: { ...BASE, action: "repair", installed: "0.5.0" },
  desinstalar: { ...BASE, action: "uninstall", installed: "0.5.0" },
  "mas-nueva": { ...BASE, action: "newer", installed: "0.6.0" },
  "no-esta": { ...BASE, action: "nothing", version: null },
};
/** Lo que cuenta quien quitó Slipcast desde dentro de su carpeta, o con otro programa usando los datos. */
const NOTES = {
  resto: "Windows borrará el último archivo cuando reinicies el PC.",
  datos: "Otro programa está usando C:\\ProgramData\\Slipcast. Ciérralo y borra esa carpeta.",
};
const STEPS = [
  ["Copiando archivos", 55], ["Cerrando Slipcast", 60], ["Poniendo la versión nueva", 64],
  ["Preparando Windows", 78], ["Poniendo Slipcast en marcha", 99],
];
const FAILURE = {
  kind: "failed",
  text: "El servicio de Slipcast no arrancó.",
  detail: "se detuvo al arrancar, código 1067",
  aftermath: "kept",
};

const query = new URLSearchParams(location.search);
// Un estado al que se llega trabajando se pide como acción-momento: instalar-60, actualizar-fallo.
const [, name, moment] = (query.get("estado") ?? "instalar").match(/^(.*?)(?:-(permiso|\d+|hecho|sin-permiso|fallo))?$/);
const done = { kind: "done", note: NOTES[query.get("queda")] ?? null };
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

backend = {
  async work(order, onProgress) {
    if (moment === "permiso") await new Promise(() => {});
    if (moment === "sin-permiso") return { kind: "refused" };
    if (moment === "fallo") return FAILURE;
    if (moment === "hecho") return done;
    const limit = Number(moment ?? 100);
    if (!moment) await pause(900);
    for (let percent = moment ? limit : 0; percent < 100; percent += 1) {
      onProgress({ text: STEPS.find(([, end]) => percent <= end)[0], percent });
      if (moment) await new Promise(() => {});
      await pause(percent < 55 ? 45 : 70);
    }
    return done;
  },
  open: () => alert("Aquí se abre Slipcast"),
  close: () => alert("Aquí se cierra el instalador"),
};
start = START[name];
if (query.has("conservar")) keep.click();
show("inicio", VIEWS[start.action](start));
if (moment) work(start.action);
