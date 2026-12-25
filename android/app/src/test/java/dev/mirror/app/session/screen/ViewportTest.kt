package dev.mirror.app.session.screen

import kotlin.math.abs
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Con las medidas del moto g60: 1080x2460 píxeles, 2,625 píxeles por dp y la cámara arriba. */
class ViewportTest {
    private val density = 2.625f
    private val margin = 48 * density

    private fun landscape(notch: Float = 100f) = Viewport(density).apply { setArea(notch, 0f, 2460f, 1080f, 0.5f, 0.5f) }
    private fun portrait(notch: Float = 100f) = Viewport(density).apply { setArea(0f, notch, 1080f, 2460f, 0.5f, 0.5f) }

    private fun Viewport.x(u: Float) = left + u * width
    private fun Viewport.y(v: Float) = top + v * height
    private fun Viewport.arrive() {
        while (step(8f)) { /* avanza */ }
    }

    @Test
    fun al_empezar_se_ve_entera_y_sin_tocar_la_muesca() {
        landscape().run {
            assertEquals(1920f, width, 0.5f)
            assertEquals(1080f, height, 0.5f)
            assertEquals(320f, left, 0.5f)
            assertEquals(1f, scale, 0.001f)
        }
        portrait().run {
            assertEquals(1080f, width, 0.5f)
            assertEquals(607.5f, height, 0.5f)
            assertTrue(top > 100 && top + height < 2460)
            assertEquals(0.5625f, scale, 0.001f)
        }
    }

    @Test
    fun al_ampliar_lo_que_hay_bajo_los_dedos_sigue_ahi() {
        landscape().run {
            zoomBy(3f, 1300f, 500f, 0f, 0f)
            val u = u(900f)
            val v = v(700f)
            zoomBy(1.2f, 900f, 700f, 40f, -25f)
            assertEquals(940f, x(u), 0.1f)
            assertEquals(675f, y(v), 0.1f)
        }
    }

    @Test
    fun la_ampliacion_va_de_1_a_5() {
        landscape().run {
            repeat(50) { zoomBy(1.3f, 900f, 700f, 0f, 0f) }
            assertEquals(5f, zoom, 0f)
            repeat(50) { zoomBy(0.7f, 100f, 100f, 30f, 0f) }
            assertEquals(1f, zoom, 0f)
            assertEquals(320f, left, 0.5f)
            assertEquals(0f, top, 0.5f)
        }
    }

    @Test
    fun ampliada_no_deja_huecos_y_se_llega_a_todos_los_bordes() {
        landscape().run {
            zoomBy(2f, 1200f, 500f, 0f, 0f)
            zoomBy(1f, 0f, 0f, 9000f, 9000f)
            // El borde de la imagen queda junto a la muesca, no debajo.
            assertEquals(100f, left, 0.01f)
            assertEquals(0f, top, 0.01f)
            zoomBy(1f, 0f, 0f, -9000f, -9000f)
            assertEquals(2460f, left + width, 0.01f)
            assertEquals(1080f, top + height, 0.01f)
        }
    }

    @Test
    fun la_vista_acompana_al_cursor_sin_saltos() {
        for (seed in 1..60) {
            val random = Random(seed)
            val view = if (seed % 2 == 0) landscape() else portrait()
            view.zoomBy(1f + 4 * random.nextFloat(), 600f, 500f, 0f, 0f)
            var u = view.visibleU(random.nextFloat())
            var v = view.visibleV(random.nextFloat())
            repeat(300) {
                val toU = (u + (random.nextFloat() - 0.5f) * 0.1f).coerceIn(0f, 1f)
                val toV = (v + (random.nextFloat() - 0.5f) * 0.1f).coerceIn(0f, 1f)
                val left = view.left
                val top = view.top
                view.follow(u, v, toU, toV)
                assertTrue(abs(view.left - left) <= abs(toU - u) * view.width + 0.1f)
                assertTrue(abs(view.top - top) <= abs(toV - v) * view.height + 0.1f)
                u = toU
                v = toV
                // Siempre a la vista, aunque sea en el mismo borde.
                val right = if (seed % 2 == 0) 2460f else 1080f
                assertTrue("semilla $seed: ${view.x(u)}", view.x(u) in -0.1f..right + 0.1f)
            }
        }
    }

    @Test
    fun lejos_del_borde_de_la_imagen_el_cursor_guarda_distancia_con_el_de_la_pantalla() {
        landscape().run {
            zoomBy(4f, 1280f, 540f, 0f, 0f)
            var u = u(1280f)
            repeat(40) {
                follow(u, 0.5f, u + 0.005f, 0.5f)
                u += 0.005f
            }
            assertEquals(2460f - margin, x(u), 0.5f)
        }
    }

    @Test
    fun el_cursor_alcanza_la_esquina_de_la_imagen() {
        landscape().run {
            zoomBy(4f, 1280f, 540f, 0f, 0f)
            follow(0.5f, 0.5f, 0f, 0f)
            assertEquals(100f, x(0f), 0.1f)
            assertEquals(0f, y(0f), 0.1f)
        }
    }

    @Test
    fun con_el_teclado_en_horizontal_la_zona_del_cursor_queda_a_la_vista() {
        for (v in listOf(0f, 0.3f, 0.8f, 1f)) {
            landscape().run {
                setFloor(320f, 0.5f, v)
                assertTrue("se desliza", gliding || v < 0.2f)
                arrive()
                assertEquals("no cambia de tamaño", 1f, zoom, 0f)
                assertTrue("v=$v queda en ${y(v)}", y(v) in -0.5f..320.5f)
                assertTrue("sin huecos", top <= 0.5f && top + height >= 319.5f)
                setFloor(Float.MAX_VALUE, 0.5f, v)
                arrive()
                assertEquals(0f, top, 0.5f)
            }
        }
    }

    @Test
    fun con_el_teclado_en_vertical_la_imagen_sube_entera() {
        portrait().run {
            val before = top
            setFloor(1300f, 0.5f, 0.9f)
            assertEquals("sin salto", before, top, 0.5f)
            arrive()
            assertTrue(top < before && top >= 100f && top + height <= 1300f)
        }
    }

    @Test
    fun un_teclado_enorme_no_rompe_nada() {
        landscape().run {
            setFloor(-500f, 0.5f, 0.5f)
            arrive()
            assertTrue(y(0.5f) in 0f..130f)
            assertTrue(visibleV(0.9f) in 0f..1f)
        }
    }

    @Test
    fun al_girar_se_conserva_a_la_vista_el_cursor() {
        landscape().run {
            zoomBy(3f, 400f, 200f, 0f, 0f)
            val u = visibleU(0.1f)
            val v = visibleV(0.2f)
            setArea(0f, 100f, 1080f, 2460f, u, v)
            assertEquals(3f, zoom, 0f)
            assertTrue(x(u) in 0f..1080f && y(v) in 100f..2460f)
            assertFalse(gliding)
        }
    }

    @Test
    fun una_pantalla_de_otra_forma_se_ve_entera() {
        portrait().run {
            setImage(3440, 1440, 0.5f, 0.5f)
            assertEquals(1080f, width, 0.5f)
            assertEquals(1080f * 1440 / 3440, height, 0.5f)
            setImage(1080, 1920, 0.5f, 0.5f)
            assertEquals(1080f, width, 0.5f)
            assertEquals(1920f, height, 0.5f)
        }
    }

    @Test
    fun el_cursor_no_puede_quedar_fuera_de_lo_que_se_ve() {
        landscape().run {
            zoomBy(5f, 100f, 0f, 0f, 0f)
            val u = visibleU(0.9f)
            val v = visibleV(0.9f)
            assertTrue(x(u) in 100f..2460f - 20 && y(v) in 0f..1080f - 20)
            assertEquals("lo visible no se toca", 0.1f, visibleU(0.1f), 0f)
            assertEquals("el borde de la imagen vale", 0f, visibleU(0f), 0f)
        }
    }

    @Test
    fun con_un_raton_se_recorre_toda_la_imagen_y_el_cursor_va_bajo_el_puntero() {
        landscape().run {
            zoomBy(3f, 1280f, 540f, 0f, 0f)
            for (px in listOf(100f, 700f, 1500f, 2460f)) {
                magnify(px, 540f)
                arrive()
                val u = u(px)
                assertEquals((px - 100f) / 2360f, u, 0.001f)
                assertEquals(px, x(u), 0.5f)
            }
        }
    }
}
