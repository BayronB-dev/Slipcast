package dev.mirror.app.ui.pair

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize
import androidx.compose.ui.util.lerp
import dev.mirror.app.ui.componentes.grabado
import dev.mirror.app.ui.escena.EscenaEstado
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla
import dev.mirror.app.ui.theme.hueco
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * El número que hay que escribir en el PC, con cada cifra en su ficha de arcilla. Las fichas salen del celular
 * de la escena, se posan en [ChipPlaces] y vuelven a él. Las dibuja [FlyingChips].
 */
@Stable
internal class Chips {
    /** Las que están fuera del celular. Vacío: ninguna. */
    var digits by mutableStateOf("")
        private set

    /** Dónde se posa cada una, en coordenadas de la raíz. */
    private val places = mutableStateListOf(*Array(COUNT) { Rect.Zero })
    val size: Size by derivedStateOf { places[0].size }
    val center: Offset get() = Rect(places.first().topLeft, places.last().bottomRight).center

    /** De 0, dentro del celular, a 1, en su sitio. */
    private val out = List(COUNT) { Animatable(0f) }

    /** Lo que la sacudida las aparta de su sitio, de -1 a 1. */
    private val shaking = Animatable(0f)

    fun place(i: Int, where: Rect) {
        places[i] = where
    }

    fun placeOf(i: Int): Rect = places[i]
    fun outOf(i: Int): Float = out[i].value

    /** Cada una se sacude a su manera: son seis piezas sueltas, no una placa. */
    fun shakeOf(i: Int): Float = shaking.value * (1f - 0.12f * (i % 3))

    /** Salen una detrás de otra. [each]: acaba de salir una. */
    suspend fun leave(digits: String, moving: Boolean, each: () -> Unit) {
        this.digits = digits
        snapshotFlow { size }.first { it != Size.Zero }
        if (!moving) return out.forEach { it.snapTo(1f) }
        coroutineScope {
            out.forEachIndexed { i, chip ->
                launch {
                    delay(LEAVE_EVERY_MS * i)
                    each()
                    chip.animateTo(1f, spring(0.66f, 190f))
                }
            }
        }
    }

    /** Vuelven al celular. [each]: acaba de entrar una. */
    suspend fun comeBack(moving: Boolean, each: () -> Unit) {
        if (digits.isEmpty()) return
        if (moving) coroutineScope {
            out.forEachIndexed { i, chip ->
                launch {
                    delay(RETURN_EVERY_MS * i)
                    chip.animateTo(0f, tween(RETURN_MS, easing = FastOutLinearInEasing))
                    each()
                }
            }
        }
        out.forEach { it.snapTo(0f) }
        digits = ""
    }

    /** El número no era. Un empujón que se va apagando, sin que ninguna deje su sitio. */
    suspend fun shake() {
        shaking.animateTo(0f, spring(0.15f, 1500f), initialVelocity = 40f)
    }

    companion object {
        const val COUNT = 6
        private const val LEAVE_EVERY_MS = 60L
        private const val RETURN_EVERY_MS = 35L
        private const val RETURN_MS = 260
    }
}

private val SHAPE = RoundedCornerShape(Tokens.Radio.ficha)

/** El sitio de cada ficha, en dos grupos de tres: así se copia un número. Se lee cifra a cifra. */
@Composable
internal fun ChipPlaces(chips: Chips, digits: String, modifier: Modifier = Modifier) {
    val said = spelled(digits)
    Layout(
        {
            repeat(Chips.COUNT) { i ->
                // Algo menor que la ficha: con ella puesta no asoma.
                Box(
                    Modifier.onGloballyPositioned { chips.place(i, Rect(it.positionInRoot(), it.size.toSize())) }
                        .padding(3.dp).hueco(SHAPE, Tokens.Volumen.ficha),
                )
            }
        },
        modifier.semantics { contentDescription = said },
    ) { places, limits ->
        val gap = 6.dp.roundToPx()
        val middle = 18.dp.roundToPx()
        val width = minOf((limits.maxWidth - (Chips.COUNT - 2) * gap - middle) / Chips.COUNT, 56.dp.roundToPx())
        val height = width * 6 / 5
        val put = places.map { it.measure(Constraints.fixed(width, height)) }
        layout(Chips.COUNT * width + (Chips.COUNT - 2) * gap + middle, height) {
            put.forEachIndexed { i, place -> place.place(i * (width + gap) + if (i < Chips.COUNT / 2) 0 else middle - gap, 0) }
        }
    }
}

/** Un lector de pantalla diría «cuarenta y ocho mil doscientos noventa y uno». */
internal fun spelled(digits: String) = digits.toList().joinToString(", ")

/**
 * Las fichas, por delante de todo: cruzan de la escena a su sitio sin que nada las recorte. [stage]: la escena de
 * cuyo celular salen. Va encima del contenido, con su mismo tamaño.
 */
@Composable
internal fun FlyingChips(chips: Chips, stage: EscenaEstado, modifier: Modifier = Modifier) {
    val corner = remember { mutableStateOf(Offset.Zero) }
    Box(
        modifier.onGloballyPositioned { corner.value = it.positionInRoot() }.clearAndSetSemantics {}
            // Al desplazar el contenido no deben subirse a la barra de arriba; por los lados, su sombra sobresale.
            .drawWithContent { clipRect(-size.width, 0f, 2 * size.width, size.height) { this@drawWithContent.drawContent() } },
    ) {
        val size = chips.size
        if (size == Size.Zero) return@Box
        chips.digits.forEachIndexed { i, digit ->
            Chip(
                digit, size,
                Modifier.graphicsLayer {
                    // Lo que el muelle se pasa no la saca de su sitio: es la fuerza con la que choca contra la pared.
                    val out = chips.outOf(i).coerceAtMost(1f)
                    val pressed = chips.outOf(i) - out
                    val home = chips.placeOf(i).center - corner.value
                    val phone = stage.celular?.minus(corner.value) ?: home
                    val at = lerp(phone, home, out)
                    val tilt = if (i % 2 == 0) -1f else 1f
                    translationX = at.x - size.width / 2 + SHAKE.toPx() * chips.shakeOf(i)
                    // Suben un poco antes de caer en su sitio.
                    translationY = at.y - size.height / 2 - LIFT.toPx() * 4 * out * (1f - out)
                    rotationZ = tilt * (24f * (1f - out) + 5f * chips.shakeOf(i))
                    scaleX = lerp(0.16f, 1f, out) - 1.4f * pressed
                    scaleY = scaleX
                    alpha = (out * 7f).coerceIn(0f, 1f)
                },
            )
        }
    }
}

@Composable
private fun Chip(digit: Char, size: Size, modifier: Modifier) {
    val density = LocalDensity.current
    val (width, height) = with(density) { size.width.toDp() to size.height.toDp() }
    // Crece con la letra hasta llenar su ficha.
    val letter = with(density) { minOf(34.sp.toDp(), width * 0.9f).toSp() }
    Box(modifier.size(width, height).arcilla(Mirror.colores.crema, Tokens.Volumen.ficha, SHAPE), Alignment.Center) {
        Text(digit.toString(), color = Tokens.sobreColor, style = grabado(Mirror.titulo.copy(fontSize = letter, lineHeight = letter)))
    }
}

private val SHAKE = 9.dp
private val LIFT = 34.dp
