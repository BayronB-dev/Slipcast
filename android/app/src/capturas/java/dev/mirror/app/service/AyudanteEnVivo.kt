package dev.mirror.app.service

import android.Manifest.permission.WRITE_SECURE_SETTINGS
import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.IpPrefix
import android.net.LinkAddress
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkInfo.DetailedState
import android.net.RouteInfo
import android.os.BatteryManager
import android.os.PowerManager
import android.provider.Settings.Secure
import dev.mirror.app.Features
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.HelperRole
import dev.mirror.app.core.LocalNetwork
import dev.mirror.app.core.Mac
import dev.mirror.app.core.Networks
import dev.mirror.app.core.Peer
import dev.mirror.app.core.WakeOnLan
import dev.mirror.app.core.magicPacket
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketAddress
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkInfo

/** Un equipo que se queda en casa para encender el PC. Ningún paquete sale de verdad. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class AyudanteEnVivo : ServiceBench() {
    private val packets = CopyOnWriteArrayList<ByteArray>()
    private val networks = CopyOnWriteArrayList(listOf(LocalNetwork(emptyList()) {}))
    private val need = MutableStateFlow<HelperNeed?>(null)
    private val status get() = shadowOf(service.get()).lastForegroundNotification
    private val connectivity get() = shadowOf(app.getSystemService(ConnectivityManager::class.java))

    @Before
    fun becomeHelper() {
        connectivity.clearAllNetworks()
        val waker = WakeOnLan({ networks.toList() }, Dispatchers.IO) {
            object : DatagramSocket(null as SocketAddress?) {
                override fun send(packet: DatagramPacket) {
                    packets += packet.data.copyOf(packet.length)
                }
            }
        }
        parts.helper = HelperRole(waker, need)
        parts.peers.value += Peer("celular", DeviceKind.PHONE, "moto g60", via = "pc")
    }

    private fun ask(target: String = "pc", macs: List<Mac> = emptyList()): CoreCommand.WakeAck {
        val before = core.count<CoreCommand.WakeAck>()
        arrive(CoreEvent.WakeRequest("celular", "18446744073709551615", target, macs))
        until("la respuesta") { core.count<CoreCommand.WakeAck>() > before }
        return core.last<CoreCommand.WakeAck>()!!
    }

    @Test
    fun enciende_el_pc_que_lo_presento_cuando_se_lo_pide_un_celular() {
        startService()
        val other = listOf(9, 8, 7, 6, 5, 4)
        assertEquals(CoreCommand.WakeAck("celular", "18446744073709551615", sent = true), ask(macs = listOf(other)))
        val sent = packets.map { it.toList() }.toSet()
        assertEquals("la dirección que ya sabía y la que trae la petición", setOf(magicPacket(listOf(1, 2, 3, 4, 5, 6))!!.toList(), magicPacket(other)!!.toList()), sent)
    }

    @Test
    fun solo_enciende_el_pc_que_conoce_y_solo_si_es_ayudante() {
        startService()
        assertFalse(ask(target = "desconocido").sent)
        parts.helper = null
        assertFalse(ask().sent)
        assertTrue(packets.isEmpty())
    }

    @Test
    fun sin_wifi_dice_que_no_puede_y_al_volver_que_si() {
        val wifi = ShadowNetwork.newInstance(77)
        change(wifi, properties("192.168.1.20", 24, "192.168.1.1"))
        startService()
        assertTrue(core.last<CoreCommand.SetState>()!!.state.wakeReady)
        assertEquals(DeviceKind.WATCHER, core.last<CoreCommand.SetState>()!!.state.kind)
        networks.clear()
        change(wifi, null)
        until("que lo cuente") { !core.last<CoreCommand.SetState>()!!.state.wakeReady }
        assertFalse(ask().sent)
        // El Wi-Fi puede volver mientras alguien espera la respuesta.
        arrive(CoreEvent.WakeRequest("celular", "8", "pc", emptyList()))
        networks += LocalNetwork(emptyList()) {}
        change(wifi, properties("192.168.1.20", 24, "192.168.1.1"))
        until("que vuelva a poder") { core.last<CoreCommand.SetState>()!!.state.wakeReady }
        until("la respuesta") { CoreCommand.WakeAck("celular", "8", sent = true) in core.sent }
    }

    @Test
    fun el_aviso_dice_si_puede_o_que_le_falta() {
        need.value = HelperNeed.CONNECTING
        startService()
        assertEquals("Ayudante de PC de la sala", status.title)
        assertEquals("Conectando.", status.text)
        for ((missing, text) in listOf(null to "Listo para encenderlo cuando estés fuera.", HelperNeed.NETWORK to "Sin conexión. Así no puede encenderlo: revisa el Wi-Fi.")) {
            need.value = missing
            until(text) { status.text == text }
        }
        parts.peers.value = emptyList()
        until("que pida unirlo") { status.title == "Une este ayudante con tu PC" }
    }

    @Test
    fun enchufado_no_se_duerme() {
        fun awake(): Boolean {
            val locks = MirrorService::class.java.getDeclaredField("locks").apply { isAccessible = true }.get(service.get())
            return (locks.javaClass.getDeclaredField("cpu").apply { isAccessible = true }.get(locks) as PowerManager.WakeLock).isHeld
        }
        fun battery(plugged: Int, present: Boolean = true) {
            @Suppress("DEPRECATION")
            app.sendStickyBroadcast(
                Intent(Intent.ACTION_BATTERY_CHANGED).putExtra(BatteryManager.EXTRA_PLUGGED, plugged).putExtra(BatteryManager.EXTRA_PRESENT, present),
            )
            pass(100)
        }
        startService()
        battery(plugged = 0)
        assertFalse(awake())
        battery(plugged = BatteryManager.BATTERY_PLUGGED_AC)
        assertTrue(awake())
        battery(plugged = 0)
        assertFalse(awake())
        battery(plugged = 0, present = false)
        assertTrue("un televisor no tiene batería", awake())
    }

    @Test
    fun nadie_le_activa_lo_que_solo_sirve_para_manejarlo() {
        shadowOf(app).grantPermissions(WRITE_SECURE_SETTINGS)
        startService()
        skip(10)
        val answer = cable("dev.mirror.REPARAR")
        assertNull(Secure.getString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES))
        assertTrue(answer, "\"ok\":true" in answer && "\"helper\":true" in answer)
        assertTrue("no le falta lo que no usa: $answer", "\"accessibility\":true" in answer && "\"capture\":true" in answer)
        assertTrue("solo está emparejado el PC: $answer", "\"paired\":[\"pc\"]" in answer)
    }

    @Test
    fun sabe_en_que_redes_esta() {
        val watched = Networks(app)
        val (wifi, mobile) = ShadowNetwork.newInstance(77) to ShadowNetwork.newInstance(78)
        assertEquals(emptyList<String>(), watched.state.value.local)
        change(wifi, properties("192.168.1.20", 24, "192.168.1.1"), NetworkCapabilities.TRANSPORT_WIFI)
        assertEquals(listOf("192.168.1.0/24 192.168.1.1"), watched.state.value.local)
        val now = watched.local().single()
        assertEquals("la foto del momento dice lo mismo", watched.state.value.local.single(), now.id)
        assertArrayEquals(arrayOf(InetAddress.getByName("192.168.1.255")), now.broadcasts.toTypedArray())
        change(mobile, properties("10.45.6.7", 30, null), NetworkCapabilities.TRANSPORT_CELLULAR)
        assertEquals("por datos móviles no se llega al PC", 1, watched.local().size)
        DatagramSocket(null as SocketAddress?).use { socket ->
            watched.local().single().bind(socket)
            assertTrue("sale por el Wi-Fi aunque los datos estén encendidos", shadowOf(wifi).isSocketBound(socket))
            assertFalse(shadowOf(mobile).isSocketBound(socket))
        }
        change(wifi, null)
        assertEquals(emptyList<String>(), watched.state.value.local)
    }

    /** Las tarjetas de red son las de este PC; lo que Android dice de ellas, no. */
    @Test
    fun sabe_si_puede_haber_un_pc_al_lado() {
        val watched = Networks(app)
        assertTrue("sin nada que lleve lejos", watched.neighbors())
        val cards = NetworkInterface.getNetworkInterfaces().toList().map { it.name }
        val mobile = cards.mapIndexed { index, card ->
            ShadowNetwork.newInstance(100 + index).also { change(it, properties("10.45.6.7", 30, null).apply { interfaceName = card }, NetworkCapabilities.TRANSPORT_CELLULAR) }
        }
        assertFalse("todo son datos móviles", watched.neighbors())
        mobile.forEach { change(it, null, NetworkCapabilities.TRANSPORT_CELLULAR) }
        assertTrue(watched.neighbors())
    }

    /** Sin ayudantes, en un televisor no sirve para nada: no debe salir entre sus aplicaciones. */
    @Test
    fun solo_se_ofrece_a_los_televisores_si_hay_ayudantes() {
        fun offered(category: String) =
            app.packageManager.queryIntentActivities(Intent(Intent.ACTION_MAIN).addCategory(category).setPackage(app.packageName), 0).size
        assertEquals(1, offered(Intent.CATEGORY_LAUNCHER))
        assertEquals(if (Features.HELPERS) 1 else 0, offered(Intent.CATEGORY_LEANBACK_LAUNCHER))
    }

    // --- Android simulado ---

    private fun cable(action: String): String {
        var answer: String? = null
        val receiver = CableReceiver()
        app.registerReceiver(receiver, IntentFilter(action))
        app.sendOrderedBroadcast(Intent(action), null, object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                answer = resultData
            }
        }, null, Activity.RESULT_CANCELED, null, null)
        until("la respuesta por el cable") { answer != null }
        app.unregisterReceiver(receiver)
        return answer!!
    }

    /** Cambia una red y avisa como lo haría Android; sin [properties], se pierde. */
    private fun change(network: Network, properties: LinkProperties?, transport: Int = NetworkCapabilities.TRANSPORT_WIFI) {
        if (properties == null) connectivity.removeNetwork(network) else {
            val kind = if (transport == NetworkCapabilities.TRANSPORT_WIFI) ConnectivityManager.TYPE_WIFI else ConnectivityManager.TYPE_MOBILE
            connectivity.addNetwork(network, ShadowNetworkInfo.newInstance(DetailedState.CONNECTED, kind, 0, true, true))
            connectivity.setLinkProperties(network, properties)
            val abilities = NetworkCapabilities::class.java.getDeclaredConstructor().newInstance()
            shadowOf(abilities).addTransportType(transport)
            connectivity.setNetworkCapabilities(network, abilities)
        }
        // Android avisa a cada uno solo de las redes que pidió. Aquí nadie filtra: las móviles no se anuncian.
        if (transport == NetworkCapabilities.TRANSPORT_WIFI) {
            for (callback in connectivity.networkCallbacks.toList()) {
                if (properties == null) callback.onLost(network) else callback.onLinkPropertiesChanged(network, properties)
            }
        }
        pass(400)
    }

    private fun properties(own: String, prefix: Int, router: String?) = LinkProperties().apply {
        interfaceName = "wlan0"
        setLinkAddresses(listOf(LinkAddress::class.java.getDeclaredConstructor(String::class.java).apply { isAccessible = true }.newInstance("$own/$prefix")))
        if (router != null) {
            val route = RouteInfo::class.java.getDeclaredConstructor(IpPrefix::class.java, InetAddress::class.java, String::class.java)
            addRoute(route.apply { isAccessible = true }.newInstance(null, InetAddress.getByName(router), "wlan0"))
        }
    }
}
