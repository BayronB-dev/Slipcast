package dev.mirror.app.session.screen

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CursorTrackerTest {
    private var now = 5_000L
    private val cursor = CursorTracker { now }

    private fun report(u: Float, v: Float = 0.5f, echo: Int, visible: Boolean = true, shape: Int = 7) =
        cursor.report(u, v, visible, shape, echo, 1f / 1919, 1f / 1079)

    private fun move(u: Float, v: Float = 0.5f) {
        cursor.moveTo(u, v)
        cursor.sent()
    }

    private fun settle() {
        while (cursor.step(8f)) { /* avanza */ }
    }

    @Test
    fun empieza_donde_diga_el_pc() {
        report(0.2f, 0.3f, echo = 0)
        settle()
        assertEquals(0.2f, cursor.drawU, 0.001f)
        assertEquals(0.3f, cursor.drawV, 0.001f)
        assertEquals(7, cursor.shape)
    }

    @Test
    fun lo_que_el_pc_cuenta_tarde_no_lo_hace_retroceder() {
        report(0.5f, echo = 0)
        for (i in 1..10) move(0.5f + i * 0.01f)
        for (i in 1..9) assertFalse(report(0.5f + i * 0.01f, echo = i))
        assertEquals(0.6f, cursor.drawU, 0f)
        assertFalse("coincide", report(0.6f, echo = 10))
    }

    @Test
    fun cuando_el_pc_ya_aplico_todo_manda_su_posicion_y_llega_sin_tirones() {
        report(0.5f, echo = 0)
        move(0.9f)
        assertTrue("el PC lo frenó en un borde", report(0.7f, echo = 1))
        assertEquals("al principio no se nota", 0.9f, cursor.drawU, 0.001f)
        var before = cursor.drawU
        var frames = 0
        while (cursor.step(8f)) {
            assertTrue(cursor.drawU <= before && before - cursor.drawU < 0.05f)
            before = cursor.drawU
            frames++
        }
        assertEquals(0.7f, cursor.drawU, 0f)
        assertTrue("tardó $frames cuadros", frames in 5..45)
    }

    @Test
    fun el_redondeo_a_pixeles_no_borra_los_movimientos_finos() {
        report(0.5f, echo = 0)
        for (i in 1..20) {
            move(cursor.u + 0.0001f)
            report(Math.round(cursor.u * 1919) / 1919f, echo = i)
        }
        assertEquals(0.502f, cursor.u, 0.0002f)
    }

    @Test
    fun si_alguien_mueve_el_raton_del_pc_se_ve_aqui() {
        report(0.5f, echo = 0)
        move(0.6f)
        report(0.6f, echo = 1)
        assertTrue(report(0.3f, 0.2f, echo = 1))
        settle()
        assertEquals(0.3f, cursor.drawU, 0f)
    }

    @Test
    fun la_cuenta_del_pc_puede_empezar_en_cualquier_numero_y_dar_la_vuelta() {
        report(0.5f, echo = Int.MAX_VALUE - 1)
        move(0.6f)
        move(0.7f)
        move(0.8f)
        assertFalse(report(0.6f, echo = Int.MAX_VALUE))
        assertFalse(report(0.7f, echo = Int.MIN_VALUE))
        assertTrue(report(0.75f, echo = Int.MIN_VALUE + 1))
    }

    @Test
    fun si_la_cuenta_se_descuadra_se_corrige_sola_al_parar() {
        report(0.5f, echo = 40)
        move(0.6f)
        move(0.7f)
        // Al PC le falta una: no llegará a contarla nunca.
        assertFalse(report(0.65f, echo = 41))
        now += 1_500
        assertTrue(report(0.65f, echo = 41))
        move(0.8f)
        assertFalse(report(0.65f, echo = 41))
        assertTrue(report(0.79f, echo = 42))
    }

    @Test
    fun si_el_pc_dice_haber_aplicado_de_mas_la_cuenta_se_rehace() {
        report(0.5f, echo = 0)
        move(0.6f)
        // El núcleo empezó otra cuenta más alta sin avisar.
        assertFalse(report(0.6f, echo = 500))
        move(0.7f)
        assertFalse("la última aún va en camino", report(0.6f, echo = 500))
        assertTrue(report(0.65f, echo = 501))
    }

    @Test
    fun sin_ningun_aviso_previo_la_cuenta_empieza_en_cero() {
        move(0.6f)
        move(0.7f)
        assertFalse(report(0.1f, echo = 0))
        assertFalse(report(0.6f, echo = 1))
        assertTrue(report(0.65f, echo = 2))
    }

    @Test
    fun cuando_el_pc_suelta_la_entrada_su_cero_no_descuadra_la_cuenta() {
        report(0.5f, echo = 0)
        for (i in 1..10) move(0.5f + i * 0.01f)
        assertFalse("aún puede haber algo en camino", report(0.3f, echo = 0))
        now += 1_500
        assertTrue("ya no: vale lo que dice el PC", report(0.3f, echo = 0))
        move(0.35f)
        move(0.4f)
        assertFalse(report(0.3f, echo = 0))
        assertFalse("la penúltima", report(0.35f, echo = 11))
        assertEquals(0.4f, cursor.u, 0f)
        assertTrue(report(0.38f, echo = 12))
    }

    @Test
    fun una_sesion_nueva_empieza_la_cuenta() {
        report(0.5f, echo = 0)
        repeat(30) { move(0.6f) }
        report(0.6f, echo = 30)
        cursor.restart()
        assertTrue(report(0.2f, echo = 0))
        move(0.4f)
        assertFalse(report(0.2f, echo = 0))
        assertTrue(report(0.3f, echo = 1))
    }

    @Test
    fun oculto_por_escribir_reaparece_al_moverlo_sin_esperar_al_pc() {
        report(0.5f, echo = 0)
        report(0.5f, echo = 0, visible = false)
        assertFalse(cursor.visible)
        move(0.51f)
        assertTrue(cursor.visible)
        report(0.5f, echo = 0, visible = false)
        assertTrue("ese aviso salió antes de moverlo", cursor.visible)
        report(0.51f, echo = 1, visible = true)
        assertTrue(cursor.visible)
    }

    @Test
    fun oculto_por_un_juego_no_parpadea() {
        report(0.5f, echo = 0, visible = false)
        move(0.51f)
        report(0.51f, echo = 1, visible = false)
        assertFalse(cursor.visible)
        move(0.52f)
        assertFalse(cursor.visible)
        report(0.52f, echo = 2, visible = true)
        assertTrue(cursor.visible)
    }

    @Test
    fun no_se_sale_de_la_pantalla() {
        move(7f, -3f)
        assertEquals(1f, cursor.u, 0f)
        assertEquals(0f, cursor.v, 0f)
    }
}
