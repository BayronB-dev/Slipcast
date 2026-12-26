/** El celular que se ve, de ejemplo, para revisar el diseño en un navegador: `?estado=visor...`. */
import type { AppEvent, FromViewer, PhoneState, ToViewer } from "../lib/contract";
import { FRAME_HEADER_LEN, FRAME_KEY } from "../lib/contract";
import { say } from "../lib/language.svelte";
import { socketPort, type PortHandlers, type ViewerPort } from "../lib/port";

const WIDTH = 720;
const HEIGHT = 1640;
const phone: PhoneState = {
  screen_on: true, locked: false, can_control: true, can_capture: true, can_type: true, battery: 82, charging: false,
};
const device = (part: Partial<Extract<ToViewer, { t: "device" }>> = {}): ToViewer => ({
  t: "device", name: "moto g60", phone, link: "live", ...part,
});
const file = { t: "file", transfer: 1, id: "baaaaaaaaaaaaaaaaaaaaaaaaa", name: "foto.jpg", sent: 1_200_000, size: 3_400_000, failed: false, incoming: false } as const;

/** Lo que llega del celular: un aviso, o una imagen de ese ancho y ese alto. */
type Step = ToViewer | [width: number, height: number];
const picture = (width: number, height: number): Step[] => [{ t: "stream", width, height }, [width, height]];
const upright = picture(WIDTH, HEIGHT);

/** Lo que llega por el canal y, si hace falta, lo que cuenta la app. */
export const pictured: Record<string, { steps: Step[]; events?: AppEvent[]; version?: string }> = {
  "visor": { steps: [device(), ...upright] },
  "visor-horizontal": { steps: [device(), ...picture(HEIGHT, WIDTH)] },
  "visor-llamando": { steps: [device({ phone: null })] },
  "visor-interrumpido": { steps: [device(), ...upright, device({ link: "interrupted" })] },
  "visor-sin-permiso": { steps: [device(), ...upright, device({ phone: { ...phone, can_control: false } })] },
  "visor-apagado": { steps: [device(), ...upright, device({ phone: { ...phone, screen_on: false } })] },
  "visor-archivo": { steps: [device(), ...upright], events: [file] },
  "visor-recibiendo": { steps: [device(), ...upright], events: [{ ...file, incoming: true }] },
  "visor-soltar": { steps: [device(), ...upright, { t: "drop_target", over: true }] },
  "visor-grabando": { steps: [device(), ...upright, { t: "recording", seconds: 754 }] },
  "visor-horizontal-grabando": { steps: [device(), ...picture(HEIGHT, WIDTH), { t: "recording", seconds: 3753 }] },
  "visor-grabando-cortado": { steps: [device(), ...upright, { t: "recording", seconds: 65 }, device({ link: "interrupted" })] },
  "visor-falta-permiso": { steps: [device(), { t: "ended", reason: "permission_missing" }] },
  "visor-detenido": { steps: [device(), { t: "ended", reason: "stopped_locally" }] },
  "visor-fallido": { steps: [device(), { t: "ended", reason: "failed" }] },
  "visor-sin-sonido": { steps: [device(), ...upright, { t: "sound", state: "no_permission" }] },
  "visor-sonido-imposible": { steps: [device(), ...upright, { t: "sound", state: "unavailable" }] },
  "visor-sonido-aparte": { steps: [device(), ...upright, { t: "sound", state: "on" }, { t: "sound", state: "withheld" }] },
  "visor-sin-actualizar": { steps: [device(), ...upright], version: "0.4.0" },
  "visor-sin-servicio": { steps: [device({ link: "no_service" })] },
  "visor-energia": { steps: [device(), ...upright], events: [{ t: "power", countdown: { action: "shutdown", seconds: 10, firmware: false } }] },
};

declare global {
  interface Window {
    /** Para las pruebas en el navegador: todo lo que el visor habría enviado. */
    sent: FromViewer[];
    /** Y sus capturas. */
    pictures: Blob[];
    /** Los canales que siguen abiertos. */
    channels: Set<unknown>;
    /** Y hacer que llegue algo más del celular. */
    play(steps: Step[]): Promise<void>;
  }
}

export function demoPort(search: string): ViewerPort {
  const query = new URLSearchParams(search);
  // Con un canal de verdad (`examples/visor_de_prueba.rs`) se prueba el camino completo.
  const channel = query.get("canal");
  if (channel) return socketPort(() => Promise.resolve(channel));

  // `?estado=casa&celular=visor-llamando`: desde el inicio, lo que hará el celular al pulsar «Ver celular».
  const example = pictured[query.get("celular") ?? query.get("estado") ?? "visor"] ?? pictured.visor!;
  window.sent = [];
  window.pictures = [];
  window.channels ??= new Set();
  const own = {};
  let handlers: PortHandlers | undefined;
  window.play = async (steps) => {
    if (!handlers) return;
    for (const step of steps) {
      if (Array.isArray(step)) await show(handlers, ...step);
      else handlers.message(step);
    }
  };
  return {
    open(to) {
      handlers = to;
      window.channels.add(own);
      to.opened();
      void window.play(example.steps);
    },
    close: () => void window.channels.delete(own),
    send(message) {
      window.sent.push(message);
      if (message.t === "retry") void window.play(pictured.visor!.steps);
      if (message.t === "record") {
        handlers?.message({ t: "recording", seconds: message.on ? 0 : null });
        if (!message.on) setTimeout(() => handlers?.message({ t: "video_saved", name: "moto g60 2026-12-25 22.40.05.mp4", parts: 1 }), 100);
      }
      return true;
    },
    picture(png) {
      window.pictures.push(png);
      setTimeout(() => handlers?.message({ t: "saved", name: "moto g60 2026-12-25 22.40.05.png" }), 100);
      return true;
    },
  };
}

/** Codifica una pantalla dibujada y la entrega como si viniera del celular. */
async function show(handlers: PortHandlers, width: number, height: number) {
  const canvas = new OffscreenCanvas(width, height);
  draw(canvas.getContext("2d")!, width, height);
  await new Promise<void>((resolve) => {
    const encoder = new VideoEncoder({
      output(chunk) {
        const message = new Uint8Array(FRAME_HEADER_LEN + chunk.byteLength);
        message[0] = chunk.type === "key" ? FRAME_KEY : 0;
        chunk.copyTo(message.subarray(FRAME_HEADER_LEN));
        handlers.frame(message.buffer);
      },
      error: console.error,
    });
    // Para una sola imagen, arrancar el de la tarjeta gráfica cuesta más que codificarla.
    encoder.configure({
      codec: "avc1.42E033", width, height, bitrate: 8_000_000, latencyMode: "realtime", hardwareAcceleration: "prefer-software", avc: { format: "annexb" },
    });
    const image = new VideoFrame(canvas, { timestamp: 0 });
    encoder.encode(image, { keyFrame: true });
    image.close();
    void encoder.flush().then(() => {
      encoder.close();
      resolve();
    });
  });
}

/** Una pantalla de inicio cualquiera, con la paleta de Slipcast. */
function draw(g: OffscreenCanvasRenderingContext2D, width: number, height: number) {
  const colors = ["#4F94E9", "#F38C48", "#61CB7C", "#A89CCF", "#EE6570", "#B4C2CC"];
  const background = g.createLinearGradient(0, 0, width, height);
  background.addColorStop(0, "#35355A");
  background.addColorStop(1, "#1F3B4D");
  g.fillStyle = background;
  g.fillRect(0, 0, width, height);
  g.fillStyle = "#EBF3EC";
  g.font = "600 30px 'Slipcast Redonda', sans-serif";
  g.fillText("22:40", 40, 56);
  g.textAlign = "right";
  g.fillText("82 %", width - 40, 56);
  g.textAlign = "center";
  g.font = "700 150px 'Slipcast Redonda', sans-serif";
  const wide = width > height;
  g.fillText("22:40", wide ? width * 0.24 : width / 2, wide ? height * 0.52 : 380);
  g.font = "450 36px 'Slipcast Redonda', sans-serif";
  g.fillText(say("martes, 22 de diciembre", "Tuesday, December 22"), wide ? width * 0.24 : width / 2, wide ? height * 0.52 + 64 : 444);
  const size = 116;
  const [columns, rows] = wide ? [5, 3] : [4, 5];
  const [left, top] = wide ? [width * 0.47, 130] : [64, height - 1000];
  const [stepX, stepY] = wide ? [160, 170] : [(width - 128 - size) / 3, 178];
  for (let i = 0; i < columns * rows; i++) {
    g.fillStyle = colors[(i * 5 + (i >> 2)) % colors.length];
    g.beginPath();
    g.roundRect(left + (i % columns) * stepX, top + Math.floor(i / columns) * stepY, size, size, 34);
    g.fill();
  }
}
