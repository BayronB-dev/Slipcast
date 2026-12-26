<script lang="ts">
  import { say } from "../lib/language.svelte";
  import { Figure as Pose } from "../lib/stage/engine";
  import Figure from "./Figure.svelte";

  /** «Suelta para enviar». Con `peek`, el celular se asoma por encima, asombrado con lo que le llega. */
  let { name, peek }: { name: string; peek: boolean } = $props();

  let figure = $state<Figure>();
  $effect(() => {
    const pose = new Pose({ x: 0, y: 0 });
    pose.settle("asombrado");
    figure?.paint(pose);
  });
</script>

<div class="hint" role="status">
  {#if peek}
    <div class="phone"><Figure who="celular" face="asombrado" u={40} bind:this={figure} /></div>
  {/if}
  <div class="panel">
    <p class="title">{say("Suelta para enviar", "Drop to send")}</p>
    <p class="nota">{say(`Llegará a ${name}.`, `It will go to ${name}.`)}</p>
  </div>
</div>

<style>
  .hint { position: relative; }
  /* Detrás del aviso, asomando los ojos. */
  .phone { position: absolute; left: 50%; top: -20px; animation: rise 480ms cubic-bezier(0.3, 1.6, 0.5, 1); }
  @keyframes rise { from { transform: translateY(70px); } }
  /* Opaco: debajo está la imagen. */
  .panel { position: relative; padding: var(--e3) var(--e4); background: var(--mesa); text-align: center; }
  .title { font-weight: 560; }
</style>
