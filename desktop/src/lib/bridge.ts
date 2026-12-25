import { Channel, invoke } from "@tauri-apps/api/core";
import type { AppEvent, AppRequest } from "./contract";
import { socketPort, type ViewerPort } from "./port";

/** Lo que la ventana puede oír y pedir. En el navegador lo imita `demo/app.ts`. */
export interface Bridge {
  /** `handler` recibe primero todo lo que ya se sabe y luego cada cambio, en orden. */
  connect(handler: (event: AppEvent) => void): void;
  request(request: AppRequest): void;
  /** El canal del celular que se ve. `number`: el que vino con él. */
  viewer(number: number): ViewerPort;
}

export const tauriBridge: Bridge = {
  connect(handler) {
    void invoke("connect", { events: new Channel<AppEvent>(handler) });
  },
  request(request) {
    void invoke("request", { request });
  },
  viewer: (number) => socketPort(() => invoke<string>("viewer_channel", { number })),
};
