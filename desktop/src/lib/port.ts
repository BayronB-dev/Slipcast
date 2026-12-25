import type { FromViewer, ToViewer } from "./contract";

export interface PortHandlers {
  /** Hay canal, también cada vez que vuelve: la app empieza sin saber nada de esta página. */
  opened(): void;
  message(message: ToViewer): void;
  frame(message: ArrayBuffer): void;
}

/** Por donde van la imagen y las manos del celular que se ve. En el navegador lo imita `demo/viewer.ts`. */
export interface ViewerPort {
  open(handlers: PortHandlers): void;
  /** Ya no se ve ese celular. */
  close(): void;
  /** `false` si ahora mismo no hay canal. */
  send(message: FromViewer): boolean;
  /** Una captura, en PNG. */
  picture(png: Blob): boolean;
}

const RETRY_MS = 500;

/** La dirección cambia en cada conexión: lleva una clave de un solo uso. */
export function socketPort(address: () => Promise<string>): ViewerPort {
  let socket: WebSocket | null = null;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let closed = false;
  function send(data: string | Blob) {
    if (socket?.readyState !== WebSocket.OPEN) return false;
    socket.send(data);
    return true;
  }
  return {
    async open(handlers) {
      const again = () => { if (!closed) retry = setTimeout(() => this.open(handlers), RETRY_MS); };
      let url: string;
      try {
        url = await address();
      } catch {
        return again();
      }
      if (closed) return;
      socket = new WebSocket(url);
      socket.binaryType = "arraybuffer";
      socket.onopen = () => handlers.opened();
      socket.onmessage = ({ data }) => {
        if (closed) return;
        if (data instanceof ArrayBuffer) handlers.frame(data);
        else handlers.message(JSON.parse(data));
      };
      socket.onclose = again;
    },
    close() {
      closed = true;
      clearTimeout(retry);
      socket?.close();
    },
    send: (message) => send(JSON.stringify(message)),
    picture: send,
  };
}
