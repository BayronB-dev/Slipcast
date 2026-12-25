<script lang="ts">
  import { onMount } from "svelte";
  import type { AppRequest, CableStep } from "../lib/contract";
  import { preparation, type Model } from "../lib/model";
  import { pairingText } from "../lib/texts";
  import Icon from "../parts/Icon.svelte";
  import Preparation from "../parts/Preparation.svelte";
  import Stage from "../parts/Stage.svelte";

  interface Props {
    model: Model;
    request: (request: AppRequest) => void;
    go: (view: "home" | "pair") => void;
  }
  let { model, request, go }: Props = $props();

  const TITLES: Record<CableStep, string> = {
    find: "Encontrar el celular",
    install: "Instalar Slipcast",
    grant: "Dar los permisos",
    pair: "Unir los dos",
  };
  const ICONS: Record<CableStep, string> = { find: "cable", install: "mas", grant: "permisos", pair: "wifi" };
  const now = $derived(preparation(model.cable));
  /** El celular al que solo le falta el sí. */
  const waiting = $derived(!model.cable?.finished && model.joining?.step === "accept" ? model.joining.name : null);
  /** En esta cuenta de Windows no se une ninguno. Se supo antes de tocar el celular: no hay pasos que contar ni que repetir. */
  const denied = $derived(now.notFound && model.problem === "not_admin" ? pairingText("not_admin", true) : null);
  /** Lo que hay que hacer en el celular, si no cabe en una frase. */
  const guide = $derived((!waiting && model.cable?.guide) || []);

  onMount(() => {
    request({ t: "prepare_by_cable" });
    return () => request({ t: "cancel_cable" });
  });
</script>

<Stage phone={denied ? "ausente" : now.failed ? "preocupado" : now.finished ? "feliz" : now.found ? "despierto" : "ausente"} pc={denied ? "preocupado" : now.finished ? "feliz" : "despierto"}
  link={denied ? "none" : now.failed ? "broken" : now.found ? "local" : "searching"} />

<main class="data">
  <h1>{denied ? denied.title : now.finished ? "El celular está listo" : now.failed ? "El celular no quedó listo" : waiting ? "Acepta el aviso de Windows" : "Prepara el celular por cable"}</h1>
  <!-- La frase y sus pasos, juntos: un lector de pantalla los dice de una vez. -->
  <div class="told" aria-live="polite">
    <p class="nota large">
      {#if waiting}
        <!-- El título ya lo dice, pero un lector de pantalla solo se entera de lo que cambia aquí. -->
        <span class="oculto">Acepta el aviso de Windows.</span> “{waiting}” espera tu respuesta.
      {:else}
        {denied?.help ?? model.cable?.help ?? (now.finished
          ? "Ya puedes desconectar el cable. No hará falta otra vez."
          : now.found
            ? "Tarda alrededor de un minuto. No desconectes el cable hasta que termine."
            : "Conéctalo por USB. Slipcast se instala, recibe sus permisos y queda unido a este PC.")}
      {/if}
    </p>
    {#if guide.length}
      <ol>{#each guide as step, i (i)}<li>{step}</li>{/each}</ol>
    {/if}
  </div>
  {#if !denied}
    <Preparation cable={model.cable} titles={TITLES} icons={ICONS} confirm={() => request({ t: "confirm_cable" })}
      retry={() => request({ t: "prepare_by_cable" })} leave={() => go("home")} />
  {/if}
</main>

<footer>
  <button class="accion" onclick={() => go(denied ? "home" : "pair")}><Icon name="back" />{denied ? "Volver" : "Usar el código"}</button>
</footer>

<style>
  /* Con una guía larga la escena encoge, y si aun así no cabe todo se desplaza: el pie sigue a la vista. */
  main { position: relative; overflow-y: auto; scrollbar-width: thin; scrollbar-color: var(--linea) transparent; }
  .told { display: grid; gap: var(--e2); }
  ol { display: grid; gap: 6px; max-width: 680px; margin: 0; padding-left: 22px; }
  li { padding-left: var(--e1); }
  li::marker { font-weight: 680; }
  /* Con la letra muy grande las figuras no caben: mandan las palabras. */
  @container (max-height: 400px) or (max-width: 560px) {
    :global(.stage):has(~ main) { display: none; }
    h1 { margin-top: var(--e4); font-size: 21px; line-height: 1.14; }
  }
</style>
