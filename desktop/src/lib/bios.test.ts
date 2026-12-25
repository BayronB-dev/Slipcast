import { expect, it } from "vitest";
import { BIOS, pieces } from "./bios";

it("cada marca tiene su tecla y sus pasos, con lo que dice la pantalla en negrita", () => {
  for (const [board, { enter, steps }] of Object.entries(BIOS)) {
    expect(enter, board).toMatch(/^\*(Supr|F\d+)\*( o \*F\d+\*)?$/);
    expect(steps.length, board).toBeGreaterThan(2);
    for (const step of steps) {
      expect(step.endsWith("."), step).toBe(true);
      // Un asterisco suelto dejaría en negrita lo que no es.
      expect(step.split("*").length % 2, step).toBe(1);
      expect(pieces(step).map(({ text }) => text).join(""), step).toBe(step.replaceAll("*", ""));
    }
    expect(steps.at(-1), "al final se guarda").toMatch(/[Gg]uarda/);
  }
});

it("separa lo que va en negrita", () => {
  expect(pieces("Pulsa *F10* para salir.")).toEqual([
    { text: "Pulsa ", label: false }, { text: "F10", label: true }, { text: " para salir.", label: false },
  ]);
  expect(pieces("*Power* y ya.")).toEqual([{ text: "Power", label: true }, { text: " y ya.", label: false }]);
});
