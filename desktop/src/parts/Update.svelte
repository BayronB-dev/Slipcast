<script lang="ts">
  import type { AppRequest, UiState } from "../lib/contract";
  import { say } from "../lib/language.svelte";
  import type { Model } from "../lib/model";
  import { updateCard } from "../lib/update";
  import Notice from "./Notice.svelte";

  interface Props {
    model: Model;
    ui: UiState;
    now: number;
    request: (request: AppRequest) => void;
    /** En Ajustes, con todo lo que se sabe. */
    whole?: boolean;
  }
  /** Cómo va lo de la versión nueva, con lo que se puede hacer en cada momento. */
  let { model, ui, now, request, whole = false }: Props = $props();

  const card = $derived(updateCard(model.update, model.stopped, ui, now, whole));
  const step = $derived(model.update.step);
  const bytes = $derived(typeof step === "object" && "downloading" in step ? step.downloading : null);
</script>

<Notice who="pc" face={card.face} title={card.title} help={card.help} counting={!!bytes}>
  {#snippet actions()}
    {#if bytes}<progress max={bytes.total} value={bytes.done} aria-label={say("Progreso", "Progress")}></progress>{/if}
    {#each card.actions as [label, order] (order)}
      <!-- Cada botón deja su sitio a otro que hace lo contrario: el segundo clic de quien pulsa dos veces no cuenta. -->
      <button class="accion" disabled={order === "check" && step === "checking"} onclick={(e) => { if (e.detail < 2) request({ t: "update", order }); }}>{label}</button>
    {/each}
  {/snippet}
</Notice>
{#if card.news.length}
  <ul class="panel">{#each card.news as piece, i (i)}<li>{piece}</li>{/each}</ul>
{/if}
{#if whole && !`${card.title} ${card.help}`.includes(ui.version)}<p class="nota">{say(`Ahora tienes la ${ui.version}.`, `You now have ${ui.version}.`)}</p>{/if}

<style>
  progress { width: 140px; }
  ul { display: grid; gap: var(--e1); margin: 0; padding: var(--e3) var(--e4) var(--e3) 34px; }
  .nota { padding: 0 var(--e4); }
</style>
