import { describe, expect, it } from "vitest";
import { readKeyframe, withoutReordering } from "./h264";

const bytes = (hex: string) => Uint8Array.from(hex.split(" ").map((b) => parseInt(b, 16)));
const hex = (data: Uint8Array | null) => data && [...data].map((b) => b.toString(16).padStart(2, "0")).join(" ");

// SPS reales de Chrome 159 a 720x1640; las variantes sin promesa se cortaron de ellos.
const BASELINE = "67 42 c0 2a 8c 68 0b 40 cf f9 66 a0 21 a0 20 f0 88 46 a0";
const BASELINE_NO_VUI = "67 42 c0 2a 8c 68 0b 40 cf f9 50";
const HIGH = "67 64 00 20 ac 16 dc 16 81 9f f2 cd c0 43 40 41 34 11 08 dc";
const HIGH_VUI_WITHOUT_ORDER = "67 64 00 20 ac 16 dc 16 81 9f f2 cd c0 43 40 40 80";

describe("promesa de no reordenar", () => {
  it("no toca un SPS que ya la trae", () => {
    expect(withoutReordering(bytes(BASELINE))).toBeNull();
    expect(withoutReordering(bytes(HIGH))).toBeNull();
  });

  it("la añade cuando falta, conservando lo demás", () => {
    expect(hex(withoutReordering(bytes(BASELINE_NO_VUI)))).toBe("67 42 c0 2a 8c 68 0b 40 cf f9 60 1b 41 10 8d 40");
    expect(hex(withoutReordering(bytes(HIGH_VUI_WITHOUT_ORDER)))).toBe(
      "67 64 00 20 ac 16 dc 16 81 9f f2 cd c0 43 40 41 b4 11 08 dc",
    );
  });

  // Como los de otros codificadores. Chrome los decodificó por hardware con y sin corregir:
  // corregidos, ningún cuadro espera; sin corregir, esperan 4, 2 y 4.
  it.each([
    ["con reloj, que obliga a usar bytes de escape",
      "67 64 00 20 ac 16 dc 16 81 9f f2 c2 00 00 03 00 02 00 00 03 00 f1 08",
      "67 64 00 20 ac 16 dc 16 81 9f f2 c2 00 00 03 00 02 00 00 03 00 f1 1b 41 10 8d c0"],
    ["que anuncia dos cuadros de reordenamiento",
      "67 64 00 20 ac 16 dc 16 81 9f f2 c0 36 82 21 16 58",
      "67 64 00 20 ac 16 dc 16 81 9f f2 c0 36 82 21 1b 80"],
    ["con parámetros de búfer",
      "67 64 00 20 ac 16 dc 16 81 9f f2 cd c0 40 40 50 00 00 03 00 10 00 00 03 03 c6 00 00 09 c4 00 01 38 87 ff ff da",
      "67 64 00 20 ac 16 dc 16 81 9f f2 cd c0 40 40 50 00 00 03 00 10 00 00 03 03 c6 00 00 09 c4 00 01 38 87 ff ff de d0 44 23 70"],
  ])("también en un SPS %s", (_, original, fixed) => {
    expect(hex(withoutReordering(bytes(original)))).toBe(fixed);
  });

  it("lo que produce ya no necesita corrección", () => {
    for (const sps of [BASELINE_NO_VUI, HIGH_VUI_WITHOUT_ORDER]) {
      expect(withoutReordering(withoutReordering(bytes(sps))!)).toBeNull();
    }
  });

  it("un SPS dañado se deja como está", () => {
    for (let length = 1; length < 11; length++) {
      expect(withoutReordering(bytes(BASELINE_NO_VUI).subarray(0, length))).toBeNull();
    }
    expect(withoutReordering(new Uint8Array(30))).toBeNull();
    expect(withoutReordering(new Uint8Array(30).fill(0xff))).toBeNull();
  });
});

describe("cuadro clave", () => {
  const PPS = "00 00 00 01 68 ce 3c 80";
  const IDR = "00 00 01 65 88 84 00 33 ff";
  const AUD = "00 00 00 01 09 10";

  it("da el códec y corrige el SPS sin mover el resto", () => {
    const frame = readKeyframe(bytes(`${AUD} 00 00 00 01 ${BASELINE_NO_VUI} ${PPS} ${IDR}`));
    expect(frame?.codec).toBe("avc1.42C02A");
    expect(hex(frame!.data)).toBe(`${AUD} 00 00 00 01 67 42 c0 2a 8c 68 0b 40 cf f9 60 1b 41 10 8d 40 ${PPS} ${IDR}`);
  });

  it("con códigos de inicio de tres bytes también", () => {
    const frame = readKeyframe(bytes(`00 00 01 ${HIGH} 00 00 01 68 ee 3c b0 ${IDR}`));
    expect(frame?.codec).toBe("avc1.640020");
    expect(frame!.data).toHaveLength(3 + 20 + 7 + 9);
  });

  it("sin SPS no sirve para empezar", () => {
    expect(readKeyframe(bytes(`${PPS} ${IDR}`))).toBeNull();
    expect(readKeyframe(bytes(IDR))).toBeNull();
    expect(readKeyframe(new Uint8Array(0))).toBeNull();
    expect(readKeyframe(bytes("00 00 01 67 42"))).toBeNull();
  });
});
