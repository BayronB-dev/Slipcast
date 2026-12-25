package dev.mirror.app.control

import dev.mirror.app.core.Codec
import dev.mirror.app.core.Quality
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.ViewRequest
import kotlin.math.abs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CapturePlanTest {
    /** El codificador del Snapdragon 732G: 57 cuadros por segundo medidos a 1920x1088. */
    private object Sm7150 : EncoderLimits {
        override val step = 2
        override fun fps(width: Int, height: Int): Double {
            if (minOf(width, height) < 96 || maxOf(width, height) > 4096) return 0.0
            return 57.0 * 8160 / (((width + 15) / 16) * ((height + 15) / 16))
        }
        override fun top(width: Int, height: Int) = fps(width, height) * 2
    }

    private class Fixed(private val value: Double, override val step: Int = 2, private val most: Double = value) : EncoderLimits {
        override fun fps(width: Int, height: Int) = value
        override fun top(width: Int, height: Int) = most
    }

    private fun view(w: Int = 4096, h: Int = 4096, fps: Int = 60, quality: Quality = Quality.AUTO) =
        ViewRequest(StreamKind.PHONE_SCREEN, listOf(Codec.H264), w, h, fps, false, quality)

    private fun plan(view: ViewRequest, limits: EncoderLimits = Sm7150, w: Int = 1080, h: Int = 2460) =
        checkNotNull(CapturePlan.choose(w, h, view, limits))

    private fun checkShape(plan: CapturePlan, w: Int = 1080, h: Int = 2460) {
        assertEquals(0, plan.width % 2)
        assertEquals(0, plan.height % 2)
        // Un píxel de más o de menos no deja bandas negras visibles.
        assertTrue("$plan", abs(plan.width.toDouble() / plan.height - w.toDouble() / h) < 0.002)
    }

    @Test
    fun cabe_en_lo_que_pide_el_pc() {
        val plan = plan(view(1080, 1000))
        checkShape(plan)
        assertEquals(1000, plan.height)
        assertEquals(60, plan.fps)
    }

    @Test
    fun girado_se_aprovecha_igual() {
        // El PC pidió pensando en vertical; al girar no debe quedar diminuto.
        val plan = plan(view(1080, 2460), Fixed(120.0), w = 2460, h = 1080)
        checkShape(plan, 2460, 1080)
        assertTrue("$plan", plan.width > 2000)
    }

    @Test
    fun nunca_agranda() {
        val plan = plan(view(4000, 4000), Fixed(120.0), w = 720, h = 1600)
        assertEquals(720 to 1600, plan.width to plan.height)
    }

    @Test
    fun baja_el_tamano_para_sostener_los_cuadros() {
        val plan = plan(view())
        checkShape(plan)
        assertEquals(60, plan.fps)
        assertTrue("$plan", Sm7150.fps(plan.width, plan.height) >= 57)
        assertTrue("no más de lo necesario: $plan", plan.width in 900..960)
    }

    @Test
    fun con_nitidez_conserva_el_tamano_y_cede_en_cuadros() {
        val plan = plan(view(quality = Quality.SHARP))
        assertEquals(1080 to 2460, plan.width to plan.height)
        assertTrue("$plan", plan.fps in 40..45)
    }

    @Test
    fun con_rapidez_basta_con_720() {
        val plan = plan(view(quality = Quality.SPEED))
        checkShape(plan)
        assertTrue("$plan", plan.width in 700..720)
        assertEquals(60, plan.fps)
    }

    @Test
    fun si_ningun_tamano_llega_se_queda_con_el_mas_fluido() {
        val plan = plan(view(), Fixed(24.0))
        checkShape(plan)
        assertEquals(24, plan.fps)
    }

    /** Encoger la pantalla del celular para pasar de 60 a 120 cuadros borraría el texto. */
    @Test
    fun los_cuadros_de_mas_no_cuestan_tamano() {
        val sixty = plan(view(fps = 60))
        val more = plan(view(fps = 120))
        assertEquals(sixty.width to sixty.height, more.width to more.height)
        assertEquals("aquí no da más", 60, more.fps)
        assertEquals(120, plan(view(w = 1080, h = 1000, fps = 120), Fixed(130.0)).fps)
        assertEquals(97, plan(view(w = 1080, h = 1000, fps = 120), Fixed(97.4)).fps)
    }

    /** Medido en el moto g60: así un cuadro espera la mitad; pasarse del tope lo cierra. */
    @Test
    fun se_le_pide_ir_al_doble_sin_pasarse_de_lo_que_admite() {
        assertEquals(120, plan(view(), Fixed(60.0, most = 240.0)).speed)
        assertEquals(62, plan(view(), Fixed(60.0, most = 93.5)).speed)
        assertEquals("sin margen no se le pide nada", 60, plan(view(), Fixed(60.0, most = 60.0)).speed)
        assertEquals(60, plan(view(), Fixed(60.0, most = 0.0)).speed)
    }

    /** Lo que pide el visor con un monitor de 165 Hz: el doble era el chip entero, y no cabía otro video en el celular. */
    @Test
    fun a_120_cuadros_deja_chip_para_el_video_de_otra_app() {
        // En bloques por segundo: 979.200 es lo máximo del moto g60 por video, y con 1.256.640 se cerró.
        val blocks = 43 * 97
        val plan = plan(view(1548, 1548, fps = 120), Fixed(120.0, most = 979_200.0 / blocks))
        assertEquals(CapturePlan(680, 1548, fps = 120, speed = 156), plan)
        val otherVideo = 120 * 68 * 60
        assertTrue(blocks * plan.speed + otherVideo < 1_256_640)
    }

    @Test
    fun respeta_la_alineacion_del_codificador() {
        val plan = plan(view(), Fixed(120.0, step = 16))
        assertEquals(0, plan.width % 16)
        assertEquals(0, plan.height % 16)
    }

    @Test
    fun sin_limite_util_se_usa_el_tamano_real() {
        for (view in listOf(view(0, 0), view(-5, 100), view(3, 3))) {
            assertEquals(720 to 1600, plan(view, Fixed(120.0), w = 720, h = 1600).let { it.width to it.height })
        }
    }

    @Test
    fun peticiones_absurdas_no_rompen_nada() {
        assertNull(CapturePlan.choose(1080, 2460, view(), Fixed(0.0)))
        assertNull(CapturePlan.choose(0, 0, view(), Sm7150))
        for (view in listOf(view(0, 0), view(1, 1), view(-5, 100), view(fps = 0), view(fps = 1000))) {
            CapturePlan.choose(1080, 2460, view, Sm7150)?.let {
                assertTrue("$it", it.width >= 96 && it.height >= 96 && it.fps in 1..120)
            }
        }
    }

    /**
     * Lo que declara un codificador en su `media_codecs*.xml`, leído como lo lee Android 14: [measured] vale para el
     * tamaño medido más parecido y se reparte entre los bloques del que se pregunta.
     */
    private class Declared(
        private val width: Int, private val height: Int, override val step: Int, private val swaps: Boolean, private val pace: Int,
        private val promised: List<Triple<Int, Int, Int>>, private val measured: Map<Pair<Int, Int>, Int> = emptyMap(),
    ) : EncoderLimits {
        private fun blocks(w: Int, h: Int) = (w + 15) / 16 * ((h + 15) / 16)
        private fun covers(w: Int, h: Int, fps: Int) = promised.any { (pw, ph, rate) ->
            blocks(pw, ph) >= blocks(w, h) && rate >= fps && blocks(pw, ph) * rate >= blocks(w, h) * fps
        }

        override fun top(width: Int, height: Int): Double {
            val fits = if (swaps) maxOf(width, height) <= maxOf(this.width, this.height) && minOf(width, height) <= minOf(this.width, this.height)
            else width <= this.width && height <= this.height
            return if (fits && minOf(width, height) >= 128) pace.toDouble() / blocks(width, height) else 0.0
        }

        private fun measured(width: Int, height: Int): Double? {
            val (size, fps) = measured.minByOrNull { (size, _) -> abs(blocks(size.first, size.second) - blocks(width, height)) } ?: return null
            return fps.toDouble() * blocks(size.first, size.second) / blocks(width, height)
        }

        override fun fps(width: Int, height: Int): Double {
            val top = top(width, height)
            listOf(240, 120, 90, 60).firstOrNull { covers(width, height, it) }?.let { return minOf(top, it.toDouble()) }
            return minOf(top, measured(width, height) ?: top)
        }

        override fun hoped(width: Int, height: Int): Double {
            val sizes = listOf(3840 to 2160, 2560 to 1440, 1920 to 1080, 1280 to 720)
            val pace = sizes.maxOf { (w, h) -> blocks(w, h) * (listOf(240, 120, 90, 60, 30).firstOrNull { covers(w, h, it) } ?: 0) }
            return minOf(top(width, height), maxOf(measured(width, height) ?: 0.0, pace.toDouble() / blocks(width, height)))
        }
    }

    private val motoG60 = Declared(4096, 4096, 2, true, 979_200, listOf(Triple(1920, 1080, 120)), mapOf((1920 to 1080) to 16))
    private val galaxyA14 = Declared(4096, 4096, 2, true, 489_600, listOf(Triple(1920, 1080, 60)),
        mapOf((320 to 240) to 189, (720 to 480) to 85, (1280 to 720) to 47, (1920 to 1080) to 24))
    private val galaxyS20 = Declared(8192, 8192, 2, true, 3_888_000, listOf(Triple(1920, 1080, 240), Triple(3840, 2160, 120)),
        mapOf((320 to 240) to 94, (720 to 480) to 50, (1280 to 720) to 25, (1920 to 1080) to 20))
    private val pixel7 = Declared(4096, 4096, 2, true, 489_600, listOf(Triple(1920, 1080, 60)), mapOf((1920 to 1080) to 58, (1280 to 720) to 151))
    private val redmi9A = Declared(1920, 1080, 2, true, 245_760, listOf(Triple(1920, 1080, 30)),
        mapOf((320 to 240) to 161, (720 to 480) to 67, (1280 to 720) to 29))
    private val redmiNote10 = Declared(2560, 1440, 16, true, 983_040, listOf(Triple(1920, 1080, 30)),
        mapOf((320 to 240) to 468, (720 to 480) to 142, (1280 to 720) to 64, (1920 to 1080) to 30))
    private val redmi13C = Declared(2560, 1440, 16, false, 432_000, listOf(Triple(1920, 1080, 60), Triple(2560, 1440, 30)),
        mapOf((320 to 240) to 93, (720 to 480) to 142, (1280 to 720) to 64, (1920 to 1080) to 30))

    private fun size(plan: CapturePlan) = "${plan.width}x${plan.height}@${plan.fps}"

    /** Un celular que promete poco no puede acabar mostrándose en 400 puntos de ancho. */
    @Test
    fun lo_que_declara_de_menos_no_encoge_la_pantalla_hasta_no_leerse() {
        val big = view(4096, 4096)
        val before = CapturePlan.choose(720, 1600, big, redmi9A, strict = true)!!
        assertTrue("así quedaba: ${size(before)}", before.width < 420)
        val now = plan(big, redmi9A, 720, 1600)
        assertEquals("720x1600@54", size(now))
        assertTrue("sin pasar de su tope: $now", now.speed <= redmi9A.top(now.width, now.height))
        assertEquals("720x1600@54", size(plan(big, redmiNote10, 1080, 2400)))
        // Quien pide poco sitio sigue recibiendo justo eso.
        assertEquals(620, plan(view(1080, 620), redmi9A, 720, 1600).height)
    }

    /** Si ni así llega a 30 cuadros, se le piden 30 al menor tamaño que se lee: al mayor iría a saltos. */
    @Test
    fun al_mas_lento_se_le_pide_el_menor_que_se_lee() {
        val slow = Declared(1920, 1080, 2, true, 245_760, emptyList(), mapOf((1280 to 720) to 25))
        assertEquals("720x1600@30", size(plan(view(4096, 4096), slow, 1080, 2400)))
        // Lo que no admite no se le pide.
        val stuck = Declared(1920, 1080, 2, true, 90_000, emptyList(), mapOf((1280 to 720) to 10))
        assertEquals("720x1600@20", size(plan(view(4096, 4096), stuck, 1080, 2400)))
    }

    /** Después de un fallo se le hace caso a lo que promete. */
    @Test
    fun si_ya_fallo_no_se_pasa_de_lo_que_promete() {
        for ((phone, w, h) in listOf(Triple(redmi9A, 720, 1600), Triple(redmiNote10, 1080, 2400))) {
            val plan = CapturePlan.choose(w, h, view(), phone, strict = true)!!
            assertTrue("$plan", phone.fps(plan.width, plan.height) >= 57)
        }
    }

    /** Donde lo que promete ya da un tamaño que se lee, nada cambia. */
    @Test
    fun los_que_prometen_bastante_siguen_igual() {
        val views = listOf(
            view(), view(1548, 1548, fps = 120), view(1080, 620), view(quality = Quality.SHARP), view(quality = Quality.SPEED), view(fps = 30),
            view(1080, 2460), view(620, 300),
        )
        val phones = listOf(motoG60 to (1080 to 2460), Sm7150 to (1080 to 2460), galaxyA14 to (1080 to 2408), galaxyS20 to (1080 to 2400), pixel7 to (1080 to 2400), redmi13C to (720 to 1600))
        for ((phone, size) in phones) for (view in views) for ((w, h) in listOf(size, size.second to size.first)) {
            assertEquals("$size $view", CapturePlan.choose(w, h, view, phone, strict = true), CapturePlan.choose(w, h, view, phone))
        }
        assertEquals("928x2114@60", size(plan(view(), motoG60)))
        assertEquals("938x2090@60", size(plan(view(), galaxyA14, 1080, 2408)))
        assertEquals("624x1408@60", size(plan(view(), redmi13C, 720, 1600)))
    }
}
