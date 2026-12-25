package dev.mirror.app.ui.settings

import androidx.activity.compose.LocalActivity
import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.mirror.app.R
import dev.mirror.app.core.Closures
import dev.mirror.app.core.Link
import dev.mirror.app.service.Brand
import dev.mirror.app.service.Permission
import dev.mirror.app.service.Permissions
import dev.mirror.app.service.PermissionsState
import dev.mirror.app.ui.SceneAndFacts
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.componentes.pulsable
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.hueco

/** Android no dice si tiene bloqueado el interruptor de accesibilidad: se nota en que la persona fue a activarlo y no pudo. */
private enum class Lock { UNKNOWN, TRYING, LOCKED }

/** [PermissionsScreen], y lo que hace cada botón. */
@Composable
internal fun PermissionsPlace(granted: PermissionsState, brand: Brand, closures: Closures, onBack: () -> Unit) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    var lock by rememberSaveable { mutableStateOf(Lock.UNKNOWN) }
    // Con ir a los ajustes ya no se le avisa más, pero sus pasos siguen aquí hasta que salga: hay quien vuelve a leerlos.
    // Los últimos, para no tapar otra cosa que falte.
    var attended by rememberSaveable { mutableStateOf(false) }
    val state = if (attended) granted.copy(stay = false) else granted
    LifecycleResumeEffect(Unit) {
        // Si figura como activada, la dejaron: solo tarda en ponerse en marcha.
        if (lock == Lock.TRYING) lock = if (Permissions.accessibilityRequested(context)) Lock.UNKNOWN else Lock.LOCKED
        onPauseOrDispose {}
    }
    LaunchedEffect(state.accessibility) { if (state.accessibility) lock = Lock.UNKNOWN }
    PermissionsScreen(
        state, Permissions.relevant(state, brand).sortedBy { attended && it == Permission.STAY }, { Permissions.canFixHere(state, it) },
        onFix = { permission ->
            activity?.let {
                val locked = permission == Permission.ACCESSIBILITY && lock == Lock.LOCKED
                lock = if (permission == Permission.ACCESSIBILITY && !locked && Permissions.canBeLocked) Lock.TRYING else Lock.UNKNOWN
                if (permission == Permission.STAY) {
                    attended = true
                    closures.attended()
                }
                if (locked) Permissions.openInfo(it) else Permissions.fix(it, permission)
                // Los que se conceden sin salir de la app no provocan otro aviso.
                Permissions.refresh(it)
            }
        },
        onBack, brand = brand, locked = lock == Lock.LOCKED,
    )
}

/** Los que faltan y puede dar el usuario. El que solo da el cable no cuenta, ni los opcionales: son una comodidad. */
internal fun missingHere(state: PermissionsState, relevant: List<Permission>, canFixHere: (Permission) -> Boolean) =
    relevant.filter { !it.optional && !state[it] && canFixHere(it) }

/** Para qué sirve, o cómo se da. */
@Composable
private fun why(permission: Permission, brand: Brand, locked: Boolean): String = when {
    locked -> brand.restricted
    permission == Permission.STAY -> brand.stay?.text
    permission == Permission.WINDOWS -> brand.windows?.text
    else -> permission.detail?.let { stringResource(it) }
}.orEmpty()

/**
 * Lo que falta para que el PC maneje este celular: una cosa cada vez, con su botón. En la lista se
 * puede pulsar cualquiera de las que faltan, por si la primera no se quiere o no se puede dar.
 * [brand]: dice cómo se dan los que son cosa suya. [locked]: Android tiene bloqueado el interruptor de accesibilidad, y
 * se desbloquea en la información de la app.
 */
@Composable
fun PermissionsScreen(
    state: PermissionsState,
    relevant: List<Permission>,
    canFixHere: (Permission) -> Boolean,
    onFix: (Permission) -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    brand: Brand = Brand(),
    locked: Boolean = false,
) {
    val next = missingHere(state, relevant, canFixHere).firstOrNull()
    val unlock = locked && next == Permission.ACCESSIBILITY
    // No queda nada que hacer, pero no se podrá manejar: se dice por qué.
    val shielded = next == null && state.shielded && !state.accessibility
    Screen(stringResource(R.string.permisos), onBack, modifier) {
        SceneAndFacts(
            smallestScene = 150.dp,
            scene = {
                Escena(
                    Cara.DESPIERTO, if (next == null) Cara.FELIZ else Cara.PREOCUPADO,
                    if (next == null) Link.HOME else Link.NONE, it.padding(bottom = Tokens.Espacio.e2),
                )
            },
        ) {
            // Con cada permiso cambia lo que se dice: la escena crece o encoge con ello, sin saltos.
            Column(
                Modifier.fillMaxWidth().animateContentSize(tween(Tokens.Movimiento.APARECER_MS))
                    .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
            ) {
                Text(
                    stringResource(next?.title ?: if (shielded) Permission.ACCESSIBILITY.title else R.string.permisos_titulo),
                    Modifier.semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo,
                )
                Text(
                    if (next != null) why(next, brand, unlock)
                    else stringResource(if (shielded) R.string.permiso_protegido_detalle else R.string.permisos_completos),
                    Modifier.padding(top = Tokens.Espacio.e1), Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                )
            }
            AnimatedVisibility(next != null, enter = fadeIn() + expandVertically(clip = false), exit = fadeOut(tween(90)) + shrinkVertically(clip = false)) {
                BotonPrincipal(
                    stringResource(if (unlock) R.string.permisos_informacion else R.string.permisos_activar), { next?.let(onFix) },
                    Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4), Mirror.colores.celular,
                )
            }
            Column(
                Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e5)
                    .background(Mirror.colores.velada, RoundedCornerShape(Tokens.Radio.fila)).padding(vertical = Tokens.Espacio.e2),
            ) {
                for (permission in relevant) {
                    PermissionRow(permission, state[permission], canFixHere(permission)) { onFix(permission) }
                }
            }
        }
    }
}

@Composable
private fun PermissionRow(permission: Permission, granted: Boolean, fixable: Boolean, onFix: () -> Unit) {
    val word = stringResource(
        when {
            granted -> R.string.permiso_concedido
            permission.optional -> R.string.permiso_opcional
            else -> R.string.permiso_pendiente
        },
    )
    val touch = remember { MutableInteractionSource() }
    val press = if (granted || !fixable) Modifier
    else Modifier.pulsable(touch).clickable(touch, indication = null, role = Role.Button, onClick = onFix)
    Row(
        press.fillMaxWidth().padding(horizontal = Tokens.Espacio.e4, vertical = Tokens.Espacio.e2)
            .semantics(mergeDescendants = true) { stateDescription = word },
        Arrangement.spacedBy(Tokens.Espacio.e3), Alignment.CenterVertically,
    ) {
        IconoArcilla(icon(permission), lado = 44.dp)
        Column(Modifier.weight(1f)) {
            Text(stringResource(permission.title), color = Mirror.colores.tinta, style = Mirror.accion)
            val note = when {
                // Nunca llega a ser lo que toca arriba, y antes de la pregunta de Android conviene saber para qué es.
                permission.optional && !granted && permission.detail != null -> "$word. ${stringResource(permission.detail)}"
                granted || fixable -> word
                permission == Permission.SECURE_SETTINGS -> stringResource(R.string.permisos_por_cable)
                else -> stringResource(R.string.permiso_protegido)
            }
            Text(note, color = Mirror.colores.tintaSuave, style = Mirror.nota)
        }
        Mark(granted)
    }
}

@DrawableRes
private fun icon(permission: Permission): Int = when (permission) {
    Permission.ACCESSIBILITY -> R.drawable.arcilla_puntero
    Permission.STAY -> R.drawable.arcilla_despertar
    Permission.CAPTURE -> R.drawable.arcilla_camara
    Permission.WINDOWS -> R.drawable.arcilla_bloquear
    Permission.KEYBOARD -> R.drawable.arcilla_teclado
    Permission.SOUND -> R.drawable.arcilla_sonido
    Permission.NOTIFICATIONS -> R.drawable.arcilla_campana
    Permission.BATTERY -> R.drawable.arcilla_bateria
    Permission.SECURE_SETTINGS -> R.drawable.arcilla_permisos
}

/** Mientras falta, un hueco; al concederlo, la ficha cae en él. */
@Composable
private fun Mark(granted: Boolean) {
    val landed = animateFloatAsState(if (granted) 1f else 0f, spring(0.45f, 380f), label = "marca")
    Box(Modifier.size(34.dp), Alignment.Center) {
        Box(Modifier.size(27.dp).hueco(CircleShape, Tokens.Volumen.ficha))
        if (granted) {
            IconoArcilla(
                R.drawable.arcilla_ok,
                Modifier.graphicsLayer {
                    scaleX = landed.value
                    scaleY = landed.value
                },
                34.dp,
            )
        }
    }
}
