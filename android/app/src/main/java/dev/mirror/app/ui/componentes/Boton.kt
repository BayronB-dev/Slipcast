package dev.mirror.app.ui.componentes

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla
import dev.mirror.app.ui.theme.hueco
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.filterIsInstance

private val radioBoton = Tokens.Volumen.boton * Tokens.Arcilla.RADIO

/** Lo que mide de alto la acción principal, se pueda pulsar o haya que esperar. */
private val ALTO = 60.dp

/** Marca lo que tiene el foco del teclado o del mando. */
@Composable
fun Modifier.foco(interaccion: InteractionSource, radio: Dp): Modifier {
    val enfocado by interaccion.collectIsFocusedAsState()
    if (!enfocado) return this
    val tinta = Mirror.colores.tinta
    return drawWithContent {
        drawContent()
        val fuera = 4.5.dp.toPx()
        drawRoundRect(
            tinta,
            topLeft = Offset(-fuera, -fuera),
            size = Size(size.width + 2 * fuera, size.height + 2 * fuera),
            cornerRadius = CornerRadius(radio.toPx() + fuera),
            style = Stroke(3.dp.toPx()),
        )
    }
}

/**
 * Cuánto hunde el dedo una pieza, de 0 a 1; al soltar vuelve con rebote. Se lee al dibujar, con [hundir] y
 * [arcilla]. Un toque muy corto también llega al fondo: si no, la pieza parecería no haberlo notado.
 */
@Composable
fun rememberHundido(interaccion: InteractionSource): () -> Float {
    val hundido = remember { Animatable(0f) }
    LaunchedEffect(interaccion) {
        // Solo las del dedo: que pase el ratón por encima no debe dejar el rebote a medias.
        interaccion.interactions.filterIsInstance<PressInteraction>().collectLatest {
            if (it !is PressInteraction.Cancel && hundido.value < 1f) hundido.animateTo(1f, tween(Tokens.Movimiento.PULSAR_MS))
            if (it !is PressInteraction.Press) hundido.animateTo(0f, spring(0.42f, Spring.StiffnessMediumLow))
        }
    }
    return remember { { hundido.value } }
}

/** Una pieza apretada se acerca a la pared: baja 3 dp y encoge a 0,97. */
fun Modifier.hundir(hundido: () -> Float): Modifier = graphicsLayer {
    val h = hundido()
    scaleX = 1f - 0.03f * h
    scaleY = scaleX
    translationY = 3.dp.toPx() * h
}

/** Las letras sobre la arcilla van grabadas: la luz de arriba roza su borde de abajo. */
@Composable
internal fun grabado(estilo: TextStyle = Mirror.boton): TextStyle {
    val borde = with(LocalDensity.current) { 1.dp.toPx() }
    return estilo.copy(shadow = Shadow(Color.White.copy(alpha = 0.32f), Offset(0f, borde)))
}

/** La acción principal. Una por pantalla. */
@Composable
fun BotonPrincipal(texto: String, alPulsar: () -> Unit, modifier: Modifier = Modifier, color: Color = Mirror.colores.pc) {
    val interaccion = remember { MutableInteractionSource() }
    val hundido = rememberHundido(interaccion)
    Box(
        modifier
            .hundir(hundido)
            .foco(interaccion, radioBoton)
            .arcilla(color, hundido = hundido)
            .clickable(interaccion, indication = null, role = Role.Button, onClick = alPulsar)
            .heightIn(min = ALTO),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            texto, Modifier.padding(horizontal = Tokens.Espacio.e5, vertical = Tokens.Espacio.e3).sinPartir(texto, Mirror.boton),
            Tokens.sobreColor, textAlign = TextAlign.Center, style = grabado(),
        )
    }
}

/**
 * Ocupa el sitio del botón mientras solo se puede esperar: un surco, porque no hay nada que pulsar. Con
 * [avance] (de 0 a 1), la arcilla lo va llenando desde la izquierda hasta ser el propio botón.
 */
@Composable
fun Espera(texto: String, avance: Float?, modifier: Modifier = Modifier, color: Color = Mirror.colores.celular) {
    val lleno by animateFloatAsState(avance ?: 0f, tween(600), label = "avance")
    val surco = RoundedCornerShape(radioBoton)
    Box(
        modifier
            .hueco(surco)
            .heightIn(min = ALTO)
            .semantics(mergeDescendants = true) {
                progressBarRangeInfo = avance?.let { ProgressBarRangeInfo(it, 0f..1f) } ?: ProgressBarRangeInfo.Indeterminate
            },
        contentAlignment = Alignment.Center,
    ) {
        val margen = Modifier.padding(horizontal = Tokens.Espacio.e5, vertical = Tokens.Espacio.e3)
        Text(texto, margen, Mirror.colores.tinta, textAlign = TextAlign.Center, style = Mirror.boton)
        if (avance != null) {
            // Entera y corrida, no más corta: cambiarle el tamaño obligaría a dibujar sus sombras en cada cuadro.
            Box(Modifier.matchParentSize().clip(surco)) {
                Box(Modifier.fillMaxSize().graphicsLayer { translationX = (lleno - 1f) * size.width }.arcilla(color, forma = surco))
            }
            // El mismo texto, en el color que se lee sobre la arcilla, solo donde ya llegó.
            Box(
                Modifier.matchParentSize().clearAndSetSemantics {}
                    .drawWithContent { clipRect(right = size.width * lleno) { this@drawWithContent.drawContent() } },
                contentAlignment = Alignment.Center,
            ) { Text(texto, margen, Tokens.sobreColor, textAlign = TextAlign.Center, style = grabado()) }
        }
    }
}

/** Acción secundaria: un texto sin caja, solo o con una [pieza] de arcilla (`arcilla_*`) delante. */
@Composable
fun Accion(texto: String, alPulsar: () -> Unit, modifier: Modifier = Modifier, @DrawableRes pieza: Int? = null) {
    val interaccion = remember { MutableInteractionSource() }
    val pulsado by interaccion.collectIsPressedAsState()
    val forma = RoundedCornerShape(Tokens.Radio.ficha)
    Row(
        modifier
            .foco(interaccion, Tokens.Radio.ficha)
            .clip(forma)
            .background(if (pulsado) Mirror.colores.hundido else Color.Transparent, forma)
            .clickable(interaccion, indication = null, role = Role.Button, onClick = alPulsar)
            .heightIn(min = 48.dp)
            .padding(horizontal = Tokens.Espacio.e3, vertical = Tokens.Espacio.e1),
        Arrangement.spacedBy(Tokens.Espacio.e2),
        Alignment.CenterVertically,
    ) {
        if (pieza != null) IconoArcilla(pieza, lado = 34.dp)
        Text(texto, Modifier.sinPartir(texto, Mirror.accion), Mirror.colores.tinta, style = Mirror.accion)
    }
}

/** Un icono solo, para las esquinas. [descripcion] es lo que lee TalkBack. */
@Composable
fun BotonIcono(@DrawableRes icono: Int, descripcion: String, alPulsar: () -> Unit, modifier: Modifier = Modifier) {
    val interaccion = remember { MutableInteractionSource() }
    val pulsado by interaccion.collectIsPressedAsState()
    val forma = RoundedCornerShape(Tokens.Radio.ficha)
    Box(
        modifier
            .foco(interaccion, Tokens.Radio.ficha)
            .clip(forma)
            .background(if (pulsado) Mirror.colores.hundido else Color.Transparent, forma)
            .clickable(interaccion, indication = null, role = Role.Button, onClick = alPulsar)
            .size(48.dp),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(icono), descripcion, Modifier.size(24.dp), Mirror.colores.tinta)
    }
}
