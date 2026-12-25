import type { DeviceView, PathKind, PhoneState, ServiceStatus } from "./contract";
import type { LinkKind } from "./stage/engine";

export type Face = "despierto" | "feliz" | "dormido" | "despertando" | "ausente" | "preocupado";

/** Cómo está la relación entre el celular y este PC. */
export type Situation =
  | "connecting" | "no_service" | "no_devices" | "outdated"
  | "in_use" | "viewing" | "interrupted" | "connected" | "available" | "offline"
  /** Se acaban de unir: todavía no hay sesión, y decir que no está sería falso. */
  | "joined";

export function situation(service: ServiceStatus, device: DeviceView | null): Situation {
  if (service === "missing") return "no_service";
  if (service === "connecting") return "connecting";
  if (!device) return "no_devices";
  if (device.outdated) return "outdated";
  if ((device.viewing_pc || device.viewed_from_pc) && (!device.path || !device.online)) return "interrupted";
  if (device.viewing_pc) return "in_use";
  if (device.viewed_from_pc) return "viewing";
  if (!device.online) return "offline";
  return device.path ? "connected" : "available";
}

/** Cómo está el cable que los une. */
export function linkFor(now: Situation, path: PathKind | null): LinkKind {
  switch (now) {
    case "in_use":
    case "viewing":
    case "connected":
      return path ?? "none";
    // Para unirse tuvieron que estar en la misma red, o con el cable puesto.
    case "joined":
      return "local";
    case "interrupted":
      return "broken";
    case "no_devices":
      return "searching";
    default:
      return "none";
  }
}

/** `delivered`: acaba de llegarle un archivo. */
export function facesFor(now: Situation, device: DeviceView | null, delivered = false): { phone: Face; pc: Face } {
  switch (now) {
    case "no_service":
      return { phone: "ausente", pc: "preocupado" };
    case "joined":
      return { phone: "feliz", pc: "feliz" };
    case "in_use":
    case "viewing":
      return { phone: needsAttention(device) ? "preocupado" : "feliz", pc: "feliz" };
    case "connected":
    case "available": {
      const pc = delivered ? "feliz" : "despierto";
      return { phone: needsAttention(device) ? "preocupado" : pc, pc };
    }
    case "outdated":
      return device?.outdated === "this" ? { phone: "despierto", pc: "preocupado" } : { phone: "preocupado", pc: "despierto" };
    case "connecting":
    case "no_devices":
    case "interrupted":
    case "offline":
      return { phone: "ausente", pc: "despierto" };
  }
}

/**
 * No se deja ver ni manejar desde aquí, y no le pasa nada: unirse solo da permiso sobre este PC. Al revés hay
 * que darlo en el celular, o prepararlo por cable.
 */
export function neverPrepared({ can_capture, can_control, can_type }: PhoneState): boolean {
  return !can_capture && !can_control && !can_type;
}

/** Está a medio preparar: le falta un permiso para poder verlo o manejarlo. */
export function needsAttention(device: DeviceView | null): boolean {
  const phone = device?.phone;
  return !!phone && !neverPrepared(phone) && !(phone.can_capture && phone.can_control);
}
