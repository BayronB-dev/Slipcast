package dev.mirror.app.core

import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class WakeOnLanTest {
    private val mac: Mac = listOf(0x04, 0x42, 0x1A, 0x00, 0xFF, 0x80)

    private fun ip(text: String) = InetAddress.getByName(text) as Inet4Address

    private fun TestScope.waker(networks: List<LocalNetwork>, socket: () -> DatagramSocket = ::DatagramSocket) =
        WakeOnLan({ networks }, StandardTestDispatcher(testScheduler), socket)

    @Test
    fun el_paquete_lleva_seis_ff_y_la_mac_dieciseis_veces() {
        val packet = magicPacket(mac)!!
        assertEquals(102, packet.size)
        assertArrayEquals(ByteArray(6) { -1 }, packet.copyOf(6))
        val expected = byteArrayOf(0x04, 0x42, 0x1A, 0x00, -1, -128)
        for (i in 0 until 16) assertArrayEquals("copia $i", expected, packet.copyOfRange(6 + i * 6, 12 + i * 6))
    }

    @Test
    fun una_mac_imposible_no_da_paquete() {
        for (bad in listOf(emptyList(), listOf(1, 2, 3), listOf(1, 2, 3, 4, 5, 256), listOf(1, 2, 3, 4, 5, -1), List(7) { 1 }, List(6) { 0 })) {
            assertNull(magicPacket(bad))
        }
    }

    @Test
    fun la_difusion_se_calcula_con_la_mascara_de_la_red() {
        assertEquals(ip("192.168.1.255"), broadcastOf(ip("192.168.1.20"), 24))
        assertEquals(ip("192.168.3.255"), broadcastOf(ip("192.168.1.20"), 22))
        assertEquals(ip("10.255.255.255"), broadcastOf(ip("10.1.2.3"), 8))
        assertEquals(ip("192.168.100.127"), broadcastOf(ip("192.168.100.70"), 26))
        for (prefix in listOf(31, 32, 0, 33, -1)) assertNull("/$prefix no tiene", broadcastOf(ip("192.168.1.20"), prefix))
    }

    @Test
    fun una_red_se_reconoce_por_sus_direcciones_y_su_router() {
        val home = networkId(ip("192.168.1.20"), 24, ip("192.168.1.1"))
        assertEquals("192.168.1.0/24 192.168.1.1", home)
        assertEquals("otro día el router da otra dirección", home, networkId(ip("192.168.1.77"), 24, ip("192.168.1.1")))
        for (other in listOf(networkId(ip("192.168.0.20"), 24, ip("192.168.0.1")), networkId(ip("192.168.1.20"), 24, ip("192.168.1.254")), networkId(ip("192.168.1.20"), 22, ip("192.168.1.1")))) {
            assertNotEquals(home, other)
        }
        assertEquals("10.32.0.0/11 10.32.0.1", networkId(ip("10.45.6.7"), 11, ip("10.32.0.1")))
        assertEquals("sin router también vale", "192.168.49.0/24", networkId(ip("192.168.49.5"), 24, null))
    }

    @Test
    fun solo_puede_haber_un_pc_al_lado_en_una_red_que_no_lleve_lejos() {
        val mobile = listOf("rmnet_data2")
        assertFalse("sin ninguna red", hasNeighbors(emptyList(), emptyList()))
        assertFalse(hasNeighbors(listOf("rmnet_data2"), mobile))
        assertFalse("la que Android le pone encima", hasNeighbors(listOf("v4-rmnet_data2"), mobile))
        assertFalse("con una VPN", hasNeighbors(listOf("rmnet_data2", "tun0"), mobile + "tun0"))
        assertTrue(hasNeighbors(listOf("rmnet_data2", "wlan0"), mobile))
        for (own in listOf("ap0", "swlan0", "ap_br_wlan2", "rndis0")) {
            assertTrue("$own: la que comparte este celular", hasNeighbors(listOf("rmnet_data2", own), mobile))
        }
    }

    /** Anota lo que se envía sin que salga nada a la red. */
    private class Tap(val scope: TestScope, val broken: Boolean = false) : DatagramSocket(null as java.net.SocketAddress?) {
        val sent = mutableListOf<Triple<Long, InetSocketAddress, Int>>()
        override fun send(packet: DatagramPacket) {
            if (broken) throw java.io.IOException("red inaccesible")
            sent += Triple(scope.currentTime, packet.socketAddress as InetSocketAddress, packet.length)
        }
    }

    @Test
    fun insiste_mientras_la_tarjeta_cambia_de_velocidad() = runTest {
        val tap = Tap(this)
        var bound = 0
        val home = LocalNetwork(listOf(ip("192.168.1.255"))) { bound++ }
        assertTrue(waker(listOf(home)) { tap }.wake(listOf(mac)))
        assertEquals("sale por la Wi-Fi aunque haya datos móviles", 1, bound)
        assertTrue(tap.isClosed)

        val targets = tap.sent.map { it.second }.toSet()
        val expected = listOf("192.168.1.255", "255.255.255.255").flatMap { a -> listOf(9, 7).map { InetSocketAddress(ip(a), it) } }
        assertEquals(expected.toSet(), targets)
        assertTrue(tap.sent.all { it.third == 102 })

        val times = tap.sent.map { it.first }.distinct()
        assertEquals("tres seguidas y luego una por segundo", listOf(0L, 200L, 400L, 1400L, 2400L), times.take(5))
        assertTrue("${times.last()}", times.last() in 13_000..16_000)
        assertEquals("a cada dirección y puerto, las 17 veces", 17 * expected.size, tap.sent.size)
    }

    @Test
    fun avisa_en_cuanto_sale_la_primera() = runTest {
        var toldAt = -1L
        waker(listOf(LocalNetwork(emptyList()) {})) { Tap(this) }.wake(listOf(mac)) { toldAt = currentTime }
        assertEquals(0L, toldAt)
        assertTrue(currentTime > 10_000)
    }

    @Test
    fun sin_red_local_o_sin_mac_dice_que_no() = runTest {
        val home = LocalNetwork(emptyList()) {}
        assertFalse(waker(emptyList()).wake(listOf(mac)))
        assertFalse(waker(listOf(home)) { Tap(this) }.wake(emptyList()))
        assertFalse(waker(listOf(home)) { Tap(this) }.wake(listOf(listOf(1, 2))))
        assertFalse(waker(listOf(home)) { Tap(this, broken = true) }.wake(listOf(mac)))
        val tap = Tap(this)
        assertFalse(waker(listOf(LocalNetwork(emptyList()) { error("la red ya no existe") })) { tap }.wake(listOf(mac)))
        assertTrue(tap.isClosed)
        assertEquals("lo dice enseguida, sin insistir en vano", 0L, currentTime)
    }

    @Test
    fun una_red_averiada_no_impide_usar_la_otra() = runTest {
        val networks = listOf(LocalNetwork(emptyList()) { error("caída") }, LocalNetwork(emptyList()) {})
        assertTrue(waker(networks) { Tap(this) }.wake(listOf(mac)))
    }

    @Test
    fun el_paquete_llega_de_verdad() = runTest {
        DatagramSocket(0, ip("127.0.0.1")).use { listener ->
            listener.soTimeout = 2000
            DatagramSocket().use { sender -> sendMagic(sender, listOf(magicPacket(mac)!!), listOf(InetSocketAddress(ip("127.0.0.1"), listener.localPort))) }
            val packet = DatagramPacket(ByteArray(200), 200)
            listener.receive(packet)
            assertArrayEquals(magicPacket(mac), packet.data.copyOf(packet.length))
        }
    }
}
