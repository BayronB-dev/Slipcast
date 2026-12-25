package dev.mirror.app.session

import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Codec
import dev.mirror.app.core.Quality
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VideoRequestTest {
    /** Lo que declara el moto g60 real. */
    private val hevc = DecoderLimits(Codec.HEVC, 4096, 2176, 153)
    private val h264 = DecoderLimits(Codec.H264, 4096, 2176, 91)
    private val screen = Screen(1080, 2460, 120f)

    private fun request(
        decoders: List<DecoderLimits> = listOf(h264, hevc),
        screen: Screen = this.screen,
        maxFps: Int = 120,
    ) = viewRequest(decoders, screen, AppSettings(), 0, maxFps)

    @Test
    fun hevc_primero_y_a_todo_lo_que_da_la_pantalla() {
        val view = request()
        assertEquals(listOf(Codec.HEVC, Codec.H264), view.codecs)
        assertEquals(2460 to 1080, view.maxWidth to view.maxHeight)
        assertEquals(120, view.maxFps)
    }

    @Test
    fun da_igual_como_este_girado_el_celular() {
        assertEquals(request(), request(screen = Screen(2460, 1080, 119.9f)))
    }

    @Test
    fun los_cuadros_por_segundo_dependen_de_la_pantalla_y_del_decodificador() {
        assertEquals("si no siguió el ritmo", 60, request(maxFps = 60).maxFps)
        assertEquals(60, request(screen = Screen(1080, 2460, 60f)).maxFps)
        assertEquals(90, request(screen = Screen(1080, 2460, 90f)).maxFps)
        assertEquals(90, request(listOf(hevc.copy(fpsAt1080 = 120), h264)).maxFps)
        assertEquals("solo cuenta el que se va a usar", 60, request(listOf(h264)).maxFps)
        assertEquals("sin datos, lo seguro", 60, request(listOf(h264.copy(fpsAt1080 = 0))).maxFps)
    }

    @Test
    fun sin_hevc_o_sin_nada_por_hardware_queda_h264() {
        assertEquals(listOf(Codec.H264), request(listOf(h264)).codecs)
        assertEquals(listOf(Codec.H264), request(emptyList()).codecs)
        assertEquals(60, request(emptyList()).maxFps)
    }

    @Test
    fun una_pantalla_pequena_pide_igual_1080p_y_un_decodificador_corto_manda() {
        val small = request(screen = Screen(720, 1600, 60f))
        assertEquals(1920 to 1080, small.maxWidth to small.maxHeight)
        val weak = request(listOf(DecoderLimits(Codec.H264, 1280, 720, 60)))
        assertEquals(1280 to 720, weak.maxWidth to weak.maxHeight)
    }

    @Test
    fun lleva_los_ajustes_del_usuario() {
        val view = viewRequest(listOf(h264), screen, AppSettings(quality = Quality.SHARP, audio = false), 2)
        assertEquals(Quality.SHARP, view.quality)
        assertFalse(view.audio)
        assertEquals(2, view.monitor)
    }

    @Test
    fun si_el_celular_no_sigue_el_ritmo_se_nota_en_tres_segundos() {
        val guard = PaceGuard()
        assertFalse(guard.tooFast(9_000, 120))
        assertFalse(guard.tooFast(25_000, 120))
        assertFalse(guard.tooFast(25_000, 120))
        assertFalse("uno bueno por medio", guard.tooFast(9_000, 120))
        repeat(2) { assertFalse(guard.tooFast(25_000, 120)) }
        assertTrue(guard.tooFast(25_000, 120))
        repeat(9) { assertFalse("menos de 60 no se pide", guard.tooFast(60_000, 60)) }
    }
}
