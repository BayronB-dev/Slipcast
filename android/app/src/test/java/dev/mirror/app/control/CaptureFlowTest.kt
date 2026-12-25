package dev.mirror.app.control

import dev.mirror.app.core.Codec
import dev.mirror.app.core.Quality
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.ViewRequest
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class CaptureFlowTest {
    private object Fast : EncoderLimits {
        override val step = 2
        override fun fps(width: Int, height: Int) = 120.0
        override fun top(width: Int, height: Int) = 240.0
    }

    /** Un celular de mentira: apunta lo que se le pide y comprueba que tenga sentido. */
    private class Phone : CaptureFlow.Stage<String> {
        val log = ArrayList<String>()
        val plans = ArrayList<CapturePlan>()
        val ended = ArrayList<Pair<String, StreamEndReason>>()
        var answer: CompletableDeferred<Boolean>? = null
        var asked = 0
        var held = false
        override var keepsAsking = false
        var encodes = true
        private var encoding: String? = null
        private var surface: String? = null
        private var count = 0

        override suspend fun hold(): Boolean {
            if (held) return true
            asked++
            held = answer?.await() ?: true
            return held
        }

        override fun limits(codec: Codec) = Fast.takeIf { codec == Codec.H264 }

        override fun encode(peer: String, plan: CapturePlan, codec: Codec): String? {
            check(held) { "codifica sin permiso" }
            check(surface == null) { "la superficie anterior sigue puesta" }
            if (!encodes) return null
            log += "codifica $peer ${plan.width}x${plan.height}"
            plans += plan
            return "superficie ${count++}".also { encoding = it }
        }

        override fun draw(surface: String?, plan: CapturePlan?) {
            check(held) { "dibuja sin permiso" }
            if (surface != null) check(surface == encoding) { "superficie equivocada" }
            this.surface = surface
            log += if (surface == null) "pausa" else "dibuja ${checkNotNull(plan).width}x${plan.height}"
        }

        override fun stopEncoding() {
            check(surface == null) { "detiene el codificador con la superficie puesta" }
            check(encoding != null) { "no estaba codificando" }
            encoding = null
            log += "para"
        }

        override fun release() {
            check(surface == null && encoding == null) { "suelta el permiso mientras se ve" }
            held = false
            log += "suelta"
        }

        override fun ended(peer: String, reason: StreamEndReason) {
            ended += peer to reason
        }

        fun lost() {
            held = false
            surface = null
        }
    }

    private val phone = Phone()

    private fun view(w: Int = 1080, h: Int = 2460, codecs: List<Codec> = listOf(Codec.HEVC, Codec.H264)) =
        ViewRequest(StreamKind.PHONE_SCREEN, codecs, w, h, 60, false, Quality.SHARP)

    private fun run(test: suspend TestScope.(CaptureFlow<String>) -> Unit) = runTest(StandardTestDispatcher()) {
        val flow = CaptureFlow(backgroundScope, phone, 1080 to 2460)
        runCurrent()
        test(flow)
    }

    @Test
    fun empezar_a_ver_arranca_una_sola_vez() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        assertEquals(listOf("pausa", "codifica pc 1080x2460", "dibuja 1080x2460"), phone.log)
    }

    @Test
    fun girar_cambia_de_tamano_la_misma_proyeccion() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        phone.log.clear()
        flow.resized(2460, 1080)
        runCurrent()
        assertEquals(listOf("pausa", "codifica pc 2460x1080", "dibuja 2460x1080"), phone.log)
        flow.resized(2460, 1080)
        runCurrent()
        assertEquals("el mismo tamaño no reinicia nada", 3, phone.log.size)
        assertEquals(1, phone.asked)
        assertEquals("girar no corta la sesión", "pc", flow.showing.value)
    }

    @Test
    fun se_distingue_quien_espera_de_quien_ya_ve() = run { flow ->
        val answer = CompletableDeferred<Boolean>().also { phone.answer = it }
        flow.start("pc", view())
        runCurrent()
        assertEquals("pc" to null, flow.viewer.value to flow.showing.value)
        answer.complete(true)
        runCurrent()
        assertEquals("pc", flow.showing.value)
        flow.stop()
        runCurrent()
        assertEquals(null, flow.showing.value)
    }

    @Test
    fun repetir_la_peticion_vuelve_a_empezar() = run { flow ->
        // Tras reconectar, el PC necesita saber otra vez cómo es la imagen.
        val same = view()
        flow.start("pc", same)
        runCurrent()
        flow.start("pc", same)
        runCurrent()
        assertEquals(2, phone.log.count { it.startsWith("codifica") })
    }

    @Test
    fun al_dejar_de_ver_se_pausa_y_se_suelta_mas_tarde() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        phone.log.clear()
        flow.stop()
        runCurrent()
        assertEquals(listOf("pausa", "para"), phone.log)
        advanceTimeBy(CaptureFlow.KEEP_MS + 1)
        assertEquals(listOf("pausa", "para", "suelta"), phone.log)
        flow.start("pc", view())
        runCurrent()
        assertEquals(2, phone.asked)
        assertEquals(emptyList<Pair<String, StreamEndReason>>(), phone.ended)
    }

    @Test
    fun volver_a_ver_antes_no_la_suelta() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        flow.stop()
        advanceTimeBy(CaptureFlow.KEEP_MS / 2)
        flow.start("pc", view())
        advanceTimeBy(CaptureFlow.KEEP_MS * 3)
        assertTrue("suelta" !in phone.log)
        assertEquals(1, phone.asked)
    }

    @Test
    fun si_pedirla_molesta_se_conserva() = run { flow ->
        phone.keepsAsking = true
        flow.start("pc", view())
        runCurrent()
        flow.stop()
        advanceTimeBy(CaptureFlow.KEEP_MS * 10)
        assertTrue("suelta" !in phone.log)
    }

    @Test
    fun sin_permiso_se_avisa_una_vez() = run { flow ->
        phone.answer = CompletableDeferred(false)
        flow.start("pc", view())
        runCurrent()
        flow.resized(2460, 1080)
        runCurrent()
        assertEquals(listOf("pc" to StreamEndReason.PERMISSION_MISSING), phone.ended)
        assertEquals(1, phone.asked)
    }

    @Test
    fun si_dejan_de_mirar_mientras_se_pregunta_no_se_captura() = run { flow ->
        val answer = CompletableDeferred<Boolean>().also { phone.answer = it }
        flow.start("pc", view())
        runCurrent()
        flow.stop()
        runCurrent()
        answer.complete(true)
        phone.held = true
        flow.gained()
        runCurrent()
        assertTrue(phone.log.none { it.startsWith("codifica") })
        assertEquals(emptyList<Pair<String, StreamEndReason>>(), phone.ended)
        advanceTimeBy(CaptureFlow.KEEP_MS + 1)
        assertEquals("suelta", phone.log.last())
    }

    @Test
    fun si_la_cortan_desde_el_celular_se_avisa() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        phone.log.clear()
        phone.lost()
        flow.lost()
        runCurrent()
        assertEquals(listOf("para"), phone.log)
        assertEquals(listOf("pc" to StreamEndReason.STOPPED_LOCALLY), phone.ended)
        flow.start("pc", view())
        runCurrent()
        assertEquals(2, phone.asked)
        assertTrue(phone.log.last().startsWith("dibuja"))
    }

    @Test
    fun un_fallo_se_reintenta_y_a_la_segunda_con_menos_tamano() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        flow.failed()
        advanceTimeBy(2_000)
        flow.failed()
        advanceTimeBy(2_000)
        val sizes = phone.log.filter { it.startsWith("codifica") }
        assertEquals("codifica pc 1080x2460", sizes[1])
        assertEquals("codifica pc 720x1640", sizes[2])
        assertEquals("tras un fallo no se le apura", listOf(120, 60, 60), phone.plans.map { it.speed })
        repeat(3) { flow.failed(); advanceTimeBy(5_000) }
        assertEquals(listOf("pc" to StreamEndReason.FAILED), phone.ended)
        assertEquals("para", phone.log.last())
        flow.failed()
        runCurrent()
        assertEquals("sin nadie mirando no pasa nada", 1, phone.ended.size)
    }

    /** El visor ya pide menos de 720 de ancho: bajar solo la calidad dejaba la petición igual. */
    @Test
    fun los_reintentos_piden_menos_aunque_ya_se_pidiera_poco() = run { flow ->
        flow.start("pc", view(1548, 1548).copy(maxFps = 120, quality = Quality.AUTO))
        runCurrent()
        repeat(3) { flow.failed(); advanceTimeBy(2_000) }
        assertEquals(
            listOf("680x1548 a 120", "680x1548 a 120", "510x1162 a 60", "510x1162 a 60"),
            phone.plans.map { "${it.width}x${it.height} a ${it.fps}" },
        )
    }

    /** Según el celular, el exceso se nota al abrirlo o cuando ya está en marcha. */
    @Test
    fun si_no_llega_a_abrirse_tambien_se_reintenta() = run { flow ->
        phone.encodes = false
        flow.start("pc", view())
        advanceTimeBy(500)
        phone.encodes = true
        advanceTimeBy(1_000)
        assertEquals(emptyList<Pair<String, StreamEndReason>>(), phone.ended)
        assertEquals("pc", flow.showing.value)
    }

    @Test
    fun un_fallo_suelto_no_cuenta_para_siempre() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        repeat(10) {
            flow.failed()
            advanceTimeBy(10 * 60_000)
        }
        assertEquals(emptyList<Pair<String, StreamEndReason>>(), phone.ended)
        assertEquals("codifica pc 1080x2460", phone.log.last { it.startsWith("codifica") })
    }

    @Test
    fun sin_codificador_o_sin_codec_comun_se_avisa() = run { flow ->
        flow.start("pc", view(codecs = listOf(Codec.HEVC)))
        runCurrent()
        phone.encodes = false
        flow.start("otro", view())
        advanceTimeBy(5_000)
        assertEquals(listOf("pc" to StreamEndReason.FAILED, "otro" to StreamEndReason.FAILED), phone.ended)
        assertEquals("sin códec no se pregunta nada", 1, phone.asked)
    }

    @Test
    fun el_ultimo_que_entra_se_queda_con_la_imagen() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        flow.start("otro", view())
        runCurrent()
        assertEquals(listOf("pc" to StreamEndReason.STOPPED_LOCALLY), phone.ended)
        assertEquals("otro", flow.viewer.value)
        flow.stop("pc")
        runCurrent()
        assertEquals("otro", flow.viewer.value)
        flow.stop("otro")
        runCurrent()
        assertEquals(null, flow.viewer.value)
    }

    @Test
    fun al_cerrar_no_queda_nada_en_marcha() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        flow.finish()
        assertEquals("para", phone.log.last())
        phone.release()
        advanceTimeBy(CaptureFlow.KEEP_MS * 2)
        assertEquals("suelta", phone.log.last())
        assertEquals(1, phone.log.count { it == "suelta" })
    }

    @Test
    fun cortar_desde_aqui_avisa_al_pc() = run { flow ->
        flow.start("pc", view())
        runCurrent()
        flow.cut()
        runCurrent()
        assertEquals(listOf("pc" to StreamEndReason.STOPPED_LOCALLY), phone.ended)
        assertEquals("para", phone.log.last())
        flow.cut()
        runCurrent()
        assertEquals(1, phone.ended.size)
    }
}
