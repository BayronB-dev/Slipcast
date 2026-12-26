<script lang="ts">
  import { quadIn, quadOut } from "svelte/easing";
  import { prefersReducedMotion as still } from "svelte/motion";
  import { encode } from "uqr";
  import { say } from "../lib/language.svelte";

  let { text }: { text: string } = $props();

  // Lo que manda es el lado de cada cuadro: el código, con los menos posibles, y la corrección que
  // quepa sin añadir ninguno. Y sin adornos: con las esquinas redondeadas, varios lectores no lo encuentran.
  const code = $derived(encode(text, { ecc: "L", boostEcc: true, border: 0 }));

  /** Cada fila como tramos horizontales: un solo trazo y sin rendijas entre cuadros. */
  const squares = $derived.by(() => {
    let path = "";
    code.data.forEach((row, y) => {
      for (let x = 0; x < code.size; x++) {
        if (!row[x]) continue;
        const start = x;
        while (row[x + 1]) x++;
        path += `M${start} ${y}h${x + 1 - start}v1h${start - x - 1}z`;
      }
    });
    return path;
  });

  const HALF_MS = 150;
  /** Al cambiar, la ficha se da la vuelta: la de antes se pone de canto y desde ahí llega la nueva. */
  const turn = (_: Element, edge: number) => {
    const now = still.current ? 0 : HALF_MS;
    return {
      duration: now,
      delay: edge < 0 ? now : 0,
      easing: edge < 0 ? quadOut : quadIn,
      css: (t: number) => `transform: perspective(1800px) rotateY(${edge * (1 - t)}deg)`,
    };
  };
</script>

<div class="code" role="img" aria-label={say("Código para unir el celular", "Code to pair the phone")}>
  {#key text}
    <div class="frame arcilla" in:turn={-90} out:turn={90}>
      <svg viewBox="-3 -3 {code.size + 6} {code.size + 6}" aria-hidden="true"><path d={squares} shape-rendering="crispEdges" /></svg>
    </div>
  {/key}
</div>

<style>
  .code { display: grid; height: 100%; }
  .frame {
    --c: var(--crema);
    grid-area: 1 / 1;
    min-width: 0;
    min-height: 0;
    padding: 3.33%;
    border-radius: 9%;
    /* En alto contraste también: parte del margen del código es suyo. */
    forced-color-adjust: none;
  }
  /* Claro también en modo oscuro: muchos lectores no entienden un código invertido. De los cuatro
     cuadros de margen que piden, tres van aquí y el resto lo pone el marco, igual de claro. */
  svg {
    display: block;
    width: 100%;
    height: 100%;
    border-radius: 6%;
    background: #fffdf8;
    box-shadow: inset 2px 3px 5px rgb(84 74 140 / 0.28), inset -1px -1px 3px rgb(255 255 255 / 0.9);
  }
  path { fill: var(--sobre-color); }
</style>
