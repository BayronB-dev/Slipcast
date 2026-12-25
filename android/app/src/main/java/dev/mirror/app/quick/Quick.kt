package dev.mirror.app.quick

import android.content.Context
import android.content.Intent
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import dev.mirror.app.MainActivity
import dev.mirror.app.R
import dev.mirror.app.core.Glance
import dev.mirror.app.core.Mood
import dev.mirror.app.core.Tap
import dev.mirror.app.session.SessionActivity

/** Lo que se abre y lo que se lee fuera de la app: en el aviso, en los ajustes rápidos y en el widget. */
internal object Quick {
    fun enter(context: Context, id: String): Intent =
        Intent(context, SessionActivity::class.java).putExtra(SessionActivity.EXTRA_PEER, id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    fun wake(context: Context): Intent =
        Intent(QuickActivity.WAKE, null, context, QuickActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    /** Igual que el icono de la app: trae al frente lo que hubiera abierto, también una sesión. */
    fun home(context: Context): Intent =
        Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setClass(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    fun open(context: Context, glance: Glance?): Intent = when (glance?.tap) {
        Tap.ENTER -> enter(context, glance.id)
        Tap.WAKE -> wake(context)
        Tap.OPEN, null -> home(context)
    }
}

/** Cómo está el PC, en dos palabras. Null: todavía no hay ninguno. */
@get:StringRes
internal val Mood?.text: Int
    get() = when (this) {
        null, Mood.FORGOTTEN -> R.string.quick_unir
        Mood.CONNECTED -> R.string.quick_conectado
        Mood.AWAKE -> R.string.quick_despierto
        Mood.WAKING -> R.string.quick_despertando
        Mood.RESTARTING -> R.string.pc_reiniciando
        Mood.SUSPENDED -> R.string.quick_suspendido
        Mood.OFF -> R.string.quick_apagado
        Mood.AWAY -> R.string.quick_sin_conexion
        Mood.OUTDATED -> R.string.quick_version
        Mood.UNKNOWN -> R.string.quick_tocar
    }

/** La figura entera del PC con la misma cara que tendría en el inicio. */
@get:DrawableRes
internal val Mood?.figure: Int
    get() = when (this) {
        Mood.CONNECTED -> R.drawable.pc_feliz
        Mood.AWAKE, null -> R.drawable.pc_despierto
        Mood.WAKING, Mood.RESTARTING -> R.drawable.pc_despertando
        Mood.SUSPENDED, Mood.OFF -> R.drawable.pc_dormido
        Mood.AWAY, Mood.UNKNOWN, Mood.FORGOTTEN -> R.drawable.pc_ausente
        Mood.OUTDATED -> R.drawable.pc_preocupado
    }
