import { FRAME_HEADER_LEN, FRAME_KEY } from "./contract";
import { readKeyframe } from "./h264";

export interface PlayerHost {
  /** Pinta el cuadro. Quien llama lo cierra después. */
  paint(frame: VideoFrame): void;
  shown(frame: number, decodeUs: number): void;
  skipped(frame: number): void;
  needKeyframe(): void;
  /** Ningún decodificador de este equipo puede con el video. */
  unsupported(): void;
}

/** Fallos seguidos, sin un solo cuadro entre medias, antes de probar otra cosa. */
const TRIES_WITH_HARDWARE = 2;
const TRIES = 5;

/**
 * Decodifica según llega y pinta en cuanto hay imagen: no hay cola ni reloj de por medio.
 * Tras cualquier fallo empieza de nuevo con una imagen completa.
 */
export class Player {
  private readonly host: PlayerHost;
  private decoder: VideoDecoder | null = null;
  private signature = "";
  private waitingKey = true;
  private failures = 0;
  private tick = 0;
  private closed = false;
  /** Cuadros dentro del decodificador, por su marca de tiempo. */
  private inside = new Map<number, { frame: number; since: number }>();

  constructor(host: PlayerHost) {
    this.host = host;
  }

  /** Un cuadro tal como llega por el canal, con su cabecera. */
  push(message: ArrayBuffer) {
    if (this.closed || message.byteLength <= FRAME_HEADER_LEN) return;
    const view = new DataView(message);
    const frame = view.getUint32(4, true);
    let data: Uint8Array = new Uint8Array(message, FRAME_HEADER_LEN);
    const key = (view.getUint8(0) & FRAME_KEY) !== 0;
    if (key) {
      const header = readKeyframe(data);
      if (header && !this.prepare(header.codec, header.signature)) return this.host.skipped(frame);
      if (header) data = header.data;
      // Una clave sin SPS solo sirve si el decodificador ya conoce el video.
      else if (!this.decoder) return this.restart(frame);
      this.waitingKey = false;
    } else if (this.waitingKey) {
      return this.host.skipped(frame);
    }
    const timestamp = this.tick++;
    this.inside.set(timestamp, { frame, since: performance.now() });
    try {
      this.decoder!.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp, data }));
    } catch {
      this.fail();
    }
  }

  /** Lo que llegue después no lo ve nadie. */
  close() {
    this.closed = true;
    this.discard();
  }

  /** La persona quiere volver a intentarlo: como si nada hubiera fallado. */
  reset() {
    this.discard();
    this.failures = 0;
  }

  /** `false` si no queda nada por probar. */
  private prepare(codec: string, signature: string): boolean {
    if (this.failures >= TRIES) return false;
    if (this.decoder && signature === this.signature) return true;
    const decoder = this.decoder ?? new VideoDecoder({
      output: (image) => this.output(image),
      error: () => {
        // El aviso puede venir de uno que ya se cambió por otro.
        if (this.decoder === decoder) this.fail();
      },
    });
    this.decoder = decoder;
    this.signature = signature;
    decoder.configure({
      codec,
      optimizeForLatency: true,
      hardwareAcceleration: this.failures < TRIES_WITH_HARDWARE ? "prefer-hardware" : "no-preference",
    });
    return true;
  }

  private output(image: VideoFrame) {
    const done = this.inside.get(image.timestamp);
    this.inside.delete(image.timestamp);
    this.failures = 0;
    this.host.paint(image);
    image.close();
    if (done) this.host.shown(done.frame, Math.round((performance.now() - done.since) * 1000));
  }

  private restart(frame: number) {
    this.host.skipped(frame);
    this.waitingKey = true;
    this.host.needKeyframe();
  }

  private fail() {
    this.discard();
    this.failures++;
    if (this.failures >= TRIES) this.host.unsupported();
    else this.host.needKeyframe();
  }

  private discard() {
    if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    this.decoder = null;
    this.waitingKey = true;
    for (const { frame } of this.inside.values()) this.host.skipped(frame);
    this.inside.clear();
  }
}
