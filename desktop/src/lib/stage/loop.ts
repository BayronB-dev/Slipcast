import type { Stage } from "./engine";

const FRAME_MS = 1000 / 60;
/** Lo que puede adelantarse un refresco por el temblor del reloj de la pantalla. */
const EARLY_MS = 2;
/** Un atasco no se recupera a cámara rápida: la historia sigue donde iba. */
const STALL_MS = 100;
/** Al motor le basta con que pase un paso para enterarse de lo que toca. */
const LEAST_MS = 1000 / 120;

/**
 * El reloj de la escena: dibuja mientras algo se mueve y duerme el resto. Sin novedades solo queda un
 * temporizador hasta el próximo parpadeo y, si nadie mira, ni eso.
 */
export class Loop {
  readonly engine: Stage;
  private paint: (() => void) | null = null;
  private frame = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** Hasta qué momento está al día el motor. */
  private at = performance.now();
  private next = 0;

  constructor(engine: Stage) {
    this.engine = engine;
  }

  /** Desde ahora se ve con `paint`. Mientras no se ve, el tiempo no pasa: la historia espera. */
  show(paint: () => void): void {
    if (!this.paint) this.at = performance.now();
    this.paint = paint;
    paint();
    this.wake();
  }

  /** Lo de `paint` ya no está. Al cambiar de vista, la nueva puede llegar antes de que se vaya la vieja. */
  hide(paint: () => void): void {
    if (this.paint !== paint) return;
    this.paint = null;
    cancelAnimationFrame(this.frame);
    clearTimeout(this.timer);
    this.frame = 0;
  }

  /** Todo lo que se le cuente al motor pasa por aquí: antes se pone en hora y después se dibuja. */
  tell(change: (engine: Stage) => void): void {
    this.wake();
    change(this.engine);
  }

  private wake(): void {
    if (this.frame || !this.paint) return;
    const now = performance.now();
    this.engine.skip((now - this.at) / 1000);
    this.at = now;
    clearTimeout(this.timer);
    this.frame = requestAnimationFrame(this.draw);
  }

  private readonly draw = (now: number): void => {
    // Con 60 imágenes por segundo sobra; hay monitores que piden el triple, y cada una cuesta.
    if (now < this.next - EARLY_MS) return void (this.frame = requestAnimationFrame(this.draw));
    const late = now - this.next;
    // Se acompasa con la pantalla; si no van a la par, recupera lo que se retrasó.
    this.next = late > 2 * EARLY_MS && late < FRAME_MS ? this.next + FRAME_MS : now + FRAME_MS;

    this.engine.step(Math.max(LEAST_MS, Math.min(now - this.at, STALL_MS)) / 1000);
    this.at = now;
    this.paint?.();

    const { rest } = this.engine;
    this.frame = rest === 0 ? requestAnimationFrame(this.draw) : 0;
    if (rest > 0 && rest < Infinity) this.timer = setTimeout(() => this.wake(), rest * 1000);
  };
}
