package dev.mirror.app.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.mirror.app.R
import dev.mirror.app.ui.componentes.BotonIcono
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla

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

/** Instrucciones para hacer en orden, cada una con su número en una ficha. */
@Composable
internal fun Steps(steps: List<String>) {
    // Crece con la letra, hasta donde deja sitio al texto.
    val chip = with(LocalDensity.current) { 34.sp.toDp() }.coerceIn(34.dp, 52.dp)
    steps.forEachIndexed { index, step ->
        Row(
            Modifier.fillMaxWidth().padding(vertical = Tokens.Espacio.e3).semantics(mergeDescendants = true) {},
            Arrangement.spacedBy(Tokens.Espacio.e4),
        ) {
            Box(Modifier.size(chip).arcilla(Mirror.colores.pc, Tokens.Volumen.ficha, CircleShape), Alignment.Center) {
                Text("${index + 1}", color = Tokens.sobreColor, style = Mirror.boton)
            }
            Text(step, Modifier.weight(1f).align(Alignment.CenterVertically), Mirror.colores.tinta, style = Mirror.cuerpo)
        }
    }
}

/** Deja libre la barra de navegación. Dentro de lo que se desplaza, para que pase por debajo de ella. */
@Composable
internal fun Modifier.clearOfNavigation(): Modifier = windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom))

/** Dentro de [SceneAndFacts]: la escena va al lado de los datos y no encima. */
internal val LocalBeside = staticCompositionLocalOf { false }

/**
 * La escena y lo que se dice de ella. La escena ocupa lo que dejen los datos, de borde a borde de la
 * pantalla, y si no cabe todo (letra grande, pantalla baja) se desplaza. En horizontal van una junto a otros.
 */
@Composable
internal fun SceneAndFacts(
    modifier: Modifier = Modifier,
    smallestScene: Dp = 200.dp,
    scene: @Composable (Modifier) -> Unit,
    facts: @Composable ColumnScope.() -> Unit,
) {
    BoxWithConstraints(modifier.fillMaxSize()) {
        if (maxWidth > maxHeight && maxWidth >= 480.dp) CompositionLocalProvider(LocalBeside provides true) {
            Row(Modifier.fillMaxSize(), Arrangement.spacedBy(Tokens.Espacio.e6), Alignment.CenterVertically) {
                scene(Modifier.weight(1f).fillMaxHeight().clearOfNavigation().padding(vertical = Tokens.Espacio.e3))
                Column(
                    // Abajo, lo que ocupa la sombra de un botón: lo que se desplaza va recortado.
                    Modifier.weight(1f).widthIn(max = 480.dp).verticalScroll(rememberScrollState())
                        .clearOfNavigation().padding(top = Tokens.Espacio.e4, bottom = Tokens.Espacio.e5),
                    content = facts,
                )
            }
        } else {
            val viewport = constraints.maxHeight
            Layout(
                contents = listOf(
                    { scene(Modifier.fillMaxSize()) },
                    { Column(Modifier.widthIn(max = 480.dp).fillMaxWidth().clearOfNavigation().padding(bottom = Tokens.Espacio.e4), content = facts) },
                ),
                modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
            ) { (scenes, texts), limits ->
                val below = texts.map { it.measure(Constraints(maxWidth = limits.maxWidth)) }
                val belowHeight = below.sumOf { it.height }
                val sceneHeight = maxOf(viewport - belowHeight, smallestScene.roundToPx())
                val edge = EDGE.roundToPx()
                val above = scenes.map { it.measure(Constraints.fixed(limits.maxWidth + 2 * edge, sceneHeight)) }
                layout(limits.maxWidth, sceneHeight + belowHeight) {
                    above.forEach { it.place(-edge, 0) }
                    below.forEach { it.place((limits.maxWidth - it.width) / 2, sceneHeight) }
                }
            }
        }
    }
}
