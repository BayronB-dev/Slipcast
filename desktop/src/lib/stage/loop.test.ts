import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { STAGE } from "./data";
import { Stage, type Wish } from "./engine";
import { Loop } from "./loop";

const HOME: Wish = { pc: "despierto", phone: "despierto", link: "local", locked: false };

/** Una pantalla de mentira: avisa a cada refresco, como el navegador. */
let refresh = 1000 / 60;
let pending = new Map<number, FrameRequestCallback>();
let last = 0;

beforeEach(() => {
  vi.useFakeTimers();
  [pending, last, refresh] = [new Map(), 0, 1000 / 60];
  vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => (pending.set(++last, run), last));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => pending.delete(id));
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** Deja pasar el tiempo, refresco a refresco. */
function live(seconds: number) {
  const until = performance.now() + seconds * 1000;
  while (performance.now() + refresh <= until) {
    vi.advanceTimersByTime(refresh);
    const now = performance.now(), due = [...pending.values()];
    pending.clear();
    due.forEach((run) => run(now));
  }
}

function open(wish: Wish) {
  const engine = new Stage(STAGE.sitios.horizontal, () => 0.5), loop = new Loop(engine);
  engine.wish(wish, true);
  const paint = vi.fn();
  loop.show(paint);
  live(1);
  paint.mockClear();
  return { engine, loop, paint };
}

describe("el reloj de la escena", () => {
  it("en reposo solo dibuja los parpadeos, y sin nadie mirando, nada", () => {
    const { engine, loop, paint } = open(HOME);
    live(60);
    // Uno cada 3,6 s, y cada uno son dos dibujos: cerrar y abrir.
    expect(paint.mock.calls.length).toBeGreaterThan(24);
    expect(paint.mock.calls.length).toBeLessThan(40);

    loop.tell(() => (engine.calm = true));
    live(1);
    paint.mockClear();
    live(600);
    expect(paint).not.toHaveBeenCalled();
    expect(pending.size, "ni pide refrescos").toBe(0);
  });

  it.each([[59.94, 59], [60.1, 59], [75, 50], [100, 49], [120, 59], [144, 48], [165, 54], [240, 59]])("con un monitor de %s Hz va fluida sin pasar de 60", (hz, least) => {
    refresh = 1000 / hz;
    const { engine, paint } = open({ ...HOME, link: "searching" });
    live(10);
    expect(engine.rest).toBe(0);
    expect(paint.mock.calls.length / 10).toBeGreaterThan(least);
    expect(paint.mock.calls.length / 10).toBeLessThan(60.5);
  });

  it("lo que dura una historia no depende del monitor, y al terminar se duerme", () => {
    for (const hz of [60, 75, 144, 165]) {
      refresh = 1000 / hz;
      const { engine, loop, paint } = open({ ...HOME, link: "none" });
      live(9);
      loop.tell(() => engine.wish(HOME));
      live(0.5);
      expect(engine.plugged, `${hz} Hz`).toBe(false);
      live(0.25);
      expect(engine.plugged, `${hz} Hz`).toBe(true);
      live(4);
      paint.mockClear();
      live(36);
      // Diez parpadeos, y nada más: la cuerda no vuelve a ponerse a dibujar para terminar de asentarse.
      expect(paint.mock.calls.length, `${hz} Hz`).toBeLessThan(23);
      loop.hide(paint);
    }
  });

  it("lo que tarda en volver a verse no cuenta, y un atasco no la acelera", () => {
    const { engine, loop, paint } = open({ ...HOME, link: "none" });
    loop.hide(paint);
    live(3600);
    loop.show(paint);
    loop.tell(() => engine.wish(HOME));
    live(0.3);
    vi.advanceTimersByTime(5000);
    live(0.05);
    expect(engine.plugged, "sigue de camino").toBe(false);
    live(1);
    expect(engine.plugged).toBe(true);
  });

  it("al pasar de una vista a otra manda la última", () => {
    const { loop, paint } = open({ ...HOME, link: "searching" });
    const next = vi.fn();
    loop.show(next);
    loop.hide(paint);
    paint.mockClear();
    live(1);
    expect(paint).not.toHaveBeenCalled();
    expect(next.mock.calls.length).toBeGreaterThan(50);
  });
});
