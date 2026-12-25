<script lang="ts">
  import type { Snippet } from "svelte";
  import type { StepState } from "../lib/contract";
  import ClayIcon from "./ClayIcon.svelte";
  import Mark from "./Mark.svelte";

  interface Props {
    title: string;
    help?: string;
    /** El de arcilla que la ilustra. */
    icon?: string;
    /** Si lo que cuenta la fila puede ir bien o mal, el icono lo enseña. `help` lo dice. */
    state?: StepState;
    children?: Snippet;
  }
  let { title, help, icon, state, children }: Props = $props();
</script>

<div class="row panel">
  {#if icon && state}<Mark {icon} {state} size={40} />
  {:else if icon}<ClayIcon name={icon} size={40} />{/if}
  <div class="text">
    <p>{title}</p>
    {#if help}<p class="nota">{help}</p>{/if}
  </div>
  {#if children}<div class="control">{@render children()}</div>{/if}
</div>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: var(--e3);
    min-height: 60px;
    padding: var(--e2) var(--e4) var(--e2) var(--e3);
  }
  .text { flex: 1; min-width: 0; }
  .text p:first-child { font-weight: 560; }
  .control { flex: none; display: flex; align-items: center; gap: var(--e2); }
  /* Con la letra muy grande, lo que no quepa al lado del texto va debajo. */
  @container (max-width: 560px) {
    .row { flex-wrap: wrap; }
    .text { flex-basis: 150px; }
    .control { margin-left: auto; }
  }
</style>
