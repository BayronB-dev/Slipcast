// Demostración en el navegador, sin instalar nada.
//   index.html?estado=instalar    y el recorrido entero al pulsar el botón
//   index.html?estado=desinstalar-hecho&queda=resto|datos
//   demo.html                     todos los estados a la vez
// Con &idioma=en, o ?idioma=en en demo.html, en inglés.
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
  resto: say("Windows borrará el último archivo cuando reinicies el PC.", "Windows will delete the last file when you restart the PC."),
  datos: say("Otro programa está usando C:\\ProgramData\\Slipcast. Ciérralo y borra esa carpeta.", "Another program is using C:\\ProgramData\\Slipcast. Close it and delete that folder."),
};
const STEPS = [
  [say("Copiando archivos", "Copying files"), 55], [say("Cerrando Slipcast", "Closing Slipcast"), 60],
  [say("Poniendo la versión nueva", "Putting the new version in place"), 64],
  [say("Preparando Windows", "Getting Windows ready"), 78], [say("Poniendo Slipcast en marcha", "Starting Slipcast"), 99],
];
const FAILURE = {
  kind: "failed",
  text: say("El servicio de Slipcast no arrancó.", "The Slipcast service didn't start."),
  detail: say("se detuvo al arrancar, código 1067", "it stopped while starting, code 1067"),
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
  open: () => alert(say("Aquí se abre Slipcast", "This is where Slipcast opens")),
  close: () => alert(say("Aquí se cierra el instalador", "This is where the installer closes")),
};
start = START[name];
if (query.has("conservar")) keep.click();
show("inicio", VIEWS[start.action](start));
if (moment) work(start.action);
