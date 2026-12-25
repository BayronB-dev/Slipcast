/**
 * Quién llama. Cada equipo firma para este servidor, y los que no son el PC traen además un pase suyo. Nada de esto
 * consulta ni guarda nada: a quien no lo pasa se le contesta sin despertar a ningún objeto.
 */

import { deviceIdFromPublicKey } from "./ids";
import { isBase64url, isKind, isTime, MAX_CLOCK_SKEW_MS, parseObject, type Why } from "./protocol";

/** Quien demostró ser `id`, y trae el permiso del PC de `group`. */
export interface Caller {
  group: string;
  id: string;
}

type Reason = Extract<Why, "auth" | "clock" | "pass">;
export type AuthResult = { ok: true; auth: Caller } | { ok: false; reason: Reason };

/** Con su pase, la cabecera ocupa unas 450 letras. */
const MAX_HEADER_LEN = 1024;

function decode(text: string): Uint8Array {
  const binary = atob(text.replaceAll("-", "+").replaceAll("_", "/"));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

function read(header: string | null): Record<string, unknown> | null {
  if (header === null || header.length > MAX_HEADER_LEN || !isBase64url(header)) return null;
  try {
    return parseObject(new TextDecoder().decode(decode(header)));
  } catch {
    return null;
  }
}

async function isSignedBy(publicKey: Uint8Array, text: string, signature: string): Promise<boolean> {
  try {
    const key = await crypto.subtle.importKey("raw", publicKey, "Ed25519", false, ["verify"]);
    return await crypto.subtle.verify("Ed25519", key, decode(signature), new TextEncoder().encode(text));
  } catch {
    // Una clave que no es un punto de la curva.
    return false;
  }
}

const no = (reason: Reason): AuthResult => ({ ok: false, reason });

/**
 * `server`: el nombre por el que llegó la petición, como lo da `URL.host`. Va dentro de la firma, así que
 * lo firmado para un servidor no sirve en otro.
 */
export async function verifyAuth(header: string | null, server: string, nowMs: number): Promise<AuthResult> {
  const a = read(header);
  if (!a || a.v !== 2 || !isKind(a.kind) || !isTime(a.ts_ms)) return no("auth");
  if (!isBase64url(a.pk, 32) || !isBase64url(a.sig, 64)) return no("auth");
  const isOwner = a.kind === "pc";
  if (!isOwner && !isBase64url(a.pc, 32)) return no("auth");

  // Lo que se puede calcular no se pregunta: así no hay dos versiones de lo mismo.
  const publicKey = decode(a.pk);
  const id = await deviceIdFromPublicKey(publicKey);
  const ownerKey = isOwner ? publicKey : decode(a.pc as string);
  const group = isOwner ? id : await deviceIdFromPublicKey(ownerKey);
  if (!isOwner && group === id) return no("auth");

  const text = `mirror-ws2|${server}|${group}|${id}|${a.kind}|${a.ts_ms}`;
  if (!(await isSignedBy(publicKey, text, a.sig))) return no("auth");
  // Después de la firma: "clock" solo se le dice a quien tiene la clave.
  if (Math.abs(nowMs - a.ts_ms) > MAX_CLOCK_SKEW_MS) return no("clock");
  if (!isOwner) {
    const admitted = isBase64url(a.pass, 64) && (await isSignedBy(ownerKey, `mirror-pase|${group}|${id}`, a.pass));
    if (!admitted) return no("pass");
  }
  return { ok: true, auth: { group, id } };
}
