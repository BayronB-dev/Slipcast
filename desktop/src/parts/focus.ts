/**
 * Pone el foco en lo que acaba de aparecer: `{@attach focus}`. El atributo `autofocus` no
 * sirve si ya lo tiene otro, como el botón que se acaba de pulsar.
 */
export const focus = (node: HTMLElement) => node.focus();

/** Esc deja lo que se empezó en este elemento, y no sale además de la vista. */
export const onEscape = (leave: () => void) => (node: HTMLElement) => {
  const listen = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    leave();
  };
  node.addEventListener("keydown", listen);
  return () => node.removeEventListener("keydown", listen);
};
