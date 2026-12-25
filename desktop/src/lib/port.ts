import { invoke } from "@tauri-apps/api/core";
import type { FromViewer, ToViewer } from "./contract";

export interface PortHandlers {
  message(message: ToViewer): void;
  frame(message: ArrayBuffer): void;
}

/** Canal del visor con la app. En el navegador lo imita `demo/viewer.ts`. */
export interface ViewerPort {
  open(handlers: PortHandlers): void;
  /** `false` si ahora mismo no hay canal. */
  send(message: FromViewer): boolean;
}

const RETRY_MS = 500;

/** La dirección cambia en cada conexión: lleva una clave de un solo uso. */
export function socketPort(address: () => Promise<string>): ViewerPort {
  let socket: WebSocket | null = null;
  return {
    async open(handlers) {
      try {
        socket = new WebSocket(await address());
      } catch {
        setTimeout(() => this.open(handlers), RETRY_MS);
        return;
      }
      socket.binaryType = "arraybuffer";
      socket.onmessage = ({ data }) => {
        if (data instanceof ArrayBuffer) handlers.frame(data);
        else handlers.message(JSON.parse(data));
      };
      socket.onclose = () => setTimeout(() => this.open(handlers), RETRY_MS);
    },
    send(message) {
      if (socket?.readyState !== WebSocket.OPEN) return false;
      socket.send(JSON.stringify(message));
      return true;
    },
  };
}

export const tauriPort = socketPort(() => invoke<string>("viewer_channel"));
