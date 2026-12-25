<script lang="ts">
  import { onMount } from "svelte";
  import type { AppRequest, CableStep } from "../lib/contract";
  import { preparation, type Model } from "../lib/model";
  import { addressProblem, isCode } from "../lib/texts";
  import { focus } from "../parts/focus";
  import Icon from "../parts/Icon.svelte";
  import Notice from "../parts/Notice.svelte";
  import Preparation from "../parts/Preparation.svelte";
  import Stage from "../parts/Stage.svelte";

  interface Props {
    model: Model;
    request: (request: AppRequest) => void;
    leave: () => void;
    back: () => void;
  }
  let { model, request, leave, back }: Props = $props();

  const TITLES: Record<CableStep, string> = {
    find: "Conectar",
    install: "Instalar Slipcast",
    grant: "Dejarlo de ayudante",
    pair: "Unir los dos",
  };
  const ICONS: Record<CableStep, string> = { find: "wifi", install: "mas", grant: "despertar", pair: "permisos" };

  let address = $state("");
  let code = $state("");
  /** Lo último que se probó. */
  let sent = $state<{ address: string; code: string | null } | null>(null);

  const now = $derived(preparation(model.cable));
  const accepted = $derived(!!model.cable?.accepted);
  const writing = $derived(!sent || now.notFound);
  const problem = $derived(addressProblem(address));
  const ready = $derived(!problem && (accepted || isCode(code)));
  /** Qué corregir. Nada mientras se está escribiendo. */
  const hint = $derived(
    problem && (address.length > 8 || (address && code)) ? problem : code.length > 5 && !isCode(code) ? "El código tiene seis números." : "",
  );

  // El código ya sirvió y no hace falta otro. Con él se fue la dirección que lo acompañaba.
  $effect(() => {
    if (accepted && now.notFound && sent?.code) {
      address = sent.address.replace(/:.*/, ":");
      sent = { ...sent, code: null };
    }
  });

  function prepare() {
    sent = { address, code: accepted ? null : code };
    request({ t: "prepare_television", ...sent });
  }

  onMount(() => () => {
    if (sent) request({ t: "cancel_cable" });
  });
</script>

{#if writing}
  <main class="form">
    <h1>{accepted ? "Falta un número" : "Prepara un televisor"}</h1>
    {#if now.notFound}
      <Notice who="pc" face={accepted ? "despierto" : "preocupado"} title={accepted ? "El televisor ya aceptó este PC" : "No se pudo conectar con el televisor"}
        help={model.cable?.help ?? undefined} urgent />
    {:else}
      <p class="nota large">Se queda en casa y enciende este PC cuando estás fuera. Sirve cualquiera con Google TV o Android TV.</p>
    {/if}
    {#if !accepted}
      <ol>
        <li>En el televisor, abre <b>Configuración</b> > <b>Sistema</b> > <b>Acerca de</b> y pulsa siete veces <b>Compilación del SO de Android TV</b>.</li>
        <li>Vuelve a <b>Sistema</b>, abre <b>Opciones del programador</b> (o para desarrolladores) > <b>Depuración inalámbrica</b> y actívala.</li>
        <li>Elige <b>Vincular dispositivo con un código de vinculación</b> y copia aquí lo que aparezca. Deja esa pantalla abierta.</li>
      </ol>
    {/if}
    <form onsubmit={(event) => { event.preventDefault(); if (ready) prepare(); }}>
      <label class="address">Dirección IP y puerto
        <input class="campo" type="text" {@attach focus} bind:value={address} placeholder="192.168.1.86:37205" maxlength="30"
          spellcheck="false" autocomplete="off" aria-describedby="falta" />
      </label>
      {#if !accepted}
        <label class="code">Código
          <input class="campo" type="text" inputmode="numeric" bind:value={code} placeholder="482924" maxlength="9" autocomplete="off" />
        </label>
      {/if}
      <button class="boton arcilla" disabled={!ready}>{accepted ? "Seguir" : "Preparar"}</button>
    </form>
    <p class="nota" id="falta" aria-live="polite">{hint}</p>
  </main>
{:else}
  <Stage pc={now.finished ? "feliz" : "despierto"} link={now.failed ? "broken" : now.found ? "local" : "searching"}>
    {#snippet instead()}<div class={["tv arcilla", now.found && "found"]}><div class="hueco"></div></div>{/snippet}
  </Stage>
  <main class="data">
    <h1>{now.finished ? "El televisor está listo" : now.failed ? "El televisor no quedó listo" : "Preparando el televisor"}</h1>
    <p class="nota large" aria-live="polite">
      {model.cable?.help ?? (now.finished
        ? "Apaga en él la depuración inalámbrica y, con este PC encendido, abre Slipcast una vez en tu celular para que se conozcan."
        : now.found
          ? "Tarda alrededor de un minuto. No apagues el televisor hasta que termine."
          : "Deja abierta la pantalla del código hasta que se conecte.")}
    </p>
    <Preparation cable={model.cable} titles={TITLES} icons={ICONS} confirm={() => request({ t: "confirm_cable" })} retry={prepare} {leave} />
  </main>
{/if}

<footer>
  <button class="accion" onclick={back}><Icon name="back" />Volver</button>
</footer>

<style>
  .form { display: grid; align-content: start; gap: var(--e3); min-height: 0; padding: var(--e6) 40px var(--e4); overflow-y: auto; scrollbar-width: thin; }
  .form h1 { margin-bottom: calc(-1 * var(--e2)); }
  ol { display: grid; gap: var(--e2); max-width: 680px; margin: 0; padding-left: 22px; }
  li { padding-left: var(--e1); }
  li::marker { font-weight: 680; }
  b { font-weight: 600; }
  form { display: flex; flex-wrap: wrap; align-items: end; gap: var(--e3) var(--e4); margin-top: var(--e3); }
  label { display: grid; gap: var(--e1); font-weight: 560; }
  .address { width: 250px; }
  .code { width: 130px; }
  .campo { width: 100%; font-variant-numeric: tabular-nums; }
  #falta { min-height: 20px; }
  /* A la altura de la que cuelga el cable. */
  .tv { --c: var(--ausente); width: 88%; aspect-ratio: 3 / 2; margin: 15% auto 0; padding: 5.3%; border-radius: 9% / 13%; transition: --c var(--aparecer); }
  .tv.found { --c: var(--dormido); }
  .tv > .hueco { height: 100%; border-radius: 6% / 9%; }
</style>
