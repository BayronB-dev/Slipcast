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
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.traversalIndex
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
import dev.mirror.app.ui.Steps
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.ConControl
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.componentes.pulsable
import dev.mirror.app.ui.componentes.sinPartir
import dev.mirror.app.ui.edgeToEdge
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escena
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.hueco

/**
 * [PermissionsScreen], y lo que hace cada botón. [chosen]: el permiso por el que se llegó o, de los que Android puede tener
 * bloqueados, el último que se pidió: va antes que los demás que falten. [turnOnAlerts]: encender «Notificaciones en el
 * PC», que es lo primero para que su permiso sirva de algo.
 */
@Composable
internal fun PermissionsPlace(
    granted: PermissionsState, brand: Brand, closures: Closures, onBack: () -> Unit,
    chosen: Permission? = null, onChoose: (Permission) -> Unit = {}, turnOnAlerts: () -> Unit = {},
) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    // Con ir a los ajustes ya no se le avisa más, pero sus pasos siguen aquí hasta que salga: hay quien vuelve a leerlos.
    // Los últimos, para no tapar otra cosa que falte.
    var attended by rememberSaveable { mutableStateOf(false) }
    val state = if (attended) granted.copy(stay = false) else granted
    // Android no dice si los tiene bloqueados: se nota en que la persona fue a activarlo y volvió sin conseguirlo.
    var step by rememberSaveable { mutableIntStateOf(TRY) }
    var away by rememberSaveable { mutableStateOf(false) }
    // El desbloqueo es de la app entera: si ya tiene uno, lo normal es que no lo esté.
    val unlocked = Permission.entries.any { it.restricted && state[it] }
    val asked by rememberUpdatedState(chosen)
    LifecycleResumeEffect(Unit) {
        if (away) {
            away = false
            val given = asked?.let { Permissions.activated(context, it) } == true
            // Tras permitirlo hay que volver a intentarlo. Si tampoco así, es que no llegó a permitirlo.
            // Que ya tenga otro no dice nada: al actualizar con un APK descargado, Android vuelve a bloquear los que falten.
            step = if (given) TRY else if (step == ALLOW) AGAIN else ALLOW
        }
        onPauseOrDispose {}
    }
    LaunchedEffect(unlocked) { if (unlocked) step = TRY }
    PermissionsScreen(
        state, Permissions.relevant(state, brand).sortedBy { attended && it == Permission.STAY }, { Permissions.canFixHere(state, it) },
        onFix = { permission ->
            if (permission.restricted) onChoose(permission)
            if (permission == Permission.ALERTS && !state.alertsWanted) turnOnAlerts()
            else activity?.let {
                away = permission.restricted && Permissions.canBeLocked
                if (permission == Permission.STAY) {
                    attended = true
                    closures.attended()
                }
                if (away && step == ALLOW) Permissions.openInfo(it) else Permissions.fix(it, permission)
                // Los que se conceden sin salir de la app no provocan otro aviso.
                Permissions.refresh(it)
            }
        },
        onBack, brand = brand, chosen = chosen,
        // Por el cable ya quedó permitido. Si aun así no se puede, los pasos hacen falta igual.
        step = step.takeIf { Permissions.canBeLocked && (it != TRY || !unlocked && !state.secureSettings) },
    )
}

/** Los pasos de [Brand.restricted]: intentarlo, permitirlo en la información de la app y volver a intentarlo. */
internal const val TRY = 1
internal const val ALLOW = 2
internal const val AGAIN = 3

/** Los que faltan y puede dar el usuario. El que solo da el cable no cuenta, ni los opcionales: son una comodidad. */
internal fun missingHere(state: PermissionsState, relevant: List<Permission>, canFixHere: (Permission) -> Boolean) =
    relevant.filter { state.needs(it) && canFixHere(it) }

/** Para qué sirve, o cómo se da. */
@Composable
private fun why(permission: Permission, brand: Brand): String = when (permission) {
    Permission.STAY -> brand.stay?.text
    Permission.WINDOWS -> brand.windows?.text
    else -> permission.detail?.let { stringResource(it) }
}.orEmpty()

/**
 * Lo que falta para que el PC maneje este celular: una cosa cada vez, con su botón, que no se mueve de abajo. En la lista
 * se puede pulsar cualquiera de las que faltan, por si la primera no se quiere o no se puede dar. [brand]: dice cómo se
 * dan los que son cosa suya. [chosen]: el que va primero si falta. [step]: por cuál va de los pasos de los que Android
 * bloquea; null si no hacen falta.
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
    chosen: Permission? = null,
    step: Int? = null,
) {
    val missing = missingHere(state, relevant, canFixHere)
    val next = chosen?.takeIf { it in missing } ?: missing.firstOrNull()
    val guide = step?.takeIf { next?.restricted == true && brand.restricted.isNotEmpty() }
    // No queda nada que hacer, pero no se podrá manejar: se dice por qué.
    val shielded = next == null && state.shielded && !state.accessibility
    Screen(stringResource(R.string.permisos), onBack, modifier.semantics { isTraversalGroup = true }) {
        SceneAndFacts(
            // Con pasos que leer y poco sitio, la escena cede el suyo: el que toca debe asomar sin desplazar nada.
            smallestScene = 150.dp, sceneShare = if (guide != null) 0.25f else 1f,
            pinned = {
                AnimatedVisibility(next != null, enter = fadeIn() + expandVertically(clip = false), exit = fadeOut(tween(90)) + shrinkVertically(clip = false)) {
                    BotonPrincipal(
                        stringResource(if (guide == ALLOW) R.string.permisos_informacion else R.string.permisos_activar), { next?.let(onFix) },
                        Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e3, bottom = Tokens.Espacio.e4), Mirror.colores.celular,
                    )
                }
            },
            scene = {
                Escena(
                    Cara.DESPIERTO, if (next == null) Cara.FELIZ else Cara.PREOCUPADO,
                    if (next == null) Link.HOME else Link.NONE, it.padding(bottom = Tokens.Espacio.e2),
                )
            },
        ) {
            // Con cada permiso cambia lo que se dice: la escena crece o encoge con ello, sin saltos.
            Column(Modifier.fillMaxWidth().edgeToEdge(Modifier.animateContentSize(tween(Tokens.Movimiento.APARECER_MS)))) {
                Column(Modifier.semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }) {
                    Text(
                        stringResource(next?.title ?: if (shielded) Permission.ACCESSIBILITY.title else R.string.permisos_titulo),
                        Modifier.semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo,
                    )
                    if (guide == null) Text(
                        when {
                            next != null -> why(next, brand)
                            shielded -> stringResource(R.string.permiso_protegido_detalle)
                            state.lasting -> stringResource(R.string.permisos_completos)
                            else -> "${stringResource(R.string.permiso_por_ahora)}. ${stringResource(R.string.permiso_captura_detalle)}"
                        },
                        Modifier.padding(top = Tokens.Espacio.e1), Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                    )
                }
                if (guide != null) {
                    Steps(brand.restricted, guide)
                    Text(stringResource(R.string.permisos_con_cable), color = Mirror.colores.tintaSuave, style = Mirror.nota)
                }
            }
            Column(
                // El lector de pantalla llega antes al botón que a la lista, como quien mira.
                Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e5).semantics { isTraversalGroup = true; traversalIndex = 1f }
                    .background(Mirror.colores.velada, RoundedCornerShape(Tokens.Radio.fila)).padding(vertical = Tokens.Espacio.e2),
            ) {
                for (permission in relevant) {
                    PermissionRow(permission, state, canFixHere(permission)) { onFix(permission) }
                }
            }
        }
    }
}

@Composable
private fun PermissionRow(permission: Permission, state: PermissionsState, fixable: Boolean, onFix: () -> Unit) {
    val granted = state[permission]
    val optional = !granted && !state.needs(permission)
    val word = stringResource(
        when {
            granted && permission == Permission.CAPTURE && !state.lasting -> R.string.permiso_por_ahora
            granted -> R.string.permiso_concedido
            optional -> R.string.permiso_opcional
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
        val title = stringResource(permission.title)
        val note = when {
            // Nunca llega a ser lo que toca arriba, y antes de la pregunta de Android conviene saber para qué es.
            optional && permission.detail != null -> "$word. ${stringResource(permission.detail)}"
            granted || fixable -> word
            else -> stringResource(R.string.permiso_protegido)
        }
        ConControl({ Mark(granted) }, Modifier.weight(1f)) {
            Column {
                Text(title, Modifier.sinPartir(title, Mirror.accion), Mirror.colores.tinta, style = Mirror.accion)
                Text(note, Modifier.sinPartir(note, Mirror.nota), Mirror.colores.tintaSuave, style = Mirror.nota)
            }
        }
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
    Permission.ALERTS -> R.drawable.arcilla_hoja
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
