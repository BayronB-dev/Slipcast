/**
 * Identificador de dispositivo en texto, igual que `mirror_proto::ids`: los
 * primeros 16 bytes del SHA-256 de la clave pública, en base32 sin relleno.
 */

const ALPHABET = "abcdefghijklmnopqrstuvwxyz234567";
const ID_BYTES = 16;

// 26 símbolos de 5 bits son 130: los 2 que sobran van al final y deben ser cero,
// así que el último símbolo solo puede ser uno de los múltiplos de 4.
const ID_TEXT = /^[a-z2-7]{25}[aeimquy4]$/;

export function formatDeviceId(bytes: Uint8Array): string {
  let out = "";
  let pending = 0;
  let bits = 0;
  for (const byte of bytes) {
    pending = (pending << 8) | byte;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out += ALPHABET.charAt((pending >> bits) & 31);
    }
    pending &= (1 << bits) - 1;
  }
  if (bits > 0) out += ALPHABET.charAt((pending << (5 - bits)) & 31);
  return out;
}

export function isDeviceId(value: unknown): value is string {
  return typeof value === "string" && ID_TEXT.test(value);
}

export async function deviceIdFromPublicKey(publicKey: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", publicKey);
  return formatDeviceId(new Uint8Array(digest, 0, ID_BYTES));
}
