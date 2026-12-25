/** Visor de ejemplo para revisar el diseño en un navegador: `?estado=visor...`. */
import type { FromViewer, PhoneState, ToViewer } from "../lib/contract";
import { FRAME_HEADER_LEN, FRAME_KEY } from "../lib/contract";
import { socketPort, type PortHandlers, type ViewerPort } from "../lib/port";

const WIDTH = 720;
const HEIGHT = 1640;
const phone: PhoneState = {
  screen_on: true, locked: false, can_control: true, can_capture: true, can_type: true, battery: 82, charging: false,
};
const device = (part: Partial<Extract<ToViewer, { t: "device" }>> = {}): ToViewer => ({
  t: "device", name: "moto g60", phone, link: "live", ...part,
});
const file = { t: "file", transfer: 1, id: "b", name: "foto.jpg", sent: 1_200_000, size: 3_400_000, failed: false } as const;

/** Lo que llega del celular: un aviso, o una imagen de ese ancho y ese alto. */
type Step = ToViewer | [width: number, height: number];
const picture = (width: number, height: number): Step[] => [{ t: "stream", width, height }, [width, height]];
const upright = picture(WIDTH, HEIGHT);

const examples: Record<string, Step[]> = {
  "visor": [device(), ...upright],
  "visor-horizontal": [device(), ...picture(HEIGHT, WIDTH)],
  "visor-llamando": [device({ phone: null })],
  "visor-interrumpido": [device(), ...upright, device({ link: "interrupted" })],
  "visor-sin-permiso": [device(), ...upright, device({ phone: { ...phone, can_control: false } })],
  "visor-apagado": [device(), ...upright, device({ phone: { ...phone, screen_on: false } })],
  "visor-archivo": [device(), ...upright, file],
  "visor-soltar": [device(), ...upright, { t: "drop_target", over: true }],
  "visor-falta-permiso": [device(), { t: "ended", reason: "permission_missing" }],
  "visor-detenido": [device(), { t: "ended", reason: "stopped_locally" }],
  "visor-fallido": [device(), { t: "ended", reason: "failed" }],
  "visor-sin-servicio": [device({ link: "no_service" })],
};

declare global {
  interface Window {
    /** Para las pruebas en el navegador: todo lo que el visor habría enviado. */
    sent: FromViewer[];
    /** Y hacer que llegue algo más del celular. */
    play(steps: Step[]): Promise<void>;
  }
}

export function demoPort(search: string): ViewerPort {
  const query = new URLSearchParams(search);
  // Con un canal de verdad (`examples/visor_de_prueba.rs`) se prueba el camino completo.
  const channel = query.get("canal");
  if (channel) return socketPort(() => Promise.resolve(channel));

  const state = query.get("estado") ?? "visor";
  window.sent = [];
  let handlers: PortHandlers;
  window.play = async (steps) => {
    for (const step of steps) {
      if (Array.isArray(step)) await show(handlers, ...step);
      else handlers.message(step);
    }
  };
  return {
    open(to) {
      handlers = to;
      void window.play(examples[state] ?? examples.visor);
    },
    send(message) {
      window.sent.push(message);
      if (message.t === "retry") void window.play(examples.visor);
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
    encoder.configure({
      codec: "avc1.42E033", width, height, bitrate: 8_000_000, latencyMode: "realtime", avc: { format: "annexb" },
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
  g.fillText("martes, 22 de diciembre", wide ? width * 0.24 : width / 2, wide ? height * 0.52 + 64 : 444);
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
