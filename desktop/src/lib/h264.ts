/**
 * Lo mínimo de H.264 para configurar el decodificador y que no espere de más.
 *
 * Si el SPS no promete que los cuadros vienen en orden, Chromium retiene varios antes de
 * entregar el primero, por si hubiera que reordenarlos. El codificador de Slipcast nunca
 * reordena, así que aquí se añade esa promesa cuando falta.
 */

const SPS = 7;
const HIGH_PROFILES = new Set([44, 83, 86, 100, 110, 118, 122, 128, 134, 135, 138, 139, 244]);

export interface KeyframeHeader {
  /** Para `VideoDecoderConfig.codec`, por ejemplo `avc1.42E033`. */
  codec: string;
  /** Cambia con el tamaño o el perfil: entonces hay que configurar de nuevo. */
  signature: string;
  /** El cuadro, con el SPS corregido si hizo falta. */
  data: Uint8Array;
}

/** `null` si el cuadro no trae SPS o está dañado: no sirve para empezar a decodificar. */
export function readKeyframe(data: Uint8Array): KeyframeHeader | null {
  const sps = findSps(data);
  if (!sps) return null;
  const original = data.subarray(sps.begin, sps.end);
  if (original.length < 4) return null;
  const signature = [...original].map((b) => b.toString(16).padStart(2, "0").toUpperCase()).join("");
  const codec = `avc1.${signature.slice(2, 8)}`;
  const fixed = withoutReordering(original);
  if (!fixed) return { codec, signature, data };
  const out = new Uint8Array(data.length - original.length + fixed.length);
  out.set(data.subarray(0, sps.begin));
  out.set(fixed, sps.begin);
  out.set(data.subarray(sps.end), sps.begin + fixed.length);
  return { codec, signature, data: out };
}

/** Busca el SPS en las unidades que preceden a la imagen. */
function findSps(data: Uint8Array): { begin: number; end: number } | null {
  let begin = -1;
  for (let i = 0; i + 3 < data.length; i++) {
    if (data[i] !== 0 || data[i + 1] !== 0 || data[i + 2] !== 1) continue;
    if (begin >= 0) return { begin, end: data[i - 1] === 0 ? i - 1 : i };
    const type = data[i + 3] & 0x1f;
    if (type === SPS) begin = i + 3;
    else if (type >= 1 && type <= 5) return null;
    i += 2;
  }
  return begin >= 0 ? { begin, end: data.length } : null;
}

/** El SPS con reordenamiento cero, o `null` si ya lo prometía o no se entiende. */
export function withoutReordering(nal: Uint8Array): Uint8Array | null {
  try {
    const bits = new BitReader(unescape(nal.subarray(1)));
    skipToVui(bits);
    const vuiAt = bits.position;
    const out: number[] = bits.copy(0, vuiAt);
    if (bits.flag()) {
      skipToRestriction(bits);
      const restrictionAt = bits.position;
      if (bits.flag()) {
        bits.skip(1);
        for (let i = 0; i < 4; i++) bits.ue();
        if (bits.ue() === 0) return null;
      }
      out.push(...bits.copy(vuiAt, restrictionAt));
    } else {
      // VUI nuevo: ocho indicadores en cero, sin más datos.
      out.push(1, 0, 0, 0, 0, 0, 0, 0, 0);
    }
    out.push(1, 1);
    // Bytes por imagen, bits por macrobloque y largo de los vectores: sin límites raros.
    for (const value of [2, 1, 16, 16, 0, Math.max(1, bits.maxRefFrames)]) writeUe(out, value);
    return Uint8Array.of(nal[0], ...escape(toBytes(out)));
  } catch {
    return null;
  }
}

function skipToVui(bits: BitReader) {
  const profile = bits.u(8);
  bits.skip(16);
  bits.ue();
  if (HIGH_PROFILES.has(profile)) {
    const chroma = bits.ue();
    if (chroma === 3) bits.skip(1);
    bits.ue();
    bits.ue();
    bits.skip(1);
    if (bits.flag()) for (let i = 0; i < (chroma === 3 ? 12 : 8); i++) if (bits.flag()) skipScalingList(bits, i < 6 ? 16 : 64);
  }
  bits.ue();
  const orderType = bits.ue();
  if (orderType === 0) bits.ue();
  else if (orderType === 1) {
    bits.skip(1);
    bits.se();
    bits.se();
    for (let left = bits.ue(); left > 0; left--) bits.se();
  }
  bits.maxRefFrames = bits.ue();
  bits.skip(1);
  bits.ue();
  bits.ue();
  if (!bits.flag()) bits.skip(1);
  bits.skip(1);
  if (bits.flag()) for (let i = 0; i < 4; i++) bits.ue();
}

function skipScalingList(bits: BitReader, size: number) {
  let last = 8;
  let next = 8;
  for (let i = 0; i < size; i++) {
    if (next !== 0) next = (last + bits.se() + 256) % 256;
    if (next !== 0) last = next;
  }
}

function skipToRestriction(bits: BitReader) {
  if (bits.flag() && bits.u(8) === 255) bits.skip(32);
  if (bits.flag()) bits.skip(1);
  if (bits.flag()) {
    bits.skip(4);
    if (bits.flag()) bits.skip(24);
  }
  if (bits.flag()) {
    bits.ue();
    bits.ue();
  }
  if (bits.flag()) bits.skip(65);
  const nal = bits.flag();
  if (nal) skipHrd(bits);
  const vcl = bits.flag();
  if (vcl) skipHrd(bits);
  if (nal || vcl) bits.skip(1);
  bits.skip(1);
}

function skipHrd(bits: BitReader) {
  const count = bits.ue() + 1;
  bits.skip(8);
  for (let i = 0; i < count; i++) {
    bits.ue();
    bits.ue();
    bits.skip(1);
  }
  bits.skip(20);
}

/** Leer más allá del final lanza un error: el SPS está dañado. */
class BitReader {
  position = 0;
  maxRefFrames = 0;
  private readonly bytes: Uint8Array;
  constructor(bytes: Uint8Array) {
    this.bytes = bytes;
  }

  private bit(at: number): number {
    if (at >= this.bytes.length * 8) throw new RangeError("SPS incompleto");
    return (this.bytes[at >> 3] >> (7 - (at & 7))) & 1;
  }
  copy(from: number, to: number): number[] {
    return Array.from({ length: to - from }, (_, i) => this.bit(from + i));
  }
  skip(count: number) {
    this.position += count;
  }
  u(count: number): number {
    let value = 0;
    for (let i = 0; i < count; i++) value = value * 2 + this.bit(this.position++);
    return value;
  }
  flag(): boolean {
    return this.u(1) === 1;
  }
  ue(): number {
    let zeros = 0;
    while (!this.flag()) if (++zeros > 31) throw new RangeError("SPS dañado");
    return 2 ** zeros - 1 + this.u(zeros);
  }
  se(): number {
    const value = this.ue();
    return value % 2 ? (value + 1) / 2 : -value / 2;
  }
}

function writeUe(out: number[], value: number) {
  const digits = (value + 1).toString(2);
  out.push(...Array(digits.length - 1).fill(0), ...[...digits].map(Number));
}

/** Añade el bit de cierre y rellena hasta completar el byte. */
function toBytes(bits: number[]): Uint8Array {
  const closed = [...bits, 1];
  while (closed.length % 8) closed.push(0);
  return Uint8Array.from({ length: closed.length / 8 }, (_, i) => parseInt(closed.slice(i * 8, i * 8 + 8).join(""), 2));
}

/** Quita los bytes 3 que evitan falsos códigos de inicio. */
function unescape(bytes: Uint8Array): Uint8Array {
  return bytes.filter((b, i) => !(b === 3 && i >= 2 && bytes[i - 1] === 0 && bytes[i - 2] === 0));
}

function escape(bytes: Uint8Array): number[] {
  const out: number[] = [];
  let zeros = 0;
  for (const b of bytes) {
    if (zeros >= 2 && b <= 3) {
      out.push(3);
      zeros = 0;
    }
    out.push(b);
    zeros = b === 0 ? zeros + 1 : 0;
  }
  return out;
}
