import { afterEach, expect, it } from "vitest";
import { fileHelp, fileTitle } from "./files";
import { speak } from "./language.svelte";

afterEach(() => speak("es"));

const file = { transfer: 1, id: "b", name: "foto.jpg", sent: 1_200_000, size: 3_400_000, failed: false, incoming: false };
const said = (part: Partial<typeof file>) => [fileTitle({ ...file, ...part }), fileHelp({ ...file, ...part })];

it("de lo que llega no se dice que se envía, ni al revés", () => {
  expect(said({})).toEqual(["Enviando foto.jpg", "1,2 MB de 3,4 MB"]);
  expect(said({ incoming: true })).toEqual(["Recibiendo foto.jpg", "1,2 MB de 3,4 MB"]);
  expect(said({ sent: file.size })).toEqual(["foto.jpg ya está en el celular", "3,4 MB"]);
  expect(said({ sent: file.size, incoming: true })).toEqual(["foto.jpg ya está en Descargas", "En la carpeta Slipcast, 3,4 MB"]);
  expect(said({ failed: true })[0]).toBe("No se pudo enviar foto.jpg");
  const [title, help] = said({ failed: true, incoming: true });
  expect(title).toBe("No se pudo recibir foto.jpg");
  expect(help).toContain("desde él");
});

it("y en inglés igual", () => {
  speak("en");
  expect([said({})[0], said({ incoming: true })[0]]).toEqual(["Sending foto.jpg", "Receiving foto.jpg"]);
  expect(said({ sent: file.size, incoming: true })[0]).toBe("foto.jpg is in Downloads");
  expect(said({ incoming: true })[1]).toContain(" of ");
});
