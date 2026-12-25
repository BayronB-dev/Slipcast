<script lang="ts" module>
  export const sections = [
    ["devices", "Dispositivos"],
    ["pc", "Este PC"],
    ["network", "Conexión"],
    ["wake", "Encendido"],
    ["version", "Versión"],
    ["diagnostics", "Diagnóstico"],
  ] as const;
  export type Section = (typeof sections)[number][0];
</script>

<script lang="ts">
  import { BIOS, pieces } from "../lib/bios";
  import type { AppRequest, Settings, UiState } from "../lib/contract";
  import { HELPERS } from "../lib/features";
  import { helpers, isTesting, type Model } from "../lib/model";
  import { availableText, cloudText, helpersText, macText, portText, reachableOutside, wakeMissing, wakeSummary } from "../lib/texts";
  import ClayIcon from "../parts/ClayIcon.svelte";
  import DeviceRow from "../parts/DeviceRow.svelte";
  import Portrait from "../parts/Portrait.svelte";
  import { focus, onEscape } from "../parts/focus";
  import Icon from "../parts/Icon.svelte";
  import Notice from "../parts/Notice.svelte";
  import Row from "../parts/Row.svelte";
  import SaveReport from "../parts/SaveReport.svelte";
  import Switch from "../parts/Switch.svelte";
  import Update from "../parts/Update.svelte";

  interface Props {
    model: Model;
    ui: UiState;
    now: number;
    request: (request: AppRequest) => void;
    go: (view: "home" | "pair" | "television") => void;
    section?: Section;
  }
  let { model, ui, now, request, go, section = $bindable("devices") }: Props = $props();

  type Flag = { [K in keyof Settings]: Settings[K] extends boolean ? K : never }[keyof Settings];
  const FLAGS: { key: Flag; icon: string; title: string; help: string }[] = [
    { key: "allow_control", icon: "puntero", title: "Permitir que manejen este PC", help: "Si lo apagas, solo podrán mirarlo." },
    { key: "allow_power", icon: "apagar", title: "Permitir apagarlo y reiniciarlo", help: "Siempre con un aviso que puedes cancelar aquí." },
    { key: "lock_after_session", icon: "bloquear", title: "Bloquear Windows al terminar", help: "Cuando un dispositivo deje de usarlo." },
    { key: "share_audio", icon: "sonido", title: "Enviar el sonido", help: "Lo que suene en este PC se oye en el celular." },
    { key: "share_clipboard", icon: "hoja", title: "Compartir el portapapeles", help: "Lo que copies en uno se puede pegar en el otro." },
  ];
  const RATES = [30, 60, 120];
  const PICTURES: Partial<Record<Section, string>> = { network: "wifi", wake: "despertar", version: "reiniciar", diagnostics: "datos" };

  const settings = $derived(ui.settings);
  const missing = $derived(wakeMissing(ui.wake));
  const summary = $derived(wakeSummary(ui.wake));
  const bios = $derived.by(() => {
    const { enter, steps } = BIOS[ui.wake.board];
    return ui.wake.can_open_firmware ? steps : [`Reinicia el PC y pulsa ${enter} varias veces en cuanto se encienda.`, ...steps];
  });
  const watchers = $derived(helpers(ui));
  /** Se está preguntando si reiniciar de verdad. */
  let restarting = $state(false);
  /** Se contestó que no: el foco vuelve al botón de donde salió la pregunta. */
  let stayed = $state(false);
  const stay = () => { restarting = false; stayed = true; };
  const rate = $derived(RATES.reduce((best, r) => (Math.abs(r - settings.max_fps) < Math.abs(best - settings.max_fps) ? r : best)));

  /** La que se está escribiendo. Empieza en blanco, y dejarla así es volver al de Slipcast. */
  let cloudUrl = $state<string | null>(null);
  let changer = $state<HTMLElement>();
  function closeCloud() {
    cloudUrl = null;
    changer?.focus();
  }
  const cloudBad = $derived(!!cloudUrl?.trim() && !/^https:\/\/[^\s/]+\.[^\s/]+\/?$/.test(cloudUrl.trim()));

  const up = $derived(model.service === "ready");
  const testing = $derived(isTesting(model));
  /** Terminó con esta lista delante. */
  let tested = $state(false);
  let running = false;
  $effect(() => {
    if (testing || running) tested = !testing && !!model.diagnostics;
    running = testing;
  });

  function change(part: Partial<Settings>) {
    request({ t: "set_settings", settings: { ...settings, ...part } });
  }

  function saveCloud(event: SubmitEvent) {
    event.preventDefault();
    const url = cloudUrl?.trim();
    if (cloudBad || url === undefined) return;
    change(url ? { cloud: "own", cloud_url: url } : { cloud: "slipcast", cloud_url: null });
    closeCloud();
  }

  $effect(() => {
    void section;
    restarting = stayed = tested = false;
  });
  $effect(() => {
    if (section === "diagnostics" && up) request({ t: "diagnostics" });
  });
</script>

<div class="settings">
  <nav aria-label="Ajustes">
    <button class="accion back" title="Volver" onclick={() => go("home")}><Icon name="back" /><span class="label">Volver</span></button>
    <div class="sections" style:--elegida={sections.findIndex(([id]) => id === section)}>
      <span class="here arcilla"></span>
      {#each sections as [id, title] (id)}
        <button class="accion" {title} aria-current={section === id ? "page" : undefined} onclick={() => (section = id)}>
          <span class="picture">
            {#if id === "devices"}<Portrait who="celular" face="despierto" size={36} />
            {:else if id === "pc"}<Portrait who="pc" face="despierto" size={36} />
            {:else}<ClayIcon name={PICTURES[id]!} size={32} />{/if}
          </span><span class="label">{title}</span></button>
      {/each}
    </div>
  </nav>

  <main>
    {#key section}
      <div class="content">
        <h1>{sections.find(([id]) => id === section)?.[1]}</h1>

        {#if section === "devices"}
          {#each ui.devices as device (device.id)}
            <DeviceRow {device} {now} {request} />
          {:else}
            <p class="nota large">Todavía no hay ninguno.</p>
          {/each}
          <button class="accion add" onclick={() => go("pair")}><ClayIcon name="mas" size={28} />Añadir dispositivo</button>

        {:else if section === "pc"}
          {#each FLAGS as { key, icon, title, help } (key)}
            <Row {icon} {title} {help}>
              <Switch label={title} checked={settings[key]} onchange={(on) => change({ [key]: on })} />
            </Row>
          {/each}
          <Row icon="calidad" title="Fluidez máxima" help="Cuadros por segundo que se envían al celular.">
            <div class="fichas" role="group" aria-label="Fluidez máxima" style:--total={RATES.length} style:--elegida={RATES.indexOf(rate)}>
              <span class="arcilla"></span>
              {#each RATES as value (value)}
                <button type="button" aria-pressed={rate === value} onclick={() => change({ max_fps: value })}>{value}</button>
              {/each}
            </div>
          </Row>

        {:else if section === "network"}
          <Row icon="wifi" title="Usar solo la red de casa" help="Sin internet de por medio. No podrás entrar desde fuera.">
            <Switch label="Usar solo la red de casa" checked={settings.lan_only} onchange={(on) => change({ lan_only: on })} />
          </Row>
          {#if !settings.lan_only}
            <Row icon="cable" title="Puerto en el router" {...portText(ui)} />
            <Row icon="internet" title="Punto de encuentro" {...cloudText(ui)}>
              <button class="accion" bind:this={changer} onclick={() => (cloudUrl = cloudUrl === null ? "" : null)}>{cloudUrl === null ? "Cambiar" : "Cancelar"}</button>
            </Row>
            {#if cloudUrl !== null}
              <form onsubmit={saveCloud} {@attach onEscape(closeCloud)}>
                <input class="campo" type="text" {@attach focus} bind:value={cloudUrl} placeholder="https://" spellcheck="false"
                  aria-label="Dirección del punto de encuentro" aria-invalid={cloudBad} />
                <button class="accion" disabled={cloudBad}>Guardar</button>
              </form>
              <p class="nota">{cloudBad ? "La dirección debe empezar por https:// y ser la que dio Cloudflare." : "Escribe la dirección del tuyo, o déjalo vacío para usar el de Slipcast."}</p>
            {/if}
          {/if}
          {#if !reachableOutside(ui) && !settings.lan_only}
            <p class="nota">Por ahora este PC solo se encuentra desde la red de casa.</p>
          {/if}

        {:else if section === "wake"}
          <Row icon="despertar" title="Mantener este PC disponible" help={availableText(ui.wake.sleep)}>
            <!-- Encendido, siempre se puede apagar. -->
            <Switch label="Mantener este PC disponible" checked={settings.keep_available} disabled={!settings.keep_available && ui.wake.sleep.after_s === null}
              onchange={(on) => change({ keep_available: on, sleep_told: true })} />
          </Row>
          <Notice who="pc" face={missing.length ? "preocupado" : [ui.wake.armed, ui.wake.from_shutdown].includes("unknown") ? "despierto" : "feliz"} title={summary.title} help={summary.help} />
          {#each missing as { title, help } (title)}
            <Row icon="alerta" {title} {help} />
          {/each}
          <div class="bios panel">
            <div class="head"><ClayIcon name="ajustes" size={36} /><p>En el BIOS, una sola vez</p></div>
            <p class="nota">Son los ajustes propios del PC, que se abren antes que Windows. {ui.wake.model && `El tuyo es ${ui.wake.model}. `}Los nombres pueden cambiar un poco.</p>
            <ol>
              {#each bios as step (step)}
                <li>{#each pieces(step) as { text, label }, i (i)}{#if label}<b>{text}</b>{:else}{text}{/if}{/each}</li>
              {/each}
            </ol>
            <p class="nota">Deja apagada la opción de encenderse al volver la luz, que suele llamarse <b>Restore AC Power Loss</b> o <b>AC BACK</b>: así este PC no se enciende solo. Después de un corte, puede que tengas que encenderlo una vez con su botón.</p>
            {#if restarting}
              <p>¿Reiniciar este PC ahora? El BIOS solo se ve estando delante de él, no desde el celular.</p>
              <div class="choice" {@attach onEscape(stay)}>
                <button class="boton arcilla chico peligro" onclick={() => { restarting = false; request({ t: "restart_to_firmware" }); }}>Reiniciar</button>
                <button class="accion" {@attach focus} onclick={stay}>Ahora no</button>
              </div>
            {:else if ui.wake.can_open_firmware}
              <div class="choice">
                <button class="accion" {@attach stayed && focus} onclick={() => (restarting = true)}><ClayIcon name="reiniciar" size={28} />Reiniciar y abrir el BIOS</button>
              </div>
            {/if}
          </div>
          {#if HELPERS}
            <Row icon="despertar" state={watchers.length ? (watchers.some((d) => d.online) ? "done" : "failed") : undefined}
              title="Desde fuera de casa" help={helpersText(watchers, now)}>
              {#if !watchers.length}
                <button class="accion" onclick={() => go("television")}><Icon name="tv" />Preparar un televisor</button>
              {/if}
            </Row>
          {/if}
          {#if ui.wake.adapter}
            <p class="nota selectable">{ui.wake.adapter}{ui.wake.mac ? `, ${macText(ui.wake.mac)}` : ""}</p>
          {/if}

        {:else if section === "version"}
          <Update {model} {ui} {now} {request} whole />
          <Row icon="campana" title="Avisarme cuando haya una versión nueva" help={settings.lan_only
            ? "Usas solo la red de casa, así que no se busca por internet. Puedes buscar ahora si quieres." : "Una vez al día pregunta si la hay. No instala nada."}>
            <Switch label="Avisarme cuando haya una versión nueva" checked={settings.notify_updates} onchange={(on) => change({ notify_updates: on })} />
          </Row>

        {:else}
          <div class="tools"><SaveReport saved={model.saved} {request} /></div>
          <p class="nota">Se guarda en este PC. No lleva nombres, direcciones ni lo que escribes o ves, y nadie lo recibe si no lo envías tú.</p>
          <div class="tools">
            <button class="accion" disabled={testing || !up} onclick={() => request({ t: "test_video" })}><Icon name="play" />Probar el video</button>
            <button class="accion" disabled={!up} onclick={() => request({ t: "diagnostics" })}><Icon name="refresh" />Volver a mirar</button>
          </div>
          <p class="nota" role="status">{testing ? "Probando. Tarda menos de un minuto." : tested ? "Prueba terminada. El resultado está en esta lista." : ""}</p>
          {#if model.diagnostics}
            <dl class="selectable panel">
              {#each model.diagnostics as [name, value], i (i)}
                <dt>{name}</dt><dd>{value}</dd>
              {/each}
            </dl>
          {:else}
            <p class="nota large">{up ? "Reuniendo los datos." : "Slipcast no está respondiendo en este PC."}</p>
          {/if}
          <button class="accion add" onclick={() => request({ t: "open_licenses" })}>Licencias</button>
        {/if}
      </div>
    {/key}
  </main>
</div>

<style>
  .settings { display: grid; grid-template-columns: 204px 1fr; grid-row: 1 / -1; min-height: 0; }
  nav { padding: var(--e5) 0 var(--e5) 28px; }
  .back { margin-bottom: var(--e4); }
  .sections { --alto: 48px; position: relative; display: grid; gap: var(--e1); }
  /* Por encima de la losa, que si no tapa el contorno del foco. */
  .sections .accion { position: relative; gap: var(--e3); height: var(--alto); padding-left: var(--e2); }
  .sections .accion[aria-current] { background: none; }
  .picture { display: grid; place-items: center; width: 36px; }
  /* La losa se desliza hasta la sección elegida. */
  .here {
    --c: var(--hoja);
    --d: var(--d-ficha);
    position: absolute;
    inset: 0 0 auto;
    height: var(--alto);
    border-radius: var(--r-ficha);
    translate: 0 calc(var(--elegida) * (var(--alto) + var(--e1)));
    transition: translate var(--aparecer);
  }
  main { overflow-y: auto; scrollbar-width: thin; scrollbar-color: var(--linea) transparent; padding: var(--e5) 24px var(--e3); }
  .content { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--e2); max-width: 620px; }
  h1 { height: 44px; margin-bottom: var(--e3); line-height: 44px; }
  .add { justify-self: start; }
  .bios { display: grid; gap: var(--e2); padding: var(--e2) var(--e4); }
  .head { display: flex; align-items: center; gap: var(--e3); font-weight: 560; }
  .bios ol { display: grid; gap: var(--e1); margin: 0; padding-left: 20px; }
  .bios b { font-weight: 600; }
  .choice { display: flex; align-items: center; gap: var(--e3); }
  .choice > .accion:first-child, .tools { margin-left: calc(-1 * var(--e3)); }
  .tools { display: flex; gap: var(--e2); }
  form { display: flex; gap: var(--e2); padding-left: var(--e4); }
  form .campo { flex: 1; min-width: 0; }
  .content > .nota { padding: 0 var(--e4); }
  .selectable { user-select: text; cursor: text; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: var(--e1) var(--e5); margin: 0; padding: var(--e4); font: var(--t-nota); }
  dt { color: var(--tinta-suave); }
  dd { margin: 0; overflow-wrap: anywhere; }
  /* Con la letra muy grande, a cada sección le queda su dibujo: lo que cuenta importa más. */
  @container (max-height: 400px) or (max-width: 560px) {
    .settings { grid-template-columns: 76px minmax(0, 1fr); }
    nav { padding: var(--e3); overflow-y: auto; scrollbar-width: none; }
    nav .accion { justify-content: center; width: 100%; padding: 0; }
    .label { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    main { padding: var(--e3) var(--e4) var(--e3) var(--e1); }
    h1 { margin-bottom: 0; font-size: 21px; }
    .tools, .choice { flex-wrap: wrap; }
    .tools, .choice > .accion:first-child { margin-left: calc(-1 * var(--e1)); }
    dl { grid-template-columns: minmax(0, 1fr); }
    dd { margin-bottom: var(--e2); }
  }
</style>
