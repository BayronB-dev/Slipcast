/**
 * Lo que se lleva escrito de un número de seis cifras y lo que cambiaría la próxima tecla: de la casilla
 * `from` a la `to`, sin contar esta. Si son la misma, la cifra entra ahí.
 */
export interface Writing { digits: string; from: number; to: number }

export const LENGTH = 6;
export const EMPTY: Writing = { digits: "", from: 0, to: 0 };

/** Lo que se copia de otro sitio trae espacios, guiones o palabras: solo cuentan las cifras. */
export const digitsOf = (text: string) => text.replace(/\D/g, "");

const at = (digits: string, slot: number): Writing => ({ digits, from: slot, to: slot });

/** Escribe o pega. Un número entero ocupa el sitio de lo que hubiera. */
export function write(now: Writing, text: string): Writing {
  const added = digitsOf(text);
  if (!added) return now;
  const digits = (added.length >= LENGTH ? added : now.digits.slice(0, now.from) + added + now.digits.slice(now.to)).slice(0, LENGTH);
  // También tras corregir una de en medio: lo que falta por escribir va siempre al final.
  return at(digits, digits.length);
}

/** Quita lo elegido o, si no hay nada elegido, la cifra de antes. Con `ahead`, la de después. */
export function erase({ digits, from, to }: Writing, ahead = false): Writing {
  if (from === to) [from, to] = ahead ? [from, to + 1] : [Math.max(0, from - 1), to];
  return at(digits.slice(0, from) + digits.slice(to), from);
}

/** Va a una casilla. Si está llena, lo que se escriba cambia esa cifra. */
export function go({ digits }: Writing, slot: number): Writing {
  const from = Math.min(Math.max(slot, 0), digits.length);
  return { digits, from, to: Math.min(from + 1, digits.length) };
}

// --- En el campo van separadas por espacios: así un lector de pantalla las dice una a una.

export const spaced = (digits: string) => [...digits].join(" ");

/** Qué parte de ese texto hay que elegir en el campo. */
export function selection({ digits, from, to }: Writing): [start: number, end: number] {
  const start = Math.min(2 * from, Math.max(0, 2 * digits.length - 1));
  return [start, from === to ? start : 2 * to - 1];
}

/** Lo contrario: qué casillas son las que hay elegidas en un texto. */
export function chosen(text: string, start: number, end: number): Writing {
  return { digits: digitsOf(text), from: digitsOf(text.slice(0, start)).length, to: digitsOf(text.slice(0, end)).length };
}
