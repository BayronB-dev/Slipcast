package dev.mirror.app.control

import android.view.KeyEvent

/** Lo que hay que hacer con una tecla del PC. */
internal sealed interface KeyAction {
    /** Una pulsación completa de una tecla de Android. */
    data class Press(val keyCode: Int, val meta: Int) : KeyAction

    /** Entrar: enviar, buscar o bajar de línea, según el campo. */
    data object Enter : KeyAction

    /** Copiar, cortar, pegar o seleccionar todo; [action] es un identificador de `android.R.id`. */
    data class Edit(val action: Int) : KeyAction

    data object Back : KeyAction
}

/**
 * Traduce las teclas del PC (scancodes del juego 1; las extendidas llevan 0xE0 en el byte alto).
 *
 * Lo que se escribe llega como texto, así que una letra suelta no cuenta: solo los atajos y las
 * teclas de edición. Quien controla repite el aviso cada 150 ms mientras la tecla siga pulsada;
 * la repetición la marca este lado, que se detiene si dejan de llegar avisos.
 */
internal class KeyTranslator {
    private class Repeating(val code: Int, val action: KeyAction, var nextAt: Long)

    /** Teclas pulsadas y la última vez que se supo de ellas. */
    private val seen = HashMap<Int, Long>()
    private var repeating: Repeating? = null

    /** Cuándo llamar a [repeat], o null si no hay nada que repetir. */
    val wakeAt: Long? get() = repeating?.nextAt

    fun press(code: Int, now: Long): KeyAction? {
        val stillDown = isDown(code, now)
        seen[code] = now
        if (stillDown || code in MODIFIERS) return null
        val action = translate(code, now)
        repeating = if (action is KeyAction.Press) Repeating(code, action, now + REPEAT_DELAY_MS) else null
        return action
    }

    fun release(code: Int) {
        seen.remove(code)
    }

    fun releaseAll() {
        seen.clear()
        repeating = null
    }

    fun repeat(now: Long): KeyAction? {
        val key = repeating ?: return null
        if (now < key.nextAt) return null
        if (now - (seen[key.code] ?: 0) > SILENCE_MS) {
            repeating = null
            return null
        }
        key.nextAt = now + REPEAT_EVERY_MS
        return key.action
    }

    private fun isDown(code: Int, now: Long) = seen[code]?.let { now - it < RELEASE_MS } == true

    private fun translate(code: Int, now: Long): KeyAction? {
        val meta = MODIFIERS.entries.fold(0) { all, (key, flag) -> if (isDown(key, now)) all or flag else all }
        val key = NAVIGATION[if (code in NUMPAD) code or EXTENDED else code]
        return when {
            key != null -> KeyAction.Press(key, meta)
            code == ESCAPE -> KeyAction.Back
            code == ENTER || code == ENTER or EXTENDED ->
                if (meta == 0) KeyAction.Enter else KeyAction.Press(KeyEvent.KEYCODE_ENTER, meta)
            else -> shortcut(code, meta, altGr = isDown(ALT_GR, now))
        }
    }

    private fun shortcut(code: Int, meta: Int, altGr: Boolean): KeyAction? {
        val ctrl = meta and KeyEvent.META_CTRL_ON != 0
        val alt = meta and KeyEvent.META_ALT_ON != 0
        // Sin Ctrl ni Alt es una letra; con los dos, o con AltGr, un símbolo. Ambos llegan como texto.
        if (altGr || ctrl == alt) return null
        val key = CHARACTERS[code] ?: return null
        val edit = if (ctrl && meta and KeyEvent.META_SHIFT_ON == 0) EDITS[key] else null
        return edit?.let(KeyAction::Edit) ?: KeyAction.Press(key, meta)
    }

    private companion object {
        const val REPEAT_DELAY_MS = 400L
        const val REPEAT_EVERY_MS = 50L
        const val SILENCE_MS = 400L
        const val RELEASE_MS = 1_500L

        const val EXTENDED = 0xE000
        const val ESCAPE = 0x01
        const val ENTER = 0x1C
        const val ALT_GR = 0xE038

        /** Con el bloqueo numérico apagado, el teclado numérico son flechas. */
        val NUMPAD = 0x47..0x53

        const val CTRL = KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        const val SHIFT = KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        const val ALT = KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON

        // La tecla Windows no hace nada: al abrir el menú Inicio del PC también llega aquí.
        val MODIFIERS = mapOf(
            0x1D to CTRL, 0xE01D to CTRL, 0x2A to SHIFT, 0x36 to SHIFT, 0x38 to ALT, ALT_GR to 0, 0xE05B to 0, 0xE05C to 0,
        )

        val NAVIGATION = mapOf(
            0x0E to KeyEvent.KEYCODE_DEL,
            0x0F to KeyEvent.KEYCODE_TAB,
            0xE047 to KeyEvent.KEYCODE_MOVE_HOME,
            0xE048 to KeyEvent.KEYCODE_DPAD_UP,
            0xE049 to KeyEvent.KEYCODE_PAGE_UP,
            0xE04B to KeyEvent.KEYCODE_DPAD_LEFT,
            0xE04D to KeyEvent.KEYCODE_DPAD_RIGHT,
            0xE04F to KeyEvent.KEYCODE_MOVE_END,
            0xE050 to KeyEvent.KEYCODE_DPAD_DOWN,
            0xE051 to KeyEvent.KEYCODE_PAGE_DOWN,
            0xE052 to KeyEvent.KEYCODE_INSERT,
            0xE053 to KeyEvent.KEYCODE_FORWARD_DEL,
        )

        val CHARACTERS: Map<Int, Int> = buildMap {
            fun row(first: Int, letters: String) = letters.forEachIndexed { i, c ->
                put(first + i, if (c.isDigit()) KeyEvent.KEYCODE_0 + (c - '0') else KeyEvent.KEYCODE_A + (c - 'a'))
            }
            row(0x02, "1234567890")
            row(0x10, "qwertyuiop")
            row(0x1E, "asdfghjkl")
            row(0x2C, "zxcvbnm")
        }

        val EDITS = mapOf(
            KeyEvent.KEYCODE_A to android.R.id.selectAll,
            KeyEvent.KEYCODE_C to android.R.id.copy,
            KeyEvent.KEYCODE_V to android.R.id.paste,
            KeyEvent.KEYCODE_X to android.R.id.cut,
        )
    }
}
