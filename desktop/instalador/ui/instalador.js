// La ventana del instalador: qué dice en cada estado y qué hace su botón.
"use strict";

const $ = (selector) => document.querySelector(selector);
const scene = $(".escena");
const keep = $(".interruptor");

// Dentro de la app, Tauri. En un navegador, la demostración de demo.js.
let backend;

const FAILED = { install: "instalar", update: "actualizar", repair: "reparar", uninstall: "desinstalar" };
const AFTERMATH = {
  untouched: "No se cambió nada.",
  kept: "Slipcast sigue instalado y funcionando como antes.",
  damaged: "Quedó a medias. Al intentarlo de nuevo se arregla.",
};

/** Lo que Slipcast hará por su cuenta: su icono, lo principal y el resto de la frase. */
const CHANGES = [
  ["despertar", "Arranca con Windows", "y se queda junto al reloj."],
  ["permisos", "Tiene permiso para manejar todo el PC,", "también antes de iniciar sesión, y para pulsar Ctrl+Alt+Supr cuando se lo pidas."],
  ["internet", "Abre una entrada en Windows y en tu router,", "y usa un punto de encuentro en internet para que tus equipos se hallen fuera de casa."],
  ["reiniciar", "Una vez al día pregunta si hay una versión nueva", "y te avisa. No instala nada sin que lo pidas."],
];

/** Qué se ve en cada estado. `start` es lo que hay en este PC y lo que trae el instalador. */
const VIEWS = {
  install: ({ size_mb }) => ({
    face: "despierto",
    painted: 0,
    title: "Instala Slipcast en este PC",
    body: "Podrás verlo y manejarlo desde tu celular, y tu celular desde aquí.",
    changes: CHANGES,
    note: `Ocupa ${size_mb} MB. Se quita en Configuración, Aplicaciones.`,
    button: ["Instalar", () => work("install")],
  }),
  update: ({ installed, version }) => ({
    face: "despierto",
    title: "Actualiza Slipcast",
    body: installed === version
      ? `Este instalador trae cambios para la versión ${version}, que ya tienes.`
      : `Este PC tiene la versión ${installed} y pasará a la ${version}.`,
    note: "Tus dispositivos siguen unidos.",
    button: ["Actualizar", () => work("update")],
  }),
  repair: () => ({
    face: "preocupado",
    title: "A Slipcast le falta algo",
    body: "Está instalado, pero alguna de sus partes no está o no funciona.",
    note: "Repararlo no borra tus dispositivos.",
    button: ["Reparar", () => work("repair")],
  }),
  uninstall: () => ({
    face: "despierto",
    title: "Quitar Slipcast de este PC",
    body: "Tu celular dejará de verlo y de manejarlo.",
    keep: true,
    button: ["Desinstalar", () => work("uninstall")],
  }),
  newer: ({ installed, version }) => ({
    face: "despierto",
    title: "Ya tienes una más nueva",
    body: `Este PC tiene la versión ${installed} de Slipcast y este instalador trae la ${version}.`,
    button: ["Abrir Slipcast", () => backend.open()],
    second: ["Cerrar", () => backend.close()],
  }),
  nothing: () => ({
    face: "ausente",
    painted: 0,
    title: "Slipcast no está aquí",
    body: "En este PC no hay nada que quitar.",
    button: ["Cerrar", () => backend.close()],
  }),
};

const WORKING = {
  install: { face: "despierto", title: "Instalando Slipcast" },
  update: { face: "despertando", title: "Actualizando Slipcast" },
  repair: { face: "despertando", title: "Reparando Slipcast" },
  uninstall: { face: "despierto", title: "Quitando Slipcast" },
};

const DONE = {
  // Slipcast se abre solo y, en cuanto se ve, esta ventana se cierra.
  install: () => ({
    face: "feliz",
    couple: true,
    title: "Slipcast está listo",
    // No promete unirlo ahí mismo: en una cuenta que no es de administrador no se puede, y Slipcast lo dice.
    body: "Ahora se abre y te dice cómo unir tu celular.",
    step: "Abriendo Slipcast",
  }),
  update: ({ version }) => ({
    face: "feliz",
    title: "Slipcast está al día",
    body: `Este PC ya tiene la versión ${version}.`,
    button: ["Abrir Slipcast", () => backend.open()],
    second: ["Cerrar", () => backend.close()],
  }),
  repair: () => ({
    face: "feliz",
    title: "Slipcast ya está completo",
    body: "Tus dispositivos siguen unidos.",
    button: ["Abrir Slipcast", () => backend.open()],
    second: ["Cerrar", () => backend.close()],
  }),
  uninstall: (_, kept, note) => ({
    face: "ausente",
    painted: 0,
    title: "Slipcast ya no está",
    body: kept
      ? "Este PC guarda tus dispositivos por si lo instalas otra vez."
      : "Este PC también olvidó tus dispositivos. Puedes quitar la app de tu celular.",
    note,
    button: ["Cerrar", () => backend.close()],
  }),
};

/** Lo que se espera a que se abra solo antes de ofrecer el botón: la primera vez tarda. */
const SLOW_MS = 10_000;
/** Si no se abrió solo. */
const BY_HAND = {
  face: "feliz",
  couple: true,
  title: "Slipcast está listo",
  body: "Ábrelo y te dirá cómo unir tu celular. También lo encontrarás junto al reloj.",
  button: ["Abrir Slipcast", () => backend.open()],
  second: ["Cerrar", () => backend.close()],
};

let start;

function show(state, view) {
  document.body.dataset.estado = state;
  for (const image of document.querySelectorAll(".pc img")) image.src = `personajes/pc-${view.face}.webp`;
  scene.style.setProperty("--pintado", view.painted ?? 1);
  $(".pareja").hidden = !view.couple;
  $("h1").textContent = view.title;
  $(".cuerpo").textContent = view.body;
  $(".cambios").replaceChildren(...(view.changes ?? []).map(change));
  $(".cambios").hidden = !view.changes;
  fill($(".texto > .nota"), view.note ?? view.detail);
  $(".texto > .nota").classList.toggle("detalle", Boolean(view.detail));
  $(".conservar").hidden = !view.keep;
  bind($(".boton"), view.button);
  bind($(".accion"), view.second);
  $(".avance").hidden = !view.step;
  $(".avance").ariaValueNow = view.percent ?? null;
  $(".avance span").textContent = view.step ?? "";
  $(".avance b").textContent = view.percent === undefined ? "" : `${view.percent} %`;
}

function change([icon, main, rest]) {
  const row = document.createElement("li");
  const text = document.createElement("span");
  const strong = Object.assign(document.createElement("b"), { textContent: main });
  text.append(strong, ` ${rest}`);
  row.append(Object.assign(new Image(), { src: `iconos/${icon}.webp`, alt: "" }), text);
  return row;
}

function fill(element, text) {
  element.hidden = !text;
  element.textContent = text ?? "";
}

function bind(button, action) {
  fill(button, action?.[0]);
  button.onclick = action?.[1] ?? null;
}

async function work(kind) {
  const kept = keep.ariaChecked === "true";
  const removing = kind === "uninstall";
  const { face, painted = 1 } = VIEWS[kind](start);
  let reached = painted;
  show("permiso", {
    face,
    painted,
    title: "Windows pide permiso",
    body: "Acepta su aviso para continuar. Si no lo ves, busca el escudo en la barra de tareas.",
    step: "Esperando tu respuesta",
  });
  const order = removing ? { uninstall: { keep: kept } } : "install";
  const outcome = await backend
    .work(order, ({ text, percent }) => {
      reached = (removing ? 100 - percent : percent) / 100;
      show("trabajando", { ...WORKING[kind], painted: reached, body: "Tarda unos segundos.", step: text, percent });
    })
    .catch((error) => ({ kind: "failed", text: "El instalador falló.", detail: String(error), aftermath: "damaged" }));
  if (outcome.kind === "done") {
    show("hecho", DONE[kind](start, kept, outcome.note));
    if (kind === "install") setTimeout(() => show("hecho", BY_HAND), SLOW_MS);
  } else if (outcome.kind === "refused") {
    show("sin-permiso", {
      face: "preocupado",
      painted,
      title: "Falta tu permiso",
      body: removing
        ? "Sin él, Windows no deja quitar Slipcast. No se cambió nada."
        : "Slipcast lo necesita para estar disponible aunque nadie haya iniciado sesión. No se cambió nada.",
      button: ["Intentar de nuevo", () => work(kind)],
      second: ["Cerrar", () => backend.close()],
    });
  } else {
    show("fallo", {
      face: "preocupado",
      // A medias se queda como iba; si se deshizo, como estaba.
      painted: outcome.aftermath === "damaged" ? reached : painted,
      title: `No se pudo ${FAILED[kind]}`,
      body: `${outcome.text} ${AFTERMATH[outcome.aftermath]}`,
      detail: outcome.detail && `Detalle: ${outcome.detail}`,
      button: ["Intentar de nuevo", () => work(kind)],
      second: ["Cerrar", () => backend.close()],
    });
  }
}

keep.onclick = () => (keep.ariaChecked = String(keep.ariaChecked !== "true"));

const tauri = window.__TAURI__?.core;
if (tauri) {
  start = window.__START__;
  backend = {
    work(order, onProgress) {
      const progress = new tauri.Channel();
      progress.onmessage = onProgress;
      return tauri.invoke("work", { order, progress });
    },
    open: () => tauri.invoke("open_app"),
    close: () => tauri.invoke("close"),
  };
  show("inicio", VIEWS[start.action](start));
} else {
  document.head.append(Object.assign(document.createElement("script"), { src: "demo.js" }));
}
