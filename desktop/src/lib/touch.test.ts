import { describe, expect, it } from "vitest";
import { TouchMapper, toPoint, toWheel } from "./touch";

const area = { left: 100, top: 50, width: 400, height: 800 };

describe("posición sobre la imagen", () => {
  it("cubre de esquina a esquina", () => {
    expect(toPoint(100, 50, area)).toEqual({ x: 0, y: 0 });
    expect(toPoint(500, 850, area)).toEqual({ x: 65535, y: 65535 });
    expect(toPoint(300, 250, area)).toEqual({ x: 32768, y: 16384 });
  });

  it("fuera de la imagen se queda en el borde", () => {
    expect(toPoint(-900, 9000, area)).toEqual({ x: 0, y: 65535 });
  });

  it("una imagen sin tamaño no produce valores imposibles", () => {
    expect(toPoint(100, 50, { ...area, width: 0, height: 0 })).toEqual({ x: 0, y: 0 });
  });
});

describe("ratón a toques", () => {
  const a = { x: 100, y: 200 };
  const b = { x: 300, y: 400 };

  it("el botón izquierdo es un dedo", () => {
    const mapper = new TouchMapper();
    expect(mapper.press(0, a, false)).toEqual([{ Touch: { id: 0, phase: "down", pos: a } }]);
    expect(mapper.touching).toBe(true);
    expect(mapper.move(b)).toEqual([{ id: 0, pos: b }]);
    expect(mapper.release(0, b)).toEqual([{ Touch: { id: 0, phase: "up", pos: b } }]);
    expect(mapper.touching).toBe(false);
  });

  it("derecho es Atrás y central es Inicio, sin apoyar ningún dedo", () => {
    const mapper = new TouchMapper();
    expect(mapper.press(2, a, false)).toEqual([{ Global: "back" }]);
    expect(mapper.press(1, a, false)).toEqual([{ Global: "home" }]);
    expect(mapper.touching).toBe(false);
    expect(mapper.release(2, a)).toEqual([]);
  });

  it("con Ctrl pellizca con dos dedos simétricos respecto al centro", () => {
    const mapper = new TouchMapper();
    expect(mapper.press(0, a, true)).toEqual([
      { Touch: { id: 0, phase: "down", pos: a } },
      { Touch: { id: 1, phase: "down", pos: { x: 65435, y: 65335 } } },
    ]);
    expect(mapper.move(b)).toEqual([
      { id: 0, pos: b },
      { id: 1, pos: { x: 65235, y: 65135 } },
    ]);
    // Aunque se suelte antes Ctrl, el gesto termina con los dos dedos.
    expect(mapper.release(0, b)).toHaveLength(2);
  });

  it("tras un pellizco, el siguiente toque es de un dedo", () => {
    const mapper = new TouchMapper();
    mapper.press(0, a, true);
    mapper.release(0, a);
    expect(mapper.press(0, a, false)).toHaveLength(1);
  });

  it("una segunda pulsación sin soltar no apoya otro dedo", () => {
    const mapper = new TouchMapper();
    mapper.press(0, a, false);
    expect(mapper.press(0, b, false)).toEqual([]);
  });

  it("al perder el ratón suelta todo una sola vez", () => {
    const mapper = new TouchMapper();
    expect(mapper.cancel()).toEqual([]);
    mapper.press(0, a, true);
    expect(mapper.cancel()).toEqual(["ReleaseAll"]);
    expect(mapper.cancel()).toEqual([]);
    expect(mapper.release(0, a)).toEqual([]);
  });

  it("sin dedos apoyados informa dónde está el ratón", () => {
    expect(new TouchMapper().move(a)).toEqual([{ id: 0, pos: a }]);
  });
});

describe("rueda", () => {
  it("una muesca son 120 y hacia abajo es negativa", () => {
    expect(toWheel({ deltaX: 0, deltaY: 100, deltaMode: 0 })).toEqual([{ Wheel: { dx: 0, dy: -120 } }]);
    expect(toWheel({ deltaX: 0, deltaY: -3, deltaMode: 1 })).toEqual([{ Wheel: { dx: 0, dy: 120 } }]);
    expect(toWheel({ deltaX: 50, deltaY: 0, deltaMode: 0 })).toEqual([{ Wheel: { dx: 60, dy: 0 } }]);
  });

  it("un movimiento inapreciable no se envía", () => {
    expect(toWheel({ deltaX: 0, deltaY: 0.1, deltaMode: 0 })).toEqual([]);
  });

  it("no desborda", () => {
    expect(toWheel({ deltaX: 1e9, deltaY: 1e9, deltaMode: 0 })).toEqual([{ Wheel: { dx: 32767, dy: -32768 } }]);
  });
});
