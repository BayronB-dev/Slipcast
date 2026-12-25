<script lang="ts" module>
  import { cubicIn } from "svelte/easing";

  /** No era ese número: las fichas se sacuden y después se caen. `u`, de 0 a 1, es lo que va pasando. */
  export const toss = (u: number) => ({ shake: u < 0.5 ? Math.sin(u * 12 * Math.PI) * 6 * (1 - u) : 0, drop: cubicIn(Math.max(0, 2 * u - 1)) });
  export const TOSS_MS = 620;
</script>

<script lang="ts">
  import { untrack } from "svelte";
  import { backOut } from "svelte/easing";
  import { prefersReducedMotion as still } from "svelte/motion";
  import { chosen, digitsOf, EMPTY, erase, go, LENGTH, selection, spaced, write, type Writing } from "../lib/digits";

  interface Props {
    /** Cambia con cada celular que lo pide. */
    asked: number;
    /** Intentos que le quedan. */
    left: number;
    /** Ya se enviaron: hasta que contesten no se tocan. */
    checking: boolean;
    /** Las seis, en cuanto está la última. */
    done: (digits: string) => void;
    /** Los `id` de lo que se pide y de su explicación. */
    label: string;
    help: string;
    /** La casilla en la que caerá la próxima, o ninguna. */
    slot?: HTMLElement | null;
  }
  let { asked, left, checking, done, label, help, slot = $bindable(null) }: Props = $props();

  let field: HTMLInputElement;
  const slots: HTMLElement[] = $state([]);
  let now = $state.raw<Writing>(EMPTY);
  /** Se están tirando las seis, no borrando una. */
  let wrong = false;

  function put(next: Writing) {
    now = next;
    field.value = spaced(next.digits);
    field.setSelectionRange(...selection(next));
  }

  /** El mismo número no se envía dos veces, pase lo que pase con el campo. */
  function change(next: Writing) {
    if (checking) return;
    const complete = next.digits.length === LENGTH && next.digits !== now.digits;
    wrong = false;
    put(next);
    if (complete) done(next.digits);
  }

  /** Lo que hay en el campo y lo que se eligió en él, que también se hace con Mayúsculas y las flechas. */
  const current = () => chosen(field.value, field.selectionStart ?? 0, field.selectionEnd ?? 0);

  // Otro intento, u otro celular: se empieza de cero y con el foco aquí.
  const round = $derived(`${asked}, ${left}`);
  $effect(() => {
    void round;
    untrack(() => {
      wrong = now.digits.length === LENGTH;
      put(EMPTY);
      field.focus();
    });
  });

  $effect(() => {
    slot = checking ? null : (slots[Math.min(now.from, LENGTH - 1)] ?? null);
    return () => (slot = null);
  });

  function onbeforeinput(e: InputEvent) {
    // Lo que se está componiendo no se puede cambiar a medias: se ordena al terminar.
    if (!e.cancelable) return;
    e.preventDefault();
    if (e.inputType.startsWith("delete")) change(erase(current(), e.inputType.endsWith("Forward")));
    else change(write(current(), e.data ?? e.dataTransfer?.getData("text") ?? ""));
  }

  function tidy(e: Event) {
    if ("isComposing" in e && e.isComposing) return;
    const { digits } = current();
    if (digits !== now.digits) change(write(EMPTY, digits));
    put(now);
  }

  const KEYS: Record<string, (now: Writing) => number> = {
    ArrowLeft: ({ from }) => from - 1, ArrowRight: ({ from }) => from + 1, Home: () => 0, End: ({ digits }) => digits.length,
  };
  function onkeydown(e: KeyboardEvent) {
    if (!(e.key in KEYS) || e.shiftKey || e.ctrlKey || e.altKey) return;
    e.preventDefault();
    change(go(now, KEYS[e.key](now)));
  }

  /** Se pulsa una casilla, no un punto del texto. */
  function onmousedown(e: MouseEvent) {
    if (e.button) return;
    e.preventDefault();
    field.focus();
    const pressed = slots.findIndex((slot) => e.clientX < slot.getBoundingClientRect().right);
    change(go(now, pressed < 0 ? LENGTH : pressed));
  }

  // --- Mientras se pide el número, las cifras son para aquí aunque el foco esté en otro sitio.

  /** Se están yendo: ya no se pide ninguno. */
  const over = () => !!field.closest("[inert]");
  function onwindowkey(e: KeyboardEvent) {
    if (e.target !== field && /^\d$/.test(e.key) && !e.ctrlKey && !e.altKey && !e.metaKey && !over()) field.focus();
  }
  function onwindowpaste(e: ClipboardEvent) {
    const text = e.clipboardData?.getData("text") ?? "";
    if (e.target === field || !digitsOf(text) || over()) return;
    field.focus();
    change(write(now, text));
  }

  // --- Las fichas

  const fall = (_: Element) => ({
    duration: still.current ? 0 : 300, easing: backOut,
    css: (t: number, u: number) => `transform: translateY(${-46 * u}px) scale(${1 + 0.35 * u}) rotate(${-9 * u}deg); opacity: ${Math.min(1, t * 3)}`,
  });
  /** Borrar una la despega; un número que no era las sacude y las tira. */
  const leave = (_: Element, i: number) => {
    if (still.current) return { duration: 0 };
    if (!wrong) return { duration: 140, css: (t: number, u: number) => `transform: scale(${1 + 0.3 * u}); opacity: ${t}` };
    return {
      duration: TOSS_MS,
      css: (_: number, u: number) => {
        const { shake, drop } = toss(u);
        return `transform: translate(${shake}px, ${74 * drop}px) rotate(${(i % 2 ? 16 : -16) * drop}deg); opacity: ${1 - drop}`;
      },
    };
  };
</script>

<svelte:window onkeydown={onwindowkey} onpaste={onwindowpaste} />
<svelte:document onselectionchange={() => { if (document.activeElement === field) now = { ...current(), digits: now.digits }; }} />

<div class="digits">
  <input class="field" type="text" inputmode="numeric" autocomplete="off" spellcheck="false" readonly={checking} bind:this={field}
    aria-labelledby={label} aria-describedby={help} {onbeforeinput} {onkeydown} {onmousedown}
    oninput={tidy} oncompositionend={tidy} />
  <div class="slots" aria-hidden="true">
    {#each { length: LENGTH }, i}
      <span class={["slot hueco", { here: !checking && i >= now.from && i < Math.max(now.to, now.from + 1) }]} bind:this={slots[i]}>
        {#each [...now.digits.slice(i, i + 1)] as digit (digit)}
          <span class="tile arcilla" in:fall out:leave={i}>{digit}</span>
        {/each}
      </span>
    {/each}
  </div>
</div>

<style>
  .digits { container-type: inline-size; position: relative; max-width: 336px; }
  /* De tres en tres, como se leen en el celular. */
  .slots { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)) 4px repeat(3, minmax(0, 1fr)); gap: 7px; }
  .slot { display: grid; aspect-ratio: 5 / 6; border-radius: min(13px, 5cqi); }
  .slot:nth-child(4) { grid-column: 5; }
  .tile {
    --c: var(--crema);
    --d: calc(var(--d-ficha) * (1 - 0.8 * var(--hondo, 0)));
    grid-area: 1 / 1;
    display: grid;
    place-items: center;
    margin: 3px;
    border-radius: min(11px, 4cqi);
    font: 720 clamp(16px, 10cqi, 28px)/1 var(--fuente);
    font-variant-numeric: tabular-nums;
    /* Cuando se van con la página, las mueve ella. */
    translate: var(--sacude, 0) calc(var(--hondo, 0) * 2px + var(--cae, 0) * 74px);
    scale: calc(1 - 0.08 * var(--hondo, 0));
  }
  /* El campo de verdad va encima, sin verse: ahí se escribe, se pega y escucha el lector de pantalla. */
  .field {
    position: absolute;
    inset: 0;
    z-index: 1;
    width: 100%;
    padding: 0;
    border: 0;
    outline: none;
    background: none;
    color: transparent;
    caret-color: transparent;
    font: var(--t-cuerpo);
    cursor: text;
    user-select: text;
    forced-color-adjust: none;
  }
  .field::selection { background: none; }
  .field:focus ~ .slots > .here { outline: 3px solid var(--tinta); outline-offset: 1px; }
</style>
