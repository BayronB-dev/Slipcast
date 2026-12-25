<script lang="ts">
  import { focus, onEscape } from "./parts/focus";
  import { onMount, tick } from "svelte";
  import type { FileProgress, FromViewer, InputEvent as RemoteInput, PhoneState, StreamEndReason, ToViewer, TouchPoint, ViewerLink } from "./lib/contract";
  import { KeyboardMapper, readKey, REPEAT_MS } from "./lib/keyboard";
  import { Latest } from "./lib/latest";
  import { isOver } from "./lib/model";
  import { Player } from "./lib/player";
  import type { ViewerPort } from "./lib/port";
  import { endedText, noAnswerText, sizeText } from "./lib/texts";
  import { TouchMapper, toPoint, toWheel } from "./lib/touch";
  import layout from "./lib/viewer-layout.json";
  import Calm from "./parts/Calm.svelte";
  import DropHint from "./parts/DropHint.svelte";
  import Icon from "./parts/Icon.svelte";
  import type { IconName } from "./parts/icons";
  import Notice from "./parts/Notice.svelte";
  import Stage, { type Follow } from "./parts/Stage.svelte";

  let { port }: { port: ViewerPort } = $props();

  /** El que mueve un dedo no necesita más de 125 avisos por segundo; el que solo pasa por encima, menos. */
  const DRAG_EVERY_MS = 8;
  const HOVER_EVERY_MS = 100;
  /** Lo que cabe en un mensaje del canal, con margen. */
  const MAX_PASTE = 1_000_000;
  /** El servicio se rinde a los 20 segundos; antes conviene decir que tarda. */
  const NO_ANSWER_MS = 8_000;
  /** Las esquinas de la imagen. */
  const RADIUS = 22;
  /** Si la ventana deja de dibujar a medio camino, la imagen no se queda a medias. */
  const ENTER_MS = 900;

  let name = $state("tu celular");
  let phone = $state.raw<PhoneState | null>(null);
  let link = $state<ViewerLink>("live");
  let size = $state.raw<{ width: number; height: number } | null>(null);
  let playing = $state(false);
  /** La imagen que se ve es de antes de volver a llamar al celular. */
  let old = $state(false);
  let ended = $state<StreamEndReason | null>(null);
  let late = $state(false);
  let unsupported = $state(false);
  let dropping = $state(false);
  let writing = $state(false);
  let text = $state("");
  let file = $state.raw<FileProgress | null>(null);
  /** Se siguió usando el celular: el envío continúa, y hasta que termine su aviso no tapa la imagen. */
  let aside = $state(false);
  let error = $state<string | null>(null);
  /** Ya leyó que le falta un permiso. Solo mirar también vale, y el aviso tapa la imagen. */
  let warned = $state(false);
  /** La pantalla del celular de arcilla está creciendo hasta ser la imagen. Ya se puede tocar. */
  let entering = $state(false);

  let canvas: HTMLCanvasElement;
  let cover = $state<HTMLElement>();
  let stage = $state<Stage>();
  let capture: HTMLTextAreaElement;
  let column: HTMLElement;
  let player: Player | undefined;

  /** Lo que se ve puede no ser lo que hay ahora en el celular. */
  const stale = $derived(old || link !== "live");
  const live = $derived(playing && !ended && !stale);
  const sending = $derived(!!file && !isOver(file));
  const asking = $derived(!!phone && !phone.can_capture);
  const stopped = $derived(!!ended || unsupported || link === "no_service");
  /** En lugar de la imagen, o alrededor de ella mientras crece, se ve la escena. */
  const covered = $derived(!playing || stopped || entering);
  const face = $derived(dropping ? "asombrado" : ended === "requested" ? "despierto" : ended || unsupported ? "preocupado" : late ? "ausente" : "despierto");
  const message = $derived.by(() => {
    if (link === "no_service") return { title: "Slipcast no está funcionando en este PC", help: "Se sigue intentando. Si no vuelve, reinicia el PC." };
    // Haberlo visto antes de volver a llamarlo no cuenta: puede ser que ya no conteste.
    if (ended) return endedText(ended, name, !!size && !old, asking);
    if (unsupported) return { title: "Este PC no puede mostrar el video", help: "Actualiza el controlador de la tarjeta gráfica y vuelve a intentarlo." };
    if (size) return { title: `Llamando a ${name}`, help: "Ya contestó. Falta la primera imagen." };
    if (asking) return { title: `Llamando a ${name}`, help: "Acepta en el celular el aviso para compartir la pantalla." };
    if (late) return noAnswerText(name);
    return { title: `Llamando a ${name}`, help: "Si está en reposo puede tardar unos segundos." };
  });

  const buttons: { icon: IconName; label: string; press: () => void }[] = [
    { icon: "back", label: "Atrás", press: () => input([{ Global: "back" }]) },
    { icon: "home", label: "Inicio", press: () => input([{ Global: "home" }]) },
    { icon: "recents", label: "Recientes", press: () => input([{ Global: "recents" }]) },
    { icon: "keyboard", label: "Teclado", press: () => (writing = !writing) },
    { icon: "file", label: "Enviar archivo", press: () => send({ t: "send_files" }) },
  ];

  /** Los que la persona canceló: su fallo no es noticia. */
  const cancelled = new Set<number>();

  const send = (what: FromViewer) => port.send(what);
  function input(events: RemoteInput[]) {
    if (events.length) send({ t: "input", events });
  }

  const touch = new TouchMapper();
  const keyboard = new KeyboardMapper();
  const moves = new Latest<TouchPoint[]>((touches) => send({ t: "move", touches }));

  /** Nada queda pulsado en el celular si aquí se pierde el ratón o el teclado. */
  function releaseAll() {
    moves.clear();
    const [release] = [...touch.cancel(), ...keyboard.cancel()];
    if (release) input([release]);
    remind();
  }

  let reminder: ReturnType<typeof setInterval> | undefined;

  /** Mientras quede algo pulsado hay que ir recordándolo. */
  function remind() {
    const held = keyboard.repeat().length > 0;
    if (held) reminder ??= setInterval(() => input(keyboard.repeat()), REPEAT_MS);
    else {
      clearInterval(reminder);
      reminder = undefined;
    }
  }

  function hear(m: ToViewer) {
    switch (m.t) {
      case "device":
        if (closing) close();
        if (m.link === "calling" && link !== "calling") outdate();
        ({ name, phone, link } = m);
        if (link !== "live") releaseAll();
        // Lo que estuviera enviando se perdió con el servicio.
        if (link === "no_service") file = null;
        return;
      case "stream":
        resize(m.width, m.height);
        ended = null;
        late = false;
        return;
      case "ended":
        ended = m.reason;
        playing = false;
        releaseAll();
        return;
      case "file":
        if (cancelled.has(m.transfer)) return;
        if (m.transfer !== file?.transfer) aside = false;
        file = m;
        return;
      case "drop_target":
        dropping = m.over;
        return;
      case "error":
        error = m.text;
        return;
    }
  }

  /** Ya no vale la imagen que hay, ni lo que falte por decodificar. */
  function outdate() {
    old = true;
    player?.reset();
    // Si la imagen nueva se adelantó a este aviso, con el celular quieto no llegaría otra.
    send({ t: "keyframe" });
  }

  /** El aviso de un giro y su primera imagen viajan por caminos distintos: llega antes cualquiera. */
  function resize(width: number, height: number) {
    if (size?.width === width && size.height === height) return;
    if (size) {
      // A mitad de un arrastre, el dedo ya no está donde parecía. Y a mitad de la entrada, el destino es otro.
      releaseAll();
      arrive();
    }
    size = { width, height };
  }

  function cancelFile() {
    if (!file) return;
    cancelled.add(file.transfer);
    send({ t: "cancel_file", transfer: file.transfer });
    file = null;
  }

  function retry() {
    ended = null;
    size = null;
    unsupported = false;
    playing = false;
    late = false;
    player?.reset();
    send({ t: "retry" });
  }

  /** La ventana no tiene otra forma visible de cerrarse: si ahora no hay canal, en cuanto vuelva. */
  let closing = false;
  function close() {
    closing = !send({ t: "close" });
  }

  onMount(() => {
    // Sin transparencia y sin esperar al compositor: la imagen sale en cuanto se pinta.
    const context = canvas.getContext("2d", { alpha: false, desynchronized: true })!;
    player = new Player({
      paint(image) {
        const { displayWidth: width, displayHeight: height } = image;
        // Cambiar el tamaño borra el lienzo: solo se hace aquí, justo antes de pintar.
        if (!size || canvas.width !== width || canvas.height !== height) {
          canvas.width = width;
          canvas.height = height;
          resize(width, height);
        }
        context.drawImage(image, 0, 0);
        if (!playing && stage && !stopped) {
          entering = true;
          void tick().then(enter);
        }
        playing = true;
        old = false;
      },
      shown: (frame, decode_us) => send({ t: "shown", frame, decode_us }),
      skipped: (frame) => send({ t: "skipped", frame }),
      needKeyframe: () => send({ t: "keyframe" }),
      unsupported: () => (unsupported = true),
    });
    port.open({ message: hear, frame: (m) => player?.push(m) });

    // El movimiento «crudo» no espera al siguiente refresco del monitor.
    canvas.addEventListener("onpointerrawupdate" in canvas ? "pointerrawupdate" : "pointermove", onpointermove as EventListener);
    // Con `passive` la página se desplazaría o haría zoom por su cuenta.
    canvas.addEventListener("wheel", onwheel, { passive: false });
    return () => {
      clearInterval(reminder);
      player?.close();
    };
  });

  /** La imagen ya está puesta en su sitio: se la lleva a la pantalla del celular de arcilla y crecen juntas. */
  function enter() {
    const to = canvas.getBoundingClientRect();
    const follow: Follow = ({ x, y, width, height, radius }, part) => {
      if (part === 1 || !entering) return arrive();
      const scale = Math.max(width / to.width, height / to.height);
      canvas.style.transform = `translate(${x + width / 2 - to.x - to.width / 2}px, ${y + height / 2 - to.y - to.height / 2}px) scale(${scale})`;
      canvas.style.clipPath = `inset(${(to.height - height / scale) / 2}px ${(to.width - width / scale) / 2}px round ${(radius + (RADIUS - radius) * part) / scale}px)`;
      // El marco se deshace al final, cuando ya sale de la ventana.
      if (cover) cover.style.opacity = String(Math.min(1, 2 - 2 * part));
    };
    if (stage?.enter(to, follow)) arriving = setTimeout(arrive, ENTER_MS);
    else arrive();
  }

  let arriving: ReturnType<typeof setTimeout> | undefined;
  /** La imagen, en su sitio. También si la ventana cambia de forma a medio camino: el destino ya sería otro. */
  function arrive() {
    clearTimeout(arriving);
    entering = false;
    canvas.style.transform = canvas.style.clipPath = "";
    if (cover) cover.style.opacity = "";
  }

  // Se cortó a medio camino: el celular vuelve a su sitio.
  $effect(() => {
    if (stopped) arrive();
  });

  /** Con imagen, lo que se escriba es para el celular; sin ella, para los botones. */
  function takeKeyboard() {
    if (live && !writing) capture.focus({ preventScroll: true });
  }

  $effect(takeKeyboard);

  $effect(() => {
    if (size || ended) return;
    const timer = setTimeout(() => (late = true), NO_ANSWER_MS);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    if (!file || !isOver(file)) return;
    const timer = setTimeout(() => (file = null), file.failed ? 8000 : 3000);
    return () => clearTimeout(timer);
  });

  // --- Ratón ---

  const at = (e: MouseEvent) => toPoint(e.clientX, e.clientY, canvas.getBoundingClientRect());

  function onpointerdown(e: PointerEvent) {
    // Así el teclado no pierde el foco al tocar la imagen.
    e.preventDefault();
    takeKeyboard();
    if (!live) return;
    aside = true;
    canvas.setPointerCapture(e.pointerId);
    moves.clear();
    // Los paneles de emojis y de composición se abren donde está escribiendo.
    capture.style.left = `${e.clientX}px`;
    capture.style.top = `${e.clientY}px`;
    input(touch.press(e.button, at(e), e.ctrlKey));
  }

  function onpointermove(e: PointerEvent) {
    if (!live) return;
    // Con otro botón pulsado a la vez, soltar el izquierdo llega como movimiento.
    if (touch.touching && !(e.buttons & 1)) return onpointerup(e);
    moves.push(touch.move(at(e)), touch.touching ? DRAG_EVERY_MS : HOVER_EVERY_MS);
  }

  function onpointerup(e: PointerEvent) {
    if (!touch.touching) return;
    moves.clear();
    input(touch.release(0, at(e)));
  }

  function onwheel(e: WheelEvent) {
    e.preventDefault();
    if (!live || touch.touching) return;
    const wheel = toWheel(e);
    if (!wheel.length) return;
    // La rueda actúa donde está el ratón, y ese sitio viaja aparte.
    moves.clear();
    moves.push(touch.move(at(e)), HOVER_EVERY_MS);
    input(wheel);
  }

  // --- Teclado ---

  function onkeydown(e: KeyboardEvent) {
    // Todo lo demás es para el celular, también Tab: sin esto, quien no usa el ratón no podría
    // llegar a los botones.
    if (e.key === "F6") return void column.querySelector<HTMLElement>("button:enabled")?.focus();
    // Sin imagen, las teclas son para los botones de esta ventana.
    const events = live && keyboard.down(readKey(e));
    if (!events) return;
    e.preventDefault();
    input(events);
    remind();
  }

  /** De los botones se vuelve al celular con la misma tecla, o con Esc. */
  function onwindowkey(e: KeyboardEvent) {
    if ((e.key === "F6" || e.key === "Escape") && column.contains(e.target as Node)) takeKeyboard();
  }

  function onkeyup(e: KeyboardEvent) {
    input(keyboard.up(readKey(e)));
    remind();
  }

  /** Lo que la página ya convirtió en texto: letras, tildes, emojis, dictado o pegado. */
  function flush() {
    // Un programa que teclea un emoji lo entrega en dos mitades, y una sola no es texto.
    if (/[\uD800-\uDBFF]$/.test(capture.value)) return;
    const typed = capture.value;
    capture.value = "";
    if (typed && live) input([{ Text: typed }]);
  }

  /**
   * Lo pegado no pasa por el campo: con unos miles de líneas, el navegador tarda medio minuto en
   * colocarlas y mientras tanto no se mueve nada.
   */
  function onpaste(e: ClipboardEvent) {
    e.preventDefault();
    const pasted = e.clipboardData?.getData("text/plain").replace(/\r\n?/g, "\n");
    if (!pasted || !live) return;
    if (pasted.length > MAX_PASTE) error = "Ese texto es demasiado largo para pegarlo. Guárdalo en un archivo y envíalo.";
    else input([{ Text: pasted }]);
  }

  function sendText(e: SubmitEvent) {
    e.preventDefault();
    if (text) input([{ Text: text }]);
    text = "";
  }

  const stopWriting = onEscape(() => (writing = false));
</script>

<svelte:window onkeydown={onwindowkey} onblur={releaseAll} onfocus={takeKeyboard} onresize={arrive} oncontextmenu={(e) => e.preventDefault()} />
<svelte:document onvisibilitychange={() => { if (document.hidden) releaseAll(); }} />

<Calm />

<div class="viewer" style:--margin="{layout.margin}px" style:--column="{layout.column}px">
  <main class="screen">
    <canvas class={{ dim: stale, hidden: !playing || stopped, entering }} style:--radius="{RADIUS}px" bind:this={canvas}
      style:--ratio={size ? size.width / size.height : undefined} {onpointerdown} {onpointerup} onlostpointercapture={onpointerup} onpointercancel={releaseAll}></canvas>

    {#if covered}
      <div class={["cover", { entering }]} bind:this={cover}>
        <Stage bind:this={stage} phone={face} pc={link === "no_service" ? "preocupado" : "despierto"}
          link={stopped ? "none" : size ? "direct" : "searching"} />
        <div class="message" aria-live="polite">
          <h2>{message.title}</h2>
          <p class="nota">{message.help}</p>
          {#if (ended || unsupported) && link !== "no_service"}
            <button class="boton arcilla calido" {@attach focus} onclick={retry}>{ended === "requested" || ended === "stopped_locally" ? "Volver a ver" : "Reintentar"}</button>
          {/if}
        </div>
      </div>
    {/if}

    <div class="strips">
      {#if dropping}
        <DropHint {name} peek={!covered} />
      {:else if playing && !ended && stale && link !== "no_service"}
        <Notice who="celular" face="ausente" title={link === "interrupted" ? "Se cortó. Volviendo a conectar" : "Volviendo a conectar"} />
      {:else if error}
        <Notice who="pc" face="preocupado" title={error} urgent>
          {#snippet actions()}<button class="accion" onclick={() => { error = null; takeKeyboard(); }}>Entendido</button>{/snippet}
        </Notice>
      {:else if file && !(live && writing) && !(sending && aside)}
        <Notice who="celular" face={file.failed ? "preocupado" : sending ? "despierto" : "feliz"}
          title={file.failed ? `No se pudo enviar ${file.name}` : sending ? `Enviando ${file.name}` : `${file.name} ya está en el celular`}
          help={sending ? `${sizeText(file.sent)} de ${sizeText(file.size)}` : undefined} counting={sending}>
          {#snippet actions()}
            {#if file && sending}
              <button class="accion" onclick={() => { cancelFile(); takeKeyboard(); }}>Cancelar</button>
            {/if}
          {/snippet}
        </Notice>
      {:else if live && phone && !phone.screen_on}
        <Notice who="celular" face="dormido" title="Pantalla apagada">
          {#snippet actions()}<button class="accion" onclick={() => { input([{ Global: "wake_screen" }]); takeKeyboard(); }}>Encender</button>{/snippet}
        </Notice>
      {:else if live && phone && !phone.can_control && !warned}
        <Notice who="celular" face="preocupado" title="Para manejarlo desde aquí falta un permiso" help="Abre Slipcast en el celular y entra en Ajustes > Permisos.">
          {#snippet actions()}<button class="accion" onclick={() => { warned = true; takeKeyboard(); }}>Entendido</button>{/snippet}
        </Notice>
      {:else if live && writing && phone && !phone.can_type}
        <Notice who="celular" face="preocupado" title="Para escribir desde aquí falta un permiso" help="Abre Slipcast en el celular y entra en Ajustes > Permisos." />
      {:else if live && writing}
        <form class="write" onsubmit={sendText} {@attach stopWriting}>
          <input class="campo" {@attach focus} bind:value={text} placeholder="Escribe para el celular" aria-label="Texto para el celular"
            autocomplete="off" spellcheck="false" />
          <button class="accion">Enviar</button>
        </form>
      {/if}
    </div>
  </main>

  <div class="column" role="toolbar" aria-label="Celular" aria-orientation="vertical" bind:this={column}>
    <span class="grip" title="Mover la ventana"><Icon name="grip" /></span>
    {#each buttons as { icon, label, press } (icon)}
      <button class="tile arcilla" title={label} aria-label={label} disabled={!live} aria-pressed={icon === "keyboard" ? writing : undefined}
        onclick={() => { press(); takeKeyboard(); }}><Icon name={icon} /></button>
    {/each}
    <button class="tile arcilla close" title="Cerrar" aria-label="Cerrar" onclick={close}><Icon name="close" /></button>
  </div>

  <textarea class="capture" bind:this={capture} aria-label="Lo que escribas va al celular. Con F6 pasas a los botones, y con F6 vuelves" tabindex="-1"
    autocomplete="off" autocapitalize="off" spellcheck="false" {onkeydown} {onkeyup} {onpaste}
    oninput={(e) => { if (!(e as unknown as InputEvent).isComposing) flush(); }} oncompositionend={flush}></textarea>
</div>

<style>
  .viewer {
    display: grid;
    /* La altura es la de la ventana aunque los botones no quepan: con el celular tumbado, si no, la imagen se corría
       hacia abajo y perdía su borde. */
    grid-template: minmax(0, 1fr) / minmax(0, 1fr) var(--column);
    height: 100dvh;
    padding: var(--margin) 0 var(--margin) var(--margin);
    overflow: hidden;
    /* Se mueve desde cualquier borde o hueco: no hay barra de título. */
    -webkit-app-region: drag;
  }
  .screen {
    container-type: size;
    position: relative;
    display: grid;
    place-items: center;
    min-height: 0;
    -webkit-app-region: no-drag;
  }
  canvas {
    display: block;
    /* Lo más grande que quepa, sin deformarse. */
    width: min(100cqw, 100cqh * var(--ratio, 0.44));
    aspect-ratio: var(--ratio, 0.44);
    /* Al girar, la última imagen no se estira mientras llega la nueva. */
    object-fit: contain;
    border-radius: var(--radius);
    touch-action: none;
    transition: opacity var(--aparecer);
  }
  canvas.entering { z-index: 1; }
  .dim { opacity: 0.45; }
  .hidden { visibility: hidden; }
  .cover {
    position: absolute;
    inset: 0;
    display: grid;
    grid-template: minmax(0, 330px) auto / minmax(0, 1fr);
    align-content: center;
    padding-bottom: var(--e3);
  }
  .cover.entering { pointer-events: none; }
  .cover.entering .message { opacity: 0; transition: opacity var(--pulsar); }
  .message { display: grid; grid-template-columns: minmax(0, 1fr); justify-items: start; gap: var(--e1); padding: 0 var(--e5); }
  .message .boton { margin-top: var(--e4); }
  /* Con la letra grande caben justas: que no se metan debajo de los botones de la ventana. */
  @container (max-width: 240px) {
    .message { padding: 0 var(--e1) 0 var(--e3); }
    .message .boton { height: auto; min-height: 50px; padding: 5px var(--e4); }
  }
  /* Con el celular tumbado, las palabras van al lado de las figuras. */
  @container (max-height: 360px) {
    .cover { grid-template: minmax(0, 1fr) / repeat(2, minmax(0, 1fr)); align-content: normal; padding: 0; }
    .message { align-content: safe center; padding: var(--e1) var(--e4); overflow-y: auto; scrollbar-width: none; }
  }
  /* Y si además la letra es muy grande, mandan las palabras. */
  @container (max-height: 210px) {
    .cover { grid-template: minmax(0, 1fr) / minmax(0, 1fr); }
    .cover > :global(.stage) { display: none; }
  }
  .strips { position: absolute; inset: auto var(--e2) var(--e2); }
  .strips :global(.notice) { background: var(--mesa); }
  .write { display: flex; gap: var(--e1); padding: var(--e2); border-radius: var(--r-fila); background: var(--mesa); }
  .write .campo { flex: 1; min-width: 0; }
  .column { display: flex; flex-direction: column; align-items: center; gap: var(--e1); }
  /* Fichas crema: su icono es de línea, porque aquí lo que importa es la imagen de al lado. */
  .tile {
    --c: var(--crema);
    --d: var(--d-ficha);
    display: grid;
    place-items: center;
    width: 44px;
    /* Con el celular tumbado en una pantalla pequeña no caben a su tamaño: se aplanan todos por igual. */
    flex: 0 1 44px;
    min-height: 0;
    padding: 0;
    border-radius: var(--r-ficha);
    cursor: pointer;
    transition: transform var(--soltar), box-shadow 300ms, opacity var(--aparecer);
    -webkit-app-region: no-drag;
  }
  .tile:where(:enabled:hover) { transform: translateY(-1px); }
  .tile:enabled:active, .tile[aria-pressed="true"] { --d: 2px; transform: translateY(2px) scale(0.95); transition: transform var(--pulsar), box-shadow var(--pulsar); }
  .tile[aria-pressed="true"] { --c: var(--encendido); }
  .tile:disabled { opacity: 0.45; cursor: default; }
  @media (forced-colors: active) {
    .tile[aria-pressed="true"] { background: Highlight; color: HighlightText; }
  }
  .close { margin-top: auto; }
  .grip { display: grid; place-items: center; flex: 0 1 32px; min-height: 0; width: 44px; color: var(--tinta-suave); }
  /* Con la letra muy grande, de dos en dos. La ventana también se mueve desde los bordes. */
  @media (max-height: 200px) {
    .column { display: grid; grid-template-columns: 1fr 1fr; align-items: stretch; padding: 0 var(--e1); }
    .tile { width: auto; }
    .close { margin-top: 0; }
    .grip { display: none; }
  }
  /* Existe para recibir el teclado; se ve a través de lo que aparece en el celular. */
  .capture {
    position: fixed;
    width: 1px;
    height: 1em;
    padding: 0;
    border: 0;
    outline: 0;
    background: none;
    color: transparent;
    caret-color: transparent;
    resize: none;
    opacity: 0;
    pointer-events: none;
    -webkit-app-region: no-drag;
  }
</style>
