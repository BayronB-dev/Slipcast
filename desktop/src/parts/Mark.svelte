<script lang="ts">
  import type { StepState } from "../lib/contract";
  import ClayIcon from "./ClayIcon.svelte";

  /** Una pieza que falta, que se está colocando, que ya está o que no entró. Es de adorno: hay que decirlo con palabras. */
  let { icon, state, size = 48 }: { icon: string; state: StepState; size?: number } = $props();
</script>

<span class={["mark", state]} style:--lado="{size}px">
  <span class="hueco"></span>
  <span class="piece"><ClayIcon name={icon} {size} /></span>
  {#if state === "done" || state === "failed"}
    <span class="badge"><ClayIcon name={state === "done" ? "ok" : "alerta"} size={size * 0.48} /></span>
  {/if}
</span>

<style>
  .mark { position: relative; flex: none; display: grid; place-items: center; width: var(--lado); height: var(--lado); }
  .mark > :not(.badge) { grid-area: 1 / 1; }
  .hueco { width: 84%; height: 84%; border-radius: 32%; transition: opacity var(--aparecer); }
  .done > .hueco, .failed > .hueco { opacity: 0; }
  .piece { transition: transform var(--soltar), opacity 120ms; }
  .pending > .piece { opacity: 0; transform: scale(0.5); }
  /* Mientras se coloca, sube y baja sobre su hueco. A saltos de un cuarto de píxel, que no se ven: así se
     dibuja unas 17 veces por segundo y no con cada refresco del monitor. */
  .active > .piece { transform: translateY(-4px); animation: place 1.4s steps(6) infinite alternate; }
  :global(.calma) .active > .piece { animation-play-state: paused; }
  .badge { position: absolute; right: -6%; bottom: -6%; animation: stick 380ms 160ms cubic-bezier(0.34, 1.8, 0.5, 1) backwards; }
  @keyframes place {
    from { transform: translateY(-7px); }
    25% { transform: translateY(-6.1px); }
    50% { transform: translateY(-4px); }
    75% { transform: translateY(-1.9px); }
    to { transform: translateY(-1px); }
  }
  @keyframes stick { from { transform: scale(0); } }
</style>
