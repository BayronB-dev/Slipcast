<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { prefersReducedMotion as still } from "svelte/motion";
  import type { AppRequest, PairingProblem } from "../lib/contract";
  import { HELPERS } from "../lib/features";
  import { say } from "../lib/language.svelte";
  import type { Joining, Model } from "../lib/model";
  import { pairingText, wrongNumberText, type Notice } from "../lib/texts";
  import ClayIcon from "../parts/ClayIcon.svelte";
  import Code from "../parts/Code.svelte";
  import Digits, { toss, TOSS_MS } from "../parts/Digits.svelte";
  import Icon from "../parts/Icon.svelte";
  import { leaves } from "../parts/leave";
  import Stage from "../parts/Stage.svelte";

  interface Props {
    model: Model;
    /** Cuenta los celulares que lo han pedido: lo escrito para uno no vale para el siguiente. */
    asked: number;
    request: (request: AppRequest) => void;
    go: (view: "home" | "cable" | "television") => void;
  }
  let { model, asked, request, go }: Props = $props();

  // --- En qué se está

  /** Hecho para repartirse, es un enlace a la página de la que se descarga la app. La app también lo entiende. */
  const code = $derived(model.invite);
  /** Ya se enseñó un código desde que se pidió: si falta y nadie dice por qué, se lo llevó otra ventana. */
  let had = $state(false);
  $effect(() => {
    if (code) had = true;
  });
  function begin() {
    had = false;
    request({ t: "begin_pairing" });
  }
  onMount(() => {
    begin();
    return () => request({ t: "cancel_pairing" });
  });

  type Moment = Joining | { step: "code" } | { step: "over"; why: PairingProblem | null };
  const next = $derived.by((): Moment => {
    if (model.joining) return model.joining;
    if (model.problem || (had && !code && !model.paired)) return { step: "over", why: model.problem };
    return { step: "code" };
  });
  /** Un celular puede quitarle el sitio a otro: uno termina y el otro empieza a la vez, y el motivo solo estorbaría. */
  const HANDOVER_MS = 150;
  // svelte-ignore state_referenced_locally
  let moment = $state.raw(next);
  $effect.pre(() => {
    const to = next, was = untrack(() => moment.step);
    if (to.step !== "over" || was === "over" || was === "code") return void (moment = to);
    const timer = setTimeout(() => (moment = to), HANDOVER_MS);
    return () => clearTimeout(timer);
  });

  /** Ya no se atiende a nadie: para seguir hay que pedir otro código. */
  const closed = $derived(moment.step === "over" && !code);
  /** En esta cuenta de Windows no hay nada que hacer aquí, tampoco por cable. */
  const denied = $derived(moment.step === "over" && moment.why === "not_admin");
  const number = $derived(moment.step === "number" ? moment : null);
  /** De tres intentos, alguno falló. Mientras se comprueba otro número sigue siendo verdad. */
  const wrong = $derived(!!number && number.left < 3);
  /** El celular contesta en unas centésimas: que se está comprobando solo se dice si tarda. */
  const SLOW_MS = 800;
  let slow = $state(false);
  $effect(() => {
    slow = false;
    if (!number?.checking) return;
    const timer = setTimeout(() => (slow = true), SLOW_MS);
    return () => clearTimeout(timer);
  });

  // --- Lo que se dice

  const words = $derived.by((): Notice => {
    switch (moment.step) {
      case "number":
        return {
          title: say(`“${moment.name}” quiere unirse`, `“${moment.name}” wants to pair`),
          help: slow ? say("Comprobando el número.", "Checking the number.") : wrong ? wrongNumberText(moment.left) : say("Escribe el número que ves en él.", "Type the number you see on it."),
        };
      case "accept":
        return {
          title: say("Acepta el aviso de Windows", "Accept the Windows message"),
          help: say(
            `“${moment.name}” espera tu respuesta. Comprueba que en él diga que falta aceptar.`,
            `“${moment.name}” is waiting for your answer. Check that it says it's waiting for you to accept.`,
          ),
        };
      case "over":
        return pairingText(moment.why, closed);
      case "code":
        return {
          title: say("Une tu celular", "Pair your phone"),
          help: model.plugged
            ? say(
              "Hay un celular enchufado: prepáralo por cable o escanea el código con la cámara para descargar Slipcast.",
              "There's a phone plugged in: set it up with the cable, or scan the code with its camera to download Slipcast.",
            )
            : code?.startsWith("https:")
              ? say(
                "Escanea este código con la cámara del celular y descarga Slipcast. Si ya la tiene, ábrela y escanéalo desde ella.",
                "Scan this code with your phone's camera and download Slipcast. If it's already installed, open it and scan the code from there.",
              )
              : say(
                "Abre Slipcast en el celular y escanea este código. Si no puedes, elige este PC en el celular.",
                "Open Slipcast on the phone and scan this code. If you can't, choose this PC on the phone.",
              ),
        };
    }
  });
  /** Lo que se cambia de una vez, con su propio título. */
  const page = $derived(moment.step === "over" ? words.title : moment.step);

  /** Para un lector de pantalla: dice lo que recibe el foco, y de lo demás no se entera. */
  let said = $state("");
  let before: { page: string; help: string } | null = null;
  let followed = false;
  $effect(() => {
    const now = { page, help: words.help }, last = before;
    before = now;
    if (!last || (now.page === last.page && now.help === last.help)) return;
    // Al pedir el número, el campo recibe el foco y ya dice el título y la ayuda.
    said = now.page === last.page || followed ? now.help : now.page === "number" ? "" : `${words.title}. ${now.help}`;
    followed = false;
  });
  /** Lo que tenía el foco acaba de irse: sigue en el título nuevo. Si está en otra cosa, no se le quita. */
  const follow = (title: HTMLElement) => {
    const at = document.activeElement;
    if (!before || (at && at !== document.body && !at.closest("[inert]"))) return;
    title.focus({ preventScroll: true });
    followed = true;
  };

  // --- Cómo llega y se va cada cosa

  /** Dónde quedan el PC y, en el inicio, el celular, vistos desde la ficha: en centésimas de su lado, y a qué tamaño. */
  const PC = [94, -34, 0.12], PHONE = [7, -38, 0.18];
  const towards = ([x, y, size]: number[], part = 1) => `translate(${x * part}%, ${y * part}%) scale(${1 - (1 - size) * part})`;
  /** El código sale del PC y vuelve a él. */
  const fromPc = (_: Element) => ({
    duration: still.current ? 0 : 420, easing: cubicOut, css: (t: number, u: number) => `transform: ${towards(PC, u)}; opacity: ${Math.min(1, 5 * t)}`,
  });
  /** Al unirse, su sitio lo ocupa el celular, que llega por delante. */
  const away = () => ({ frames: [{}, { transform: towards(model.paired ? PHONE : PC) }], ms: 260 });
  /** Ya está en su sitio. El cable que sale de detrás no puede verse antes. */
  let landed = $state(false);

  /** La casilla en la que caerá la próxima cifra: el PC la mira. */
  let slot = $state<HTMLElement | null>(null);
  /** Que se diga que no, que se pida en otra ventana o que pase el rato no es que algo falle. */
  const failed = $derived(moment.step === "over" && !!moment.why && moment.why !== "declined" && !(closed && moment.why === "expired"));

  const arrive = (_: Element) => ({
    duration: still.current ? 0 : 220, easing: cubicOut, css: (t: number, u: number) => `transform: translateY(${10 * u}px); opacity: ${t}`,
  });
  /** Si el número era ese, las fichas se hunden en la pared, y con ellas sus huecos; si no, se caen. Lo demás se va sin más. */
  const leave = (page: Element) => {
    if (!page.querySelector("input") || still.current) return { duration: 0 };
    if (moment.step === "accept") return { duration: 260, css: (_: number, u: number) => `--hondo: ${Math.min(1, 2 * u)}; opacity: ${Math.min(1, 1.6 * (1 - u))}` };
    return {
      duration: TOSS_MS,
      css: (_: number, u: number) => {
        const { shake, drop } = toss(u);
        return `--sacude: ${shake}px; --cae: ${drop}; opacity: ${1 - drop}`;
      },
    };
  };
</script>

<!-- Pulsar la pared no le quita el foco al número. -->
<svelte:window onmousedown={(e) => { if (number && !(e.target as Element).closest("button, input")) e.preventDefault(); }} />

<div class="pair">
  <div class="place">
    <div class="hueco"></div>
    {#if code}
      <div class="card" in:fromPc out:fromPc onintrostart={() => (landed = false)} onintroend={() => (landed = true)} {@attach leaves(away)}>
        <Code text={code} />
      </div>
    {/if}
  </div>

  <Stage alone pc={wrong || failed ? "preocupado" : "despierto"} link={code && landed ? "searching" : "none"} gaze={number ? slot : moment.step === "accept" ? null : undefined} />

  <main>
    {#key page}
      <div class="step" in:arrive out:leave>
        {#if number}
          <!-- El nombre lo escribe el otro equipo: va en su propia línea, y por largo que sea no se lleva lo demás. -->
          <h1 id="quien">“<bdi>{number.name}</bdi>”<br />{say("quiere unirse", "wants to pair")}</h1>
          <p class="nota large" id="que">{words.help}</p>
          <Digits label="quien" help="que" {asked} left={number.left} checking={number.checking} bind:slot
            done={(digits) => request({ t: "pairing_number", digits })} />
        {:else}
          <h1 tabindex="-1" {@attach follow}>{words.title}</h1>
          <p class="nota large">{words.help}</p>
          {#if moment.step !== "accept" && !denied}
            <div class="actions">
              {#if closed}
                <button class="boton arcilla" onclick={begin}>{say("Otro código", "New code")}</button>
              {:else}
                <button class={["cable", model.plugged ? "boton arcilla calido" : "accion"]} onclick={() => go("cable")}>
                  <ClayIcon name="cable" size={32} />{say("Preparar por cable", "Set up with a cable")}</button>
                {#if HELPERS}
                  <button class="accion" onclick={() => go("television")}><Icon name="tv" />{say("Preparar un televisor", "Set up a TV")}</button>
                {/if}
              {/if}
            </div>
          {/if}
        {/if}
      </div>
    {/key}
  </main>
  <p class="oculto" role="status">{said}</p>
</div>

<footer>
  <button class="accion" onclick={() => go("home")}><Icon name="back" />{say("Volver", "Back")}</button>
  {#if model.state}<p class="nota">{say(`Este PC se llama ${model.state.name}`, `This PC is called ${model.state.name}`)}</p>{/if}
</footer>

<style>
  /* El código manda: ocupa todo el alto que haya, para que se lea de lejos. A su lado, el PC del que sale y
     lo que hay que hacer. */
  .pair {
    --pie: 61px;
    --orilla: clamp(16px, 4cqw, 40px);
    --entre: clamp(16px, 3.6cqw, 40px);
    /* Por estrecha que sea la ventana, a las palabras les quedan 150 px. */
    --lado: min(100cqh - var(--pie) - 40px, 31cqw + 157px, 600px, 100cqw - 2 * var(--orilla) - var(--entre) - 150px);
    display: grid;
    grid-template: minmax(0, 1fr) auto / var(--lado) minmax(0, 420px);
    justify-content: center;
    column-gap: var(--entre);
    height: min(100%, var(--lado) + 90px);
    margin: auto 0;
    padding: 0 var(--orilla);
  }
  .place { position: relative; z-index: 1; grid-row: 1 / -1; align-self: center; height: var(--lado); }
  /* De donde sale la ficha y adonde vuelve. Más grande que los demás huecos, y también más hondo. */
  .hueco {
    position: absolute;
    inset: 2.5%;
    border-radius: 8%;
    box-shadow: inset 7px 11px 18px var(--sombreado), inset -2px -3px 7px light-dark(rgb(255 255 255 / 0.5), rgb(255 255 255 / 0.07));
  }
  .card { position: relative; height: 100%; }
  main, .step { display: grid; grid-template-columns: minmax(0, 1fr); }
  /* Quepa lo que quepa, el PC no cambia de tamaño a cada paso. */
  main { min-height: 212px; padding-bottom: 20px; }
  @container (max-width: 800px) {
    main { min-height: 222px; }
  }
  .step { grid-area: 1 / 1; align-content: start; gap: var(--e1); }
  /* Lo que se va deja de leerse enseguida: en su sitio ya está lo nuevo. Las fichas se caen por delante. */
  .step:global([inert]) { z-index: 1; }
  .step:global([inert]) > :is(h1, p) { visibility: hidden; }
  h1 { font-size: clamp(24px, 3.4cqw, 30px); line-height: 1.14; text-wrap: balance; }
  .step > p { text-wrap: pretty; }
  bdi { display: inline-block; max-width: calc(100% - 1em); overflow: hidden; vertical-align: bottom; white-space: nowrap; text-overflow: ellipsis; }
  .actions { flex-wrap: wrap; }
  /* Si la ventana es estrecha, su texto va en varias líneas y el botón crece con él. */
  .cable { text-align: start; }
  .cable.boton { height: auto; min-height: 50px; padding: 5px 22px 5px 14px; line-height: 20px; }
  .step > :global(.digits) { margin-top: var(--e3); }

  /* Con la letra muy grande el PC no cabe: mandan el código y las palabras. */
  @container (max-height: 400px) or (max-width: 560px) {
    .pair { grid-template-rows: minmax(0, 1fr); height: 100%; }
    .pair > :global(.stage) { display: none; }
    /* Llega hasta los bordes para no recortar la sombra de los botones. */
    main {
      align-content: safe center;
      min-height: 0;
      margin: 0 calc(-1 * var(--orilla)) 0 -16px;
      padding: 12px var(--orilla) 12px 16px;
      overflow-y: auto;
      scrollbar-width: thin;
      scrollbar-color: var(--linea) transparent;
    }
    /* «administrador» no se puede partir. */
    h1 { font-size: min(21px, 5.6cqw); }
    .actions { margin-top: var(--e2); }
    .cable.boton { padding-inline: 14px; }
  }
</style>
