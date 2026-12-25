package dev.mirror.app.control

import android.view.KeyEvent
import dev.mirror.app.control.KeyAction.Edit
import dev.mirror.app.control.KeyAction.Press
import org.junit.Assert.assertEquals
import org.junit.Test

class KeyTranslatorTest {
    private val keys = KeyTranslator()
    private var now = 10_000L

    private fun press(vararg codes: Int): KeyAction? {
        var last: KeyAction? = null
        for (code in codes) last = keys.press(code, now)
        for (code in codes.reversed()) keys.release(code)
        return last
    }

    /** Lo que ocurre en [ms] si quien controla avisa cada 150 ms de que [code] sigue pulsada. */
    private fun hold(code: Int, ms: Int, aliveMs: Int = ms): List<Pair<Long, KeyAction>> {
        val start = now
        val seen = ArrayList<Pair<Long, KeyAction>>()
        repeat(ms) { t ->
            if (t % 150 == 0 && t < aliveMs) keys.press(code, now)?.let { seen += now - start to it }
            keys.repeat(now)?.let { seen += now - start to it }
            now++
        }
        return seen
    }

    @Test
    fun teclas_de_edicion() {
        assertEquals(Press(KeyEvent.KEYCODE_DEL, 0), press(BACKSPACE))
        assertEquals(Press(KeyEvent.KEYCODE_FORWARD_DEL, 0), press(0xE053))
        assertEquals(Press(KeyEvent.KEYCODE_DPAD_LEFT, 0), press(LEFT))
        assertEquals(Press(KeyEvent.KEYCODE_TAB, 0), press(0x0F))
        assertEquals(Press(KeyEvent.KEYCODE_MOVE_END, 0), press(0xE04F))
        assertEquals(KeyAction.Enter, press(ENTER))
        assertEquals(KeyAction.Enter, press(0xE01C))
        assertEquals(KeyAction.Back, press(0x01))
        // El teclado numérico sin bloqueo numérico.
        assertEquals(Press(KeyEvent.KEYCODE_DPAD_UP, 0), press(0x48))
    }

    @Test
    fun atajos_de_edicion() {
        assertEquals(Edit(android.R.id.copy), press(CTRL, 0x2E))
        assertEquals(Edit(android.R.id.cut), press(CTRL, 0x2D))
        assertEquals(Edit(android.R.id.paste), press(CTRL, 0x2F))
        assertEquals(Edit(android.R.id.selectAll), press(0xE01D, 0x1E))
        assertEquals(Press(KeyEvent.KEYCODE_Z, CTRL_ON), press(CTRL, 0x2C))
        assertEquals(Press(KeyEvent.KEYCODE_Z, CTRL_ON or SHIFT_ON), press(CTRL, SHIFT, 0x2C))
        assertEquals(Press(KeyEvent.KEYCODE_T, CTRL_ON), press(CTRL, 0x14))
        assertEquals(Press(KeyEvent.KEYCODE_1, CTRL_ON), press(CTRL, 0x02))
        assertEquals(Press(KeyEvent.KEYCODE_0, CTRL_ON), press(CTRL, 0x0B))
    }

    @Test
    fun seleccionar_con_mayusculas_y_saltar_palabras() {
        assertEquals(Press(KeyEvent.KEYCODE_DPAD_LEFT, SHIFT_ON), press(SHIFT, LEFT))
        assertEquals(Press(KeyEvent.KEYCODE_DPAD_LEFT, CTRL_ON or SHIFT_ON), press(SHIFT, CTRL, LEFT))
        assertEquals(Press(KeyEvent.KEYCODE_ENTER, SHIFT_ON), press(0x36, ENTER))
    }

    @Test
    fun las_letras_sueltas_llegan_como_texto_y_aqui_no_cuentan() {
        assertEquals(null, press(0x1E))
        assertEquals(null, press(SHIFT, 0x1E))
        // Windows anuncia AltGr como Ctrl y Alt: la arroba llegará como texto.
        assertEquals(null, press(CTRL, 0xE038, 0x03))
        assertEquals(null, press(0x3B))
        assertEquals(null, press(0xE05B))
        assertEquals(null, press(0xFFFF))
    }

    @Test
    fun al_soltar_un_modificador_deja_de_contar() {
        keys.press(CTRL, now)
        keys.release(CTRL)
        assertEquals(null, keys.press(0x2E, now))
        keys.press(CTRL, now)
        keys.releaseAll()
        assertEquals(null, keys.press(0x2E, now))
    }

    @Test
    fun un_modificador_sin_noticias_se_da_por_soltado() {
        keys.press(CTRL, now)
        now += 1_400
        assertEquals(Edit(android.R.id.copy), keys.press(0x2E, now))
        keys.release(0x2E)
        now += 200
        assertEquals(null, keys.press(0x2E, now))
    }

    @Test
    fun una_pulsacion_corta_borra_una_sola_letra() {
        // Con avisos cada 150 ms, una pulsación de 350 ms trae tres: no son tres letras.
        assertEquals(1, hold(BACKSPACE, 350).size)
        keys.release(BACKSPACE)
        assertEquals(null, keys.repeat(now + 500))
    }

    @Test
    fun mantener_borrar_repite_a_ritmo_de_teclado() {
        val seen = hold(BACKSPACE, 1_400)
        assertEquals(0L, seen[0].first)
        assertEquals(400L, seen[1].first)
        // 20 por segundo desde los 400 ms.
        assertEquals(21, seen.size)
        assertEquals(setOf<KeyAction>(Press(KeyEvent.KEYCODE_DEL, 0)), seen.map { it.second }.toSet())
    }

    @Test
    fun si_se_corta_la_red_deja_de_repetir() {
        val seen = hold(BACKSPACE, 3_000, aliveMs = 700)
        // El último aviso fue a los 600 ms: como mucho hasta los 1000.
        assertEquals(true, seen.last().first <= 1_000)
    }

    @Test
    fun entrar_y_los_atajos_no_se_repiten() {
        assertEquals(1, hold(ENTER, 1_500).size)
        keys.releaseAll()
        keys.press(CTRL, now)
        assertEquals(1, hold(0x2F, 1_000).size)
    }

    @Test
    fun soltar_todo_detiene_la_repeticion() {
        hold(BACKSPACE, 600)
        keys.releaseAll()
        assertEquals(null, keys.wakeAt)
        assertEquals(null, keys.repeat(now + 100))
    }

    private companion object {
        const val BACKSPACE = 0x0E
        const val ENTER = 0x1C
        const val CTRL = 0x1D
        const val SHIFT = 0x2A
        const val LEFT = 0xE04B
        const val CTRL_ON = KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        const val SHIFT_ON = KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
    }
}
