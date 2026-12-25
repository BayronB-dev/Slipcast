package dev.mirror.app

import android.app.Activity
import android.app.Notification
import android.appwidget.AppWidgetManager
import android.content.ClipboardManager
import android.content.Intent
import android.hardware.display.DisplayManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities.TRANSPORT_WIFI
import android.view.Display
import android.widget.TextView
import dev.mirror.app.control.ProjectionActivity
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Helper
import dev.mirror.app.core.NoPictureReason
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerResult
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Reachability
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import dev.mirror.app.core.WakeFailure
import dev.mirror.app.quick.QuickWidget
import dev.mirror.app.service.MirrorService
import dev.mirror.app.session.SessionActivity
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.DatagramSocket
import java.nio.file.Files
import java.security.Key
import java.security.KeyStoreSpi
import java.security.Provider
import java.security.SecureRandom
import java.security.cert.Certificate
import java.security.spec.AlgorithmParameterSpec
import java.util.Collections
import java.util.Date
import java.util.Enumeration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import javax.crypto.KeyGeneratorSpi
import javax.crypto.SecretKey
import javax.crypto.spec.SecretKeySpec
import kotlin.concurrent.thread
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities

/**
 * La app de verdad, con su núcleo nativo, contra un PC de prueba: los dos hablan por 127.0.0.1.
 * Android es el auténtico, dentro de la JVM. No hay códecs, así que ni se ve el PC ni se captura
 * el celular: eso lo prueban `host/tests.rs` y las pruebas con un núcleo de mentira.
 *
 *     bash scripts/nativo.sh historias
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = MirrorApp::class, sdk = [31], qualifiers = "es-w411dp-h937dp-420dpi")
class HistoriasCompletas : Historias() {
    private val app get() = RuntimeEnvironment.getApplication() as MirrorApp
    override val graph get() = app.graph
    private var session: ActivityController<TestSession>? = null

    @After
    fun leaveSession() {
        session?.run { if (!get().isDestroyed) pause().stop().destroy() }
    }

    private fun enter(peer: String) {
        val intent = Intent().putExtra(SessionActivity.EXTRA_PEER, peer)
        session = Robolectric.buildActivity(TestSession::class.java, intent).create().start().resume().visible()
    }

    // --- Las historias ---

    @Test
    fun por_cable_con_la_app_recien_instalada_y_nunca_abierta() {
        val computer = Computer()
        val peer = pairByCable(computer)
        val answer = Json.parseToJsonElement(byCable("dev.mirror.ESTADO")!!).jsonObject
        assertEquals(listOf(peer), answer.getValue("paired").jsonArray.map { it.jsonPrimitive.content })
        assertEquals("PC de la sala", graph.repository.pc.value!!.peer.name)
        val after = afterRestart()
        assertEquals(listOf(peer), after.peers.value.map { it.id })
        assertEquals("por cable van los dos permisos", setOf(peer), after.allowed.value)
        // Con el PC apagado, la app lo explica en vez de decir solo que tardó.
        val invite = computer.invite(cable = true)
        computer.close()
        val alone = byCable("dev.mirror.EMPAREJAR", invite)!!
        assertTrue(alone, app.getString(R.string.cable_sin_respuesta) in alone)
    }

    /** El número se escribe en el PC, y un error no obliga a empezar de nuevo. */
    @Test
    fun de_cerca_con_las_seis_cifras() {
        startService()
        val computer = Computer()
        computer.invite()
        graph.repository.join(computer.near("PC de la sala"))
        fun digits() = graph.repository.pairing.value as? Pairing.Digits
        until("las cifras") { digits()?.left == 3 }
        val number = digits()!!.digits
        computer.order("cifras ${if (number == "000000") "000001" else "000000"}")
        until("el segundo intento") { digits() == Pairing.Digits("PC de la sala", number, 2) }
        computer.order("windows calla")
        computer.order("cifras $number")
        until("que falte aceptar") { graph.repository.pairing.value == Pairing.Confirm }
        pass(1_500)
        assertEquals("sin el sí de Windows no hay nada", emptyList<String>(), graph.peers.value.map { it.id })
        computer.order("windows si")
        until("unidos") { graph.repository.pairing.value is Pairing.Joined }
        assertEquals("unirse da permiso en un solo sentido", emptySet<String>(), afterRestart().allowed.value)
    }

    @Test
    fun si_en_windows_se_dice_que_no_no_queda_nada() {
        startService()
        val computer = Computer()
        computer.order("windows no")
        graph.repository.pair(computer.invite())
        until("el motivo") { graph.repository.pairing.value == Pairing.Failed(PairingError.DECLINED) }
        // Una invitación del cable leída con la cámara es una trampa.
        computer.order("windows si")
        graph.repository.pair(computer.invite(cable = true))
        until("el motivo") { graph.repository.pairing.value == Pairing.Failed(PairingError.NOT_AN_INVITE) }
        assertEquals(emptyList<String>(), peersAfterRestart())
    }

    /** El PC de verdad intenta todo lo que se puede intentar, también en una sesión que empezó el celular. */
    @Test
    fun un_pc_sin_permiso_no_consigue_nada_hasta_que_se_le_da() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.after("Connected") { enter(peer) }
        until("que el PC sepa que aquí hay que aceptar") { computer.count("Ctl", "can_capture: false") > 0 }
        session!!.pause().stop()
        for (order in listOf("mirar", "tocar", "escribir hola", "copiar secreto", "archivo 1000")) computer.order(order)
        until("la pregunta") { MirrorService.unanswered.value == setOf(peer) }
        pass(1_000)
        assertNull("ni se le pregunta a Android", shadowOf(app).peekNextStartedActivity()?.takeIf { it.component?.className == ProjectionActivity::class.java.name })
        assertNull(app.getSystemService(ClipboardManager::class.java).primaryClip)
        assertEquals("el PC sigue esperando", 0, computer.count("Ctl", "StreamEnded") + computer.count("Bulk"))
        service().onStartCommand(MirrorService.refusal(app, peer), 0, 7)
        until("que se le diga que no") { computer.count("Ctl", "PermissionMissing") == 1 && computer.count("Bulk", "Refuse") == 1 }

        // Lo pide otra vez, y ahora sí.
        computer.order("mirar")
        until("la pregunta otra vez") { MirrorService.unanswered.value == setOf(peer) }
        shadowOf(app).clearNextStartedActivities()
        graph.allow(peer, true)
        until("la pregunta de Android") { shadowOf(app).peekNextStartedActivity()?.component?.className == ProjectionActivity::class.java.name }
        until("que el PC sepa que ya puede") { computer.count("Ctl", "Phone(") > 1 }
        assertEquals("y no se olvida", setOf(peer), afterRestart().allowed.value)
    }

    @Test
    fun entrar_salir_un_momento_volver_y_despedirse() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.after("Connected") { enter(peer) }
        until("conectado en el inicio") { graph.repository.pc.value!!.connected }
        // Un momento en segundo plano: la conexión sigue, sin imagen.
        computer.after("Ctl", "StopView") { session!!.pause().stop() }
        skip(20)
        assertEquals(0, computer.count("Disconnected"))
        computer.after("Ctl", "StartView") { session!!.restart().start().resume() }
        // Demasiado tiempo: se despide, y al volver conecta otra vez.
        computer.after("Ctl", "StopView") { session!!.pause().stop() }
        computer.after("Disconnected") { skip(61) }
        until("desconectado en el inicio") { !graph.repository.pc.value!!.connected }
        computer.after("Connected") { session!!.restart().start().resume() }
        computer.after("Disconnected") { session!!.get().leave() }
    }

    /** El PC da el motivo antes que el final. Reintentar va por la misma conexión. */
    @Test
    fun si_el_pc_no_tiene_imagen_se_sabe_por_que_y_se_puede_volver_a_pedir() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.after("Connected") { enter(peer) }
        for ((order, why) in listOf("sin-imagen apagada" to NoPictureReason.NO_SCREEN, "sin-imagen averia" to NoPictureReason.NO_ENCODER)) {
            events.clear()
            computer.order(order)
            until("el final") { events.any { it is CoreEvent.StreamEnded } }
            assertEquals(listOf(CoreEvent.NoPicture(peer, why), CoreEvent.StreamEnded(peer, StreamKind.PC_SCREEN, StreamEndReason.FAILED)), events.filter { it !is CoreEvent.Stats })
            computer.after("Ctl", "StartView") { session!!.get().retry() }
        }
        assertEquals("la conexión sigue", 1, computer.count("Connected"))
    }

    @Test
    fun un_corte_se_recupera_solo() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.after("Connected") { enter(peer) }
        computer.after("Interrupted") { computer.order("corte si") }
        until("el celular lo nota") { events.any { it is CoreEvent.Interrupted } }
        pass(1_000)
        computer.after("Connected") { computer.order("corte no") }
        until("el celular vuelve") { events.count { it is CoreEvent.Connected } >= 2 }
        assertEquals(0, events.count { it is CoreEvent.Disconnected })
    }

    @Test
    fun olvidar_desde_el_celular_es_para_siempre() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        assertEquals(listOf(peer), peersAfterRestart())
        computer.after("PeerGone") { graph.repository.forget(peer) }
        assertNull(graph.repository.pc.value)
        assertEquals("al reiniciar no debe volver", emptyList<String>(), peersAfterRestart())
    }

    @Test
    fun olvidar_desde_el_pc_con_la_sesion_abierta() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.after("Connected") { enter(peer) }
        computer.order("olvidar")
        until("el celular se entera") { graph.peers.value.isEmpty() }
        assertNull(graph.repository.pc.value)
        assertEquals(emptyList<String>(), peersAfterRestart())
        assertNotEquals("la identidad sigue siendo la misma", "", graph.core.deviceId)
    }

    @Test
    fun el_pc_llama_y_el_celular_conecta() {
        startService()
        val computer = Computer()
        graph.allow(pair(computer), true)
        computer.after("Ctl", "Phone(") { computer.order("llamar") }
        computer.order("mirar")
        // Android pregunta, y quien tiene el celular dice que no: el PC no se queda esperando.
        until("la pregunta") { shadowOf(app).peekNextStartedActivity() != null }
        val asking = Robolectric.buildActivity(ProjectionActivity::class.java, shadowOf(app).nextStartedActivity).create().start().resume().get()
        shadowOf(asking).receiveResult(shadowOf(asking).nextStartedActivityForResult.intent, Activity.RESULT_CANCELED, null)
        until("el motivo") { computer.count("Ctl", "StreamEnded") > 0 }
        computer.after("Disconnected") { computer.order("desconectar") }
        // Y otra vez, como si nada.
        computer.after("Connected") { computer.order("llamar") }
    }

    @Test
    fun una_conexion_que_no_usa_nadie_se_cierra_sola() {
        startService()
        val computer = Computer()
        pair(computer)
        computer.after("Connected") { computer.order("llamar") }
        skip(30)
        assertEquals(0, computer.count("Disconnected"))
        computer.after("Disconnected") { skip(40) }
    }

    @Test
    fun dos_pc_no_se_mezclan() {
        startService()
        val (home, office) = Computer("PC de la sala") to Computer("PC de la oficina")
        val first = pair(home)
        val second = pair(office)
        assertEquals("el último emparejado aparece en el inicio", second, graph.repository.pc.value!!.peer.id)
        assertEquals(listOf(first, second), peersAfterRestart())
        home.after("Connected") { enter(first) }
        assertEquals(0, office.count("Connected"))
        office.after("Connected") { office.order("llamar") }
        graph.repository.forget(second)
        until("se olvida solo el segundo") { office.count("PeerGone") > 0 }
        assertEquals(listOf(first), peersAfterRestart())
        assertEquals(0, home.count("Disconnected"))
    }

    /** Slipcast sigue contestando en el PC hasta que Windows termina de cerrarse. */
    @Test
    fun un_pc_que_se_esta_apagando_no_vuelve_a_parecer_encendido() {
        startService()
        watchHome()
        val computer = Computer()
        pair(computer)
        until("que conteste") { graph.repository.pc.value?.status is PcStatus.On }
        computer.order("apagarse")
        until("la despedida") { graph.repository.pc.value!!.status is PcStatus.Off }
        fun answers() = events.count { it is CoreEvent.Presence && it.reachable != Reachability.NONE }
        val before = answers()
        pass(9_000)
        assertTrue("dejó de contestar: así no se prueba nada", answers() > before)
        assertTrue("${graph.repository.pc.value!!.status}", graph.repository.pc.value!!.status is PcStatus.Off)
    }

    /**
     * «Despertar» en el icono o en el widget, con la app cerrada por el celular: es lo primero que se le pide al nacer. Que
     * la señal no pueda salir demuestra que lo intentó.
     */
    @Test
    @Config(shadows = [DeafNetwork::class])
    fun despertar_sirve_aunque_la_app_estuviera_cerrada() {
        startService()
        watchHome()
        pair(Computer())
        until("que el PC cuente su dirección") { graph.repository.pc.value?.status is PcStatus.On }
        val wifi = ShadowNetwork.newInstance(77)
        shadowOf(app.getSystemService(ConnectivityManager::class.java)).run {
            addNetwork(wifi, null)
            setNetworkCapabilities(wifi, ShadowNetworkCapabilities.newInstance().also { shadowOf(it).addTransportType(TRANSPORT_WIFI) })
        }
        val reopened = afterRestart()
        reopened.quick.wake()
        until("que lo intente") { reopened.repository.pc.value?.wakeFailure == WakeFailure.UNSENT }
    }

    /** El encendido desde fuera, con el núcleo de verdad en los tres equipos. */
    @Test
    fun el_ayudante_que_presenta_el_pc_responde_cuando_el_pc_ya_no_esta() {
        startService()
        watchHome()
        val computer = Computer()
        val peer = pair(computer)
        val television = Computer("Televisor", "ayudante")
        television.after("PeerUpdated") { television.order("unirse ${computer.invite()}") }
        until("que el PC los presente") { graph.repository.pc.value!!.helpers.size == 1 }
        val helper = graph.peers.value.single { it.via == peer }
        assertEquals("Televisor", helper.name)
        assertEquals("se guarda para cuando el PC no esté", listOf(peer, helper.id), peersAfterRestart())

        computer.order("apagarse")
        until("la despedida") { graph.repository.pc.value!!.status is PcStatus.Off }
        computer.close()
        until("que conteste el ayudante") { graph.repository.pc.value!!.helper == Helper.ONLINE }
        assertTrue("sin Wi-Fi, por el ayudante", graph.repository.pc.value!!.canWake)
        television.after("Signal", "Wake {") { graph.repository.wake() }
        until("que confirme que la envió") { graph.repository.pc.value!!.wake?.helped == true }

        // El televisor se queda sin corriente.
        television.close()
        until("que se note", 15_000) { graph.repository.pc.value!!.helper == Helper.OFFLINE }
    }

    @Test
    fun si_el_pc_olvida_al_ayudante_deja_de_contar_con_el() {
        startService()
        watchHome()
        val computer = Computer()
        val peer = pair(computer)
        val television = Computer("Televisor", "ayudante")
        television.after("PeerUpdated") { television.order("unirse ${computer.invite()}") }
        until("que el PC los presente") { graph.peers.value.size == 2 }
        television.after("PeerGone") { computer.order("echar-ayudante") }
        until("que el celular se entere") { graph.peers.value.map { it.id } == listOf(peer) }
        assertEquals(listOf(peer), peersAfterRestart())
        // Y al olvidar el PC no queda nadie.
        graph.repository.forget(peer)
        assertEquals(emptyList<String>(), peersAfterRestart())
    }

    @Test
    fun un_celular_viejo_se_vuelve_ayudante_sin_volver_a_unirlo() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        val other = Computer("moto g60", "celular")
        other.after("PeerUpdated") { other.order("unirse ${computer.invite()}") }
        val reopened = CountDownLatch(1)
        graph.changeRole(helper = true) { reopened.countDown() }
        until("que se vuelva a abrir") { reopened.count == 0L }
        // La app se cierra y se abre otra vez, con la misma identidad y otro papel.
        stopCore()
        lateinit var helper: Graph
        other.after("PeerUpdated", "via: Some") { helper = afterRestart(helpers = true) }
        assertTrue(helper.helper != null)
        until("que también sepa quién se lo puede pedir") { helper.peers.value.any { it.via == peer && it.kind == DeviceKind.PHONE } }
        assertEquals("el PC sigue siendo el suyo", peer, helper.repository.pc.value!!.peer.id)

        computer.close()
        val asked = CopyOnWriteArrayList<CoreEvent>()
        thread(isDaemon = true) { runBlocking { helper.core.events.collect { asked += it } } }
        pass(200)
        other.order("encender")
        until("que le llegue la petición") { asked.any { it is CoreEvent.WakeRequest && it.target == peer } }
    }

    /** El widget y el aviso, con todas las piezas de verdad detrás y la app cerrada. */
    @Test
    fun lo_de_fuera_de_la_app_sigue_al_pc_sin_preguntarle() {
        startService()
        val widgets = shadowOf(AppWidgetManager.getInstance(app))
        val widget = widgets.createWidget(QuickWidget::class.java, R.layout.quick_widget)
        fun words() = widgets.getViewFor(widget).run { findViewById<TextView>(R.id.quick_nombre).text to findViewById<TextView>(R.id.quick_estado).text }
        assertEquals("Slipcast" to "Une tu PC", words())
        val computer = Computer("Despacho-PC")
        val peer = pair(computer)
        until("que lo conozca") { words() == "Despacho-PC" to "Toca para entrar" }
        computer.after("Connected") { enter(peer) }
        until("la sesión") { words() == "Despacho-PC" to "Conectado" }
        computer.after("Disconnected") { graph.quick.disconnect() }
        computer.order("apagarse")
        until("la despedida") { words() == "Despacho-PC" to "Apagado" }
        assertEquals("Despacho-PC · Apagado", shadowOf(service()).lastForegroundNotification.extras.getCharSequence(Notification.EXTRA_TEXT))
        assertEquals("nadie le preguntó nada", 0, events.count { it is CoreEvent.Presence })
    }

    /** El servicio que se instala en el PC, en consola: ni captura el escritorio ni toca nada. */
    @Test
    fun con_el_servicio_de_verdad_del_pc() {
        assumeTrue("falta slipcast-host", HOST != null)
        startService()
        val pipe = "\\\\.\\pipe\\slipcast-historias-${System.nanoTime()}"
        val data = Files.createTempDirectory("mirror-historias").toFile()
        // La app que da es la que se instaló con él, a su lado.
        val app = File(HOST!!).resolveSibling("Slipcast.apk")
        val pretend = app.createNewFile()
        if (pretend) app.writeBytes(ByteArray(1_800_000))
        // Sin aviso de Windows: contesta que sí sin enseñar nada.
        val host = ProcessBuilder(HOST, "consola", "--datos", data.path, "--puerto", "0", "--local", "--sintetico", "--interfaz", pipe, "--al-unir", "si")
            .redirectErrorStream(true).redirectOutput(File(data, "consola.txt")).start()
        try {
            pass(2_000)
            val pairing = ProcessBuilder(HOST, "emparejar", "--interfaz", pipe).start()
            val invite = pairing.inputStream.bufferedReader().readLine()
            graph.repository.pair(invite)
            until("emparejado") { graph.repository.pairing.value is Pairing.Joined }
            val peer = graph.peers.value.single().id

            // El inicio pregunta y el PC contesta cómo está.
            watchHome()
            until("el estado del PC") { graph.repository.pc.value?.status is PcStatus.On }

            // Arrepentirse de un apagado desde el inicio, sin sesión abierta. En consola, el PC solo lo anota.
            graph.repository.power(PowerAction.SHUTDOWN)
            until("que lo acepte") { graph.repository.pc.value!!.power is PowerStep.Accepted }
            graph.repository.cancelPower()
            until("que lo cancele") { graph.repository.pc.value!!.power == null }
            assertTrue(events.any { it is CoreEvent.PowerDone && it.result == PowerResult.CANCELLED })
            assertFalse(graph.repository.pc.value!!.connected)
            events.clear()

            enter(peer)
            until("los datos de la imagen") { events.any { it is CoreEvent.StreamInfoChanged && it.info.width > 0 } }
            until("las pantallas") { events.any { it is CoreEvent.Monitors && it.monitors.isNotEmpty() } }
            until("el escritorio") { events.any { it is CoreEvent.Desktop } }
            until("sesión en el inicio") { graph.repository.pc.value!!.connected }

            // Segundo plano y vuelta: el video empieza otra vez.
            session!!.pause().stop()
            pass(1_000)
            val streams = events.count { it is CoreEvent.StreamInfoChanged }
            session!!.restart().start().resume()
            until("otra vez la imagen") { events.count { it is CoreEvent.StreamInfoChanged } > streams }

            // Bloquear puede ser inmediato o avisar antes, y entonces se puede cancelar. En consola, el PC solo lo anota.
            session!!.get().lockPc()
            until("la respuesta") { events.any { it is CoreEvent.PowerDone } }
            if (events.none { it is CoreEvent.PowerDone && it.result == PowerResult.DONE }) {
                until("la cuenta atrás") { events.any { it is CoreEvent.PowerCountdown && it.seconds > 0 } }
                session!!.get().cancelPower()
                until("cancelarlo") { events.any { it is CoreEvent.CancelPower || it is CoreEvent.PowerCountdown && it.seconds == 0 } }
            }

            // Si se le pide la app, la ofrece. Es de la misma versión, así que aquí no se acepta.
            graph.updater.start()
            until("que la ofrezca") { events.any { it is CoreEvent.AppOffer && it.size == app.length() && it.version == graph.repository.pc.value!!.version } }
            until("que no se acepte") { graph.updater.state.value == Update.Failed(UpdateProblem.UNKNOWN) }

            session!!.get().leave()
            until("la despedida") { events.any { it is CoreEvent.Disconnected } }
            until("el inicio lo sabe") { !graph.repository.pc.value!!.connected && graph.repository.pc.value!!.status is PcStatus.On }
        } finally {
            host.destroy()
            host.waitFor()
            data.deleteRecursively()
            if (pretend) app.delete()
        }
    }

    private companion object {
        val HOST: String? = System.getenv("MIRROR_HOST")?.takeIf { File(it).exists() }
    }
}

class TestSession : SessionActivity() {
    /** Robolectric no asocia la actividad a una pantalla. */
    override fun getDisplay(): Display? = getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
}

/** Un Wi-Fi por el que no sale nada: la señal de encendido no debe llegar a la red de verdad. */
@Implements(Network::class)
class DeafNetwork : ShadowNetwork() {
    @Implementation
    override fun bindSocket(socket: DatagramSocket) {
        throw IOException("por aquí no sale nada")
    }
}

/** Robolectric no trae el almacén de claves de Android: este las guarda en memoria. */
class FakeKeystore : Provider("AndroidKeyStore", 1.0, "de mentira") {
    init {
        put("KeyStore.AndroidKeyStore", Store::class.java.name)
        put("KeyGenerator.AES", Generator::class.java.name)
    }

    class Store : KeyStoreSpi() {
        override fun engineLoad(stream: InputStream?, password: CharArray?) = Unit
        override fun engineGetKey(alias: String, password: CharArray?): Key? = key
        override fun engineDeleteEntry(alias: String) {
            key = null
        }
        override fun engineContainsAlias(alias: String) = key != null
        override fun engineIsKeyEntry(alias: String) = key != null
        override fun engineSize() = if (key == null) 0 else 1
        override fun engineAliases(): Enumeration<String> = Collections.emptyEnumeration()
        override fun engineGetCertificateChain(alias: String): Array<Certificate>? = null
        override fun engineGetCertificate(alias: String): Certificate? = null
        override fun engineGetCreationDate(alias: String): Date? = null
        override fun engineSetKeyEntry(alias: String, key: Key, password: CharArray?, chain: Array<out Certificate>?) = Unit
        override fun engineSetKeyEntry(alias: String, key: ByteArray, chain: Array<out Certificate>?) = Unit
        override fun engineSetCertificateEntry(alias: String, certificate: Certificate) = Unit
        override fun engineIsCertificateEntry(alias: String) = false
        override fun engineGetCertificateAlias(certificate: Certificate): String? = null
        override fun engineStore(stream: OutputStream?, password: CharArray?) = Unit
    }

    class Generator : KeyGeneratorSpi() {
        override fun engineInit(random: SecureRandom?) = Unit
        override fun engineInit(params: AlgorithmParameterSpec?, random: SecureRandom?) = Unit
        override fun engineInit(size: Int, random: SecureRandom?) = Unit
        override fun engineGenerateKey(): SecretKey =
            SecretKeySpec(ByteArray(32).also(SecureRandom()::nextBytes), "AES").also { key = it }
    }

    private companion object {
        var key: SecretKey? = null
    }
}
