import type { InputEvent } from "./contract";

/** Cada cuánto recordar que una tecla sigue pulsada. Quien la recibe la suelta si no oye nada. */
export const REPEAT_MS = 150;

const CTRL = 0x1d;
const SHIFT = 0x2a;
const ALT = 0x38;

/** Scancodes del juego 1; las teclas extendidas llevan 0xE0 delante. */
const NAMED: Record<string, number> = {
  Escape: 0x01, Backspace: 0x0e, Tab: 0x0f, Enter: 0x1c, " ": 0x39,
  F1: 0x3b, F2: 0x3c, F3: 0x3d, F4: 0x3e, F5: 0x3f, F6: 0x40,
  F7: 0x41, F8: 0x42, F9: 0x43, F10: 0x44, F11: 0x57, F12: 0x58,
  Home: 0xe047, ArrowUp: 0xe048, PageUp: 0xe049, ArrowLeft: 0xe04b, ArrowRight: 0xe04d,
  End: 0xe04f, ArrowDown: 0xe050, PageDown: 0xe051, Insert: 0xe052, Delete: 0xe053, ContextMenu: 0xe05d,
};
const LETTERS: Record<string, number> = {
  a: 0x1e, b: 0x30, c: 0x2e, d: 0x20, e: 0x12, f: 0x21, g: 0x22, h: 0x23, i: 0x17, j: 0x24, k: 0x25, l: 0x26, m: 0x32,
  n: 0x31, o: 0x18, p: 0x19, q: 0x10, r: 0x13, s: 0x1f, t: 0x14, u: 0x16, v: 0x2f, w: 0x11, x: 0x2d, y: 0x15, z: 0x2c,
};
const PHYSICAL: Record<string, number> = {
  Digit1: 0x02, Digit2: 0x03, Digit3: 0x04, Digit4: 0x05, Digit5: 0x06, Digit6: 0x07, Digit7: 0x08, Digit8: 0x09,
  Digit9: 0x0a, Digit0: 0x0b, Minus: 0x0c, Equal: 0x0d, BracketLeft: 0x1a, BracketRight: 0x1b, Semicolon: 0x27,
  Quote: 0x28, Backquote: 0x29, Backslash: 0x2b, Comma: 0x33, Period: 0x34, Slash: 0x35, IntlBackslash: 0x56,
};
const MODIFIERS = new Set(["Control", "Shift", "Alt", "AltGraph", "Meta", "OS"]);

export interface KeyPress {
  key: string;
  code: string;
  ctrl: boolean;
  shift: boolean;
  alt: boolean;
  meta: boolean;
  altGraph: boolean;
  /** La tecla forma parte de una composición (tildes, emojis, idiomas asiáticos). */
  composing: boolean;
}

export function readKey(event: KeyboardEvent): KeyPress {
  return {
    key: event.key,
    code: event.code,
    ctrl: event.ctrlKey,
    shift: event.shiftKey,
    alt: event.altKey,
    meta: event.metaKey,
    altGraph: event.getModifierState("AltGraph"),
    composing: event.isComposing || event.keyCode === 229,
  };
}

/**
 * Separa lo que se escribe de lo que se ordena. Lo que produce texto sigue su curso en la
 * página, que ya resuelve la distribución, las teclas muertas y las composiciones, y se
 * envía como texto. Solo los atajos y las teclas sin letra viajan como teclas.
 */
export class KeyboardMapper {
  /** Teclas pulsadas en el celular, por su código físico en este teclado. */
  private held = new Map<string, number>();
  /** Modificadores pulsados en el celular. Solo se envían cuando acompañan a una tecla. */
  private modifiers = new Set<number>();

  /** Lo que hay que enviar, o `null` si la tecla debe seguir su curso en la página. */
  down(press: KeyPress): InputEvent[] | null {
    if (press.composing) return null;
    if (MODIFIERS.has(press.key)) return [];
    // Windows pega con ambas; el texto pegado llega como si se hubiera escrito.
    if (isPaste(press) || isForWindows(press)) return null;
    const command = (press.ctrl || press.alt || press.meta) && !press.altGraph;
    if (!command && !(press.key in NAMED && press.key !== " ")) return null;
    const code = scancode(press);
    if (code === undefined) return command ? [] : null;
    if (this.held.has(press.code)) return [];
    this.held.set(press.code, code);
    return [...this.syncModifiers(press), key(code, true)];
  }

  up(press: KeyPress): InputEvent[] {
    const out: InputEvent[] = [];
    const code = this.held.get(press.code);
    if (code !== undefined) {
      this.held.delete(press.code);
      out.push(key(code, false));
    }
    for (const modifier of [...this.modifiers]) if (!isDown(modifier, press)) out.push(this.releaseModifier(modifier));
    return out;
  }

  /** Lo que sigue pulsado, modificadores incluidos. Hay que enviarlo cada `REPEAT_MS`. */
  repeat(): InputEvent[] {
    return [...this.modifiers, ...this.held.values()].map((code) => key(code, true));
  }

  /** Se perdió el teclado: nada debe quedar pulsado. */
  cancel(): InputEvent[] {
    if (!this.held.size && !this.modifiers.size) return [];
    this.held.clear();
    this.modifiers.clear();
    return ["ReleaseAll"];
  }

  private syncModifiers(press: KeyPress): InputEvent[] {
    const out: InputEvent[] = [];
    for (const modifier of [CTRL, SHIFT, ALT]) {
      if (isDown(modifier, press) === this.modifiers.has(modifier)) continue;
      if (this.modifiers.has(modifier)) out.push(this.releaseModifier(modifier));
      else {
        this.modifiers.add(modifier);
        out.push(key(modifier, true));
      }
    }
    return out;
  }

  private releaseModifier(modifier: number): InputEvent {
    this.modifiers.delete(modifier);
    return key(modifier, false);
  }
}

function key(code: number, down: boolean): InputEvent {
  return { Key: { code, down } };
}

function isDown(modifier: number, press: KeyPress): boolean {
  if (press.altGraph) return modifier === SHIFT && press.shift;
  return modifier === CTRL ? press.ctrl : modifier === SHIFT ? press.shift : press.alt;
}

/** Las letras, por lo que son: así Ctrl+Z deshace también en un teclado que la tenga en otro sitio. */
function scancode(press: KeyPress): number | undefined {
  return NAMED[press.key] ?? LETTERS[press.key.toLowerCase()] ?? PHYSICAL[press.code] ?? LETTERS[press.code.slice(3).toLowerCase()];
}

function isPaste({ key, ctrl, shift, alt }: KeyPress): boolean {
  return (ctrl && !alt && key.toLowerCase() === "v") || (shift && !ctrl && key === "Insert");
}

/** Cerrar la ventana y abrir su menú. */
function isForWindows({ key, alt, ctrl }: KeyPress): boolean {
  return alt && !ctrl && (key === "F4" || key === " ");
}
