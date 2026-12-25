/**
 * Cómo se mueve la escena: las dos figuras, el cable que las une, el candado y lo que pasa entre ellos.
 * No dibuja nada ni sabe de navegadores; la app del celular tiene el mismo motor en Kotlin
 * (ui/escena/Motor.kt) y las dos pasan las mismas pruebas. Medidas y muelles: design/escena.json.
 *
 * Se le dice cómo están las cosas con `wish` y él cuenta la historia que lleva de lo anterior a lo nuevo.
 * Todo son muelles: se puede cambiar de idea a mitad de cualquier movimiento sin saltos.
 */
import { STAGE, type StageFace } from "./data";

export type LinkKind = "none" | "searching" | "local" | "direct" | "relay" | "broken";
export interface Wish { pc: StageFace; phone: StageFace; link: LinkKind; locked: boolean }
export interface Point { x: number; y: number }
/** Dónde va cada figura. */
export interface Site {
  readonly ancho: number;
  readonly alto: number;
  readonly pc: readonly [x: number, y: number];
  readonly celular: readonly [x: number, y: number];
  /** Lado del PC por el que entra el cable. */
  readonly puerto: "izq" | "der";
  readonly holgura: Readonly<Record<"local" | "directo" | "rele" | "flojo", number>>;
}

/** Por debajo de esto, la cuerda está quieta. */
const ROPE_STILL = 0.0004;
/** Paso fijo: el resultado no depende de cuántas imágenes por segundo dé la pantalla. */
const STEP = 1 / 120;
const LINKED: readonly LinkKind[] = ["local", "direct", "relay"];
const AWAKE: readonly StageFace[] = ["despierto", "feliz", "preocupado"];
type Tension = readonly [stiffness: number, damping: number];
/** Crecer hasta ser la imagen de verdad: llega en unos 330 ms, todo a la vez y sin rebote que se note. */
const GROW: Tension = [300, 29];

export class Spring {
  at: number;
  to: number;
  speed = 0;
  tension: Tension;
  constructor(at: number, tension: Tension) {
    this.at = this.to = at;
    this.tension = tension;
  }
  step(): void {
    this.speed += ((this.to - this.at) * this.tension[0] - this.speed * this.tension[1]) * STEP;
    this.at += this.speed * STEP;
  }
  jump(at: number): void { this.at = this.to = at; this.speed = 0; }
  get still(): boolean { return Math.abs(this.to - this.at) < 0.0006 && Math.abs(this.speed) < 0.006; }
}

export class Figure {
  readonly x: Spring;
  readonly y: Spring;
  readonly scale = new Spring(1, STAGE.muelles.escala);
  /** Más de 1 estira; menos, aplasta. */
  readonly squash = new Spring(1, STAGE.muelles.aplasta);
  readonly turn = new Spring(0, STAGE.muelles.giro);
  /** Hacia dónde mira, por el dedo o el ratón. */
  readonly lookX = new Spring(0, STAGE.muelles.mirada);
  readonly lookY = new Spring(0, STAGE.muelles.mirada);
  /** La que se ve ahora y aquella a la que vuelve tras un gesto. */
  face: StageFace = "despierto";
  base: StageFace = "despierto";
  /** El cuerpo cambia de color fundiéndose: `body` aparece sobre `before` según `fade`. */
  body = "";
  before = "";
  fade = 1;
  /** Altura de los ojos abiertos: baja un instante al parpadear. */
  blink = 1;
  /** Su tamaño de siempre. Más de 1 si viene de otro sitio donde era más grande, hasta que toma el de este. */
  own = 1;

  /** Su sitio en la escena. */
  readonly home: Point;

  constructor(home: Point) {
    this.home = home;
    this.x = new Spring(home.x, STAGE.muelles.x);
    this.y = new Spring(home.y, STAGE.muelles.y);
  }
  get springs(): Spring[] { return [this.x, this.y, this.scale, this.squash, this.turn, this.lookX, this.lookY]; }

  /** Sin `tension`, la de siempre. */
  tense(tension?: Tension): void {
    this.x.tension = tension ?? STAGE.muelles.x;
    this.y.tension = tension ?? STAGE.muelles.y;
    this.scale.tension = tension ?? STAGE.muelles.escala;
    this.squash.tension = tension ?? STAGE.muelles.aplasta;
  }

  /** `dressed`: también cambia el color del cuerpo. */
  show(face: StageFace, dressed = true): void {
    this.face = face;
    const body = STAGE.caras[face].cuerpo;
    if (!dressed || body === this.body) return;
    [this.before, this.body, this.fade] = [this.body, body, 0];
  }
  hop(force = 1): void {
    this.y.speed -= 8.4 * force;
    this.squash.speed += 5 * force;
  }
  settle(face: StageFace): void {
    this.base = face;
    this.show(face);
    [this.before, this.fade, this.blink, this.own] = [this.body, 1, 1, 1];
    this.tense();
    this.springs.forEach((spring) => spring.jump(spring === this.x ? this.home.x : spring === this.y ? this.home.y : spring === this.scale || spring === this.squash ? 1 : 0));
  }
}

/** Un bulto que viaja por dentro del cable: 0 es el celular y 1 el PC. */
export interface Bulge { at: number; from: number; to: number; age: number; time: number }
export interface Bead { x: number; y: number; vx: number; vy: number; age: number; color: string; size: number }
export interface Zed { x: number; y: number; scale: number; turn: number; alpha: number }
interface Plan { at: number; who: string; run: () => void }
interface Knot { x: number; y: number; px: number; py: number }

const BEAD_LIFE = 0.75;
const ZED_TIME = 2.7;
const ZED_ROUNDS = 3;

export class Stage {
  readonly pc: Figure;
  readonly phone: Figure;
  readonly plug: { x: Spring; y: Spring };
  /** Encajado: el enchufe va con el PC adonde vaya. */
  plugged = false;
  readonly slack: Spring;
  readonly thick: Spring;
  /** 0, cable apagado; 1, por él pasa la conexión. */
  readonly life = new Spring(0, STAGE.muelles.vida);
  readonly knots: Knot[] = [];
  bulges: Bulge[] = [];
  beads: Bead[] = [];
  readonly lock = {
    x: new Spring(0, STAGE.muelles["candado-x"]), y: new Spring(0, STAGE.muelles["candado-y"]), scale: new Spring(0.7, STAGE.muelles["candado-escala"]),
    /** 1 abierto, 0 cerrado. */
    bow: new Spring(1, STAGE.muelles["candado-arco"]), turn: new Spring(0, STAGE.muelles["candado-giro"]),
    shown: false,
  };
  /** De dónde sale el candado al bloquear, si hay un botón a la vista: allí deja su hueco y allí vuelve. */
  lockHome: (Point & { scale: number }) | null = null;
  /** Lado del PC por el que entra el cable: 1 a la derecha, -1 a la izquierda. */
  readonly side: 1 | -1;

  private now: Wish = { pc: "ausente", phone: "despierto", link: "none", locked: false };
  private clock = 0;
  private spare = 0;
  private plans: Plan[] = [];
  private asleepAt = -Infinity;
  private searchAt = 0;
  private quiet = false;
  private ropeSpeed = 0;
  readonly site: Site;
  private readonly random: () => number;

  constructor(site: Site, random: () => number = Math.random, wish?: Wish) {
    this.site = site;
    this.random = random;
    this.pc = new Figure({ x: site.pc[0], y: site.pc[1] });
    this.phone = new Figure({ x: site.celular[0], y: site.celular[1] });
    this.side = site.puerto === "der" ? 1 : -1;
    this.plug = { x: new Spring(0, STAGE.muelles.enchufe), y: new Spring(0, STAGE.muelles.enchufe) };
    this.slack = new Spring(site.holgura.flojo, STAGE.muelles.holgura);
    this.thick = new Spring(STAGE.cable.radio.flojo, STAGE.muelles.holgura);
    this.settle(wish ?? this.now);
  }

  // --- Lo que se le pide

  /** `instant`: sin contar nada, como si siempre hubiera sido así. */
  wish(next: Wish, instant = false): void {
    const last = this.now;
    if (instant) return this.settle(next);
    if (last.pc === next.pc && last.phone === next.phone && last.link === next.link && last.locked === next.locked) return;
    this.now = next;
    this.phoneChanges(last, next);
    const told = this.pcChanges(last, next);
    this.cableChanges(last, next, told);
    if (last.locked !== next.locked) next.locked ? this.lockUp() : this.unlock();
  }

  /** Algo viaja por el cable. Por defecto, del celular al PC. */
  send(from = 0, to = 1, time = 0.55): void {
    this.bulges.push({ at: from, from, to, age: 0, time });
  }

  /** Las figuras miran hacia ese punto; `null`, al frente. */
  look(at: Point | null): void {
    for (const figure of [this.pc, this.phone]) {
      const dx = at ? at.x - figure.home.x : 0, dy = at ? at.y - figure.home.y : 0, far = Math.hypot(dx, dy) || 1;
      const reach = Math.min(1, far / 2.6) * 0.085;
      figure.lookX.to = (dx / far) * reach;
      figure.lookY.to = (dy / far) * reach;
    }
  }

  /** La figura crece hasta que su pantalla ocupa el sitio pedido; la otra se aparta. Con `squash`, además toma su forma. */
  enter(who: "pc" | "phone", to: Point & { scale: number; squash?: number }): void {
    const figure = this[who], other = this[who === "pc" ? "phone" : "pc"];
    figure.tense(GROW);
    [figure.x.to, figure.y.to, figure.scale.to, figure.squash.to] = [to.x, to.y, to.scale, to.squash ?? 1];
    other.y.to = other.home.y + 5;
  }
  leave(): void {
    for (const figure of [this.pc, this.phone]) {
      figure.tense();
      [figure.x.to, figure.y.to, figure.scale.to, figure.squash.to] = [figure.home.x, figure.home.y, 1, 1];
    }
  }
  /** Al revés que `enter`: las dos vuelven a su sitio. Con `from`, como si esa pantalla ya fuera la imagen; si no, desde donde estén. */
  comeBack(who: "pc" | "phone", from?: Point & { scale: number; squash?: number }): void {
    const figure = this[who], other = this[who === "pc" ? "phone" : "pc"];
    if (from) {
      this.enter(who, from);
      for (const spring of [figure.x, figure.y, figure.scale, figure.squash, other.y]) spring.jump(spring.to);
    }
    this.leave();
    // Las dos a la par, y sin pasarse: la ventana se está cerrando a su alrededor.
    for (const one of [figure, other]) one.tense(GROW);
  }

  /**
   * Sigue por donde iba `other`, que se veía en otro sitio de la ventana o a otro tamaño: su origen queda aquí en `x`, `y`,
   * y cada unidad suya mide `k` de estas. Desde ahí, cada cosa va a donde le toca.
   */
  carry(other: Stage, { x, y, k }: Point & { k: number }): void {
    const next = this.now;
    if (other !== this) this.settle(other.now, false);
    const move = (to: Spring, from: Spring, zero = 0, size = 1) => { [to.at, to.speed] = [zero + from.at * size, from.speed * size]; };
    for (const who of ["pc", "phone"] as const) {
      const to = this[who], from = other[who];
      move(to.x, from.x, x, k), move(to.y, from.y, y, k), move(to.scale, from.scale, 0, k);
      for (const same of ["squash", "turn", "lookX", "lookY"] as const) move(to[same], from[same]);
      [to.face, to.body, to.before, to.fade, to.own] = [from.face, from.body, from.before, from.fade, from.own * k];
    }
    move(this.plug.x, other.plug.x, x, k), move(this.plug.y, other.plug.y, y, k);
    move(this.slack, other.slack), move(this.thick, other.thick, 0, k), move(this.life, other.life);
    this.knots.forEach((knot, i) => {
      const from = other.knots[i]!;
      [knot.x, knot.y, knot.px, knot.py] = [x + from.x * k, y + from.y * k, x + from.px * k, y + from.py * k];
    });
    if (other === this) return;
    this.bulges = other.bulges;
    // Se quedó a medio enchufar.
    if (this.plugged && !other.plugged) {
      this.plugged = false;
      this.push();
    }
    this.wish(next);
  }

  /** Nadie mira o ya pasó un rato: lo que se mueve sin parar se detiene. */
  set calm(calm: boolean) {
    if (this.quiet === calm) return;
    this.quiet = calm;
    if (calm) this.drop("blink", "call");
    else this.keepAlive();
  }
  get calm(): boolean { return this.quiet; }

  // --- El tiempo

  step(seconds: number): void {
    this.spare = Math.min(this.spare + seconds, 0.1);
    // Al más cercano: a 60 por segundo, el temblor del reloj daría unas veces un paso y otras tres.
    while (this.spare > STEP / 2) {
      this.spare -= STEP;
      this.tick();
    }
  }

  /** Segundos que se puede dormir sin perderse nada. 0: hay que seguir dibujando. */
  get rest(): number {
    const moving = !this.springs.every((spring) => spring.still) || this.ropeSpeed > ROPE_STILL || this.bulges.length || this.beads.length
      || this.zeds.length || this.pc.fade < 1 || this.phone.fade < 1 || (this.now.link === "searching" && !this.quiet);
    if (moving) return 0;
    return Math.max(0, Math.min(...this.plans.map((plan) => plan.at)) - this.clock);
  }

  /**
   * Lo que ve quien duerme el dibujo entre un parpadeo y el siguiente. La cuerda se dio por quieta cuando
   * aún le faltaba alguna décima de píxel: termina ahora, o cada parpadeo la pondría a dibujar otra vez.
   */
  skip(seconds: number): void {
    this.clock += seconds;
    for (let i = 0; i < 1 / STEP && this.ropeSpeed > ROPE_STILL / 20; i++) this.swing();
  }

  /** Las zetas de quien acaba de dormirse: tres rondas y silencio. */
  get zeds(): Zed[] {
    const age = this.clock - this.asleepAt, shown: Zed[] = [];
    if (this.quiet || age > ZED_TIME * (ZED_ROUNDS + 0.7)) return shown;
    for (let i = 0; i < 3; i++) {
      const own = age - i * 0.9, t = (own % ZED_TIME) / ZED_TIME;
      if (own < 0 || own > ZED_TIME * ZED_ROUNDS) continue;
      shown.push({
        x: this.pc.x.at + 1.25 + 0.55 * t, y: this.pc.y.at - 1.2 - 1.05 * t, scale: (0.3 + 0.7 * t) * (0.62 + 0.16 * i),
        turn: -14 + 26 * t, alpha: t < 0.3 ? t / 0.3 : 1 - (t - 0.3) / 0.7,
      });
    }
    return shown;
  }

  /** Dónde se une el cable al enchufe y al celular. */
  get mouth(): Point { return { x: this.plug.x.at + 0.2 * this.side, y: this.plug.y.at }; }
  get anchor(): Point { return { x: this.phone.x.at, y: this.phone.y.at + STAGE.figuras.celular.cable * this.phone.scale.at }; }

  /** El rectángulo de la pantalla de una figura, ahora mismo. */
  screen(who: "pc" | "phone"): { x: number; y: number; width: number; height: number; radius: number } {
    const [width, height, dx, dy, radius] = STAGE.figuras[who === "pc" ? "pc" : "celular"].pantalla, figure = this[who], k = figure.scale.at;
    const kx = k * (2 - figure.squash.at), ky = k * figure.squash.at;
    return { x: figure.x.at + (dx - width / 2) * kx, y: figure.y.at + (dy - height / 2) * ky, width: width * kx, height: height * ky, radius: radius * k };
  }

  // --- Lo que cuenta en cada cambio

  private phoneChanges(last: Wish, next: Wish): void {
    this.phone.base = next.phone;
    if (last.phone === next.phone) return;
    this.drop("phone");
    this.phone.show(next.phone);
    this.phone.hop(0.35);
  }

  /** Devuelve si el cable ya tiene su propia historia. */
  private pcChanges(last: Wish, next: Wish): boolean {
    const { pc } = this, before = last.pc, face = next.pc;
    pc.base = calmFace(next);
    if (before === face) return false;
    this.drop("pc", "call");
    pc.squash.to = 1;
    if (pc.turn.to !== 0) pc.turn.jump(pc.turn.at % 360 > 180 ? (pc.turn.at % 360) - 360 : pc.turn.at % 360);
    pc.turn.to = 0;
    this.asleepAt = -Infinity;
    if (face === "dormido") {
      pc.show("bosteza", false);
      pc.squash.to = 1.04;
      this.later("pc", 0.42, () => {
        pc.squash.to = 1;
        pc.show("dormido");
        this.asleepAt = this.clock;
      });
      return false;
    }
    if (face === "despertando" && AWAKE.includes(before)) return this.spin(inserted(next));
    if (face === "despertando") {
      this.call();
      this.later("pc", 0.9, () => {
        pc.turn.speed += 60;
        pc.squash.speed += 4;
        pc.show("despertando");
      });
      return false;
    }
    if (AWAKE.includes(face) && (before === "dormido" || before === "despertando")) {
      pc.turn.speed += 60;
      pc.squash.speed += 4;
      this.later("pc", 0.26, () => {
        pc.show(pc.base === "bloqueado" ? "bloqueado" : face === "preocupado" ? face : "feliz");
        pc.y.speed -= 6.8;
      });
      this.later("pc", 1.2, () => pc.show(pc.base));
      return false;
    }
    pc.show(pc.base);
    pc.hop(0.35);
    return false;
  }

  /** Se reinicia: suelta el cable, da una vuelta y, si sigue siendo el suyo, se vuelve a enchufar medio dormido. */
  private spin(again: boolean): boolean {
    const { pc } = this, port = this.port();
    pc.show("bosteza", false);
    this.later("pc", 0.24, () => {
      pc.y.speed -= 10;
      pc.squash.speed += 5;
      pc.turn.to = 360;
    });
    this.later("pc", 1.45, () => {
      pc.turn.jump(0);
      pc.show(pc.base);
    });
    if (!again) return false;
    this.drop("cable");
    this.plugged = false;
    this.life.to = 0;
    this.plug.x.speed += 6.8 * this.side;
    this.aim(port.x + 0.85 * this.side, port.y + 0.2);
    this.later("cable", 1.45, () => this.push());
    return true;
  }

  private cableChanges(last: Wish, next: Wish, told: boolean): void {
    const linked = LINKED.includes(next.link), was = inserted(last), is = inserted(next);
    const kind = next.link === "direct" ? "directo" : next.link === "relay" ? "rele" : linked ? "local" : "flojo";
    this.slack.to = this.site.holgura[kind];
    this.thick.to = STAGE.cable.radio[kind];
    if (next.link === "searching" && last.link !== "searching") this.searchAt = this.clock;
    if (told) return;
    // Se soltó al dar la vuelta y aún no ha vuelto a entrar: que termine.
    if (is && was) return this.shine(linked);
    this.drop("cable");
    if (is) return this.plugIn();
    this.life.to = 0;
    this.plugged = false;
    if (next.link === "broken") {
      this.fallOff();
      if (!was) return;
      // Salta de golpe, y el PC lo nota.
      this.plug.x.speed += 7 * this.side;
      this.pc.squash.speed += 3;
      this.pc.turn.speed += 20 * this.side;
    } else if (next.link !== "searching") this.dangle();
  }

  private plugIn(): void {
    const port = this.port();
    this.plugged = false;
    this.phone.hop(0.8);
    this.aim(port.x + this.side, port.y - 0.35);
    this.later("cable", 0.42, () => this.push());
  }

  /** Lo empuja hasta encajar. */
  private push(): void {
    this.tense(STAGE.muelles.enchufar);
    this.aimAtPort();
    this.later("cable", 0.2, () => {
      this.tense(STAGE.muelles.enchufe);
      this.plugged = true;
      this.pc.x.speed -= 3.4 * this.side;
      this.pc.squash.speed += 4;
      this.pc.turn.speed -= 34 * this.side;
      this.shine(LINKED.includes(this.now.link));
    });
  }

  /** Empieza a pasar la conexión: el cable toma color y los dos lo celebran. */
  private shine(on: boolean): void {
    const already = this.life.to === 1;
    this.life.to = on ? 1 : 0;
    if (!on || already) return;
    if (this.plugged) this.splash(this.port());
    this.send(1, 0, 0.7);
    for (const [who, figure, wait] of [["pc", this.pc, 0], ["phone", this.phone, 0.42]] as const) {
      if (figure.base !== "despierto" && figure.base !== "feliz") continue;
      this.drop(who);
      this.later(who, wait, () => {
        figure.show("feliz");
        if (who === "phone") figure.hop(0.6);
      });
      this.later(who, 1.7, () => figure.show(figure.base));
    }
  }

  /** El celular insiste mientras el PC despierta. */
  private call(): void {
    const { phone } = this;
    for (let i = 0; i < 3; i++) this.later("call", 0.3 * i, () => { phone.hop(0.5); this.send(); });
    this.keepCalling(30);
  }
  private keepCalling(left: number): void {
    if (!left || this.quiet) return;
    this.later("call", 4.5, () => {
      this.phone.hop(0.4);
      this.send();
      this.keepCalling(left - 1);
    });
  }

  private lockUp(): void {
    const { lock, pc } = this, from = this.lockHome ?? { x: pc.home.x, y: pc.home.y - 2.7, scale: 0.75 };
    this.drop("lock");
    if (!lock.shown) {
      lock.x.jump(from.x), lock.y.jump(from.y), lock.scale.jump(from.scale), lock.turn.jump(0), lock.bow.jump(0);
      if (this.lockHome) lock.y.speed = -14.5;
    }
    lock.shown = true;
    lock.bow.to = 1;
    lock.turn.speed = -90;
    [lock.x.to, lock.y.to, lock.scale.to] = [pc.home.x, pc.home.y + 0.5, 0.98];
    if (pc.base === "bloqueado") pc.show("asombrado", false);
    this.later("lock", 0.52, () => {
      lock.bow.to = 0;
      lock.bow.speed = -9;
      pc.squash.speed += 4.5;
      if (pc.base === "bloqueado") pc.show("bloqueado");
    });
  }
  private unlock(): void {
    const { lock, pc } = this;
    this.drop("lock");
    if (!lock.shown) return;
    lock.bow.to = 1;
    lock.bow.speed = 9;
    if (AWAKE.includes(pc.base)) pc.show("feliz");
    this.later("lock", 0.26, () => {
      const home = this.lockHome ?? { x: pc.home.x, y: pc.home.y - 2.7, scale: 0 };
      [lock.x.to, lock.y.to, lock.scale.to] = [home.x, home.y, home.scale];
      lock.y.speed = -8;
    });
    this.later("lock", 0.8, () => (lock.bow.to = 0));
    this.later("lock", 1.0, () => {
      lock.shown = false;
      if (AWAKE.includes(pc.base)) pc.show(pc.base);
    });
  }

  private splash(at: Point): void {
    STAGE.color.cuentas.forEach((color, i) => {
      const angle = this.side === 1 ? -2.7 + i * 0.55 : -0.44 - i * 0.55;
      this.beads.push({ x: at.x, y: at.y, vx: Math.cos(angle) * 3.1, vy: Math.sin(angle) * 4.8, age: 0, color, size: 0.05 + (i % 3) * 0.018 });
    });
  }

  // --- Por dentro

  /** Sin historia: todo en su sitio. Con `hung`, también la cuerda, que es lo que cuesta. */
  private settle(wish: Wish, hung = true): void {
    this.now = wish;
    this.plans = [];
    [this.bulges, this.beads, this.asleepAt] = [[], [], -Infinity];
    this.pc.settle(calmFace(wish));
    this.phone.settle(wish.phone);
    const linked = LINKED.includes(wish.link), kind = wish.link === "direct" ? "directo" : wish.link === "relay" ? "rele" : linked ? "local" : "flojo";
    this.slack.jump(this.site.holgura[kind]);
    this.thick.jump(STAGE.cable.radio[kind]);
    this.life.jump(linked ? 1 : 0);
    this.plugged = inserted(wish);
    this.tense(STAGE.muelles.enchufe);
    if (this.plugged) this.aimAtPort();
    else if (wish.link === "broken") this.fallOff();
    else this.dangle();
    this.plug.x.jump(this.plug.x.to), this.plug.y.jump(this.plug.y.to);
    this.lock.shown = wish.locked;
    this.lock.x.jump(this.pc.home.x), this.lock.y.jump(this.pc.home.y + 0.5), this.lock.scale.jump(0.98), this.lock.bow.jump(0), this.lock.turn.jump(0);
    this.searchAt = this.clock;
    if (hung) this.hang();
    this.keepAlive();
  }

  private get springs(): Spring[] {
    const { lock } = this;
    return [...this.pc.springs, ...this.phone.springs, this.plug.x, this.plug.y, this.slack, this.thick, this.life,
      ...(lock.shown ? [lock.x, lock.y, lock.scale, lock.bow, lock.turn] : [])];
  }

  private tick(): void {
    this.clock += STEP;
    for (let due; (due = this.plans.find((plan) => plan.at <= this.clock));) {
      this.plans.splice(this.plans.indexOf(due), 1);
      due.run();
    }
    if (this.now.link === "searching") this.reach();
    this.springs.forEach((spring) => spring.step());
    for (const figure of [this.pc, this.phone]) {
      figure.fade = Math.min(1, figure.fade + STEP / 0.5);
      figure.own = Math.max(1, Math.min(figure.own, figure.scale.at));
    }
    if (this.plugged) {
      const port = this.port(this.pc);
      this.plug.x.jump(port.x), this.plug.y.jump(port.y);
    }
    this.bulges = this.bulges.filter((bulge) => {
      bulge.age += STEP;
      const t = Math.min(1, bulge.age / bulge.time), eased = t < 0.5 ? 2 * t * t : 1 - (2 - 2 * t) ** 2 / 2;
      bulge.at = bulge.from + (bulge.to - bulge.from) * eased;
      return t < 1;
    });
    this.beads = this.beads.filter((bead) => {
      bead.age += STEP;
      bead.vy += 14.5 * STEP;
      bead.x += bead.vx * STEP;
      bead.y += bead.vy * STEP;
      return bead.age < BEAD_LIFE;
    });
    this.swing();
  }

  /** El enchufe tantea hacia el PC, no llega y vuelve. */
  private reach(): void {
    const port = this.port(), rest = this.idle(), t = this.clock - this.searchAt;
    const far = this.quiet ? 0.55 : 0.12 + 0.68 * Math.sin((Math.PI * t) / 2.4) ** 2;
    this.aim(rest.x + (port.x + 0.9 * this.side - rest.x) * far, rest.y + (port.y - 0.2 - rest.y) * far);
  }

  /** La cuerda: cuelga por su peso y la sujetan el celular y el enchufe. */
  private swing(): void {
    const { knots } = this, { nudos, minimo, gravedad, freno, vueltas } = STAGE.cable, a = this.anchor, b = this.mouth;
    const link = Math.max(Math.hypot(a.x - b.x, a.y - b.y) * this.slack.at, minimo) / (nudos - 1);
    for (const knot of knots) {
      const vx = (knot.x - knot.px) * freno, vy = (knot.y - knot.py) * freno;
      [knot.px, knot.py] = [knot.x, knot.y];
      knot.x += vx;
      knot.y += vy + gravedad * STEP * STEP;
    }
    const first = knots[0]!, last = knots[nudos - 1]!;
    const hold = () => { [first.x, first.y, last.x, last.y] = [a.x, a.y, b.x, b.y]; };
    for (let round = 0; round < vueltas; round++) {
      hold();
      // Sale recto del celular y del enchufe.
      knots[1]!.x += (a.x - knots[1]!.x) * 0.5;
      knots[nudos - 2]!.y += (b.y - knots[nudos - 2]!.y) * 0.5;
      for (let i = 0; i < nudos - 1; i++) {
        const p = knots[i]!, q = knots[i + 1]!, dx = q.x - p.x, dy = q.y - p.y, long = Math.hypot(dx, dy) || 1, pull = (long - link) / long / 2;
        p.x += dx * pull;
        p.y += dy * pull;
        q.x -= dx * pull;
        q.y -= dy * pull;
      }
    }
    hold();
    this.ropeSpeed = Math.max(...knots.map((knot) => Math.max(Math.abs(knot.x - knot.px), Math.abs(knot.y - knot.py))));
  }

  /** Coloca la cuerda ya colgada, sin que se vea caer. */
  private hang(): void {
    const a = this.anchor, b = this.mouth, n = STAGE.cable.nudos;
    this.knots.length = 0;
    for (let i = 0; i < n; i++) {
      const t = i / (n - 1), x = a.x + (b.x - a.x) * t, y = a.y + (b.y - a.y) * t + Math.sin(t * Math.PI) * 0.6;
      this.knots.push({ x, y, px: x, py: y });
    }
    for (let i = 0; i < 360; i++) this.swing();
    for (const knot of this.knots) [knot.px, knot.py] = [knot.x, knot.y];
    this.ropeSpeed = 0;
  }

  /** El enchufe, metido en el PC. Con `figure`, siguiendo su movimiento. */
  private port(figure?: Figure): Point {
    const [px, py] = STAGE.figuras.pc.puerto;
    if (!figure) return { x: this.pc.home.x + px * this.side, y: this.pc.home.y + py };
    const k = figure.scale.at, turn = (figure.turn.at * Math.PI) / 180, x = px * this.side * k * (2 - figure.squash.at), y = py * k * figure.squash.at;
    return { x: figure.x.at + x * Math.cos(turn) - y * Math.sin(turn), y: figure.y.at + x * Math.sin(turn) + y * Math.cos(turn) };
  }
  private idle(): Point { return { x: this.phone.home.x - 1.35 * this.side, y: this.phone.home.y + 1.75 }; }
  private dangle(): void { const rest = this.idle(); this.aim(rest.x, rest.y); }
  /** Lejos del PC, pero sin meterse detrás del celular. */
  private fallOff(): void {
    const port = this.port(), away = port.x + 1.25 * this.side, rest = this.idle().x;
    this.aim(this.side * Math.min(this.side * away, this.side * rest), port.y + 0.75);
  }
  private aim(x: number, y: number): void { [this.plug.x.to, this.plug.y.to] = [x, y]; }
  private aimAtPort(): void { const port = this.port(); this.aim(port.x, port.y); }
  private tense(tension: Tension): void { this.plug.x.tension = this.plug.y.tension = tension; }

  private keepAlive(): void {
    if (this.quiet) return;
    this.drop("blink");
    this.blinkLater();
    if (this.now.pc === "despertando") this.keepCalling(30);
  }
  private blinkLater(): void {
    this.later("blink", 2.2 + this.random() * 2.6, () => {
      for (const figure of [this.pc, this.phone]) if (this.random() < 0.75) figure.blink = 0.12;
      this.later("blink", 0.095, () => {
        this.pc.blink = this.phone.blink = 1;
        this.blinkLater();
      });
    });
  }

  private later(who: string, seconds: number, run: () => void): void { this.plans.push({ at: this.clock + seconds, who, run }); }
  private drop(...who: string[]): void {
    this.plans = this.plans.filter((plan) => !who.includes(plan.who));
    if (who.includes("blink")) this.pc.blink = this.phone.blink = 1;
  }
}

/** La cara del PC cuando no pasa nada: bajo el candado, los ojos cerrados. */
function calmFace({ pc, locked }: Wish): StageFace { return locked && AWAKE.includes(pc) ? "bloqueado" : pc; }

/** El cable está puesto cuando hay conexión y también mientras el PC duerme o despierta: por ahí se le llama. */
function inserted({ link, pc }: Wish): boolean {
  return LINKED.includes(link) || (link === "none" && (pc === "dormido" || pc === "despertando"));
}
