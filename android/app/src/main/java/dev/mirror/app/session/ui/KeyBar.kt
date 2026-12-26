package dev.mirror.app.session.ui

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.session.Keys
import dev.mirror.app.session.Latch
import dev.mirror.app.session.ModifierKey
import dev.mirror.app.ui.componentes.hundir
import dev.mirror.app.ui.componentes.sinPartir
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla

private enum class Page { KEYS, FUNCTIONS, SHORTCUTS }

/** Una tecla de la barra: con texto o con dibujo. */
private class Cap(
    @param:StringRes val name: Int,
    @param:DrawableRes val icon: Int? = null,
    val code: Int = 0,
    val latch: ModifierKey? = null,
    val opens: Page? = null,
    val argument: Int = 0,
)

private val back = Cap(R.string.barra_volver, opens = Page.KEYS)

private val keys = listOf(
    Cap(R.string.tecla_esc, code = Keys.ESC),
    Cap(R.string.tecla_tab, code = Keys.TAB),
    Cap(R.string.tecla_ctrl, latch = ModifierKey.CTRL),
    Cap(R.string.tecla_alt, latch = ModifierKey.ALT),
    Cap(R.string.tecla_win, latch = ModifierKey.WIN),
    Cap(R.string.tecla_mayus, latch = ModifierKey.SHIFT),
    Cap(R.string.tecla_supr, code = Keys.DELETE),
    Cap(R.string.tecla_izquierda, R.drawable.ic_sesion_izquierda, Keys.LEFT),
    Cap(R.string.tecla_arriba, R.drawable.ic_sesion_arriba, Keys.UP),
    Cap(R.string.tecla_abajo, R.drawable.ic_sesion_abajo, Keys.DOWN),
    Cap(R.string.tecla_derecha, R.drawable.ic_sesion_derecha, Keys.RIGHT),
    Cap(R.string.barra_funciones, opens = Page.FUNCTIONS),
    Cap(R.string.barra_atajos, opens = Page.SHORTCUTS),
    Cap(R.string.barra_teclado, R.drawable.ic_sesion_teclado),
)

private val functions = Keys.functions.mapIndexed { i, code -> Cap(R.string.tecla_f, code = code, argument = i + 1) } + listOf(
    Cap(R.string.tecla_inicio, code = Keys.HOME),
    Cap(R.string.tecla_fin, code = Keys.END),
    Cap(R.string.tecla_re_pag, code = Keys.PAGE_UP),
    Cap(R.string.tecla_av_pag, code = Keys.PAGE_DOWN),
    back,
)

/** Las teclas que no tiene el teclado del celular: fichas de poco volumen, porque durante la sesión nada debe destacar. */
@Composable
internal fun KeyBar(latches: Map<ModifierKey, Latch>, actions: SessionActions, modifier: Modifier = Modifier) {
    var page by remember { mutableStateOf(Page.KEYS) }
    BoxWithConstraints(modifier.fillMaxWidth().padding(horizontal = 2.dp)) {
        if (page == Page.SHORTCUTS) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Key(back, null, Modifier.width(64.dp), {}, { page = Page.KEYS })
                Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                    for (shortcut in Shortcut.entries) ShortcutKey(stringResource(shortcut.label)) { actions.run(shortcut) }
                }
            }
            return@BoxWithConstraints
        }
        val caps = if (page == Page.KEYS) keys else functions
        val perRow = (maxWidth / 48.dp).toInt().coerceAtLeast(1)
        val rows = (caps.size + perRow - 1) / perRow
        Column {
            for (row in caps.chunked((caps.size + rows - 1) / rows)) {
                Row(Modifier.fillMaxWidth()) {
                    for (cap in row) {
                        // Lo que se dejó puesto en la otra página se recuerda en la tecla que lleva a ella.
                        val latch = if (cap === back && latches.isNotEmpty()) Latch.ONCE else latches[cap.latch]
                        Key(
                            cap, latch, Modifier.weight(1f),
                            onDown = {
                                when {
                                    cap.latch != null -> actions.latch(cap.latch)
                                    cap.code != 0 -> actions.keyDown(cap.code)
                                }
                            },
                            onUp = {
                                when {
                                    cap.code != 0 -> actions.keyUp(cap.code)
                                    cap.opens != null -> page = cap.opens
                                    cap.latch == null -> actions.toggleSoftKeyboard()
                                }
                            },
                        )
                    }
                }
            }
        }
    }
}

/** Avisa al apretar y al soltar, como una tecla de verdad: mantenerla la repite. */
@Composable
private fun Key(cap: Cap, latch: Latch?, modifier: Modifier, onDown: () -> Unit, onUp: () -> Unit) {
    val down by rememberUpdatedState(onDown)
    val up by rememberUpdatedState(onUp)
    var pressed by remember { mutableStateOf(false) }
    val name = if (cap.argument != 0) stringResource(cap.name, cap.argument) else stringResource(cap.name)
    val latched = latch?.let { stringResource(if (it == Latch.LOCKED) R.string.tecla_fija else R.string.tecla_una_vez) }
    val colors = Mirror.colores
    Box(
        modifier
            .height(48.dp)
            .pointerInput(cap) {
                awaitEachGesture {
                    awaitFirstDown()
                    // La pareja de esta pulsación: con otro dedo se puede cambiar de página, y
                    // entonces esta tecla ya sería otra.
                    val release = up
                    pressed = true
                    down()
                    try {
                        do {
                            val event = awaitPointerEvent()
                            event.changes.forEach { it.consume() }
                        } while (event.changes.any { it.pressed })
                    } finally {
                        // También si la barra desaparece con el dedo puesto.
                        pressed = false
                        release()
                    }
                }
            }
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = name
                if (latched != null) stateDescription = latched
                onClick {
                    down()
                    up()
                    true
                }
            }
            // Para una vez, el contorno; fija, de otro color, hundida y con una marca: no depende solo del color.
            .ficha(if (latch == Latch.LOCKED) colors.pc else colors.crema, pressed || latch == Latch.LOCKED)
            .then(if (latch == Latch.ONCE) Modifier.border(2.5.dp, colors.pc, KEY_SHAPE) else Modifier),
        contentAlignment = Alignment.Center,
    ) {
        val ink = Tokens.sobreColor
        if (cap.icon != null) {
            Icon(painterResource(cap.icon), null, Modifier.size(22.dp), ink)
        } else {
            // Una tecla no crece: con letra grande el texto crece solo hasta donde cabe, y una palabra larga encoge.
            val style = Mirror.nota.copy(fontSize = with(LocalDensity.current) { Mirror.nota.fontSize.toDp().coerceAtMost(16.dp).toSp() })
            Text(name, Modifier.padding(horizontal = 2.dp).sinPartir(name, style), ink, style = style, maxLines = 1, softWrap = false)
        }
        if (latch == Latch.LOCKED) {
            Box(Modifier.align(Alignment.BottomCenter).padding(bottom = 5.dp).size(16.dp, 3.dp).background(ink, RoundedCornerShape(2.dp)))
        }
    }
}

/** Un atajo se elige entre varios que se desplazan: vale al soltar, no al apretar. */
@Composable
private fun ShortcutKey(name: String, onClick: () -> Unit) {
    val touch = remember { MutableInteractionSource() }
    val pressed by touch.collectIsPressedAsState()
    Box(
        Modifier.clickable(touch, indication = null, role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp).ficha(Mirror.colores.crema, pressed).padding(horizontal = Tokens.Espacio.e3),
        Alignment.Center,
    ) { Text(name, color = Tokens.sobreColor, style = Mirror.nota, maxLines = 1) }
}

private val KEY_SHAPE = RoundedCornerShape(12.dp)

/** Una ficha de poco volumen, con aire alrededor para su sombra. Hundida o no, sin término medio: detrás va el video. */
@Composable
internal fun Modifier.ficha(color: Color, sunk: Boolean): Modifier {
    val depth = { if (sunk) 1f else 0f }
    return padding(horizontal = 2.5.dp, vertical = 3.5.dp).hundir(depth).arcilla(color, 2.5.dp, KEY_SHAPE, depth)
}
