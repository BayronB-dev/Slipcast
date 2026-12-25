package dev.mirror.app.session.typing

import dev.mirror.app.session.typing.TypingStep.Erase
import dev.mirror.app.session.typing.TypingStep.Walk
import dev.mirror.app.session.typing.TypingStep.Write
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EditorBufferTest {
    private val editor = EditorBuffer()

    /**
     * Un campo de texto de Windows: un Retroceso borra un carácter o un emoji entero. Sus reglas
     * se escriben aquí aparte, con la lista de emojis de la prueba, para no comprobar el código
     * consigo mismo.
     */
    private class Field(var text: String = "", var caret: Int = text.length) {
        private fun starts(): List<Int> {
            val starts = mutableListOf(0)
            while (starts.last() < text.length) {
                val at = starts.last()
                val whole = emojis.filter { text.startsWith(it, at) }.maxOfOrNull { it.length }
                starts += at + (whole ?: Character.charCount(text.codePointAt(at)))
            }
            return starts
        }

        fun apply(step: TypingStep) {
            when (step) {
                is Write -> {
                    text = text.substring(0, caret) + step.text + text.substring(caret)
                    caret += step.text.length
                }
                is Erase -> repeat(step.times) {
                    val from = starts().lastOrNull { it < caret } ?: return@repeat
                    text = text.removeRange(from, caret)
                    caret = from
                }
                is Walk -> repeat(kotlin.math.abs(step.steps)) {
                    caret = if (step.steps < 0) starts().lastOrNull { it < caret } ?: 0
                    else starts().firstOrNull { it > caret } ?: text.length
                }
            }
        }

        companion object {
            val emojis = listOf("🙂", "👍", "👍🏽", "👍🏿", "👨‍👩‍👧", "👩‍💻", "❤️", "❤", "🇪🇸", "🇲🇽", "1️⃣", "🏴󠁧󠁢󠁥󠁮󠁧󠁿")
        }
    }

    private fun steps(vararg expected: TypingStep) = assertEquals(expected.toList(), editor.takeSteps())

    /** Escribe letra a letra como un teclado con sugerencias. */
    private fun compose(word: String) = word.indices.flatMap {
        editor.compose(word.substring(0, it + 1), 1)
        editor.takeSteps()
    }

    // --- Lo que hacen los teclados de verdad ---

    @Test
    fun cada_letra_viaja_en_cuanto_se_pulsa() {
        assertEquals(listOf(Write("h"), Write("o"), Write("l"), Write("a")), compose("hola"))
        editor.commit("hola", 1)
        editor.commit(" ", 1)
        steps(Write(" "))
    }

    @Test
    fun la_autocorreccion_reescribe_solo_lo_que_cambia() {
        compose("tamvien")
        editor.commit("también", 1)
        editor.commit(" ", 1)
        steps(Erase(4), Write("bién "))
        assertEquals("también ", editor.text)
    }

    @Test
    fun deshacer_la_autocorreccion_con_retroceso() {
        compose("hila")
        editor.commit("hola", 1)
        editor.commit(" ", 1)
        editor.takeSteps()
        // El teclado borra lo corregido y repone lo escrito.
        editor.delete(5, 0)
        editor.compose("hila", 1)
        steps(Erase(4), Write("ila"))
    }

    @Test
    fun deslizar_escribe_la_palabra_de_una_vez_y_cambia_si_se_elige_otra() {
        editor.compose("casa", 1)
        steps(Write("casa"))
        editor.compose("cada", 1)
        steps(Erase(2), Write("da"))
        editor.commit("cada", 1)
        editor.commit(" ", 1)
        editor.compose("día", 1)
        steps(Write(" día"))
    }

    @Test
    fun las_tildes_por_pulsacion_larga_sustituyen_la_vocal() {
        compose("cafe")
        editor.compose("café", 1)
        steps(Erase(1), Write("é"))
    }

    @Test
    fun retroceso_dentro_de_la_palabra_y_despues_de_ella() {
        compose("hola")
        editor.compose("hol", 1)
        steps(Erase(1))
        editor.commit("hol", 1)
        editor.delete(1, 0)
        steps(Erase(1))
        editor.compose("", 1)
        steps()
    }

    @Test
    fun retomar_una_palabra_ya_escrita_no_envia_nada_hasta_cambiarla() {
        editor.commit("hola mundo", 1)
        editor.takeSteps()
        editor.composeRegion(5, 10)
        steps()
        editor.compose("mundos", 1)
        steps(Write("s"))
    }

    @Test
    fun corregir_una_palabra_anterior_no_usa_flechas() {
        // En una hoja de cálculo una flecha cambiaría de celda a mitad del texto.
        editor.commit("hila mundo", 1)
        editor.takeSteps()
        editor.composeRegion(0, 4)
        editor.compose("hola", 1)
        editor.select(10, 10)
        steps(Erase(9), Write("ola mundo"))
    }

    @Test
    fun borrar_mas_alla_de_lo_escrito_tambien_borra_en_el_pc() {
        editor.delete(1, 0)
        steps(Erase(1))
        editor.deleteCodePoints(1, 0)
        steps(Erase(1))
        editor.commit("a", 1)
        editor.delete(1, 0)
        editor.delete(1, 0)
        editor.commit("b", 1)
        steps(Erase(1), Write("b"))
    }

    @Test
    fun la_tecla_retroceso_borra_de_uno_en_uno_y_sigue_en_lo_que_ya_habia() {
        editor.commit("añ👨‍👩‍👧", 1)
        editor.takeSteps()
        for (left in listOf("añ", "a", "", "", "")) {
            editor.backspace()
            steps(Erase(1))
            assertEquals(left, editor.text)
        }
        editor.commit("uno dos", 1)
        editor.select(3, 7)
        editor.takeSteps()
        editor.backspace()
        assertEquals("uno", editor.text)
    }

    @Test
    fun un_emoji_compuesto_es_un_solo_retroceso() {
        for (emoji in Field.emojis) {
            editor.clear()
            editor.commit("a$emoji", 1)
            editor.takeSteps()
            editor.delete(emoji.length, 0)
            steps(Erase(1))
        }
    }

    @Test
    fun cambiar_el_tono_de_un_emoji_lo_reescribe_entero() {
        editor.commit("ok 👍🏽", 1)
        editor.takeSteps()
        editor.delete(4, 0)
        editor.commit("👍🏿", 1)
        steps(Erase(1), Write("👍🏿"))
    }

    @Test
    fun una_letra_con_tilde_suelta_se_borra_en_dos_veces_como_en_windows() {
        editor.commit("e\u0301", 1)
        editor.takeSteps()
        editor.delete(2, 0)
        steps(Erase(2))
    }

    @Test
    fun el_enter_y_las_banderas_seguidas_se_cuentan_bien() {
        editor.commit("a\n🇪🇸🇲🇽", 1)
        steps(Write("a\n🇪🇸🇲🇽"))
        editor.delete(9, 0)
        steps(Erase(3))
    }

    @Test
    fun mover_el_cursor_con_la_barra_espaciadora_usa_flechas() {
        editor.commit("hola", 1)
        editor.takeSteps()
        editor.select(2, 2)
        steps(Walk(-2))
        editor.commit("x", 1)
        steps(Write("x"))
        assertEquals("hoxla", editor.text)
        editor.select(5, 5)
        steps(Walk(2))
    }

    @Test
    fun seleccionar_para_borrar_varias_palabras() {
        editor.commit("uno dos tres", 1)
        editor.takeSteps()
        editor.select(4, 12)
        steps()
        editor.commit("", 1)
        steps(Erase(8))
        assertEquals("uno ", editor.text)
    }

    @Test
    fun una_seleccion_lejos_del_cursor_no_mueve_nada_hasta_que_se_usa() {
        editor.commit("uno dos tres", 1)
        editor.takeSteps()
        editor.select(0, 3)
        steps()
        editor.commit("dos", 1)
        steps(Walk(-9), Erase(3), Write("dos"))
    }

    @Test
    fun borrar_desde_el_principio_borra_lo_de_antes_y_no_lo_escrito() {
        editor.commit("ab", 1)
        editor.takeSteps()
        editor.select(0, 0)
        editor.delete(1, 0)
        steps(Walk(-2), Erase(1))
        assertEquals("ab", editor.text)
    }

    @Test
    fun el_cursor_puede_quedar_antes_o_despues_de_lo_insertado() {
        editor.commit("()", 1)
        editor.commit("a", -1)
        assertEquals("()a", editor.text)
        assertEquals(1, editor.start)
        steps(Write("()a"), Walk(-2))
    }

    @Test
    fun borrar_alrededor_no_toca_lo_que_se_compone() {
        editor.commit("uno dos ", 1)
        editor.compose("tres", 1)
        editor.takeSteps()
        editor.delete(4, 0)
        assertEquals("uno tres", editor.text)
        assertEquals(4 to 8, editor.composingStart to editor.composingEnd)
        steps(Erase(8), Write("tres"))
    }

    @Test
    fun empezar_de_nuevo_no_borra_nada_en_el_pc() {
        compose("hola")
        editor.clear()
        steps()
        editor.compose("x", 1)
        steps(Write("x"))
    }

    @Test
    fun posiciones_absurdas_no_rompen_nada() {
        editor.commit("hola", 1)
        editor.select(-3, 99)
        editor.composeRegion(-5, 400)
        editor.delete(500, 500)
        editor.commit("", -50)
        editor.compose("y", 900)
        editor.deleteCodePoints(-4, 60)
        editor.commit("z", Int.MIN_VALUE / 2)
        assertTrue(editor.start in 0..editor.text.length)
        editor.takeSteps()
    }

    // --- Cualquier secuencia ---

    @Test
    fun hagan_lo_que_hagan_el_pc_termina_con_el_mismo_texto() {
        val pieces = listOf("a", "ñ", "é", " ", "\n", "hola", "mañana ", "¿qué?", "x\ny") + Field.emojis
        for (seed in 1..1500) {
            val random = Random(seed)
            val editor = EditorBuffer()
            val field = Field("antes ")
            val log = StringBuilder()
            // Los teclados no parten caracteres: se eligen cortes enteros.
            fun cuts() = buildList {
                var at = 0
                add(0)
                while (at < editor.text.length) {
                    at = editor.text.nextUnit(at)
                    add(at)
                }
            }
            repeat(40) {
                val text = (0..random.nextInt(3)).joinToString("") { pieces.random(random) }
                val places = cuts()
                when (random.nextInt(9)) {
                    0, 1 -> editor.commit(text, 1).also { log.append("escribe($text) ") }
                    2, 3 -> editor.compose(text, 1).also { log.append("compone($text) ") }
                    4 -> editor.finishComposing().also { log.append("fija ") }
                    5 -> {
                        val a = places.random(random)
                        val b = places.random(random)
                        editor.composeRegion(a, b)
                        log.append("retoma($a,$b) ")
                    }
                    6 -> if (editor.composingStart < 0 && editor.start == editor.end) {
                        val to = editor.start
                        val from = places.filter { it <= to }.random(random)
                        val end = places.filter { it >= to }.random(random)
                        // Más allá del principio solo se comprueba aparte.
                        if (from < to || end > to) editor.delete(to - from, end - to)
                        log.append("borra(${to - from},${end - to}) ")
                    }
                    7 -> places.random(random).let { editor.select(it, it); log.append("va($it) ") }
                    8 -> {
                        editor.select(places.random(random), places.random(random))
                        log.append("selecciona(${editor.start},${editor.end}) ")
                    }
                }
                // Los cambios de un mismo lote se envían juntos.
                if (random.nextInt(3) > 0) editor.takeSteps().forEach(field::apply)
            }
            if (editor.start != editor.end) editor.select(editor.end, editor.end)
            editor.takeSteps().forEach(field::apply)
            assertEquals("semilla $seed: $log", "antes " + editor.text, field.text)
            assertEquals("semilla $seed: $log", 6 + editor.end, field.caret)
        }
    }
}
