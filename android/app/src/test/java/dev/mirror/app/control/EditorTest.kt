package dev.mirror.app.control

import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EditorTest {
    private class Field : Editor {
        val pieces = ArrayList<String>()
        override val info: EditorInfo? = null
        override fun commit(text: String) {
            pieces += text
        }
        override fun send(event: KeyEvent) = Unit
        override fun menu(action: Int) = Unit
        override fun submit(action: Int) = Unit
        override fun selection(): String? = null
    }

    private fun typed(text: String) = Field().apply { type(text) }.pieces

    @Test
    fun lo_corriente_va_de_una_vez() {
        assertEquals(listOf("Señor ñandú 🙂"), typed("Señor ñandú 🙂"))
        assertEquals(emptyList<String>(), typed(""))
    }

    @Test
    fun un_texto_enorme_va_en_trozos_sin_partir_emojis() {
        // Con distinto comienzo, el corte cae en la primera o en la segunda mitad de un emoji.
        for (start in listOf("", "a")) {
            val text = start + "🙂".repeat(10_000)
            val pieces = typed(text)
            assertEquals(text, pieces.joinToString(""))
            assertTrue(pieces.all { it.length <= 4_000 && !it.last().isHighSurrogate() && !it.first().isLowSurrogate() })
        }
    }
}
