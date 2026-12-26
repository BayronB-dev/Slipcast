package dev.mirror.app.share

import android.view.accessibility.AccessibilityManager
import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.mirror.app.R
import dev.mirror.app.core.Delivery
import dev.mirror.app.core.Link
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.Peer
import dev.mirror.app.core.SendProblem
import dev.mirror.app.core.SendStep
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.Espera
import dev.mirror.app.ui.componentes.Fila
import dev.mirror.app.ui.componentes.FilaEnlace
import dev.mirror.app.ui.componentes.sinPartir
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.escena.EscenaEstado
import dev.mirror.app.ui.escena.rememberEscenaEstado
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Lo que enseña la hoja. */
internal sealed interface Sheet {
    /** No hay ningún PC al que enviarlo. */
    data object NoPc : Sheet
    /** No trae nada que se pueda enviar. */
    data object Nothing : Sheet
    /** Hay varios. [last]: el último que se usó, que va el primero de [pcs]. */
    data class Choose(val pcs: List<Peer>, val last: String?, val files: List<String>, val text: String?) : Sheet
    /** [told]: si se oculta, un aviso contará cómo termina. */
    data class Going(val delivery: Delivery, val told: Boolean = true) : Sheet {
        /** No se puede ocultar: se perdería el permiso para leer los archivos, o nadie contaría cómo termina. */
        val stays: Boolean get() = !delivery.step.over && (!told || delivery.step == SendStep.Preparing(tied = true))
    }
}

internal class SheetActions(
    val choose: (Peer) -> Unit = {},
    /** No enviarlo, o dejar de hacerlo. */
    val cancel: () -> Unit = {},
    val retry: () -> Unit = {},
    val openApp: () -> Unit = {},
    /** Quitar la hoja de en medio: lo que se esté enviando sigue. */
    val close: () -> Unit = {},
)

/**
 * Sube desde abajo sobre la app desde la que se comparte. Tocando fuera de ella, con Atrás o arrastrándola se llama a [onClose], que
 * puede no cerrarla. [leaving]: ya se va, y al terminar llama a [onGone].
 */
@Composable
internal fun SlidingSheet(leaving: Boolean, onClose: () -> Unit, onGone: () -> Unit, content: @Composable () -> Unit) {
    val moves = LocalMovimiento.current
    // De 0, en su sitio, a 1, fuera de la pantalla.
    val away = remember { Animatable(if (moves) 1f else 0f) }
    val gone by rememberUpdatedState(onGone)
    val scope = rememberCoroutineScope()
    var height by remember { mutableIntStateOf(0) }
    LaunchedEffect(leaving) {
        val to = if (leaving) 1f else 0f
        if (moves) away.animateTo(to, tween(Tokens.Movimiento.APARECER_MS)) else away.snapTo(to)
        if (leaving) gone()
    }
    BackHandler(onBack = onClose)
    Box(Modifier.fillMaxSize(), Alignment.BottomCenter) {
        // Quien no ve la hoja la cierra con Atrás o con su botón: esto sería un botón más, sin nada que lo explique.
        Box(Modifier.fillMaxSize().clearAndSetSemantics {}.clickable(null, null, onClick = onClose))
        Box(
            Modifier
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .widthIn(max = WIDEST).onSizeChanged { height = it.height }
                .graphicsLayer { translationY = away.value * size.height }
                .draggable(
                    rememberDraggableState { by -> if (height > 0) scope.launch { away.snapTo((away.value + by / height).coerceIn(0f, 1f)) } },
                    Orientation.Vertical,
                    onDragStopped = { speed ->
                        if (away.value > DROPPED || speed > FLUNG * height) onClose()
                        // Vuelve a su sitio. Si se cierra, [leaving] la hace seguir bajando antes de que se note.
                        away.animateTo(0f, tween(Tokens.Movimiento.APARECER_MS))
                    },
                ),
        ) { content() }
    }
}

@Composable
internal fun ShareSheet(sheet: Sheet, actions: SheetActions, modifier: Modifier = Modifier) {
    val title = stringResource(R.string.compartir_titulo)
    val scene = rememberEscenaEstado()
    SheetFrame(modifier.semantics { paneTitle = title }, scene = { Scene(sheet, it, scene) }, facts = {
        when (sheet) {
            Sheet.NoPc -> Told(stringResource(R.string.compartir_sin_pc), stringResource(R.string.compartir_sin_pc_detalle))
            Sheet.Nothing -> Told(stringResource(R.string.compartir_nada), stringResource(R.string.compartir_nada_detalle))
            is Sheet.Choose -> {
                WhatGoes(whatOf(sheet.files, sheet.text))
                Told(stringResource(R.string.compartir_a_cual))
                for (pc in sheet.pcs) FilaEnlace(
                    pc.name, { actions.choose(pc) }, detalle = if (pc.id == sheet.last) stringResource(R.string.compartir_ultimo) else null,
                    figura = R.drawable.pc_despierto,
                )
            }
            is Sheet.Going -> {
                val detail = sheet.delivery.detail()?.read() ?: if (sheet.stays) stringResource(R.string.compartir_sin_avisos) else null
                Told(sheet.delivery.title().read(), detail)
                WhatGoes(sheet.delivery.what)
            }
        }
    }) {
        val whole = Modifier.fillMaxWidth()
        when (sheet) {
            Sheet.NoPc -> {
                BotonPrincipal(stringResource(R.string.compartir_abrir), actions.openApp, whole)
                Choices { Accion(stringResource(R.string.cancelar), actions.close) }
            }
            Sheet.Nothing -> BotonPrincipal(stringResource(R.string.nueva_entendido), actions.close, whole)
            is Sheet.Choose -> Choices { Accion(stringResource(R.string.cancelar), actions.close) }
            is Sheet.Going -> when (val step = sheet.delivery.step) {
                SendStep.Done -> BotonPrincipal(stringResource(R.string.compartir_listo), actions.close, whole)
                is SendStep.Failed -> if (step.again) {
                    BotonPrincipal(stringResource(R.string.reintentar), actions.retry, whole)
                    Choices { Accion(stringResource(R.string.compartir_cerrar), actions.close) }
                } else BotonPrincipal(stringResource(R.string.nueva_entendido), actions.close, whole)
                else -> {
                    Espera(step.progress().read(), (step as? SendStep.Going)?.share, whole)
                    Choices {
                        Accion(stringResource(R.string.cancelar), actions.cancel)
                        if (!sheet.stays) Accion(stringResource(R.string.compartir_ocultar), actions.close)
                    }
                }
            }
        }
    }
    if (sheet is Sheet.Going) {
        Traffic(sheet.delivery.step, scene)
        CloseWhenRead(sheet.delivery.step == SendStep.Done, actions.close)
    }
}

/** Cada vez que el PC confirma algo más, un bulto recorre el cable. Si se atasca, dejan de pasar. */
@Composable
private fun Traffic(step: SendStep, scene: EscenaEstado) {
    val passed by rememberUpdatedState(if (step == SendStep.Done) Long.MAX_VALUE else (step as? SendStep.Going)?.run { sent + index })
    LaunchedEffect(scene) {
        snapshotFlow { passed }.collect {
            if (it == null) return@collect
            // Lo que cabe en un instante ya llegó cuando el enchufe termina de encajar: que al menos se vea pasar una vez.
            if (it == Long.MAX_VALUE) delay(PLUGGED_MS)
            scene.orden()
            delay(BULGE_MS)
        }
    }
}

/**
 * Con todo hecho y a la vista, no hace falta que nadie la cierre. Quien necesita más tiempo para leer lo tiene dicho en Android, y
 * a quien se la leen en voz alta no se le quita a mitad.
 */
@Composable
private fun CloseWhenRead(done: Boolean, onClose: () -> Unit) {
    if (LocalContext.current.getSystemService(AccessibilityManager::class.java)?.isTouchExplorationEnabled == true) return
    val owner = LocalLifecycleOwner.current
    val reading = LocalAccessibilityManager.current?.calculateRecommendedTimeoutMillis(READ_MS, containsText = true, containsControls = true) ?: READ_MS
    LaunchedEffect(owner, done, reading) {
        if (done) owner.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            delay(reading)
            onClose()
        }
    }
}

/** La acción que toca queda siempre a la vista; lo demás se desplaza, y la escena sale si le queda sitio. */
@Composable
private fun SheetFrame(
    modifier: Modifier, scene: @Composable (Modifier) -> Unit, facts: @Composable ColumnScope.() -> Unit, buttons: @Composable ColumnScope.() -> Unit,
) {
    BoxWithConstraints(
        modifier.background(Mirror.colores.hoja, RoundedCornerShape(topStart = Tokens.Radio.hoja, topEnd = Tokens.Radio.hoja))
            // Al acabar sobran botones: la hoja baja hasta su nueva altura, sin saltar.
            .animateContentSize(tween(Tokens.Movimiento.APARECER_MS))
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom))
            .padding(horizontal = Tokens.Espacio.e5).padding(top = Tokens.Espacio.e4, bottom = Tokens.Espacio.e3),
    ) {
        val beside = maxWidth > maxHeight && maxWidth >= 480.dp
        val gap = with(LocalDensity.current) { Tokens.Espacio.e4.roundToPx() }
        val smallest = with(LocalDensity.current) { SMALLEST_SCENE.roundToPx() }
        Layout(
            listOf(
                { scene(Modifier.fillMaxSize()) },
                {
                    Column(
                        Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), Arrangement.spacedBy(Tokens.Espacio.e3), content = facts,
                    )
                },
                { Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(Tokens.Espacio.e1), content = buttons) },
            ),
        ) { (scenes, texts, actions), limits ->
            // Tumbado, la escena va al lado y no encima.
            val column = if (beside) (limits.maxWidth - gap) * 3 / 5 else limits.maxWidth
            val below = actions.single().measure(Constraints.fixedWidth(column))
            val told = texts.single().measure(Constraints(column, column, 0, (limits.maxHeight - below.height - gap).coerceAtLeast(0)))
            val spoken = told.height + gap + below.height
            val sceneWidth = if (beside) limits.maxWidth - gap - column else column
            val room = if (beside) spoken else limits.maxHeight - spoken - gap
            val sceneHeight = minOf(if (beside) sceneWidth else (sceneWidth / SCENE_SHAPE).toInt(), room).takeIf { it >= smallest } ?: 0
            val drawn = if (sceneHeight > 0) scenes.single().measure(Constraints.fixed(sceneWidth, sceneHeight)) else null
            val top = if (beside || drawn == null) 0 else sceneHeight + gap
            layout(limits.maxWidth, top + spoken) {
                drawn?.place(0, if (beside) (spoken - sceneHeight) / 2 else 0)
                told.place(limits.maxWidth - column, top)
                below.place(limits.maxWidth - column, top + told.height + gap)
            }
        }
    }
}

@Composable
private fun Told(title: String, detail: String? = null) = Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(Tokens.Espacio.e1)) {
    Text(
        title, Modifier.sinPartir(title, Mirror.seccion).semantics {
            heading()
            liveRegion = LiveRegionMode.Polite
        },
        Mirror.colores.tinta, style = Mirror.seccion,
    )
    if (detail != null) Text(
        detail, Modifier.sinPartir(detail, Mirror.cuerpo).semantics { liveRegion = LiveRegionMode.Polite }, Mirror.colores.tintaSuave, style = Mirror.cuerpo,
    )
}

@Composable
private fun WhatGoes(what: What) = Fila(what.read(), detalle = what.more?.read(), figura = what.icon)

/** Alineadas con el texto por la palabra, no por su zona táctil. */
@Composable
private fun Choices(content: @Composable () -> Unit) = FlowRow(Modifier.offset(x = -Tokens.Espacio.e3)) { content() }

@Composable
private fun Scene(sheet: Sheet, modifier: Modifier, state: EscenaEstado) {
    val (pc, phone, link) = when (sheet) {
        Sheet.NoPc -> Triple(Cara.AUSENTE, Cara.DESPIERTO, Link.NONE)
        Sheet.Nothing -> Triple(Cara.DESPIERTO, Cara.PREOCUPADO, Link.NONE)
        is Sheet.Choose -> Triple(Cara.DESPIERTO, Cara.DESPIERTO, Link.NONE)
        is Sheet.Going -> looks(sheet.delivery)
    }
    Escena(pc, phone, link, modifier, estado = state)
}

/** Las caras del PC y del celular, y el cable. */
internal fun looks(delivery: Delivery): Triple<Cara, Cara, Link> {
    val joined = when (delivery.path) {
        PathKind.LOCAL -> Link.HOME
        PathKind.DIRECT -> Link.DIRECT
        PathKind.RELAY -> Link.RELAY
        null -> Link.NONE
    }
    return when (val step = delivery.step) {
        SendStep.Done -> Triple(Cara.FELIZ, Cara.FELIZ, joined)
        SendStep.Broken -> Triple(Cara.AUSENTE, Cara.PREOCUPADO, Link.BROKEN)
        is SendStep.Failed -> when (step.why) {
            SendProblem.NO_ANSWER, SendProblem.CUT -> Triple(Cara.AUSENTE, Cara.PREOCUPADO, Link.NONE)
            SendProblem.UNREADABLE, SendProblem.NO_SPACE_HERE, SendProblem.OLD_PHONE -> Triple(Cara.DESPIERTO, Cara.PREOCUPADO, joined)
            else -> Triple(Cara.PREOCUPADO, Cara.DESPIERTO, joined)
        }
        else -> if (joined == Link.NONE) Triple(Cara.AUSENTE, Cara.DESPIERTO, Link.SEARCHING) else Triple(Cara.DESPIERTO, Cara.DESPIERTO, joined)
    }
}

private val WIDEST = 640.dp
private val SMALLEST_SCENE = 84.dp

/** Ancho entre alto: con esto caben el celular a la izquierda y el PC a la derecha, y el cable entre los dos. */
private const val SCENE_SHAPE = 2.5f

/** Cuánto hay que bajarla para que no vuelva a subir, y a qué velocidad, en hojas por segundo. */
private const val DROPPED = 0.35f
private const val FLUNG = 1.5f

/** Lo que tarda un bulto en apartarse del que viene detrás, y el enchufe en encajar. */
private const val BULGE_MS = 420L
private const val PLUGGED_MS = 700L
private const val READ_MS = 3_000L
