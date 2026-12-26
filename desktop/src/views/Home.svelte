<script lang="ts">
  import { backOut } from "svelte/easing";
  import { prefersReducedMotion as still } from "svelte/motion";
  import { scale, slide } from "svelte/transition";
  import type { AppRequest, DeviceId, DeviceView, UiState } from "../lib/contract";
  import { fileHelp, fileTitle } from "../lib/files";
  import { say } from "../lib/language.svelte";
  import { isOver, phones, pickFile, sleepsAlone, type Model } from "../lib/model";
  import { facesFor, linkFor, situation } from "../lib/scene";
  import { noPictureText, phoneProblem, sleepText, statusText, thisPcText } from "../lib/texts";
  import { isNews } from "../lib/update";
  import ClayIcon from "../parts/ClayIcon.svelte";
  import Notice from "../parts/Notice.svelte";
  import { atOnce } from "../parts/press";
  import SaveReport from "../parts/SaveReport.svelte";
  import Stage from "../parts/Stage.svelte";
  import Update from "../parts/Update.svelte";

  interface Props {
    model: Model;
    device: DeviceView | null;
    /** El que se acaba de unir, y si todavía se celebra. */
    joined: { id: DeviceId; celebrating: boolean } | null;
    now: number;
    request: (request: AppRequest) => void;
    choose: (id: DeviceId) => void;
    go: (view: "pair" | "settings" | "cable") => void;
    /** Quita el aviso de un archivo, o el de quien se acaba de unir. */
    dismiss: () => void;
  }
  let { model, device, joined, now, request, choose, go, dismiss }: Props = $props();

  const current = $derived.by(() => {
    const now = situation(model.service, device);
    return joined && joined.id === device?.id && (now === "offline" || (now === "available" && joined.celebrating)) ? "joined" : now;
  });
  const others = $derived(phones(model.state).filter((d) => d.id !== device?.id));
  const file = $derived(pickFile(model.files));
  /** Es de los que se ven en la escena. */
  const own = $derived(file?.id === device?.id ? file : undefined);
  const faces = $derived(facesFor(current, device, !!own && isOver(own) && !own.failed));
  const inSession = $derived(!!device && (device.viewing_pc || device.viewed_from_pc));
  const title = $derived(current === "no_service" ? say("Slipcast no está funcionando en este PC", "Slipcast isn't running on this PC")
    : current === "no_devices" ? say("Une tu PC con tu celular", "Pair your PC with your phone") : (device?.name ?? "Slipcast"));
  const duration = $derived(still.current ? 0 : 260);

  // --- Los avisos. Se ve uno solo: primero los de un archivo y de quien se acaba de unir, y después estos, en este orden.

  /** Lo que se sabe de este PC, mientras alguien lo cuente. */
  const ui = $derived(model.service === "ready" ? model.state : null);
  const noPicture = $derived(ui?.no_picture ? noPictureText(ui.no_picture) : null);
  const problem = $derived(current === "available" || current === "connected" ? phoneProblem(device?.phone ?? null, model.standard) : null);
  /** Para poner la versión nueva se detiene el servicio: que no conteste entonces es lo esperado. */
  const updating = $derived(model.service === "connecting" && model.update.step === "installing" ? model.state : ui);
  const news = $derived(updating && isNews(model.update, updating.settings) ? updating : null);
  const sleeps = $derived(ui && sleepsAlone(ui) ? ui : null);

  function disconnect() {
    if (device?.viewing_pc) request({ t: "end_session", id: device.id });
    if (device?.viewed_from_pc) request({ t: "close_phone", id: device.id });
  }

  const stayAwake = ({ settings }: UiState, keep_available: boolean) => request({ t: "set_settings", settings: { ...settings, keep_available, sleep_told: true } });
</script>

<Stage phone={device && faces.phone} pc={noPicture && faces.pc === "despierto" ? "preocupado" : faces.pc} link={linkFor(current, device?.path ?? null)}
  sending={!!own && !isOver(own) && !own.incoming} receiving={!!own && !isOver(own) && own.incoming} />

<main class="data">
  <div class="names">
    <h1 class={{ cut: device && current !== "no_service" }}>{title}</h1>
    {#if current !== "no_service"}
      {#each others as other (other.id)}
        <button class="accion cut" title={other.name} onclick={() => choose(other.id)}>{other.name}</button>
      {/each}
    {/if}
  </div>
  <p class="nota large" aria-live="polite">{statusText(current, device, now, model.standard)}</p>
  {#if current === "no_service"}
    <p class="nota large">{say("Si no vuelve en un minuto, reinicia el PC. Si se repite, vuelve a instalar Slipcast.", "If it isn't back in a minute, restart the PC. If it keeps happening, reinstall Slipcast.")}</p>
    <div class="actions"><SaveReport saved={model.saved} {request} /></div>
  {:else if current === "no_devices"}
    {#if !model.standard}
      <div class="actions"><button class="boton arcilla calido" onclick={() => go("pair")}><ClayIcon name="qr" size={32} />{say("Unir sin cable", "Pair without a cable")}</button></div>
      <div class="actions other"><button class="accion" onclick={() => go("cable")}>{say("Preparar por cable", "Set up with a cable")}</button></div>
    {/if}
  {:else if device}
    <div class="actions">
      {#if device.outdated === "other" && !model.standard}
        <button class="boton arcilla calido" onclick={() => go("cable")}>{say("Actualizar por cable", "Update with a cable")}</button>
      {:else}
        <button class="boton arcilla calido" disabled={current === "outdated"} onclick={() => request({ t: "open_phone", id: device.id })}>{say("Ver celular", "View phone")}</button>
      {/if}
      <button class="accion pieza" disabled={current === "offline" || current === "outdated"} onclick={() => request({ t: "send_files", id: device.id })}>
        <ClayIcon name="archivo" />{say("Enviar archivo", "Send file")}</button>
      {#if inSession}
        <button class="accion pieza" onclick={disconnect} transition:scale={{ start: 0.4, duration, easing: backOut }}>
          <ClayIcon name="desconectar" />{say("Desconectar", "Disconnect")}</button>
      {/if}
    </div>
  {/if}

  {#if file}
    <div class="strip" transition:slide={{ duration }}>
      <Notice who={file.incoming ? "pc" : "celular"} face={file.failed ? "preocupado" : isOver(file) ? "feliz" : "despierto"}
        title={fileTitle(file)} help={fileHelp(file)} counting={!isOver(file)}>
        {#snippet actions()}
          {#if isOver(file)}
            <button class="accion" onclick={dismiss}>{say("Entendido", "Got it")}</button>
          {:else}
            <progress max={file.size} value={file.sent} aria-label={say("Progreso", "Progress")}></progress>
            <button class="accion" {...atOnce(() => request({ t: "cancel_file", transfer: file.transfer }))}>{say("Cancelar", "Cancel")}</button>
          {/if}
        {/snippet}
      </Notice>
    </div>
  {:else if model.paired}
    <div class="strip" transition:slide={{ duration }}>
      <Notice who="celular" face="feliz" title={say(`${model.paired} ya está unido a este PC`, `${model.paired} is now paired with this PC`)}
        help={model.state?.devices.some((d) => d.name === model.paired && d.kind === "watcher")
          ? say("Lo encenderá cuando se lo pidas desde fuera de casa.", "It will turn it on when you ask from away from home.")
          : say("Ya puede entrar a este PC. Para verlo desde aquí, pulsa Ver celular y acéptalo en él.", "It can now enter this PC. To view it from here, click View phone and accept on the phone.")}>
        {#snippet actions()}<button class="accion" onclick={dismiss}>{say("Entendido", "Got it")}</button>{/snippet}
      </Notice>
    </div>
  {:else if noPicture}
    <div class="strip" transition:slide={{ duration }}>
      <Notice who="pc" face="preocupado" title={noPicture.title} help={noPicture.help}>
        {#snippet actions()}
          {#if ui?.no_picture === "missing_component"}
            <button class="accion" onclick={() => request({ t: "open_optional_features" })}>{say("Abrir Configuración", "Open Settings")}</button>
          {/if}
        {/snippet}
      </Notice>
    </div>
  {:else if problem}
    <div class="strip" transition:slide={{ duration }}><Notice who="celular" face="preocupado" title={problem} /></div>
  {:else if news}
    <div class="strip" transition:slide={{ duration }}><Update {model} ui={news} {now} {request} /></div>
  {:else if sleeps}
    <div class="strip" transition:slide={{ duration }}>
      <Notice who="pc" face="dormido" title={say("Este PC se duerme solo", "This PC goes to sleep on its own") + ` ${sleepText(sleeps.wake.sleep.after_s ?? 0)}`}
        help={say("Dormido, no podrás entrar desde el celular.", "While it's asleep, you can't enter it from the phone.")}>
        {#snippet actions()}
          <button class="accion" onclick={() => stayAwake(sleeps, true)}>{say("Mantenerlo disponible", "Keep it available")}</button>
          <button class="accion" onclick={() => stayAwake(sleeps, false)}>{say("Ahora no", "Not now")}</button>
        {/snippet}
      </Notice>
    </div>
  {/if}
</main>

<footer>
  {#if model.state?.devices.length}
    <button class="accion" onclick={() => go("pair")} disabled={model.service !== "ready"}><ClayIcon name="mas" size={28} />{say("Añadir dispositivo", "Add device")}</button>
  {/if}
  <button class="accion" onclick={() => go("settings")} disabled={!model.state}><ClayIcon name="ajustes" size={28} />{say("Ajustes", "Settings")}</button>
  {#if model.state && model.service === "ready"}<p class="nota">{thisPcText(model.state)}</p>{/if}
</footer>

<style>
  /* Con un aviso largo la escena encoge, y si aun así no cabe todo se desplaza: el pie sigue a la vista. */
  main { position: relative; overflow-y: auto; scrollbar-width: thin; scrollbar-color: var(--linea) transparent; }
  .names { display: flex; align-items: center; gap: var(--e2); min-width: 0; }
  /* El nombre de un equipo puede ser tan largo como se quiera. */
  .cut { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .names .accion { display: block; height: 34px; color: var(--tinta-suave); }
  /* Los iconos sobresalen por arriba y por abajo: así el botón y la escena no cambian de sitio de una vista a otra. */
  .actions { height: 50px; }
  .actions .calido:has(:global(img)) { padding-left: 18px; }
  .other { height: auto; min-height: 0; margin-top: var(--e2); }
  /* Más ancho que lo demás, para que su texto empiece a la misma altura. */
  .strip { margin: var(--e5) -12px -8px; }
  progress { width: 140px; }
  footer .accion { flex: none; white-space: nowrap; }
  /* Con la letra muy grande las figuras no caben: mandan las palabras. */
  @container (max-height: 400px) or (max-width: 560px) {
    :global(.stage):has(~ main) { display: none; }
    h1 { font-size: 21px; line-height: 1.14; }
    .names { flex-wrap: wrap; margin-top: var(--e4); }
    .actions { flex-wrap: wrap; height: auto; }
    /* Tumbadas, para que se vea cuanto antes lo que haya debajo. */
    .pieza { flex-direction: row; min-width: 0; height: 44px; gap: var(--e2); }
    .pieza :global(img) { width: 32px; height: 32px; }
    .strip { margin: var(--e3) -28px -12px; }
    :global(.window .stage) ~ footer { flex-wrap: wrap; row-gap: 0; padding: 2px clamp(12px, 100cqw - 412px, 28px) 6px; }
  }
</style>
