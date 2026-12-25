package dev.mirror.app.session.ui

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.withSaveLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.PointerMode
import dev.mirror.app.core.Quality
import dev.mirror.app.session.SessionState
import dev.mirror.app.session.Volume
import dev.mirror.app.ui.componentes.ConControl
import dev.mirror.app.ui.componentes.Figura
import dev.mirror.app.ui.componentes.FilaDeAcciones
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.componentes.Interruptor
import dev.mirror.app.ui.componentes.Selector
import dev.mirror.app.ui.componentes.foco
import dev.mirror.app.ui.componentes.hundir
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.arcilla
import dev.mirror.app.ui.theme.hueco
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * La pestaña: lo único que queda de la app durante la sesión. Se toca para abrir el menú y se
 * arrastra para llevarla a otra altura o al otro borde.
 */
@Composable
internal fun EdgeTab(place: TabPlace, onOpen: () -> Unit, onMove: (TabPlace) -> Unit, modifier: Modifier = Modifier) {
    BoxWithConstraints(modifier.fillMaxSize()) {
        val upright = maxHeight > maxWidth
        val width = constraints.maxWidth.toFloat()
        val room = constraints.maxHeight.toFloat()
        val current by rememberUpdatedState(place)
        val open by rememberUpdatedState(onOpen)
        val move by rememberUpdatedState(onMove)
        var dragX by remember { mutableFloatStateOf(0f) }
        var dragY by remember { mutableFloatStateOf(0f) }
        val height = if (upright) place.upright else place.sideways
        val label = stringResource(R.string.menu_abrir)
        Box(
            Modifier
                .align(if (place.left) Alignment.TopStart else Alignment.TopEnd)
                .offset { IntOffset(dragX.roundToInt(), (height * (room - TAB_HEIGHT.toPx()) + dragY).roundToInt()) }
                .size(TAB_WIDTH, TAB_HEIGHT)
                .pointerInput(upright, width, room) {
                    awaitEachGesture {
                        val down = awaitFirstDown()
                        down.consume()
                        var moving = false
                        while (true) {
                            val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                            if (!change.pressed) {
                                if (!moving) open()
                                break
                            }
                            val step = change.positionChange()
                            dragX += step.x
                            dragY += step.y
                            if (!moving && abs(dragX) < viewConfiguration.touchSlop && abs(dragY) < viewConfiguration.touchSlop) continue
                            moving = true
                            change.consume()
                        }
                        if (moving) {
                            val from = if (current.left) 0f else width
                            val left = from + dragX < width / 2
                            val at = ((if (upright) current.upright else current.sideways) + dragY / (room - TAB_HEIGHT.toPx())).coerceIn(0f, 1f)
                            move(if (upright) current.copy(left = left, upright = at) else current.copy(left = left, sideways = at))
                        }
                        dragX = 0f
                        dragY = 0f
                    }
                }
                .semantics {
                    role = Role.Button
                    contentDescription = label
                    onClick {
                        open()
                        true
                    }
                },
            contentAlignment = if (place.left) Alignment.CenterStart else Alignment.CenterEnd,
        ) {
            Tab(place.left) { dragX != 0f }
        }
    }
}

private val TAB_WIDTH = 48.dp
private val TAB_HEIGHT = 64.dp

/**
 * Una pieza de arcilla crema que asoma por el borde: clara y con sombra, se distingue sobre cualquier
 * imagen. [loose]: la están llevando a otro sitio, y se ve entera.
 */
@Composable
private fun Tab(left: Boolean, loose: () -> Boolean) {
    Box(
        Modifier.size(TAB_SHOWN, 58.dp).drawWithContent {
            // El borde no siempre es el final de la pantalla: puede estar el hueco de la cámara.
            if (loose()) drawContent()
            else clipRect(if (left) 0f else -size.width, -size.height, if (left) size.width * 2 else size.width, size.height * 2) {
                this@drawWithContent.drawContent()
            }
        },
        Alignment.Center,
    ) {
        Box(
            Modifier.wrapContentWidth(if (left) Alignment.End else Alignment.Start, unbounded = true)
                .size(TAB_SHOWN + TAB_ROUND, 58.dp).arcilla(Mirror.colores.crema, 3.dp, RoundedCornerShape(TAB_ROUND)),
        )
        Icon(
            painterResource(R.drawable.ic_siguiente), null,
            Modifier.size(16.dp).graphicsLayer { rotationZ = if (left) 0f else 180f }, Tokens.sobreColor,
        )
    }
}

private val TAB_SHOWN = 22.dp
private val TAB_ROUND = 13.dp

/** El menú, pegado al borde de la pestaña. Tocar fuera lo cierra. */
@Composable
internal fun EdgeMenu(
    visible: Boolean,
    left: Boolean,
    state: SessionState,
    settings: AppSettings,
    volume: Volume,
    actions: SessionActions,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val away = stringResource(R.string.menu_cerrar)
    if (visible) {
        Box(
            Modifier.fillMaxSize()
                .pointerInput(Unit) { detectTapGestures { onClose() } }
                .semantics {
                    contentDescription = away
                    onClick {
                        onClose()
                        true
                    }
                },
        )
    }
    BoxWithConstraints(modifier.fillMaxSize().padding(Tokens.Espacio.e2), if (left) Alignment.CenterStart else Alignment.CenterEnd) {
        val low = maxHeight < 480.dp && maxWidth > maxHeight
        AnimatedVisibility(
            visible,
            enter = slideInHorizontally(spring(0.8f, 500f)) { if (left) -it else it } + fadeIn(tween(120)),
            exit = slideOutHorizontally(tween(160)) { if (left) -it else it } + fadeOut(tween(160)),
        ) {
            val shape = RoundedCornerShape(Tokens.Radio.hoja)
            Box(
                Modifier.widthIn(max = if (low) 700.dp else 356.dp)
                    .clip(shape).background(Mirror.colores.hoja)
                    // Un toque en un hueco del menú no lo cierra ni llega al PC.
                    .pointerInput(Unit) { detectTapGestures { } }
                    .verticalScroll(rememberScrollState())
                    .padding(Tokens.Espacio.e3),
            ) {
                // El menú entra y sale; dentro nada se anima, porque detrás va el video.
                CompositionLocalProvider(LocalMovimiento provides false) {
                    if (low) {
                        // Con el celular tumbado, una sola columna no cabría.
                        Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Espacio.e4)) {
                            Column(Modifier.weight(1f)) {
                                Tiles(actions, onClose)
                                Switches(settings, volume, actions)
                            }
                            Column(Modifier.weight(1f)) { Choices(state, settings, actions) }
                        }
                    } else {
                        Column {
                            Tiles(actions, onClose)
                            Choices(state, settings, actions)
                            Switches(settings, volume, actions)
                        }
                    }
                }
            }
        }
    }
}

private class Tile(@param:StringRes val label: Int, @param:DrawableRes val icon: Int, val onClick: () -> Unit)

/** Lo que se hace con un toque. */
@Composable
private fun Tiles(actions: SessionActions, onClose: () -> Unit) {
    val tiles = listOf(
        Tile(R.string.menu_teclado, R.drawable.arcilla_teclado) {
            onClose()
            actions.toggleKeyboard()
        },
        Tile(R.string.menu_girar, R.drawable.arcilla_girar) {
            onClose()
            actions.turn()
        },
        Tile(R.string.menu_bloquear, R.drawable.arcilla_bloquear) {
            onClose()
            actions.lockPc()
        },
        Tile(R.string.menu_desconectar, R.drawable.arcilla_desconectar, actions::leave),
    )
    FilaDeAcciones(Modifier.fillMaxWidth().padding(bottom = Tokens.Espacio.e1)) { for (tile in tiles) Entry(tile) }
}

@Composable
private fun Entry(tile: Tile) {
    val touch = remember { MutableInteractionSource() }
    val pressed by touch.collectIsPressedAsState()
    val sunk = { if (pressed) 1f else 0f }
    Column(
        Modifier.foco(touch, Tokens.Radio.ficha)
            .clickable(touch, indication = null, role = Role.Button, onClick = tile.onClick)
            .padding(vertical = Tokens.Espacio.e1),
        Arrangement.spacedBy(Tokens.Espacio.e1), Alignment.CenterHorizontally,
    ) {
        IconoArcilla(tile.icon, Modifier.hundir(sunk), 48.dp, sunk)
        // «Bloquear / el PC»: si no, «Bloquear el» casi toca la palabra de al lado.
        Text(stringResource(tile.label), color = Mirror.colores.tinta, textAlign = TextAlign.Center, style = Mirror.nota.copy(lineBreak = LineBreak.Heading))
    }
}

@Composable
private fun Choices(state: SessionState, settings: AppSettings, actions: SessionActions) {
    Choice(
        R.string.menu_puntero, { IconoArcilla(R.drawable.arcilla_puntero, lado = ROW_ICON) }, settings.pointerMode,
        listOf(
            PointerMode.TRACKPAD to stringResource(R.string.menu_panel),
            PointerMode.DIRECT to stringResource(R.string.menu_directo),
        ),
    ) { mode -> actions.change { it.copy(pointerMode = mode) } }
    Choice(
        R.string.menu_calidad, { IconoArcilla(R.drawable.arcilla_calidad, lado = ROW_ICON) }, settings.quality,
        listOf(
            Quality.AUTO to stringResource(R.string.menu_automatica),
            Quality.SPEED to stringResource(R.string.menu_fluida),
            Quality.SHARP to stringResource(R.string.menu_nitida),
        ),
    ) { quality -> actions.change { it.copy(quality = quality) } }
    if (state.monitors.size > 1) {
        Choice(
            R.string.menu_pantalla, { Figura(R.drawable.pc_despierto, ROW_ICON) }, state.stream?.monitor ?: 0,
            state.monitors.map { it.index to "${it.index + 1}" },
        ) { actions.pickMonitor(it) }
    }
}

@Composable
private fun Switches(settings: AppSettings, volume: Volume, actions: SessionActions) {
    Switch(R.string.menu_sonido, R.drawable.arcilla_sonido, settings.audio) { on -> actions.change { it.copy(audio = on) } }
    VolumeRow(volume, settings.audio, actions::volume)
    Switch(R.string.menu_datos, R.drawable.arcilla_datos, settings.showStats) { on -> actions.change { it.copy(showStats = on) } }
}

private val ROW_ICON = 40.dp

/** Menos, el nivel y más, bajo su interruptor. Lo que ahora no sirve, atenuado: todo sin sonido, o un botón al llegar al tope. */
@Composable
private fun VolumeRow(volume: Volume, on: Boolean, onStep: (Boolean) -> Unit) {
    val share = volume.now.toFloat() / volume.max.coerceAtLeast(1)
    val name = stringResource(R.string.menu_volumen)
    Row(
        Modifier.fillMaxWidth().padding(start = Tokens.Espacio.e1 + ROW_ICON + Tokens.Espacio.e3, end = Tokens.Espacio.e1),
        Arrangement.spacedBy(Tokens.Espacio.e2), Alignment.CenterVertically,
    ) {
        Step(R.string.menu_volumen_bajar, R.drawable.ic_sesion_menos, on && volume.now > 0) { onStep(false) }
        val groove = CircleShape
        Box(
            Modifier.weight(1f).height(16.dp).dimmed(!on).hueco(groove, Tokens.Volumen.ficha).clip(groove).semantics {
                contentDescription = name
                progressBarRangeInfo = ProgressBarRangeInfo(share, 0f..1f)
                // Al cambiarlo con los botones, TalkBack dice cómo quedó.
                liveRegion = LiveRegionMode.Polite
                if (!on) disabled()
            },
        ) {
            // Entera y corrida, no más corta: cada tamaño necesitaría sus propias sombras.
            Box(Modifier.fillMaxSize().graphicsLayer { translationX = (share - 1f) * size.width }.arcilla(Mirror.colores.encendido, Tokens.Volumen.ficha, groove))
        }
        Step(R.string.menu_volumen_subir, R.drawable.ic_sesion_mas, on && volume.now < volume.max) { onStep(true) }
    }
}

/** Atenúa la pieza con su sombra, que sale de su sitio: una capa del tamaño justo la recortaría. */
private fun Modifier.dimmed(yes: Boolean) = if (!yes) this else drawWithContent {
    val air = 12.dp.toPx()
    drawContext.canvas.withSaveLayer(Rect(-air, -air, size.width + air, size.height + air), Paint().apply { alpha = 0.38f }) { drawContent() }
}

@Composable
private fun Step(@StringRes label: Int, @DrawableRes icon: Int, enabled: Boolean, onClick: () -> Unit) {
    val touch = remember { MutableInteractionSource() }
    val pressed by touch.collectIsPressedAsState()
    val name = stringResource(label)
    Box(
        Modifier.size(48.dp).dimmed(!enabled).foco(touch, Tokens.Radio.ficha)
            .clickable(touch, indication = null, enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = name }
            .ficha(Mirror.colores.crema, pressed),
        Alignment.Center,
    ) { Icon(painterResource(icon), null, Modifier.size(22.dp), Tokens.sobreColor) }
}

@Composable
private fun Switch(@StringRes label: Int, @DrawableRes icon: Int, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .toggleable(on, remember { MutableInteractionSource() }, null, role = Role.Switch, onValueChange = onChange)
            .heightIn(min = 52.dp).padding(horizontal = Tokens.Espacio.e1),
        Arrangement.spacedBy(Tokens.Espacio.e3), Alignment.CenterVertically,
    ) {
        IconoArcilla(icon, lado = ROW_ICON)
        ConControl({ Interruptor(on) }, Modifier.weight(1f)) { Text(stringResource(label), color = Mirror.colores.tinta, style = Mirror.accion) }
    }
}

@Composable
private fun <T> Choice(@StringRes label: Int, icon: @Composable () -> Unit, chosen: T, options: List<Pair<T, String>>, onPick: (T) -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
        Row(
            Modifier.padding(horizontal = Tokens.Espacio.e1).padding(bottom = 6.dp),
            Arrangement.spacedBy(Tokens.Espacio.e3), Alignment.CenterVertically,
        ) {
            icon()
            Text(stringResource(label), color = Mirror.colores.tinta, style = Mirror.accion)
        }
        Selector(options, chosen, onPick)
    }
}
