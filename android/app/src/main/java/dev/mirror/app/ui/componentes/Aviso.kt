package dev.mirror.app.ui.componentes

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.spring
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.mirror.app.R
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens

/** El ancho que necesita el texto de un aviso para no partir sus palabras más largas. */
@Composable
internal fun anchoDeAviso(): Dp = with(LocalDensity.current) { Mirror.accion.fontSize.toDp() } * 7

/**
 * Qué pasó y qué hacer: franja plana con la figura pequeña a la izquierda, si deja sitio a las palabras.
 * [puntos]: lo que hay que revisar. Con [alPulsar], la franja entera lleva a donde se arregla; con
 * [respuestas], se contesta ahí mismo. [fondo]: opaco si no va sobre la pared.
 */
@Composable
fun Aviso(
    @DrawableRes figura: Int,
    texto: String,
    modifier: Modifier = Modifier,
    puntos: List<String> = emptyList(),
    alPulsar: (() -> Unit)? = null,
    fondo: Color = Mirror.colores.velada,
    respuestas: @Composable (() -> Unit)? = null,
) {
    val interaccion = remember { MutableInteractionSource() }
    val pulsable = if (alPulsar == null) Modifier else Modifier.pulsable(interaccion)
        .clickable(interaccion, indication = null, role = Role.Button, onClick = alPulsar)
    val hueco = Tokens.Espacio.e2
    BoxWithConstraints(
        modifier.then(pulsable).fillMaxWidth().background(fondo, RoundedCornerShape(Tokens.Radio.fila))
            .padding(start = hueco, end = Tokens.Espacio.e4, top = Tokens.Espacio.e3, bottom = Tokens.Espacio.e3)
            .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
    ) {
        val lado = 64.dp
        val flecha = 22.dp
        val conFigura = maxWidth - lado - hueco - (if (alPulsar != null) flecha + hueco else 0.dp) >= anchoDeAviso()
        Row(Modifier.padding(start = if (conFigura) 0.dp else hueco), Arrangement.spacedBy(hueco), Alignment.CenterVertically) {
            if (conFigura) Figura(figura, lado)
            Column(Modifier.weight(1f), Arrangement.spacedBy(hueco)) {
                Text(texto, Modifier.sinPartir(texto, Mirror.accion), Mirror.colores.tinta, style = Mirror.accion.copy(lineBreak = LineBreak.Heading))
                for (punto in puntos) Text(punto, color = Mirror.colores.tintaSuave, style = Mirror.nota)
                // Alineadas con el texto por la palabra, no por su zona táctil.
                if (respuestas != null) FlowRow(Modifier.offset(x = -Tokens.Espacio.e3)) { respuestas() }
            }
            if (alPulsar != null) Icon(painterResource(R.drawable.ic_siguiente), null, Modifier.size(flecha), Mirror.colores.tintaSuave)
        }
    }
}

/**
 * Pide confirmar algo que no se puede deshacer enseguida. El botón repite el verbo de la pregunta.
 * [icono]: la pieza de arcilla de lo que se va a hacer; con ella, todo va centrado. [negar]: cómo se dice que no;
 * tocar fuera es lo mismo.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun Dialogo(
    titulo: String,
    boton: String,
    alAceptar: () -> Unit,
    alCerrar: () -> Unit,
    color: Color = Mirror.colores.pc,
    @DrawableRes icono: Int? = null,
    negar: String = stringResource(R.string.cancelar),
    contenido: @Composable () -> Unit,
) {
    Dialog(alCerrar, DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.padding(Tokens.Espacio.e5).widthIn(max = 420.dp).fillMaxWidth()
                .background(Mirror.colores.hoja, RoundedCornerShape(Tokens.Radio.hoja))
                .padding(Tokens.Espacio.e5),
        ) {
            // Con letra grande puede no caber: se desplaza lo que se lee, y lo que se elige sigue a la vista.
            val lectura = rememberScrollState()
            Column(Modifier.weight(1f, fill = false).sigueAbajo(lectura).verticalScroll(lectura), Arrangement.spacedBy(Tokens.Espacio.e3)) {
                if (icono != null) IconoQueLlega(icono, Modifier.align(Alignment.CenterHorizontally).padding(bottom = Tokens.Espacio.e1))
                Text(
                    titulo, Modifier.fillMaxWidth().sinPartir(titulo, Mirror.seccion).semantics { heading() }, Mirror.colores.tinta,
                    textAlign = if (icono != null) TextAlign.Center else TextAlign.Start, style = Mirror.seccion,
                )
                contenido()
            }
            FlowRow(
                Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e5),
                Arrangement.spacedBy(Tokens.Espacio.e2, if (icono != null) Alignment.CenterHorizontally else Alignment.End), Arrangement.spacedBy(Tokens.Espacio.e2),
                Alignment.CenterVertically,
            ) {
                Accion(negar, alCerrar)
                BotonPrincipal(boton, alAceptar, color = color)
            }
        }
    }
}

/** Se desvanece hacia abajo mientras quede algo por leer: si no, una frase a medias parecería entera. */
@Composable
private fun Modifier.sigueAbajo(lectura: ScrollState): Modifier {
    val hoja = Mirror.colores.hoja
    return drawWithContent {
        drawContent()
        if (!lectura.canScrollForward) return@drawWithContent
        val alto = Tokens.Espacio.e7.toPx()
        val desde = size.height - alto
        drawRect(Brush.verticalGradient(listOf(hoja.copy(alpha = 0f), hoja), desde, size.height), Offset(0f, desde), Size(size.width, alto))
    }
}

/** Crece hasta su sitio con un pequeño rebote, sin que nada lo espere. */
@Composable
private fun IconoQueLlega(@DrawableRes icono: Int, modifier: Modifier) {
    val llegada = remember { Animatable(0.6f) }
    LaunchedEffect(Unit) { llegada.animateTo(1f, spring(0.45f, 380f)) }
    IconoArcilla(
        icono,
        modifier.graphicsLayer {
            scaleX = llegada.value
            scaleY = llegada.value
        },
        if (LocalDensity.current.fontScale > 1.3f) 60.dp else 88.dp,
    )
}

@Composable
fun Dialogo(
    titulo: String,
    texto: String,
    boton: String,
    alAceptar: () -> Unit,
    alCerrar: () -> Unit,
    color: Color = Mirror.colores.pc,
    @DrawableRes icono: Int? = null,
    negar: String = stringResource(R.string.cancelar),
) = Dialogo(titulo, boton, alAceptar, alCerrar, color, icono, negar) {
    Text(
        texto, Modifier.fillMaxWidth(), Mirror.colores.tintaSuave,
        textAlign = if (icono != null) TextAlign.Center else TextAlign.Start, style = Mirror.cuerpo.copy(lineBreak = LineBreak.Heading),
    )
}
