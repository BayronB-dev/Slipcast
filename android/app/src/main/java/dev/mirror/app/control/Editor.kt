package dev.mirror.app.control

import android.accessibilityservice.InputMethod
import android.os.Build
import android.os.SystemClock
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.annotation.RequiresApi

/** El campo de texto con el foco, venga por la accesibilidad o por el teclado propio. */
internal interface Editor {
    val info: EditorInfo?
    fun commit(text: String)
    fun send(event: KeyEvent)
    fun menu(action: Int)
    fun submit(action: Int)
    fun selection(): String?
}

@RequiresApi(Build.VERSION_CODES.TIRAMISU)
internal class AccessibilityEditor(
    private val connection: InputMethod.AccessibilityInputConnection,
    override val info: EditorInfo?,
) : Editor {
    override fun commit(text: String) = connection.commitText(text, 1, null)
    override fun send(event: KeyEvent) = connection.sendKeyEvent(event)
    override fun menu(action: Int) = connection.performContextMenuAction(action)
    override fun submit(action: Int) = connection.performEditorAction(action)
    override fun selection(): String? {
        val around = connection.getSurroundingText(0, 0, 0) ?: return null
        val start = minOf(around.selectionStart, around.selectionEnd)
        val end = maxOf(around.selectionStart, around.selectionEnd)
        return if (start in 0..<end && end <= around.text.length) around.text.substring(start, end) else null
    }
}

internal class KeyboardEditor(private val connection: InputConnection, override val info: EditorInfo?) : Editor {
    override fun commit(text: String) {
        connection.commitText(text, 1)
    }

    override fun send(event: KeyEvent) {
        connection.sendKeyEvent(event)
    }

    override fun menu(action: Int) {
        connection.performContextMenuAction(action)
    }

    override fun submit(action: Int) {
        connection.performEditorAction(action)
    }

    override fun selection(): String? = connection.getSelectedText(0)?.toString()?.ifEmpty { null }
}

/** Escribe [text] en trozos que Android admite, sin partir un emoji. */
internal fun Editor.type(text: String) {
    var from = 0
    while (from < text.length) {
        var to = minOf(from + MAX_PIECE, text.length)
        if (to < text.length && Character.isHighSurrogate(text[to - 1])) to--
        commit(text.substring(from, to))
        from = to
    }
}

/** Lo mismo que hacen los teclados: la acción del campo si la tiene; si no, bajar de línea. */
internal fun Editor.enter() {
    val options = info?.imeOptions ?: 0
    val action = options and EditorInfo.IME_MASK_ACTION
    val submits = options and EditorInfo.IME_FLAG_NO_ENTER_ACTION == 0 &&
        action != EditorInfo.IME_ACTION_NONE && action != EditorInfo.IME_ACTION_UNSPECIFIED
    if (submits) submit(action) else press(KeyEvent.KEYCODE_ENTER, 0)
}

/** Una pulsación completa. Muchos campos solo seleccionan si además ven bajar y subir Mayús. */
internal fun Editor.press(keyCode: Int, meta: Int) {
    val now = SystemClock.uptimeMillis()
    fun key(action: Int, code: Int, state: Int) = send(
        KeyEvent(
            now, now, action, code, 0, state, KeyCharacterMap.VIRTUAL_KEYBOARD, 0,
            KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_KEEP_TOUCH_MODE,
        ),
    )
    val shift = meta and KeyEvent.META_SHIFT_ON != 0
    if (shift) key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SHIFT_LEFT, meta)
    key(KeyEvent.ACTION_DOWN, keyCode, meta)
    key(KeyEvent.ACTION_UP, keyCode, meta)
    if (shift) key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_SHIFT_LEFT, 0)
}

private const val MAX_PIECE = 4_000
