/**
 * El idioma en que Slipcast habla con la persona. Los dos textos van juntos donde se usan, así que no puede faltar uno.
 *
 * `say` se vuelve a leer al cambiar de idioma si se llama desde una plantilla, un `$derived` o una función. En una
 * constante, no: se quedaría con el del principio.
 */
export type Language = "es" | "en";

let current = $state<Language>("es");

export const say = <T>(es: T, en: T): T => (current === "es" ? es : en);

export const language = (): Language => current;

export function speak(chosen: Language): void {
  current = chosen;
  if (typeof document !== "undefined") document.documentElement.lang = chosen;
}
