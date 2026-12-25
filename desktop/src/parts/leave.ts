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

/** Se funde donde estaba, mientras la ventana cambia de forma a su alrededor. */
export function dissolve(what: HTMLElement, { x, y, width, height }: DOMRect, opacity = "1"): void {
  // Contado desde el centro, que es lo único que no se mueve.
  Object.assign(what.style, {
    position: "fixed", left: `calc(50% + ${x - innerWidth / 2}px)`, top: `calc(50% + ${y - innerHeight / 2}px)`, width: `${width}px`, height: `${height}px`,
    zIndex: "-1", pointerEvents: "none",
  });
  document.body.append(what);
  what.animate([{ opacity }, { opacity: 0 }], { duration: 140, easing: "ease-out", fill: "forwards" }).onfinish = () => what.remove();
}

/** Lo mismo con toda una vista. La escena no: esa sigue en la que llega. */
export function fadeAway(view: HTMLElement): void {
  const copy = view.cloneNode(true) as HTMLElement;
  copy.inert = true;
  copy.ariaHidden = "true";
  copy.classList.add("leaving");
  // Lo que aún estaba apareciendo se va desde donde iba: en la copia, su animación no sigue.
  const [all, copies] = [view, copy].map((one) => [...one.querySelectorAll<HTMLElement>("*")]) as [HTMLElement[], HTMLElement[]];
  for (const { effect } of view.getAnimations({ subtree: true })) {
    const target = (effect as KeyframeEffect).target as HTMLElement, one = copies[all.indexOf(target)];
    if (one) one.style.opacity = getComputedStyle(target).opacity;
  }
  dissolve(copy, view.getBoundingClientRect(), getComputedStyle(view).opacity);
  const [now, then] = [view, copy].map((one) => one.querySelector("main"));
  if (now && then) then.scrollTop = now.scrollTop;
}
