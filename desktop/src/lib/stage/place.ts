import { STAGE, type Piece } from "./data";

/** Lo que la imagen de una sombra sobresale de su pieza por cada lado. */
export const SHADOW_MARGIN = 0.6;

/** Estilo de la imagen de una pieza para que quede en (x, y) desde el centro de su figura. `u`: píxeles por unidad. */
export function place(piece: Piece, u: number, x = 0, y = 0, scale = 1, margin = 0): string {
  const [width, height, dx, dy] = STAGE.piezas[piece], k = u * scale, w = (width + 2 * margin) * k, h = (height + 2 * margin) * k;
  return `left:${x * u + dx * k - w / 2}px;top:${y * u + dy * k - h / 2}px;width:${w}px;height:${h}px`;
}
