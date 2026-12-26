import { afterEach, describe, expect, it } from "vitest";
import type { AppEvent, DeviceView, PairingProblem, PhoneState, PortProblem, UiState, UpdateState, UpdateStep } from "./contract";
import { appEvents } from "./contract.examples";
import { speak } from "./language.svelte";
import { anticipate, helpers, initialModel, isTesting, pickDevice, pickFile, preparation, reduce, sleepsAlone } from "./model";
import { facesFor, linkFor, situation } from "./scene";
import {
  addressProblem, availableText, cloudText, endedText, helpersText, helperText, isCode, momentText, noPictureText, pairingText, phoneProblem, portText,
  powerText, sizeText, sleepText, soundProblem, statusText, thisPcText, wakeMissing, wakeSummary, wrongNumberText,
} from "./texts";

const now = new Date(2026, 11, 22, 23, 15).getTime();
const phone: PhoneState = {
  screen_on: true, locked: false, can_control: true, can_capture: true, can_type: true, battery: 82, charging: false,
};
const device = (extra: Partial<DeviceView> = {}): DeviceView => ({
  id: "b", name: "moto g60", kind: "phone", online: true, last_seen_ms: now, viewing_pc: false, viewed_from_pc: false,
  path: null, rtt_us: null, phone, outdated: null, version: null, ...extra,
});
const full = (appEvents[1] as { state: UiState }).state;
const state = (extra: Partial<UiState> = {}): UiState => ({ ...full, devices: [], ...extra });

/** Lo que se ve en la ventana para un celular dado. */
function shown(d: DeviceView | null, service: "ready" | "connecting" | "missing" = "ready") {
  const s = situation(service, d);
  return { s, text: statusText(s, d, now), link: linkFor(s, d?.path ?? null), faces: facesFor(s, d) };
}

describe("cada estado se ve y se lee distinto", () => {
  it.each([
    ["conectado en casa", device({ path: "local" }), "Conectado en casa, batería 82\u00a0%", "local", "despierto", "despierto"],
    ["conectado fuera", device({ path: "direct" }), "Conectado fuera de casa, batería 82\u00a0%", "direct", "despierto", "despierto"],
    ["por relé", device({ path: "relay" }), "Conectado por relé, algo más lento, batería 82\u00a0%", "relay", "despierto", "despierto"],
    ["en línea sin sesión", device(), "Disponible, batería 82\u00a0%", "none", "despierto", "despierto"],
    ["en uso", device({ viewing_pc: true, path: "local" }), "Está usando este PC, conexión directa en casa", "local", "feliz", "feliz"],
    ["visto desde aquí", device({ viewed_from_pc: true, path: "relay" }), "Lo estás viendo, conexión por relé, algo más lenta", "relay", "feliz", "feliz"],
    ["en ambos sentidos", device({ viewing_pc: true, viewed_from_pc: true, path: "local" }), "Está usando este PC y también lo estás viendo", "local", "feliz", "feliz"],
    ["interrumpido", device({ viewing_pc: true }), "Se cortó. Volviendo a conectar", "broken", "ausente", "despierto"],
    ["interrumpido y sin noticias", device({ viewed_from_pc: true, path: "local", online: false }), "Se cortó. Volviendo a conectar", "broken", "ausente", "despierto"],
    ["sin conexión", device({ online: false, last_seen_ms: now - 35 * 60_000 }), "Sin conexión desde las 22:40", "none", "ausente", "despierto"],
    ["nunca visto", device({ online: false, last_seen_ms: 0, phone: null }), "Sin conexión", "none", "ausente", "despierto"],
    ["celular con versión antigua", device({ outdated: "other", viewing_pc: true }), "Su versión de Slipcast es antigua. Actualízala para volver a conectarlo.", "none", "preocupado", "despierto"],
    ["PC con versión antigua", device({ outdated: "this", online: false }), "Su versión de Slipcast es más nueva. Actualiza este PC en Ajustes, Versión.", "none", "despierto", "preocupado"],
    ["a medio preparar", device({ phone: { ...phone, can_control: false } }), "Disponible, batería 82\u00a0%", "none", "preocupado", "despierto"],
    ["solo entra a este PC", device({ viewing_pc: true, path: "local", phone: { ...phone, can_control: false, can_capture: false, can_type: false } }), "Está usando este PC, conexión directa en casa", "local", "feliz", "feliz"],
  ] as const)("%s", (_, d, text, link, phoneFace, pcFace) => {
    expect(shown(d)).toMatchObject({ text, link, faces: { phone: phoneFace, pc: pcFace } });
  });

  it("sin servicio manda sobre lo último que se supo", () => {
    const seen = shown(device({ viewing_pc: true, path: "local" }), "missing");
    expect(seen).toMatchObject({ s: "no_service", link: "none", faces: { pc: "preocupado" } });
    expect(shown(null, "connecting").s).toBe("connecting");
    expect(shown(null)).toMatchObject({ link: "searching", text: "Escanea un código con el celular para descargar Slipcast en él y unirlo a este PC. No necesitas cable." });
  });

  it("recién unidos lo celebran, aunque todavía no haya sesión", () => {
    const fresh = device({ online: false, phone: null });
    expect(shown(fresh).link, "por sí solo, no está").toBe("none");
    expect([statusText("joined", fresh, now), linkFor("joined", null), facesFor("joined", fresh)]).toEqual(["Unidos", "local", { phone: "feliz", pc: "feliz" }]);
  });

  it("al llegar un archivo se alegran, salvo quien tiene algo que contar", () => {
    const home = device({ path: "local" }), limited = device({ path: "local", phone: { ...phone, can_control: false } });
    expect(facesFor("connected", home, true)).toEqual({ phone: "feliz", pc: "feliz" });
    expect(facesFor("connected", limited, true)).toEqual({ phone: "preocupado", pc: "feliz" });
  });
});

describe("en inglés", () => {
  afterEach(() => speak("es"));

  it("las horas, los días y los números van como allí", () => {
    speak("en");
    const at = (...parts: [number, number, number, number, number]) => momentText(new Date(...parts).getTime(), now);
    expect([at(2026, 11, 22, 0, 0), at(2026, 11, 22, 12, 5), at(2026, 11, 21, 22, 40), at(2026, 11, 20, 23, 59)])
      .toEqual(["12:00\u00a0AM", "12:05\u00a0PM", "yesterday at 10:40\u00a0PM", "December 20"]);
    expect(sizeText(3_449_000)).toBe("3.4 MB");
    expect(shown(device({ online: false, last_seen_ms: now - 35 * 60_000 })).text).toBe("Offline since 10:40\u00a0PM");
    expect(shown(device({ path: "local", phone: { ...phone, charging: true } })).text).toBe("Connected at home, battery 82% and charging");
  });

  it("concuerda con cuántos hay", () => {
    speak("en");
    expect([powerText("shutdown", 8), powerText("restart", 1, true), powerText("suspend", 0)])
      .toEqual(["This PC will shut down in 8 seconds", "This PC will restart in 1 second and open the BIOS", "This PC will go to sleep now"]);
    expect([wrongNumberText(2), wrongNumberText(1)]).toEqual(["It doesn't match. You have 2 attempts left.", "It doesn't match. You have 1 attempt left."]);
    expect([60, 900, 3600, 7200].map(sleepText)).toEqual(["after 1 minute", "after 15 minutes", "after 1 hour", "after 2 hours"]);
    const using = ["A", "B", "C"].map((name) => device({ id: name, name, viewing_pc: true }));
    expect(thisPcText(state({ devices: using }))).toBe("This PC: in use by A, B, and C");
    const tv = device({ name: "TV", kind: "watcher" });
    expect(helpersText([tv], now)).toBe("TV is online and can turn it on.");
    expect(helpersText([tv, { ...tv, name: "Old phone" }], now)).toBe("TV and Old phone are online and can turn it on.");
    expect(helpersText([{ ...tv, online: false, last_seen_ms: now - 35 * 60_000 }], now)).toBe("TV has been offline since 10:40\u00a0PM. Check that it has power and a network connection.");
  });

  it("cambia todo lo que ya estaba escrito, sin quedarse nada del otro idioma", () => {
    const nested = () => portText(state({ port_open: false, port_problem: "nested" })).help;
    const texts = () => [pairingText("reused", false), nested(), wakeSummary(full.wake), soundProblem("no_permission", "0.5.0")];
    const before = texts();
    speak("en");
    expect(nested()).toContain("another router in front of yours");
    speak("es");
    expect(texts()).toEqual(before);
  });
});

describe("por qué no se oye el celular", () => {
  it("si es de antes del sonido pide actualizarlo, y si no contesta por otra cosa no dice nada", () => {
    expect(soundProblem(null, "0.4.1")?.title).toBe("Para oírlo aquí, actualiza Slipcast en el celular");
    for (const version of ["0.4.2", "0.4.10", "0.5.0", null]) expect(soundProblem(null, version)).toBeNull();
    expect(soundProblem("on", "0.4.0")).toBeNull();
    expect(soundProblem("no_permission", "0.4.2")?.title).toBe("Para oírlo aquí falta un permiso");
  });
});

describe("momentos", () => {
  it("usa la hora hoy, el día ayer y la fecha antes", () => {
    const at = (...parts: [number, number, number, number, number]) => momentText(new Date(...parts).getTime(), now);
    expect(at(2026, 11, 22, 1, 5)).toBe("la 1:05");
    expect(at(2026, 11, 22, 0, 0)).toBe("las 0:00");
    expect(at(2026, 11, 21, 22, 40)).toBe("ayer a las 22:40");
    expect(at(2026, 11, 20, 23, 59)).toBe("el 20 de diciembre");
  });

  it("cuentas atrás", () => {
    expect(powerText("shutdown", 8)).toBe("Este PC se apagará en 8 segundos");
    expect(powerText("restart", 1)).toBe("Este PC se reiniciará en 1 segundo");
    expect(powerText("suspend", 0)).toBe("Este PC se suspenderá ahora");
    expect(powerText("restart", 9, true)).toBe("Este PC se reiniciará en 9 segundos y abrirá el BIOS");
  });

  it("tamaños", () => {
    expect(sizeText(0)).toBe("0 bytes");
    expect(sizeText(999)).toBe("999 bytes");
    expect(sizeText(3_449_000)).toBe("3,4 MB");
    expect(sizeText(250_000_000)).toBe("250 MB");
    expect(sizeText(5_000_000_000_000)).toBe("5000 GB");
  });
});

describe("pie de la ventana", () => {
  it("dice quién usa el PC o desde dónde se puede llegar", () => {
    const using = [device({ viewing_pc: true }), device({ id: "c", name: "tableta", viewing_pc: true })];
    expect(thisPcText(state({ devices: using }))).toBe("Este PC: lo usa moto g60 y tableta");
    expect(thisPcText(state())).toBe("Este PC: disponible en casa y fuera");
    expect(thisPcText(state({ cloud_online: false, port_open: null }))).toBe("Este PC: disponible solo en casa");
    expect(thisPcText(state({ settings: { ...full.settings, lan_only: true } }))).toBe("Este PC: disponible solo en casa");
    expect(thisPcText(state({ settings: { ...full.settings, allow_control: false } }))).toBe("Este PC: solo se puede mirar");
  });
});

it("un celular que nunca contestó no es un celular que falló", () => {
  expect(endedText("failed", "moto g60", false).title).toBe("moto g60 no responde");
  expect(endedText("failed", "moto g60", true).title).toBe("moto g60 no pudo mostrar su pantalla");
  // Contestó, pero nadie aceptó a tiempo: decir que no responde sería falso.
  expect(endedText("failed", "moto g60", false, true).help).toContain("Acepta en el celular");
  expect(endedText("permission_missing", "moto g60", false).title).toContain("permiso");
});

it("lo que le falta al celular, de más a menos grave", () => {
  expect(phoneProblem(null)).toBeNull();
  expect(phoneProblem(phone)).toBeNull();
  expect(phoneProblem({ ...phone, can_capture: false, can_control: false })).toContain("cable");
  // En algunos el interruptor está bloqueado: cómo se arregla en cada uno lo dice la app.
  expect(phoneProblem({ ...phone, can_control: false, can_type: false })).toContain("abre Slipcast en él y entra en Ajustes > Permisos");
  expect(phoneProblem({ ...phone, can_type: false })).toContain("Para escribir en este celular desde el PC, abre Slipcast en él");
  // Unirse solo da permiso sobre el PC: que no se deje ver desde aquí no es un fallo.
  expect(phoneProblem({ ...phone, can_capture: false, can_control: false, can_type: false })).toBeNull();
});

it("por qué este PC no puede mostrar su pantalla, y qué se puede hacer", () => {
  const texts = (["no_encoder", "other_gpu", "missing_component", "broken"] as const).map((why) => noPictureText(why)!);
  expect(texts[0]).toEqual({ title: "Slipcast no puede mostrar la pantalla de este PC en el celular", help: "Sí puedes ver y manejar el celular desde aquí." });
  expect(texts[1], "tampoco tiene arreglo").toEqual(texts[0]);
  expect(texts[2].help).toBe("En Configuración, busca «Características opcionales», agrega «Media Feature Pack» y reinicia el PC.");
  expect(texts[3]).toEqual({ title: "La pantalla de este PC no llega al celular", help: "Reinicia el PC." });
  // Quien lee la ventana tiene la pantalla encendida.
  expect(noPictureText("no_screen")).toBeNull();
});

describe("cómo se llega desde fuera", () => {
  const port = (port_open: boolean | null, port_problem: PortProblem | null = null) => portText(state({ port_open, port_problem }));

  it("el puerto del router, por su motivo", () => {
    expect(port(null).state).toBe("pending");
    expect(port(true)).toEqual({ state: "done", help: "Abierto. La conexión desde fuera es directa." });
    const all = (["silent", "shared", "nested", "refused", "taken", "offline"] as const).map((why) => port(false, why));
    expect(new Set(all.map(({ help }) => help)).size).toBe(6);
    // Con estos dos no hay nada roto, ni nada que la persona tenga que hacer ahora.
    expect(all.map(({ state }) => state ?? "sin marca")).toEqual(["failed", "sin marca", "sin marca", "failed", "failed", "failed"]);
    expect(port(false, "shared").help).toContain("No tienes que hacer nada");
    expect(port(false), "sin motivo, el de siempre").toEqual(port(false, "silent"));
  });

  it("el punto de encuentro, sin enseñar nunca cuál es", () => {
    const address = "https://el-mio.ejemplo.workers.dev";
    const cloud = (part: Partial<UiState>, choice: "slipcast" | "own" = "slipcast") =>
      cloudText(state({ cloud_online: false, cloud_refused: null, ...part, settings: { ...full.settings, cloud: choice, cloud_url: choice === "own" ? address : null } }));
    expect(cloud({ cloud_online: true })).toEqual({ state: "done", help: "Conectado. Ayuda a que tus equipos se encuentren fuera de casa y no ve lo que envías." });
    expect(cloud({ cloud_online: true }, "own")).toEqual(cloud({ cloud_online: true }));
    expect(cloud({})).toEqual({ state: "failed", help: "Sin conexión. Se sigue intentando." });
    expect(cloud({ cloud_refused: "closed" }).help).toBe("Hoy no admite más conexiones. Se vuelve a intentar solo. En tu red todo funciona.");
    expect(cloud({ cloud_refused: "blocked" }).help).toBe("Este PC no puede usarlo. En tu red todo funciona.");
  });
});

describe("dormirse solo", () => {
  const plan = (after_s: number | null, battery = false) => ({ after_s, modern: false, battery });

  it("dice cuándo, con palabras", () => {
    expect([30, 60, 120, 900, 3600, 7200, 5400].map(sleepText)).toEqual([
      "al minuto", "al minuto", "a los 2 minutos", "a los 15 minutos", "a la hora", "a las 2 horas", "a los 90 minutos",
    ]);
  });

  it("se cuenta una vez, y solo si hay un celular al que le importe", () => {
    const told = (extra: Partial<UiState>, settings: Partial<UiState["settings"]> = {}) =>
      sleepsAlone(state({ devices: [device()], wake: { ...full.wake, sleep: plan(900) }, ...extra, settings: { ...full.settings, ...settings } }));
    expect(told({})).toBe(true);
    expect(told({ devices: [] }), "todavía no se ha unido ninguno").toBe(false);
    expect(told({ devices: [device({ kind: "watcher" })] })).toBe(false);
    expect(told({ wake: { ...full.wake, sleep: plan(null) } }), "no se duerme solo").toBe(false);
    expect(told({}, { sleep_told: true })).toBe(false);
    expect(told({}, { keep_available: true })).toBe(false);
  });

  it("el interruptor explica qué cambia en cada PC", () => {
    expect(availableText(plan(900))).toBe("No se dormirá solo. La pantalla sí se apaga. Gasta algo más de luz.");
    expect(availableText(plan(900, true))).toBe("Enchufado y con la tapa abierta, no se dormirá solo. La pantalla sí se apaga.");
    expect(availableText(plan(null, true))).toBe("Este PC no se duerme solo, así que no hace falta.");
  });
});

describe("unirse, en palabras", () => {
  const all: PairingProblem[] = ["expired", "too_many_attempts", "no_answer", "declined", "wrong_digits", "unattended", "reused", "not_admin"];

  it("cada motivo se distingue y dice qué hacer", () => {
    const open = all.map((why) => pairingText(why, false));
    expect(new Set(open.map((text) => text.title)).size).toBe(all.length);
    for (const { title, help } of open) expect(title.length > 10 && help.endsWith("."), title).toBe(true);
    // Con la puerta abierta el código ya está a la vista: no hay que pedir ninguno.
    for (const { help } of open) expect(help).not.toContain("Pide otro código");
  });

  it("si se cerró, para seguir hay que pedir otro código", () => {
    for (const why of [...all.filter((why) => why !== "not_admin"), null]) expect(pairingText(why, true).help, String(why)).toContain("Pide otro código");
    expect(pairingText("expired", true).title, "nadie tenía que aceptar nada").toBe("Se acabó el tiempo");
    expect(pairingText("no_answer", true).title).toBe(pairingText("no_answer", false).title);
    expect(pairingText(null, true).title).toContain("otra ventana");
  });

  it("en una cuenta corriente dice qué hacer, y que después lo podrá usar en ella", () => {
    const { title, help } = pairingText("not_admin", true);
    expect(title).toBe("Hace falta un administrador");
    expect(help).toContain("entra en Windows con una cuenta de administrador");
    expect(help).toContain("también en esta");
    expect(help, "otro código tampoco serviría").not.toContain("código");
  });

  it("y en el inicio no pide nada que en esa cuenta no se pueda hacer", () => {
    const first = (standard: boolean) => statusText("no_devices", null, 0, standard);
    expect(first(false)).toContain("Escanea un código");
    expect(first(true)).toBe(pairingText("not_admin", true).help);
    const old = device({ outdated: "other" }), ours = device({ outdated: "this" });
    expect(statusText("outdated", old, 0, false)).toContain("Actualízala");
    expect(statusText("outdated", old, 0, true)).toContain("entra en Windows con una cuenta de administrador");
    // Actualizar este PC sí puede cualquiera.
    expect(statusText("outdated", ours, 0, true)).toBe(statusText("outdated", ours, 0));
    expect(phoneProblem({ ...phone, can_capture: false }, true)).toContain("desde una cuenta de administrador");
  });

  it("lo que diga el servicio de la cuenta vale hasta que diga otra cosa", () => {
    const told = (...standard: (true | undefined)[]) =>
      standard.map((standard): AppEvent => ({ t: "snapshot", service: "ready", state: null, standard })).reduce((model, event) => reduce(model, event, 0), initialModel).standard;
    expect([told(), told(true), told(true, undefined)]).toEqual([false, true, false]);
  });

  it("cuenta los intentos", () => {
    expect([wrongNumberText(2), wrongNumberText(1)]).toEqual(["No coincide. Te quedan 2 intentos.", "No coincide. Te queda 1 intento."]);
  });
});

describe("encendido", () => {
  const missing = (part: object) => wakeMissing({ ...full.wake, ...part }).map((m) => m.title);

  it("dice en una frase si se puede, y solo enseña lo que falta", () => {
    expect(wakeSummary(full.wake).title).toBe("Windows deja encender este PC por la red");
    expect(wakeSummary(full.wake).help).not.toContain("Falta");
    expect(missing({})).toEqual([]);
    expect(missing({ armed: "no" })).toEqual(["La tarjeta de red no puede encender el PC"]);
    expect(missing({ from_shutdown: "no", fast_startup_off: false })).toHaveLength(2);
    expect(wakeSummary({ ...full.wake, armed: "no" })).toMatchObject({
      title: "Este PC todavía no se puede encender por la red", help: "Falta arreglar una cosa.",
    });
    expect(wakeSummary({ ...full.wake, armed: "no", fast_startup_off: false }).help).toContain("2 cosas");
  });

  it("lo que Windows no sabe no se da por malo", () => {
    for (const part of [{ armed: "unknown" }, { from_shutdown: "unknown" }] as const) {
      expect(missing(part)).toEqual([]);
      expect(wakeSummary({ ...full.wake, ...part })).toEqual({
        title: "Quizá este PC se pueda encender por la red",
        help: "Windows no lo dice todo. Sigue los pasos del BIOS y pruébalo: apágalo y pulsa Despertar en tu celular, en el Wi-Fi de casa.",
      });
    }
    // Pero si además falta algo que sí se sabe, primero eso.
    expect(wakeSummary({ ...full.wake, armed: "unknown", fast_startup_off: false }).title).toContain("todavía no se puede");
  });

  it("nombra la opción como la enseña Windows, si la enseña", () => {
    const help = (shutdown_option: [string, string] | null) => wakeMissing({ ...full.wake, from_shutdown: "no", shutdown_option })[0].help;
    expect(help(["Shutdown Wake-On-Lan", "Enabled"])).toBe(
      "En el Administrador de dispositivos, abre la tarjeta de red y, en Opciones avanzadas, pon «Shutdown Wake-On-Lan» en «Enabled».",
    );
    expect(help(null)).toBe("Su controlador no deja cambiarlo. Instala el de la página del fabricante de tu PC y vuelve a mirar aquí.");
  });

  it("sin cable no habla de los ajustes de otra tarjeta", () => {
    expect(missing({ wired: false, armed: "no", from_shutdown: "no" })).toEqual(["Este PC no está conectado por cable de red"]);
  });

  it("un ayudante dice si está y para qué sirve", () => {
    const tv = device({ id: "tv", name: "Televisor", kind: "watcher", phone: null });
    const off = { ...tv, online: false, last_seen_ms: now - 35 * 60_000 };
    expect(helperText(tv, now)).toBe("En línea. Enciende este PC cuando estás fuera de casa.");
    expect(helperText(off, now)).toBe("Sin conexión desde las 22:40. Enciende este PC cuando estás fuera de casa.");
    expect(helpers(state({ devices: [device(), tv] }))).toEqual([tv]);

    expect(helpersText([], now)).toContain("un televisor o un celular viejo");
    expect(helpersText([off, tv], now)).toBe("Televisor está en línea y puede encenderlo.");
    expect(helpersText([tv, { ...tv, name: "Celular viejo" }], now)).toBe("Televisor y Celular viejo están en línea y pueden encenderlo.");
    expect(helpersText([{ ...off, name: "Otro", last_seen_ms: 0 }, off], now)).toBe(
      "Televisor no está en línea desde las 22:40. Revisa que tenga corriente y red.",
    );
  });
});

describe("lo que se copia del televisor", () => {
  it("explica qué falta en la dirección", () => {
    for (const good of ["192.168.1.86:37205", " 192.168.1.86 : 37205 ", "10.0.0.7:1", "172.31.0.2:65535"]) {
      expect(addressProblem(good), good).toBeNull();
    }
    for (const short of ["192.168.1.86", "192.168.1.86:"]) expect(addressProblem(short), short).toContain("dos puntos");
    for (const odd of ["", "tele", "192.168.1:37205", "192.168.1.300:1", "192.168.1.86:37205:1", "1.2.3.4.5:6"]) {
      expect(addressProblem(odd), odd).toContain("cuatro números");
    }
    for (const far of ["8.8.8.8:53", "172.32.0.1:5", "192.168.1.86:0", "192.168.1.86:70000"]) {
      expect(addressProblem(far), far).toContain("de casa");
    }
  });

  it("el código son seis números", () => {
    expect(["482924", "482 924", "000000"].every(isCode)).toBe(true);
    expect(["", "48292", "4829244", "48292a", "４８２９２４"].some(isCode)).toBe(false);
  });
});

it("se sabe cómo va una preparación", () => {
  const status = (steps: [string, string][], finished: boolean) =>
    preparation({ steps, finished, help: null, problems: [], confirm: null, accepted: false, guide: [] } as Parameters<typeof preparation>[0]);
  expect(preparation(null)).toMatchObject({ failed: false, found: false, finished: false, steps: { length: 4 } });
  const lost = status([["find", "failed"], ["install", "pending"], ["grant", "pending"], ["pair", "pending"]], true);
  expect(lost).toMatchObject({ failed: true, notFound: true, found: false, finished: false });
  const short = status([["find", "done"], ["install", "done"], ["grant", "failed"], ["pair", "done"]], true);
  expect(short).toMatchObject({ failed: true, notFound: false, found: true, paired: true, finished: false });
  expect(status([["find", "done"], ["install", "done"], ["grant", "done"], ["pair", "done"]], true).finished).toBe(true);
});

describe("modelo de la ventana", () => {
  const apply = (events: AppEvent[], from = initialModel) => events.reduce((m, e) => reduce(m, e, now), from);
  const file = { t: "file", transfer: 1, id: "b", name: "a.jpg", sent: 5, size: 10, failed: false, incoming: false } as const;

  it("entiende todos los ejemplos del contrato", () => {
    const model = apply(appEvents);
    expect(model.state?.name).toBe("PC de la sala");
    expect(model.diagnostics).toHaveLength(2);
    expect(model.cable?.steps).toHaveLength(4);
    expect(model.error).toBeTruthy();
    expect(model.files).toHaveLength(2);
  });

  it("el código deja de estar a la vista al unirse", () => {
    const invited = apply([{ t: "invite", text: "SLIPCAST1:X", ttl_secs: 120 }]);
    expect(invited.invite).toBe("SLIPCAST1:X");
    const paired = apply([{ t: "pairing_ended", paired: "moto g60" }], invited);
    expect(paired).toMatchObject({ invite: null, paired: "moto g60" });
  });

  describe("unirse", () => {
    const ask = (left: number) => ({ t: "pairing_ask", name: "moto g60", left }) as const;
    const invite = (ended?: PairingProblem) => ({ t: "invite", text: "SLIPCAST1:Y", ttl_secs: 120, ...(ended && { ended }) }) as const;

    it("de cerca: el número, el aviso de Windows y dentro", () => {
      const asked = apply([invite(), ask(3)]);
      expect(asked.joining).toEqual({ step: "number", name: "moto g60", left: 3, checking: false });
      expect(asked.invite, "el código sigue sirviendo para otro").not.toBeNull();
      const typed = anticipate(asked, { t: "pairing_number", digits: "000000" });
      expect(typed.joining).toMatchObject({ checking: true });
      const wrong = apply([ask(2)], typed);
      expect(wrong.joining).toMatchObject({ left: 2, checking: false });
      expect(anticipate(wrong, { t: "pairing_number", digits: "048291" }).joining).toMatchObject({ left: 2, checking: true });

      const confirm = apply([{ t: "pairing_confirm", name: "moto g60" }], wrong);
      expect(confirm.joining).toEqual({ step: "accept", name: "moto g60" });
      expect(apply([{ t: "pairing_ended", paired: "moto g60" }], confirm)).toMatchObject({ joining: null, invite: null, problem: null });
    });

    it("el código se renueva sin interrumpir a quien se está uniendo", () => {
      const model = apply([invite(), { t: "pairing_confirm", name: "moto g60" }, { ...invite(), text: "SLIPCAST1:Z" }]);
      expect(model).toMatchObject({ joining: { step: "accept" }, invite: "SLIPCAST1:Z", problem: null });
    });

    it("dice por qué terminó, hasta que lo intente otro", () => {
      const refused = apply([invite(), { t: "pairing_confirm", name: "moto g60" }, invite("declined")]);
      expect(refused).toMatchObject({ joining: null, problem: "declined", invite: "SLIPCAST1:Y" });
      expect(apply([invite()], refused).problem, "renovar el código no lo borra").toBe("declined");
      expect(apply([ask(3)], refused).problem).toBeNull();
      expect(apply([{ t: "pairing_confirm", name: "x" }], refused).problem).toBeNull();

      const closed = apply([{ t: "pairing_ended", paired: null, reason: "too_many_attempts" }], refused);
      expect(closed).toMatchObject({ invite: null, joining: null, paired: null, problem: "too_many_attempts" });
      expect(anticipate(closed, { t: "prepare_by_cable" }).problem, "el cable también").toBeNull();
      // Volver a abrir la pantalla empieza de cero.
      const again = anticipate({ ...closed, paired: "otro" }, { t: "begin_pairing" });
      expect(again).toMatchObject({ invite: null, joining: null, paired: null, problem: null });
    });

    it("si el servicio se va, no queda nadie uniéndose", () => {
      const model = apply([invite(), ask(3), { t: "snapshot", service: "connecting", state: null }]);
      expect(model).toMatchObject({ invite: null, joining: null });
    });

    it("escribir un número cuando ya no se pide no inventa a nadie", () => {
      expect(anticipate(initialModel, { t: "pairing_number", digits: "048291" })).toBe(initialModel);
      const accept = apply([{ t: "pairing_confirm", name: "moto g60" }]);
      expect(anticipate(accept, { t: "pairing_number", digits: "048291" })).toBe(accept);
    });

    it("un celular enchufado se puede preparar por cable mientras siga ahí", () => {
      const plugged = apply([{ t: "plugged", phone: true }]);
      expect(plugged.plugged).toBe(true);
      expect(apply([{ t: "plugged", phone: false }], plugged).plugged).toBe(false);
    });

    it("la orden de ir a la pantalla de unir no cambia lo que se sabe", () => {
      const model = apply([invite()]);
      expect(apply([{ t: "show_pairing" }], model)).toBe(model);
    });
  });

  describe("la versión nueva", () => {
    const update = (step: UpdateStep, extra: Partial<UpdateState> = {}): AppEvent =>
      ({ t: "update", step, version: "0.5.0", news: [], checked_at_ms: now, problem: null, told: false, later: false, news_en: [], ...extra });
    const downloading = update({ downloading: { done: 1, total: 9 } });

    it("se sabe si se cortó mientras se ponía o si solo falló la búsqueda", () => {
      const failed = update("available", { problem: "offline" });
      expect(apply([update("available"), failed]).stopped).toBe(false);
      const stopped = apply([update("available"), downloading, failed]);
      expect(stopped.stopped).toBe(true);
      expect(apply([update("available", { problem: "offline", told: true })], stopped).stopped, "sigue siendo verdad aunque cambie otra cosa").toBe(true);
      expect(apply([downloading], stopped).stopped, "se está intentando otra vez").toBe(false);
      expect(apply([update("available")], stopped).stopped).toBe(false);
      expect(apply([downloading, update("available")]).stopped, "la canceló la persona").toBe(false);
    });

    it("lo que la persona ya decidió se quita al instante", () => {
      const offered = apply([update("available")]);
      expect(anticipate(offered, { t: "update", order: "later" }).update.later).toBe(true);
      expect(anticipate(offered, { t: "update", order: "told" }).update.told).toBe(true);
      // Lo demás lo cuenta el servicio: si no contesta, un botón no puede quedarse esperándolo.
      for (const order of ["check", "install", "cancel"] as const) expect(anticipate(offered, { t: "update", order })).toBe(offered);
    });
  });

  it("guardar el informe dice si quedó, o qué hacer", () => {
    expect(apply([{ t: "report_saved", ok: true }])).toMatchObject({ saved: true, error: null });
    expect(apply([{ t: "report_saved", ok: false }])).toMatchObject({ saved: false, error: "No se pudo guardar. Elige otra carpeta." });
  });

  it("la prueba de video está en marcha hasta que llega su resultado", () => {
    const lines = (value: string, testing = false): AppEvent => ({ t: "diagnostics", lines: [["Versión", "0.4.0"], ["Prueba de video", value]], testing });
    expect(isTesting(initialModel)).toBe(false);
    const running = apply([lines("en marcha", true)]);
    expect(isTesting(running)).toBe(true);
    expect(isTesting(apply([lines("23 de diciembre, 60 cuadros por segundo, 4,0 ms")], running))).toBe(false);
    // Lo pedido a un servicio que se fue ya no llegará.
    expect(isTesting(apply([{ t: "snapshot", service: "connecting", state: null }], running))).toBe(false);
  });

  it("el progreso de un archivo se actualiza, no se repite", () => {
    const model = apply([file, { ...file, sent: 10 }, { ...file, transfer: 2 }]);
    expect(model.files.map((f) => [f.transfer, f.sent])).toEqual([[1, 10], [2, 5]]);
  });

  it("con dos en camino se cuenta siempre el mismo, hasta que termina", () => {
    const going = (transfer: number, sent: number, id = "b") => ({ ...file, transfer, id, sent, size: 9 });
    let model = apply([going(1, 1), going(2, 1, "c")]);
    const told = [];
    for (const event of [going(1, 2), going(2, 2, "c"), going(1, 3), going(2, 3, "c"), going(1, 9), going(2, 4, "c"), going(2, 9, "c")]) {
      model = apply([event], model);
      const { transfer, sent } = pickFile(model.files)!;
      told.push(`${transfer}: ${sent}`);
    }
    // El primero termina cuando todavía falta el otro.
    expect(told).toEqual(["1: 2", "1: 2", "1: 3", "1: 3", "2: 3", "2: 4", "2: 9"]);
    // Acaba antes el que no se contaba: al final se dice el último que terminó.
    expect(pickFile(apply([going(1, 1), going(2, 1), going(2, 9), going(1, 9)]).files)?.transfer).toBe(1);
    expect(pickFile([])).toBeUndefined();
  });

  it("si el servicio se va, conserva los dispositivos y olvida lo que estaba a medias", () => {
    const model = apply([
      { t: "snapshot", service: "ready", state: full },
      { t: "invite", text: "x", ttl_secs: 9 },
      { t: "power", countdown: { action: "shutdown", seconds: 9, firmware: false } },
      file,
      { t: "snapshot", service: "connecting", state: null },
    ]);
    expect(model).toMatchObject({ service: "connecting", invite: null, power: null, files: [] });
    expect(model.state?.devices).toHaveLength(2);
  });
});

describe("lo pedido se da por hecho", () => {
  const before = { ...initialModel, state: full };

  it("dos ajustes seguidos no se pisan aunque el servicio aún no conteste", () => {
    const change = (m: typeof before, part: object) =>
      anticipate(m, { t: "set_settings", settings: { ...m.state!.settings, ...part } }) as typeof before;
    const after = change(change(before, { share_audio: false }), { lan_only: true });
    expect(after.state.settings).toEqual({ ...full.settings, share_audio: false, lan_only: true });
    expect(before.state.settings.share_audio, "sin tocar el anterior").toBe(true);
  });

  it("renombrar, olvidar y cancelar un envío", () => {
    const [phone, helper] = full.devices;
    expect(anticipate(before, { t: "rename", id: phone.id, name: "Otro" }).state?.devices.map((d) => d.name)).toEqual(["Otro", helper.name]);
    expect(anticipate(before, { t: "forget", id: phone.id }).state?.devices).toEqual([helper]);
    const file = { transfer: 4, id: phone.id, name: "a", sent: 1, size: 2, failed: false, incoming: false };
    expect(anticipate({ ...before, files: [file] }, { t: "cancel_file", transfer: 4 }).files).toEqual([]);
  });

  it("repetir por cable olvida lo que se dijo del intento anterior", () => {
    const cable = { steps: [], help: "Se perdió la conexión", problems: [], confirm: null, finished: true, accepted: false, guide: [] };
    const told = { ...initialModel, cable, error: "El celular quedó a medio preparar." };
    expect(anticipate(told, { t: "prepare_by_cable" })).toEqual(initialModel);
    expect(anticipate(told, { t: "prepare_television", address: "192.168.1.86:37205", code: null })).toEqual(initialModel);
  });

  it("lo demás espera la respuesta", () => {
    expect(anticipate(before, { t: "open_phone", id: "x" })).toBe(before);
    expect(anticipate(initialModel, { t: "forget", id: "x" })).toBe(initialModel);
  });
});

describe("qué celular se muestra", () => {
  const list = [
    device({ id: "viejo", online: false, last_seen_ms: 5 }),
    device({ id: "reciente", online: false, last_seen_ms: 9 }),
    device({ id: "ayudante", kind: "watcher" }),
  ];
  it("el elegido, y si no, el más vivo", () => {
    expect(pickDevice(null, null)).toBeNull();
    expect(pickDevice(state({ devices: list }), null)?.id).toBe("reciente");
    expect(pickDevice(state({ devices: list }), "viejo")?.id).toBe("viejo");
    expect(pickDevice(state({ devices: list }), "olvidado")?.id).toBe("reciente");
    const busy = [...list, device({ id: "enlinea" }), device({ id: "enuso", viewing_pc: true, last_seen_ms: 1 })];
    expect(pickDevice(state({ devices: busy }), null)?.id).toBe("enuso");
    expect(pickDevice(state({ devices: [list[2]] }), null), "un ayudante no tiene pantalla").toBeNull();
  });
});

describe("el celular que se ve", () => {
  const seen = { t: "viewing", phone: { number: 1, id: "b", name: "moto g60" }, room: null } as const;
  const ready = reduce(initialModel, { t: "snapshot", service: "ready", state: state({ devices: [device({ viewed_from_pc: true, path: "local" })] }) }, now);

  it("lo dice la app, y que la ventana cambie de forma no lo empieza de nuevo", () => {
    const viewing = reduce(ready, seen, now);
    expect(viewing.viewing).toEqual(seen.phone);
    expect(reduce(viewing, { ...seen, phone: { ...seen.phone }, room: [430, 860] }, now)).toBe(viewing);
    expect(reduce(ready, { t: "viewing", phone: null, room: null }, now)).toBe(ready);
  });

  it("al dejarlo, el inicio no dice que se está viendo aunque el servicio aún no lo haya contado", () => {
    const home = reduce(reduce(ready, seen, now), { t: "viewing", phone: null, room: null }, now);
    expect([home.viewing, home.state!.devices[0]!.viewed_from_pc]).toEqual([null, false]);
    const other = reduce(reduce(ready, seen, now), { ...seen, phone: { ...seen.phone, number: 2 } }, now);
    expect(other.state!.devices[0]!.viewed_from_pc, "el mismo, otra vez").toBe(true);
  });
});
