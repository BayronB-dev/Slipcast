import { STAGE } from "./data";
import type { Point, Stage } from "./engine";

type Color = readonly [red: number, green: number, blue: number];

const channels = (hex: string): Color => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as unknown as Color;
const LIVE = STAGE.color.cable.vivo.map(channels), IDLE = STAGE.color.cable.quieto.map(channels);
const blend = (a: Color, b: Color, t: number) => a.map((v, i) => Math.round(v + (b[i]! - v) * t)) as unknown as Color;

/**
 * El tubo, de fuera adentro: qué parte del grosor ocupa cada capa, cuánto se corre hacia la luz y su
 * tono, de 0 (hondo) a 1 (base) y 2 (claro). Muchas y finas parecen un solo barro pulido, y cuestan
 * menos que un desenfoque.
 */
const LAYERS = [
  [1, 0, 0], [0.95, 0.06, 0.3], [0.88, 0.12, 0.6], [0.8, 0.17, 0.85], [0.7, 0.22, 1], [0.52, 0.3, 1.18], [0.4, 0.36, 1.42], [0.28, 0.41, 1.7], [0.16, 0.45, 1.95],
] as const;
/** La luz viene de arriba a la izquierda. */
const LIGHT: Point = { x: -0.6, y: -0.8 };
/** Cae como la de las figuras. */
const SHADOW = { x: 0.1, y: 0.17, blur: 0.1 };
/** Puntos por tramo de cuerda. */
const DETAIL = 6;

/** La cuerda, alisada: pasa por todos los nudos. */
function curve(knots: readonly Point[]): Point[] {
  const points: Point[] = [], last = knots.length - 1;
  for (let i = 0; i < last; i++) {
    const p = knots[Math.max(0, i - 1)]!, q = knots[i]!, r = knots[i + 1]!, s = knots[Math.min(last, i + 2)]!;
    for (let j = 0; j < DETAIL; j++) {
      const t = j / DETAIL, t2 = t * t, t3 = t2 * t;
      const at = (a: number, b: number, c: number, d: number) => 0.5 * (2 * b + (c - a) * t + (2 * a - 5 * b + 4 * c - d) * t2 + (3 * b - a - 3 * c + d) * t3);
      points.push({ x: at(p.x, q.x, r.x, s.x), y: at(p.y, q.y, r.y, s.y) });
    }
  }
  points.push(knots[last]!);
  return points;
}

/** Pinta el cable, con sus bultos y su sombra. `u`: píxeles por unidad de la escena. */
export function drawCable(g: CanvasRenderingContext2D, stage: Stage, u: number, shadow: { color: string; strength: number }): void {
  const points = curve(stage.knots), radius = stage.thick.at, swollen = stage.bulges.length > 0;
  const { alto, ancho } = STAGE.cable.bulto;
  const girth = points.map((_, i) => radius * (1 + stage.bulges.reduce((sum, { at }) => sum + alto * Math.exp(-(((i / (points.length - 1) - at) / ancho) ** 2)), 0)));
  const line = new Path2D();
  points.forEach(({ x, y }, i) => (i ? line.lineTo(x, y) : line.moveTo(x, y)));

  /** Un trazo de ese grosor. Donde el cable engorda, un trazo no basta: se añaden círculos. */
  const tube = (color: string, width: number, shift: number) => {
    g.strokeStyle = g.fillStyle = color;
    g.save();
    g.translate(LIGHT.x * shift * radius, LIGHT.y * shift * radius);
    g.lineWidth = 2 * radius * width;
    g.stroke(line);
    g.restore();
    if (swollen) circles(width, shift, 1.01 * radius);
  };
  const circles = (width: number, shift: number, from: number) => {
    g.beginPath();
    points.forEach((p, i) => {
      const full = girth[i]!, r = full * width, x = p.x + LIGHT.x * shift * full, y = p.y + LIGHT.y * shift * full;
      if (full < from) return;
      g.moveTo(x + r, y);
      g.arc(x, y, r, 0, 7);
    });
    g.fill();
  };

  g.save();
  g.scale(u, u);
  g.lineCap = g.lineJoin = "round";

  g.save();
  g.translate(SHADOW.x, SHADOW.y);
  g.filter = `blur(${SHADOW.blur * u}px)`;
  g.globalAlpha = shadow.strength;
  // De una sola vez: es translúcida, y donde se pisara se vería más oscura.
  if (swollen) {
    g.fillStyle = shadow.color;
    circles(1, 0, 0);
  } else tube(shadow.color, 1, 0);
  g.restore();

  const life = Math.min(1, Math.max(0, stage.life.at));
  const [light, base, deep] = LIVE.map((color, i) => blend(IDLE[i]!, color, life)) as [Color, Color, Color];
  for (const [width, shift, tone] of LAYERS) tube(`rgb(${tone <= 1 ? blend(deep, base, tone) : blend(base, light, tone - 1)})`, width, shift);
  g.restore();
}
