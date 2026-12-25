import type { InputEvent, Point, TouchPoint } from "./contract";

const MAX = 65535;

export interface Area {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Posición sobre la imagen. Fuera de ella se queda en el borde. */
export function toPoint(x: number, y: number, area: Area): Point {
  const scale = (value: number, size: number) => Math.round(Math.min(1, Math.max(0, value / size)) * MAX) || 0;
  return { x: scale(x - area.left, area.width), y: scale(y - area.top, area.height) };
}

const LEFT = 0;
const MIDDLE = 1;
const RIGHT = 2;

/** Convierte el ratón en dedos: izquierdo toca, derecho es Atrás y central, Inicio. */
export class TouchMapper {
  /** Dedos apoyados: uno al tocar y dos al pellizcar. */
  private fingers: Point[] = [];
  private pinching = false;

  get touching(): boolean {
    return this.fingers.length > 0;
  }

  press(button: number, at: Point, pinch: boolean): InputEvent[] {
    if (button === RIGHT) return [{ Global: "back" }];
    if (button === MIDDLE) return [{ Global: "home" }];
    if (button !== LEFT || this.touching) return [];
    this.pinching = pinch;
    this.fingers = this.place(at);
    return this.fingers.map((pos, id) => ({ Touch: { id, phase: "down", pos } }));
  }

  /** Dónde están los dedos. Sin ninguno apoyado, dónde está el ratón: ahí actúa la rueda. */
  move(at: Point): TouchPoint[] {
    if (!this.touching) return [{ id: 0, pos: at }];
    this.fingers = this.place(at);
    return this.fingers.map((pos, id) => ({ id, pos }));
  }

  release(button: number, at: Point): InputEvent[] {
    if (button !== LEFT || !this.touching) return [];
    const up = this.place(at).map((pos, id): InputEvent => ({ Touch: { id, phase: "up", pos } }));
    this.fingers = [];
    return up;
  }

  /** Se perdió el ratón a mitad de un gesto. */
  cancel(): InputEvent[] {
    if (!this.touching) return [];
    this.fingers = [];
    return ["ReleaseAll"];
  }

  /** El segundo dedo del pellizco es el reflejo del primero respecto al centro. */
  private place(at: Point): Point[] {
    return this.pinching ? [at, { x: MAX - at.x, y: MAX - at.y }] : [at];
  }
}

/** En 1/120 de muesca, positivo hacia arriba y hacia la derecha. */
export function toWheel(event: Pick<WheelEvent, "deltaX" | "deltaY" | "deltaMode">): InputEvent[] {
  // En Chromium una muesca son 100 píxeles, 3 líneas o una página.
  const perNotch = [100, 3, 1][event.deltaMode] ?? 100;
  const units = (delta: number) => Math.max(-32768, Math.min(32767, Math.round((delta / perNotch) * 120))) || 0;
  const dx = units(event.deltaX);
  const dy = units(-event.deltaY) || 0;
  return dx || dy ? [{ Wheel: { dx, dy } }] : [];
}
