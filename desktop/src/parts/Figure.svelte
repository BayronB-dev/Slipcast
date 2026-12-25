<script lang="ts">
  import { STAGE, type Piece, type StageFace } from "../lib/stage/data";
  import type { Figure } from "../lib/stage/engine";
  import { place } from "../lib/stage/place";
  import Shadow from "./Shadow.svelte";

  interface Props {
    who: "pc" | "celular";
    face: StageFace;
    /** Píxeles por unidad de la escena. */
    u: number;
  }
  let { who, face, u }: Props = $props();

  interface Look { izq: Piece; der: Piece; boca: string; luz: Piece; cejas?: boolean; mira?: number }
  const SKINS = ["", "-dormido", "-ausente"] as const;
  const SHUT: Piece[] = ["ojo-feliz", "ojo-cerrado"];
  const MOUTHS = ["sonrisa", "abierta", "o", "triste", "recta", "bostezo"] as const;
  const LIGHTS: Piece[] = ["luz", "luz-apagada", "luz-ambar", "luz-coral"];
  /** Hacia dónde cae la sombra que ya trae la imagen. */
  const FALL = { x: 0.09, y: 0.165 };

  const mold = $derived(STAGE.figuras[who]);
  const look = $derived<Look>(STAGE.caras[face]);
  const sides = $derived(([[-1, look.izq, "ceja-izq"], [1, look.der, "ceja-der"]] as const).map(([side, eye, brow]) => {
    const x = side * mold.ojo[0];
    return { side, eye, brow, x, glance: x + (look.mira ?? 0) * mold.rasgos };
  }));

  let whole: HTMLElement;
  let shade: HTMLElement;
  let features: HTMLElement;
  // Solo las lee `paint`: no hace falta que Svelte las siga.
  const skins: HTMLImageElement[] = [];
  /** Los dos ojos abiertos, que son los que parpadean. */
  const open: HTMLImageElement[] = [];

  /** Lo coloca como diga el motor. */
  export function paint({ x, y, scale, squash, turn, lookX, lookY, body, before, fade, blink, own }: Figure) {
    const k = scale.at, angle = (turn.at * Math.PI) / 180, cos = Math.cos(angle), sin = Math.sin(angle);
    const at = (dx: number, dy: number) =>
      `translate(${((x.at + dx) * u).toFixed(2)}px, ${((y.at + dy) * u).toFixed(2)}px) rotate(${turn.at.toFixed(3)}deg) scale(${(k * (2 - squash.at)).toFixed(4)}, ${(k * squash.at).toFixed(4)})`;
    whole.style.transform = at(0, 0);
    // La sombra gira con la figura, pero cae siempre hacia el mismo lado: la luz no se mueve.
    shade.style.transform = at(k * (FALL.x - FALL.x * cos + FALL.y * sin), k * (FALL.y - FALL.x * sin - FALL.y * cos));
    features.style.transform = `translate(${(lookX.at * u).toFixed(2)}px, ${(lookY.at * u).toFixed(2)}px)`;
    // Al crecer para ser la imagen de verdad, la cara se va.
    features.style.opacity = String(Math.min(1, Math.max(0, 1 - (k / own - 1.03) * 9)));
    SKINS.forEach((skin, i) => {
      const { style } = skins[i]!, now = skin === body;
      style.zIndex = now ? "1" : "0";
      style.opacity = String(now ? fade : skin === before && fade < 1 ? 1 : 0);
    });
    for (const { style } of open) style.transform = `scaleY(${blink})`;
  }
</script>

{#snippet piece(name: Piece, shown: boolean, x: number, y: number)}
  <img src="/figuras/{name}.webp" class={{ shown }} alt="" draggable="false" decoding="sync" style={place(name, u, x, y, mold.rasgos)} />
{/snippet}

<div class="piece" bind:this={shade}><Shadow piece={who} {u} /></div>
<div class="piece" bind:this={whole}>
  {#each SKINS as skin, i (skin)}
    <!-- svelte-ignore binding_property_non_reactive -->
    <img src="/figuras/{who}{skin}.webp" class="skin" alt="" draggable="false" decoding="sync" style={place(who, u)} bind:this={skins[i]} />
  {/each}
  {#if mold.luz}
    {#each LIGHTS as light (light)}{@render piece(light, light === look.luz, mold.luz[0], mold.luz[1])}{/each}
  {/if}
  <div class="piece features" bind:this={features}>
    {#each sides as { side, eye, brow, x, glance }, i (side)}
      {@render piece("mejilla", true, side * mold.mejilla, mold.boca)}
      <!-- svelte-ignore binding_property_non_reactive -->
      <img src="/figuras/ojo.webp" class={{ shown: eye === "ojo" }} alt="" draggable="false" decoding="sync"
        style={place("ojo", u, glance, mold.ojo[1], mold.rasgos)} bind:this={open[i]} />
      {#each SHUT as shut (shut)}{@render piece(shut, eye === shut, glance, mold.ojo[1])}{/each}
      {@render piece(brow, !!look.cejas, x, mold.ceja)}
    {/each}
    {#each MOUTHS as mouth (mouth)}{@render piece(`boca-${mouth}`, mouth === look.boca, 0, mold.boca)}{/each}
  </div>
</div>

<style>
  .piece { position: absolute; left: 0; top: 0; will-change: transform; }
  .piece :global(img) { position: absolute; max-width: none; -webkit-user-drag: none; }
  /* Encima del cuerpo que se esté viendo. */
  .features, img:not(.skin) { z-index: 2; }
  img:not(.shown, .skin) { visibility: hidden; }
</style>
