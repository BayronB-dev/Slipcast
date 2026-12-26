package dev.mirror.app.ui.componentes

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.toSize
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.hueco

/** Lo que mide la pieza de una acción, y lo que ocupa con su palabra debajo a tamaño normal. */
private val LADO = 64.dp
internal val ALTO_ACCION = 98.dp

/**
 * Algo que se puede hacer: su pieza de arcilla y la palabra debajo. Al apretarla se hunde hacia la pared y
 * vuelve con rebote.
 *
 * [activa] en falso: ahora no se puede. La pieza sigue en su sitio, atenuada, y no se lee ni se pulsa.
 * [fuera]: la pieza salió a hacer algo y aquí queda su hueco; tampoco se pulsa. [alColocar]: de dónde sale,
 * en coordenadas de la raíz. [encima]: lo que se dibuja sobre el icono, y se hunde con él.
 */
@Composable
fun AccionArcilla(
    texto: String,
    @DrawableRes icono: Int,
    alPulsar: () -> Unit,
    modifier: Modifier = Modifier,
    activa: Boolean = true,
    fuera: Boolean = false,
    alColocar: ((Rect) -> Unit)? = null,
    encima: @Composable () -> Unit = {},
) {
    val interaccion = remember { MutableInteractionSource() }
    val hundido = rememberHundido(interaccion)
    val sirve = activa && !fuera
    val opacidad by animateFloatAsState(if (activa) 1f else 0.38f, tween(500), label = "acción")
    Column(
        modifier
            .then(if (sirve) Modifier else Modifier.clearAndSetSemantics {})
            .graphicsLayer { alpha = opacidad }
            .foco(interaccion, Tokens.Radio.fila)
            .clickable(interaccion, indication = null, enabled = sirve, role = Role.Button, onClick = alPulsar)
            .padding(vertical = Tokens.Espacio.e1),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.size(LADO), Alignment.Center) {
            if (alColocar != null) {
                val hueco by animateFloatAsState(if (fuera) 1f else 0f, tween(250), label = "hueco")
                Box(
                    Modifier.fillMaxSize().onGloballyPositioned { alColocar(Rect(it.positionInRoot(), it.size.toSize())) }
                        .padding(LADO * 0.13f).graphicsLayer { alpha = hueco }.hueco(RoundedCornerShape(LADO * 0.32f)),
                )
            }
            if (!fuera) Box(Modifier.hundir(hundido)) {
                IconoArcilla(icono, lado = LADO, hundido = hundido)
                encima()
            }
        }
        Text(
            // El ancho que pide es el de todo el texto y no el de su palabra más larga: «Shut down» va en un renglón.
            texto, Modifier.padding(horizontal = Tokens.Espacio.e1).padding(top = 6.dp).width(IntrinsicSize.Max), Mirror.colores.tinta,
            textAlign = TextAlign.Center, softWrap = false, style = palabra,
        )
    }
}

private val palabra = Mirror.nota.copy(fontWeight = FontWeight(560))

/** Acciones en fila, con el mismo sitio para cada una. Si con letra grande no caben, en filas parejas. */
@Composable
fun FilaDeAcciones(modifier: Modifier = Modifier, acciones: @Composable () -> Unit) = Layout(acciones, modifier) { piezas, limites ->
    if (piezas.isEmpty()) return@Layout layout(limites.maxWidth, limites.minHeight) {}
    // Lo que mide la palabra más larga de todas.
    val necesita = piezas.maxOf { it.minIntrinsicWidth(Constraints.Infinity) }
    val caben = (limites.maxWidth / necesita).coerceIn(1, piezas.size)
    val filas = (piezas.size + caben - 1) / caben
    val columnas = (piezas.size + filas - 1) / filas
    val celda = limites.maxWidth / columnas
    val puestas = piezas.map { it.measure(Constraints.fixedWidth(minOf(celda, maxOf(necesita, MAS_ANCHA.roundToPx())))) }
    val alto = puestas.maxOf { it.height }
    val hueco = Tokens.Espacio.e2.roundToPx()
    layout(limites.maxWidth, maxOf(limites.minHeight, filas * alto + (filas - 1) * hueco)) {
        puestas.forEachIndexed { i, pieza ->
            val enSuFila = minOf(columnas, piezas.size - i / columnas * columnas)
            val margen = (limites.maxWidth - enSuFila * celda) / 2
            pieza.place(margen + i % columnas * celda + (celda - pieza.width) / 2, i / columnas * (alto + hueco))
        }
    }
}

private val MAS_ANCHA = 104.dp

/** Una pieza sola, para las esquinas. [descripcion] es lo que lee TalkBack. [giro]: cuánto gira al apretarla, en grados. */
@Composable
fun BotonArcilla(
    @DrawableRes icono: Int, descripcion: String, alPulsar: () -> Unit, modifier: Modifier = Modifier, giro: Float = 0f,
) {
    val interaccion = remember { MutableInteractionSource() }
    val hundido = rememberHundido(interaccion)
    Box(
        modifier
            .foco(interaccion, Tokens.Radio.ficha)
            .clickable(interaccion, indication = null, role = Role.Button, onClick = alPulsar)
            .semantics { contentDescription = descripcion }
            .size(48.dp),
        Alignment.Center,
    ) { IconoArcilla(icono, Modifier.hundir(hundido), 40.dp, hundido) { giro * hundido() } }
}
