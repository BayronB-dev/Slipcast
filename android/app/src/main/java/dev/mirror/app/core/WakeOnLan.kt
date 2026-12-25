package dev.mirror.app.core

import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/**
 * Una red Wi-Fi o por cable. [id]: con qué reconocerla otro día; vacío si no hay con qué. [bind] ata el
 * socket a ella: si no, saldría por los datos móviles.
 */
class LocalNetwork(val broadcasts: List<InetAddress>, val id: String = "", val bind: (DatagramSocket) -> Unit)

/** Enciende un PC apagado enviando su dirección física por la red local. */
class WakeOnLan(
    private val networks: () -> List<LocalNetwork>,
    private val io: CoroutineDispatcher,
    private val newSocket: () -> DatagramSocket = ::DatagramSocket,
) {
    /** Hay por dónde enviarlo. No asegura que sea la red de casa: eso no se puede saber. */
    val possible: Boolean get() = networks().isNotEmpty()

    /**
     * Insiste unos segundos, porque al apagarse la tarjeta del PC negocia otra velocidad y se
     * queda sorda un momento. [onSent] avisa del primer envío. Falso si no pudo salir ninguno.
     */
    suspend fun wake(macs: List<Mac>, onSent: () -> Unit = {}): Boolean = withContext(io) {
        val packets = macs.mapNotNull(::magicPacket)
        val sockets = mutableListOf<Pair<DatagramSocket, List<InetSocketAddress>>>()
        var sent = false
        try {
            for (network in networks()) {
                val socket = newSocket()
                runCatching { network.bind(socket) }.onSuccess {
                    val targets = (network.broadcasts + EVERYONE).distinct()
                    sockets += socket to targets.flatMap { address -> PORTS.map { InetSocketAddress(address, it) } }
                }.onFailure { socket.close() }
            }
            for (pause in PAUSES_MS) {
                delay(pause)
                for ((socket, targets) in sockets) {
                    if (sendMagic(socket, packets, targets) && !sent) {
                        sent = true
                        onSent()
                    }
                }
                if (!sent) break
            }
        } finally {
            sockets.forEach { it.first.close() }
        }
        sent
    }

    private companion object {
        /** La tarjeta no mira el puerto; estos dos son los que suelen dejar pasar los routers. */
        val PORTS = listOf(9, 7)
        val EVERYONE: InetAddress = InetAddress.getByAddress(ByteArray(4) { -1 })
        val PAUSES_MS = listOf(0L, 200L, 200L) + List(14) { 1000L }
    }
}

/** 6 bytes FF y la MAC 16 veces. Null si la MAC no es válida. */
internal fun magicPacket(mac: Mac): ByteArray? {
    if (mac.size != 6 || mac.any { it !in 0..255 } || mac.all { it == 0 }) return null
    return ByteArray(102) { i -> if (i < 6) -1 else mac[i % 6].toByte() }
}

/** Dirección de difusión de la red de [address]. Null si la red no tiene. */
internal fun broadcastOf(address: Inet4Address, prefix: Int): Inet4Address? {
    if (prefix !in 1..30) return null
    val bytes = address.address
    for (bit in prefix until 32) bytes[bit / 8] = (bytes[bit / 8].toInt() or (0x80 shr bit % 8)).toByte()
    return InetAddress.getByAddress(bytes) as Inet4Address
}

/** Verdadero si alguno pudo salir. */
internal fun sendMagic(socket: DatagramSocket, packets: List<ByteArray>, targets: List<InetSocketAddress>): Boolean {
    var sent = false
    for (packet in packets) for (target in targets) {
        if (runCatching { socket.send(DatagramPacket(packet, packet.size, target)) }.isSuccess) sent = true
    }
    return sent
}
