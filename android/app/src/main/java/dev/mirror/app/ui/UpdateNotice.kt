package dev.mirror.app.ui

import android.os.Build
import androidx.annotation.DrawableRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import dev.mirror.app.R
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.Aviso

class UpdateActions(
    val start: () -> Unit = {},
    val cancel: () -> Unit = {},
    val later: () -> Unit = {},
    /** Llevar a la pantalla de Android donde se permite. */
    val permit: () -> Unit = {},
    /** Volver a abrir lo que quiere preguntar Android. */
    val confirm: () -> Unit = {},
)

/** Lo que se cuenta y lo que se puede tocar. El primer botón es siempre el que sigue adelante. */
private class Told(@param:DrawableRes val figure: Int, val title: Int, val details: List<String> = emptyList(), vararg val buttons: Pair<Int, () -> Unit>)

/**
 * La versión nueva que lleva el PC: ofrecerla, cómo va y, si no pudo ser, por qué. [advice]: qué hacer en un celular de
 * esta marca cuando no deja instalarla; null si no se sabe. [inSettings]: ahí se ofrece siempre, y no hay un «Ahora no».
 */
@Composable
fun UpdateNotice(update: Update, actions: UpdateActions, modifier: Modifier = Modifier, advice: String? = null, inSettings: Boolean = false) {
    val told = tell(update, actions, advice, inSettings)
    Aviso(told.figure, stringResource(told.title), modifier, told.details, respuestas = if (told.buttons.isEmpty()) null else ({
        for ((text, action) in told.buttons) Accion(stringResource(text), action)
    }))
}

@Composable
private fun tell(update: Update, actions: UpdateActions, advice: String?, inSettings: Boolean): Told {
    val go = R.string.nueva_actualizar to actions.start
    val notNow = R.string.nueva_ahora_no to actions.later
    return when (update) {
        is Update.Offered -> Told(
            R.drawable.pareja, R.string.nueva, listOf(stringResource(R.string.nueva_detalle)), *(if (inSettings) arrayOf(go) else arrayOf(go, notNow)),
        )
        is Update.Fetching -> Told(
            R.drawable.pareja, R.string.nueva_trayendo,
            if (update.size == 0L) emptyList() else listOf(stringResource(R.string.nueva_trayendo_detalle, megabytes(update.received), megabytes(update.size))),
            R.string.cancelar to actions.cancel,
        )
        // Fue a permitirlo y no pudo: lo impide algo de su marca, y se sabe cómo quitarlo.
        is Update.Permission -> if (update.tried && advice != null) {
            Told(R.drawable.celular_preocupado, R.string.nueva_bloqueada, listOf(advice), R.string.nueva_actualizar to actions.permit, notNow)
        } else {
            val details = mutableListOf(stringResource(R.string.nueva_permiso_detalle))
            // Android 11 cierra la app al cambiarlo.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) details += stringResource(R.string.nueva_permiso_cierra)
            Told(R.drawable.celular_preocupado, R.string.nueva_permiso, details, R.string.nueva_permiso_abrir to actions.permit, notNow)
        }
        Update.Installing -> Told(R.drawable.celular_despierto, R.string.nueva_instalando)
        is Update.Confirm -> Told(R.drawable.celular_despierto, R.string.nueva_instalando, emptyList(), R.string.nueva_actualizar to actions.confirm, notNow)
        is Update.Failed -> failed(update.why, advice, go, notNow)
    }
}

@Composable
private fun failed(why: UpdateProblem, advice: String?, go: Pair<Int, () -> Unit>, notNow: Pair<Int, () -> Unit>): Told {
    val worried = R.drawable.celular_preocupado
    // Donde queda el cable, repetirlo aquí no serviría de nada.
    fun stuck(title: Int, general: String) =
        if (advice != null) Told(worried, title, listOf(advice), go, notNow)
        else Told(worried, title, listOf(general), R.string.nueva_entendido to notNow.second)
    return when (why) {
        UpdateProblem.PC_GONE -> Told(R.drawable.pc_ausente, R.string.nueva_pc_calla, listOf(stringResource(R.string.nueva_pc_calla_detalle)), go, notNow)
        UpdateProblem.CUT -> Told(R.drawable.celular_despierto, R.string.nueva_cortada, listOf(stringResource(R.string.nueva_cortada_detalle)), go, notNow)
        UpdateProblem.NO_SPACE -> Told(worried, R.string.nueva_sin_espacio, listOf(stringResource(R.string.nueva_sin_espacio_detalle)), go, notNow)
        UpdateProblem.REFUSED -> Told(R.drawable.celular_despierto, R.string.nueva_rechazada, listOf(stringResource(R.string.nueva_rechazada_detalle)), go, notNow)
        UpdateProblem.BLOCKED -> stuck(R.string.nueva_bloqueada, stringResource(R.string.nueva_bloqueada_detalle))
        UpdateProblem.UNKNOWN -> stuck(R.string.nueva_fallo, stringResource(R.string.nueva_fallo_detalle))
    }
}

/** De los que cuenta Android: de mil en mil. */
private fun megabytes(bytes: Long) = ((bytes + 500_000) / 1_000_000).toInt()
