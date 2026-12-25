// Genera los valores visuales para la web (CSS) y para Android (Kotlin).
// Uso: node design/generar-tokens.mjs [--comprobar]
import { mkdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const raiz = join(dirname(fileURLToPath(import.meta.url)), "..");
const t = JSON.parse(readFileSync(join(raiz, "design/tokens.json"), "utf8"));
const guiones = (s) => s.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
const mayuscula = (s) => s[0].toUpperCase() + s.slice(1);
const aviso = "Generado desde design/tokens.json. No editar a mano.";

const colores = (tema) => Object.entries(tema).map(([k, v]) => `  --${guiones(k)}: ${v};`).join("\n");
const a = t.arcilla;
const veces = (n) => n ? `calc(var(--d) * ${n})` : "0";
const capa = (p) => `${veces(p.x)} ${veces(p.y)} ${veces(p.desenfoque)}`;
const css = `/* ${aviso} */
:root {
  color-scheme: light dark;
${colores(t.color.claro)}
  --sobre-color: ${t.color.sobreColor};
  --fuerza-sombra: ${t.fuerzaSombra.claro};
  --pared: linear-gradient(150deg, var(--mesa1) 0%, var(--mesa2) 34%, var(--mesa3) 68%, var(--mesa4) 100%);
${Object.entries(t.volumen).map(([k, v]) => `  --d-${k}: ${v}px;`).join("\n")}
${Object.entries(t.radio).map(([k, v]) => `  --r-${k}: ${v}px;`).join("\n")}
${Object.entries(t.espacio).map(([k, v]) => `  --e${k}: ${v}px;`).join("\n")}
  --fuente: "${t.texto.familia}", system-ui, sans-serif;
${Object.entries(t.texto.escala).map(([k, v]) => `  --t-${k}: ${v.peso} ${v.tamano}px/${v.alto}px var(--fuente);`).join("\n")}
  --pulsar: ${t.movimiento.pulsar.ms}ms ease-out;
  --soltar: ${t.movimiento.soltar.ms}ms cubic-bezier(${t.movimiento.soltar.rebote.join(", ")});
  --aparecer: ${t.movimiento.aparecer.ms}ms cubic-bezier(${t.movimiento.aparecer.curva.join(", ")});
}
@media (prefers-color-scheme: dark) {
  :root {
${colores(t.color.oscuro).replace(/^/gm, "  ")}
    --fuerza-sombra: ${t.fuerzaSombra.oscuro};
  }
}
/* Arcilla pulida, como la de las figuras: --c es el color y --d el grosor. */
.arcilla {
  --c: var(--pc);
  --d: var(--d-boton);
  --s: color-mix(in srgb, var(--sombra) calc(var(--fuerza-sombra) * 100%), transparent);
  color: var(--sobre-color);
  background: radial-gradient(130% 170% at 22% -10%, oklch(from var(--c) calc(l + ${a.degradado.aclarar}) c h) 0%, var(--c) 46%, oklch(from var(--c) calc(l - ${a.degradado.oscurecer}) c h) 100%);
  border: 0;
  border-radius: ${veces(a.radio)};
  box-shadow:
    inset ${capa(a.filo)} rgb(255 255 255 / ${a.filo.opacidad}),
    inset ${capa(a.brillo)} oklch(from var(--c) calc(l + ${a.brillo.aclarar}) calc(c * 0.6) h / ${a.brillo.opacidad}),
    inset ${capa(a.hueco)} oklch(from var(--c) calc(l - ${a.hueco.oscurecer}) c h / ${a.hueco.opacidad}),
    ${capa(a.sombra)} var(--s),
    ${capa(a.contacto)} var(--s);
}
/* En alto contraste Windows quita las sombras: el borde marca lo que se pulsa. */
@media (forced-colors: active) {
  .arcilla { border: 2px solid; }
}
`;

// En CSS la transparencia va al final; en Kotlin, delante.
const hex = (v) => `Color(0x${(v.slice(7) || "FF").toUpperCase()}${v.slice(1, 7).toUpperCase()})`;
const f = (n) => `${Number(n)}f`;
const tema = (nombre, c) =>
  `    val ${nombre} = Paleta(\n${Object.entries(c).map(([k, v]) => `        ${k} = ${hex(v)},`).join("\n")}\n        fuerzaSombra = ${f(t.fuerzaSombra[nombre])},\n    )`;
const kotlin = `// ${aviso}
package dev.mirror.app.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
data class Paleta(
${Object.keys(t.color.claro).map((k) => `    val ${k}: Color,`).join("\n")}
    val fuerzaSombra: Float,
)

object Tokens {
${tema("claro", t.color.claro)}
${tema("oscuro", t.color.oscuro)}
    val sobreColor = ${hex(t.color.sobreColor)}

    object Volumen {
${Object.entries(t.volumen).map(([k, v]) => `        val ${k} = ${v}.dp`).join("\n")}
    }

    /** Proporciones respecto al volumen; ver \`Modifier.arcilla\`. */
    object Arcilla {
        const val RADIO = ${f(a.radio)}
${["degradado", "filo", "brillo", "hueco", "sombra", "contacto"].map((p) => Object.entries(a[p]).map(([k, v]) => `        const val ${p.toUpperCase()}_${k.toUpperCase()} = ${f(v)}`).join("\n")).join("\n")}
    }

    object Radio {
${Object.entries(t.radio).map(([k, v]) => `        val ${k} = ${v}.dp`).join("\n")}
    }

    object Espacio {
${Object.entries(t.espacio).map(([k, v]) => `        val e${k} = ${v}.dp`).join("\n")}
    }

    object Texto {
${Object.entries(t.texto.escala).map(([k, v]) => `        val ${k}Tamano = ${v.tamano}.sp\n        val ${k}Alto = ${v.alto}.sp\n        const val ${k.toUpperCase()}_PESO = ${v.peso}`).join("\n")}
    }

    object Movimiento {
${Object.entries(t.movimiento).map(([k, v]) => `        const val ${k.toUpperCase()}_MS = ${v.ms}`).join("\n")}
    }
}
`;

let distintos = 0;
for (const [ruta, texto] of [
  ["desktop/src/estilo/tokens.css", css],
  ["android/app/src/main/java/dev/mirror/app/ui/theme/Tokens.kt", kotlin],
]) {
  const destino = join(raiz, ruta);
  if (process.argv.includes("--comprobar")) {
    if (!existsSync(destino) || readFileSync(destino, "utf8") !== texto) {
      console.error("Desactualizado:", ruta);
      distintos++;
    }
    continue;
  }
  mkdirSync(dirname(destino), { recursive: true });
  writeFileSync(destino, texto);
  console.log("Generado", ruta);
}
process.exit(distintos ? 1 : 0);
