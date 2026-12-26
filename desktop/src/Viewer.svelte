<script lang="ts">
  import { focus, onEscape } from "./parts/focus";
  import { onMount, tick, untrack } from "svelte";
  import type {
    AppRequest, DeviceId, FileProgress, FromViewer, InputEvent as RemoteInput, PathKind, PhoneSound, PhoneState, StreamEndReason, ToViewer, TouchPoint, ViewerLink,
  } from "./lib/contract";
  import { clockText } from "./lib/clock";
  import { fileHelp, fileTitle } from "./lib/files";
  import { KeyboardMapper, readKey, REPEAT_MS } from "./lib/keyboard";
  import { say } from "./lib/language.svelte";
  import { Latest } from "./lib/latest";
  import { isOver } from "./lib/model";
  import { Player } from "./lib/player";
  import type { ViewerPort } from "./lib/port";
  import { endedText, noAnswerText, permissionsText, soundProblem } from "./lib/texts";
  import { TouchMapper, toPoint, toWheel } from "./lib/touch";
  import { keep, louder, loudness, quieter, recall, toggled, type Volume } from "./lib/volume";
  import { rememberWarned, wasWarned } from "./lib/warned";
  import layout from "./lib/viewer-layout.json";
  import DropHint from "./parts/DropHint.svelte";
  import Icon from "./parts/Icon.svelte";
  import type { IconName } from "./parts/icons";
  import Notice from "./parts/Notice.svelte";
  import { atOnce } from "./parts/press";
  import Stage, { type Picture } from "./parts/Stage.svelte";

  interface Props {
    port: ViewerPort;
    id: DeviceId;
    /** Cómo se llama, hasta que lo diga el canal. */
    called: string;
    /** Por dónde va la conexión, si ya la hay. */
    path: PathKind | null;
    /** La versión de Slipcast que lleva, si se sabe. */
    version: string | null;
    /** El archivo que se le envía, o que envía él. */
    file: FileProgress | undefined;
    error: string | null;
    /** Con otro, la escena y las palabras se ponen de nuevo: su sitio es otro. */
    seat: number;
    /** La ventana ya tiene su forma: antes, la imagen crecería hacia un sitio que se mueve. Medio segundo, como mucho. */
    settled: boolean;
    /** El celular giró y la ventana va hacia su forma nueva. */
    turning: boolean;
    /** Algo la tapa entera un momento, como la cuenta atrás de apagado. */
    behind: boolean;
    request: (request: AppRequest) => void;
    /** Algo salió mal aquí, o ya se leyó. */
    complain: (error: string | null) => void;
    /** Quita los suyos que ya terminaron. */
    dismiss: () => void;
  }
  let { port, id, called, path, version, file, error, seat, settled, turning, behind, request, complain, dismiss }: Props = $props();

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
  const WITHHELD_MS = 6_000;
  /** Lo que se deja ver que la captura o el video se guardó. */
  const SAVED_MS = 5_000;

  /** El de esta vez. Al pasar a otro celular, `port` ya es el del otro cuando este se desmonta, y no se cerraría nunca. */
  // svelte-ignore state_referenced_locally
  const channel = port;
  // svelte-ignore state_referenced_locally
  let name = $state(called);
  let phone = $state.raw<PhoneState | null>(null);
  let link = $state<ViewerLink>("live");
  let size = $state.raw<{ width: number; height: number } | null>(null);
  /** La forma de la imagen que hay pintada: al girar, la de antes sigue como estaba hasta que llega la nueva. */
  let shape = $state<number>();
  /** Ya hay una imagen pintada, aunque todavía no se enseñe. */
  let painted = $state(false);
  let playing = $state(false);
  /** La imagen que se ve es de antes de volver a llamar al celular. */
  let old = $state(false);
  let ended = $state<StreamEndReason | null>(null);
  let late = $state(false);
  let unsupported = $state(false);
  let dropping = $state(false);
  let writing = $state(false);
  let text = $state("");
  /** Se siguió usando el celular: el envío continúa, y hasta que termine su aviso no tapa la imagen. */
  let aside = $state(false);
  /** Ya leyó que le falta un permiso. Solo mirar también vale, y el aviso tapa la imagen. */
  let warned = $state(false);
  let volume = $state.raw(recall());
  /** Los botones del volumen, a la vista. */
  let tuning = $state(false);
  /** Se abrieron con el teclado, y con él se sigue en ellos. */
  let byKey = $state(false);
  let sound = $state<PhoneSound | null>(null);
  /** Ya leyó por qué no se oye. Vuelve a verlo si busca el volumen. */
  let warnedSound = $state(wasWarned());
  /** Suena algo que la app del celular no deja traer. Se cuenta un momento, cada vez que pasa. */
  let withheld = $state(false);
  /** Lo que se acaba de guardar. `parts` lo lleva un video: en cuántos archivos quedó. */
  let saved = $state.raw<{ name: string; parts?: number } | null>(null);
  /** Lo que lleva la grabación, en segundos. Sin ninguna, `null`. */
  let recorded = $state<number | null>(null);
  /** La pantalla del celular de arcilla está creciendo hasta ser la imagen. Ya se puede tocar. */
  let entering = $state(false);

  let canvas: HTMLCanvasElement;
  let cover = $state<HTMLElement>();
  let stage = $state<Stage>();
  let capture: HTMLTextAreaElement;
  let field = $state<HTMLInputElement | null>(null);
  let column: HTMLElement;
  let player: Player | undefined;

  /** Lo que se ve puede no ser lo que hay ahora en el celular. */
  const stale = $derived(old || link !== "live");
  const live = $derived(playing && !ended && !stale);
  const sending = $derived(!!file && !isOver(file));
  /** Solo el número: cada avance del envío llega como un archivo nuevo. */
  const transfer = $derived(file?.transfer);
  const PERMISSIONS = $derived(permissionsText());
  const deaf = $derived(soundProblem(sound, version));
  const asking = $derived(!!phone && !phone.can_capture);
  const stopped = $derived(!!ended || unsupported || link === "no_service");
  /** Sin imagen, la tira va arriba, y la escena le hace sitio: abajo taparía lo que hay que leer y pulsar. */
  const above = $derived(stopped && !dropping);
  /** Lo que ocupa la tira, en píxeles. Vacía, nada. */
  let tall = $state(0);
  /** En lugar de la imagen, o alrededor de ella mientras crece, se ve la escena. */
  const covered = $derived((!playing || stopped || entering) && !behind);
  const face = $derived(dropping ? "asombrado" : ended === "requested" ? "despierto" : ended || unsupported ? "preocupado" : late ? "ausente" : "despierto");
  const message = $derived.by(() => {
    if (link === "no_service") return {
      title: say("Slipcast no está funcionando en este PC", "Slipcast isn't running on this PC"),
      help: say("Se sigue intentando. Si no vuelve, reinicia el PC.", "Still trying. If it doesn't come back, restart the PC."),
    };
    // Haberlo visto antes de volver a llamarlo no cuenta: puede ser que ya no conteste.
    if (ended) return endedText(ended, name, !!size && !old, asking);
    if (unsupported) return {
      title: say("Este PC no puede mostrar el video", "This PC can't show the video"),
      help: say("Actualiza el controlador de la tarjeta gráfica y vuelve a intentarlo.", "Update the graphics card driver and try again."),
    };
    if (late && !size && !asking) return noAnswerText(name);
    return {
      title: say(`Llamando a ${name}`, `Calling ${name}`),
      help: size ? say("Ya contestó. Falta la primera imagen.", "It answered. Waiting for the first image.")
        : asking ? say("Acepta en el celular el aviso para compartir la pantalla.", "On the phone, accept the request to share its screen.")
        : say("Si está en reposo puede tardar unos segundos.", "If it's asleep, this can take a few seconds."),
    };
  });

  /** `hint` es lo que hace, si no basta con su nombre. `time`, lo que enseña junto al icono. */
  const buttons: { icon: IconName; label: string; press: () => void; open?: boolean; hint?: string; time?: string }[] = $derived([
    { icon: "back", label: say("Atrás", "Back"), press: () => input([{ Global: "back" }]) },
    { icon: "home", label: say("Inicio", "Home"), press: () => input([{ Global: "home" }]) },
    { icon: "recents", label: say("Recientes", "Recents"), press: () => input([{ Global: "recents" }]) },
    { icon: "keyboard", label: say("Teclado", "Keyboard"), press: () => ([writing, tuning] = [!writing, false]), open: writing },
    { icon: volume.on ? "volume" : "muted", label: say("Sonido", "Sound"), press: () => ([writing, tuning] = [false, !tuning]), open: tuning },
    { icon: "camera", label: say("Captura de pantalla", "Screenshot"), press: () => { [writing, tuning] = [false, false]; takePicture(); } },
    { icon: recorded === null ? "video" : "stop", label: say("Grabar video", "Record video"), press: record, open: recorded !== null,
      ...(recorded !== null && { hint: say("Detener la grabación", "Stop recording"), time: clockText(recorded) }) },
    { icon: "file", label: say("Enviar archivo", "Send file"), press: () => request({ t: "send_files", id }) },
  ]);

  const send = (what: FromViewer) => channel.send(what);
  function input(events: RemoteInput[]) {
    if (events.length) send({ t: "input", events });
  }

  const tellVolume = () => send({ t: "sound", volume: loudness(volume) });
  function setVolume(next: Volume) {
    volume = next;
    keep(next);
    tellVolume();
  }

  /** Del lienzo, que tiene la imagen tal como llegó: sin nada de esta ventana encima. */
  function takePicture() {
    canvas.toBlob((png) => {
      if (!png || !channel.picture(png)) complain(say("No se pudo hacer la captura. Vuelve a intentarlo.", "Couldn't take the screenshot. Try again."));
    });
  }

  /** Lo que se graba es lo que llega del celular, y lo guarda la app: aquí solo se dice cuándo. */
  function record() {
    tuning = false;
    send({ t: "record", on: recorded === null });
  }

  let since = 0;
  /** La app dice cuánto lleva, y desde ahí se sigue contando. */
  function count(seconds: number | null) {
    recorded = seconds;
    since = performance.now() - (seconds ?? 0) * 1000;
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
        if (m.link === "calling" && link !== "calling") outdate();
        ({ name, phone, link } = m);
        if (link !== "live") releaseAll();
        return;
      case "stream":
        resize(m.width, m.height);
        ended = null;
        late = false;
        return;
      case "ended":
        ended = m.reason;
        painted = playing = false;
        releaseAll();
        return;
      case "drop_target":
        dropping = m.over;
        return;
      case "sound":
        withheld = m.state === "withheld" && sound !== "withheld";
        sound = m.state;
        return;
      case "saved":
        saved = { name: m.name };
        return;
      case "recording":
        count(m.seconds);
        return;
      case "video_saved":
        saved = { name: m.name, parts: m.parts };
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

  function retry() {
    ended = null;
    size = null;
    unsupported = false;
    painted = playing = false;
    late = false;
    player?.reset();
    send({ t: "retry" });
  }

  const leave = () => request({ t: "close_phone", id });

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
          shape = width / height;
        }
        context.drawImage(image, 0, 0);
        painted = true;
        reveal();
        old = false;
      },
      shown: (frame, decode_us) => send({ t: "shown", frame, decode_us }),
      skipped: (frame) => send({ t: "skipped", frame }),
      needKeyframe: () => send({ t: "keyframe" }),
      unsupported: () => (unsupported = true),
    });
    channel.open({ opened: tellVolume, message: hear, frame: (m) => player?.push(m) });

    // El movimiento «crudo» no espera al siguiente refresco del monitor.
    canvas.addEventListener("onpointerrawupdate" in canvas ? "pointerrawupdate" : "pointermove", onpointermove as EventListener);
    // Con `passive` la página se desplazaría o haría zoom por su cuenta.
    canvas.addEventListener("wheel", onwheel, { passive: false });
    return () => {
      releaseAll();
      clearInterval(reminder);
      clearTimeout(arriving);
      entering = false;
      player?.close();
      channel.close();
    };
  });

  /** Con la primera imagen pintada y la ventana ya con su forma, deja de verse la escena. */
  function reveal() {
    if (playing || !painted || !settled) return;
    if (stage && !stopped) {
      entering = true;
      void tick().then(enter);
    }
    playing = true;
  }
  $effect(() => {
    if (settled) untrack(reveal);
  });

  /** La imagen y lo que ocupa entera, esté donde esté ahora. Sin ninguna a la vista, `null`. */
  export function picture(): Picture | null {
    if (!playing || stopped) return null;
    const { style } = canvas, { transform } = style;
    style.transform = "";
    const full = canvas.getBoundingClientRect();
    style.transform = transform;
    return { element: canvas, full, radius: RADIUS, growing: entering };
  }

  /**
   * La imagen ya está puesta en su sitio: se la lleva a la pantalla del celular de arcilla y crecen juntas. Si la ventana cambia
   * a medio camino, se repite, y siguen hacia el sitio nuevo.
   */
  function enter() {
    clearTimeout(arriving);
    arriving = setTimeout(arrive, ENTER_MS);
    const image = entering && picture();
    target = room();
    const grows = image && stage?.enter(image, (part) => {
      if (part < 1 && entering) {
        // El marco se deshace al final, cuando ya sale de la ventana.
        if (cover) cover.style.opacity = String(Math.min(1, 2 - 2 * part));
        return true;
      }
      arrive();
      return false;
    });
    if (!grows) arrive();
  }

  let arriving: ReturnType<typeof setTimeout> | undefined;
  const room = () => `${innerWidth}x${innerHeight}`;
  /** El tamaño de la ventana hacia el que está creciendo. */
  let target = "";
  /** La imagen, en su sitio. */
  function arrive() {
    clearTimeout(arriving);
    if (!entering) return;
    canvas.style.transform = canvas.style.clipPath = canvas.style.opacity = "";
    // Que lo dé por hecho ahora, sin transición.
    void canvas.offsetWidth;
    entering = false;
    if (cover) cover.style.opacity = "";
  }

  // Se cortó a medio camino: el celular vuelve a su sitio.
  $effect(() => {
    if (stopped) arrive();
  });

  /** Con imagen, lo que se escriba es para el celular, o para la caja de texto si está abierta; sin ella, para los botones. */
  function takeKeyboard() {
    if (live && !behind && !(tuning && byKey)) (writing ? field : capture)?.focus({ preventScroll: true });
  }

  $effect(() => {
    if (!behind) return;
    untrack(releaseAll);
    tuning = false;
  });

  $effect(() => {
    void transfer;
    aside = false;
  });

  $effect(takeKeyboard);

  $effect(() => {
    if (size || ended) return;
    const timer = setTimeout(() => (late = true), NO_ANSWER_MS);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    // Con algo delante, espera a que se vea.
    if (!file || !isOver(file) || error || saved || (live && (tuning || writing))) return;
    const timer = setTimeout(dismiss, file.failed ? 8000 : 3000);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    if (!withheld) return;
    const timer = setTimeout(() => (withheld = false), WITHHELD_MS);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    // Con algo que leer antes, espera a que se vea.
    if (!saved || error) return;
    const timer = setTimeout(() => (saved = null), SAVED_MS);
    return () => clearTimeout(timer);
  });

  const recording = $derived(recorded !== null);
  $effect(() => {
    if (!recording) return;
    // Con la ventana minimizada, los avisos llegan tarde: se mira la hora en vez de sumar.
    const timer = setInterval(() => (recorded = Math.round((performance.now() - since) / 1000)), 1000);
    return () => clearInterval(timer);
  });

  // --- Ratón ---

  const at = (e: MouseEvent) => toPoint(e.clientX, e.clientY, canvas.getBoundingClientRect());

  function onpointerdown(e: PointerEvent) {
    // Así el teclado no pierde el foco al tocar la imagen.
    e.preventDefault();
    tuning = false;
    saved = null;
    withheld = false;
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
    if (tuning && e.key === "Escape") return void (tuning = false);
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
    if (pasted.length > MAX_PASTE) complain(say("Ese texto es demasiado largo para pegarlo. Guárdalo en un archivo y envíalo.", "That text is too long to paste. Save it in a file and send it."));
    else input([{ Text: pasted }]);
  }

  function sendText(e: SubmitEvent) {
    e.preventDefault();
    if (text) input([{ Text: text }]);
    text = "";
    takeKeyboard();
  }

  const stopWriting = onEscape(() => (writing = false));
  const stopTuning = onEscape(() => (tuning = false));
</script>

<svelte:window onkeydown={onwindowkey} onblur={releaseAll} onfocus={takeKeyboard} onresize={() => { if (entering && room() !== target) enter(); }} oncontextmenu={(e) => e.preventDefault()} />
<svelte:document onvisibilitychange={() => { if (document.hidden) releaseAll(); }} />

{#snippet silent()}
  <Notice who="celular" face="preocupado" title={deaf?.title ?? ""} help={deaf?.help}>
    {#snippet actions()}<button class="accion" onclick={() => { if (sound) { warnedSound = true; rememberWarned(); } tuning = false; takeKeyboard(); }}>{say("Entendido", "Got it")}</button>{/snippet}
  </Notice>
{/snippet}

{#snippet key(icon: IconName, label: string, change: (now: Volume) => Volume, first = false)}
  <!-- Con el ratón, lo que se escriba después sigue siendo para el celular; con el teclado se sigue en estos botones. -->
  <button class="tile arcilla" title={label} aria-label={label} {@attach first && byKey && focus}
    onclick={(e) => { setVolume(change(volume)); byKey = !e.detail; takeKeyboard(); }}><Icon name={icon} /></button>
{/snippet}

<div class="viewer" inert={behind} style:--margin="{layout.margin}px" style:--column="{layout.column}px">
  <main class="screen">
    <canvas class={{ dim: stale, hidden: !playing || stopped, entering, turning }} style:--radius="{RADIUS}px" bind:this={canvas}
      style:--ratio={shape ?? (size && size.width / size.height)} {onpointerdown} {onpointerup} onlostpointercapture={onpointerup} onpointercancel={releaseAll}></canvas>

    {#if covered}
      {#key seat}
        <div class={["cover", { entering, told: above && tall }]} style:--told="{tall}px" bind:this={cover}>
          <Stage bind:this={stage} phone={face} pc={link === "no_service" ? "preocupado" : "despierto"}
            link={stopped ? "none" : path ?? (size ? "direct" : "searching")} />
          <div class="message" aria-live="polite">
            <h2>{message.title}</h2>
            <p class="nota">{message.help}</p>
            {#if stopped || late}
              <div class="ways">
                {#if (ended || unsupported) && link !== "no_service"}
                  <button class="boton arcilla calido" {@attach focus} onclick={retry}>{ended === "requested" || ended === "stopped_locally" ? say("Ver otra vez", "View again") : say("Reintentar", "Try again")}</button>
                {/if}
                <button class="accion" onclick={leave}>{say("Volver", "Back")}</button>
              </div>
            {/if}
          </div>
        </div>
      {/key}
    {/if}

    <div class={["strips", { above }]} bind:offsetHeight={tall}>
      {#if dropping}
        <DropHint {name} peek={!covered} />
      {:else if saved && !error}
        <Notice who="pc" face="feliz" title={saved.parts ? say("Video guardado", "Video saved") : say("Captura guardada", "Screenshot saved")}
          help={(saved.parts ?? 1) > 1 ? say(`En ${saved.parts} partes, porque el celular giró. La primera es ${saved.name}`, `In ${saved.parts} parts, because the phone rotated. The first one is ${saved.name}`) : saved.name}>
          {#snippet actions()}<button class="accion" onclick={() => { send({ t: "show_saved" }); saved = null; takeKeyboard(); }}>{say("Ver", "Show")}</button>{/snippet}
        </Notice>
      {:else if playing && !ended && stale && link !== "no_service"}
        <Notice who="celular" face="ausente" title={link === "interrupted" ? say("Se cortó. Volviendo a conectar", "Connection lost. Reconnecting") : say("Volviendo a conectar", "Reconnecting")} />
      {:else if error}
        <Notice who="pc" face="preocupado" title={error} urgent>
          {#snippet actions()}<button class="accion" onclick={() => { complain(null); takeKeyboard(); }}>{say("Entendido", "Got it")}</button>{/snippet}
        </Notice>
      {:else if live && tuning && deaf}
        {@render silent()}
      {:else if live && tuning}
        <div class="tune" role="group" aria-label={say("Volumen en este PC", "Volume on this PC")} {@attach stopTuning}>
          {@render key(volume.on ? "volume" : "muted", volume.on ? say("Silenciar", "Mute") : say("Quitar el silencio", "Unmute"), toggled)}
          {@render key("minus", say("Bajar volumen", "Volume down"), quieter)}
          <output class="level" style:--part={volume.on ? volume.volume / 100 : 0}>{volume.on ? say(`${volume.volume}\u00a0%`, `${volume.volume}%`) : say("En silencio", "Muted")}</output>
          {@render key("plus", say("Subir volumen", "Volume up"), louder, true)}
        </div>
      {:else if file && !(live && writing) && !(sending && aside)}
        <Notice who={file.incoming ? "pc" : "celular"} face={file.failed ? "preocupado" : sending ? "despierto" : "feliz"}
          title={fileTitle(file)} help={sending ? fileHelp(file) : undefined} counting={sending}>
          {#snippet actions()}
            {#if file && sending}
              <button class="accion" {...atOnce(() => { request({ t: "cancel_file", transfer: file.transfer }); takeKeyboard(); })}>{say("Cancelar", "Cancel")}</button>
            {/if}
          {/snippet}
        </Notice>
      {:else if live && phone && !phone.screen_on}
        <Notice who="celular" face="dormido" title={say("Pantalla apagada", "Screen off")}>
          {#snippet actions()}<button class="accion" onclick={() => { input([{ Global: "wake_screen" }]); takeKeyboard(); }}>{say("Encender", "Turn on")}</button>{/snippet}
        </Notice>
      {:else if live && phone && !phone.can_control && !warned}
        <Notice who="celular" face="preocupado" title={say("Para manejarlo desde aquí falta un permiso", "To control it from here, a permission is missing")} help={PERMISSIONS}>
          {#snippet actions()}<button class="accion" onclick={() => { warned = true; takeKeyboard(); }}>{say("Entendido", "Got it")}</button>{/snippet}
        </Notice>
      {:else if live && writing && phone && !phone.can_type}
        <Notice who="celular" face="preocupado" title={say("Para escribir desde aquí falta un permiso", "To type from here, a permission is missing")} help={PERMISSIONS} />
      {:else if live && writing}
        <form class="write" onsubmit={sendText} {@attach stopWriting}>
          <input class="campo" bind:this={field} bind:value={text} placeholder={say("Escribe para el celular", "Type for the phone")} aria-label={say("Texto para el celular", "Text for the phone")}
            autocomplete="off" spellcheck="false" />
          <button class="accion">{say("Enviar", "Send")}</button>
        </form>
      {:else if live && sound && deaf && !warnedSound}
        {@render silent()}
      {:else if live && withheld}
        <Notice who="celular" face="despierto" title={say("Esta aplicación no comparte su sonido", "This app doesn't share its sound")} help={say("Se oye en el celular.", "You can hear it on the phone.")} />
      {/if}
    </div>
  </main>

  <div class="column" role="toolbar" aria-label={say("Celular", "Phone")} aria-orientation="vertical" bind:this={column}>
    {#each buttons as { icon, label, press, open, hint, time } (label)}
      <!-- Lo que se graba se puede parar siempre, también durante un corte. -->
      <button class={["tile arcilla", { recording: time }]} title={hint ?? label} aria-label={label} disabled={!live && !time} aria-pressed={open}
        onclick={(e) => { saved = null; byKey = !e.detail; if (open === undefined) tuning = false; press(); takeKeyboard(); }}><Icon name={icon} />{#if time}<span class={["time", { long: time.length > 5 }]}>{time}</span>{/if}</button>
    {/each}
    <!-- «Atrás» es del celular, y en inglés las dos se dirían igual. -->
    <button class="tile arcilla back" title={say("Volver", "Back to Slipcast")} aria-label={say("Volver", "Back to Slipcast")} onclick={leave}><Icon name="leave" /></button>
  </div>
  <p class="oculto" role="status">{recording ? say("Grabando", "Recording") : ""}</p>

  <textarea class="capture" bind:this={capture} aria-label={say("Lo que escribas va al celular. Con F6 pasas a los botones, y con F6 vuelves", "What you type goes to the phone. Press F6 to go to the buttons, and F6 to come back")} tabindex="-1"
    autocomplete="off" autocapitalize="off" spellcheck="false" {onkeydown} {onkeyup} {onpaste}
    oninput={(e) => { if (!(e as unknown as InputEvent).isComposing) flush(); }} oncompositionend={flush}></textarea>
</div>

<style>
  .viewer {
    display: grid;
    /* La altura es la de la ventana aunque los botones no quepan: con el celular tumbado, si no, la imagen se corría
       hacia abajo y perdía su borde. */
    grid-template: minmax(0, 1fr) / minmax(0, 1fr) var(--column);
    min-height: 0;
    padding: var(--margin) 0 var(--margin) var(--margin);
  }
  .screen {
    container-type: size;
    position: relative;
    display: grid;
    place-items: center;
    min-height: 0;
  }
  canvas {
    display: block;
    /* Lo más grande que quepa, sin deformarse. */
    width: min(100cqw, 100cqh * var(--ratio, 0.44));
    aspect-ratio: var(--ratio, 0.44);
    border-radius: var(--radius);
    touch-action: none;
    transition: opacity var(--aparecer);
  }
  /* Por delante también de las figuras. */
  canvas.entering { z-index: 2; transition: none; }
  /* Mientras la ventana gira la llena, aunque le falte un trozo: la nueva empezaría como una tira en medio. */
  .turning { width: 100%; height: 100%; aspect-ratio: auto; object-fit: cover; }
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
  /* Con la tira arriba encogen las figuras, y solo si hace falta. Las palabras no se mueven: hay un botón que pulsar. */
  @container (min-width: 161px) and (min-height: 361px) {
    .told { grid-template-rows: minmax(calc(var(--told) + 2 * var(--e2)), 1fr) minmax(0, 330px) auto minmax(0, 1fr); }
    .told > :global(.stage) { grid-row: 2; }
    .told > .message { grid-row: 3; }
  }
  /* Al crecer, el celular pasa por delante de las palabras. */
  .cover > :global(.stage) { z-index: 1; }
  .cover.entering { pointer-events: none; }
  .cover.entering .message { opacity: 0; transition: opacity var(--pulsar); }
  /* Maximizada, las palabras siguen debajo de las figuras. */
  .message { display: grid; grid-template-columns: minmax(0, 1fr); justify-items: start; justify-self: center; gap: var(--e1); width: min(100%, 460px); padding: 0 var(--e5); }
  .ways { display: flex; flex-wrap: wrap; align-items: center; gap: var(--e1) var(--e3); margin-top: var(--e4); }
  .ways .accion:first-child { margin-left: calc(-1 * var(--e3)); }
  /* Con la letra grande caben justas: que no se metan debajo de los botones de la ventana. */
  @container (max-width: 240px) {
    .message { padding: 0 var(--e1) 0 var(--e3); }
    .message .boton { height: auto; min-height: 50px; padding: 5px var(--e4); }
  }
  /* Con el celular tumbado, las palabras van al lado de las figuras, o de lo que cuente la tira. */
  @container (max-height: 360px) {
    .cover { grid-template: minmax(0, 1fr) / repeat(2, minmax(0, 1fr)); align-content: normal; padding: 0; }
    .told > :global(.stage) { visibility: hidden; }
    .message { align-content: safe center; padding: var(--e1) var(--e4); overflow-y: auto; scrollbar-width: none; }
  }
  /* Y si además la letra es muy grande, mandan las palabras. */
  @container (max-height: 210px) {
    .cover { grid-template: minmax(0, 1fr) / minmax(0, 1fr); }
    .cover > :global(.stage) { display: none; }
  }
  /* Por delante de la imagen también mientras crece. */
  .strips { position: absolute; z-index: 3; inset: auto var(--e2) var(--e2); }
  .strips > :global(*) { max-width: 560px; margin-inline: auto; }
  .strips :global(.notice) { background: var(--mesa); }
  .above { inset: var(--e2) var(--e2) auto; }
  /* Si es más alta que la ventana, se desplaza. */
  @container (max-height: 360px) { .above { right: 50%; max-height: 100%; overflow-y: auto; scrollbar-width: none; } }
  @container (max-height: 210px) { .strips { right: var(--e2); max-height: 100%; overflow-y: auto; scrollbar-width: none; } }
  /* En la más estrecha caben justas las palabras largas. */
  @container (max-width: 160px) { .strips { inset-inline: var(--e1); } }
  .write { display: flex; gap: var(--e1); padding: var(--e2); border-radius: var(--r-fila); background: var(--mesa); }
  .write .campo { flex: 1; min-width: 0; }
  /* Con el celular tumbado no hace falta que cruce toda la imagen. */
  .tune { display: flex; align-items: center; gap: var(--e2); max-width: 400px; margin: 0 auto; padding: var(--e2) var(--e3); border-radius: var(--r-fila); background: var(--mesa); }
  .tune .tile { flex: none; height: 40px; }
  /* Delante de la sombra de los botones que tiene a los lados. */
  .level { position: relative; z-index: 1; flex: 1; min-width: 0; display: grid; justify-items: center; gap: var(--e1); font: var(--t-nota); font-variant-numeric: tabular-nums; white-space: nowrap; }
  /* Un surco que se llena. */
  .level::after {
    content: "";
    width: 100%;
    height: 8px;
    border-radius: 4px;
    background: linear-gradient(90deg, var(--encendido) calc(var(--part) * 100%), var(--hundido) 0);
  }
  /* En el visor más estrecho los botones se llevan toda la línea. */
  @container (max-width: 260px) {
    .tune { flex-wrap: wrap; justify-content: space-between; }
    .tune .tile { flex: 1; height: 32px; }
    .level { flex: 1 0 100%; order: -1; }
  }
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
  }
  .tile:where(:enabled:hover) { transform: translateY(-1px); }
  .tile:enabled:active, .tile[aria-pressed="true"] { --d: 2px; transform: translateY(2px) scale(0.95); transition: transform var(--pulsar), box-shadow var(--pulsar); }
  .tile[aria-pressed="true"] { --c: var(--encendido); }
  .tile:disabled { opacity: 0.45; cursor: default; }
  /* Grabando: de qué color, lo sabe todo el mundo. El tiempo va debajo del icono y, si la ficha es baja, a su lado. */
  .tile.recording { --c: var(--error); align-content: center; gap: 1px; }
  .recording > :global(svg) { width: 18px; height: 18px; fill: currentColor; }
  .time { font: 640 11px/12px var(--fuente); font-variant-numeric: tabular-nums; }
  .time.long { font-size: 10px; letter-spacing: -0.02em; }
  @media (forced-colors: active) {
    .tile[aria-pressed="true"] { background: Highlight; color: HighlightText; }
    .level::after { border: 1px solid; background: linear-gradient(90deg, Highlight calc(var(--part) * 100%), Canvas 0); forced-color-adjust: none; }
  }
  .back { margin-top: auto; }
  @container (max-height: 380px) {
    .recording { grid-auto-flow: column; justify-content: center; gap: 2px; width: 56px; }
    .recording > :global(svg) { width: 13px; height: 13px; }
  }
  /* Tumbado en la ventana más pequeña, el sitio es para los botones. */
  @container (max-height: 280px) { .column { gap: 2px; } }
  /* Más baja aún, de dos en dos. El de grabar ocupa una fila mientras cuenta: así llenan las mismas. */
  @container (max-height: 260px) {
    .column { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: minmax(0, 1fr); align-items: stretch; padding: 0 var(--e1); }
    .column .tile { width: auto; }
    .recording { grid-column: span 2; grid-auto-flow: row; }
    .back { margin-top: 0; }
  }
  /* Con la letra muy grande en una pantalla pequeña, hasta el borde de la ventana. */
  @container (max-height: 140px) {
    .column { gap: 0 2px; margin-block: calc(2px - var(--margin)); }
    .recording { grid-auto-flow: column; }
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
  }
</style>
