<script lang="ts">
  import { prefersReducedMotion as still } from "svelte/motion";
  import { slide } from "svelte/transition";
  import { focus, onEscape } from "./focus";
  import type { AppRequest, DeviceView } from "../lib/contract";
  import { facesFor, situation } from "../lib/scene";
  import { helperText, statusText } from "../lib/texts";
  import ClayIcon from "./ClayIcon.svelte";
  import Portrait from "./Portrait.svelte";

  interface Props {
    device: DeviceView;
    now: number;
    request: (request: AppRequest) => void;
  }
  let { device, now, request }: Props = $props();

  const MAX_NAME = 40;
  const helper = $derived(device.kind === "watcher");
  const current = $derived(situation("ready", device));
  let name = $state<string | null>(null);
  let forgetting = $state(false);
  /** Al volver de cambiar el nombre o de no olvidarlo, el foco vuelve al botón de donde salió. */
  let from = $state<"rename" | "forget" | null>(null);

  function rename(event: SubmitEvent) {
    event.preventDefault();
    const clean = name?.trim();
    if (clean && clean !== device.name) request({ t: "rename", id: device.id, name: clean });
    name = null;
  }

  const leave = onEscape(() => { name = null; forgetting = false; });
</script>

<div class="device panel" {@attach (forgetting || name !== null) && leave} out:slide={{ duration: still.current ? 0 : 200 }}>
  <div class="who">
    {#if forgetting}<ClayIcon name="olvidar" size={44} />
    {:else if helper}<ClayIcon name="despertar" size={44} />
    {:else}<Portrait who="celular" face={facesFor(current, device).phone} size={56} />{/if}
  </div>
  {#if forgetting}
    <div class="text">
      <p class="name">¿Olvidar {device.name}?</p>
      <p class="nota">{helper ? "Ya no podrá encender este PC cuando estés fuera de casa." : "No podrá volver a entrar hasta que lo unas de nuevo."}</p>
    </div>
    <button class="boton arcilla chico peligro" onclick={() => request({ t: "forget", id: device.id })}>Olvidar</button>
    <button class="accion" {@attach focus} onclick={() => (forgetting = false)}>Conservar</button>
  {:else if name !== null}
    <form onsubmit={rename}>
      <input class="campo" {@attach focus} maxlength={MAX_NAME} bind:value={name} aria-label="Nombre del dispositivo" />
      <button class="accion" disabled={!name.trim()}>Guardar</button>
    </form>
  {:else}
    <div class="text">
      <p class="name">{device.name}</p>
      <p class="nota">{helper ? helperText(device, now) : statusText(current, device, now)}</p>
    </div>
    <button class="accion" title="Renombrar" aria-label="Renombrar {device.name}" {@attach from === "rename" && focus} onclick={() => { from = "rename"; name = device.name; }}><ClayIcon name="lapiz" size={28} /><span>Renombrar</span></button>
    <button class="accion" title="Olvidar" aria-label="Olvidar {device.name}" {@attach from === "forget" && focus} onclick={() => { from = "forget"; forgetting = true; }}><ClayIcon name="olvidar" size={28} /><span>Olvidar</span></button>
  {/if}
</div>

<style>
  .device {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--e1);
    min-height: 72px;
    padding: var(--e2) var(--e2) var(--e2) var(--e3);
  }
  /* Quepa lo que quepa aquí, el texto empieza siempre en el mismo sitio. */
  .who { flex: none; display: grid; place-items: center; width: 48px; margin-right: var(--e1); }
  .text { flex: 1; min-width: 0; }
  .name { overflow: hidden; font-weight: 560; white-space: nowrap; text-overflow: ellipsis; }
  form { flex: 1; display: flex; gap: var(--e2); min-width: 0; }
  .campo { flex: 1; min-width: 0; }
  /* Que el contorno del foco de al lado no lo pise. */
  .peligro { margin-right: var(--e2); }
  /* En la ventana más estrecha quedan los iconos: el texto del dispositivo importa más. */
  @media (max-width: 800px) {
    .accion span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  }
  /* Con la letra muy grande, los botones que no quepan al lado del texto van debajo. */
  @container (max-width: 560px) {
    .device { flex-wrap: wrap; justify-content: end; }
    .text, form { flex-basis: 140px; }
  }
</style>
