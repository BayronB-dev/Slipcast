<script lang="ts">
  import { onMount } from "svelte";
  import type { AppRequest, CableStep } from "../lib/contract";
  import { say } from "../lib/language.svelte";
  import { preparation, type Model } from "../lib/model";
  import { pieces } from "../lib/bios";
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

  const titles: Record<CableStep, string> = $derived({
    find: say("Conectar", "Connect"),
    install: say("Instalar Slipcast", "Install Slipcast"),
    grant: say("Dejarlo de ayudante", "Make it a helper"),
    pair: say("Unir los dos", "Pair them"),
  });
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
    problem && (address.length > 8 || (address && code)) ? problem : code.length > 5 && !isCode(code) ? say("El código tiene seis números.", "The code has six digits.") : "",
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

  /** Entre asteriscos, los nombres de los menús del televisor. */
  const guide = $derived([
    say(
      "En el televisor, abre *Configuración* > *Sistema* > *Acerca de* y pulsa siete veces *Compilación del SO de Android TV*.",
      "On the TV, open *Settings* > *System* > *About* and press *Android TV OS build* seven times.",
    ),
    say(
      "Vuelve a *Sistema*, abre *Opciones del programador* (o para desarrolladores) > *Depuración inalámbrica* y actívala.",
      "Go back to *System*, open *Developer options* > *Wireless debugging*, and turn it on.",
    ),
    say(
      "Elige *Vincular dispositivo con un código de vinculación* y copia aquí lo que aparezca. Deja esa pantalla abierta.",
      "Choose *Pair device with pairing code* and enter below what it shows. Leave that screen open.",
    ),
  ]);

  onMount(() => () => {
    if (sent) request({ t: "cancel_cable" });
  });
</script>

{#if writing}
  <main class="form">
    <h1>{accepted ? say("Falta un número", "One number missing") : say("Prepara un televisor", "Set up a TV")}</h1>
    {#if now.notFound}
      <Notice who="pc" face={accepted ? "despierto" : "preocupado"} title={accepted ? say("El televisor ya aceptó este PC", "The TV already accepted this PC") : say("No se pudo conectar con el televisor", "Couldn't connect to the TV")}
        help={model.cable?.help ?? undefined} urgent />
    {:else}
      <p class="nota large">{say(
        "Se queda en casa y enciende este PC cuando estás fuera. Sirve cualquiera con Google TV o Android TV.",
        "It stays at home and turns on this PC when you're away. Any TV with Google TV or Android TV works.",
      )}</p>
    {/if}
    {#if !accepted}
      <ol>
        {#each guide as step (step)}
          <li>{#each pieces(step) as { text, label }, i (i)}{#if label}<b>{text}</b>{:else}{text}{/if}{/each}</li>
        {/each}
      </ol>
    {/if}
    <form onsubmit={(event) => { event.preventDefault(); if (ready) prepare(); }}>
      <label class="address">{say("Dirección IP y puerto", "IP address & Port")}
        <input class="campo" type="text" {@attach focus} bind:value={address} placeholder="192.168.1.86:37205" maxlength="30"
          spellcheck="false" autocomplete="off" aria-describedby="falta" />
      </label>
      {#if !accepted}
        <label class="code">{say("Código", "Code")}
          <input class="campo" type="text" inputmode="numeric" bind:value={code} placeholder="482924" maxlength="9" autocomplete="off" />
        </label>
      {/if}
      <button class="boton arcilla" disabled={!ready}>{accepted ? say("Seguir", "Continue") : say("Preparar", "Set up")}</button>
    </form>
    <p class="nota" id="falta" aria-live="polite">{hint}</p>
  </main>
{:else}
  <Stage pc={now.finished ? "feliz" : "despierto"} link={now.failed ? "broken" : now.found ? "local" : "searching"}>
    {#snippet instead()}<div class={["tv arcilla", now.found && "found"]}><div class="hueco"></div></div>{/snippet}
  </Stage>
  <main class="data">
    <h1>{now.finished ? say("El televisor está listo", "The TV is ready") : now.failed ? say("El televisor no quedó listo", "The TV isn't ready") : say("Preparando el televisor", "Setting up the TV")}</h1>
    <p class="nota large" aria-live="polite">
      {model.cable?.help ?? (now.finished
        ? say(
          "Apaga en él la depuración inalámbrica y, con este PC encendido, abre Slipcast una vez en tu celular para que se conozcan.",
          "Turn off wireless debugging on it and, with this PC on, open Slipcast once on your phone so they can meet.",
        )
        : now.found
          ? say("Tarda alrededor de un minuto. No apagues el televisor hasta que termine.", "It takes about a minute. Don't turn off the TV until it's done.")
          : say("Deja abierta la pantalla del código hasta que se conecte.", "Leave the code screen open until it connects."))}
    </p>
    <Preparation cable={model.cable} {titles} icons={ICONS} confirm={() => request({ t: "confirm_cable" })} retry={prepare} {leave} />
  </main>
{/if}

<footer>
  <button class="accion" onclick={back}><Icon name="back" />{say("Volver", "Back")}</button>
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
