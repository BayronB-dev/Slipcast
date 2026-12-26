package dev.mirror.app.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.offset
import androidx.compose.ui.unit.sp
import dev.mirror.app.R
import dev.mirror.app.ui.componentes.BotonIcono
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla
import dev.mirror.app.ui.theme.hueco

/** Margen lateral de todas las pantallas. */
internal val EDGE = 24.dp

/**
 * Una pantalla con barra arriba. [onBack] en null: es la primera y no hay a dónde volver. [bar]: algo más para la barra.
 * El contenido llega hasta el borde de abajo; lo último que muestre lleva [clearOfNavigation].
 */
@Composable
internal fun Screen(
    title: String?,
    onBack: (() -> Unit)?,
    modifier: Modifier = Modifier,
    bar: Modifier = Modifier,
    trailing: @Composable () -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    val bars = WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)
    Column(modifier.fillMaxSize().windowInsetsPadding(bars).padding(horizontal = EDGE)) {
        Row(bar.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            // El icono, y no su zona táctil, queda alineado con el texto de abajo.
            if (onBack != null) BotonIcono(R.drawable.ic_atras, stringResource(R.string.volver), onBack, Modifier.offset(x = -Tokens.Espacio.e3))
            if (title != null) Text(title, Modifier.weight(1f).semantics { heading() }, Mirror.colores.tinta, style = Mirror.seccion)
            else Box(Modifier.weight(1f))
            Box(Modifier.offset(x = Tokens.Espacio.e3)) { trailing() }
        }
        content()
    }
}

@Composable
internal fun Steps(@StringRes vararg steps: Int) = Steps(steps.map { stringResource(it) })

/**
 * Instrucciones para hacer en orden, cada una con su número en una ficha. [current]: el que toca, desde 1. Los de antes
 * quedan hechos, los de después esperan con un hueco donde caerá su ficha, y al cambiar se trae a la vista.
 */
@Composable
internal fun Steps(steps: List<String>, current: Int? = null) {
    // Crece con la letra, hasta donde deja sitio al texto.
    val chip = with(LocalDensity.current) { 34.sp.toDp() }.coerceIn(34.dp, 52.dp)
    val here = remember { BringIntoViewRequester() }
    var shown by rememberSaveable { mutableStateOf(current) }
    LaunchedEffect(current) {
        if (current != shown) here.bringIntoView()
        shown = current
    }
    steps.forEachIndexed { index, step ->
        val number = index + 1
        val done = current != null && number < current
        val waiting = current != null && number > current
        val state = if (done) stringResource(R.string.paso_hecho) else if (number == current) stringResource(R.string.paso_actual) else null
        Row(
            (if (number == current) Modifier.bringIntoViewRequester(here) else Modifier)
                .fillMaxWidth().padding(vertical = Tokens.Espacio.e3).semantics(mergeDescendants = true) { if (state != null) stateDescription = state },
            Arrangement.spacedBy(Tokens.Espacio.e4),
        ) {
            when {
                done -> IconoArcilla(R.drawable.arcilla_ok, lado = chip)
                waiting -> Box(Modifier.size(chip).hueco(CircleShape, Tokens.Volumen.ficha), Alignment.Center) {
                    Text("$number", color = Mirror.colores.tintaSuave, style = Mirror.boton)
                }
                else -> Box(Modifier.size(chip).arcilla(Mirror.colores.pc, Tokens.Volumen.ficha, CircleShape), Alignment.Center) {
                    Text("$number", color = Tokens.sobreColor, style = Mirror.boton)
                }
            }
            // El lector de pantalla se salta los tres puntos del menú de Android, o los llama de otra manera.
            val spoken = step.replace(MENU, stringResource(R.string.tres_puntos))
            Text(
                withMenu(step), Modifier.weight(1f).align(Alignment.CenterVertically).semantics { if (spoken != step) contentDescription = spoken },
                if (done || waiting) Mirror.colores.tintaSuave else Mirror.colores.tinta, style = Mirror.cuerpo,
            )
        }
    }
}

/** Los tres puntos con los que Android abre un menú. Entre palabras son tres motas: aquí se ven como lo que hay que buscar. */
private const val MENU = "⋮"

private fun withMenu(step: String) = buildAnnotatedString {
    append(step)
    val at = step.indexOf(MENU)
    if (at >= 0) addStyle(SpanStyle(fontSize = 1.25.em, fontWeight = FontWeight.Black, letterSpacing = 0.08.em, baselineShift = BaselineShift(-0.1f)), at, at + MENU.length)
}

/** Lo que sigue más abajo se desvanece, en vez de cortarse contra lo que queda fijo debajo. */
private fun Modifier.fadeBelow(scroll: ScrollState): Modifier = edgeToEdge(
    Modifier.graphicsLayer {
        compositingStrategy = if (scroll.canScrollForward) CompositingStrategy.Offscreen else CompositingStrategy.Auto
    }.drawWithContent {
        drawContent()
        if (scroll.canScrollForward) {
            drawRect(Brush.verticalGradient(listOf(Color.Black, Color.Transparent), size.height - Tokens.Espacio.e6.toPx(), size.height), blendMode = BlendMode.DstIn)
        }
    },
)

/** Aplica [clipping], que recorta lo que se sale de su sitio, de borde a borde de la pantalla: la escena y las sombras pasan de los márgenes. */
internal fun Modifier.edgeToEdge(clipping: Modifier): Modifier = layout { content, limits ->
    val edge = EDGE.roundToPx()
    val placed = content.measure(limits.offset(horizontal = 2 * edge))
    layout(placed.width - 2 * edge, placed.height) { placed.place(-edge, 0) }
}.then(clipping).padding(horizontal = EDGE)

/** Deja libre la barra de navegación. Dentro de lo que se desplaza, para que pase por debajo de ella. */
@Composable
internal fun Modifier.clearOfNavigation(): Modifier = windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom))

/** Dentro de [SceneAndFacts]: la escena va al lado de los datos y no encima. */
internal val LocalBeside = staticCompositionLocalOf { false }

/**
 * La escena y lo que se dice de ella. La escena ocupa lo que dejen los datos, de borde a borde de la
 * pantalla, y si no cabe todo (letra grande, pantalla baja) se desplaza. En horizontal van una junto a otros.
 * [smallestScene]: lo que nunca baja, salvo que pase de [sceneShare] de lo que se ve de una vez. [pinned]: lo que no se
 * desplaza y queda siempre a la vista, debajo de los datos.
 */
@Composable
internal fun SceneAndFacts(
    modifier: Modifier = Modifier,
    smallestScene: Dp = 200.dp,
    sceneShare: Float = 1f,
    pinned: (@Composable () -> Unit)? = null,
    scene: @Composable (Modifier) -> Unit,
    facts: @Composable ColumnScope.() -> Unit,
) {
    val scroll = rememberScrollState()
    // Quien toca la barra de navegación es lo de más abajo.
    val scrolled = if (pinned == null) Modifier else Modifier.consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)).fadeBelow(scroll)
    BoxWithConstraints(modifier.fillMaxSize()) {
        if (maxWidth > maxHeight && maxWidth >= 480.dp) CompositionLocalProvider(LocalBeside provides true) {
            Row(Modifier.fillMaxSize(), Arrangement.spacedBy(Tokens.Espacio.e6), Alignment.CenterVertically) {
                scene(Modifier.weight(1f).fillMaxHeight().clearOfNavigation().padding(vertical = Tokens.Espacio.e3))
                Column(Modifier.weight(1f).widthIn(max = 480.dp)) {
                    Column(
                        // Abajo, lo que ocupa la sombra de un botón: lo que se desplaza va recortado.
                        Modifier.weight(1f, fill = false).then(scrolled).verticalScroll(scroll)
                            .clearOfNavigation().padding(top = Tokens.Espacio.e4, bottom = Tokens.Espacio.e5),
                        content = facts,
                    )
                    if (pinned != null) Box(Modifier.clearOfNavigation()) { pinned() }
                }
            }
        } else Column {
            Layout(
                contents = listOf(
                    { scene(Modifier.fillMaxSize()) },
                    { Column(Modifier.widthIn(max = 480.dp).fillMaxWidth().clearOfNavigation().padding(bottom = Tokens.Espacio.e4), content = facts) },
                ),
                modifier = Modifier.weight(1f).fillMaxWidth().then(scrolled).verticalScroll(scroll),
            ) { (scenes, texts), limits ->
                val below = texts.map { it.measure(Constraints(maxWidth = limits.maxWidth)) }
                val belowHeight = below.sumOf { it.height }
                // Lo mínimo que se le pide es lo que se ve de una vez.
                val viewport = limits.minHeight
                val sceneHeight = maxOf(viewport - belowHeight, minOf(smallestScene.roundToPx(), (viewport * sceneShare).toInt()))
                val edge = EDGE.roundToPx()
                val above = scenes.map { it.measure(Constraints.fixed(limits.maxWidth + 2 * edge, sceneHeight)) }
                layout(limits.maxWidth, sceneHeight + belowHeight) {
                    above.forEach { it.place(-edge, 0) }
                    below.forEach { it.place((limits.maxWidth - it.width) / 2, sceneHeight) }
                }
            }
            if (pinned != null) Box(Modifier.align(Alignment.CenterHorizontally).widthIn(max = 480.dp).clearOfNavigation()) { pinned() }
        }
    }
}
