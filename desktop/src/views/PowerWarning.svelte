<script lang="ts">
  import { focus } from "../parts/focus";
  import type { AppRequest, PowerAction } from "../lib/contract";
  import { say } from "../lib/language.svelte";
  import { powerText } from "../lib/texts";
  import ClayIcon from "../parts/ClayIcon.svelte";
  import Stage from "../parts/Stage.svelte";

  interface Props {
    action: PowerAction;
    /** Se pidió desde este PC, para abrir el BIOS. */
    firmware: boolean;
    seconds: number;
    request: (request: AppRequest) => void;
  }
  let { action, firmware, seconds, request }: Props = $props();

  const keep: Record<PowerAction, string> = $derived({
    shutdown: say("No apagar", "Don't shut down"),
    restart: say("No reiniciar", "Don't restart"),
    suspend: say("No suspender", "Don't sleep"),
    lock: say("No bloquear", "Don't lock"),
  });
  const ICONS: Record<PowerAction, string> = { shutdown: "apagar", restart: "reiniciar", suspend: "apagar", lock: "bloquear" };
  const asleep = $derived(seconds <= 3 && action !== "lock");
  /** Bosteza, se duerme y, si va a volver, el celular ya lo está llamando. */
  const face = $derived(action === "lock" ? "despierto" : !asleep ? "bosteza" : action === "restart" && seconds <= 1 ? "despertando" : "dormido");
  // Se dice una vez. Repetirlo cada segundo no dejaría oír el botón a quien usa un lector de pantalla.
  // svelte-ignore state_referenced_locally
  const notice = powerText(action, seconds, firmware);
</script>

<Stage phone="despierto" pc={face} link={asleep ? "none" : "local"} />
<p class="oculto" role="alert">{notice}</p>
<main class="data">
  <ClayIcon name={ICONS[action]} size={72} />
  <div>
    <h1>{powerText(action, seconds, firmware)}</h1>
    <p class="nota large">{firmware ? "" : say("Lo pidió uno de tus dispositivos.", "One of your devices asked for it.")}
      {say("Guarda lo que tengas abierto o cancélalo.", "Save what you have open, or cancel.")}</p>
    <div class="actions">
      <button class="boton arcilla" {@attach focus} onclick={() => request({ t: "cancel_power" })}>{keep[action]}</button>
    </div>
  </div>
</main>

<style>
  main { grid-template-columns: auto 1fr; column-gap: var(--e5); }
  main > div { display: grid; gap: var(--e1); }
  h1 { text-wrap: balance; }
  /* Con la letra muy grande las figuras no caben: mandan las palabras. Con la forma de un celular, sí. */
  @container (max-height: 400px) or ((max-width: 560px) and (max-height: 640px)) {
    :global(.stage):has(~ main) { display: none; }
    main { align-content: safe center !important; column-gap: var(--e3); margin-top: var(--e4); }
    h1 { font-size: 21px; line-height: 1.14; }
  }
</style>
