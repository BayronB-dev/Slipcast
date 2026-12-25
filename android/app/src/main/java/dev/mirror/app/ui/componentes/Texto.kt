package dev.mirror.app.ui.componentes

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.layout.IntrinsicMeasurable
import androidx.compose.ui.layout.IntrinsicMeasureScope
import androidx.compose.ui.layout.LayoutModifier
import androidx.compose.ui.layout.Measurable
import androidx.compose.ui.layout.MeasureResult
import androidx.compose.ui.layout.MeasureScope
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import kotlin.math.roundToInt

/**
 * Para un texto que puede llevar el nombre de un equipo. «DESKTOP-4F8J2K1», el que pone Windows de fábrica, no tiene
 * por dónde partirse: si no cabe, por la letra o por el ancho, el texto entero encoge lo justo. [frase] y [estilo]
 * son los suyos.
 */
@Composable
internal fun Modifier.sinPartir(frase: String, estilo: TextStyle): Modifier = this then SinPartir(frase, estilo, rememberTextMeasurer(1))

private data class SinPartir(val frase: String, val estilo: TextStyle, val medidor: TextMeasurer) : LayoutModifier {
    /** Lo que ocupa la palabra más larga. Un píxel más, por los redondeos. */
    private val palabra by lazy(LazyThreadSafetyMode.NONE) { medidor.measure(frase.split(' ', '\n').maxBy { it.length }, estilo).size.width + 1 }

    override fun MeasureScope.measure(measurable: Measurable, constraints: Constraints): MeasureResult {
        // Lo que cabe en un renglón, que es casi todo, ni se mide.
        if (measurable.maxIntrinsicWidth(Constraints.Infinity) <= constraints.maxWidth || palabra <= constraints.maxWidth) {
            val puesto = measurable.measure(constraints)
            return layout(puesto.width, puesto.height) { puesto.place(0, 0) }
        }
        val escala = constraints.maxWidth.toFloat() / palabra
        val puesto = measurable.measure(Constraints(minWidth = if (constraints.hasFixedWidth) palabra else 0, maxWidth = palabra))
        return layout((puesto.width * escala).roundToInt(), (puesto.height * escala).roundToInt()) {
            puesto.placeWithLayer(0, 0) {
                scaleX = escala
                scaleY = escala
                transformOrigin = TransformOrigin(0f, 0f)
            }
        }
    }

    /** Encoger un poco es mejor que quitarle el sitio a lo que tenga al lado. */
    override fun IntrinsicMeasureScope.minIntrinsicWidth(measurable: IntrinsicMeasurable, height: Int): Int =
        maxOf(measurable.minIntrinsicWidth(height), (palabra * 0.85f).roundToInt())
}
