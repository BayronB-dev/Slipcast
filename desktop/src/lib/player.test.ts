import { beforeEach, describe, expect, it, vi } from "vitest";
import { Latest } from "./latest";
import { Player } from "./player";

const bytes = (hex: string) => hex.split(" ").map((b) => parseInt(b, 16));
const SPS = bytes("00 00 00 01 67 42 c0 2a 8c 68 0b 40 cf f9 66 a0 21 a0 20 f0 88 46 a0");
const OTHER_SPS = bytes("00 00 00 01 67 64 00 20 ac 16 dc 16 81 9f f2 cd c0 43 40 41 34 11 08 dc");
const IDR = bytes("00 00 00 01 65 88 84 00");
const SLICE = bytes("00 00 00 01 41 9a 24");

function message(id: number, key: boolean, data: number[]): ArrayBuffer {
  const out = new Uint8Array(8 + data.length);
  out[0] = key ? 1 : 0;
  new DataView(out.buffer).setUint32(4, id, true);
  out.set(data, 8);
  return out.buffer;
}
const key = (id: number, sps = SPS) => message(id, true, [...sps, ...IDR]);
const delta = (id: number) => message(id, false, SLICE);

/** Imita al de Chrome: entrega cuando se le dice y falla cuando se le dice. */
class FakeDecoder {
  static all: FakeDecoder[] = [];
  state = "unconfigured";
  configs: VideoDecoderConfig[] = [];
  chunks: { type: string; timestamp: number }[] = [];
  private init: VideoDecoderInit;
  constructor(init: VideoDecoderInit) {
    this.init = init;
    FakeDecoder.all.push(this);
  }
  configure(config: VideoDecoderConfig) {
    this.state = "configured";
    this.configs.push(config);
  }
  decode(chunk: { type: string; timestamp: number }) {
    if (this.state !== "configured") throw new DOMException("closed", "InvalidStateError");
    this.chunks.push(chunk);
  }
  close() {
    this.state = "closed";
  }
  deliver(count = 1) {
    for (const { timestamp } of this.chunks.splice(0, count)) {
      const image = { timestamp, close: vi.fn() };
      images.push(image);
      this.init.output(image as unknown as VideoFrame);
    }
  }
  fail() {
    this.state = "closed";
    this.init.error(new DOMException("roto", "EncodingError"));
  }
}
let images: { close: ReturnType<typeof vi.fn> }[] = [];

beforeEach(() => {
  FakeDecoder.all = [];
  images = [];
  vi.stubGlobal("VideoDecoder", FakeDecoder);
  vi.stubGlobal("EncodedVideoChunk", class { constructor(init: object) { Object.assign(this, init); } });
});

function setup() {
  const log: string[] = [];
  const player = new Player({
    paint: () => log.push("pinta"),
    shown: (id) => log.push(`mostrado ${id}`),
    skipped: (id) => log.push(`descartado ${id}`),
    needKeyframe: () => log.push("pide clave"),
    unsupported: () => log.push("no se puede"),
  });
  return { player, log, take: () => log.splice(0), last: () => FakeDecoder.all.at(-1)! };
}

describe("reproductor", () => {
  it("espera una imagen completa y luego pinta cada cuadro en cuanto sale", () => {
    const { player, take, last } = setup();
    player.push(delta(1));
    expect(take()).toEqual(["descartado 1"]);
    player.push(key(2));
    player.push(delta(3));
    expect(last().configs).toEqual([
      { codec: "avc1.42C02A", optimizeForLatency: true, hardwareAcceleration: "prefer-hardware" },
    ]);
    expect(last().chunks.map((c) => c.type)).toEqual(["key", "delta"]);
    last().deliver(2);
    expect(take()).toEqual(["pinta", "mostrado 2", "pinta", "mostrado 3"]);
    expect(images.every((i) => i.close.mock.calls.length === 1), "cada imagen se cierra una vez").toBe(true);
  });

  it("cerrado ya no hace caso de lo que llegue", () => {
    const { player, take } = setup();
    player.push(key(1));
    player.close();
    take();
    player.push(key(2));
    expect([take(), FakeDecoder.all.length]).toEqual([[], 1]);
  });

  it("solo se configura de nuevo si cambia el video", () => {
    const { player, last } = setup();
    player.push(key(1));
    player.push(key(2));
    expect(last().configs).toHaveLength(1);
    player.push(key(3, OTHER_SPS));
    expect(last().configs.map((c) => c.codec)).toEqual(["avc1.42C02A", "avc1.640020"]);
    expect(FakeDecoder.all, "el mismo decodificador: no se pierde lo que tenía dentro").toHaveLength(1);
  });

  it("tras un fallo tira lo que había dentro y pide una imagen completa", () => {
    const { player, take, last } = setup();
    player.push(key(1));
    player.push(delta(2));
    last().deliver();
    take();
    last().fail();
    expect(take()).toEqual(["descartado 2", "pide clave"]);
    player.push(delta(3));
    expect(take()).toEqual(["descartado 3"]);
    player.push(key(4));
    last().deliver();
    expect(take()).toEqual(["pinta", "mostrado 4"]);
    expect(FakeDecoder.all).toHaveLength(2);
  });

  it("si la tarjeta gráfica no puede, prueba sin ella y al final se rinde", () => {
    const { player, take, last } = setup();
    const used = [];
    for (let id = 0; id < 9; id++) {
      const before = FakeDecoder.all.length;
      player.push(key(id));
      if (FakeDecoder.all.length > before) {
        used.push(last().configs[0].hardwareAcceleration);
        last().fail();
      }
    }
    expect(used).toEqual(["prefer-hardware", "prefer-hardware", "no-preference", "no-preference", "no-preference"]);
    const log = take();
    expect(log.filter((l) => l === "no se puede")).toHaveLength(1);
    expect(log.slice(-4)).toEqual(["descartado 5", "descartado 6", "descartado 7", "descartado 8"]);
  });

  it("si la persona lo vuelve a intentar, empieza de cero", () => {
    const { player, take, last } = setup();
    for (let id = 0; id < 6; id++) {
      const before = FakeDecoder.all.length;
      player.push(key(id));
      if (FakeDecoder.all.length > before) last().fail();
    }
    expect(take()).toContain("no se puede");
    player.reset();
    player.push(key(10));
    expect(last().configs[0].hardwareAcceleration).toBe("prefer-hardware");
    last().deliver();
    expect(take()).toEqual(["pinta", "mostrado 10"]);
  });

  it("un fallo aislado de vez en cuando no agota los intentos", () => {
    const { player, take, last } = setup();
    for (let id = 0; id < 20; id += 1) {
      player.push(key(id));
      last().deliver();
      last().fail();
    }
    expect(take()).not.toContain("no se puede");
    expect(last().configs[0].hardwareAcceleration).toBe("prefer-hardware");
  });

  it("una clave sin SPS sirve solo si ya se conoce el video", () => {
    const { player, take, last } = setup();
    player.push(message(1, true, IDR));
    expect(take()).toEqual(["descartado 1", "pide clave"]);
    player.push(key(2));
    player.push(message(3, true, IDR));
    expect(last().chunks).toHaveLength(2);
  });

  it("los mensajes cortados se ignoran", () => {
    const { player, take } = setup();
    player.push(new ArrayBuffer(0));
    player.push(new ArrayBuffer(8));
    expect(take()).toEqual([]);
  });
});

describe("solo lo más reciente", () => {
  it("el primero sale enseguida y luego uno por intervalo", () => {
    vi.useFakeTimers();
    const sent: number[] = [];
    const latest = new Latest<number>((v) => sent.push(v));
    latest.push(1, 8);
    latest.push(2, 8);
    latest.push(3, 8);
    expect(sent).toEqual([1]);
    vi.advanceTimersByTime(8);
    expect(sent).toEqual([1, 3]);
    vi.advanceTimersByTime(80);
    expect(sent, "sin novedades no repite").toEqual([1, 3]);
    latest.push(4, 8);
    latest.push(5, 8);
    latest.clear();
    vi.advanceTimersByTime(80);
    expect(sent, "lo olvidado no sale").toEqual([1, 3, 4]);
    latest.push(6, 8);
    vi.advanceTimersByTime(80);
    expect(sent, "ni siquiera más tarde").toEqual([1, 3, 4, 6]);
    vi.useRealTimers();
  });
});
