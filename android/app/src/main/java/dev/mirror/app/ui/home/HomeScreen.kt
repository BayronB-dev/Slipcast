package dev.mirror.app.ui.home

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import dev.mirror.app.Features
import dev.mirror.app.R
import dev.mirror.app.core.Helper
import dev.mirror.app.core.Link
import dev.mirror.app.core.Now
import dev.mirror.app.core.Outdated
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Silence
import dev.mirror.app.core.WakeBlock
import dev.mirror.app.core.WakeStep
import dev.mirror.app.ui.SceneAndFacts
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.componentes.ALTO_ACCION
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.AccionArcilla
import dev.mirror.app.ui.componentes.Aviso
import dev.mirror.app.ui.componentes.BotonArcilla
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.Dialogo
import dev.mirror.app.ui.componentes.Espera
import dev.mirror.app.ui.componentes.FilaDeAcciones
import dev.mirror.app.ui.componentes.sinPartir
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.escena.EscenaEstado
import dev.mirror.app.ui.escena.rememberEscenaEstado
import dev.mirror.app.ui.shutdownText
import dev.mirror.app.ui.statusText
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.wakeBlockText
import dev.mirror.app.ui.wakeFailureText
import kotlinx.coroutines.delay

/** Lo que se puede hacer desde el inicio. */
class HomeActions(
    val enter: () -> Unit = {},
    val wake: () -> Unit = {},
    /** El Wi-Fi que no se reconocía es el de casa. */
    val atHome: () -> Unit = {},
    val retry: () -> Unit = {},
    val connectPhone: () -> Unit = {},
    val power: (PowerAction) -> Unit = {},
    val cancelPower: () -> Unit = {},
    val disconnect: () -> Unit = {},
    val settings: () -> Unit = {},
    val permissions: () -> Unit = {},
    /** Lo que se contesta al ofrecer «Entrar al abrir», y manejar también este celular desde el PC. */
    val answerOffer: (Boolean) -> Unit = {},
    val answerControl: (Boolean) -> Unit = {},
    /** Volver a unirlos: el PC olvidó a este celular. */
    val join: () -> Unit = {},
)

/** Lo mismo, y lo que se le pide al PC se ve viajar por el cable. La orden sale primero. */
private fun HomeActions.shownIn(scene: EscenaEstado) = HomeActions(
    enter = {
        enter()
        scene.orden()
    },
    wake, atHome, retry, connectPhone,
    power = {
        power(it)
        // Al bloquear, lo que viaja es el candado.
        if (it != PowerAction.LOCK) scene.orden()
    },
    cancelPower = {
        cancelPower()
        scene.orden()
    },
    disconnect, settings, permissions, answerOffer, answerControl, join,
)

/**
 * Cómo está el PC y la acción que toca. [unsaved]: lo emparejado no se pudo guardar.
 * [cannotControl]: algún PC puede manejar este celular, pero falta la accesibilidad. [cannotShow]: puede verlo, pero la
 * marca no deja abrir la ventana que hace falta. [closed]: el celular cerró Slipcast por su cuenta. [newVersion]: lo que
 * se cuenta de la versión nueva; null si nada. [offerControl]: recién unidos sin cable, ofrecer que el PC maneje también este
 * celular. [offerEnter]: ofrecer «Entrar al abrir». [helpers]: ver [Features.HELPERS].
 */
@Composable
fun HomeScreen(
    view: PcView,
    actions: HomeActions,
    modifier: Modifier = Modifier,
    lanOnly: Boolean = false,
    unsaved: Boolean = false,
    cannotControl: Boolean = false,
    cannotShow: Boolean = false,
    closed: Boolean = false,
    newVersion: (@Composable (Modifier) -> Unit)? = null,
    offerControl: Boolean = false,
    offerEnter: Boolean = false,
    helpers: Boolean = Features.HELPERS,
    now: () -> Now,
) {
    var asking by rememberSaveable { mutableStateOf<PowerAction?>(null) }
    val scene = rememberEscenaEstado()
    val asked = remember(actions, scene) { actions.shownIn(scene) }
    val locked = locked(view)
    // Al volver a su botón, el candado deja de ser de aquí.
    LaunchedEffect(scene.candadoFuera) { if (!scene.candadoFuera) scene.sitioCandado = null }
    val status = view.status
    val wake = (status as? PcStatus.Starting)?.let { view.wake ?: WakeStep(it.since, 0, sent = false, helped = false) }
    val elapsed = wake?.let { waited(it.since, now) } ?: 0
    Screen(
        stringResource(R.string.app_name), onBack = null, modifier,
        trailing = { BotonArcilla(R.drawable.arcilla_ajustes, stringResource(R.string.ajustes), actions.settings, giro = 135f) },
    ) {
        // Por encima de lo demás: el candado sale de su botón y pasa por delante.
        SceneAndFacts(scene = { Escena(pcFace(view), phoneFace(view), view.link, it.zIndex(1f), locked, scene) }) {
            Column(Modifier.fillMaxWidth().animateContentSize(tween(Tokens.Movimiento.APARECER_MS))) {
                Text(view.peer.name, Modifier.sinPartir(view.peer.name, Mirror.titulo).semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo)
                Text(
                    if (wake != null && isLate(elapsed, wake.usualMs)) stringResource(R.string.despertando_tarde) else statusText(view, lanOnly, now().wall),
                    Modifier.padding(top = Tokens.Espacio.e1).semantics { liveRegion = LiveRegionMode.Polite },
                    Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                )
                wakeBlockText(view, lanOnly, helpers)?.let {
                    Text(stringResource(it), Modifier.padding(top = Tokens.Espacio.e1), Mirror.colores.tintaSuave, style = Mirror.cuerpo)
                }
                if (unsaved) Aviso(R.drawable.celular_preocupado, stringResource(R.string.aviso_sin_guardar), Modifier.padding(top = Tokens.Espacio.e3))
                if (view.wakeFailure != null && status !is PcStatus.On) {
                    val (problem, checks) = wakeFailureText(view)
                    Aviso(R.drawable.pc_preocupado, problem, Modifier.padding(top = Tokens.Espacio.e3), checks)
                }
            }
            val main = Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4).heightIn(min = MAIN_ACTION)
            if (wake != null) Espera(stringResource(R.string.despertando_segundos, (elapsed / 1000).toInt()), wakeProgress(elapsed, wake.usualMs), main)
            else MainAction(view, asked, main)
            SecondaryActions(view, asked, locked, scene, Modifier.padding(top = Tokens.Espacio.e2).heightIn(min = SECONDARY_ACTIONS)) { asking = it }
            // Lo principal de esta pantalla es el PC: esto va al final, y solo lo más urgente.
            val below = Modifier.padding(top = Tokens.Espacio.e2)
            when {
                unsaved || view.wakeFailure != null -> Unit
                // Con el PC apagado, el texto de arriba ya dice lo que pasa con el ayudante.
                status is PcStatus.On && view.helper == Helper.OFFLINE ->
                    Aviso(R.drawable.celular_ausente, stringResource(R.string.aviso_ayudante_ausente), below)
                status is PcStatus.On && view.helper == Helper.UNABLE ->
                    Aviso(R.drawable.celular_preocupado, stringResource(R.string.aviso_ayudante_no_puede), below)
                status is PcStatus.On && status.noPicture -> Aviso(R.drawable.pc_preocupado, stringResource(R.string.fin_no_puede), below)
                cannotControl ->
                    Aviso(R.drawable.celular_preocupado, stringResource(R.string.falta_accesibilidad), below, alPulsar = actions.permissions)
                cannotShow -> Aviso(R.drawable.celular_preocupado, stringResource(R.string.falta_ventana), below, alPulsar = actions.permissions)
                closed -> Aviso(R.drawable.celular_preocupado, stringResource(R.string.aviso_cerrado), below, alPulsar = actions.permissions)
                newVersion != null -> newVersion(below)
                offerEnter -> Aviso(R.drawable.pareja, stringResource(R.string.ofrecer_entrar), below) {
                    Accion(stringResource(R.string.ofrecer_entrar_si), { actions.answerOffer(true) })
                    Accion(stringResource(R.string.ofrecer_entrar_no), { actions.answerOffer(false) })
                }
                // La de arriba solo sale una vez aunque no se conteste. Esta espera.
                offerControl -> Aviso(R.drawable.celular_despierto, stringResource(R.string.ofrecer_manejar, view.peer.name), below) {
                    Accion(stringResource(R.string.ofrecer_manejar_si), { actions.answerControl(true) })
                    Accion(stringResource(R.string.nueva_ahora_no), { actions.answerControl(false) })
                }
            }
        }
    }
    asking?.let { action ->
        val restart = action == PowerAction.RESTART
        Dialogo(
            titulo = stringResource(if (restart) R.string.reiniciar_pregunta else R.string.apagar_pregunta, view.peer.name),
            texto = stringResource(if (restart) R.string.reiniciar_aviso else shutdownText(view, helpers)),
            boton = stringResource(if (restart) R.string.reiniciar else R.string.apagar),
            alAceptar = {
                asking = null
                asked.power(action)
            },
            alCerrar = { asking = null },
            // Del color que tendrá el PC después, salvo que no haya vuelta atrás.
            color = when {
                restart -> Mirror.colores.pc
                view.noWayBack -> Mirror.colores.error
                else -> Mirror.colores.dormido
            },
            icono = if (restart) R.drawable.arcilla_reiniciar else R.drawable.arcilla_apagar,
        )
    }
}

/** Alto de la acción principal y de la fila que la sigue: la escena no salta al cambiar de estado. */
internal val MAIN_ACTION = 60.dp
internal val SECONDARY_ACTIONS = ALTO_ACCION

/** Como mucho un botón con volumen. Cuando solo se puede esperar, en su lugar no hay nada que pulsar. */
@Composable
private fun MainAction(view: PcView, actions: HomeActions, modifier: Modifier) {
    val status = view.status
    when {
        view.power is PowerStep.Cancelling -> Espera(stringResource(R.string.cancelando), null, modifier)
        // Para arrepentirse solo hay unos segundos: nada es más urgente.
        view.power?.reversible == true -> BotonPrincipal(stringResource(R.string.cancelar), actions.cancelPower, modifier, Mirror.colores.celular)
        status is PcStatus.Restarting -> Espera(stringResource(R.string.pc_reiniciando), null, modifier)
        // Se puede entrar sin esperar a saber cómo está: la propia conexión lo dirá.
        status is PcStatus.On || status is PcStatus.Searching -> BotonPrincipal(stringResource(R.string.entrar), actions.enter, modifier)
        status == PcStatus.Silent(Silence.PHONE_OFFLINE) ->
            BotonPrincipal(stringResource(R.string.activar_conexion), actions.connectPhone, modifier, Mirror.colores.celular)
        status == PcStatus.Silent(Silence.FORGOTTEN) -> BotonPrincipal(stringResource(R.string.unir_otra_vez), actions.join, modifier)
        status.wakeable && view.canWake -> BotonPrincipal(stringResource(R.string.despertar), actions.wake, modifier, Mirror.colores.celular)
        else -> BotonPrincipal(stringResource(R.string.reintentar), actions.retry, modifier)
    }
}

/** Lo que se lleva esperando desde [since], de segundo en segundo. */
@Composable
internal fun waited(since: Long, now: () -> Now): Long {
    val elapsed by produceState((now().mono - since).coerceAtLeast(0), since) {
        while (true) {
            value = (now().mono - since).coerceAtLeast(0)
            delay(1000 - value % 1000)
        }
    }
    return elapsed
}

/** Bastante más de lo que suele tardar: conviene decir algo antes de darlo por perdido. */
internal fun isLate(elapsed: Long, usual: Long) = usual > 0 && elapsed > usual * 3 / 2

/**
 * Avanza según lo que tardó la última vez. Pasado ese tiempo se frena sin llegar al final:
 * lo único que completa la barra es que el PC conteste.
 */
internal fun wakeProgress(elapsed: Long, usual: Long): Float? {
    if (usual <= 0) return null
    val ratio = elapsed.toFloat() / usual
    return if (ratio <= 1f) 0.85f * ratio else 0.85f + 0.13f * (1f - 1f / ratio)
}

/**
 * Lo que acompaña a la acción principal. Las piezas que mandan sobre el PC no se van cuando no se pueden
 * usar: se apagan en su sitio, salvo que haga falta para otra cosa.
 */
@Composable
private fun SecondaryActions(
    view: PcView, actions: HomeActions, locked: Boolean, scene: EscenaEstado, modifier: Modifier, ask: (PowerAction) -> Unit,
) {
    val status = view.status
    val other = when {
        // Lo que calla puede estar apagado o no: si el botón principal ofrece una cosa, aquí va la otra.
        status is PcStatus.Silent && status.why != Silence.PHONE_OFFLINE && status.why != Silence.FORGOTTEN && view.canWake ->
            if (status.wakeable) R.string.reintentar to actions.retry else R.string.despertar to actions.wake
        status.wakeable && view.strangeNetwork && !view.canWake && view.wakeBlock != WakeBlock.NO_ADDRESS ->
            R.string.estoy_en_casa to actions.atHome
        else -> null
    }
    if (other != null) {
        val (text, action) = other
        return FlowRow(modifier.offset(x = -Tokens.Espacio.e3)) {
            Accion(stringResource(text), action)
            // El PC se despidió, pero la conexión aún no se ha cerrado.
            if (view.connected) Accion(stringResource(R.string.cortar), actions.disconnect)
        }
    }
    val on = status as? PcStatus.On
    // Con una lista de cosas que revisar arriba, no sobra sitio para lo que no se puede usar.
    if (on == null && view.wakeFailure != null && !view.connected) return
    val ready = on != null && (view.power == null || view.power is PowerStep.Refused)
    var padlock by remember { mutableStateOf<Rect?>(null) }
    FilaDeAcciones(modifier.fillMaxWidth()) {
        if (view.connected) AccionArcilla(stringResource(R.string.cortar), R.drawable.arcilla_desconectar, actions.disconnect)
        if (on == null || on.userSession) {
            AccionArcilla(
                stringResource(R.string.bloquear), R.drawable.arcilla_bloquear,
                alPulsar = {
                    // El que se cierre sobre el PC será este. Si lo bloquean desde otro sitio, llega de arriba.
                    scene.sitioCandado = padlock
                    actions.power(PowerAction.LOCK)
                },
                activa = ready && !locked || scene.candadoFuera, fuera = scene.candadoFuera,
                alColocar = {
                    padlock = it
                    if (scene.sitioCandado != null) scene.sitioCandado = it
                },
            )
        }
        AccionArcilla(stringResource(R.string.reiniciar), R.drawable.arcilla_disco_lavanda, { ask(PowerAction.RESTART) }, activa = ready) {
            RestartArrow(turning = status == PcStatus.Restarting || view.power !is PowerStep.Refused && view.power?.action == PowerAction.RESTART)
        }
        AccionArcilla(stringResource(R.string.apagar), R.drawable.arcilla_apagar, { ask(PowerAction.SHUTDOWN) }, activa = ready)
    }
}

/** Da dos vueltas al empezar el reinicio, y se queda quieta. */
@Composable
private fun RestartArrow(turning: Boolean) {
    val turn by animateFloatAsState(if (turning) 720f else 0f, if (turning) tween(1500, easing = SPIN) else snap(), label = "vueltas")
    Image(painterResource(R.drawable.arcilla_flecha), null, Modifier.fillMaxSize().graphicsLayer { rotationZ = turn })
}

private val SPIN = CubicBezierEasing(0.5f, 0f, 0.2f, 1f)

/**
 * Si el candado está puesto. Se cierra cuando el PC dice que se bloqueó, no al pedírselo; y como tarda en
 * volver a contar cómo está, mientras tanto se le cree.
 */
@Composable
private fun locked(view: PcView): Boolean {
    val told = (view.status as? PcStatus.On)?.locked == true
    val asking = view.power?.action == PowerAction.LOCK && view.power !is PowerStep.Refused
    var asked by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf(false) }
    LaunchedEffect(asking, told) {
        if (asking) {
            asked = true
            return@LaunchedEffect
        }
        done = asked && !told && view.power == null
        asked = false
        if (done) delay(BELIEVED_MS)
        done = false
    }
    return told || done && view.status is PcStatus.On
}

/** Algo más de lo que pasa entre dos preguntas al PC. */
private const val BELIEVED_MS = 6500L

internal fun pcFace(view: PcView): Cara = when (val status = view.status) {
    is PcStatus.On -> when {
        view.power is PowerStep.Refused -> Cara.PREOCUPADO
        view.link == Link.BROKEN -> Cara.AUSENTE
        status.noPicture -> Cara.PREOCUPADO
        status.busy -> Cara.FELIZ
        else -> Cara.DESPIERTO
    }
    is PcStatus.Off, is PcStatus.Suspended -> Cara.DORMIDO
    is PcStatus.Starting, PcStatus.Restarting -> Cara.DESPERTANDO
    PcStatus.Searching, is PcStatus.Silent -> Cara.AUSENTE
    is PcStatus.OtherVersion -> if (status.which == Outdated.OTHER) Cara.PREOCUPADO else Cara.DESPIERTO
}

internal fun phoneFace(view: PcView): Cara = when {
    view.status == PcStatus.Silent(Silence.PHONE_OFFLINE) || view.status == PcStatus.OtherVersion(Outdated.THIS) ||
        view.link == Link.BROKEN -> Cara.PREOCUPADO
    view.connected -> Cara.FELIZ
    else -> Cara.DESPIERTO
}
