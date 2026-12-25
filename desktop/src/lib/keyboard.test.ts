import { describe, expect, it } from "vitest";
import { KeyboardMapper, type KeyPress } from "./keyboard";

const press = (key: string, code: string, extra: Partial<KeyPress> = {}): KeyPress => ({
  key, code, ctrl: false, shift: false, alt: false, meta: false, altGraph: false, composing: false, ...extra,
});
const down = (code: number) => ({ Key: { code, down: true } });
const up = (code: number) => ({ Key: { code, down: false } });

describe("lo que se escribe sigue su curso como texto", () => {
  it.each([
    ["a", "KeyA", {}],
    ["Ñ", "Semicolon", { shift: true }],
    [" ", "Space", {}],
    ["Dead", "Quote", {}],
    ["á", "KeyA", {}],
    ["5", "Numpad5", {}],
    // Windows informa AltGr como Ctrl+Alt.
    ["@", "Digit2", { ctrl: true, alt: true, altGraph: true }],
    ["€", "KeyE", { ctrl: true, alt: true, altGraph: true }],
    ["Process", "KeyA", { composing: true }],
    ["Enter", "Enter", { composing: true }],
    ["Unidentified", "", {}],
  ] as const)("%s", (key, code, extra) => {
    const mapper = new KeyboardMapper();
    expect(mapper.down(press(key, code, extra))).toBeNull();
    expect(mapper.up(press(key, code))).toEqual([]);
  });

  it("pegar también: el texto llega por la página", () => {
    expect(new KeyboardMapper().down(press("v", "KeyV", { ctrl: true }))).toBeNull();
    expect(new KeyboardMapper().down(press("Insert", "Insert", { shift: true }))).toBeNull();
  });
});

describe("teclas sin letra", () => {
  it.each([
    ["Enter", 0x1c], ["Backspace", 0x0e], ["Tab", 0x0f], ["Escape", 0x01], ["Delete", 0xe053],
    ["ArrowLeft", 0xe04b], ["Home", 0xe047], ["F5", 0x3f], ["F12", 0x58],
  ])("%s", (name, code) => {
    const mapper = new KeyboardMapper();
    expect(mapper.down(press(name, name))).toEqual([down(code)]);
    expect(mapper.up(press(name, name))).toEqual([up(code)]);
    expect(mapper.up(press(name, name)), "soltar dos veces").toEqual([]);
  });

  it("las flechas del teclado numérico son las mismas", () => {
    expect(new KeyboardMapper().down(press("ArrowUp", "Numpad8"))).toEqual([down(0xe048)]);
  });

  it("mantener pulsada recuerda y no vuelve a pulsar", () => {
    const mapper = new KeyboardMapper();
    expect(mapper.repeat()).toEqual([]);
    mapper.down(press("Backspace", "Backspace"));
    expect(mapper.down(press("Backspace", "Backspace")), "repetición de Windows").toEqual([]);
    expect(mapper.repeat()).toEqual([down(0x0e)]);
    mapper.up(press("Backspace", "Backspace"));
    expect(mapper.repeat()).toEqual([]);
  });
});

describe("atajos", () => {
  it("Ctrl solo se envía cuando acompaña a otra tecla", () => {
    const mapper = new KeyboardMapper();
    expect(mapper.down(press("Control", "ControlLeft", { ctrl: true }))).toEqual([]);
    expect(mapper.down(press("c", "KeyC", { ctrl: true }))).toEqual([down(0x1d), down(0x2e)]);
    expect(mapper.repeat()).toEqual([down(0x1d), down(0x2e)]);
    expect(mapper.up(press("c", "KeyC", { ctrl: true }))).toEqual([up(0x2e)]);
    expect(mapper.repeat(), "sin recordarlo, el celular lo daría por suelto").toEqual([down(0x1d)]);
    expect(mapper.down(press("x", "KeyX", { ctrl: true })), "sigue pulsado").toEqual([down(0x2d)]);
    expect(mapper.up(press("x", "KeyX", { ctrl: true }))).toEqual([up(0x2d)]);
    expect(mapper.up(press("Control", "ControlLeft"))).toEqual([up(0x1d)]);
    expect(mapper.cancel(), "no queda nada").toEqual([]);
  });

  it("soltar Ctrl antes que la letra suelta ambas", () => {
    const mapper = new KeyboardMapper();
    mapper.down(press("a", "KeyA", { ctrl: true }));
    expect(mapper.up(press("Control", "ControlLeft"))).toEqual([up(0x1d)]);
    expect(mapper.up(press("a", "KeyA"))).toEqual([up(0x1e)]);
  });

  it("Mayús con flechas selecciona", () => {
    const mapper = new KeyboardMapper();
    expect(mapper.down(press("Shift", "ShiftLeft", { shift: true }))).toEqual([]);
    expect(mapper.down(press("ArrowRight", "ArrowRight", { shift: true }))).toEqual([down(0x2a), down(0xe04d)]);
  });

  it("la letra manda sobre su posición en el teclado", () => {
    // Teclado alemán: la Z está donde el estadounidense tiene la Y.
    expect(new KeyboardMapper().down(press("z", "KeyY", { ctrl: true }))).toEqual([down(0x1d), down(0x2c)]);
    // Con un alfabeto sin letras latinas, vale la posición.
    expect(new KeyboardMapper().down(press("с", "KeyC", { ctrl: true }))).toEqual([down(0x1d), down(0x2e)]);
  });

  it("si se perdió el aviso de soltar Ctrl, se corrige con la siguiente tecla", () => {
    const mapper = new KeyboardMapper();
    mapper.down(press("a", "KeyA", { ctrl: true }));
    mapper.up(press("a", "KeyA", { ctrl: true }));
    expect(mapper.down(press("Enter", "Enter"))).toEqual([up(0x1d), down(0x1c)]);
  });

  it("Alt+F4 y el menú de la ventana son de Windows", () => {
    expect(new KeyboardMapper().down(press("F4", "F4", { alt: true }))).toBeNull();
    expect(new KeyboardMapper().down(press(" ", "Space", { alt: true }))).toBeNull();
    expect(new KeyboardMapper().down(press("F4", "F4"))).toEqual([down(0x3e)]);
  });
});

it("al perder el foco suelta todo una sola vez", () => {
  const mapper = new KeyboardMapper();
  expect(mapper.cancel()).toEqual([]);
  mapper.down(press("ArrowDown", "ArrowDown", { shift: true }));
  expect(mapper.cancel()).toEqual(["ReleaseAll"]);
  expect(mapper.cancel()).toEqual([]);
  expect(mapper.up(press("ArrowDown", "ArrowDown"))).toEqual([]);
});
