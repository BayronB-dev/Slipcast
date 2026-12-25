import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { STAGE, type StageFace } from "./data";
import { Stage, type LinkKind, type Wish } from "./engine";

const { vertical, horizontal } = STAGE.sitios;
const AWAY: Wish = { pc: "ausente", phone: "despierto", link: "none", locked: false };
const HOME: Wish = { pc: "despierto", phone: "despierto", link: "local", locked: false };
const ASLEEP: Wish = { pc: "dormido", phone: "despierto", link: "none", locked: false };

const ready = (wish: Wish, site: typeof vertical | typeof horizontal = vertical, random = () => 0.5) => {
  const stage = new Stage(site, random);
  stage.wish(wish, true);
  return stage;
};
/** Como lo haría la pantalla, a 60 imágenes por segundo. */
const run = (stage: Stage, seconds: number) => { for (let i = 0; i < Math.round(seconds * 60); i++) stage.step(1 / 60); };
const port = (stage: Stage) => ({ x: stage.pc.x.at + STAGE.figuras.pc.puerto[0] * stage.side, y: stage.pc.y.at + STAGE.figuras.pc.puerto[1] });

/** Lo que alguien vería, sin lo que dura un instante. `loose`: para comparar con un margen. */
const seen = (stage: Stage, loose = true) => ({
  pc: [stage.pc.face, stage.pc.body], phone: [stage.phone.face, stage.phone.body], plugged: stage.plugged, lock: stage.lock.shown,
  at: [stage.pc.x, stage.pc.y, stage.pc.scale, stage.pc.squash, stage.pc.turn, stage.phone.x, stage.phone.y, stage.phone.scale, stage.plug.x, stage.plug.y, stage.life, stage.slack, stage.thick]
    .map((spring) => loose ? expect.closeTo(spring.at, 1.6) : spring.at),
});

describe("las historias", () => {
  it("al conectar, el enchufe viaja, encaja y los dos lo celebran", () => {
    const stage = ready(AWAY);
    expect([stage.plugged, stage.life.at]).toEqual([false, 0]);
    stage.wish(HOME);
    run(stage, 0.5);
    expect(stage.plugged).toBe(false);
    run(stage, 0.3);
    expect(stage.plugged).toBe(true);
    expect(stage.beads.length).toBe(5);
    expect(stage.pc.face).toBe("feliz");
    run(stage, 3);
    expect([stage.pc.face, stage.phone.face, stage.life.to]).toEqual(["despierto", "despierto", 1]);
    expect(stage.plug.x.at).toBeCloseTo(port(stage).x, 2);
  });

  it("dormirse no desenchufa: por ese cable se le despertará", () => {
    const stage = ready(HOME);
    stage.wish(ASLEEP);
    run(stage, 0.2);
    expect([stage.pc.face, stage.pc.body]).toEqual(["bosteza", ""]);
    run(stage, 1);
    expect([stage.pc.face, stage.pc.body, stage.plugged, stage.life.to]).toEqual(["dormido", "-dormido", true, 0]);
    expect(stage.zeds.length).toBeGreaterThan(0);
    run(stage, 10);
    expect(stage.zeds).toEqual([]);
  });

  it("al despertarlo, el celular insiste por el cable y el PC se despereza", () => {
    const stage = ready(ASLEEP);
    stage.wish({ ...ASLEEP, pc: "despertando" });
    run(stage, 0.4);
    expect([stage.pc.body, stage.bulges.length]).toEqual(["-dormido", 2]);
    run(stage, 0.8);
    expect(stage.pc.body).toBe("");
    run(stage, 3.6);
    expect(stage.bulges.length, "sigue llamando").toBe(1);
    stage.wish(HOME);
    run(stage, 4);
    expect(seen(stage, false)).toEqual(seen(ready(HOME)));
    expect(stage.plugged).toBe(true);
  });

  it("al reiniciar suelta el cable, da una vuelta y se vuelve a enchufar", () => {
    const stage = ready(HOME);
    stage.wish({ ...HOME, pc: "despertando", link: "none" });
    run(stage, 0.6);
    expect(stage.plugged).toBe(false);
    expect(stage.pc.turn.at).toBeGreaterThan(20);
    run(stage, 1.4);
    expect([stage.plugged, stage.pc.face, Math.round(stage.pc.turn.at)]).toEqual([true, "despertando", 0]);
  });

  it("el candado sale de su botón, se cierra y vuelve a él", () => {
    const stage = ready(HOME);
    stage.lockHome = { x: 1, y: 9, scale: 0.5 };
    stage.wish({ ...HOME, locked: true });
    expect([stage.lock.shown, stage.lock.x.at, stage.lock.y.at]).toEqual([true, 1, 9]);
    run(stage, 2);
    expect([Math.round(stage.lock.bow.at) + 0, stage.pc.face]).toEqual([0, "bloqueado"]);
    expect(stage.lock.x.at).toBeCloseTo(stage.pc.home.x, 1);
    stage.wish(HOME);
    run(stage, 0.9);
    expect(stage.lock.y.at).toBeCloseTo(9, 0);
    run(stage, 0.5);
    expect([stage.lock.shown, stage.pc.face]).toEqual([false, "despierto"]);
  });

  it("si se corta, el enchufe salta y el cable cuelga apagado", () => {
    const stage = ready(HOME);
    stage.wish({ pc: "ausente", phone: "preocupado", link: "broken", locked: false });
    run(stage, 2);
    expect([stage.plugged, stage.life.to, stage.pc.body, stage.phone.face]).toEqual([false, 0, "-ausente", "preocupado"]);
    expect(stage.plug.y.at).toBeGreaterThan(port(stage).y + 0.5);
  });

  it.each([["vertical", vertical], ["horizontal", horizontal]])("y no cae detrás del celular, en %s", (_, site) => {
    const broken: Wish = { pc: "ausente", phone: "preocupado", link: "broken", locked: false };
    const falls = ready(HOME, site), already = ready(broken, site);
    falls.wish(broken);
    run(falls, 4);
    for (const stage of [falls, already]) {
      const between = (stage.phone.x.at - stage.plug.x.at) * stage.side;
      expect(between, "medio celular y medio enchufe").toBeGreaterThan(0.84 + 0.33);
    }
  });

  it("quien no está para fiestas no celebra", () => {
    const stage = ready(AWAY, horizontal);
    stage.wish({ ...HOME, phone: "preocupado", link: "direct" });
    run(stage, 1.2);
    expect([stage.pc.face, stage.phone.face]).toEqual(["feliz", "preocupado"]);
  });

  it("al entrar, la pantalla del PC llega justo adonde se le pide, y al salir vuelve", () => {
    const stage = ready(HOME), width = 6.65, scale = width / STAGE.figuras.pc.pantalla[0];
    stage.enter("pc", { x: width / 2, y: 6 - STAGE.figuras.pc.pantalla[3] * scale, scale });
    run(stage, 2);
    const screen = stage.screen("pc");
    expect([screen.x, screen.width, screen.y + screen.height / 2].map((v) => Math.round(v * 20) / 20 + 0)).toEqual([0, width, 6]);
    stage.leave();
    run(stage, 3);
    expect(seen(stage, false)).toEqual(seen(ready(HOME)));
  });

  it.each([["de pie", 6, 13.6], ["tumbada", 16, 7]])("y la del celular toma la forma de la imagen, %s, en 350 ms y sin pasarse", (_, wide, high) => {
    const stage = ready(HOME, horizontal), [width, height] = STAGE.figuras.celular.pantalla;
    const across = wide / width, tall = high / height, scale = (across + tall) / 2;
    stage.enter("phone", { x: 5, y: 3, scale, squash: tall / scale });
    let widest = 0;
    for (let i = 0; i < 60; i++) {
      stage.step(1 / 60);
      if (i === 21) expect(stage.phone.scale.at, "ya ha llegado").toBeGreaterThanOrEqual(scale);
      widest = Math.max(widest, stage.screen("phone").width);
    }
    const screen = stage.screen("phone");
    expect([screen.width, screen.height, screen.x + screen.width / 2, screen.y + screen.height / 2].map((v) => Math.round(v * 100) / 100)).toEqual([wide, high, 5, 3]);
    expect(widest).toBeLessThan(wide * 1.004);
  });
});

describe("de una vista a otra", () => {
  /** Donde se ve cada cosa, en píxeles, con el origen de la escena en `x`, `y` y `u` píxeles por unidad. */
  const at = (stage: Stage, x: number, y: number, u: number) => [stage.pc, stage.phone].flatMap((f) => [x + f.x.at * u, y + f.y.at * u, f.scale.at * u])
    .concat(x + stage.plug.x.at * u, y + stage.plug.y.at * u, stage.knots.flatMap((k) => [x + k.x * u, y + k.y * u]));

  it("en otro sitio y a otro tamaño, todo sigue donde se veía y desde ahí va a su casa", () => {
    const old = ready(HOME, horizontal), next = new Stage(vertical, () => 0.5, { ...AWAY, pc: "despierto", link: "searching" });
    old.wish({ ...HOME, phone: "preocupado" });
    run(old, 0.1);
    const before = at(old, 35, 14, 71);
    next.carry(old, { x: (35 - 235) / 54, y: (14 - 200) / 54, k: 71 / 54 });
    at(next, 235, 200, 54).forEach((value, i) => expect(value).toBeCloseTo(before[i]!, 6));
    expect([next.phone.face, next.pc.own]).toEqual(["despierto", 71 / 54]);
    run(next, 4);
    expect([next.pc.x.at, next.phone.x.at, next.phone.y.at].map((v) => Math.round(v * 100) / 100)).toEqual([vertical.pc[0], ...vertical.celular]);
    expect([next.pc.scale.at, next.pc.own, next.plugged].map((v) => typeof v === "number" ? Math.round(v * 100) / 100 : v)).toEqual([1, 1, false]);
  });

  it("si se sigue en el mismo sitio, solo cambia desde dónde", () => {
    const stage = ready(HOME, horizontal), before = at(stage, 0, 0, 60);
    stage.carry(stage, { x: -2, y: 1, k: 60 / 50 });
    at(stage, 100, -50, 50).forEach((value, i) => expect(value).toBeCloseTo(before[i]!, 6));
    run(stage, 4);
    expect(seen(stage, false)).toEqual(seen(ready(HOME, horizontal)));
  });

  it("al volver, la pantalla que era la imagen encoge hasta su sitio, y a mitad se puede cambiar de idea", () => {
    const stage = ready(HOME, horizontal), pose = { x: 5, y: 3, scale: 5, squash: 1.1 };
    stage.comeBack("phone", pose);
    expect([stage.phone.x.at, stage.phone.y.at, stage.phone.scale.at, stage.phone.squash.at]).toEqual([5, 3, 5, 1.1]);
    let last = 5;
    for (let i = 0; i < 24; i++) {
      stage.step(1 / 60);
      if (last > 1.02) expect(stage.phone.scale.at).toBeLessThan(last);
      last = stage.phone.scale.at;
    }
    expect(stage.phone.scale.at).toBeCloseTo(1, 1);
    stage.enter("phone", pose);
    run(stage, 0.1);
    const halfway = stage.phone.scale.at;
    stage.comeBack("phone");
    expect(stage.phone.scale.at, "sin saltar a ningún sitio").toBe(halfway);
    run(stage, 4);
    expect(seen(stage, false)).toEqual(seen(ready(HOME, horizontal)));
  });
});

describe("el gasto", () => {
  it("sin novedades se queda quieta, y solo despierta para parpadear", () => {
    const stage = ready(AWAY);
    stage.wish(HOME);
    run(stage, 7);
    expect(stage.rest).toBeGreaterThan(0);
    stage.calm = true;
    expect(stage.rest).toBe(Infinity);
    stage.calm = false;
    expect(stage.rest).toBeLessThan(5);
  });

  it("buscar se mueve sin parar, salvo que nadie mire", () => {
    const stage = ready(AWAY);
    stage.wish({ ...AWAY, link: "searching" });
    run(stage, 20);
    expect(stage.rest).toBe(0);
    stage.calm = true;
    run(stage, 6);
    expect(stage.rest).toBe(Infinity);
  });

  it("lo que se ahorra durmiendo no cambia lo que se ve", () => {
    const stage = ready(HOME), awake = ready(HOME);
    stage.skip(stage.rest);
    stage.step(1 / 60);
    run(awake, awake.rest + 1 / 60);
    expect([stage.pc.blink, awake.pc.blink]).toEqual([0.12, 0.12]);
  });
});

it("da igual por dónde pase ni cuándo se le interrumpa: siempre acaba bien", () => {
  let seed = 7;
  const random = () => ((seed = (seed * 48271) % 2147483647) / 2147483647);
  const pick = <T,>(all: readonly T[]) => all[Math.floor(random() * all.length)]!;
  const faces: StageFace[] = ["despierto", "feliz", "dormido", "despertando", "ausente", "preocupado"];
  const links: LinkKind[] = ["none", "searching", "local", "direct", "relay", "broken"];
  for (let round = 0; round < 60; round++) {
    const site = pick([vertical, horizontal]), stage = ready(AWAY, site, random);
    let wish = AWAY;
    for (let i = 0; i < 9; i++) {
      wish = { pc: pick(faces), phone: pick(["despierto", "feliz", "ausente", "preocupado"] as const), link: pick(links), locked: random() < 0.3 };
      if (wish.pc === "dormido") wish.locked = false;
      if (random() < 0.3) stage.lockHome = random() < 0.5 ? null : { x: 1, y: 8, scale: 0.4 };
      if (random() < 0.2) stage.look({ x: random() * 6, y: random() * 6 });
      stage.wish(wish);
      run(stage, random() * 1.6);
      for (const knot of stage.knots) expect(Math.abs(knot.x) + Math.abs(knot.y)).toBeLessThan(40);
    }
    stage.look(null);
    stage.calm = true;
    run(stage, 9);
    const settled = ready(wish, site);
    if (wish.link === "searching") { settled.calm = true; run(settled, 6); }
    expect(seen(stage, false), JSON.stringify(wish)).toEqual(seen(settled));
    expect(stage.rest).toBe(Infinity);
  }
});

/** Las mismas historias, con los mismos números, las comprueba la app del celular. */
it("coincide con lo que comprueba el celular", () => {
  const file = "../design/escena.pruebas.json";
  const stories: Record<string, { site: "vertical" | "horizontal"; from: Wish; to: Wish; at: number[] }> = {
    conectar: { site: "vertical", from: AWAY, to: HOME, at: [0.3, 0.7, 1.2, 4] },
    dormir: { site: "vertical", from: HOME, to: ASLEEP, at: [0.3, 0.8, 2, 11] },
    despertar: { site: "vertical", from: ASLEEP, to: { ...ASLEEP, pc: "despertando" }, at: [0.4, 1.1, 2.5] },
    amanecer: { site: "vertical", from: { ...ASLEEP, pc: "despertando" }, to: HOME, at: [0.2, 0.6, 3] },
    reiniciar: { site: "vertical", from: HOME, to: { ...HOME, pc: "despertando", link: "none" }, at: [0.4, 1, 1.8, 4] },
    bloquear: { site: "vertical", from: HOME, to: { ...HOME, locked: true }, at: [0.2, 0.6, 2] },
    desbloquear: { site: "vertical", from: { ...HOME, locked: true }, to: HOME, at: [0.2, 0.7, 2] },
    cortar: { site: "vertical", from: HOME, to: { pc: "ausente", phone: "preocupado", link: "broken", locked: false }, at: [0.2, 0.8, 4] },
    buscar: { site: "vertical", from: AWAY, to: { ...AWAY, link: "searching" }, at: [0.6, 1.2, 2.4] },
    directo: { site: "horizontal", from: AWAY, to: { ...HOME, link: "direct" }, at: [0.3, 0.7, 4] },
    rele: { site: "horizontal", from: { ...HOME, link: "direct" }, to: { ...HOME, link: "relay" }, at: [0.5, 3] },
  };
  const round = (v: number) => Math.round(v * 1000) / 1000 + 0;
  const told = Object.fromEntries(Object.entries(stories).map(([name, story]) => {
    const stage = ready(story.from, STAGE.sitios[story.site]);
    stage.wish(story.to);
    let gone = 0;
    const seen = story.at.map((at) => {
      run(stage, at - gone);
      gone = at;
      const figure = (f: Stage["pc"]) => ({ cara: f.face, cuerpo: f.body, x: round(f.x.at), y: round(f.y.at), aplasta: round(f.squash.at), giro: round(f.turn.at), funde: round(f.fade) });
      const middle = stage.knots[11]!;
      return {
        t: at, pc: figure(stage.pc), celular: figure(stage.phone), enchufe: [round(stage.plug.x.at), round(stage.plug.y.at)], puesto: stage.plugged,
        vida: round(stage.life.at), holgura: round(stage.slack.at), grosor: round(stage.thick.at), nudo: [round(middle.x), round(middle.y)],
        bultos: stage.bulges.map((b) => round(b.at)), cuentas: stage.beads.length, zetas: stage.zeds.length,
        candado: stage.lock.shown ? [stage.lock.x, stage.lock.y, stage.lock.scale, stage.lock.bow].map((s) => round(s.at)) : null,
      };
    });
    return [name, { sitio: story.site, de: story.from, a: story.to, momentos: seen }];
  }));
  const text = JSON.stringify(told, null, 1) + "\n";
  if (process.env.ESCRIBIR_PRUEBAS || !existsSync(file)) writeFileSync(file, text);
  expect(readFileSync(file, "utf8").replaceAll("\r\n", "\n")).toBe(text);
});
