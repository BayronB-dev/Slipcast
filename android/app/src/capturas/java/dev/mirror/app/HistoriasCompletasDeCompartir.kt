package dev.mirror.app

import android.content.Intent
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.SendProblem
import dev.mirror.app.core.SendStep
import dev.mirror.app.share.ShareActivity
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Compartir con la app de verdad y su núcleo nativo, contra un PC de prueba. Solo textos: un archivo pasa al núcleo como un
 * descriptor de Android, y aquí no los hay. Lo demás lo prueban `host/tests.rs` y `CompartirEnVivo`.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = MirrorApp::class, sdk = [31], qualifiers = "es-w411dp-h937dp-420dpi")
class HistoriasCompletasDeCompartir : Historias() {
    override val graph get() = (RuntimeEnvironment.getApplication() as MirrorApp).graph
    private var sheet: ActivityController<ShareActivity>? = null

    @After
    fun closeSheet() {
        sheet?.run { if (!get().isDestroyed) pause().stop().destroy() }
    }

    private fun share(text: String) {
        closeSheet()
        val intent = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
        sheet = Robolectric.buildActivity(ShareActivity::class.java, intent).create().start().resume().visible()
    }

    private fun step() = graph.sender.state.value.values.singleOrNull()?.step

    @Test
    fun un_texto_llega_al_pc_y_la_conexion_se_cierra_despues() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.order("version 0.5.0")
        share("https://ejemplo.com/año 🙂")
        until("que llegue") { step() == SendStep.Done }
        assertEquals(1, computer.count("Bulk", "https://ejemplo.com/año 🙂"))
        assertEquals("sin pedir imagen", 1, computer.count("Connected"))
        // Otro, por la misma conexión.
        share("otro")
        until("el segundo") { computer.count("Bulk", "otro") == 1 && graph.sender.state.value.values.last().step == SendStep.Done }
        assertEquals(1, computer.count("Connected"))
        computer.after("Disconnected") { skip(61) }
        until("que se sepa aquí") { events.any { it == CoreEvent.Disconnected(peer, DisconnectReason.LOCAL) } }
    }

    @Test
    fun a_un_pc_anterior_no_se_le_envia_y_si_se_actualiza_si() {
        startService()
        val computer = Computer()
        pair(computer)
        computer.order("version 0.4.4")
        share("hola")
        until("que lo diga") { step() == SendStep.Failed(SendProblem.OLD_PC, arrived = 0, again = false) }
        assertEquals(0, computer.count("Bulk"))
        computer.order("version 0.5.0")
        share("ahora sí")
        until("que llegue") { graph.sender.state.value.values.last().step == SendStep.Done }
        assertTrue(computer.count("Bulk", "ahora sí") == 1)
    }

    @Test
    fun con_el_pc_apagado_se_dice_que_no_responde() {
        startService()
        val computer = Computer()
        pair(computer)
        computer.close()
        share("hola")
        until("que lo diga", limitMs = 25_000) { step() == SendStep.Failed(SendProblem.NO_ANSWER, arrived = 0, again = true) }
    }
}
