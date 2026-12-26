package dev.mirror.app.ui.componentes

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla
import dev.mirror.app.ui.theme.hueco

private val formaFila = RoundedCornerShape(Tokens.Radio.fila)

/** Cómo corre una ficha por su surco. */
@Composable
private fun carrera(): AnimationSpec<Float> = if (LocalMovimiento.current) spring(0.62f, 420f) else snap()

/**
 * Un ajuste: plano sobre `velada`. A la izquierda, un [icono] de línea o, si deja sitio a las palabras, una
 * [figura] de arcilla; [control] va a la derecha, y [debajo], a todo el ancho.
 */
@Composable
fun Fila(
    titulo: String,
    modifier: Modifier = Modifier,
    detalle: String? = null,
    @DrawableRes icono: Int? = null,
    @DrawableRes figura: Int? = null,
    debajo: @Composable (() -> Unit)? = null,
    control: @Composable (() -> Unit)? = null,
) {
    Column(
        modifier.fillMaxWidth().background(Mirror.colores.velada, formaFila)
            .padding(horizontal = Tokens.Espacio.e4, vertical = Tokens.Espacio.e3),
        Arrangement.spacedBy(Tokens.Espacio.e3),
    ) {
        ConSitio(figura, 48.dp) { cabe ->
            Row(
                Modifier.fillMaxWidth().heightIn(min = if (debajo == null) 36.dp else 0.dp),
                Arrangement.spacedBy(Tokens.Espacio.e3), Alignment.CenterVertically,
            ) {
                if (cabe != null) Figura(cabe, 48.dp)
                if (icono != null) Icon(painterResource(icono), null, Modifier.size(22.dp), Mirror.colores.tinta)
                ConControl(control, Modifier.weight(1f)) {
                    Column {
                        Text(titulo, Modifier.sinPartir(titulo, Mirror.accion), Mirror.colores.tinta, style = Mirror.accion)
                        if (detalle != null) Text(detalle, Modifier.sinPartir(detalle, Mirror.nota), Mirror.colores.tintaSuave, style = Mirror.nota)
                    }
                }
            }
        }
        debajo?.invoke()
    }
}

/** La [figura], o null si a su lado se partirían las palabras: letra grande en una pantalla estrecha. */
@Composable
private fun ConSitio(@DrawableRes figura: Int?, lado: Dp, contenido: @Composable (Int?) -> Unit) {
    if (figura == null) contenido(null)
    else BoxWithConstraints { contenido(figura.takeIf { maxWidth - lado - Tokens.Espacio.e3 >= anchoDeAviso() }) }
}

/** Un texto con su control a la derecha. Si así se partiría una palabra, por la letra o por el ancho, el control baja. */
@Composable
internal fun ConControl(control: @Composable (() -> Unit)?, modifier: Modifier = Modifier, texto: @Composable () -> Unit) =
    Layout(listOf(texto, control ?: {}), modifier) { (textos, controles), limites ->
        val puesto = controles.singleOrNull()?.measure(Constraints(maxWidth = limites.maxWidth))
        val ocupa = if (puesto == null) 0 else puesto.width + Tokens.Espacio.e3.roundToPx()
        val alLado = textos.single().minIntrinsicWidth(Constraints.Infinity) <= limites.maxWidth - ocupa
        val leido = textos.single().measure(Constraints(maxWidth = if (alLado) limites.maxWidth - ocupa else limites.maxWidth))
        val altoControl = puesto?.height ?: 0
        val alto = if (alLado) maxOf(leido.height, altoControl) else leido.height + Tokens.Espacio.e1.roundToPx() + altoControl
        layout(limites.maxWidth, alto) {
            leido.place(0, if (alLado) (alto - leido.height) / 2 else 0)
            puesto?.place(limites.maxWidth - puesto.width, if (alLado) (alto - altoControl) / 2 else alto - altoControl)
        }
    }

/** Toda la fila cambia el interruptor. */
@Composable
fun FilaInterruptor(titulo: String, valor: Boolean, alCambiar: (Boolean) -> Unit, modifier: Modifier = Modifier, detalle: String? = null) {
    val interaccion = remember { MutableInteractionSource() }
    Fila(
        titulo,
        modifier.pulsable(interaccion)
            .toggleable(valor, interaccion, indication = null, role = Role.Switch, onValueChange = alCambiar),
        detalle,
    ) { Interruptor(valor) }
}

/** Lleva a otra pantalla o abre algo. [puesto]: ya está hecho lo que ofrece. */
@Composable
fun FilaEnlace(
    titulo: String, alPulsar: () -> Unit, modifier: Modifier = Modifier, detalle: String? = null, @DrawableRes figura: Int? = null, puesto: Boolean = false,
) {
    val interaccion = remember { MutableInteractionSource() }
    Fila(
        titulo,
        modifier.pulsable(interaccion).clickable(interaccion, indication = null, role = Role.Button, onClick = alPulsar),
        detalle, figura = figura,
    ) {
        if (puesto) IconoArcilla(R.drawable.arcilla_ok, lado = 34.dp)
        else Icon(painterResource(R.drawable.ic_siguiente), null, Modifier.size(22.dp), Mirror.colores.tintaSuave)
    }
}

/** Respuesta al dedo de una fila entera: se reduce apenas, sin cambiar de color. */
@Composable
internal fun Modifier.pulsable(interaccion: InteractionSource): Modifier {
    val hundido = rememberHundido(interaccion)
    return graphicsLayer {
        scaleX = 1f - 0.015f * hundido()
        scaleY = scaleX
    }.foco(interaccion, Tokens.Radio.fila).clip(formaFila)
}

/** Dónde está una ficha que corre por un surco: si se pasa del final, choca con él y rebota. */
private fun chocar(lugar: Float, final: Float) = when {
    lugar < 0f -> -lugar / 2
    lugar > final -> final - (lugar - final) / 2
    else -> lugar
}

/** Una ficha de arcilla que corre por un surco. */
@Composable
fun Interruptor(encendido: Boolean, modifier: Modifier = Modifier) {
    val corrida by animateFloatAsState(if (encendido) 1f else 0f, carrera(), label = "interruptor")
    Box(modifier.size(58.dp, 34.dp).hueco(CircleShape, Tokens.Volumen.ficha), Alignment.CenterStart) {
        // Una ficha de cada color: cambiar el color obligaría a dibujar sombras nuevas en cada cuadro.
        for ((color, suya) in listOf(Mirror.colores.ausente to false, Mirror.colores.encendido to true)) {
            Box(
                Modifier.padding(start = 3.dp).size(28.dp).graphicsLayer {
                    val avance = chocar(corrida, 1f)
                    translationX = 24.dp.toPx() * avance
                    alpha = if (suya) avance else 1f - avance
                    // La otra manera de aplicar la transparencia recortaría la sombra.
                    compositingStrategy = CompositingStrategy.ModulateAlpha
                }.arcilla(color, Tokens.Volumen.ficha, CircleShape),
            )
        }
    }
}

/** Elegir una entre pocas opciones: una ficha corre por el surco hasta la elegida. */
@Composable
fun <T> Selector(opciones: List<Pair<T, String>>, elegida: T, alElegir: (T) -> Unit, modifier: Modifier = Modifier) {
    val indice = opciones.indexOfFirst { it.first == elegida }.coerceAtLeast(0)
    val lugar by animateFloatAsState(indice.toFloat(), carrera(), label = "selector")
    val densidad = LocalDensity.current
    val medidor = rememberTextMeasurer()
    val palabra = remember(opciones, densidad) { with(densidad) { opciones.maxOf { medidor.measure(it.second, Mirror.accion).size.width }.toDp() } }
    val forma = RoundedCornerShape(Tokens.Radio.ficha)
    val margen = 4.dp
    val surco = RoundedCornerShape(Tokens.Radio.ficha + margen)
    BoxWithConstraints(modifier.fillMaxWidth().hueco(surco, Tokens.Volumen.ficha)) {
        val ancho = maxWidth - margen * 2
        // Con letra grande o en una pantalla estrecha, una al lado de otra partirían las palabras. El dp de más, por los redondeos.
        val apiladas = palabra + Tokens.Espacio.e1 * 2 + 1.dp > ancho / opciones.size
        val celda = if (apiladas) ancho else ancho / opciones.size
        val alto = if (apiladas) maxOf(48.dp, with(densidad) { Mirror.accion.lineHeight.toDp() } + Tokens.Espacio.e2) else 42.dp
        // Recortada al surco: dentro de él, su sombra no llega a la pared.
        Box(Modifier.matchParentSize().clip(surco).padding(margen)) {
            Box(
                Modifier.size(celda, alto).graphicsLayer {
                    val sitio = chocar(lugar, opciones.lastIndex.toFloat())
                    if (apiladas) translationY = sitio * alto.toPx() else translationX = sitio * celda.toPx()
                }.arcilla(Mirror.colores.pc, Tokens.Volumen.ficha, forma),
            )
        }
        @Composable
        fun opcion(valor: T, texto: String, modifier: Modifier) {
            val interaccion = remember { MutableInteractionSource() }
            Box(
                modifier.heightIn(min = alto).foco(interaccion, Tokens.Radio.ficha)
                    .selectable(valor == elegida, interaccion, indication = null, role = Role.RadioButton) { alElegir(valor) }
                    .padding(horizontal = Tokens.Espacio.e1),
                Alignment.Center,
            ) {
                Text(
                    texto, color = if (valor == elegida) Tokens.sobreColor else Mirror.colores.tinta,
                    textAlign = TextAlign.Center, style = Mirror.accion,
                )
            }
        }
        val dentro = Modifier.padding(margen).selectableGroup()
        if (apiladas) {
            Column(dentro) { for ((valor, texto) in opciones) opcion(valor, texto, Modifier.fillMaxWidth()) }
        } else {
            Row(dentro) { for ((valor, texto) in opciones) opcion(valor, texto, Modifier.weight(1f)) }
        }
    }
}
