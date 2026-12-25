import { describe, expect, it } from "vitest";
import { chosen, digitsOf, EMPTY, erase, go, selection, spaced, write, type Writing } from "./digits";

const typed = (digits: string): Writing => write(EMPTY, digits);

describe("el número que se copia del celular", () => {
  it("se escribe cifra a cifra, y lo que no lo es no cuenta", () => {
    const all = [..."0a4 8-2ñ91"].reduce(write, EMPTY);
    expect(all).toEqual({ digits: "048291", from: 6, to: 6 });
    expect(write(typed("048"), "hola"), "nada cambia").toEqual(typed("048"));
    expect(digitsOf("４８")).toBe("");
  });

  it("se pega como venga", () => {
    for (const text of ["048291", "048 291", " 048-291\r\n", "El número es 048 291."]) expect(write(EMPTY, text).digits, text).toBe("048291");
    expect(write(typed("99"), "048 291").digits, "entero, sustituye a lo que hubiera").toBe("048291");
    expect(write(typed("048"), "291").digits, "a medias, sigue").toBe("048291");
    expect(write(typed("0482"), "9137").digits, "lo que sobra no cabe").toBe("048291");
  });

  it("se borra por el final, y con todo borrado no pasa nada", () => {
    expect(erase(typed("048"))).toEqual({ digits: "04", from: 2, to: 2 });
    expect(erase(erase(typed("0")))).toEqual(EMPTY);
    expect(erase(typed("048"), true)).toEqual(typed("048"));
  });

  it("una cifra de en medio se cambia escribiendo encima, y se sigue por el final", () => {
    const here = go(typed("07829"), 1);
    expect(here).toEqual({ digits: "07829", from: 1, to: 2 });
    expect(write(here, "4")).toEqual(typed("04829"));
    // Quien la borra antes, la escribe en su sitio.
    const gap = erase(here);
    expect(gap).toEqual({ digits: "0829", from: 1, to: 1 });
    expect(write(gap, "4")).toEqual(typed("04829"));
    expect(erase(gap).digits, "borrar otra vez sigue hacia atrás").toBe("829");
    expect(erase(gap, true).digits).toBe("029");
  });

  it("no se sale de las casillas", () => {
    expect(go(typed("048"), 9)).toEqual(typed("048"));
    expect(go(typed("048"), -1)).toMatchObject({ from: 0, to: 1 });
    expect(go(EMPTY, 3)).toEqual(EMPTY);
  });

  it("en el campo van separadas, y lo elegido coincide en los dos sentidos", () => {
    expect([spaced("048"), spaced("")]).toEqual(["0 4 8", ""]);
    for (const digits of ["", "0", "048", "048291"]) {
      for (let slot = 0; slot <= digits.length; slot++) {
        for (const now of [go({ ...EMPTY, digits }, slot), { digits, from: slot, to: slot }]) {
          const [start, end] = selection(now), text = spaced(digits);
          expect(chosen(text, start, end), JSON.stringify(now)).toEqual(now);
          expect(text.slice(start, end)).toBe(digits.slice(now.from, now.to));
        }
      }
    }
    expect(chosen("0 4 8", 0, 5), "con todo elegido").toEqual({ digits: "048", from: 0, to: 3 });
  });
});
