<script lang="ts">
  import { onMount, tick } from "svelte";
  import { prefersReducedMotion as still } from "svelte/motion";
  import { fly } from "svelte/transition";
  import type { Bridge } from "./lib/bridge";
  import type { DeviceId } from "./lib/contract";
  import { anticipate, initialModel, isOver, pickDevice, reduce, type Model } from "./lib/model";
  import Calm from "./parts/Calm.svelte";
  import { sendOff } from "./parts/leave";
  import Notice from "./parts/Notice.svelte";
  import Cable from "./views/Cable.svelte";
  import Home from "./views/Home.svelte";
  import Pair from "./views/Pair.svelte";
  import PowerWarning from "./views/PowerWarning.svelte";
  import Settings, { type Section } from "./views/Settings.svelte";
  import Television from "./views/Television.svelte";

  type View = "home" | "pair" | "cable" | "television" | "settings";
  interface Props {
    bridge: Bridge;
    start?: View;
    startSection?: Section;
  }
  let { bridge, start = "home", startSection = "devices" }: Props = $props();

  /**
   * Lo mismo que `model`, para calcular lo siguiente. Una vista que se desmonta también pide cosas,
   * y ahí Svelte todavía enseña el `model` de antes: partir de él desharía el último cambio.
   */
  let latest = initialModel;
  let model = $state.raw(latest);
  const update = (next: Model) => (model = latest = next);
  // svelte-ignore state_referenced_locally
  let view = $state<View>(start);
  // svelte-ignore state_referenced_locally
  let section = $state<Section>(startSection);
  /** A dónde se vuelve desde el cable y desde el televisor: a cada una se llega desde varios sitios. */
  let origin = $state<View>("home");
  /** Ya se cambió de vista. Al abrir la ventana no se trae nada: sale puesta, y se puede pulsar en cuanto se ve. */
  let moved = $state(false);
  /** Se viene de una vista que no enseña la escena: aquí aparece, en vez de seguir donde estaba. */
  let fresh = $state(false);
  let chosen = $state<DeviceId | null>(null);
  /** El que se acaba de unir. Se celebra un momento, y después se dice cómo está. */
  let joined = $state.raw<{ id: DeviceId; celebrating: boolean } | null>(null);
  const CELEBRATE_MS = 12_000;
  /** Sin la nube, el servicio busca a los celulares cada minuto: hasta entonces, que uno no aparezca no quiere decir que no esté. */
  const LOOK_MS = 65_000;
  $effect(() => {
    if (!joined) return;
    const { id, celebrating } = joined;
    const timer = setTimeout(() => (joined = celebrating ? { id, celebrating: false } : null), celebrating ? CELEBRATE_MS : LOOK_MS - CELEBRATE_MS);
    return () => clearTimeout(timer);
  });
  let now = $state(Date.now());
  /** Cuántos celulares han pedido el número. */
  let asked = $state(0);
  let frame: HTMLElement;
  /** Los que la persona canceló: su fallo no es noticia. */
  const cancelled = new Set<number>();

  const device = $derived(pickDevice(model.state, chosen));
  const powerSeconds = $derived(model.power ? Math.ceil((model.power.endsAt - now) / 1000) : 0);
  const counting = $derived(!!model.power);
  /** La que se ve. Sin servicio no se puede unir a nadie: se espera en el inicio, que dice lo que pasa. */
  const shown = $derived.by((): View | "power" => {
    if (model.power) return "power";
    if (view === "settings") return model.state ? view : "home";
    return model.service === "ready" ? view : "home";
  });

  onMount(() => {
    bridge.connect((event) => {
      if (event.t === "file" && cancelled.has(event.transfer)) return;
      // Venía de camino cuando se salió de la pantalla del código. Por cable, solo se pide en el último paso.
      if (event.t === "pairing_confirm" && view !== "pair" && !latest.cable?.steps.some(([step, state]) => step === "pair" && state === "active")) return;
      now = Date.now();
      // Se cuenta aquí porque dos avisos seguidos pueden llegar juntos a la vista.
      if (event.t === "pairing_ask" && latest.joining?.step !== "number") asked++;
      update(reduce(latest, event, now));
      // Unir uno, con el código o por cable, no se deja a medias.
      if (event.t === "show_pairing" && !["home", "pair", "cable"].includes(view)) go("home");
      if (event.t === "pairing_ended" && event.paired) {
        // La preparación por cable todavía tiene que contar cómo quedó todo.
        if (view === "pair") turn("home");
        // Puede haber otro con ese nombre: el mismo celular, de antes de reinstalar Slipcast en él.
        const named = latest.state?.devices.filter((d) => d.name === event.paired) ?? [];
        chosen = named.toSorted((a, b) => b.last_seen_ms - a.last_seen_ms)[0]?.id ?? null;
        if (chosen) joined = { id: chosen, celebrating: true };
      }
    });
  });

  $effect(() => {
    const clock = setInterval(() => {
      now = Date.now();
      // Si nadie avisa de que se canceló, el aviso no se queda para siempre.
      if (latest.power && now > latest.power.endsAt + 5000) update({ ...latest, power: null });
    }, counting ? 250 : 30_000);
    return () => clearInterval(clock);
  });

  const request: Bridge["request"] = (what) => {
    if (what.t === "cancel_file") cancelled.add(what.transfer);
    update(anticipate(latest, what));
    bridge.request(what);
  };

  function turn(to: View) {
    sendOff(frame);
    moved = true;
    fresh = view === "settings" || view === "television";
    view = to;
  }

  function go(to: View) {
    if (to === "cable" || to === "television") origin = view;
    turn(to);
    update({ ...latest, invite: null, joining: null, problem: null, plugged: false, paired: null, cable: null });
  }

  // Al cambiar de vista desaparece el botón que tenía el foco. Sin esto, quien usa el teclado
  // volvería al principio y un lector de pantalla no diría nada.
  // svelte-ignore state_referenced_locally
  let before: string = shown;
  $effect(() => {
    if (shown === before) return;
    before = shown;
    void tick().then(() => {
      // Si la vista ya puso el foco donde hay que escribir o pulsar, ahí se queda.
      const title = shown !== "power" && !frame.contains(document.activeElement) && frame.querySelector("h1");
      if (!title) return;
      title.tabIndex = -1;
      title.focus({ preventScroll: true });
    });
  });

  /** Un paso atrás. */
  const back = () => go(view === "cable" || view === "television" ? origin : "home");

  /** Quita el aviso que se está leyendo en el inicio. Si detrás esperaba otro, sale ahora. */
  function dismiss() {
    const files = latest.files.filter((f) => !isOver(f));
    update(files.length < latest.files.length ? { ...latest, files } : { ...latest, paired: null });
  }

  const forgive = () => update({ ...latest, error: null });
  // Aparte del modelo, que cambia muchas veces por segundo: el plazo empezaría de nuevo cada vez.
  const error = $derived(model.error);
  const saved = $derived(model.saved);
  $effect(() => {
    if (!error) return;
    const timer = setTimeout(forgive, 10_000);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    if (!saved) return;
    const timer = setTimeout(() => update({ ...latest, saved: false }), 3000);
    return () => clearTimeout(timer);
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key !== "Escape") return;
    if (model.power) request({ t: "cancel_power" });
    else if (view !== "home") back();
  }}
  oncontextmenu={(e) => { if (!(e.target as Element).closest("input, .selectable")) e.preventDefault(); }} />

<!-- Mientras alguien mira este PC, una animación continua sería video que enviar sin parar. -->
<Calm when={!!model.state?.devices.some((d) => d.viewing_pc)} />

<div class={["window", { moved, fresh }]} bind:this={frame}>
  {#if model.power}
    <PowerWarning action={model.power.action} firmware={model.power.firmware} seconds={powerSeconds} {request} />
  {:else if shown === "settings" && model.state}
    <Settings {model} ui={model.state} {now} {request} {go} bind:section />
  {:else if shown === "pair"}
    <Pair {model} {asked} {request} {go} />
  {:else if shown === "cable"}
    <Cable {model} {request} {go} />
  {:else if shown === "television"}
    <Television {model} {request} leave={() => go("home")} {back} />
  {:else}
    <Home {model} {device} {joined} {now} {request} choose={(id) => (chosen = id)} {go} {dismiss} />
  {/if}
  {#if error && !model.power}
    <div class="error" transition:fly={{ y: -24, duration: still.current ? 0 : 260 }}>
      <Notice who="pc" face="preocupado" title={error} urgent>
        {#snippet actions()}<button class="accion" onclick={forgive}>Entendido</button>{/snippet}
      </Notice>
    </div>
  {/if}
</div>

<style>
  .window {
    container-type: size;
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    grid-auto-rows: auto;
    height: 100dvh;
    overflow: hidden;
  }
  /* Baja desde arriba y tapa lo que haya: puede salir en cualquier vista. El contorno solo se ve en alto contraste. */
  .error { position: absolute; inset: 12px 28px auto; border-radius: var(--r-fila); outline: 2px solid transparent; background: var(--hoja); box-shadow: 4px 8px 16px var(--sombreado), 0 0 0 1px var(--linea); }

  /* Al cambiar de vista, lo nuevo sube a su sitio. Desde el primer instante ya se puede pulsar: una
     transición que funda una vista con otra se comería los clics mientras durase. */
  .moved :global(:is(.data, .form, .settings > nav, .content, .pair > main)), .window :global(.strip) { animation: arrive 240ms cubic-bezier(0.2, 0.9, 0.3, 1); }
  .moved :global(footer) { animation: appear 160ms; }
  /* Sin tapar de golpe al celular que hubiera ahí, que se está yendo. */
  .moved :global(.place > .hueco) { animation: appear 160ms 90ms backwards; }
  /* La escena sigue ahí de una vista a otra, salvo que se venga de una que no la tiene. */
  .fresh :global(.stage) { animation: appear 160ms; }
  @keyframes arrive { from { opacity: 0; transform: translateY(10px); } }
  @keyframes appear { from { opacity: 0; } }

  /* Las tres partes de cada vista con escena, siempre en el mismo sitio: al pasar de una a
     otra solo cambia lo que cuentan. */
  .window :global(.data) { display: grid; grid-auto-rows: max-content; align-content: start; gap: var(--e1); min-height: 164px; padding: 0 40px 28px; }
  /* Sin pie, su hueco se conserva. */
  .window :global(.data:last-child) { padding-bottom: 89px; }
  .window :global(.nota.large) { font-size: 16px; line-height: 24px; text-wrap: pretty; }
  .window :global(.actions) { display: flex; align-items: center; gap: 14px; min-height: 50px; margin-top: var(--e4); }
  .window :global(.actions > .accion:first-child) { margin-left: calc(-1 * var(--e3)); }
  /* Una ranura en la pared lo separa del resto. */
  .window :global(footer) {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: var(--e2) 28px;
    border-top: 1px solid var(--linea);
    box-shadow: inset 0 1px 0 light-dark(rgb(255 255 255 / 0.55), rgb(255 255 255 / 0.03));
  }
  .window :global(footer .nota) { margin-left: auto; }
  /* Con la letra muy grande, el pie manda sobre lo que hay encima, que se desplaza. */
  @container (max-height: 400px) or (max-width: 560px) {
    .window :global(.data) { min-height: 0; }
  }
</style>
