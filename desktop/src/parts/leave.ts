import { prefersReducedMotion as still } from "svelte/motion";

/**
 * Lo que se va con su vista no desaparece de golpe: una copia termina el camino por detrás de la que llega, que
 * ya se puede leer y usar.
 */
type Way = () => { frames: Keyframe[]; ms: number };
const leaving = new Map<HTMLElement, Way>();

/** `{@attach leaves(...)}`: así se irá este elemento cuando cambie la vista. */
export const leaves = (way: Way) => (node: HTMLElement) => {
  leaving.set(node, way);
  return () => void leaving.delete(node);
};

/** Justo antes de cambiar de vista. Las copias se van dentro de `over`. */
export function sendOff(over: HTMLElement): void {
  if (still.current) return;
  const zero = over.getBoundingClientRect();
  for (const [node, way] of leaving) {
    const { x, y, width, height } = node.getBoundingClientRect(), { frames, ms } = way();
    const copy = node.cloneNode(true) as HTMLElement;
    copy.inert = true;
    copy.ariaHidden = "true";
    Object.assign(copy.style, {
      position: "absolute", inset: `${y - zero.y}px auto auto ${x - zero.x}px`, width: `${width}px`, height: `${height}px`, margin: "0", zIndex: "-1", pointerEvents: "none",
    });
    over.append(copy);
    // Echa a andar enseguida: por delante ya está lo que hay que leer.
    copy.animate(frames, { duration: ms, easing: "cubic-bezier(0.3, 0.3, 0.6, 0.9)", fill: "forwards" }).onfinish = () => copy.remove();
  }
}
