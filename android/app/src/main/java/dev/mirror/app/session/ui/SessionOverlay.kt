package dev.mirror.app.session.ui

import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBarsIgnoringVisibility
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.WindowInsetsSides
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.mirror.app.R
import dev.mirror.app.core.LinkStats
import dev.mirror.app.core.PowerAction
import dev.mirror.app.session.Phase
import dev.mirror.app.session.SessionState
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.MirrorTema
import dev.mirror.app.ui.theme.Tokens
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

private val appear = fadeIn(tween(Tokens.Movimiento.APARECER_MS))
private val vanish = fadeOut(tween(Tokens.Movimiento.APARECER_MS))

/** Lo que ocupan abajo el teclado del celular o el gesto de ir al inicio, que si no pulsaría teclas. */
private val below: WindowInsets
    @OptIn(ExperimentalLayoutApi::class)
    @Composable
    get() = WindowInsets.ime.union(WindowInsets.navigationBarsIgnoringVisibility.only(WindowInsetsSides.Bottom))

/**
 * La barra de teclas. Va en una vista de su tamaño, debajo de [SessionOverlay]: con un dedo en una tecla, Android le da los
 * demás a la misma vista si también están sobre ella, y son para el PC. Así se puede apretar Ctrl y tocar a la vez.
 */
@Composable
internal fun SessionBar(ui: SessionUi, actions: SessionActions) = MirrorTema {
    // Antes de que haga falta: si no, el primer cuadro saldría sin contar con ellos.
    val bottom = below
    if (!ui.bar) return@MirrorTema
    val latches by ui.modifiers.collectAsStateWithLifecycle()
    DisposableEffect(Unit) { onDispose { actions.covered(null) } }
    Box(
        Modifier.fillMaxWidth()
            .onGloballyPositioned { actions.covered(it.positionInWindow().y.roundToInt()) }
            .background(Mirror.colores.hoja)
            // Un toque entre dos teclas no es para el PC.
            .solid()
            .windowInsetsPadding(bottom)
            .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal)),
    ) { KeyBar(latches, actions) }
}

/** Todo lo demás que se dibuja sobre la imagen del PC. Donde no hay nada, los toques pasan a ella. */
@Composable
internal fun SessionOverlay(ui: SessionUi, actions: SessionActions) = MirrorTema {
    val state by ui.session.collectAsStateWithLifecycle()
    val settings by ui.settings.collectAsStateWithLifecycle()
    val safe = Modifier.windowInsetsPadding(WindowInsets.displayCutout)

    Box(Modifier.fillMaxSize()) {
        if (settings.showStats && state.phase == Phase.LIVE) Stats(state.stats, safe.align(Alignment.TopStart))
        if (state.live) Notices(state, ui, actions, safe.align(Alignment.TopCenter))

        // Mientras se desvanecen ya no estorban: el primer toque tras volver es para el PC.
        fun whole(blocking: Boolean) = if (blocking) Modifier.solid() else Modifier
        val cut = state.phase == Phase.INTERRUPTED && state.picture
        AnimatedVisibility(cut, enter = appear, exit = vanish) {
            Box(whole(cut).fillMaxSize().background(Color.Black.copy(alpha = 0.55f)), Alignment.Center) {
                BrokenCard({ if (cut) actions.leave() }, safe)
            }
        }

        if (state.live) {
            // El menú abierto la tapa casi entera: la rendija que quedaría a la vista parecería una pieza cortada.
            Box(Modifier.windowInsetsPadding(below).graphicsLayer { alpha = if (ui.menu) 0f else 1f }) {
                EdgeTab(ui.tab, actions::openMenu, actions::moveTab, safe)
            }
            EdgeMenu(ui.menu, ui.tab.left, state, settings, ui.volume, actions, { ui.menu = false }, safe)
        }

        val scene = sceneFor(state)
        // Al desvanecerse sigue mostrando lo último, no un hueco.
        val shown = remember { mutableStateOf(searching) }
        if (scene != null) shown.value = scene
        AnimatedVisibility(scene != null, enter = appear, exit = sceneExit()) {
            ScenePage(
                ui.pcName, shown.value, { if (scene != null) actions.retry() }, { if (scene != null) actions.leave() },
                whole(scene != null),
            )
        }
    }
}

/** Las figuras, mientras no haya imagen que mostrar. */
@Composable
private fun sceneFor(state: SessionState): Scene? {
    val slow = remember(state.phase) { mutableStateOf(false) }
    LaunchedEffect(slow) {
        delay(PATIENCE_MS)
        slow.value = true
    }
    return when (state.phase) {
        Phase.SEARCHING -> searching
        Phase.PREPARING -> preparing(state.path?.kind).takeIf { !state.returning || slow.value }
        Phase.LIVE -> null
        Phase.INTERRUPTED -> broken.takeIf { !state.picture }
        Phase.ENDED -> state.ending?.let(::scene)
    }
}

private const val PATIENCE_MS = 700L
private const val NOTICE_MS = 5_000L

/** Lo que pasa en el PC y no se nota en la imagen, y avisos de la app. Se van solos. */
@Composable
private fun Notices(state: SessionState, ui: SessionUi, actions: SessionActions, modifier: Modifier) {
    val desktop = state.desktop
    val text = when {
        !desktop.userSession -> R.string.aviso_inicio
        desktop.locked -> R.string.aviso_bloqueado
        desktop.secure -> R.string.aviso_administrador
        else -> null
    }
    var fresh by remember { mutableStateOf(false) }
    LaunchedEffect(text) {
        fresh = text != null
        delay(NOTICE_MS)
        fresh = false
    }
    LaunchedEffect(ui.hint) {
        if (ui.hint == null) return@LaunchedEffect
        delay(NOTICE_MS)
        ui.hint = null
    }
    Column(modifier.padding(Tokens.Espacio.e2), Arrangement.spacedBy(Tokens.Espacio.e2), Alignment.CenterHorizontally) {
        Countdown(state.countdown, actions)
        if (text != null && fresh) {
            Notice(stringResource(text), if (text == R.string.aviso_administrador) R.drawable.arcilla_permisos else R.drawable.arcilla_bloquear) {
                // Para entrar en un PC bloqueado hay que escribir.
                if (text != R.string.aviso_administrador && !ui.bar) {
                    Accion(stringResource(R.string.menu_teclado), actions::toggleKeyboard)
                }
            }
        }
        ui.hint?.let { Notice(stringResource(it)) }
    }
}

/** Bloquear, apagar y demás dan unos segundos para arrepentirse. El PC los cuenta de uno en uno. */
@Composable
private fun Countdown(countdown: Pair<PowerAction, Int>?, actions: SessionActions) {
    val counting = remember(countdown) { mutableStateOf(countdown != null) }
    LaunchedEffect(counting) {
        // Tras el último segundo no llega nada más.
        delay(2_500)
        counting.value = false
    }
    if (countdown == null || !counting.value) return
    val (action, seconds) = countdown
    val (text, icon) = when (action) {
        PowerAction.LOCK -> R.string.cuenta_bloquear to R.drawable.arcilla_bloquear
        PowerAction.SHUTDOWN -> R.string.cuenta_apagar to R.drawable.arcilla_apagar
        PowerAction.RESTART -> R.string.cuenta_reiniciar to R.drawable.arcilla_reiniciar
        PowerAction.SUSPEND -> R.string.cuenta_suspender to null
    }
    Notice(stringResource(text, seconds), icon) { Accion(stringResource(R.string.cancelar), actions::cancelPower) }
}

/** El botón va al lado del texto o, si no caben los dos, debajo. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Notice(text: String, @DrawableRes icon: Int? = null, action: @Composable () -> Unit = {}) {
    FlowRow(
        Modifier.widthIn(max = 420.dp).background(Mirror.colores.hoja, RoundedCornerShape(Tokens.Radio.fila))
            .padding(horizontal = Tokens.Espacio.e4).semantics { liveRegion = LiveRegionMode.Polite },
        Arrangement.spacedBy(Tokens.Espacio.e2), itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Espacio.e2), verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) IconoArcilla(icon, lado = 32.dp)
            Text(text, Modifier.padding(vertical = Tokens.Espacio.e3), Mirror.colores.tinta, style = Mirror.nota)
        }
        action()
    }
}

@Composable
private fun Stats(stats: LinkStats?, modifier: Modifier) {
    if (stats == null) return
    val lines = listOf(
        stringResource(R.string.datos_cuadros, stats.fps.roundToInt()),
        stringResource(R.string.datos_retraso, stats.totalUs / 1000),
        stringResource(R.string.datos_red, stats.rttUs / 1000),
        stringResource(R.string.datos_tasa, stats.receivedBps / 1e6f),
        stringResource(R.string.datos_perdida, stats.lossPct),
    )
    Column(
        modifier.padding(Tokens.Espacio.e2).background(Color.Black.copy(alpha = 0.6f), RoundedCornerShape(Tokens.Radio.ficha))
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) { for (line in lines) Text(line, color = Tokens.oscuro.tinta, style = Mirror.nota) }
}
