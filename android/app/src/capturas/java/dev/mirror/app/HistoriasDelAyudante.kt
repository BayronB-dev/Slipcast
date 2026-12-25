package dev.mirror.app

import android.app.Application
import android.content.pm.PackageManager
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.HelperNeed
import java.util.concurrent.CountDownLatch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Un televisor recién instalado: Android dice que lo es antes de que la app cree nada. */
class TelevisorApp : Application(), GraphOwner {
    override val graph: Graph by lazy {
        shadowOf(packageManager).setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        Graph(this, helpers = true)
    }
}

/** La app en un televisor, con su núcleo nativo, contra un PC y un celular de prueba. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TelevisorApp::class, sdk = [31], qualifiers = "es-w960dp-h540dp-land-television-xhdpi")
class HistoriasDelAyudante : Historias() {
    override val graph get() = (RuntimeEnvironment.getApplication() as TelevisorApp).graph

    @Test
    fun un_televisor_entra_solo_como_ayudante_y_se_puede_dejar() {
        assertTrue("sin preguntar nada", graph.settings.value.helper)
        startService()
        assertEquals(HelperNeed.PC, graph.helper!!.need.value)
        val computer = Computer()
        val phone = Computer("moto g60", "celular")
        phone.after("PeerUpdated") { phone.order("unirse ${computer.invite()}") }
        // Sin cámara, lo une el PC con la depuración inalámbrica.
        pairByCable(computer)
        val answer = byCable("dev.mirror.ESTADO")!!
        assertTrue(answer, "\"helper\":true" in answer)
        until("que el PC los presente") { graph.peers.value.any { it.kind == DeviceKind.PHONE } }
        val pc = graph.peers.value.single { it.kind == DeviceKind.PC }
        assertEquals(pc.id, graph.peers.value.single { it.kind == DeviceKind.PHONE }.via)
        assertEquals("en esta máquina no hay Wi-Fi que valga", HelperNeed.NETWORK, graph.helper!!.need.value)
        assertEquals("tras un corte de luz sigue igual", 2, afterRestart(helpers = true).let { assertTrue(it.helper != null); it.peers.value.size })

        // Con el PC apagado, el celular se lo pide. Aquí no hay por dónde enviarla, y lo dice.
        computer.close()
        phone.after("Signal", "sent: false") { phone.order("encender") }

        // Dejarlo se nota al volver a abrir la app, y no queda nada del PC.
        val reopened = CountDownLatch(1)
        graph.changeRole(helper = false) { reopened.countDown() }
        until("que se vuelva a abrir") { reopened.count == 0L }
        val after = afterRestart(helpers = true)
        assertNull(after.helper)
        assertTrue("sigue siendo un televisor: puede volver a serlo", after.television)
        assertTrue(after.peers.value.isEmpty())
    }

    @Test
    fun al_dejarlo_el_pc_y_los_celulares_se_enteran() {
        startService()
        val computer = Computer()
        val phone = Computer("moto g60", "celular")
        phone.after("PeerUpdated") { phone.order("unirse ${computer.invite()}") }
        phone.after("PeerUpdated", "via: Some") { pair(computer) }
        val told = phone.count("PeerGone")
        computer.after("PeerGone") { graph.changeRole(helper = false) {} }
        until("que el PC se lo cuente al celular") { phone.count("PeerGone") > told }
    }
}
