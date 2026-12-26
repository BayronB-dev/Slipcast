<script lang="ts">
  import type { CableStatus, CableStep, StepState } from "../lib/contract";
  import { say } from "../lib/language.svelte";
  import { preparation } from "../lib/model";
  import Mark from "./Mark.svelte";

  interface Props {
    cable: CableStatus | null;
    titles: Record<CableStep, string>;
    /** El de arcilla de cada paso. */
    icons: Record<CableStep, string>;
    /** Lo que se puede hacer según cómo vaya. */
    confirm: () => void;
    retry: () => void;
    leave: () => void;
  }
  let { cable, titles, icons, confirm, retry, leave }: Props = $props();

  const labels: Record<StepState, string> = $derived({
    pending: say("Pendiente", "Pending"), active: say("En curso", "In progress"), done: say("Listo", "Done"), failed: say("No se pudo", "Failed"),
  });
  const now = $derived(preparation(cable));
</script>

<ol aria-live="polite">
  {#each now.steps as [step, state] (step)}
    <li class={state} aria-atomic="true">
      <Mark icon={icons[step]} {state} />
      <span>{titles[step]}<span class="oculto">: {labels[state]}</span></span>
    </li>
  {/each}
</ol>
{#if cable?.problems.length}
  <ul>{#each cable.problems as problem, i (i)}<li>{problem}</li>{/each}</ul>
{/if}
{#if cable?.confirm || now.finished || now.failed}
  <div class="actions">
    {#if cable?.confirm}
      <button class="boton arcilla" onclick={confirm}>{cable.confirm}</button>
    {:else if now.finished}
      <button class="boton arcilla" onclick={leave}>{say("Terminar", "Finish")}</button>
    {:else}
      <button class="boton arcilla" onclick={retry}>{say("Reintentar", "Try again")}</button>
      {#if now.paired}<button class="accion" onclick={leave}>{say("Dejarlo así", "Leave it like this")}</button>{/if}
    {/if}
  </div>
{/if}

<style>
  ol { display: grid; grid-template-columns: repeat(4, auto); justify-content: start; align-items: center; gap: var(--e5); margin: var(--e4) 0 0; padding: 0; list-style: none; }
  ul { max-width: 640px; max-height: 26cqh; margin: var(--e2) 0 0; padding-left: 20px; overflow-y: auto; scrollbar-width: thin; }
  ol > li { display: flex; align-items: center; gap: var(--e3); line-height: 20px; color: var(--tinta-suave); }
  li.active, li.done, li.failed { color: var(--tinta); }
  li.active, li.failed { font-weight: 600; }
  /* Con la letra grande no caben los cuatro en una fila. */
  @container (max-width: 640px) {
    ol { grid-template-columns: repeat(2, auto); gap: var(--e3); }
  }
</style>
