import { afterEach, describe, expect, it } from "vitest";
import type { DeviceView, Settings, UiState, UpdateProblem, UpdateState, UpdateStep } from "./contract";
import { appEvents } from "./contract.examples";
import { speak } from "./language.svelte";
import { isNews, updateCard } from "./update";

const now = new Date(2026, 11, 22, 23, 15).getTime();
const at = (...parts: [number, number, number, number, number]) => new Date(...parts).getTime();
const full = (appEvents[1] as { state: UiState }).state;
const phone = (name: string, version: string | null, extra: Partial<DeviceView> = {}): DeviceView => ({ ...full.devices[0], id: name, name, version, ...extra });
const pc = (devices: DeviceView[] = []): UiState => ({ ...full, version: "0.4.0", devices });
const update = (step: UpdateStep, extra: Partial<UpdateState> = {}): UpdateState =>
  ({ step, version: "0.5.0", news: [], checked_at_ms: at(2026, 11, 22, 10, 20), problem: null, told: false, later: false, news_en: [], ...extra });
const card = (state: UpdateState, { stopped = false, devices = [] as DeviceView[], version = "0.4.0" } = {}) =>
  updateCard(state, stopped, { ...pc(devices), version }, now);
const orders = (state: UpdateState, stopped = false) => card(state, { stopped }).actions.map(([, order]) => order);

describe("la versión nueva, en palabras", () => {
  it("se ofrece con lo primero que trae", () => {
    const offer = card(update("available", { news: ["Conecta más rápido fuera de casa.", "Otra cosa."] }));
    expect(offer).toMatchObject({
      title: "Slipcast 0.5.0 está lista",
      help: "Conecta más rápido fuera de casa. Tarda unos segundos y tus dispositivos siguen unidos.",
      actions: [["Actualizar", "install"], ["Ahora no", "later"]],
    });
    expect(card(update("available")).help).toBe("Tarda unos segundos y tus dispositivos siguen unidos.");
  });

  it("en Ajustes, con todo lo que trae, y sin ofrecer quitarla de delante", () => {
    const news = ["Conecta más rápido fuera de casa.", "Otra cosa."];
    const whole = (extra: Partial<UpdateState>) => updateCard(update("available", { later: true, news, ...extra }), false, pc(), now, true);
    expect(whole({})).toMatchObject({ news, help: "Tarda unos segundos y tus dispositivos siguen unidos.", actions: [["Actualizar", "install"]] });
    expect(whole({ problem: "damaged" })).toMatchObject({ news: [], title: "La descarga llegó dañada", actions: [["Reintentar", "install"]] });
  });

  it("mientras llega y mientras espera, se puede dejar", () => {
    expect(card(update({ downloading: { done: 12_300_000, total: 23_003_724 } }))).toMatchObject({
      title: "Descargando Slipcast 0.5.0", help: "12 de 23 MB", actions: [["Cancelar", "cancel"]],
    });
    const waiting = card(update({ waiting: { by: "moto g(60)" } }));
    expect(waiting.help).toBe("«moto g(60)» está usando este PC. Se instalará cuando termine.");
    expect(waiting.actions).toEqual([["Cancelar", "cancel"]]);
    // Puede ser un envío, alguien que se está uniendo o una cuenta atrás.
    expect(card(update({ waiting: { by: null } })).help).toBe("Se instalará cuando nadie use Slipcast.");
    expect(card(update("installing"))).toMatchObject({ help: "Slipcast se cerrará un momento y volverá solo.", actions: [] });
  });

  it("al terminar dice cómo quedó, hasta que se lea", () => {
    expect(card(update("updated"), { version: "0.5.0" })).toMatchObject({
      title: "Slipcast está al día", help: "Ahora tienes la 0.5.0.", face: "feliz", actions: [["Entendido", "told"]],
    });
    expect(card(update("rolled_back", { problem: "failed" }))).toMatchObject({
      title: "La versión 0.5.0 no funcionó en este PC", help: "Se volvió sola a la 0.4.0 y todo sigue como antes.", actions: [["Entendido", "told"]],
    });
  });

  it("y a qué celulares les falta", () => {
    const help = (...devices: DeviceView[]) => card(update("updated"), { version: "0.5.0", devices }).help;
    const helper = phone("Televisor", "0.4.0", { kind: "watcher" });
    expect(help(phone("moto g(60)", "0.5.0"), phone("Tableta", null), helper), "al día, o no se sabe").toBe("Ahora tienes la 0.5.0.");
    expect(help(phone("nuevo", "0.10.0")), "se comparan números, no letras").toBe("Ahora tienes la 0.5.0.");
    expect(help(phone("moto g(60)", "0.4.0"))).toBe("Ahora tienes la 0.5.0. Falta «moto g(60)»: abre Slipcast en él y toca Actualizar.");
    expect(help(phone("A", "0.4.0"), phone("B", "0.4.2"))).toContain("Faltan «A» y «B»: abre Slipcast en ellos y toca Actualizar.");
  });
});

describe("si algo no salió bien", () => {
  it("dice qué pasó y qué hacer, y deja volver a intentarlo", () => {
    for (const [problem, title, help] of [
      ["damaged", "La descarga llegó dañada", "No se instaló nada. Vuelve a intentarlo."],
      [{ no_space: { missing_mb: 120 } }, "Faltan 120 MB libres en el disco de Windows", "Libera espacio y vuelve a intentarlo."],
      ["failed", "No se pudo instalar la versión nueva", "Sigues con la 0.4.0. Vuelve a intentarlo más tarde."],
    ] satisfies [UpdateProblem, string, string][]) {
      expect(card(update("available", { problem }))).toMatchObject({ title, help, face: "preocupado", actions: [["Reintentar", "install"], ["Ahora no", "later"]] });
    }
  });

  it("que falle la búsqueda de cada día no estropea la oferta", () => {
    for (const problem of ["offline", "clock", "expired"] as const) {
      expect(card(update("available", { problem })).title, problem).toBe("Slipcast 0.5.0 está lista");
    }
    // Pero si se cortó mientras se descargaba, hay que decirlo.
    expect(card(update("available", { problem: "offline" }), { stopped: true })).toMatchObject({
      title: "No se pudo descargar", help: "Revisa la conexión a internet de este PC y vuelve a intentarlo.", actions: [["Reintentar", "install"], ["Ahora no", "later"]],
    });
  });
});

describe("la que hay, en Ajustes", () => {
  it("dice si es la última y cuándo se comprobó", () => {
    const today = card(update("up_to_date", { version: null }));
    expect(today).toMatchObject({ title: "Slipcast 0.4.0", help: "Es la última que hay. Se comprobó hoy a las 10:20.", actions: [["Buscar ahora", "check"]] });
    const checked = (ms: number) => card(update("up_to_date", { checked_at_ms: ms })).help;
    expect(checked(at(2026, 11, 22, 1, 5))).toContain("Se comprobó hoy a la 1:05.");
    expect(checked(at(2026, 11, 21, 9, 5))).toContain("Se comprobó ayer a las 9:05.");
    expect(checked(at(2026, 2, 3, 9, 5))).toContain("Se comprobó el 3 de marzo.");
    expect(card(update("unknown", { version: null, checked_at_ms: null })).help).toBe("Todavía no se ha comprobado si es la última.");
  });

  it("si el aviso caducó, no dice que sea la última", () => {
    const expired = (ms: number | null) => card(update("up_to_date", { problem: "expired", checked_at_ms: ms })).help;
    expect(expired(at(2026, 2, 12, 9, 5))).toBe("No se ha podido comprobar desde el 12 de marzo.");
    expect(expired(null)).toBe("Todavía no se ha podido comprobar si es la última.");
  });

  it("si no se pudo buscar, dice por qué", () => {
    expect(card(update("up_to_date", { problem: "offline" }))).toMatchObject({
      title: "No se pudo buscar", help: "Revisa la conexión a internet de este PC y vuelve a intentarlo.", actions: [["Buscar ahora", "check"]],
    });
    expect(card(update("unknown", { problem: "clock" }))).toMatchObject({
      title: "La fecha de este PC no es correcta", help: "Corrígela en Windows para poder buscar versiones nuevas.",
    });
  });

  it("lo que ya se leyó deja paso a buscar otra", () => {
    expect(card(update("updated", { told: true }), { version: "0.5.0" })).toMatchObject({ title: "Slipcast 0.5.0", help: "Es la última que hay. Se comprobó hoy a las 10:20." });
    const back = update("rolled_back", { told: true });
    expect([card(back).title, orders(back)]).toEqual(["La versión 0.5.0 no funcionó en este PC", ["check"]]);
    expect(card({ ...back, problem: "failed" }).title).toBe("La versión 0.5.0 no funcionó en este PC");
    expect(card({ ...back, problem: "offline" }).title, "buscó otra y no se pudo").toBe("No se pudo buscar");
    expect(card(update("checking"))).toMatchObject({ title: "Slipcast 0.4.0", help: "Buscando una versión nueva.", actions: [["Buscar ahora", "check"]] });
  });
});

describe("en inglés", () => {
  afterEach(() => speak("es"));
  const news = ["Conecta más rápido fuera de casa.", "Otra cosa."], news_en = ["Connects faster away from home.", "Something else."];
  const whole = (extra: Partial<UpdateState>) => updateCard(update("available", { news, ...extra }), false, pc(), now, true);

  it("cuenta lo que trae en ese idioma", () => {
    expect(whole({ news_en }).news, "en español, lo suyo").toEqual(news);
    speak("en");
    expect(whole({ news_en })).toMatchObject({ title: "Slipcast 0.5.0 is ready", news: news_en, actions: [["Update", "install"]] });
    expect(card(update("available", { news, news_en })).help).toBe("Connects faster away from home. It takes a few seconds, and your devices stay paired.");
  });

  it("y si solo lo trae en español, no lo mezcla", () => {
    speak("en");
    expect(whole({}).news).toEqual([]);
    expect(card(update("available", { news })).help).toBe("It takes a few seconds, and your devices stay paired.");
  });

  it("concuerda con cuántos celulares faltan y con cuándo se comprobó", () => {
    speak("en");
    const help = (...devices: DeviceView[]) => card(update("updated"), { version: "0.5.0", devices }).help;
    expect(help(phone("moto g(60)", "0.4.0"))).toBe("You now have 0.5.0. “moto g(60)” doesn't have it yet: open Slipcast on it and tap Update.");
    expect(help(phone("A", "0.4.0"), phone("B", "0.4.2"))).toContain("“A” and “B” don't have it yet: open Slipcast on them and tap Update.");
    const checked = (ms: number) => card(update("up_to_date", { checked_at_ms: ms })).help;
    expect(checked(at(2026, 11, 22, 1, 5))).toBe("This is the latest version. Checked today at 1:05\u00a0AM.");
    expect(checked(at(2026, 11, 21, 21, 5))).toContain("Checked yesterday at 9:05\u00a0PM.");
    expect(checked(at(2026, 2, 3, 9, 5))).toContain("Checked on March 3.");
  });
});

it("en el inicio solo sale lo que es noticia", () => {
  const settings = (extra: Partial<Settings> = {}): Settings => ({ ...full.settings, notify_updates: true, ...extra });
  const news = (state: UpdateState, extra?: Partial<Settings>) => isNews(state, settings(extra));
  for (const step of ["unknown", "checking", "up_to_date"] as const) expect(news(update(step)), step).toBe(false);
  expect(news(update("available"))).toBe(true);
  expect(news(update("available", { told: true })), "se avisó fuera, no aquí").toBe(true);
  expect(news(update("available", { later: true })), "dijo que ahora no").toBe(false);
  expect(news(update("available"), { notify_updates: false }), "pidió que no se le avise").toBe(false);
  for (const step of [{ downloading: { done: 0, total: 9 } }, { waiting: { by: null } }, "installing"] as const) {
    expect(news(update(step, { later: true }), { notify_updates: false }), "lo pidió la persona").toBe(true);
  }
  for (const step of ["updated", "rolled_back"] as const) expect([news(update(step)), news(update(step, { told: true }))], step).toEqual([true, false]);
});
