/** Mensajes de `mirror_proto::cloud`. Cualquier cambio empieza en Rust. */

import { isDeviceId } from "./ids";

export const AUTH_HEADER = "x-mirror-auth";
/** Por qué no se le deja entrar. Va en una cabecera porque tungstenite no entrega el cuerpo de un saludo rechazado. */
export const WHY_HEADER = "x-mirror-why";
/** Hora del servidor. Solo viene en el 401 por mala hora, para que el equipo corrija la suya y reintente. */
export const TIME_HEADER = "x-mirror-time";
/** Cada cuántos segundos tiene que latir el equipo. Lo manda el servidor para poder cambiarlo sin publicar otra app. */
export const PING_HEADER = "x-mirror-ping";
export const PING = "ping";
export const PONG = "pong";
export const PING_SECS = 50;
export const MAX_CLOCK_SKEW_MS = 600_000;
/** Lo que puede callar un PC o un ayudante: se les perdona un latido. */
export const OFFLINE_AFTER_MS = (2 * PING_SECS + 30) * 1000;

/** El sobre más largo son 1.200 bytes, que en base64url ocupan 1.600. */
export const MAX_MESSAGE_BYTES = 2048;
/** El PC y otros quince. */
export const MAX_MEMBERS = 16;

/** Con qué código cierra el servidor. */
export const CLOSE = {
  STALE: 4000,
  REPLACED: 4001,
  REVOKED: 4003,
  /** Insistió pasado el límite. */
  FLOOD: 4008,
  /** El PC pidió borrar su grupo, o caducó. */
  ERASED: 4010,
} as const;

const KINDS = ["pc", "phone", "watcher"] as const;
const REASONS = ["shutdown", "restart", "suspend", "service_stop"] as const;

export type DeviceKind = (typeof KINDS)[number];
export type FarewellReason = (typeof REASONS)[number];
export type ErrorCode = "not_allowed" | "bad_message" | "too_large" | "rate_limited" | "full";
export type Why = "auth" | "clock" | "pass" | "member" | "revoked" | "group" | "blocked" | "limit" | "closed" | "busy";

export type CloudUp =
  | { t: "send"; to: string; d: string }
  | { t: "allow"; id: string; pk: string; kind: DeviceKind; pair: string }
  | { t: "revoke"; id: string; pair?: string; sig?: string }
  | { t: "farewell"; reason: FarewellReason }
  | { t: "who" }
  | { t: "erase" };

export interface MemberPresence {
  id: string;
  kind: DeviceKind;
  online: boolean;
  last_seen_ms: number;
  farewell: FarewellReason | null;
}

export type CloudDown =
  | { t: "msg"; from: string; d: string }
  | { t: "offline"; id: string }
  | { t: "presence"; members: MemberPresence[] }
  | { t: "gone"; id: string; pair: string; sig: string }
  | { t: "erased" }
  | { t: "error"; code: ErrorCode };

/**
 * Con qué estado se rechaza cada cosa y cuántos segundos hay que esperar. Sin segundos decide el equipo, que empieza
 * por medio y duplica hasta media hora: quien se acaba de unir puede llegar un instante antes que el aviso de su PC.
 */
const REFUSALS: Record<Why, readonly [status: number, retry: number | null]> = {
  auth: [401, 3600],
  clock: [401, null],
  pass: [401, 3600],
  member: [403, null],
  revoked: [403, 21_600],
  group: [403, null],
  blocked: [403, 86_400],
  limit: [429, 60],
  closed: [503, 3600],
  busy: [503, 600],
};

/** `retry`: segundos que hay que esperar, si no son los de siempre. */
export function refuse(why: Why, retry?: number): Response {
  const [status, usual] = REFUSALS[why];
  const wait = retry ?? usual;
  const headers = new Headers({ [WHY_HEADER]: why });
  if (wait !== null) headers.set("retry-after", String(wait));
  if (why === "clock") headers.set(TIME_HEADER, String(Date.now()));
  return new Response(why, { status, headers });
}

const BASE64URL = /^[A-Za-z0-9_-]+$/;

/** Texto en base64url sin relleno; con `bytes`, del tamaño exacto. */
export function isBase64url(value: unknown, bytes?: number): value is string {
  if (typeof value !== "string" || !BASE64URL.test(value)) return false;
  return bytes === undefined || value.length === Math.ceil((bytes * 4) / 3);
}

export function isKind(value: unknown): value is DeviceKind {
  return KINDS.includes(value as DeviceKind);
}

export function isTime(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0;
}

export function parseObject(text: string): Record<string, unknown> | null {
  try {
    const value: unknown = JSON.parse(text);
    return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

/** `null` si no cumple el contrato. Como en Rust, los campos de más se ignoran. */
export function parseUp(text: string): CloudUp | null {
  const m = parseObject(text);
  switch (m?.t) {
    case "send":
      return isDeviceId(m.to) && isBase64url(m.d) ? { t: "send", to: m.to, d: m.d } : null;
    case "allow":
      return isDeviceId(m.id) && isBase64url(m.pk, 32) && isKind(m.kind) && isBase64url(m.pair, 8)
        ? { t: "allow", id: m.id, pk: m.pk, kind: m.kind, pair: m.pair }
        : null;
    case "revoke":
      if (!isDeviceId(m.id)) return null;
      return isBase64url(m.pair, 8) && isBase64url(m.sig, 64)
        ? { t: "revoke", id: m.id, pair: m.pair, sig: m.sig }
        : { t: "revoke", id: m.id };
    case "farewell":
      return REASONS.includes(m.reason as FarewellReason)
        ? { t: "farewell", reason: m.reason as FarewellReason }
        : null;
    case "who":
      return { t: "who" };
    case "erase":
      return { t: "erase" };
    default:
      return null;
  }
}
