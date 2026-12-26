package dev.mirror.app.ui.settings

import android.app.Activity
import androidx.activity.compose.LocalActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.mirror.app.Language

/** El idioma elegido, y cómo elegir otro. [activity] es null solo en una vista previa. */
@Stable
class ChosenLanguage(private val activity: Activity?) {
    /** Null: el del celular. */
    var now by mutableStateOf(activity?.let(Language::chosen))
        private set

    fun refresh() {
        now = activity?.let(Language::chosen)
    }

    /** La ficha corre aunque sea el que ya se leía: entonces Android no cambia nada, ni avisa. */
    fun choose(language: Language?) {
        now = language
        activity?.let { Language.choose(it, language) }
    }
}

@Composable
internal fun rememberChosenLanguage(): ChosenLanguage {
    val activity = LocalActivity.current
    val language = remember(activity) { ChosenLanguage(activity) }
    // Desde Android 13 también se elige en sus ajustes, con esta pantalla detrás o al lado.
    LifecycleResumeEffect(language, LocalConfiguration.current.locales) {
        language.refresh()
        onPauseOrDispose {}
    }
    return language
}
