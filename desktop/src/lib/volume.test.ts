import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { keep, louder, loudness, quieter, recall, toggled, type Volume } from "./volume";

const FULL = { on: true, volume: 100 };
let kept: Map<string, string>;

beforeEach(() => {
  kept = new Map();
  vi.stubGlobal("localStorage", { getItem: (key: string) => kept.get(key) ?? null, setItem: (key: string, value: string) => kept.set(key, value) });
});
afterEach(() => vi.unstubAllGlobals());

test("baja hasta el silencio, y al subir vuelve por donde iba", () => {
  let now: Volume = FULL;
  const seen = [];
  for (let i = 0; i < 12; i++) {
    now = quieter(now);
    seen.push(now.on ? now.volume : "silencio");
  }
  expect(seen).toEqual([90, 80, 70, 60, 50, 40, 30, 20, 10, "silencio", "silencio", "silencio"]);
  expect(louder(now)).toEqual({ on: true, volume: 10 });
  expect(louder(FULL)).toEqual(FULL);
});

test("silenciar no olvida el volumen", () => {
  const muted = toggled({ on: true, volume: 40 });
  expect(muted).toEqual({ on: false, volume: 40 });
  expect([loudness(muted), loudness(toggled(muted))]).toEqual([0, 40]);
  expect(toggled(muted)).toEqual({ on: true, volume: 40 });
  expect(louder(muted)).toEqual({ on: true, volume: 40 });
});

test("se recuerda de una vez a otra", () => {
  expect(recall()).toEqual(FULL);
  keep({ on: false, volume: 30 });
  expect(recall()).toEqual({ on: false, volume: 30 });
});

test("lo que no se entiende, o no se deja leer, es como la primera vez", () => {
  for (const bad of ["", "null", "7", "{}", '{"on":1,"volume":50}', '{"on":true,"volume":0}', '{"on":true,"volume":400}']) {
    kept.set("sonido", bad);
    expect(recall()).toEqual(FULL);
  }
  const refuse = () => {
    throw new Error("no se puede");
  };
  vi.stubGlobal("localStorage", { getItem: refuse, setItem: refuse });
  expect(recall()).toEqual(FULL);
  expect(() => keep(FULL)).not.toThrow();
});
