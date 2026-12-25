package dev.mirror.app.session.screen

import androidx.compose.ui.geometry.Rect
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EntranceTest {
    private val clay = Rect(80f, 420f, 520f, 681f)
    private val entrance = Entrance()
    private var now = 5_000_000_000L

    /** Un PC corriente, con la imagen a todo el ancho del celular. */
    private fun place(width: Float = 1080f, height: Float = 607.5f) = entrance.place(0f, 648f, width, height)

    private fun frame(ms: Int = 8) {
        now += ms * 1_000_000L
        entrance.step(now)
        place()
    }

    private fun waiting() {
        place()
        entrance.clayAt(clay, 44f, now)
        place()
    }

    private fun Rect.covers(other: Rect) =
        left <= other.left + 0.01f && top <= other.top + 0.01f && right >= other.right - 0.01f && bottom >= other.bottom - 0.01f

    @Test
    fun espera_detras_de_la_de_arcilla_y_llega_a_su_sitio_en_350_ms() {
        waiting()
        assertTrue("la llena entera", entrance.video.covers(clay))
        assertEquals("sin deformarse", 1080 / 607.5f, entrance.video.width / entrance.video.height, 0.001f)
        assertFalse(entrance.open)
        entrance.picture(true)
        frame()
        assertEquals("empieza donde estaba", clay, entrance.window)
        val start = now
        while (entrance.moving) {
            assertTrue("nunca asoma el fondo", entrance.video.covers(entrance.window))
            frame()
        }
        assertEquals(350f, (now - start) / 1e6f, 8f)
        assertEquals(Rect(0f, 648f, 1080f, 1255.5f), entrance.video)
        assertEquals(entrance.video, entrance.window)
        assertEquals(0f, entrance.windowRadius)
        assertTrue("la ventana sigue abierta mientras se va la escena", entrance.open)
    }

    @Test
    fun con_monitores_de_otras_formas_tampoco_asoma_nada() {
        for (ratio in listOf(9 / 16f, 1f, 4 / 3f, 21 / 9f, 32 / 9f)) {
            val entrance = Entrance()
            fun put() = entrance.place(0f, 500f, 1080f, 1080 / ratio)
            put()
            entrance.clayAt(clay, 44f, now)
            put()
            entrance.picture(true)
            repeat(60) {
                now += 8_000_000
                entrance.step(now)
                put()
                assertTrue("$ratio", entrance.video.covers(entrance.window))
            }
            assertEquals(entrance.video, entrance.window)
        }
    }

    @Test
    fun si_la_escena_se_va_antes_el_video_sigue_su_camino_sin_saltos() {
        waiting()
        entrance.picture(true)
        repeat(25) { frame() }
        val before = entrance.video
        entrance.clayGone()
        frame()
        assertTrue(entrance.moving)
        assertEquals(before.width, entrance.video.width, 40f)
    }

    @Test
    fun dos_que_preguntan_en_el_mismo_cuadro_ven_lo_mismo() {
        waiting()
        entrance.picture(true)
        frame()
        frame(100)
        val before = entrance.video
        entrance.step(now)
        place()
        assertEquals(before, entrance.video)
    }

    @Test
    fun sin_escena_a_la_vista_la_imagen_va_directa_a_su_sitio() {
        place()
        entrance.picture(true)
        assertFalse(entrance.open || entrance.moving)
        assertEquals(1080f, entrance.video.width)
        // Se vio, pero ya no está: por ejemplo, al volver de otra app.
        entrance.picture(false)
        entrance.clayAt(clay, 44f, now)
        entrance.clayAt(clay, 44f, now + 400_000_000)
        entrance.clayGone()
        entrance.picture(true)
        place()
        assertFalse(entrance.open)
        assertEquals(1080f, entrance.video.width)
    }

    @Test
    fun la_ultima_imagen_no_se_mueve_hasta_que_la_escena_la_tapa() {
        waiting()
        entrance.picture(true)
        repeat(60) { frame() }
        entrance.picture(false)
        for (ms in listOf(8, 100, 200)) {
            now += ms * 1_000_000L
            entrance.clayAt(clay, 44f, now)
            place()
            assertEquals(1080f, entrance.video.width)
        }
        now += 50_000_000
        entrance.clayAt(clay, 44f, now)
        place()
        assertTrue("tapada, vuelve a esperar en su sitio", entrance.video.width < 600)
    }

    @Test
    fun si_la_ventana_cambia_de_forma_termina_de_golpe() {
        waiting()
        entrance.picture(true)
        repeat(10) { frame() }
        assertTrue(entrance.moving)
        entrance.cut()
        entrance.place(100f, 0f, 1600f, 900f)
        assertFalse(entrance.moving)
        assertEquals(Rect(100f, 0f, 1700f, 900f), entrance.video)
    }

    @Test
    fun se_toca_lo_que_se_ve_aunque_vaya_de_camino() {
        waiting()
        entrance.picture(true)
        repeat(15) { frame() }
        val seen = entrance.video
        assertEquals(1080 * 0.3f, entrance.settledX(seen.left + seen.width * 0.3f), 0.1f)
        assertEquals(648 + 607.5f * 0.8f, entrance.settledY(seen.top + seen.height * 0.8f), 0.1f)
        repeat(60) { frame() }
        assertEquals("al llegar no se corrige nada", 321f, entrance.settledX(321f))
    }
}
