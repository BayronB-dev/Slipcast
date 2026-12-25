package dev.mirror.app.ui.componentes

import android.graphics.Bitmap
import android.graphics.BlurMaskFilter
import android.graphics.Canvas
import android.graphics.ImageDecoder
import android.graphics.Paint
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.core.graphics.createBitmap
import androidx.core.graphics.scale
import dev.mirror.app.ui.theme.Mirror
import kotlin.math.roundToInt

/**
 * Un icono de arcilla (`arcilla_*`) colgado de la pared, con su sombra. Es de adorno: lo que hace lo dice
 * el texto que lo acompaña. [hundido], de 0 a 1, lo acerca a la pared; ver [rememberHundido]. [giro], en grados.
 */
@Composable
fun IconoArcilla(
    @DrawableRes imagen: Int,
    modifier: Modifier = Modifier,
    lado: Dp = 64.dp,
    hundido: () -> Float = { 0f },
    giro: () -> Float = { 0f },
) {
    val bitmap = leida(imagen, lado)
    val pieza = remember(bitmap) { bitmap.asImageBitmap() }
    val sombra = remember(bitmap) { bitmap.sombra().asImageBitmap() }
    val colores = Mirror.colores
    val tinte = remember(colores) { ColorFilter.tint(colores.sombra) }
    Spacer(
        modifier.size(lado).drawBehind {
            val h = hundido()
            val sobra = size.width * MARGEN
            val x = size.width * -0.04f * h
            val y = size.width * -0.065f * h
            drawImage(
                sombra,
                dstOffset = IntOffset((x - sobra).roundToInt(), (y - sobra).roundToInt()),
                dstSize = IntSize((size.width + 2 * sobra).roundToInt(), (size.height + 2 * sobra).roundToInt()),
                alpha = (colores.fuerzaSombra * (1f - 0.35f * h)).coerceIn(0f, 1f), colorFilter = tinte,
            )
            // La luz no gira con la pieza: su sombra se queda donde está.
            rotate(giro()) { drawImage(pieza) }
        },
    )
}

/** Una figura entera, con su sombra ya puesta, para avisos y listas. */
@Composable
internal fun Figura(@DrawableRes imagen: Int, lado: Dp, modifier: Modifier = Modifier) {
    val bitmap = leida(imagen, lado)
    Image(remember(bitmap) { bitmap.asImageBitmap() }, null, modifier.size(lado))
}

/** Leída ya al tamaño que tendrá en pantalla: ni ocupa de más ni sale dentada al reducirla. */
@Composable
private fun leida(@DrawableRes imagen: Int, lado: Dp): Bitmap {
    val recursos = LocalResources.current
    // En una ventana minúscula puede no quedarle sitio, y a tamaño cero no se puede leer.
    val px = with(LocalDensity.current) { lado.roundToPx() }.coerceAtLeast(1)
    return remember(recursos, imagen, px) {
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(recursos, imagen)) { lector, _, _ ->
            lector.setTargetSize(px, px)
            // De otra forma quedaría en la memoria gráfica, y de ahí no se puede sacar su sombra.
            lector.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }
    }
}

/** Lo que la sombra se sale de la pieza por cada lado, respecto a su tamaño. */
private const val MARGEN = 0.34f

/** La sombra de la pieza sobre la pared, a la mitad de resolución: una larga y difusa y otra corta, donde la toca. */
private fun Bitmap.sombra(): Bitmap {
    val lado = width / 2f
    val silueta = scale(lado.roundToInt(), lado.roundToInt())
    return createBitmap((lado * (1 + 2 * MARGEN)).roundToInt(), (lado * (1 + 2 * MARGEN)).roundToInt(), Bitmap.Config.ALPHA_8).also { hoja ->
        val lienzo = Canvas(hoja)
        fun echar(x: Float, y: Float, difusa: Float, fuerza: Float) {
            val donde = IntArray(2)
            val mancha = silueta.extractAlpha(Paint().apply { maskFilter = BlurMaskFilter(lado * difusa, BlurMaskFilter.Blur.NORMAL) }, donde)
            lienzo.drawBitmap(
                mancha, lado * (MARGEN + x) + donde[0], lado * (MARGEN + y) + donde[1],
                Paint(Paint.FILTER_BITMAP_FLAG).apply { alpha = (255 * fuerza).roundToInt() },
            )
        }
        echar(0.047f, 0.085f, 0.15f, 1f)
        echar(0.015f, 0.03f, 0.05f, 0.7f)
    }
}
