package dev.mirror.app.ui

import android.text.format.DateFormat
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import dev.mirror.app.R
import dev.mirror.app.core.Helper
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.Link
import dev.mirror.app.core.Outdated
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Refusal
import dev.mirror.app.core.Silence
import dev.mirror.app.core.WakeBlock
import dev.mirror.app.core.WakeFailure
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

/** Lo que se lee bajo el nombre del PC. */
@Composable
fun statusText(view: PcView, lanOnly: Boolean, wallNow: Long): String {
    view.power?.let { return stringResource(powerText(it)) }
    return when (val status = view.status) {
        PcStatus.Searching -> stringResource(R.string.pc_buscando)
        is PcStatus.On -> stringResource(
            when {
                view.link == Link.BROKEN -> R.string.enlace_cortado
                view.watching -> R.string.pc_mirando
                view.connected -> linkText(view.link)
                status.busy -> R.string.pc_ocupado
                !status.userSession -> R.string.pc_sin_sesion
                status.locked -> if (status.near) R.string.pc_bloqueado_casa else R.string.pc_bloqueado_fuera
                else -> if (status.near) R.string.pc_despierto_casa else R.string.pc_despierto_fuera
            },
        )
        is PcStatus.Off -> stringResource(R.string.pc_apagado, sinceText(status.since, wallNow))
        is PcStatus.Suspended -> stringResource(R.string.pc_suspendido, sinceText(status.since, wallNow))
        PcStatus.Restarting -> stringResource(R.string.pc_reiniciando_detalle)
        is PcStatus.Starting -> stringResource(
            when {
                view.wake?.helped == true -> R.string.despertando_ayudante
                view.wake?.sent == true -> R.string.despertando_local
                else -> R.string.despertando_enviando
            },
        )
        is PcStatus.Silent -> stringResource(
            when (status.why) {
                Silence.UNKNOWN -> if (lanOnly) R.string.pc_no_responde_solo_casa else R.string.pc_no_responde
                Silence.HOUSE_ALIVE -> R.string.pc_no_responde_hay_corriente
                Silence.HOUSE_SILENT -> R.string.pc_casa_sin_senal
                Silence.PHONE_OFFLINE -> R.string.pc_celular_sin_red
                Silence.MIRROR_CLOSED -> R.string.pc_mirror_cerrado
                Silence.RESTART_STUCK -> R.string.pc_reinicio_largo
                Silence.FORGOTTEN -> R.string.fin_olvidado
            },
        )
        is PcStatus.OtherVersion -> stringResource(otherVersionText(status.which))
    }
}

@StringRes
private fun otherVersionText(which: Outdated) = if (which == Outdated.THIS) R.string.version_celular_antigua else R.string.version_pc_antigua

/**
 * Qué falta para poder encenderlo desde aquí. Null si no viene al caso o si ya se sabe por qué calla.
 * [helpers]: se puede contar con un equipo que lo haga desde casa.
 */
@StringRes
internal fun wakeBlockText(view: PcView, lanOnly: Boolean, helpers: Boolean): Int? {
    val block = view.wakeBlock?.takeIf { view.status.wakeable } ?: return null
    return when {
        block == WakeBlock.NO_ADDRESS -> R.string.encender_sin_direccion
        !helpers -> if (view.strangeNetwork) R.string.encender_otra_red else R.string.encender_desde_casa
        lanOnly -> R.string.encender_solo_casa
        block == WakeBlock.HELPER_UNKNOWN -> R.string.encender_buscando_ayudante
        block == WakeBlock.HELPER_UNABLE -> R.string.encender_ayudante_no_puede
        block == WakeBlock.HELPER_OFFLINE -> R.string.encender_ayudante_ausente.takeIf { view.status != PcStatus.Silent(Silence.HOUSE_SILENT) }
        view.strangeNetwork -> R.string.encender_otra_red_sin_ayudante
        else -> R.string.encender_sin_ayudante
    }
}

/** Qué pasó con el último intento de encenderlo, y lo que conviene revisar. */
@Composable
internal fun wakeFailureText(view: PcView): Pair<String, List<String>> {
    if (view.wakeFailure == WakeFailure.UNSENT) {
        return stringResource(if (view.helper == Helper.NONE) R.string.senal_sin_wifi else R.string.senal_sin_ayudante) to emptyList()
    }
    val checks = listOfNotNull(
        R.string.revisar_corriente,
        R.string.revisar_corte,
        R.string.revisar_cable,
        R.string.revisar_red.takeIf { view.wakeDoubtful },
        R.string.revisar_windows.takeIf { !view.wakeReady },
        R.string.revisar_bios,
    )
    return stringResource(R.string.no_desperto) to checks.map { "\u2022 " + stringResource(it) }
}

/** Lo que se pierde al apagarlo. [helpers]: igual que en [wakeBlockText]. */
@StringRes
internal fun shutdownText(view: PcView, helpers: Boolean): Int = when {
    view.noWayBack && !helpers -> R.string.apagar_sin_vuelta
    view.noWayBack -> when (view.helper) {
        Helper.NONE -> R.string.apagar_sin_ayudante
        Helper.UNABLE -> R.string.apagar_ayudante_no_puede
        else -> R.string.apagar_ayudante_ausente
    }
    // Manda lo probado: lo que cuente el PC son solo indicios.
    view.proven -> R.string.apagar_aviso
    !view.wakeReady -> R.string.apagar_windows_no_listo
    else -> R.string.apagar_sin_probar
}

/** Si un ayudante puede hacer su trabajo o qué se lo impide. */
@StringRes
internal fun helperText(need: HelperNeed?): Int = when (need) {
    null -> R.string.ayudante_en_linea
    HelperNeed.PC -> R.string.ayudante_unir
    HelperNeed.NETWORK -> R.string.ayudante_sin_red
    HelperNeed.CONNECTING -> R.string.ayudante_conectando
    HelperNeed.INTERNET -> R.string.ayudante_sin_internet
    HelperNeed.PHONE -> R.string.ayudante_sin_celular
}

/** Cómo está el PC, contado por su ayudante. Mientras despierta lo dice el propio botón. */
@Composable
internal fun helperPcText(status: PcStatus, wallNow: Long): String? = when (status) {
    PcStatus.Searching -> stringResource(R.string.ayudante_pc_buscando)
    is PcStatus.On -> stringResource(R.string.ayudante_pc_despierto)
    is PcStatus.Off -> stringResource(R.string.ayudante_pc_apagado, sinceText(status.since, wallNow))
    is PcStatus.Suspended -> stringResource(R.string.ayudante_pc_suspendido, sinceText(status.since, wallNow))
    PcStatus.Restarting -> stringResource(R.string.ayudante_pc_reiniciando)
    // Si el que no tiene red es este equipo, eso ya se dice, y del PC no se sabe nada.
    is PcStatus.Silent -> if (status.why == Silence.PHONE_OFFLINE) null else stringResource(R.string.ayudante_pc_calla)
    is PcStatus.OtherVersion -> stringResource(otherVersionText(status.which))
    is PcStatus.Starting -> null
}

@StringRes
private fun linkText(link: Link): Int = when (link) {
    Link.HOME -> R.string.enlace_casa
    Link.RELAY -> R.string.enlace_rele
    else -> R.string.enlace_directo
}

@StringRes
private fun powerText(step: PowerStep): Int = when (step) {
    is PowerStep.Asked -> when (step.action) {
        PowerAction.SHUTDOWN -> R.string.pidiendo_apagar
        PowerAction.RESTART -> R.string.pidiendo_reiniciar
        PowerAction.SUSPEND -> R.string.pidiendo_suspender
        PowerAction.LOCK -> R.string.pidiendo_bloquear
    }
    is PowerStep.Accepted -> when (step.action) {
        PowerAction.SHUTDOWN -> R.string.se_apagara
        PowerAction.RESTART -> R.string.se_reiniciara
        PowerAction.SUSPEND -> R.string.se_suspendera
        PowerAction.LOCK -> R.string.se_bloqueara
    }
    is PowerStep.Cancelling -> R.string.cancelando_detalle
    is PowerStep.Refused -> when (step.why) {
        Refusal.NO_ANSWER -> R.string.energia_sin_respuesta
        Refusal.UNSUPPORTED -> R.string.energia_no_permitido
        Refusal.FAILED -> R.string.energia_fallo
        Refusal.TOO_LATE -> R.string.energia_tarde
        Refusal.CANCEL_UNHEARD -> R.string.energia_cancelar_sin_respuesta
    }
}

/** Por qué no se unieron y qué hacer. Vale para el código, para las cifras y para el cable. */
@StringRes
internal fun pairingErrorText(error: PairingError): Int = when (error) {
    PairingError.NOT_AN_INVITE -> R.string.error_no_es_mirror
    PairingError.CORRUPT -> R.string.error_codigo_danado
    PairingError.EXPIRED -> R.string.error_sin_aceptar
    PairingError.TOO_MANY_ATTEMPTS -> R.string.error_intentos
    PairingError.NO_ANSWER -> R.string.error_sin_respuesta
    PairingError.OTHER_NETWORK -> R.string.error_otra_red
    PairingError.DECLINED -> R.string.error_no_aceptado
    PairingError.WRONG_DIGITS -> R.string.error_numero
    PairingError.OUTDATED -> R.string.error_version
}

@Composable
private fun sinceText(then: Long, now: Long): String {
    val hours24 = DateFormat.is24HourFormat(LocalContext.current)
    val (text, value) = since(then, now, ZoneId.systemDefault(), hours24, spokenLocale(), stringResource(R.string.desde_dia))
    return stringResource(text, value)
}

/**
 * El idioma de los textos, con el país que diga el celular. No basta con el primero de su lista: quien lo tiene en francés lee
 * el inglés, y la fecha no debe mezclarse.
 */
@Composable
private fun spokenLocale(): Locale {
    val language = stringResource(R.string.idioma_de_los_textos)
    val known = LocalConfiguration.current.locales
    return List(known.size(), known::get).find { it.language == language } ?: Locale.forLanguageTag(language)
}

/**
 * Completa «Apagado desde …»: la 1:05, las 22:40, ayer a las 22:40 o el 20 de diciembre. [day]: cómo se escribe un día en
 * ese idioma.
 */
internal fun since(then: Long, now: Long, zone: ZoneId, hours24: Boolean, locale: Locale, day: String): Pair<Int, String> {
    val time = Instant.ofEpochMilli(then).atZone(zone)
    val today = Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
    val days = ChronoUnit.DAYS.between(time.toLocalDate(), today)
    if (days !in 0..1) return R.string.desde_el to DateTimeFormatter.ofPattern(day, locale).format(time)
    val hour = DateTimeFormatter.ofPattern(if (hours24) "H:mm" else "h:mm a", locale).format(time)
    val one = if (hours24) time.hour == 1 else time.hour % 12 == 1
    return when {
        days == 0L -> if (one) R.string.desde_la else R.string.desde_las
        else -> if (one) R.string.desde_ayer_la else R.string.desde_ayer_las
    } to hour
}
