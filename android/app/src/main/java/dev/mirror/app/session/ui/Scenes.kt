package dev.mirror.app.session.ui

import android.os.SystemClock
import androidx.annotation.StringRes
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsIgnoringVisibility
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.core.Link
import dev.mirror.app.core.PathKind
import dev.mirror.app.session.Ending
import dev.mirror.app.session.screen.Entrance
import dev.mirror.app.ui.SceneAndFacts
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.sinPartir
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.escena.EscenaEstado
import dev.mirror.app.ui.escena.Escenario
import dev.mirror.app.ui.escena.Wish
import dev.mirror.app.ui.escena.rememberEscenaEstado
import dev.mirror.app.ui.home.MAIN_ACTION
import dev.mirror.app.ui.home.SECONDARY_ACTIONS
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.pared
import kotlinx.coroutines.delay

/** Lo que cuentan las figuras, el cable que las une y lo que se puede hacer. */
internal data class Scene(
    val pc: Cara,
    val phone: Cara,
    val link: Link,
    @param:StringRes val text: Int,
    /** Texto del botón para volver a intentarlo; null si no serviría. */
    @param:StringRes val retry: Int? = null,
)

internal val searching =
    Scene(Cara.DESPIERTO, Cara.DESPIERTO, Link.SEARCHING, R.string.sesion_buscando)

internal fun preparing(path: PathKind?) = Scene(
    Cara.FELIZ, Cara.FELIZ,
    when (path) {
        PathKind.LOCAL -> Link.HOME
        PathKind.RELAY -> Link.RELAY
        PathKind.DIRECT, null -> Link.DIRECT
    },
    R.string.sesion_preparando,
)

internal val broken =
    Scene(Cara.AUSENTE, Cara.PREOCUPADO, Link.BROKEN, R.string.sesion_cortada)

internal fun scene(ending: Ending): Scene {
    fun end(pc: Cara, text: Int, retry: Int? = R.string.sesion_reintentar) =
        Scene(pc, Cara.DESPIERTO, Link.NONE, text, retry)
    return when (ending) {
        Ending.NO_ANSWER -> end(Cara.AUSENTE, R.string.fin_sin_respuesta)
        Ending.LOST -> end(Cara.AUSENTE, R.string.fin_perdida)
        Ending.CLOSED -> end(Cara.DESPIERTO, R.string.fin_cerrada, R.string.sesion_entrar_otra_vez)
        Ending.REJECTED -> end(Cara.PREOCUPADO, R.string.fin_rechazada)
        Ending.FORGOTTEN -> end(Cara.AUSENTE, R.string.fin_olvidado, null)
        Ending.TAKEN -> end(Cara.FELIZ, R.string.fin_otro, R.string.sesion_entrar_aqui)
        Ending.NO_VIDEO -> end(Cara.PREOCUPADO, R.string.fin_sin_imagen)
        Ending.SCREEN_OFF -> end(Cara.PREOCUPADO, R.string.fin_pantalla_apagada)
        Ending.CANNOT_SHOW -> end(Cara.PREOCUPADO, R.string.fin_no_puede, null)
        Ending.SHUTDOWN -> end(Cara.DORMIDO, R.string.fin_apagado)
        Ending.RESTART -> end(Cara.DESPERTANDO, R.string.fin_reinicio)
        Ending.SUSPEND -> end(Cara.DORMIDO, R.string.fin_suspendido)
    }
}

/**
 * Los toques no pasan a lo que hay debajo. Basta con escucharlos: consumirlos cancelaría la
 * pulsación de los botones de encima en cuanto el dedo temblara.
 */
internal fun Modifier.solid() = pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } }

/** El paso de la escena a la imagen; null donde no hay imagen que esperar. */
internal val LocalEntrance = staticCompositionLocalOf<Entrance?> { null }

/** Cómo se va la escena. Si la imagen sale de ella, cuando ya ha llegado a su sitio. */
@Composable
internal fun sceneExit(): ExitTransition =
    if (LocalEntrance.current?.open == true) fadeOut(tween(LAST_MS, Entrance.ENTER_MS - LAST_MS)) else fadeOut(tween(Tokens.Movimiento.APARECER_MS))

private const val LAST_MS = 70

/**
 * Abre en la pantalla de arcilla la ventana por la que se ve el video, que está detrás de todo, mientras lo
 * demás se oscurece. Fuera de la ventana no se transparenta nada: el video es algo mayor que ella.
 */
private fun Modifier.opened(entrance: Entrance) = graphicsLayer {
    // En su propia capa: si no, la ventana atravesaría también lo que hay entre la escena y el video.
    if (entrance.open) compositingStrategy = CompositingStrategy.Offscreen
}.drawWithContent {
    drawContent()
    if (entrance.open) {
        val window = entrance.window
        drawRect(Color.Black, alpha = entrance.dusk)
        drawRoundRect(
            Color.Black, window.topLeft, window.size, CornerRadius(entrance.windowRadius),
            alpha = entrance.clarity, blendMode = BlendMode.DstOut,
        )
    }
}

/**
 * Sin imagen del PC, las figuras a toda pantalla. Son las del inicio, en el mismo sitio: al entrar la
 * escena sigue, no se abre otra.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ScenePage(name: String, scene: Scene, onRetry: () -> Unit, onLeave: () -> Unit, modifier: Modifier) {
    val entrance = LocalEntrance.current
    Box(modifier.fillMaxSize().then(if (entrance == null) Modifier else Modifier.opened(entrance)).pared()) {
        Screen(
            stringResource(R.string.app_name), onBack = null,
            // Como si las barras del sistema siguieran a la vista: en el inicio lo están.
            Modifier.windowInsetsPadding(WindowInsets.systemBarsIgnoringVisibility),
            trailing = { Box(Modifier.size(48.dp)) },
        ) {
            SceneAndFacts(scene = { Figures(scene, entrance, it) }) {
                Text(name, Modifier.sinPartir(name, Mirror.titulo).semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo)
                Text(
                    stringResource(scene.text),
                    Modifier.padding(top = Tokens.Espacio.e1).semantics { liveRegion = LiveRegionMode.Polite },
                    Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                )
                // El sitio de cada botón se guarda aunque no lo haya: la escena no salta al cambiar de estado.
                Box(Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4).heightIn(min = MAIN_ACTION)) {
                    if (scene.retry != null) BotonPrincipal(stringResource(scene.retry), onRetry, Modifier.fillMaxWidth())
                }
                Box(Modifier.padding(top = Tokens.Espacio.e2).heightIn(min = SECONDARY_ACTIONS)) {
                    Accion(stringResource(R.string.sesion_salir), onLeave, Modifier.offset(x = -Tokens.Espacio.e3))
                }
            }
        }
    }
}

@Composable
private fun Figures(scene: Scene, entrance: Entrance?, modifier: Modifier) {
    val state = rememberEscenaEstado()
    // Sin movimiento la imagen no crece: aparece en su sitio.
    if (entrance != null && LocalMovimiento.current) {
        DisposableEffect(state, entrance) {
            state.guia = object : EscenaEstado.Guia {
                override fun pantalla(sitio: Rect, radio: Float) = entrance.clayAt(sitio, radio, SystemClock.uptimeMillis() * 1_000_000)
                override fun lleva(ahora: Long): Rect? {
                    entrance.step(ahora)
                    return entrance.window.takeIf { entrance.open }
                }
            }
            onDispose {
                state.guia = null
                entrance.clayGone()
            }
        }
        // Con la imagen, la escena va con ella; si se fue antes de llegar, las figuras vuelven a su sitio.
        LaunchedEffect(entrance.open) { if (entrance.open) state.despierta() else state.vuelve() }
    }
    // En el inicio el cable ya podía estar puesto: no se quita para volver a ponerlo un instante después.
    val before = remember { Escenario.contado }
    var patient by remember { mutableStateOf(true) }
    LaunchedEffect(scene) {
        if (scene === searching) delay(STILL_MS)
        patient = false
    }
    val seen = before.takeIf { patient && scene === searching } ?: Wish(scene.pc, scene.phone, scene.link, locked = false)
    // Que esté bloqueado no cambia por conectarse.
    val locked = before?.locked == true && (scene.text == R.string.sesion_buscando || scene.text == R.string.sesion_preparando)
    Escena(seen.pc, seen.phone, seen.link, modifier, locked, state)
}

/** Lo que se tarda en dudar de lo que se sabía en el inicio. */
private const val STILL_MS = 1500L

/** Un corte: la última imagen sigue detrás, atenuada, y esto dice qué pasa. */
@Composable
internal fun BrokenCard(onLeave: () -> Unit, modifier: Modifier = Modifier) {
    Column(
        modifier.padding(Tokens.Espacio.e4).background(Mirror.colores.hoja, RoundedCornerShape(Tokens.Radio.hoja))
            .padding(horizontal = Tokens.Espacio.e5, vertical = Tokens.Espacio.e4),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        // Empieza unida, para que se vea saltar el enchufe.
        var cut by remember { mutableStateOf(false) }
        LaunchedEffect(Unit) { cut = true }
        val scene = if (cut) broken else Scene(Cara.DESPIERTO, Cara.DESPIERTO, Link.HOME, broken.text)
        Escena(scene.pc, scene.phone, scene.link, Modifier.size(250.dp, 100.dp))
        Text(
            stringResource(broken.text), Modifier.padding(top = Tokens.Espacio.e3).semantics { liveRegion = LiveRegionMode.Polite },
            Mirror.colores.tinta, textAlign = TextAlign.Center, style = Mirror.accion,
        )
        Accion(stringResource(R.string.sesion_salir), onLeave)
    }
}
