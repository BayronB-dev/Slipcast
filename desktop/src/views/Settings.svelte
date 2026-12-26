<script lang="ts" module>
  const SECTIONS = ["devices", "pc", "network", "wake", "version", "diagnostics"] as const;
  export type Section = (typeof SECTIONS)[number];
</script>

<script lang="ts">
  import { biosGuides, pieces } from "../lib/bios";
  import type { AppRequest, Settings, UiState } from "../lib/contract";
  import { HELPERS } from "../lib/features";
  import { say, type Language } from "../lib/language.svelte";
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
    /** El idioma que eligió la persona; `null`, el de Windows. */
    chosen: Language | null;
    now: number;
    request: (request: AppRequest) => void;
    go: (view: "home" | "pair" | "television") => void;
    section?: Section;
  }
  let { model, ui, chosen, now, request, go, section = $bindable("devices") }: Props = $props();

  type Flag = { [K in keyof Settings]: Settings[K] extends boolean ? K : never }[keyof Settings];
  // Se está aquí justo cuando se cambia de idioma: nada de lo que se lee puede ser una constante.
  const titles: Record<Section, string> = $derived({
    devices: say("Dispositivos", "Devices"),
    pc: say("Este PC", "This PC"),
    network: say("Conexión", "Connection"),
    wake: say("Encendido", "Power"),
    version: say("Versión", "Version"),
    diagnostics: say("Diagnóstico", "Diagnostics"),
  });
  const flags: { key: Flag; icon: string; title: string; help: string }[] = $derived([
    {
      key: "allow_control", icon: "puntero",
      title: say("Permitir que manejen este PC", "Allow controlling this PC"),
      help: say("Si lo apagas, solo podrán mirarlo.", "If you turn this off, they can only view it."),
    },
    {
      key: "allow_power", icon: "apagar",
      title: say("Permitir apagarlo y reiniciarlo", "Allow shutting down and restarting"),
      help: say("Siempre con un aviso que puedes cancelar aquí.", "Always with a warning you can cancel here."),
    },
    {
      key: "lock_after_session", icon: "bloquear",
      title: say("Bloquear Windows al terminar", "Lock Windows when done"),
      help: say("Cuando un dispositivo deje de usarlo.", "When a device stops using it."),
    },
    {
      key: "share_audio", icon: "sonido",
      title: say("Enviar el sonido", "Send sound"),
      help: say("Lo que suene en este PC se oye en el celular.", "What plays on this PC is heard on the phone."),
    },
    {
      key: "share_clipboard", icon: "hoja",
      title: say("Compartir el portapapeles", "Share the clipboard"),
      help: say("Lo que copies en uno se puede pegar en el otro.", "What you copy on one can be pasted on the other."),
    },
    {
      key: "phone_alerts", icon: "campana",
      title: say("Mostrar las notificaciones del celular", "Show phone notifications"),
      help: say("Se encienden en el celular: Ajustes, Desde el PC. Con este PC bloqueado no se ven.",
        "Turn them on from the phone: Settings, From the PC. Nothing shows while this PC is locked."),
    },
  ]);
  /** Cada idioma se llama como en él: quien no entienda lo que hay a su alrededor reconoce el suyo. */
  const languages: [Language | null, string][] = $derived([[null, say("Automático", "Automatic")], ["es", "Español"], ["en", "English"]]);
  const RATES = [30, 60, 120];
  const PICTURES: Partial<Record<Section, string>> = { network: "wifi", wake: "despertar", version: "reiniciar", diagnostics: "datos" };

  const settings = $derived(ui.settings);
  const missing = $derived(wakeMissing(ui.wake));
  const summary = $derived(wakeSummary(ui.wake));
  const bios = $derived.by(() => {
    const { enter, steps } = biosGuides()[ui.wake.board];
    return ui.wake.can_open_firmware ? steps
      : [say(`Reinicia el PC y pulsa ${enter} varias veces en cuanto se encienda.`, `Restart the PC and press ${enter} repeatedly as soon as it turns on.`), ...steps];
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
  <nav aria-label={say("Ajustes", "Settings")}>
    <button class="accion back" title={say("Volver", "Back")} onclick={() => go("home")}><Icon name="back" /><span class="label">{say("Volver", "Back")}</span></button>
    <div class="sections" style:--elegida={SECTIONS.indexOf(section)}>
      <span class="here arcilla"></span>
      {#each SECTIONS as id (id)}
        <button class="accion" title={titles[id]} aria-current={section === id ? "page" : undefined} onclick={() => (section = id)}>
          <span class="picture">
            {#if id === "devices"}<Portrait who="celular" face="despierto" size={36} />
            {:else if id === "pc"}<Portrait who="pc" face="despierto" size={36} />
            {:else}<ClayIcon name={PICTURES[id]!} size={32} />{/if}
          </span><span class="label">{titles[id]}</span></button>
      {/each}
    </div>
  </nav>

  <main>
    {#key section}
      <div class="content">
        <h1>{titles[section]}</h1>

        {#if section === "devices"}
          {#each ui.devices as device (device.id)}
            <DeviceRow {device} {now} {request} />
          {:else}
            <p class="nota large">{say("Todavía no hay ninguno.", "There are none yet.")}</p>
          {/each}
          <button class="accion add" onclick={() => go("pair")}><ClayIcon name="mas" size={28} />{say("Añadir dispositivo", "Add device")}</button>

        {:else if section === "pc"}
          {#each flags as { key, icon, title, help } (key)}
            <Row {icon} {title} {help}>
              <Switch label={title} checked={settings[key]} onchange={(on) => change({ [key]: on })} />
            </Row>
          {/each}
          <Row icon="calidad" title={say("Fluidez máxima", "Maximum smoothness")} help={say("Cuadros por segundo que se envían al celular.", "Frames per second sent to the phone.")}>
            <div class="fichas" role="group" aria-label={say("Fluidez máxima", "Maximum smoothness")} style:--total={RATES.length} style:--elegida={RATES.indexOf(rate)}>
              <span class="arcilla"></span>
              {#each RATES as value (value)}
                <button type="button" aria-pressed={rate === value} onclick={() => change({ max_fps: value })}>{value}</button>
              {/each}
            </div>
          </Row>
          <Row icon="internet" title={say("Idioma", "Language")} help={say("Automático es el de Windows.", "Automatic follows Windows.")}>
            <div class="fichas languages" role="group" aria-label={say("Idioma", "Language")} style:--total={languages.length} style:--elegida={languages.findIndex(([id]) => id === chosen)}>
              <span class="arcilla"></span>
              {#each languages as [id, name] (id)}
                <button type="button" lang={id} aria-pressed={chosen === id} onclick={() => request({ t: "set_language", language: id })}>{name}</button>
              {/each}
            </div>
          </Row>

        {:else if section === "network"}
          <Row icon="wifi" title={say("Usar solo la red de casa", "Use only the home network")}
            help={say("Sin internet de por medio. No podrás entrar desde fuera.", "Nothing goes through the internet. You won't be able to enter from away.")}>
            <Switch label={say("Usar solo la red de casa", "Use only the home network")} checked={settings.lan_only} onchange={(on) => change({ lan_only: on })} />
          </Row>
          {#if !settings.lan_only}
            <Row icon="cable" title={say("Puerto en el router", "Router port")} {...portText(ui)} />
            <Row icon="internet" title={say("Punto de encuentro", "Meeting point")} {...cloudText(ui)}>
              <button class="accion" bind:this={changer} onclick={() => (cloudUrl = cloudUrl === null ? "" : null)}>{cloudUrl === null ? say("Cambiar", "Change") : say("Cancelar", "Cancel")}</button>
            </Row>
            {#if cloudUrl !== null}
              <form onsubmit={saveCloud} {@attach onEscape(closeCloud)}>
                <input class="campo" type="text" {@attach focus} bind:value={cloudUrl} placeholder="https://" spellcheck="false"
                  aria-label={say("Dirección del punto de encuentro", "Meeting point address")} aria-invalid={cloudBad} />
                <button class="accion" disabled={cloudBad}>{say("Guardar", "Save")}</button>
              </form>
              <p class="nota">{cloudBad
                ? say("La dirección debe empezar por https:// y ser la que dio Cloudflare.", "The address must start with https:// and be the one Cloudflare gave you.")
                : say("Escribe la dirección del tuyo, o déjalo vacío para usar el de Slipcast.", "Enter the address of your own, or leave it empty to use Slipcast's.")}</p>
            {/if}
          {/if}
          {#if !reachableOutside(ui) && !settings.lan_only}
            <p class="nota">{say("Por ahora este PC solo se encuentra desde la red de casa.", "For now, this PC can only be found from the home network.")}</p>
          {/if}

        {:else if section === "wake"}
          <Row icon="despertar" title={say("Mantener este PC disponible", "Keep this PC available")} help={availableText(ui.wake.sleep)}>
            <!-- Encendido, siempre se puede apagar. -->
            <Switch label={say("Mantener este PC disponible", "Keep this PC available")} checked={settings.keep_available} disabled={!settings.keep_available && ui.wake.sleep.after_s === null}
              onchange={(on) => change({ keep_available: on, sleep_told: true })} />
          </Row>
          <Notice who="pc" face={missing.length ? "preocupado" : [ui.wake.armed, ui.wake.from_shutdown].includes("unknown") ? "despierto" : "feliz"} title={summary.title} help={summary.help} />
          {#each missing as { title, help } (title)}
            <Row icon="alerta" {title} {help} />
          {/each}
          <div class="bios panel">
            <div class="head"><ClayIcon name="ajustes" size={36} /><p>{say("En el BIOS, una sola vez", "In the BIOS, just once")}</p></div>
            <p class="nota">{say("Son los ajustes propios del PC, que se abren antes que Windows.", "These are the PC's own settings, which open before Windows.")}
              {ui.wake.model && say(`El tuyo es ${ui.wake.model}.`, `Yours is ${ui.wake.model}.`)}
              {say("Los nombres pueden cambiar un poco.", "Names may vary a little.")}</p>
            <ol>
              {#each bios as step (step)}
                <li>{#each pieces(step) as { text, label }, i (i)}{#if label}<b>{text}</b>{:else}{text}{/if}{/each}</li>
              {/each}
            </ol>
            <p class="nota">{#each pieces(say(
              "Deja apagada la opción de encenderse al volver la luz, que suele llamarse *Restore AC Power Loss* o *AC BACK*: así este PC no se enciende solo. Después de un corte, puede que tengas que encenderlo una vez con su botón.",
              "Leave off the option to turn on when power returns, usually called *Restore AC Power Loss* or *AC BACK*: that way this PC won't turn on by itself. After an outage, you may need to turn it on once with its button.",
            )) as { text, label }, i (i)}{#if label}<b>{text}</b>{:else}{text}{/if}{/each}</p>
            {#if restarting}
              <p>{say("¿Reiniciar este PC ahora? El BIOS solo se ve estando delante de él, no desde el celular.", "Restart this PC now? You can only see the BIOS in front of the PC, not from the phone.")}</p>
              <div class="choice" {@attach onEscape(stay)}>
                <button class="boton arcilla chico peligro" onclick={() => { restarting = false; request({ t: "restart_to_firmware" }); }}>{say("Reiniciar", "Restart")}</button>
                <button class="accion" {@attach focus} onclick={stay}>{say("Ahora no", "Not now")}</button>
              </div>
            {:else if ui.wake.can_open_firmware}
              <div class="choice">
                <button class="accion" {@attach stayed && focus} onclick={() => (restarting = true)}><ClayIcon name="reiniciar" size={28} />{say("Reiniciar y abrir el BIOS", "Restart and open the BIOS")}</button>
              </div>
            {/if}
          </div>
          {#if HELPERS}
            <Row icon="despertar" state={watchers.length ? (watchers.some((d) => d.online) ? "done" : "failed") : undefined}
              title={say("Desde fuera de casa", "When you're away from home")} help={helpersText(watchers, now)}>
              {#if !watchers.length}
                <button class="accion" onclick={() => go("television")}><Icon name="tv" />{say("Preparar un televisor", "Set up a TV")}</button>
              {/if}
            </Row>
          {/if}
          {#if ui.wake.adapter}
            <p class="nota selectable">{ui.wake.adapter}{ui.wake.mac ? `, ${macText(ui.wake.mac)}` : ""}</p>
          {/if}

        {:else if section === "version"}
          <Update {model} {ui} {now} {request} whole />
          <Row icon="campana" title={say("Avisarme cuando haya una versión nueva", "Tell me when there's a new version")} help={settings.lan_only
            ? say("Usas solo la red de casa, así que no se busca por internet. Puedes buscar ahora si quieres.", "You use only the home network, so Slipcast doesn't check over the internet. You can check now if you like.")
            : say("Una vez al día pregunta si la hay. No instala nada.", "Checks once a day. It doesn't install anything.")}>
            <Switch label={say("Avisarme cuando haya una versión nueva", "Tell me when there's a new version")} checked={settings.notify_updates} onchange={(on) => change({ notify_updates: on })} />
          </Row>

        {:else}
          <div class="tools"><SaveReport saved={model.saved} {request} /></div>
          <p class="nota">{say(
            "Se guarda en este PC. No lleva nombres, direcciones ni lo que escribes o ves, y nadie lo recibe si no lo envías tú.",
            "It's saved on this PC. It doesn't include names, addresses, or what you type or see, and no one gets it unless you send it.",
          )}</p>
          <div class="tools">
            <button class="accion" disabled={testing || !up} onclick={() => request({ t: "test_video" })}><Icon name="play" />{say("Probar el video", "Test video")}</button>
            <button class="accion" disabled={!up} onclick={() => request({ t: "diagnostics" })}><Icon name="refresh" />{say("Volver a mirar", "Check again")}</button>
          </div>
          <p class="nota" role="status">{testing ? say("Probando. Tarda menos de un minuto.", "Testing. It takes less than a minute.") : tested ? say("Prueba terminada. El resultado está en esta lista.", "Test finished. The result is in this list.") : ""}</p>
          {#if model.diagnostics}
            <dl class="selectable panel">
              {#each model.diagnostics as [name, value], i (i)}
                <dt>{name}</dt><dd>{value}</dd>
              {/each}
            </dl>
          {:else}
            <p class="nota large">{up ? say("Reuniendo los datos.", "Gathering the data.") : say("Slipcast no está respondiendo en este PC.", "Slipcast isn't responding on this PC.")}</p>
          {/if}
          <button class="accion add" onclick={() => request({ t: "open_licenses" })}>{say("Licencias", "Licenses")}</button>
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
  .languages > button { padding: 0 var(--e2); }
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
    /* Los tres nombres no caben en una fila: uno debajo de otro. */
    .languages { grid-auto-flow: row; grid-auto-rows: 34px; height: auto; min-width: 150px; }
    .languages > .arcilla { inset: 3px 3px auto; width: auto; height: 34px; translate: 0 calc(var(--elegida) * 100%); }
    dl { grid-template-columns: minmax(0, 1fr); }
    dd { margin-bottom: var(--e2); }
  }
</style>
