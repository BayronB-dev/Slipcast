package dev.mirror.app.ui.helper

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.Link
import dev.mirror.app.core.Now
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.WakeBlock
import dev.mirror.app.core.WakeFailure
import dev.mirror.app.ui.SceneAndFacts
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.Steps
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.Aviso
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.Dialogo
import dev.mirror.app.ui.componentes.Espera
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.helperPcText
import dev.mirror.app.ui.helperText
import dev.mirror.app.ui.home.pcFace
import dev.mirror.app.ui.home.wakeProgress
import dev.mirror.app.ui.home.waited
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.wakeFailureText

/** Lo que algún día dejaría a un ayudante sin funcionar aunque hoy esté listo. */
enum class HelperRisk {
    /** No se pudo guardar con qué PC está unido: al reiniciarse lo olvidaría. */
    UNSAVED,
    /** Android puede cerrarlo para ahorrar batería. */
    BATTERY,
    /** Tras un reinicio no arranca hasta que alguien quite el bloqueo de pantalla. */
    LOCKED,
    /** En reposo, este televisor deja sin red a las aplicaciones. */
    STANDBY,
    /** Android detiene las aplicaciones que nadie abre en meses, y a un ayudante no lo abre nadie. */
    UNUSED,
}

class HelperActions(
    val scan: () -> Unit = {},
    val wake: () -> Unit = {},
    val fix: (HelperRisk) -> Unit = {},
    val leave: () -> Unit = {},
)

/**
 * Un equipo que se queda en casa para encender el PC. Todo se alcanza con las flechas de un
 * mando. [canScan]: tiene cámara; un televisor se une por cable o por la red.
 */
@Composable
fun HelperScreen(
    pc: PcView?,
    need: HelperNeed?,
    risk: HelperRisk?,
    television: Boolean,
    canScan: Boolean,
    actions: HelperActions,
    modifier: Modifier = Modifier,
    now: () -> Now,
) {
    var leaving by rememberSaveable { mutableStateOf(false) }
    val status = pc?.status
    Screen(stringResource(R.string.app_name), onBack = null, modifier.then(if (television) TV_EDGES else Modifier)) {
        SceneAndFacts(
            scene = {
                val worried = need == HelperNeed.NETWORK || need == HelperNeed.INTERNET
                if (pc == null) Escena(Cara.DESPIERTO, Cara.DESPIERTO, Link.SEARCHING, it)
                else Escena(pcFace(pc), if (worried) Cara.PREOCUPADO else Cara.DESPIERTO, pc.link, it)
            },
        ) {
            Text(
                if (pc == null) stringResource(R.string.ayudante_unir) else stringResource(R.string.ayudante_cuida, pc.peer.name),
                Modifier.semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo,
            )
            val lines = when {
                pc != null -> listOfNotNull(stringResource(helperText(need)), helperPcText(pc.status, now().wall))
                canScan -> listOf(stringResource(R.string.emparejar_texto))
                else -> listOf(stringResource(R.string.ayudante_unir_texto))
            }
            for (line in lines) {
                Text(
                    line, Modifier.padding(top = Tokens.Espacio.e1).semantics { liveRegion = LiveRegionMode.Polite },
                    Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                )
            }
            if (pc == null && !canScan) Steps(R.string.ayudante_unir_paso_1, R.string.ayudante_unir_paso_2, R.string.ayudante_unir_paso_3)
            // Aunque no sea el Wi-Fi de siempre, este equipo está donde tiene que estar.
            val canWake = pc != null && pc.wakeBlock != WakeBlock.NO_ADDRESS && need != HelperNeed.NETWORK
            if (pc?.wakeFailure != null && status !is PcStatus.On) {
                val unsent = pc.wakeFailure == WakeFailure.UNSENT
                val (problem, checks) = wakeFailureText(pc.copy(wakeDoubtful = false))
                Aviso(R.drawable.pc_preocupado, if (unsent) stringResource(R.string.ayudante_sin_red) else problem, Modifier.padding(top = Tokens.Espacio.e3), checks)
            }

            val main = Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4)
            val first = remember { FocusRequester() }
            val pressable = when {
                pc == null -> canScan
                else -> canWake && pc.status.wakeable
            }
            when {
                pc != null && status is PcStatus.Starting -> {
                    val elapsed = waited(status.since, now)
                    Espera(stringResource(R.string.despertando_segundos, (elapsed / 1000).toInt()), wakeProgress(elapsed, pc.wake?.usualMs ?: 0), main)
                }
                !pressable -> Unit
                pc == null -> BotonPrincipal(stringResource(R.string.unir_escanear), actions.scan, main.focusRequester(first))
                // Sirve también para comprobar, desde el sofá, que el encendido funciona.
                else -> BotonPrincipal(stringResource(R.string.despertar), actions.wake, main.focusRequester(first), Mirror.colores.celular)
            }
            // Lo que no se pudo guardar no se arregla desde ninguna pantalla.
            val fixable = pc != null && risk != null && risk != HelperRisk.UNSAVED
            if (pc != null && risk != null) {
                val words = when (risk) {
                    HelperRisk.UNSAVED -> R.string.aviso_sin_guardar
                    HelperRisk.BATTERY -> R.string.ayudante_bateria
                    HelperRisk.LOCKED -> R.string.ayudante_bloqueo
                    HelperRisk.STANDBY -> R.string.ayudante_reposo
                    HelperRisk.UNUSED -> R.string.ayudante_sin_uso
                }
                Aviso(
                    R.drawable.celular_preocupado, stringResource(words),
                    Modifier.padding(top = Tokens.Espacio.e4).then(if (fixable && !pressable) Modifier.focusRequester(first) else Modifier),
                    alPulsar = if (fixable) ({ actions.fix(risk) }) else null,
                )
            }
            val last = !pressable && !fixable
            Accion(
                stringResource(R.string.ayudante_dejar), { leaving = true },
                Modifier.padding(top = Tokens.Espacio.e2).offset(x = -Tokens.Espacio.e3).then(if (last) Modifier.focusRequester(first) else Modifier),
            )
            // Con un mando no se sabe por dónde empezar si nada tiene el foco.
            LaunchedEffect(pressable, last) { if (television) first.requestFocus() }
        }
    }
    if (leaving) {
        Dialogo(
            stringResource(R.string.ayudante_dejar_pregunta), stringResource(R.string.ayudante_dejar_aviso), stringResource(R.string.ayudante_dejar),
            alAceptar = {
                leaving = false
                actions.leave()
            },
            alCerrar = { leaving = false }, color = Mirror.colores.error, icono = R.drawable.arcilla_desconectar,
        )
    }
}

/** Un televisor que dejó de ser ayudante. No sirve para otra cosa, pero puede volver a serlo. */
@Composable
fun FormerHelperScreen(onReturn: () -> Unit, modifier: Modifier = Modifier) {
    val first = remember { FocusRequester() }
    Screen(stringResource(R.string.app_name), onBack = null, modifier.then(TV_EDGES)) {
        SceneAndFacts(scene = { Escena(Cara.DORMIDO, Cara.DESPIERTO, Link.NONE, it) }) {
            Text(stringResource(R.string.televisor_titulo), Modifier.semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo)
            Text(stringResource(R.string.televisor_texto), Modifier.padding(top = Tokens.Espacio.e1), Mirror.colores.tintaSuave, style = Mirror.cuerpo)
            BotonPrincipal(
                stringResource(R.string.ayudante_usar), onReturn,
                Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4).focusRequester(first), Mirror.colores.celular,
            )
            LaunchedEffect(Unit) { first.requestFocus() }
        }
    }
}

/** En un televisor los bordes de la imagen pueden quedar fuera de la pantalla. */
private val TV_EDGES = Modifier.padding(horizontal = 28.dp, vertical = 27.dp)
