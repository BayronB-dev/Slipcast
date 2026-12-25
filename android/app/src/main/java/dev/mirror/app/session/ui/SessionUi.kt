package dev.mirror.app.session.ui

import androidx.annotation.StringRes
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.mirror.app.R
import dev.mirror.app.core.AppSettings
import dev.mirror.app.session.Keys
import dev.mirror.app.session.Latch
import dev.mirror.app.session.ModifierKey
import dev.mirror.app.session.SessionState
import dev.mirror.app.session.Volume
import kotlinx.coroutines.flow.StateFlow

/** Lo que muestran los controles que van sobre la imagen. */
@Stable
class SessionUi(
    val session: StateFlow<SessionState>,
    val settings: StateFlow<AppSettings>,
    val modifiers: StateFlow<Map<ModifierKey, Latch>>,
    val pcName: String,
    tab: TabPlace,
) {
    /** La barra de teclas está a la vista, con el teclado del celular o sin él. */
    var bar by mutableStateOf(false)
    var menu by mutableStateOf(false)
    var tab by mutableStateOf(tab)

    /** El de este celular, lo cambie quien lo cambie. */
    var volume by mutableStateOf(Volume())

    /** Aviso breve que se va solo; null si no hay. */
    var hint by mutableStateOf<Int?>(null)
}

/** Dónde está la pestaña: en qué borde y a qué altura, de 0 a 1, con el celular de pie y tumbado. */
data class TabPlace(val left: Boolean = false, val upright: Float = 0.42f, val sideways: Float = 0.24f)

/** Lo que se puede pedir desde los controles. */
interface SessionActions {
    fun openMenu()
    fun toggleKeyboard()

    /** Solo el teclado del celular; la barra se queda. */
    fun toggleSoftKeyboard()
    fun keyDown(code: Int)
    fun keyUp(code: Int)
    fun latch(modifier: ModifierKey)
    fun run(shortcut: Shortcut)
    fun change(change: (AppSettings) -> AppSettings)

    /** Un paso más o uno menos, como con las teclas del celular. */
    fun volume(up: Boolean)
    fun pickMonitor(index: Int)
    fun turn()
    fun lockPc()
    fun cancelPower()
    fun moveTab(place: TabPlace)
    fun retry()
    fun leave()

    /** Desde qué altura tapa la barra, en píxeles; null si ya no está. */
    fun covered(from: Int?)
}

enum class Shortcut(@param:StringRes val label: Int, vararg val keys: Int) {
    COPY(R.string.atajo_copiar, Keys.CTRL, Keys.C),
    PASTE(R.string.atajo_pegar, Keys.CTRL, Keys.V),
    UNDO(R.string.atajo_deshacer, Keys.CTRL, Keys.Z),
    SWITCH(R.string.atajo_ventana, Keys.ALT, Keys.TAB),
    DESKTOP(R.string.atajo_escritorio, Keys.WIN, Keys.D),
    PASTE_FROM_PHONE(R.string.atajo_pegar_celular),
    START(R.string.atajo_inicio, Keys.WIN),
    TASKS(R.string.atajo_tareas, Keys.CTRL, Keys.SHIFT, Keys.ESC),
    SECURITY(R.string.atajo_seguridad),
}
