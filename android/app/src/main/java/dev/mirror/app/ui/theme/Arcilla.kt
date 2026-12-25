package dev.mirror.app.ui.theme

import android.graphics.Matrix
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.draw.innerShadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.center
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.LinearGradientShader
import androidx.compose.ui.graphics.RadialGradientShader
import androidx.compose.ui.graphics.Shader
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.shadow.Shadow
import androidx.compose.ui.graphics.shadow.ShadowContext
import androidx.compose.ui.platform.LocalGraphicsContext
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpOffset
import dev.mirror.app.ui.theme.Tokens.Arcilla as A

/** El desenfoque de CSS equivale a dos sigmas; el radio de Compose, a unos 1,73. */
private const val DE_CSS = 0.87f

/** Cambia la luminosidad percibida sin alterar el tono. [croma]: menor que 1 lo apaga y mayor lo aviva. */
fun Color.aclarar(cantidad: Float, croma: Float = 1f): Color {
    val lab = convert(ColorSpaces.Oklab)
    return Color((lab.red + cantidad).coerceIn(0f, 1f), lab.green * croma, lab.blue * croma, alpha, ColorSpaces.Oklab)
        .convert(ColorSpaces.Srgb)
}

private fun sombra(volumen: Dp, x: Float, y: Float, desenfoque: Float, color: Color, opacidad: Float) = Shadow(
    radius = volumen * desenfoque * DE_CSS,
    color = color,
    offset = DpOffset(volumen * x, volumen * y),
    alpha = opacidad,
)

/** Lo hondo de la arcilla es más vivo que su cara; lo que toca la luz, más apagado. */
private fun Color.hondo(cantidad: Float) = aclarar(-cantidad, croma = 1.25f)

/** Una cara pulida: recibe la luz arriba a la izquierda y la pierde hacia abajo a la derecha. */
private class CaraPulida(color: Color) : ShaderBrush() {
    private val tonos = listOf(color.aclarar(A.DEGRADADO_ACLARAR, croma = 0.75f), color, color.hondo(A.DEGRADADO_OSCURECER))

    override fun createShader(size: Size): Shader =
        RadialGradientShader(Offset.Zero, 1f, tonos, listOf(0f, 0.46f, 1f)).apply {
            setLocalMatrix(Matrix().apply {
                setScale(size.width * 1.3f, size.height * 1.7f)
                postTranslate(size.width * 0.22f, size.height * -0.1f)
            })
        }
}

/** Lo que se dibuja de una pieza. Las sombras las guarda [contexto]: una por forma, tamaño y color. */
private class Pieza(contexto: ShadowContext, colores: Paleta, color: Color, volumen: Dp, forma: Shape) {
    val larga = contexto.createDropShadowPainter(
        forma, sombra(volumen, A.SOMBRA_X, A.SOMBRA_Y, A.SOMBRA_DESENFOQUE, colores.sombra, colores.fuerzaSombra),
    )
    val contacto = contexto.createDropShadowPainter(
        forma, sombra(volumen, A.CONTACTO_X, A.CONTACTO_Y, A.CONTACTO_DESENFOQUE, colores.sombra, colores.fuerzaSombra),
    )
    val cara = CaraPulida(color)
    val hondo = color.hondo(A.HUECO_OSCURECER)
    val relieve = listOf(
        sombra(volumen, A.HUECO_X, A.HUECO_Y, A.HUECO_DESENFOQUE, hondo, A.HUECO_OPACIDAD),
        sombra(volumen, A.BRILLO_X, A.BRILLO_Y, A.BRILLO_DESENFOQUE, color.aclarar(A.BRILLO_ACLARAR, croma = 0.4f), A.BRILLO_OPACIDAD),
        sombra(volumen, A.FILO_X, A.FILO_Y, A.FILO_DESENFOQUE, Color.White, A.FILO_OPACIDAD),
    ).map { contexto.createInnerShadowPainter(forma, it) }
}

/**
 * Volumen de arcilla pulida, el mismo de las figuras. [hundido], de 0 a 1, acerca la pieza a la pared:
 * se lee al dibujar, así que animarlo no recompone nada ni crea sombras. Animar [color], [volumen] o el
 * tamaño sí las crearía, en cada cuadro, y se quedan en memoria.
 */
@Composable
fun Modifier.arcilla(
    color: Color,
    volumen: Dp = Tokens.Volumen.boton,
    forma: Shape = RoundedCornerShape(volumen * A.RADIO),
    hundido: () -> Float = { 0f },
): Modifier {
    val colores = Mirror.colores
    val contexto = LocalGraphicsContext.current.shadowContext
    val pieza = remember(contexto, colores, color, volumen, forma) { Pieza(contexto, colores, color, volumen, forma) }
    return drawWithCache {
        val contorno = forma.createOutline(size, layoutDirection, this)
        val d = volumen.toPx()
        onDrawBehind {
            val h = hundido()
            translate(-0.42f * d * h, -d * h) {
                with(pieza.larga) { draw(size, (1f - 0.75f * h).coerceIn(0f, 1f)) }
            }
            with(pieza.contacto) { draw(size) }
            drawOutline(contorno, pieza.cara)
            for (capa in pieza.relieve) with(capa) { draw(size) }
            // Más cerca de la pared le llega menos luz.
            if (h > 0f) drawOutline(contorno, pieza.hondo, alpha = (0.14f * h).coerceAtMost(1f))
        }
    }
}

/** Un hueco en la pared: el sitio que deja una pieza al salir, o el surco por el que corre otra. */
@Composable
fun Modifier.hueco(forma: Shape, volumen: Dp = Tokens.Volumen.boton): Modifier {
    val colores = Mirror.colores
    return this
        .background(colores.hundido, forma)
        .innerShadow(forma, sombra(volumen, 0.43f, 0.57f, 1.0f, colores.sombra, colores.fuerzaSombra))
        .innerShadow(forma, sombra(volumen, -0.20f, -0.25f, 0.6f, Color.White, if (colores.fuerzaSombra > 0.4f) 0.06f else 0.45f))
}

/** El degradado de `--pared`: 150 grados de CSS, que aquí hay que traducir a dos puntos. */
private class Pared(private val c: Paleta) : ShaderBrush() {
    override fun createShader(size: Size): Shader {
        val medio = Offset(0.5f, 0.866f) * ((size.width * 0.5f + size.height * 0.866f) / 2)
        return LinearGradientShader(
            size.center - medio, size.center + medio,
            listOf(c.mesa1, c.mesa2, c.mesa3, c.mesa4), listOf(0f, 0.34f, 0.68f, 1f),
        )
    }
}

/** La pared de la que cuelga todo: clara, con la luz arriba a la izquierda. Una por pantalla, y quieta. */
@Composable
fun Modifier.pared(): Modifier {
    val colores = Mirror.colores
    return background(remember(colores) { Pared(colores) })
}
