import type { FileProgress } from "./contract";
import { say } from "./language.svelte";
import { isOver } from "./model";
import { sizeText } from "./texts";

/** Cómo va un archivo, hacia el celular o desde él. */
export function fileTitle(file: FileProgress): string {
  const { name, failed, incoming } = file;
  if (failed) return incoming ? say(`No se pudo recibir ${name}`, `Couldn't receive ${name}`) : say(`No se pudo enviar ${name}`, `Couldn't send ${name}`);
  if (isOver(file)) return incoming ? say(`${name} ya está en Descargas`, `${name} is in Downloads`) : say(`${name} ya está en el celular`, `${name} is on the phone`);
  return incoming ? say(`Recibiendo ${name}`, `Receiving ${name}`) : say(`Enviando ${name}`, `Sending ${name}`);
}

/** Cuánto falta, dónde quedó o qué se puede hacer. */
export function fileHelp(file: FileProgress): string {
  const size = sizeText(file.size);
  if (file.failed) {
    return file.incoming
      ? say("Comprueba que el celular siga conectado y que quede espacio en este PC, y vuelve a enviarlo desde él.",
        "Make sure the phone is still connected and this PC has free space, then send it again from the phone.")
      : say("Comprueba que el celular siga conectado y vuelve a enviarlo.", "Make sure the phone is still connected, then send it again.");
  }
  if (isOver(file)) return file.incoming ? say(`En la carpeta Slipcast, ${size}`, `In the Slipcast folder, ${size}`) : size;
  return say(`${sizeText(file.sent)} de ${size}`, `${sizeText(file.sent)} of ${size}`);
}
