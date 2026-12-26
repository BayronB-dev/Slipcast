<script lang="ts" module>
  import { STAGE } from "../lib/stage/data";
  import { Stage as Engine, type Site } from "../lib/stage/engine";
  import { Loop } from "../lib/stage/loop";

  /** La imagen del celular, lo que ocupa entera en la ventana, la curva de sus esquinas y si todavía está creciendo. */
  export interface Picture { element: HTMLElement; full: DOMRect; radius: number; growing: boolean }

  const { horizontal, vertical } = STAGE.sitios;
  /**
   * El de una ventana estrecha. Es el de la app del celular visto en un espejo: así el PC sigue a la derecha, y al pasar de
   * un sitio al otro las figuras no se cruzan.
   */
  const upright: Site = {
    ...vertical, puerto: "izq",
    pc: [vertical.ancho - vertical.pc[0], vertical.pc[1]], celular: [vertical.ancho - vertical.celular[0], vertical.celular[1]],
  };

  /**
   * La escena sigue donde estaba al pasar de una vista a otra: si el celular se acaba de unir, se ve
   * llegar y enchufarse en vez de aparecer ya enchufado.
   */
  let kept: Loop | null = null;
  /** Qué se veía junto al PC. */
  let seen = { phone: false, wired: false, vacant: false };
  /** Dónde está en la ventana, a qué tamaño, y cuánto se corrió el cable. */
  let stood: { x: number; y: number; u: number; shift: number; site: Site | null } = { x: 0, y: 0, u: 0, shift: 0, site: null };
  /** Lo que recibe la vista siguiente cuando la ventana cambia de forma a la vez. */
  let handed: { from: { engine: Engine; x: number; y: number; u: number; shift: number } | null; picture: Picture | null } | null = null;
  let locate: (() => NonNullable<typeof handed>["from"]) | null = null;

  /**
   * Justo antes de pasar a ver el celular, o de volver: cada figura sigue desde donde se ve ahora mismo, sin cortes.
   * `picture`: si ya se veía el celular, su imagen vuelve a la pantalla de arcilla.
   */
  export function handOver(picture: Picture | null): void {
    handed = { from: locate?.() ?? null, picture };
  }
  /** La ventana cambia de golpe: lo siguiente sale puesto. */
  export function letGo(): void {
    [handed, stood] = [null, { ...stood, site: null }];
  }

  /** Cuántas hay puestas: al cambiar de vista, la nueva llega antes de que se vaya la otra. */
  let mounted = 0;
  /** Las imágenes ya están listas: antes, las piezas saldrían de una en una. */
  let loaded = false;
</script>

<script lang="ts">
  import { onMount, tick, untrack, type Snippet } from "svelte";
  import { prefersReducedMotion as still } from "svelte/motion";
  import { MediaQuery } from "svelte/reactivity";
  import { devicePixelRatio } from "svelte/reactivity/window";
  import { fade } from "svelte/transition";
  import { drawCable } from "../lib/stage/cable";
  import type { StageFace } from "../lib/stage/data";
  import type { LinkKind, Wish } from "../lib/stage/engine";
  import { place } from "../lib/stage/place";
  import { dissolve } from "./leave";
  import { calm } from "./Calm.svelte";
  import Figure from "./Figure.svelte";
  import Shadow from "./Shadow.svelte";

  interface Props {
    pc: StageFace;
    /** `null`: todavía no hay ninguno; en su sitio va `instead`. */
    phone?: StageFace | null;
    link: LinkKind;
    instead?: Snippet;
    /** Se encuadra solo el PC: el sitio del celular lo ocupa algo de la vista, a la izquierda, y de ahí sale el cable. */
    alone?: boolean;
    /** Algo viaja ahora mismo del PC al celular: un bulto recorre el cable cada poco. */
    sending?: boolean;
    /** Lo mismo, del celular al PC. */
    receiving?: boolean;
    /** Adónde miran: a eso, o de frente con `null`. Si no se dice, al ratón. */
    gaze?: HTMLElement | null;
  }
  let { pc, phone = null, link, instead, alone = false, sending = false, receiving = false, gaze }: Props = $props();

  /** Píxeles por unidad: más grande, las figuras se comerían la ventana. */
  const MAX_UNIT = 130;
  /** Aire por encima del sitio de las figuras y por debajo, donde cuelga el cable. */
  const AIR = { above: 0.2, below: 0.45 };
  /** Lo que ocupa el PC con su pie. */
  const ALONE = { width: 4, height: 4.1 };
  /** Cuando el celular no se ve, el cable sale de más cerca: si no, el enchufe apenas asomaría. */
  const NEARER = 0.7;
  /** Lo que se pinta por debajo de su sitio, para que ni el cable ni su sombra se corten. */
  const SPILL = 1.1;
  const CARRY_MS = 600;
  /** Lo que tarda en ir de donde la tenía una vista a donde la pone la siguiente. */
  const GLIDE_MS = 340;
  /** Lo que se pinta de más mientras las figuras llegan de otro sitio, y cuánto tardan. */
  const ROOM = 4, ARRIVE_MS = 900;
  /** Lo que tiene que haberse visto la escena para que valga la pena salir de ella con calma. */
  const LEAST_SEEN_MS = 250;
  /** Lado del sitio de `instead`: casi todo el alto de la escena. */
  const CARD = 4.4;
  /** Las zetas suben por encima del PC. Tumbada, la escena llega hasta arriba de la ventana: van por su derecha. */
  const ASIDE = [0.85, 1.45] as const;
  /** El hueco del celular: su silueta. */
  const HOLE = { width: 1.66, height: 2.96, radius: 0.44 };

  let root: HTMLElement;
  let board: HTMLElement;
  let canvas: HTMLCanvasElement;
  let width = $state(0);
  let height = $state(0);
  let ready = $state(loaded);
  /** Lo que el motor enseña ahora: no siempre lo que se le pidió, porque primero lo cuenta. */
  let faces = $state.raw<{ pc: StageFace; phone: StageFace }>({ pc: "despierto", phone: "despierto" });

  /** Lo que tiene que verse, desde dónde y hasta dónde. */
  const frame = (site: Site) => alone
    ? { x: site.pc[0] - ALONE.width / 2, width: ALONE.width, height: ALONE.height }
    : { x: 0, width: site.ancho, height: AIR.above + site.alto + AIR.below };
  const fit = (site: Site) => Math.min(width / frame(site).width, height / frame(site).height, MAX_UNIT);
  const site = $derived<Site>(alone || instead || fit(horizontal) >= fit(upright) ? horizontal : upright);
  const u = $derived(fit(site));
  /** El PC solo se alinea con el texto que tiene debajo. */
  const left = $derived(Math.round((alone ? 0 : (width - frame(site).width * u) / 2) - frame(site).x * u));
  const top = $derived(Math.round((height - frame(site).height * u) / 2 + AIR.above * u));
  const ratio = $derived(Math.min(devicePixelRatio.current ?? 1, 3));
  const dark = new MediaQuery("prefers-color-scheme: dark");
  /** Sin celular ni nada en su sitio, un hueco en la pared del que sale el cable. */
  const vacant = $derived(!phone && !instead && !alone && link === "searching");
  /** La vista anterior también la enseñaba: lo que siga a la vista va de un sitio a otro sin cortes. */
  const follows = mounted > 0;
  /** Lo que había en ella sigue aquí un instante, para que se le vea irse. */
  let parting = $state.raw(follows ? seen : null);
  const wired = $derived(!!phone || link !== "none" || !!parting?.wired);
  const shift = $derived(alone && link !== "none" ? NEARER : 0);
  /** Unidades que el dibujo del cable se sale de la escena por cada lado. */
  let loose = $state(0);
  /** El nombre dice hacia dónde mira la punta: hacia el PC. */
  const connector = $derived(site.puerto === "der" ? "enchufe-izq" : "enchufe-der");

  const wish = $derived<Wish>({ pc, phone: phone ?? "despierto", link, locked: false });
  const loop = $derived.by(() => {
    if (!u) return null;
    if (kept?.engine.site !== site) {
      kept = new Loop(new Engine(site, undefined, untrack(() => wish)));
    }
    return kept!;
  });

  let pcFigure: Figure;
  let phoneFigure = $state<Figure>();
  let plug: HTMLElement;
  let shadow = { color: "", strength: 0 };
  let cable = "";
  let seenAt = Infinity;
  let settled = false;
  let growing: ((engine: Engine) => void) | null = null;
  /** Lo que medía el celular al empezar a crecer. */
  let small = 1;
  let returning: ((engine: Engine) => void) | null = null;
  // Solo las lee `paint`: no hace falta que Svelte las siga.
  const zeds: HTMLElement[] = [];
  const beads: HTMLElement[] = [];

  const move = (x: number, y: number) => `translate(${(x * u).toFixed(2)}px, ${(y * u).toFixed(2)}px)`;

  function paint() {
    if (!loop) return;
    const { engine } = loop;
    if (faces.pc !== engine.pc.face || faces.phone !== engine.phone.face) faces = { pc: engine.pc.face, phone: engine.phone.face };
    pcFigure.paint(engine.pc);
    phoneFigure?.paint(engine.phone);
    plug.style.transform = move(engine.plug.x.at + shift, engine.plug.y.at);
    const sleep = engine.zeds, [across, down] = site === horizontal ? ASIDE : [0, 0];
    zeds.forEach(({ style }, i) => {
      const zed = sleep[i];
      style.opacity = String(zed?.alpha ?? 0);
      if (zed) style.transform = `${move(zed.x + across, zed.y + down)} rotate(${zed.turn}deg) scale(${zed.scale})`;
    });
    beads.forEach(({ style }, i) => {
      const bead = engine.beads.find((b) => b.color === STAGE.color.cuentas[i]);
      if (bead) style.width = style.height = `${2 * bead.size * u}px`;
      style.transform = bead ? `${move(bead.x - bead.size, bead.y - bead.size)} scale(${Math.max(0, 1 - bead.age / 0.75)})` : "scale(0)";
    });
    paintCable(engine);
    growing?.(engine);
    returning?.(engine);
  }

  /** Cómo tiene que ponerse el celular para que su pantalla ocupe ese sitio de la ventana. */
  function poseFor({ x, y, width, height }: DOMRect) {
    const [w, h, dx, dy] = STAGE.figuras.celular.pantalla, box = root.getBoundingClientRect();
    const wide = width / w / u, high = height / h / u, scale = (wide + high) / 2;
    return { x: (x + width / 2 - box.x - left) / u - dx * wide, y: (y + height / 2 - box.y - top) / u - dy * high, scale, squash: high / scale };
  }

  /** Pone la imagen en la pantalla del celular de arcilla. `part`: de 0, que es esa pantalla, a 1, que ya es ella entera. */
  function fill({ element, full, radius }: Picture, zero: { x: number; y: number }, engine: Engine, part: number) {
    const now = engine.screen("phone"), width = now.width * u, height = now.height * u, scale = Math.max(width / full.width, height / full.height);
    const x = zero.x + now.x * u + width / 2 - full.x - full.width / 2, y = zero.y + now.y * u + height / 2 - full.y - full.height / 2;
    element.style.transform = `translate(${x}px, ${y}px) scale(${scale})`;
    element.style.clipPath = `inset(${(full.height - height / scale) / 2}px ${(full.width - width / scale) / 2}px round ${(now.radius * u * (1 - part) + radius * part) / scale}px)`;
    // En la pantalla pequeña se funde con la cara.
    element.style.opacity = String(Math.min(1, 6 * part));
  }

  /**
   * La pantalla del celular crece hasta ser la imagen. En cada paso cuenta qué parte del camino lleva, con 1 ha llegado, y si le
   * contestan que no, lo deja. Si se repite a mitad, sigue desde donde va hacia el sitio nuevo. `false` si nadie iba a verlo, o si
   * la escena acaba de aparecer: entonces solo estorbaría.
   */
  export function enter(picture: Picture, step: (part: number) => boolean): boolean {
    if (!loop || still.current || calm.on || performance.now() - seenAt < LEAST_SEEN_MS) return false;
    const box = root.getBoundingClientRect(), zero = { x: box.x + left, y: box.y + top }, to = poseFor(picture.full);
    if (!growing) small = loop.engine.phone.scale.at;
    growing = (engine) => {
      const part = Math.max(0, Math.min(1, (engine.phone.scale.at - small) / (to.scale - small)));
      if (step(part)) fill(picture, zero, engine, part);
      else growing = null;
    };
    loop.tell((engine) => engine.enter("phone", to));
    growing(loop.engine);
    return true;
  }

  /** La imagen encoge hasta la pantalla del celular de arcilla, que vuelve a su sitio con ella. */
  function shrink(engine: Engine, picture: Picture) {
    const { element, full, growing } = picture, box = root.getBoundingClientRect();
    engine.comeBack("phone", growing ? undefined : poseFor(full));
    const own: Picture = { ...picture, full: new DOMRect(full.x - box.x, full.y - box.y, full.width, full.height) }, from = engine.phone.scale.at;
    // Apenas había empezado a crecer: no hay nada que recoger.
    if (from < 1.05) return;
    Object.assign(element.style, {
      position: "absolute", zIndex: "1", pointerEvents: "none", transition: "none",
      left: `${own.full.x}px`, top: `${own.full.y}px`, width: `${full.width}px`, height: `${full.height}px`,
    });
    root.append(element);
    const end = () => {
      if (!returning) return;
      returning = null;
      element.remove();
      board.style.opacity = "";
      tell((engine) => engine.leave());
    };
    returning = (engine) => {
      const part = Math.min(1, (engine.phone.scale.at - 1) / (from - 1));
      if (part <= 0.004) return end();
      fill(own, { x: left, y: top }, engine, part);
      // El marco sale de los bordes de la ventana, por donde se fue.
      board.style.opacity = String(Math.min(1, 3 - 3 * part));
    };
    setTimeout(end, ARRIVE_MS);
  }

  /** El cable solo se vuelve a pintar si cambió: al parpadear o mirar, sigue igual. */
  function paintCable(engine: Engine) {
    const w = Math.round((site.ancho + 2 * loose) * u * ratio), h = Math.round((site.alto + SPILL + 2 * loose) * u * ratio);
    const look = [w, h, shift, vacant, shadow.color, engine.thick.at, engine.life.at, ...engine.bulges.map((b) => b.at), ...engine.knots.flatMap((k) => [k.x, k.y])]
      .map((v) => (typeof v === "number" ? v.toFixed(3) : v)).join();
    if (look === cable) return;
    cable = look;
    if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h];
    const g = canvas.getContext("2d")!;
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, w, h);
    g.translate((loose + shift) * u * ratio, loose * u * ratio);
    drawCable(g, engine, u * ratio, shadow);
    if (!vacant) return;
    // Nace en el borde del hueco, no encima.
    const k = u * ratio, [x, y] = site.celular;
    g.save();
    g.globalCompositeOperation = "destination-out";
    g.beginPath();
    g.roundRect((x - HOLE.width / 2) * k, (y - HOLE.height / 2) * k, HOLE.width * k, HOLE.height * k, HOLE.radius * k);
    g.fill();
    g.restore();
  }

  /** Con movimiento reducido solo se ve el resultado. */
  function tell(change: (engine: Engine) => void) {
    if (!loop) return;
    if (!still.current) return loop.tell(change);
    change(loop.engine);
    paint();
  }

  $effect(() => {
    if (!loop) return;
    const next = wish, now = { phone: !!phone, wired: !!phone || link !== "none", vacant }, instant = still.current;
    // Mientras siga la conexión, lo que cambie no estorba a la imagen que está creciendo.
    if (next.link === "none") growing = null;
    tell((engine) => {
      if (!growing && !returning) engine.leave();
      // Lo ponen en la pared, ya con su color: viene hacia ella y la cara se le enciende al llegar.
      if (now.phone && !seen.phone && !instant) {
        engine.phone.settle(next.phone);
        engine.phone.scale.at = 1.7;
      }
      engine.wish(next, instant);
    });
    seen = now;
  });

  $effect(() => {
    const quiet = calm.on;
    tell((engine) => (engine.calm = quiet));
  });

  // Lo que aparece o cambia de tamaño se coloca antes de que se vea.
  $effect(() => {
    if (!loop || !ready) return;
    void [phoneFigure, u, ratio, vacant, loose, dark.current];
    const style = getComputedStyle(root);
    shadow = { color: style.getPropertyValue("--sombra"), strength: Number(style.getPropertyValue("--fuerza-sombra")) };
    untrack(paint);
    // Con otro tamaño, las piezas escriben su estilo después de esto, y se llevan por delante lo pintado.
    void tick().then(() => pcFigure && paint());
    seenAt = Math.min(seenAt, performance.now());
  });

  /** El cable tampoco salta: sigue donde se veía, y desde ahí va adonde toque. */
  function pull({ plug, knots }: Engine, dx: number) {
    plug.x.at += dx;
    for (const knot of knots) [knot.x, knot.px] = [knot.x + dx, knot.px + dx];
  }

  $effect(() => {
    if (!loop || !ready) return;
    const box = root.getBoundingClientRect(), from = stood, given = handed, { engine } = loop;
    stood = { x: box.x + left, y: box.y + top, u, shift, site };
    if (settled) return;
    settled = true;
    if (given && !still.current) {
      const { from: old, picture } = given;
      if (old) {
        pull(old.engine, old.shift - shift);
        engine.carry(old.engine, { x: (old.x - stood.x) / u, y: (old.y - stood.y) / u, k: old.u / u });
      // La historia que quedó a medias al dejar de verse ya no viene a cuento.
      } else engine.wish(wish, true);
      if (picture) shrink(engine, picture);
      // La vista de la que se viene no enseñaba las figuras: que no salgan encima de lo que todavía se está yendo.
      else if (!old) root.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 160, delay: 90, fill: "backwards" });
      loose = ROOM;
      setTimeout(() => (loose = 0), ARRIVE_MS);
      return;
    }
    if (!follows || still.current || from.site !== site) return;
    pull(engine, from.shift - shift);
    board.animate([{ transform: `translate(${from.x - stood.x}px, ${from.y - stood.y}px) scale(${from.u / u})` }, { transform: "none" }],
      { duration: GLIDE_MS, easing: "cubic-bezier(0.3, 1.1, 0.4, 1)" });
  });

  // Y se mueve mientras esté puesto. Con movimiento reducido no hay reloj: `tell` pinta el resultado.
  $effect(() => {
    if (!loop || !ready || still.current) return;
    const shown = loop;
    untrack(() => shown.show(paint));
    return () => shown.hide(paint);
  });

  onMount(() => {
    mounted++;
    // Cuando ya tiene su tamaño: lo que se está yendo no se entera de los cambios.
    void tick().then(() => {
      // Con la letra muy grande aquí no se ven las figuras, y nadie recogió la imagen.
      if (!settled && handed?.picture) dissolve(handed.picture.element, handed.picture.full);
      parting = handed = null;
    });
    const here = () => {
      if (!loop || !u) return null;
      // Con lo que la esté moviendo.
      const { x, y } = board.getBoundingClientRect(), { a } = new DOMMatrix(getComputedStyle(board).transform);
      return { engine: loop.engine, x, y, u: u * a, shift };
    };
    locate = here;
    if (!ready) {
      const images = [...root.querySelectorAll("img")].map((image) => image.decode().catch(() => {}));
      void Promise.all(images).then(() => (ready = loaded = true));
    }
    return () => {
      mounted--;
      returning = null;
      if (locate === here) locate = null;
    };
  });

  /** Si lo olvidan, el celular se va como vino: hacia quien mira. */
  const lift = (_: Element) => ({ duration: still.current ? 0 : 260, css: (t: number) => `opacity: ${t}; transform: scale(${1.5 - 0.5 * t})` });

  // --- Lo que viaja y adónde miran

  type Way = "out" | "in" | null;
  const carry = (way: Way) => tell((engine) => { if (engine.plugged && way) engine.send(...(way === "out" ? [1, 0] : [0, 1])); });
  let carrying: Way = null;
  $effect(() => {
    const now: Way = sending ? "out" : receiving ? "in" : null, happy = pc === "feliz";
    if (still.current || calm.on) return;
    // El último llega con los dos contentos.
    carry(now ?? (happy ? carrying : null));
    carrying = now;
    if (!now) return;
    const timer = setInterval(() => carry(now), CARRY_MS);
    return () => clearInterval(timer);
  });

  $effect(() => {
    if (gaze === undefined) return;
    const box = gaze?.getBoundingClientRect();
    look(box ? { clientX: box.x + box.width / 2, clientY: box.y + box.height / 2 } : null);
    return () => look(null);
  });

  function look(at: { clientX: number; clientY: number } | null) {
    if (still.current || calm.on || !loop) return;
    const box = root.getBoundingClientRect();
    tell((engine) => {
      engine.look(at && { x: (at.clientX - box.x - left) / u, y: (at.clientY - box.y - top) / u });
      // Quien no responde o duerme no sigue al ratón.
      for (const { face, lookX, lookY } of [engine.pc, engine.phone]) if (face === "ausente" || face === "dormido") lookX.to = lookY.to = 0;
    });
  }
</script>

<svelte:window onpointermove={(e) => { if (gaze === undefined) look(e); }} />
<svelte:body onmouseleave={() => { if (gaze === undefined) look(null); }} />

<div class={["stage", { ready }]} bind:this={root} bind:clientWidth={width} bind:clientHeight={height}>
  <div class="site" bind:this={board} style:left="{left}px" style:top="{top}px">
    {#if vacant || parting?.vacant}
      <div class={["vacant hueco", { arrives: !parting }]} out:fade={{ duration: still.current ? 0 : 160 }} style:left="{(site.celular[0] - HOLE.width / 2) * u}px" style:top="{(site.celular[1] - HOLE.height / 2) * u}px"
        style:width="{HOLE.width * u}px" style:height="{HOLE.height * u}px" style:border-radius="{HOLE.radius * u}px"></div>
    {/if}
    <canvas class={{ gone: !wired }} bind:this={canvas} aria-hidden="true" style:left="{-loose * u}px" style:top="{-loose * u}px"
      style:width="{(site.ancho + 2 * loose) * u}px" style:height="{(site.alto + SPILL + 2 * loose) * u}px"></canvas>
    <div class={["piece plug", { gone: !wired }]} bind:this={plug}>
      <Shadow piece={connector} {u} />
      <img src="/figuras/{connector}.webp" alt="" draggable="false" decoding="sync" style={place(connector, u)} />
    </div>
    <Figure who="pc" face={faces.pc} {u} bind:this={pcFigure} />
    {#if phone || parting?.phone}
      <div class="layer" style:transform-origin="{site.celular[0] * u}px {site.celular[1] * u}px" out:lift>
        <Figure who="celular" face={faces.phone} {u} bind:this={phoneFigure} />
      </div>
    {:else if instead}
      <div class="instead" style:left="{(site.celular[0] - CARD / 2) * u}px" style:top="{((site.alto - CARD) / 2) * u}px" style:width="{CARD * u}px" style:height="{CARD * u}px">
        {@render instead()}
      </div>
    {/if}
    {#each { length: 3 }, i}
      <!-- svelte-ignore binding_property_non_reactive -->
      <div class="piece zed" bind:this={zeds[i]}><img src="/figuras/zeta.webp" alt="" draggable="false" style={place("zeta", u)} /></div>
    {/each}
    {#each STAGE.color.cuentas as color, i (color)}
      <!-- svelte-ignore binding_property_non_reactive -->
      <div class="piece bead" style:--c={color} bind:this={beads[i]}></div>
    {/each}
  </div>
</div>

<style>
  .stage { position: relative; min-width: 0; min-height: 0; opacity: 0; }
  .stage.ready { opacity: 1; transition: opacity var(--aparecer); }
  .site, canvas, .piece, .layer, .instead, .vacant { position: absolute; }
  .piece, .layer { left: 0; top: 0; }
  .site { pointer-events: none; transform-origin: 0 0; }
  .instead { pointer-events: auto; animation: arrive var(--soltar); }
  /* Más grande que los demás huecos, y también más hondo. */
  .vacant {
    box-shadow: inset 7px 11px 18px var(--sombreado), inset -2px -3px 7px light-dark(rgb(255 255 255 / 0.5), rgb(255 255 255 / 0.07));
  }
  .vacant.arrives { animation: arrive 200ms ease-out; }
  @keyframes arrive { from { opacity: 0; transform: scale(0.85); } }
  .piece { will-change: transform; }
  .piece :global(img) { position: absolute; max-width: none; -webkit-user-drag: none; }
  canvas, .plug { transition: opacity var(--aparecer); }
  .gone, .zed { opacity: 0; }
  .bead {
    border-radius: 50%;
    background: radial-gradient(circle at 32% 28%, rgb(255 255 255 / 0.5), transparent 45%), var(--c);
    box-shadow: inset -1px -1.5px 3px rgb(60 40 90 / 0.28), 1px 3px 4px var(--sombreado);
  }
</style>
