package dev.mirror.app.control

import android.accessibilityservice.AccessibilityService
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings.Secure
import android.util.Log
import android.view.KeyEvent
import android.view.inputmethod.InputMethodManager
import androidx.core.content.edit
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.service.Permissions

/**
 * Escribe en el campo con el foco. Desde Android 13 lo hace la accesibilidad; antes hace falta
 * [RemoteIme], que ocupa el sitio del teclado del usuario solo mientras se maneja desde el PC.
 * Todo desde el hilo principal.
 */
internal class RemoteKeyboard(private val context: Context, private val onCopied: (String) -> Unit) : RemoteIme.Client {
    private val main = Handler(Looper.getMainLooper())
    private val saved = context.getSharedPreferences("teclado", Context.MODE_PRIVATE)
    private val own = RemoteIme.id(context)

    /** Lo que espera a que el teclado propio esté listo. */
    private val waiting = ArrayDeque<(Editor) -> Unit>()
    private val giveUp = Runnable(waiting::clear)

    /** Quien tiene el celular en la mano pidió su teclado. */
    private var declined = false

    init {
        RemoteIme.client = this
    }

    fun type(text: String) {
        declined = false
        withEditor { it.type(text) }
    }

    fun press(action: KeyAction) = when (action) {
        is KeyAction.Press -> if (!withEditor { it.press(action.keyCode, action.meta) }) navigate(action.keyCode) else Unit
        is KeyAction.Edit -> edit(action.action)
        KeyAction.Enter -> if (!withEditor { it.enter() }) navigate(KeyEvent.KEYCODE_ENTER) else Unit
        KeyAction.Back -> Unit
    }

    /**
     * El PC empieza a manejar. Cambiar aquí el teclado, y no al escribir, evita que el del usuario
     * tape media pantalla al tocar un campo y que se retrasen las primeras letras.
     */
    fun begin() {
        if (needsOwnKeyboard && !declined) activate()
    }

    /** Devuelve el teclado del usuario, también si quedó puesto el propio de otra vez. */
    fun end() {
        declined = false
        waiting.clear()
        if (needsOwnKeyboard) restore() else fold(false)
    }

    /**
     * Aparta el teclado de la pantalla: desde Android 13 no hace falta para escribir desde el PC y
     * tapa media imagen. Si la accesibilidad se corta, Android lo devuelve por su cuenta.
     */
    fun fold(on: Boolean) {
        if (needsOwnKeyboard) return
        val mode = if (on) AccessibilityService.SHOW_MODE_HIDDEN else AccessibilityService.SHOW_MODE_AUTO
        InputService.current.value?.softKeyboardController?.setShowMode(mode)
    }

    fun close() {
        end()
        if (RemoteIme.client === this) RemoteIme.client = null
    }

    override fun ready() {
        // Tras avisar, Android todavía tiene que terminar de asociar el campo.
        main.post {
            val editor = RemoteIme.instance?.editor() ?: return@post
            main.removeCallbacks(giveUp)
            while (true) (waiting.removeFirstOrNull() ?: break)(editor)
        }
    }

    override fun leave() {
        declined = true
        waiting.clear()
        restore()
    }

    override fun copied(text: String) {
        if (RemoteIme.inUse) onCopied(text)
    }

    /** Falso si se sabe que no hay dónde escribir. */
    private fun withEditor(block: (Editor) -> Unit): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            block(InputService.current.value?.editor() ?: return false)
            return true
        }
        val ime = RemoteIme.instance
        val editor = if (ime != null && waiting.isEmpty() && ime.currentInputStarted) ime.editor() else null
        if (editor != null) {
            block(editor)
        } else if (activate()) {
            waiting += block
            main.removeCallbacks(giveUp)
            main.postDelayed(giveUp, SWITCH_MS)
        }
        return true
    }

    private fun edit(action: Int) {
        withEditor { editor ->
            // El portapapeles no se puede leer en segundo plano; lo seleccionado, sí. En Android 11
            // y 12 avisa el teclado propio.
            val leaving = action == android.R.id.copy || action == android.R.id.cut
            val selection = if (leaving && !needsOwnKeyboard) editor.selection() else null
            editor.menu(action)
            selection?.let(onCopied)
        }
    }

    /** Sin un campo de texto, las flechas mueven el foco de la pantalla. */
    private fun navigate(keyCode: Int) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val action = when (keyCode) {
            KeyEvent.KEYCODE_DPAD_UP -> AccessibilityService.GLOBAL_ACTION_DPAD_UP
            KeyEvent.KEYCODE_DPAD_DOWN -> AccessibilityService.GLOBAL_ACTION_DPAD_DOWN
            KeyEvent.KEYCODE_DPAD_LEFT -> AccessibilityService.GLOBAL_ACTION_DPAD_LEFT
            KeyEvent.KEYCODE_DPAD_RIGHT -> AccessibilityService.GLOBAL_ACTION_DPAD_RIGHT
            KeyEvent.KEYCODE_ENTER -> AccessibilityService.GLOBAL_ACTION_DPAD_CENTER
            else -> return
        }
        InputService.current.value?.performGlobalAction(action)
    }

    private fun activate(): Boolean {
        val service = InputService.current.value ?: return false
        RemoteIme.inUse = true
        val current = currentKeyboard()
        if (current == own) return true
        if (service.softKeyboardController.switchToInputMethod(own)) {
            // Se guarda en disco: si el proceso muere, al volver se devuelve igualmente.
            if (current != null) saved.edit { putString(PREVIOUS, current) }
            return true
        }
        Log.w(LOG_TAG, "el teclado propio no está activado")
        RemoteIme.inUse = false
        return false
    }

    private fun restore() {
        RemoteIme.inUse = false
        if (currentKeyboard() != own) return
        val previous = saved.getString(PREVIOUS, null)?.takeIf { it in otherKeyboards() }
            ?: otherKeyboards().firstOrNull()
            ?: return
        val done = InputService.current.value?.softKeyboardController?.switchToInputMethod(previous) == true
        if (done) return
        val ime = RemoteIme.instance
        when {
            ime != null -> ime.switchInputMethod(previous)
            Permissions.canWriteSettings(context) -> Permissions.write(context, Secure.DEFAULT_INPUT_METHOD, previous)
        }
    }

    private fun currentKeyboard(): String? = Secure.getString(context.contentResolver, Secure.DEFAULT_INPUT_METHOD)

    private fun otherKeyboards(): List<String> =
        context.getSystemService(InputMethodManager::class.java).enabledInputMethodList.map { it.id }.filter { it != own }

    private val needsOwnKeyboard = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU

    private companion object {
        const val PREVIOUS = "anterior"

        /** Lo que tarda como mucho Android en cambiar de teclado; pasado eso no hay campo donde escribir. */
        const val SWITCH_MS = 2_000L
    }
}
