package dev.mirror.app

import android.app.Activity
import android.app.LocaleManager
import android.content.Context
import android.content.res.Configuration
import android.os.Build
import android.os.LocaleList
import androidx.activity.ComponentActivity
import androidx.core.content.edit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Los idiomas en que habla Slipcast. Los textos están en `values`, en inglés, que es lo que lee quien no usa el español, y en
 * `values-es`.
 *
 * Desde Android 13 el idioma de cada app lo lleva el sistema: lo guarda, lo pone en todo lo que ella lee y deja cambiarlo
 * también en sus propios ajustes. Antes no existe: lo elegido se guarda aquí, y hay que pedirlo con [spoken] cada vez que se
 * lee un texto fuera de una pantalla.
 */
enum class Language(internal val tag: String) {
    SPANISH("es"), ENGLISH("en");

    internal val configuration: Configuration get() = Configuration().apply { setLocales(LocaleList.forLanguageTags(tag)) }

    companion object {
        private const val CHOSEN = "elegido"

        // Aparte de los demás ajustes: hace falta antes de dibujar nada, y ellos se leen después y en otro hilo.
        private fun store(context: Context) = context.getSharedPreferences("idioma", Context.MODE_PRIVATE)

        private fun of(tag: String?): Language? = entries.find { it.tag == tag }

        /** El que eligió la persona. Null: el del celular. */
        fun chosen(context: Context): Language? =
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) of(store(context).getString(CHOSEN, null))
            else context.getSystemService(LocaleManager::class.java).applicationLocales.let { if (it.isEmpty) null else of(it[0].language) }

        /** [activity]: la pantalla en la que se eligió. Hasta Android 12 vuelve a nacer con él; después lo cambia el sistema. */
        fun choose(activity: Activity, language: Language?) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                activity.getSystemService(LocaleManager::class.java).applicationLocales =
                    if (language == null) LocaleList.getEmptyLocaleList() else LocaleList.forLanguageTags(language.tag)
                return
            }
            store(activity).edit { putString(CHOSEN, language?.tag) }
            review(activity.applicationContext)
            activity.recreate()
        }

        /** Quien lo eligió con Android 12 y después actualizó el celular no tiene que elegirlo otra vez. */
        fun inherit(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
            val before = of(store(context).getString(CHOSEN, null)) ?: return
            if (chosen(context) == null) context.getSystemService(LocaleManager::class.java).applicationLocales = LocaleList.forLanguageTags(before.tag)
            store(context).edit { clear() }
        }

        private val speaking = MutableStateFlow<Language?>(null)

        /**
         * El de los textos que se leen ahora. Las pantallas cambian solas; quien enseña algo fuera de ellas, como un aviso o el
         * widget, lo dice otra vez cuando cambia esto.
         */
        val now: StateFlow<Language?> = speaking.asStateFlow()

        /** Pudo cambiar: porque lo eligió la persona, o porque cambió el del celular. */
        fun review(context: Context) {
            speaking.value = of(context.spoken().getString(R.string.idioma_de_los_textos))
        }
    }
}

/** Este mismo contexto, con los textos en el idioma elegido. No conviene guardarlo: se quedaría con él aunque cambie. */
fun Context.spoken(): Context {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return this
    return Language.chosen(this)?.let(::inLanguage) ?: this
}

/** Este mismo contexto, con los textos en [language], sea cual sea el elegido. */
internal fun Context.inLanguage(language: Language): Context = createConfigurationContext(language.configuration)

/** Una pantalla que habla el idioma elegido. */
abstract class SpokenActivity : ComponentActivity() {
    /** Con el que nació esta pantalla. Desde Android 13, null: se lo pone el sistema. */
    private var born: Language? = null

    override fun attachBaseContext(base: Context) {
        super.attachBaseContext(base)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return
        born = Language.chosen(base)
        // Solo el idioma: el tamaño, la letra y la noche siguen siendo los del celular, también cuando cambien.
        born?.let { applyOverrideConfiguration(it.configuration) }
    }

    override fun onStart() {
        super.onStart()
        // Se eligió otro en Ajustes con esta detrás.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU && Language.chosen(this) != born) recreate()
    }
}
