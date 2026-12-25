package dev.mirror.app.session.typing

import android.os.Bundle
import android.os.Handler
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.CompletionInfo
import android.view.inputmethod.CorrectionInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputContentInfo
import android.view.inputmethod.InputMethodManager
import dev.mirror.app.session.Keys
import dev.mirror.app.session.PcInput
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/**
 * Los teclados: el de la pantalla, que escribe texto, y uno físico conectado al celular, que
 * envía teclas por su posición. [view] es quien tiene el foco.
 */
class PcKeyboard(private val view: View, private val input: PcInput) {
    private val manager = view.context.getSystemService(InputMethodManager::class.java)
    private val editor = EditorBuffer()
    private var connection: Connection? = null

    /** El teclado del celular está pedido. */
    var open = false
        private set

    /** En el PC se escribe una contraseña: sin sugerencias, correcciones ni deslizar. */
    var secret = false
        set(value) {
            if (field == value) return
            field = value
            restart()
        }

    /** Pegar pedido desde el propio teclado. */
    var onPaste: () -> Unit = {}

    fun show() {
        open = true
        view.requestFocus()
        restart()
        // Un paso después, cuando el sistema ya sabe que aquí se escribe.
        view.post { if (open) manager.showSoftInput(view, 0) }
    }

    fun hide() {
        if (!open) return
        open = false
        manager.hideSoftInputFromWindow(view.windowToken, 0)
        restart()
    }

    /**
     * El cursor de escritura del PC pudo cambiar de sitio: por un clic, una flecha o un atajo. El
     * teclado olvida la palabra a medias; si no, al corregirla borraría texto de otro lugar.
     */
    fun forget() {
        if (!editor.isEmpty) restart()
    }

    private fun restart() {
        editor.clear()
        connection?.closed = true
        connection = null
        manager.restartInput(view)
    }

    fun connect(info: EditorInfo): InputConnection? {
        if (!open) return null
        info.inputType = if (secret) {
            EditorInfo.TYPE_CLASS_TEXT or EditorInfo.TYPE_TEXT_VARIATION_PASSWORD
        } else {
            EditorInfo.TYPE_CLASS_TEXT or EditorInfo.TYPE_TEXT_FLAG_MULTI_LINE or EditorInfo.TYPE_TEXT_FLAG_AUTO_CORRECT
        }
        // En horizontal, el teclado no debe tapar la imagen con su propio campo. Y no debe
        // aprender lo que se escribe: puede ser una contraseña del PC.
        info.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        info.initialSelStart = editor.start
        info.initialSelEnd = editor.end
        info.setInitialSurroundingText(editor.text)
        connection?.closed = true
        return Connection().also { connection = it }
    }

    // --- Teclado físico ---

    /** Devuelve si la tecla era para el PC. Hay que preguntar antes que al teclado en pantalla. */
    fun physicalKey(event: KeyEvent): Boolean {
        val physical = event.scanCode != 0 && event.deviceId != KeyCharacterMap.VIRTUAL_KEYBOARD &&
            event.isFromSource(InputDevice.SOURCE_KEYBOARD)
        if (!physical || event.keyCode in OWN_KEYS) return false
        val code = Keys.fromLinux(event.scanCode) ?: return false
        when {
            event.action == KeyEvent.ACTION_UP -> input.release(code)
            // Android repite la tecla mantenida; al PC basta con saber que sigue pulsada.
            event.repeatCount == 0 -> {
                input.press(code)
                forget()
            }
        }
        return true
    }

    // --- Teclado en pantalla ---

    private fun specialKey(code: Int) {
        input.tap(code)
        forget()
    }

    /**
     * Un campo de texto cuyo contenido vive en [editor]. No hereda de `BaseInputConnection`
     * porque esa clase guarda su propia copia del texto y las dos acabarían distintas.
     */
    private inner class Connection : InputConnection {
        /** Llegó otra: lo que envíe esta ya no cuenta. */
        var closed = false
        private var batch = 0

        /** Cada cambio viaja al momento, salvo los de un mismo lote, que van juntos. */
        private inline fun edit(change: EditorBuffer.() -> Unit): Boolean {
            if (closed) return false
            editor.change()
            if (batch == 0) flush()
            return true
        }

        private fun flush() {
            val steps = editor.takeSteps()
            val shortcut = input.combining && steps.isNotEmpty()
            for (step in steps) {
                when (step) {
                    is TypingStep.Erase -> repeat(step.times) { input.tap(Keys.BACKSPACE) }
                    is TypingStep.Write -> input.type(step.text)
                    is TypingStep.Walk -> repeat(abs(step.steps)) {
                        input.tap(if (step.steps < 0) Keys.LEFT else Keys.RIGHT)
                    }
                }
            }
            // Tras un atajo la letra no quedó escrita, y un texto larguísimo ya no aporta nada.
            if (shortcut || editor.text.length > MAX_TEXT && editor.composingStart < 0) {
                closed = true
                editor.clear()
                view.post(::restart)
            } else {
                manager.updateSelection(view, editor.start, editor.end, editor.composingStart, editor.composingEnd)
            }
        }

        override fun beginBatchEdit(): Boolean {
            if (closed) return false
            batch++
            return true
        }

        override fun endBatchEdit(): Boolean {
            if (closed || batch == 0) return false
            batch--
            if (batch == 0) flush()
            return batch > 0
        }

        override fun commitText(text: CharSequence?, newCursorPosition: Int) =
            edit { commit(text?.toString().orEmpty(), newCursorPosition) }

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int) =
            edit { compose(text?.toString().orEmpty(), newCursorPosition) }

        override fun setComposingRegion(start: Int, end: Int) = edit { composeRegion(start, end) }
        override fun finishComposingText() = edit { finishComposing() }
        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int) = edit { delete(beforeLength, afterLength) }
        override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int) =
            edit { deleteCodePoints(beforeLength, afterLength) }

        override fun setSelection(start: Int, end: Int) = edit { select(start, end) }
        override fun performEditorAction(editorAction: Int) = edit { commit("\n", 1) }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (closed) return false
            if (event.action != KeyEvent.ACTION_DOWN) return true
            val special = Keys.fromSoftKeyboard(event.keyCode)
            val char = event.unicodeChar
            return when {
                event.keyCode == KeyEvent.KEYCODE_DEL -> edit { backspace() }
                event.keyCode == KeyEvent.KEYCODE_ENTER || event.keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER ->
                    edit { commit("\n", 1) }
                special != null -> {
                    specialKey(special)
                    true
                }
                char != 0 && char and KeyCharacterMap.COMBINING_ACCENT == 0 -> edit { commit(String(Character.toChars(char)), 1) }
                else -> false
            }
        }

        /** Los botones de editar que tienen algunos teclados. */
        override fun performContextMenuAction(id: Int): Boolean {
            if (closed) return false
            when (id) {
                android.R.id.selectAll -> input.chord(Keys.CTRL, Keys.A)
                android.R.id.cut -> input.chord(Keys.CTRL, Keys.X)
                android.R.id.copy -> input.chord(Keys.CTRL, Keys.C)
                android.R.id.undo -> input.chord(Keys.CTRL, Keys.Z)
                android.R.id.redo -> input.chord(Keys.CTRL, Keys.Y)
                android.R.id.paste, android.R.id.pasteAsPlainText -> onPaste()
                else -> return false
            }
            forget()
            return true
        }

        override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence? =
            if (closed) null else editor.text.substring(max(0, editor.start - n.coerceAtLeast(0)), editor.start)

        override fun getTextAfterCursor(n: Int, flags: Int): CharSequence? =
            if (closed) null else editor.text.substring(editor.end, min(editor.text.length.toLong(), editor.end + n.coerceAtLeast(0).toLong()).toInt())

        override fun getSelectedText(flags: Int): CharSequence? =
            if (closed || editor.start == editor.end) null else editor.text.substring(editor.start, editor.end)

        override fun getExtractedText(request: ExtractedTextRequest?, flags: Int): ExtractedText? {
            if (closed) return null
            return ExtractedText().apply {
                text = editor.text
                partialStartOffset = -1
                partialEndOffset = -1
                selectionStart = editor.start
                selectionEnd = editor.end
            }
        }

        override fun closeConnection() {
            closed = true
        }

        override fun getCursorCapsMode(reqModes: Int) = 0
        override fun commitCompletion(text: CompletionInfo?) = edit { commit(text?.text?.toString().orEmpty(), 1) }
        override fun commitCorrection(correctionInfo: CorrectionInfo?) = !closed
        override fun clearMetaKeyStates(states: Int) = false
        override fun reportFullscreenMode(enabled: Boolean) = false
        override fun performPrivateCommand(action: String?, data: Bundle?) = false
        override fun requestCursorUpdates(cursorUpdateMode: Int) = false
        override fun getHandler(): Handler? = null
        override fun commitContent(inputContentInfo: InputContentInfo, flags: Int, opts: Bundle?) = false
    }

    private companion object {
        const val MAX_TEXT = 2_000

        /** Las que son del celular aunque vengan de un teclado externo. */
        val OWN_KEYS = setOf(
            KeyEvent.KEYCODE_BACK,
            KeyEvent.KEYCODE_HOME,
            KeyEvent.KEYCODE_APP_SWITCH,
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER,
        )
    }
}
