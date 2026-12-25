package dev.mirror.app.control

import dev.mirror.app.core.PhoneSound
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test

/** Cuándo va al PC el sonido de este celular, y el silencio que se devuelve. */
@OptIn(ExperimentalCoroutinesApi::class)
class SoundFlowTest {
    /** Un celular de mentira: apunta lo que empieza, lo que para y lo que contesta. */
    private class Phone : SoundFlow.Stage {
        val log = ArrayList<String>()
        var gives = true
        var tell: (PhoneSound) -> Unit = {}

        override suspend fun send(peer: String, tell: (PhoneSound) -> Unit) {
            if (!gives) return
            log += "suena para $peer"
            this.tell = tell
            tell(PhoneSound.ON)
            try {
                awaitCancellation()
            } finally {
                log += "para"
            }
        }

        override fun answer(peer: String, state: PhoneSound) {
            log += "$peer $state"
        }

        fun news() = log.toList().also { log.clear() }
    }

    private val phone = Phone()
    private val showing = MutableStateFlow<String?>(null)
    private val allowed = MutableStateFlow(true)

    private fun run(test: suspend TestScope.(SoundFlow) -> Unit) = runTest {
        val flow = SoundFlow(backgroundScope, phone, showing, allowed)
        runCurrent()
        test(flow)
    }

    private fun TestScope.after(change: () -> Unit): List<String> {
        change()
        runCurrent()
        return phone.news()
    }

    @Test
    fun empieza_cuando_ya_hay_imagen_y_para_al_dejar_de_pedirlo() = run { flow ->
        assertEquals("todavía no se ve", emptyList<String>(), after { flow.viewed("pc", audio = false); flow.ask("pc", true) })
        assertEquals(listOf("suena para pc", "pc ON"), after { showing.value = "pc" })
        assertEquals(listOf("para", "pc OFF"), after { flow.ask("pc", false) })
        assertEquals(listOf("suena para pc", "pc ON"), after { flow.ask("pc", true) })
        assertEquals("quien mira ya sabe que se acabó", listOf("para"), after { showing.value = null })
        assertEquals("otro PC no hereda lo que pidió el anterior", emptyList<String>(), after { showing.value = "otro" })
    }

    /** Pasa al reconectar y cada vez que cambia de tamaño la ventana del PC. */
    @Test
    fun repetir_la_peticion_contesta_sin_cortar_el_sonido() = run { flow ->
        showing.value = "pc"
        assertEquals(listOf("suena para pc", "pc ON"), after { flow.viewed("pc", audio = true) })
        assertEquals(listOf("pc ON"), after { flow.viewed("pc", audio = true) })
        phone.tell(PhoneSound.WITHHELD)
        assertEquals("cómo va de verdad", listOf("pc WITHHELD", "pc WITHHELD"), after { flow.viewed("pc", audio = true) })
        assertEquals(listOf("para", "pc OFF"), after { flow.viewed("pc", audio = false) })
    }

    /** Al volver de un corte llegan juntas todas las órdenes que se dieron mientras tanto. */
    @Test
    fun apagarlo_y_encenderlo_de_golpe_lo_deja_encendido() = run { flow ->
        showing.value = "pc"
        after { flow.ask("pc", true) }
        assertEquals(
            listOf("para", "suena para pc", "pc ON"),
            after { flow.ask("pc", false); flow.ask("pc", true); flow.viewed("pc", audio = true) }.takeLast(3),
        )
        assertEquals("sigue sonando", listOf("pc ON"), after { flow.ask("pc", true) })
    }

    @Test
    fun otro_pc_que_todavia_no_mira_no_se_lo_quita() = run { flow ->
        showing.value = "pc"
        after { flow.ask("pc", true) }
        assertEquals(emptyList<String>(), after { flow.ask("otro", true) })
        assertEquals("y cuando mire, ya se sabe lo que quería", listOf("para", "suena para otro", "otro ON"), after { showing.value = "otro" })
    }

    @Test
    fun a_un_pc_que_nunca_lo_pidio_no_se_le_contesta() = run { flow ->
        assertEquals(emptyList<String>(), after { flow.viewed("pc", audio = false); showing.value = "pc" })
    }

    @Test
    fun al_dar_el_permiso_empieza_solo() = run { flow ->
        allowed.value = false
        showing.value = "pc"
        assertEquals(listOf("pc NO_PERMISSION"), after { flow.ask("pc", true) })
        assertEquals(listOf("suena para pc", "pc ON"), after { allowed.value = true })
    }

    @Test
    fun si_android_no_lo_da_se_dice_y_al_pedirlo_otra_vez_se_intenta() = run { flow ->
        phone.gives = false
        showing.value = "pc"
        assertEquals(listOf("pc UNAVAILABLE"), after { flow.ask("pc", true) })
        phone.gives = true
        assertEquals(listOf("suena para pc", "pc ON"), after { flow.ask("pc", true) })
    }

    @Test
    fun al_terminar_todo_queda_como_estaba() = run { flow ->
        showing.value = "pc"
        after { flow.ask("pc", true) }
        flow.finish()
        assertEquals(listOf("para"), phone.news())
    }

    // --- El celular callado ---

    private class Volume(override var quiet: Boolean) : Hush.Phone {
        override var ours = false
        override fun mute(on: Boolean) {
            check(ours) { "si el proceso muriera aquí, nadie sabría que hay que devolverlo" }
            quiet = on
        }
    }

    @Test
    fun mientras_se_envia_calla_y_despues_vuelve() {
        val phone = Volume(quiet = false)
        val hush = Hush(phone)
        hush.begin()
        assertEquals(true to true, phone.quiet to phone.ours)
        hush.end()
        assertEquals(false to false, phone.quiet to phone.ours)
    }

    @Test
    fun a_quien_ya_lo_tenia_en_silencio_no_se_lo_quita() {
        val phone = Volume(quiet = true)
        Hush(phone).run {
            begin()
            end()
        }
        assertEquals(true, phone.quiet)
    }

    @Test
    fun si_el_proceso_murio_a_la_mitad_el_siguiente_lo_devuelve() {
        val phone = Volume(quiet = false)
        Hush(phone).begin()
        Hush(phone).end()
        assertEquals(false to false, phone.quiet to phone.ours)
    }

    @Test
    fun lo_que_una_app_no_deja_grabar_se_oye_en_el_celular() {
        val phone = Volume(quiet = false)
        val hush = Hush(phone).apply { begin() }
        var playing = false
        val told = ArrayList<PhoneSound>()
        val withheld = Withheld(hush, { playing }, told::add)
        fun silence() = repeat(Withheld.PATIENCE) { withheld.heard(silence = true) }
        silence()
        assertEquals("no suena nada: sigue callado", true, phone.quiet)
        playing = true
        silence()
        assertEquals("suena algo que no llega", false, phone.quiet)
        withheld.heard(silence = false)
        assertEquals("ya llega: vuelve a callarse", true, phone.quiet)
        withheld.heard(silence = false)
        assertEquals("y se cuenta una vez", listOf(PhoneSound.WITHHELD, PhoneSound.ON), told)
        hush.end()
        assertEquals(false to false, phone.quiet to phone.ours)
    }
}
