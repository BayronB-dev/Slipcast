// Lleva design/escena.json a las dos apps: TypeScript para la ventana del PC y Kotlin para el celular.
// Uso: node design/generar-escena.mjs [--comprobar]
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const raiz = join(dirname(fileURLToPath(import.meta.url)), "..");
const e = JSON.parse(readFileSync(join(raiz, "design/escena.json"), "utf8"));
const aviso = "Generado desde design/escena.json. No editar a mano.";
const caras = Object.keys(e.caras);
const mayus = (s) => s.toUpperCase().replaceAll("-", "_");
const f = (n) => `${Number(n)}f`;
const fs = (l) => l.map(f).join(", ");
const color = (h) => `Color(0xFF${h.slice(1).toUpperCase()})`;

const datos = Object.fromEntries(Object.entries(e).filter(([k]) => !k.startsWith("_")));
const ts = `// ${aviso}
export const STAGE = ${JSON.stringify(datos, null, 2)} as const;

export type Piece = keyof typeof STAGE.piezas;
export type StageFace = keyof typeof STAGE.caras;
`;

const kt = `// ${aviso}
package dev.mirror.app.ui.escena

import androidx.annotation.DrawableRes
import androidx.compose.ui.graphics.Color
import dev.mirror.app.R

/** Una imagen suelta de arcilla: cuánto mide su lienzo y dónde queda respecto al centro de la pieza. */
internal enum class Pieza(@param:DrawableRes val imagen: Int, val ancho: Float, val alto: Float, val dx: Float, val dy: Float) {
${Object.entries(e.piezas).map(([n, m]) => `    ${mayus(n)}(R.drawable.pieza_${n.replaceAll("-", "_")}, ${fs(m)}),`).join("\n")}
}

/** Cómo está cada figura. Lo que se ve en cada caso: ver [Rasgos]. */
enum class Cara { ${caras.map(mayus).join(", ")} }

internal class Rasgos(val cuerpoPc: Pieza, val cuerpoCelular: Pieza, val izquierdo: Pieza, val derecho: Pieza, val boca: Pieza, val luz: Pieza, val cejas: Boolean, val mira: Float)

internal val RASGOS = mapOf(
${Object.entries(e.caras).map(([n, c]) => `    Cara.${mayus(n)} to Rasgos(Pieza.PC${mayus(c.cuerpo)}, Pieza.CELULAR${mayus(c.cuerpo)}, Pieza.${mayus(c.izq)}, Pieza.${mayus(c.der)}, Pieza.BOCA_${mayus(c.boca)}, Pieza.${mayus(c.luz)}, ${!!c.cejas}, ${f(c.mira ?? 0)}),`).join("\n")}
)

/** Dónde va cada cosa sobre una figura, desde su centro. [pantalla]: ancho, alto, centro y radio de sus esquinas. */
internal class Molde(val rasgos: Float, val ojoX: Float, val ojoY: Float, val ceja: Float, val boca: Float, val mejilla: Float, val luz: FloatArray?, val pantalla: FloatArray, val cable: Float)

internal val MOLDE_PC = ${molde(e.figuras.pc)}
internal val MOLDE_CELULAR = ${molde(e.figuras.celular)}

internal class Holgura(val local: Float, val directo: Float, val rele: Float, val flojo: Float)

/** Cómo se colocan las dos figuras. [lado]: por qué lado del PC entra el cable, 1 a la derecha y -1 a la izquierda. */
internal class Sitio(val ancho: Float, val alto: Float, val pcX: Float, val pcY: Float, val celularX: Float, val celularY: Float, val lado: Int, val holgura: Holgura)

internal val VERTICAL = ${sitio(e.sitios.vertical)}
internal val HORIZONTAL = ${sitio(e.sitios.horizontal)}

internal object Cable {
    const val NUDOS = ${e.cable.nudos}
    const val MINIMO = ${f(e.cable.minimo)}
    const val GRAVEDAD = ${f(e.cable.gravedad)}
    const val FRENO = ${f(e.cable.freno)}
    const val VUELTAS = ${e.cable.vueltas}
    const val BULTO_ALTO = ${f(e.cable.bulto.alto)}
    const val BULTO_ANCHO = ${f(e.cable.bulto.ancho)}
    const val PUERTO_X = ${f(e.figuras.pc.puerto[0])}
    const val PUERTO_Y = ${f(e.figuras.pc.puerto[1])}
    val radio = Holgura(${fs([e.cable.radio.local, e.cable.radio.directo, e.cable.radio.rele, e.cable.radio.flojo])})
    /** Claro, base y hondo. */
    val vivo = listOf(${e.color.cable.vivo.map(color).join(", ")})
    val quieto = listOf(${e.color.cable.quieto.map(color).join(", ")})
}

internal val CUENTAS = listOf(${e.color.cuentas.map(color).join(", ")})

/** Dureza y freno de cada muelle. */
internal object Tension {
${Object.entries(e.muelles).map(([n, [d, r]]) => `    val ${mayus(n)} = ${f(d)} to ${f(r)}`).join("\n")}
}
`;
function molde(m) {
  const luz = m.luz ? `floatArrayOf(${fs(m.luz)})` : "null";
  return `Molde(${fs([m.rasgos, ...m.ojo, m.ceja, m.boca, m.mejilla])}, ${luz}, floatArrayOf(${fs(m.pantalla)}), ${f(m.cable)})`;
}
function sitio(s) {
  return `Sitio(${fs([s.ancho, s.alto, ...s.pc, ...s.celular])}, ${s.puerto === "der" ? 1 : -1}, Holgura(${fs([s.holgura.local, s.holgura.directo, s.holgura.rele, s.holgura.flojo])}))`;
}

const destinos = {
  "desktop/src/lib/stage/data.ts": ts,
  "android/app/src/main/java/dev/mirror/app/ui/escena/Datos.kt": kt,
};
const lee = (ruta) => existsSync(ruta) ? readFileSync(ruta, "utf8").replaceAll("\r\n", "\n") : "";
let distintos = 0;
for (const [ruta, texto] of Object.entries(destinos)) {
  const destino = join(raiz, ruta);
  if (process.argv.includes("--comprobar")) {
    if (lee(destino) !== texto) { console.error(`${ruta} no coincide con design/escena.json`); distintos++; }
    continue;
  }
  mkdirSync(dirname(destino), { recursive: true });
  writeFileSync(destino, texto);
  console.log(ruta);
}
process.exit(distintos ? 1 : 0);
