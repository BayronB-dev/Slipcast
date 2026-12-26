package dev.mirror.app.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.maxLengthTrim
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import dev.mirror.app.Language
import dev.mirror.app.R
import dev.mirror.app.core.AlertsView
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Helper
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PointerMode
import dev.mirror.app.core.Quality
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.clearOfNavigation
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.Dialogo
import dev.mirror.app.ui.componentes.Fila
import dev.mirror.app.ui.componentes.FilaEnlace
import dev.mirror.app.ui.componentes.FilaInterruptor
import dev.mirror.app.ui.componentes.Selector
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.hueco

class SettingsActions(
    val back: () -> Unit = {},
    val update: ((AppSettings) -> AppSettings) -> Unit = {},
    /** Dejar o no que ese PC vea y maneje este celular. */
    val allow: (String, Boolean) -> Unit = { _, _ -> },
    val placeTile: () -> Unit = {},
    val placeWidget: () -> Unit = {},
    val permissions: () -> Unit = {},
    /** Encender o apagar «Notificaciones en el PC», dar el permiso que le falta y elegir qué apps avisan. */
    val alerts: (Boolean) -> Unit = {},
    val alertsPermission: () -> Unit = {},
    val alertApps: () -> Unit = {},
    val pair: () -> Unit = {},
    val select: (String) -> Unit = {},
    val forget: (String) -> Unit = {},
    /** Null: no se ofrece. */
    val becomeHelper: (() -> Unit)? = null,
    val saveReport: () -> Unit = {},
    /** Null: esta app no las lleva dentro. */
    val licenses: (() -> Unit)? = null,
    /** Elegir el idioma. Null: el del celular. */
    val speak: (Language?) -> Unit = {},
)

/**
 * [allowed]: los PC que pueden ver y manejar este celular. [helpers]: cómo están los ayudantes del PC elegido.
 * [model]: cómo se llama este celular si no se le pone nombre. [missing]: permisos que faltan. [lasting]: falso si Android
 * volverá a preguntar para enseñar la pantalla. [alerts]: null si no hay ningún PC al que mandar las notificaciones, y
 * [alertsAllowed], si Android deja leerlas. [tile] y [widget]: el botón de los ajustes rápidos y el de la pantalla de inicio. [newVersion]: lo que se cuenta de la versión nueva;
 * null si nada. [reported]: si el informe se guardó; null mientras no se haya intentado. [language]: el idioma elegido; null, el
 * del celular.
 */
@Composable
fun SettingsScreen(
    settings: AppSettings,
    peers: List<Peer>,
    allowed: Set<String>,
    selected: String?,
    helpers: Map<String, Helper>,
    model: String,
    missing: Int,
    version: String,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
    lasting: Boolean = true,
    alerts: AlertsView? = null,
    alertsAllowed: Boolean = true,
    tile: QuickSpot = QuickSpot.BY_HAND,
    widget: QuickSpot = QuickSpot.BY_HAND,
    newVersion: (@Composable () -> Unit)? = null,
    reported: Boolean? = null,
    language: Language? = null,
) {
    var forgetting by remember { mutableStateOf<Peer?>(null) }
    var naming by rememberSaveable { mutableStateOf(false) }
    var helping by rememberSaveable { mutableStateOf(false) }
    val update = actions.update

    Screen(stringResource(R.string.ajustes), actions.back, modifier) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(Modifier.widthIn(max = 560.dp).clearOfNavigation().padding(bottom = Tokens.Espacio.e5)) {
                Group(R.string.grupo_entrar) {
                    Switch(R.string.entrar_al_abrir, settings.enterOnOpen, R.string.entrar_al_abrir_detalle) { value -> update { it.copy(enterOnOpen = value) } }
                    QuickRow(tile, R.string.entrar_boton, R.string.entrar_boton_detalle, R.string.entrar_boton_a_mano, actions.placeTile)
                    QuickRow(widget, R.string.entrar_widget, R.string.entrar_widget_detalle, R.string.entrar_widget_a_mano, actions.placeWidget)
                }
                Group(R.string.grupo_ver) {
                    Choice(
                        R.string.imagen, settings.quality, { value -> update { it.copy(quality = value) } },
                        Option(Quality.AUTO, R.string.imagen_automatica, R.string.imagen_automatica_detalle),
                        Option(Quality.SPEED, R.string.imagen_fluida, R.string.imagen_fluida_detalle),
                        Option(Quality.SHARP, R.string.imagen_nitida, R.string.imagen_nitida_detalle),
                    )
                    Choice(
                        R.string.cursor, settings.pointerMode, { value -> update { it.copy(pointerMode = value) } },
                        Option(PointerMode.TRACKPAD, R.string.cursor_panel, R.string.cursor_panel_detalle),
                        Option(PointerMode.DIRECT, R.string.cursor_directo, R.string.cursor_directo_detalle),
                    )
                    if (settings.pointerMode == PointerMode.TRACKPAD) {
                        Choice(
                            R.string.velocidad, SPEEDS.minBy { kotlin.math.abs(it - settings.pointerSpeed) },
                            { value -> update { it.copy(pointerSpeed = value) } },
                            Option(SPEEDS[0], R.string.velocidad_lenta), Option(SPEEDS[1], R.string.velocidad_normal), Option(SPEEDS[2], R.string.velocidad_rapida),
                        )
                    }
                    Switch(R.string.sonido, settings.audio) { value -> update { it.copy(audio = value) } }
                    Switch(R.string.portapapeles, settings.shareClipboard, R.string.portapapeles_detalle) { value -> update { it.copy(shareClipboard = value) } }
                    Switch(R.string.desplazamiento, settings.naturalScroll, R.string.desplazamiento_detalle) { value -> update { it.copy(naturalScroll = value) } }
                    Switch(R.string.vibracion, settings.haptics, R.string.vibracion_detalle) { value -> update { it.copy(haptics = value) } }
                    Switch(R.string.datos_conexion, settings.showStats, R.string.datos_conexion_detalle) { value -> update { it.copy(showStats = value) } }
                }
                Group(R.string.grupo_dejar) {
                    for (pc in peers) if (pc.kind == DeviceKind.PC && pc.via == null) key(pc.id) {
                        FilaInterruptor(pc.name, pc.id in allowed, { actions.allow(pc.id, it) }, detalle = stringResource(R.string.dejar_pc))
                    }
                    FilaEnlace(
                        stringResource(R.string.permisos), actions.permissions,
                        detalle = when {
                            missing > 0 -> pluralStringResource(R.plurals.permisos_faltan, missing, missing)
                            else -> stringResource(if (lasting) R.string.permisos_listos else R.string.permiso_por_ahora)
                        },
                    )
                    if (alerts != null) AlertRows(alerts, alertsAllowed, peers, actions)
                }
                Group(R.string.grupo_conexion) {
                    Switch(R.string.solo_casa, settings.lanOnly, R.string.solo_casa_detalle) { value -> update { it.copy(lanOnly = value) } }
                    if (actions.becomeHelper != null) {
                        FilaEnlace(stringResource(R.string.ayudante), { helping = true }, detalle = stringResource(R.string.ayudante_detalle))
                    }
                }
                Group(R.string.grupo_equipos) {
                    FilaEnlace(
                        settings.deviceName.ifBlank { model }, { naming = true },
                        detalle = stringResource(R.string.este_celular), figura = R.drawable.celular_despierto,
                    )
                    for (peer in peers) {
                        if (peer.via == null) PeerRow(peer, peer.id == selected, peers, actions) { forgetting = peer }
                        else HelperRow(peer, helpers[peer.id])
                    }
                    Accion(stringResource(R.string.unir_otro), actions.pair, Modifier.offset(x = Tokens.Espacio.e1), pieza = R.drawable.arcilla_mas)
                }
                Group(stringResource(R.string.version, version)) {
                    newVersion?.invoke()
                    Choice(
                        R.string.idioma, language, actions.speak,
                        Option(null, R.string.idioma_automatico, R.string.idioma_detalle),
                        Option(Language.SPANISH, R.string.idioma_espanol, R.string.idioma_detalle),
                        Option(Language.ENGLISH, R.string.idioma_ingles, R.string.idioma_detalle),
                    )
                    FilaEnlace(
                        stringResource(R.string.informe), actions.saveReport, puesto = reported == true,
                        detalle = stringResource(
                            when (reported) {
                                null -> R.string.informe_detalle
                                true -> R.string.informe_guardado
                                false -> R.string.informe_fallo
                            },
                        ),
                    )
                    if (actions.licenses != null) FilaEnlace(stringResource(R.string.licencias), actions.licenses)
                }
            }
        }
    }

    forgetting?.let { peer ->
        Dialogo(
            stringResource(R.string.olvidar_pregunta, peer.name), stringResource(R.string.olvidar_aviso), stringResource(R.string.olvidar),
            alAceptar = {
                forgetting = null
                actions.forget(peer.id)
            },
            alCerrar = { forgetting = null }, color = Mirror.colores.error, icono = R.drawable.arcilla_olvidar,
        )
    }
    if (naming) {
        NameDialog(settings.deviceName.ifBlank { model }, { naming = false }) { name ->
            naming = false
            update { it.copy(deviceName = name.trim().takeIf { typed -> typed != model }.orEmpty()) }
        }
    }
    if (helping) {
        Dialogo(
            stringResource(R.string.ayudante_pregunta), stringResource(R.string.ayudante_aviso), stringResource(R.string.ayudante_usar),
            alAceptar = {
                helping = false
                actions.becomeHelper?.invoke()
            },
            alCerrar = { helping = false }, icono = R.drawable.arcilla_despertar,
        )
    }
}

/** Las notificaciones de este celular en el PC. Encendidas, dice qué les falta para llegar. */
@Composable
private fun AlertRows(alerts: AlertsView, allowed: Boolean, peers: List<Peer>, actions: SettingsActions) {
    val outdated = peers.find { alerts.on && it.id in alerts.outdated }
    FilaInterruptor(
        stringResource(R.string.notificaciones), alerts.on, actions.alerts,
        detalle = if (outdated != null) stringResource(R.string.notificaciones_version, outdated.name) else stringResource(R.string.notificaciones_detalle),
    )
    if (!alerts.on) return
    if (!allowed) {
        FilaEnlace(stringResource(R.string.notificaciones_permiso), actions.alertsPermission, detalle = stringResource(R.string.notificaciones_permiso_detalle))
    }
    val name = stringResource(R.string.notificaciones_apps)
    val muted = alerts.apps.keys.count { it in alerts.muted }
    when {
        alerts.apps.isEmpty() -> Fila(name, detalle = stringResource(R.string.notificaciones_ninguna_aun))
        muted == 0 -> FilaEnlace(name, actions.alertApps, detalle = stringResource(R.string.notificaciones_todas))
        else -> FilaEnlace(name, actions.alertApps, detalle = pluralStringResource(R.plurals.notificaciones_menos, muted, muted))
    }
}

/** Un acceso de fuera de la app. Ya puesto, sigue llevando a Android: el usuario puede haberlo quitado, o querer otro. */
@Composable
private fun QuickRow(spot: QuickSpot, title: Int, offer: Int, byHand: Int, place: () -> Unit) {
    val name = stringResource(title)
    when (spot) {
        QuickSpot.OFFERED -> FilaEnlace(name, place, detalle = stringResource(offer))
        QuickSpot.PLACED -> FilaEnlace(name, place, detalle = stringResource(R.string.entrar_puesto), puesto = true)
        QuickSpot.BY_HAND -> Fila(name, detalle = stringResource(byHand))
    }
}

private val SPEEDS = listOf(0.7f, 1f, 1.5f)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PeerRow(peer: Peer, selected: Boolean, peers: List<Peer>, actions: SettingsActions, forget: () -> Unit) {
    val several = peers.count { it.kind == DeviceKind.PC } > 1
    val label = stringResource(R.string.olvidar_equipo, peer.name)
    val detail = stringResource(
        when (peer.kind) {
            DeviceKind.PC -> if (several && selected) R.string.equipo_pc_elegido else R.string.equipo_pc
            DeviceKind.PHONE -> R.string.equipo_celular
            DeviceKind.WATCHER -> R.string.equipo_ayudante
        },
    )
    val figure = when (peer.kind) {
        DeviceKind.PC -> R.drawable.pc_despierto
        DeviceKind.PHONE -> R.drawable.celular_despierto
        DeviceKind.WATCHER -> null
    }
    val icon = if (figure == null) R.drawable.ic_televisor else null
    val forgetting = Modifier.semantics { contentDescription = label }
    // Con un solo PC no hay nada que elegir.
    if (several && peer.kind == DeviceKind.PC && !selected) {
        Fila(peer.name, detalle = detail, icono = icon, figura = figure, debajo = {
            // Alineadas con el nombre, no con la figura.
            FlowRow(Modifier.padding(start = 48.dp)) {
                Accion(stringResource(R.string.equipo_pc_elegir), { actions.select(peer.id) })
                Accion(stringResource(R.string.olvidar), forget, forgetting)
            }
        })
    } else {
        Fila(peer.name, detalle = detail, icono = icon, figura = figure) {
            Accion(stringResource(R.string.olvidar), forget, Modifier.offset(x = Tokens.Espacio.e3).then(forgetting))
        }
    }
}

/** Un ayudante que presentó el PC. Aquí no se puede olvidar: quien decide a quién se lo presenta es él. */
@Composable
private fun HelperRow(peer: Peer, helper: Helper?) = Fila(
    peer.name, icono = R.drawable.ic_televisor,
    detalle = stringResource(
        when (helper) {
            Helper.ONLINE -> R.string.equipo_ayudante_en_linea
            Helper.UNABLE -> R.string.equipo_ayudante_no_puede
            Helper.OFFLINE -> R.string.equipo_ayudante_ausente
            Helper.UNKNOWN, Helper.NONE, null -> R.string.equipo_ayudante
        },
    ),
)

@Composable
private fun NameDialog(current: String, onClose: () -> Unit, onSave: (String) -> Unit) {
    val name = rememberTextFieldState(current)
    val focus = remember { FocusRequester() }
    val label = stringResource(R.string.nombre_nuevo)
    Dialogo(label, stringResource(R.string.nombre_guardar), { onSave(name.text.toString()) }, onClose, icono = R.drawable.arcilla_lapiz) {
        BasicTextField(
            name, Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = label },
            inputTransformation = InputTransformation.maxLengthTrim(MAX_NAME),
            textStyle = Mirror.cuerpo.copy(color = Mirror.colores.tinta),
            keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Done),
            onKeyboardAction = { onSave(name.text.toString()) },
            lineLimits = TextFieldLineLimits.SingleLine,
            cursorBrush = SolidColor(Mirror.colores.pc),
            decorator = { field ->
                Box(
                    Modifier.hueco(RoundedCornerShape(Tokens.Radio.ficha), Tokens.Volumen.ficha)
                        .padding(horizontal = Tokens.Espacio.e4, vertical = Tokens.Espacio.e3),
                ) { field() }
            },
        )
        // Dentro del diálogo: fuera, el campo aún no existe y el teclado no se abriría.
        LaunchedEffect(Unit) { focus.requestFocus() }
    }
}

/** El núcleo recorta los nombres a este largo. */
private const val MAX_NAME = 64

@Composable
private fun Group(title: Int, rows: @Composable ColumnScope.() -> Unit) = Group(stringResource(title), rows)

@Composable
private fun Group(title: String, rows: @Composable ColumnScope.() -> Unit) {
    Text(
        title, Modifier.padding(top = Tokens.Espacio.e5, bottom = Tokens.Espacio.e3).semantics { heading() },
        Mirror.colores.tinta, style = Mirror.seccion,
    )
    Column(verticalArrangement = Arrangement.spacedBy(6.dp), content = rows)
}

@Composable
private fun Switch(title: Int, value: Boolean, detail: Int? = null, onChange: (Boolean) -> Unit) =
    FilaInterruptor(stringResource(title), value, onChange, detalle = detail?.let { stringResource(it) })

private class Option<T>(val value: T, val name: Int, val detail: Int? = null)

@Composable
private fun <T> Choice(title: Int, value: T, onChange: (T) -> Unit, vararg options: Option<T>) {
    Fila(
        stringResource(title), detalle = options.find { it.value == value }?.detail?.let { stringResource(it) },
        debajo = { Selector(options.map { it.value to stringResource(it.name) }, value, onChange) },
    )
}
