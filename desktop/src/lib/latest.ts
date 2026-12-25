/** Deja pasar como mucho un valor por intervalo: el primero enseguida y después el más reciente. */
export class Latest<T> {
  private readonly send: (value: T) => void;
  private pending: { value: T } | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(send: (value: T) => void) {
    this.send = send;
  }

  push(value: T, everyMs: number) {
    if (this.timer !== null) {
      this.pending = { value };
      return;
    }
    this.send(value);
    this.timer = setTimeout(() => {
      this.timer = null;
      const next = this.pending;
      this.pending = null;
      if (next) this.push(next.value, everyMs);
    }, everyMs);
  }

  /** Olvida lo que esperaba: ya salió algo más importante. */
  clear() {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    this.pending = null;
  }
}
