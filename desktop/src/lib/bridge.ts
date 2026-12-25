import { Channel, invoke } from "@tauri-apps/api/core";
import type { AppEvent, AppRequest } from "./contract";

/** Lo que la ventana principal puede oír y pedir. En el navegador lo imita `demo.ts`. */
export interface Bridge {
  /** `handler` recibe primero todo lo que ya se sabe y luego cada cambio, en orden. */
  connect(handler: (event: AppEvent) => void): void;
  request(request: AppRequest): void;
}

export const tauriBridge: Bridge = {
  connect(handler) {
    void invoke("connect", { events: new Channel<AppEvent>(handler) });
  },
  request(request) {
    void invoke("request", { request });
  },
};
