package dev.mirror.app.ui.pair

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterExitState
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Transition
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.core.Link
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Nearby
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.ui.SceneAndFacts
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.Aviso
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.FilaEnlace
import dev.mirror.app.ui.componentes.sinPartir
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.escena.EscenaEstado
import dev.mirror.app.ui.escena.Wish
import dev.mirror.app.ui.escena.rememberEscenaEstado
import dev.mirror.app.ui.home.MAIN_ACTION
import dev.mirror.app.ui.home.SECONDARY_ACTIONS
import dev.mirror.app.ui.pairingErrorText
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Lo que se puede hacer mientras se une un PC. */
class JoinActions(
    val join: (NearPc) -> Unit = {},
    val scan: () -> Unit = {},
    val cable: () -> Unit = {},
    /** Conectar este celular a un Wi-Fi. */
    val connect: () -> Unit = {},
    val cancel: () -> Unit = {},
)

/** Las veces que se puede escribir el número. */
private const val TRIES = 3
private const val LAST_SHAKE_MS = 200L

/** A los diez segundos sin noticias del PC, el núcleo se rinde. Si a estas alturas no lo hizo, es que las hubo. */
private const val ANSWERED_MS = 11_000L

/**
 * Unir este celular con un PC. Es la primera pantalla cuando no hay ninguno, y la de «Unir otro PC»: la misma
 * escena cuenta de principio a fin cómo va, y en cada momento hay una sola cosa que hacer.
 *
 * [onBack] en null: es la primera. [canScan]: tiene cámara. [lost]: había un PC, pero se perdió la clave.
 * [arrival]: cómo llega esta pantalla. [scene]: lo que mide la escena; la cámara sale de ella y vuelve a ella.
 */
@Composable
fun JoinScreen(
    pairing: Pairing,
    nearby: Nearby?,
    actions: JoinActions,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
    canScan: Boolean = true,
    lost: Boolean = false,
    arrival: Transition<EnterExitState>? = null,
    scene: MutableState<IntSize> = remember { mutableStateOf(IntSize.Zero) },
) {
    BackHandler(pairing.ongoing, actions.cancel)
    // El número hay que leerlo y el sí se da en el PC: nadie toca este celular mientras tanto.
    val awake = if (pairing.ongoing) Modifier.keepScreenOn() else Modifier
    // Volver a mitad de una unión es arrepentirse de ella, con la flecha y con el gesto.
    val back = onBack?.let { leave -> { if (pairing.ongoing) actions.cancel() else leave() } }
    val stage = rememberEscenaEstado()
    val chips = remember { Chips() }
    // Lo que pase mientras llega esta pantalla lo cuentan las figuras cuando ya se ven.
    val arrived = arrival == null || arrival.currentState != EnterExitState.PreEnter
    val told = if (!arrived && (pairing.ongoing || pairing is Pairing.Joined)) Pairing.Joining else pairing
    val queued = queued(pairing)
    val met = met(told, nearby)
    Tell(told, stage, chips)
    Greet(met, stage)
    Screen(if (onBack == null) stringResource(R.string.app_name) else null, back, modifier.then(awake)) {
        Box(Modifier.fillMaxSize()) {
            SceneAndFacts(
                // En una pantalla pequeña ceden las figuras, no lo que hay que tocar.
                smallestScene = 140.dp,
                scene = {
                    // Si atiende a otro, el PC está ahí, aunque no sea momento de saludarse.
                    val wish = cast(told, met || queued, offline = nearby?.network == false)
                    Escena(wish.pc, wish.phone, wish.link, it.onSizeChanged { size -> scene.value = size }, estado = stage, espera = wish.waiting)
                },
            ) {
                // Las figuras no se mueven de un paso a otro, y al terminar ya están donde las tendrá el inicio.
                Column(Modifier.fillMaxWidth().heightIn(min = homeHeight(lines = if (pairing is Pairing.Joined) 1 else 2))) {
                    Words(pairing, nearby, lost, queued)
                    AnimatedContent(
                        pairing, Modifier.fillMaxWidth(), contentKey = { it.step }, label = "paso",
                        transitionSpec = {
                            val whole = Tokens.Movimiento.APARECER_MS
                            fadeIn(tween(whole * 3 / 4, whole / 4)) togetherWith fadeOut(tween(whole / 3)) using
                                SizeTransform(clip = false) { _, _ -> tween(whole) }
                        },
                    ) { shown ->
                        Column(Modifier.fillMaxWidth()) {
                            when (shown) {
                                Pairing.Idle, Pairing.NoNetwork, is Pairing.Failed -> Choices(nearby, actions, canScan)
                                is Pairing.Digits -> Number(shown, chips, actions.cancel)
                                Pairing.Joining, Pairing.Confirm -> Cancel(actions.cancel)
                                is Pairing.Joined -> Unit
                            }
                        }
                    }
                }
            }
            FlyingChips(chips, stage, Modifier.matchParentSize())
        }
    }
}

/** El PC contestó que hay que esperar: atiende antes a otro celular. */
@Composable
private fun queued(pairing: Pairing): Boolean {
    val waiting = pairing == Pairing.Joining
    // Guardado: al girar el celular, la espera no empieza de cero.
    var since by rememberSaveable { mutableLongStateOf(0) }
    var answered by remember { mutableStateOf(false) }
    LaunchedEffect(waiting) {
        answered = false
        val now = SystemClock.elapsedRealtime()
        since = if (!waiting) 0 else if (since > 0) since else now
        if (!waiting) return@LaunchedEffect
        delay(since + ANSWERED_MS - now)
        answered = true
    }
    return waiting && answered
}

/** Dentro de un paso cambian las palabras; de uno a otro, además, lo que se puede tocar. */
private enum class Step { SEARCH, NUMBER, WAIT, JOINED }

private val Pairing.step: Step
    get() = when (this) {
        Pairing.Idle, Pairing.NoNetwork, is Pairing.Failed -> Step.SEARCH
        is Pairing.Digits -> Step.NUMBER
        Pairing.Joining, Pairing.Confirm -> Step.WAIT
        is Pairing.Joined -> Step.JOINED
    }

private val Pairing.wrong: Boolean get() = this is Pairing.Digits && left < TRIES

// --- La escena ---

/** Ya se sabe dónde está el PC. */
private fun met(pairing: Pairing, nearby: Nearby?) =
    nearby != null && nearby.pcs.isNotEmpty() || pairing is Pairing.Digits || pairing == Pairing.Confirm || pairing is Pairing.Joined

/** Lo que cuentan las figuras. [met]: ya se sabe dónde está el PC. [offline]: este celular no está en ninguna red. */
private fun cast(pairing: Pairing, met: Boolean, offline: Boolean): Wish {
    val pc = if (met) Cara.DESPIERTO else Cara.AUSENTE
    fun wish(phone: Cara, link: Link, waiting: Boolean = false) = Wish(pc, phone, link, locked = false, waiting)
    return when {
        pairing is Pairing.Joined -> wish(Cara.DESPIERTO, Link.HOME)
        pairing == Pairing.Confirm -> wish(Cara.DESPIERTO, Link.NONE, waiting = true)
        // Mientras se copia el número, el enchufe descansa: no hay nada que buscar y distraería.
        pairing is Pairing.Digits -> wish(if (pairing.wrong) Cara.PREOCUPADO else Cara.DESPIERTO, Link.NONE)
        offline && pairing != Pairing.Joining -> wish(Cara.PREOCUPADO, Link.NONE)
        else -> wish(if (pairing is Pairing.Failed) Cara.PREOCUPADO else Cara.DESPIERTO, Link.SEARCHING)
    }
}

/** Las fichas salen del celular con el número, se sacuden si no era ese, y vuelven a él cuando ya no hace falta. */
@Composable
private fun Tell(pairing: Pairing, stage: EscenaEstado, chips: Chips) {
    val moving = LocalMovimiento.current
    val number = pairing as? Pairing.Digits
    // Al girar el celular ya estaban en su sitio: no vuelven a salir.
    val before = remember { number?.digits }
    LaunchedEffect(number?.digits) {
        if (number != null) {
            chips.leave(number.digits, moving && number.digits != before) {
                stage.traga()
                stage.miraA(chips.center)
            }
            // Las que ya estaban en su sitio también se miran.
            stage.miraA(chips.center)
        } else {
            if (moving && pairing == Pairing.Failed(PairingError.WRONG_DIGITS)) {
                // Solo un instante: debajo ya está lo que toca hacer ahora.
                launch { chips.shake() }
                delay(LAST_SHAKE_MS)
            }
            stage.miraA(null)
            chips.comeBack(moving, stage::traga)
        }
    }
    LaunchedEffect(number?.left) { if (moving && pairing.wrong) chips.shake() }
}

/** Al aparecer el PC que se buscaba, se saludan. Si ya estaba ahí, no. */
@Composable
private fun Greet(met: Boolean, stage: EscenaEstado) {
    var known by remember { mutableStateOf(met) }
    LaunchedEffect(met) {
        if (met && !known) stage.saluda()
        known = met
    }
}

// --- Las palabras ---

/**
 * Qué hacer ahora, y por qué si algo no salió. Los dos textos siguen siendo los mismos de un paso a otro: así un
 * lector de pantalla dice solo lo que cambia, y del número, cifra a cifra. [queued]: el PC atiende antes a otro.
 */
@Composable
private fun Words(pairing: Pairing, nearby: Nearby?, lost: Boolean, queued: Boolean) {
    val title = when (pairing) {
        is Pairing.Digits -> stringResource(R.string.unir_numero, pairing.pc)
        Pairing.Confirm -> stringResource(R.string.unir_aceptar)
        is Pairing.Joined -> pairing.peer.name
        else -> stringResource(R.string.unir_titulo)
    }
    val said = (pairing as? Pairing.Digits)?.let { (wrongText(it) + "$title: ${spelled(it.digits)}").joinToString(" ") }
    Text(
        title, Modifier.renewed(title).sinPartir(title, Mirror.titulo).semantics {
            heading()
            liveRegion = LiveRegionMode.Polite
            if (said != null) contentDescription = said
        },
        Mirror.colores.tinta, style = Mirror.titulo,
    )
    val pcs = nearby?.pcs.orEmpty()
    val problem = when {
        pairing.step != Step.SEARCH || nearby?.network == false -> null
        pairing is Pairing.Failed -> stringResource(pairingErrorText(pairing.reason))
        lost && pairing == Pairing.Idle -> stringResource(R.string.unir_perdida)
        else -> null
    }
    val lines = when {
        pairing is Pairing.Digits -> emptyList()
        pairing == Pairing.Joining -> listOf(stringResource(if (queued) R.string.unir_ocupado else R.string.unir_uniendo))
        pairing == Pairing.Confirm -> listOf(stringResource(R.string.unir_aceptar_texto))
        pairing is Pairing.Joined -> listOf(stringResource(R.string.unir_listo))
        nearby?.network == false -> listOf(stringResource(R.string.unir_sin_red))
        // Con un botón que ya nombra al PC, el motivo basta.
        pairing is Pairing.Failed -> emptyList()
        pcs.size == 1 -> listOf(stringResource(R.string.unir_encontrado, pcs.single().name))
        pcs.size > 1 -> listOf(stringResource(R.string.unir_varios))
        // Lo segundo se añade: quien aún no llegó al PC sigue necesitando lo primero.
        else -> listOfNotNull(stringResource(R.string.unir_texto), stringResource(R.string.unir_tarda).takeIf { nearby?.late == true })
    }
    val all = listOfNotNull(problem) + lines
    Column(
        Modifier.fillMaxWidth().animateContentSize(tween(Tokens.Movimiento.APARECER_MS)).renewed(all).semantics(mergeDescendants = true) {
            liveRegion = LiveRegionMode.Polite
            if (all.isNotEmpty()) contentDescription = all.joinToString(" ")
        },
    ) {
        // Lo lee la columna entera.
        if (problem != null) Aviso(R.drawable.celular_preocupado, problem, Modifier.padding(top = Tokens.Espacio.e3).clearAndSetSemantics {})
        for (line in lines) {
            Text(line, Modifier.padding(top = Tokens.Espacio.e1).sinPartir(line, Mirror.cuerpo), Mirror.colores.tintaSuave, style = Mirror.cuerpo)
        }
    }
}

/** Qué pasó con el último número que se escribió, y los intentos que quedan. */
@Composable
private fun wrongText(pairing: Pairing.Digits): List<String> =
    if (pairing.wrong) listOf(stringResource(R.string.unir_no_coincidio), pluralStringResource(R.plurals.unir_intentos, pairing.left, pairing.left)) else emptyList()

/**
 * Lo que dice algo nuevo aparece poco a poco: si no, una frase se convertiría en otra de golpe. Nunca del todo
 * transparente, que para un lector de pantalla sería no estar.
 */
@Composable
private fun Modifier.renewed(what: Any): Modifier {
    val before = remember { booleanArrayOf(false) }
    val shown = remember(what) { Animatable(if (before[0]) 0.01f else 1f).also { before[0] = true } }
    LaunchedEffect(shown) { shown.animateTo(1f, tween(Tokens.Movimiento.APARECER_MS)) }
    return graphicsLayer { alpha = shown.value }
}

/** Lo que ocupan en el inicio las palabras, con esos renglones bajo el nombre, y los botones. */
@Composable
private fun homeHeight(lines: Int) = with(LocalDensity.current) { (Mirror.titulo.lineHeight.toPx() + Mirror.cuerpo.lineHeight.toPx() * lines).toDp() } +
    Tokens.Espacio.e1 + Tokens.Espacio.e4 + MAIN_ACTION + Tokens.Espacio.e2 + SECONDARY_ACTIONS

// --- Lo que se puede tocar ---

/** Cómo empezar. El botón grande es siempre lo más corto: el PC que ya se ve y, si no hay uno solo, el código. */
@Composable
private fun ColumnScope.Choices(nearby: Nearby?, actions: JoinActions, canScan: Boolean) {
    val pcs = nearby?.pcs.orEmpty()
    val only = pcs.singleOrNull()
    val offline = nearby?.network == false
    // Al irse, las filas siguen siendo las que había.
    var rows by remember { mutableStateOf(pcs) }
    if (pcs.size > 1) rows = pcs
    AnimatedVisibility(pcs.size > 1, enter = fadeIn() + expandVertically(clip = false), exit = fadeOut(tween(90)) + shrinkVertically(clip = false)) {
        Column(Modifier.padding(top = Tokens.Espacio.e3), Arrangement.spacedBy(Tokens.Espacio.e1)) {
            for (pc in rows) key(pc.addr) {
                val label = stringResource(R.string.unir_con, pc.name)
                FilaEnlace(pc.name, { actions.join(pc) }, Modifier.semantics { contentDescription = label }, figura = R.drawable.pc_despierto)
            }
        }
    }
    val (text, action) = when {
        offline -> stringResource(R.string.unir_abrir_wifi) to actions.connect
        only != null -> stringResource(R.string.unir_con, only.name) to { actions.join(only) }
        canScan -> stringResource(R.string.unir_escanear) to actions.scan
        else -> stringResource(R.string.unir_cable) to actions.cable
    }
    // Otro botón cada vez que dice otra cosa: un dedo que ya lo apretaba no debe acabar haciendo lo que no leyó.
    key(text) {
        BotonPrincipal(text, action, Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4), if (offline) Mirror.colores.celular else Mirror.colores.pc)
    }
    Column(Modifier.padding(top = Tokens.Espacio.e2).heightIn(min = SECONDARY_ACTIONS)) {
        // Las piezas no llenan su imagen: así su borde queda alineado con el título.
        val lead = Modifier.offset(x = -Tokens.Espacio.e4)
        // Sale de debajo del botón, que ahora es del PC.
        AnimatedVisibility(only != null && canScan, lead, fadeIn() + expandVertically(), fadeOut(tween(90)) + shrinkVertically()) {
            Accion(stringResource(R.string.unir_escanear), actions.scan, pieza = R.drawable.arcilla_qr)
        }
        if (offline || only != null || canScan) Accion(stringResource(R.string.unir_cable), actions.cable, lead, pieza = R.drawable.arcilla_cable)
    }
}

/** El sitio de las fichas y, si el número no coincidió, qué hacer. */
@Composable
private fun Number(pairing: Pairing.Digits, chips: Chips, onCancel: () -> Unit) {
    val requester = remember { BringIntoViewRequester() }
    // Con letra grande en una pantalla pequeña quedaría más abajo de lo que se ve, y es lo que hay que leer.
    LaunchedEffect(pairing.digits) {
        withFrameNanos {}
        requester.bringIntoView()
    }
    ChipPlaces(chips, pairing.digits, Modifier.padding(top = Tokens.Espacio.e4).bringIntoViewRequester(requester))
    // Dos renglones, los haya o no: al fallar no debe moverse nada más.
    val room = with(LocalDensity.current) { (Mirror.accion.lineHeight * 2).toDp() }
    val wrong = wrongText(pairing)
    val measurer = rememberTextMeasurer()
    BoxWithConstraints(Modifier.padding(top = Tokens.Espacio.e3).fillMaxWidth().heightIn(min = room)) {
        if (wrong.isEmpty()) return@BoxWithConstraints
        // Cada frase en su renglón. Con letra grande, seguidas: si no, ocuparían tres.
        val fits = wrong.all { measurer.measure(it, Mirror.accion).size.width <= constraints.maxWidth }
        Text(wrong.joinToString(if (fits) "\n" else " "), color = Mirror.colores.tinta, style = Mirror.accion.copy(lineBreak = LineBreak.Heading))
    }
    Cancel(onCancel)
}

@Composable
private fun Cancel(onCancel: () -> Unit) =
    Accion(stringResource(R.string.cancelar), onCancel, Modifier.padding(top = Tokens.Espacio.e2).offset(x = -Tokens.Espacio.e3))
