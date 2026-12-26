// La ventana del instalador: qué dice en cada estado y qué hace su botón.
"use strict";

// Lo dice quien abre la ventana, antes de que cargue la página. En la demostración, la dirección.
const language = window.__START__?.language ?? new URLSearchParams(location.search).get("idioma") ?? "es";
/** Los dos textos van juntos donde se usan: así no puede faltar uno. */
const say = (es, en) => (language === "es" ? es : en);
document.documentElement.lang = language;

const $ = (selector) => document.querySelector(selector);
const scene = $(".escena");
const keep = $(".interruptor");

// Dentro de la app, Tauri. En un navegador, la demostración de demo.js.
let backend;

$(".pregunta").textContent = say("Conservar mis dispositivos", "Keep my devices");
$(".conservar .nota").textContent = say("Si vuelves a instalarlo, no tendrás que unirlos otra vez.", "If you install it again, you won't have to pair them again.");
$(".avance").ariaLabel = say("Progreso", "Progress");

const CLOSE = say("Cerrar", "Close");
const OPEN = say("Abrir Slipcast", "Open Slipcast");
const AGAIN = say("Intentar de nuevo", "Try again");
const FAILED = {
  install: say("No se pudo instalar", "Couldn't install Slipcast"),
  update: say("No se pudo actualizar", "Couldn't update Slipcast"),
  repair: say("No se pudo reparar", "Couldn't repair Slipcast"),
  uninstall: say("No se pudo desinstalar", "Couldn't uninstall Slipcast"),
};
const AFTERMATH = {
  untouched: say("No se cambió nada.", "Nothing was changed."),
  kept: say("Slipcast sigue instalado y funcionando como antes.", "Slipcast is still installed and works as before."),
  damaged: say("Quedó a medias. Al intentarlo de nuevo se arregla.", "It was left half done. Trying again fixes it."),
};

/** Lo que Slipcast hará por su cuenta: su icono, lo principal y el resto de la frase. */
const CHANGES = [
  ["despertar", say("Arranca con Windows", "Starts with Windows"), say("y se queda junto al reloj.", "and stays next to the clock.")],
  ["permisos", say("Tiene permiso para manejar todo el PC,", "Has permission to control the whole PC,"),
    say("también antes de iniciar sesión, y para pulsar Ctrl+Alt+Supr cuando se lo pidas.", "even before anyone signs in, and to press Ctrl+Alt+Del when you ask.")],
  ["internet", say("Abre una entrada en Windows y en tu router,", "Opens a port in Windows and on your router,"),
    say("y usa un punto de encuentro en internet para que tus equipos se hallen fuera de casa.", "and uses an online meeting point so your devices find each other away from home.")],
  ["reiniciar", say("Una vez al día pregunta si hay una versión nueva", "Checks once a day for a new version"),
    say("y te avisa. No instala nada sin que lo pidas.", "and lets you know. It installs nothing unless you ask.")],
];

/** Qué se ve en cada estado. `start` es lo que hay en este PC y lo que trae el instalador. */
const VIEWS = {
  install: ({ size_mb }) => ({
    face: "despierto",
    painted: 0,
    title: say("Instala Slipcast en este PC", "Install Slipcast on this PC"),
    body: say("Podrás verlo y manejarlo desde tu celular, y tu celular desde aquí.", "You'll view and control it from your phone, and your phone from here."),
    changes: CHANGES,
    note: say(`Ocupa ${size_mb} MB. Se quita en Configuración, Aplicaciones.`, `Takes up ${size_mb} MB. You can remove it in Settings, Apps.`),
    button: [say("Instalar", "Install"), () => work("install")],
  }),
  update: ({ installed, version }) => ({
    face: "despierto",
    title: say("Actualiza Slipcast", "Update Slipcast"),
    body: installed === version
      ? say(`Este instalador trae cambios para la versión ${version}, que ya tienes.`, `This installer brings changes to version ${version}, which you already have.`)
      : say(`Este PC tiene la versión ${installed} y pasará a la ${version}.`, `This PC has version ${installed} and will move to ${version}.`),
    note: say("Tus dispositivos siguen unidos.", "Your devices stay paired."),
    button: [say("Actualizar", "Update"), () => work("update")],
  }),
  repair: () => ({
    face: "preocupado",
    title: say("A Slipcast le falta algo", "Slipcast is incomplete"),
    body: say("Está instalado, pero alguna de sus partes no está o no funciona.", "It's installed, but one of its parts is missing or doesn't work."),
    note: say("Repararlo no borra tus dispositivos.", "Repairing it doesn't erase your devices."),
    button: [say("Reparar", "Repair"), () => work("repair")],
  }),
  uninstall: () => ({
    face: "despierto",
    title: say("Quitar Slipcast de este PC", "Remove Slipcast"),
    body: say("Tu celular dejará de verlo y de manejarlo.", "Your phone will no longer view it or control it."),
    keep: true,
    button: [say("Desinstalar", "Uninstall"), () => work("uninstall")],
  }),
  newer: ({ installed, version }) => ({
    face: "despierto",
    title: say("Ya tienes una más nueva", "You have a newer version"),
    body: say(`Este PC tiene la versión ${installed} de Slipcast y este instalador trae la ${version}.`, `This PC has version ${installed}, and this installer has ${version}.`),
    button: [OPEN, () => backend.open()],
    second: [CLOSE, () => backend.close()],
  }),
  nothing: () => ({
    face: "ausente",
    painted: 0,
    title: say("Slipcast no está aquí", "Slipcast isn't here"),
    body: say("En este PC no hay nada que quitar.", "There's nothing to remove from this PC."),
    button: [CLOSE, () => backend.close()],
  }),
};

const WORKING = {
  install: { face: "despierto", title: say("Instalando Slipcast", "Installing Slipcast") },
  update: { face: "despertando", title: say("Actualizando Slipcast", "Updating Slipcast") },
  repair: { face: "despertando", title: say("Reparando Slipcast", "Repairing Slipcast") },
  uninstall: { face: "despierto", title: say("Quitando Slipcast", "Removing Slipcast") },
};

const READY = say("Slipcast está listo", "Slipcast is ready");
const DONE = {
  // Slipcast se abre solo y, en cuanto se ve, esta ventana se cierra.
  install: () => ({
    face: "feliz",
    couple: true,
    title: READY,
    // No promete unirlo ahí mismo: en una cuenta que no es de administrador no se puede, y Slipcast lo dice.
    body: say("Ahora se abre y te dice cómo unir tu celular.", "It's opening now to help you pair your phone."),
    step: say("Abriendo Slipcast", "Opening Slipcast"),
  }),
  update: ({ version }) => ({
    face: "feliz",
    title: say("Slipcast está al día", "Slipcast is up to date"),
    body: say(`Este PC ya tiene la versión ${version}.`, `This PC now has version ${version}.`),
    button: [OPEN, () => backend.open()],
    second: [CLOSE, () => backend.close()],
  }),
  repair: () => ({
    face: "feliz",
    title: say("Slipcast ya está completo", "Slipcast is complete again"),
    body: say("Tus dispositivos siguen unidos.", "Your devices are still paired."),
    button: [OPEN, () => backend.open()],
    second: [CLOSE, () => backend.close()],
  }),
  uninstall: (_, kept, note) => ({
    face: "ausente",
    painted: 0,
    title: say("Slipcast ya no está", "Slipcast is gone"),
    body: kept
      ? say("Este PC guarda tus dispositivos por si lo instalas otra vez.", "This PC keeps your devices in case you install it again.")
      : say("Este PC también olvidó tus dispositivos. Puedes quitar la app de tu celular.", "This PC also forgot your devices. You can remove the app from your phone."),
    note,
    button: [CLOSE, () => backend.close()],
  }),
};

/** Lo que se espera a que se abra solo antes de ofrecer el botón: la primera vez tarda. */
const SLOW_MS = 10_000;
/** Si no se abrió solo. */
const BY_HAND = {
  face: "feliz",
  couple: true,
  title: READY,
  body: say("Ábrelo y te dirá cómo unir tu celular. También lo encontrarás junto al reloj.", "Open it and it will tell you how to pair your phone. You'll also find it next to the clock."),
  button: [OPEN, () => backend.open()],
  second: [CLOSE, () => backend.close()],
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
  $(".avance b").textContent = view.percent === undefined ? "" : say(`${view.percent} %`, `${view.percent}%`);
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
    title: say("Windows pide permiso", "Allow it in Windows"),
    body: say("Acepta su aviso para continuar. Si no lo ves, busca el escudo en la barra de tareas.", "Accept the message from Windows to continue. If you don't see it, look for the shield on the taskbar."),
    step: say("Esperando tu respuesta", "Waiting for your answer"),
  });
  const order = removing ? { uninstall: { keep: kept } } : "install";
  const outcome = await backend
    .work(order, ({ text, percent }) => {
      reached = (removing ? 100 - percent : percent) / 100;
      show("trabajando", { ...WORKING[kind], painted: reached, body: say("Tarda unos segundos.", "It takes a few seconds."), step: text, percent });
    })
    .catch((error) => ({ kind: "failed", text: say("El instalador falló.", "The installer failed."), detail: String(error), aftermath: "damaged" }));
  if (outcome.kind === "done") {
    show("hecho", DONE[kind](start, kept, outcome.note));
    if (kind === "install") setTimeout(() => show("hecho", BY_HAND), SLOW_MS);
  } else if (outcome.kind === "refused") {
    show("sin-permiso", {
      face: "preocupado",
      painted,
      title: say("Falta tu permiso", "Your permission is needed"),
      body: removing
        ? say("Sin él, Windows no deja quitar Slipcast. No se cambió nada.", "Without it, Windows won't let Slipcast be removed. Nothing was changed.")
        : say("Slipcast lo necesita para estar disponible aunque nadie haya iniciado sesión. No se cambió nada.", "Slipcast needs it to be available even when nobody has signed in. Nothing was changed."),
      button: [AGAIN, () => work(kind)],
      second: [CLOSE, () => backend.close()],
    });
  } else {
    show("fallo", {
      face: "preocupado",
      // A medias se queda como iba; si se deshizo, como estaba.
      painted: outcome.aftermath === "damaged" ? reached : painted,
      title: FAILED[kind],
      body: `${outcome.text} ${AFTERMATH[outcome.aftermath]}`,
      detail: outcome.detail && say(`Detalle: ${outcome.detail}`, `Detail: ${outcome.detail}`),
      button: [AGAIN, () => work(kind)],
      second: [CLOSE, () => backend.close()],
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
