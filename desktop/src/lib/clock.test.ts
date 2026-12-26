import { expect, it } from "vitest";
import { clockText } from "./clock";

it("cuenta como un reloj, y con horas solo si hacen falta", () => {
  expect([0, 9, 65, 599, 3599, 3600, 3753, 36_000].map(clockText)).toEqual(["0:00", "0:09", "1:05", "9:59", "59:59", "1:00:00", "1:02:33", "10:00:00"]);
});
