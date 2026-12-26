import { afterEach, expect, it } from "vitest";
import { biosGuides, pieces } from "./bios";
import { speak } from "./language.svelte";

afterEach(() => speak("es"));

it.each([
  ["es", /^\*(Supr|F\d+)\*( o \*F\d+\*)?$/, /[Gg]uarda/],
  ["en", /^\*(Del|F\d+)\*( or \*F\d+\*)?$/, /[Ss]ave/],
] as const)("cada marca tiene su tecla y sus pasos, con lo que dice la pantalla en negrita (%s)", (language, key, saves) => {
  speak(language);
  for (const [board, { enter, steps }] of Object.entries(biosGuides())) {
    expect(enter, board).toMatch(key);
    expect(steps.length, board).toBeGreaterThan(2);
    for (const step of steps) {
      expect(step.endsWith("."), step).toBe(true);
      // Un asterisco suelto dejaría en negrita lo que no es.
      expect(step.split("*").length % 2, step).toBe(1);
      expect(pieces(step).map(({ text }) => text).join(""), step).toBe(step.replaceAll("*", ""));
    }
    expect(steps.at(-1), "al final se guarda").toMatch(saves);
  }
});

it("lo que se busca en el BIOS se llama igual en los dos idiomas", () => {
  const menus = () => Object.values(biosGuides()).map(({ steps }) => steps.map((step) => pieces(step).filter(({ label }) => label).map(({ text }) => text)));
  const before = menus();
  speak("en");
  expect(menus()).toEqual(before);
});

it("separa lo que va en negrita", () => {
  expect(pieces("Pulsa *F10* para salir.")).toEqual([
    { text: "Pulsa ", label: false }, { text: "F10", label: true }, { text: " para salir.", label: false },
  ]);
  expect(pieces("*Power* y ya.")).toEqual([{ text: "Power", label: true }, { text: " y ya.", label: false }]);
});
