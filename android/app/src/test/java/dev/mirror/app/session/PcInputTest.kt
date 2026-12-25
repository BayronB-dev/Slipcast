package dev.mirror.app.session

import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.RemoteInput
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PcInputTest {
    private val core = FakeCore()
    private var wake = Long.MAX_VALUE
    private val input = PcInput(core, { "pc" }, { core.now }, { wake = it }).apply { open = true }

    private fun pass(ms: Long) {
        val end = core.now + ms
        while (wake <= end) {
            core.now = wake
            wake = Long.MAX_VALUE
            input.tick()
        }
        core.now = end
    }

    private val mods get() = input.modifiers.value

    // --- Tecla mantenida ---

    @Test
    fun una_tecla_mantenida_se_confirma_cada_150_ms() {
        input.keyDown(Keys.LEFT)
        pass(500)
        input.keyUp(Keys.LEFT)
        pass(1000)
        assertEquals(listOf("+E04B", "+E04B", "+E04B", "+E04B", "-E04B"), core.typed())
        assertEquals(listOf(0L, 150, 300, 450, 500), core.times.map { it - core.times.first() })
    }

    @Test
    fun volver_a_pulsar_enseguida_no_adelanta_ni_pierde_avisos() {
        input.keyDown(Keys.LEFT)
        pass(100)
        input.keyUp(Keys.LEFT)
        input.keyDown(Keys.LEFT)
        pass(310)
        val repeats = core.times.drop(3).map { it - core.times[2] }
        assertEquals(listOf(150L, 300), repeats)
    }

    // --- Modificadores ---

    @Test
    fun un_toque_vale_para_la_siguiente_tecla() {
        input.latch(ModifierKey.CTRL)
        assertEquals("aún no se envía nada", emptyList<String>(), core.typed())
        input.tap(Keys.RIGHT)
        input.tap(Keys.RIGHT)
        assertEquals(listOf("+1D", "+E04D", "-E04D", "-1D", "+E04D", "-E04D"), core.typed())
        assertTrue(mods.isEmpty())
    }

    @Test
    fun dos_toques_lo_fijan_y_el_tercero_lo_quita() {
        input.latch(ModifierKey.SHIFT)
        input.latch(ModifierKey.SHIFT)
        assertEquals(mapOf(ModifierKey.SHIFT to Latch.LOCKED), mods)
        input.tap(Keys.RIGHT)
        input.tap(Keys.RIGHT)
        input.latch(ModifierKey.SHIFT)
        assertEquals(listOf("+2A", "+E04D", "-E04D", "+E04D", "-E04D", "-2A"), core.typed())
        assertTrue(mods.isEmpty())
    }

    @Test
    fun uno_fijado_se_confirma_mientras_dure() {
        input.latch(ModifierKey.CTRL)
        input.latch(ModifierKey.CTRL)
        pass(1400)
        assertEquals(10, core.typed().count { it == "+1D" })
    }

    @Test
    fun varios_modificadores_se_combinan_y_se_sueltan_al_reves() {
        input.latch(ModifierKey.CTRL)
        input.latch(ModifierKey.SHIFT)
        input.tap(Keys.ESC)
        assertEquals(listOf("+1D", "+2A", "+1", "-1", "-2A", "-1D"), core.typed())
    }

    @Test
    fun una_letra_con_ctrl_es_un_atajo_y_sin_el_es_texto() {
        input.type("c")
        input.latch(ModifierKey.CTRL)
        assertTrue(input.combining)
        input.type("c")
        assertFalse(input.combining)
        input.type("c")
        assertEquals(listOf("c", "+1D", "c", "-1D", "c"), core.typed())
    }

    @Test
    fun una_palabra_entera_no_es_un_atajo() {
        input.latch(ModifierKey.CTRL)
        input.type("hola")
        assertEquals(listOf("hola"), core.typed())
        assertTrue(mods.isEmpty())
    }

    @Test
    fun mayus_con_una_letra_la_escribe_en_mayuscula() {
        input.latch(ModifierKey.SHIFT)
        input.type("ñ")
        input.type("ñ")
        assertEquals(listOf("Ñ", "ñ"), core.typed())
    }

    @Test
    fun mayus_con_intro_es_una_combinacion_y_no_un_salto_de_linea_suelto() {
        input.type("\n")
        input.latch(ModifierKey.SHIFT)
        input.type("\n")
        assertEquals(listOf("\n", "+2A", "+1C", "-1C", "-2A"), core.typed())
        assertTrue(mods.isEmpty())
    }

    @Test
    fun quitar_win_o_alt_sin_usarlos_no_abre_ningun_menu() {
        for (modifier in listOf(ModifierKey.WIN, ModifierKey.ALT)) {
            core.sent.clear()
            repeat(3) { input.latch(modifier) }
            val code = "%X".format(modifier.code)
            assertEquals(listOf("+$code", "+1D", "-1D", "-$code"), core.typed())
        }
    }

    @Test
    fun win_con_otra_tecla_se_suelta_sin_mas() {
        input.latch(ModifierKey.WIN)
        input.tap(Keys.D)
        assertEquals(listOf("+E05B", "+20", "-20", "-E05B"), core.typed())
    }

    @Test
    fun un_modificador_tambien_vale_para_un_clic() {
        input.latch(ModifierKey.CTRL)
        input.press(MouseButton.LEFT, 10, 20)
        input.release(MouseButton.LEFT, 10, 20)
        input.press(MouseButton.LEFT, 10, 20)
        input.release(MouseButton.LEFT, 10, 20)
        assertEquals(listOf("+1D", "+LEFT", "-LEFT", "-1D", "+LEFT", "-LEFT"), core.typed())
    }

    @Test
    fun un_atajo_no_suelta_el_modificador_que_estaba_fijado() {
        input.latch(ModifierKey.CTRL)
        input.latch(ModifierKey.CTRL)
        input.chord(Keys.CTRL, Keys.C)
        assertEquals(listOf("+1D", "+2E", "-2E"), core.typed())
        assertEquals(Latch.LOCKED, mods[ModifierKey.CTRL])
    }

    @Test
    fun un_atajo_se_pulsa_en_orden_y_se_suelta_al_reves() {
        input.chord(Keys.CTRL, Keys.SHIFT, Keys.ESC)
        assertEquals(listOf("+1D", "+2A", "+1", "-1", "-2A", "-1D"), core.typed())
    }

    // --- Clic y rueda ---

    @Test
    fun antes_de_apretar_se_envia_la_posicion() {
        input.press(MouseButton.LEFT, 10, 20)
        assertEquals(listOf(FakeCore.Pointer(10, 20), FakeCore.Button(MouseButton.LEFT, true, 10, 20)), core.sent)
    }

    @Test
    fun la_rueda_no_pierde_fracciones() {
        repeat(100) { input.wheel(0f, 0.37f) }
        repeat(100) { input.wheel(-0.21f, 0f) }
        val wheels = core.sent.filterIsInstance<FakeCore.Wheel>()
        assertTrue(wheels.sumOf { it.dy } in 36..37)
        assertTrue(wheels.sumOf { it.dx } in -21..-20)
        assertTrue("sin avisos vacíos", wheels.none { it.dx == 0 && it.dy == 0 })
    }

    // --- Cortes ---

    @Test
    fun al_cortarse_la_conexion_se_olvida_todo_sin_enviar_nada() {
        input.latch(ModifierKey.CTRL)
        input.latch(ModifierKey.CTRL)
        input.keyDown(Keys.LEFT)
        core.sent.clear()
        input.open = false
        input.keyUp(Keys.LEFT)
        input.type("a")
        input.tap(Keys.ENTER)
        input.press(MouseButton.LEFT, 1, 1)
        input.release(MouseButton.LEFT, 1, 1)
        input.wheel(100f, 100f)
        input.latch(ModifierKey.ALT)
        pass(2000)
        assertEquals(emptyList<FakeCore.Sent>(), core.sent)
        assertTrue(mods.isEmpty())
        input.open = true
        input.type("a")
        assertEquals(listOf("a"), core.typed())
    }

    @Test
    fun soltar_todo_avisa_al_pc_y_deja_de_repetir() {
        input.latch(ModifierKey.WIN)
        input.latch(ModifierKey.WIN)
        core.sent.clear()
        input.releaseAll()
        pass(1000)
        assertEquals(
            listOf<FakeCore.Sent>(FakeCore.Command(CoreCommand.Input("pc", listOf(RemoteInput.ReleaseAll)))),
            core.sent,
        )
        assertTrue(mods.isEmpty())
    }
}
