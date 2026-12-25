package dev.mirror.app.core

import android.os.ParcelFileDescriptor
import android.view.Surface
import java.io.File
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.SocketAddress
import java.nio.ByteBuffer
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import org.junit.Rule
import org.junit.rules.TemporaryFolder

/** El [Repository] de verdad con un núcleo de mentira y un reloj que mueve la prueba. */
@OptIn(ExperimentalCoroutinesApi::class)
abstract class RepositoryBench {
    @get:Rule val folder = TemporaryFolder()

    /** Un núcleo que solo anota lo que se le pide. */
    protected class FakeCore : MirrorCore {
        val sent = mutableListOf<CoreCommand>()
        override val deviceId = PHONE
        override val events = MutableSharedFlow<CoreEvent>()
        override val viewing = MutableStateFlow<String?>(null)
        override fun send(command: CoreCommand) { sent += command }
        override fun setActivePeer(peer: String?) = Unit
        override fun pointer(x: Int, y: Int) = Unit
        override fun button(button: MouseButton, down: Boolean, x: Int, y: Int) = Unit
        override fun wheel(dx: Int, dy: Int) = Unit
        override fun key(code: Int, down: Boolean) = Unit
        override fun text(text: String) = Unit
        override fun setVideoSurface(surface: Surface?) = Unit
        override fun setAudioEnabled(enabled: Boolean) = Unit
        override var cursorListener: CursorListener? = null
        override fun startCapture(peer: String, width: Int, height: Int, fps: Int, speed: Int, codec: Codec): Surface? = null
        override fun stopCapture() = Unit
        override fun startSound(peer: String) = Unit
        override fun sound(samples: ByteBuffer, frames: Int) = Unit
        override fun stopSound() = Unit
        override var remoteInputListener: RemoteInputListener? = null
        override fun acceptFile(peer: String, id: Long, file: ParcelFileDescriptor) = Unit
    }

    /** [wifi]: vacío si este celular solo tiene datos móviles. */
    protected inner class App(private val test: TestScope, vararg known: Peer, wifi: List<String> = listOf(CASA)) {
        val core = FakeCore()
        val peers = MutableStateFlow(known.toList())
        val viewer = MutableStateFlow<String?>(null)
        /** Cuándo salió cada paquete de encendido por la red de este celular. */
        val packets = mutableListOf<Long>()
        val networks = wifi.map { LocalNetwork(emptyList(), it) {} }.toMutableList()
        /** Está en alguna red donde puede haber un PC al lado, aunque sea la que comparte él. */
        var neighbors = true
        private val disk = StandardTestDispatcher(test.testScheduler)
        val notes = Stored(File(folder.root, "notas.json"), Notes.serializer(), Notes(), test.backgroundScope, disk)
        private val waker = WakeOnLan({ networks }, disk) {
            object : DatagramSocket(null as SocketAddress?) {
                override fun send(packet: DatagramPacket) { packets += test.currentTime }
            }
        }
        val repository = Repository(
            core, peers,
            { id, via -> peers.value = peers.value.filterNot { it.id == id && it.via == via || via == null && it.via == id } },
            notes, viewer, waker, { neighbors }, { Now(BOOT + test.currentTime, WALL + test.currentTime) }, test.backgroundScope,
        ).apply { network(online = true, local = wifi) }
        private var watching: Job? = null

        val view get() = repository.pc.value
        val status get() = view?.status

        fun open() = apply {
            watching = test.backgroundScope.launch { repository.watch() }
            test.runCurrent()
        }

        fun close() = apply {
            watching?.cancel()
            test.runCurrent()
        }

        fun on(event: CoreEvent) = apply {
            // Como en la app: el equipo ya figura en la lista cuando se entera la pantalla.
            if (event is CoreEvent.PeerUpdated) {
                peers.value = peers.value.filterNot { it.id == event.peer.id && it.via == event.peer.via } + event.peer
            }
            repository.on(event)
            test.runCurrent()
        }

        fun join(wifi: String?) = apply {
            networks.clear()
            wifi?.let { networks += LocalNetwork(emptyList(), it) {} }
            repository.network(online = true, local = listOfNotNull(wifi))
            test.runCurrent()
        }

        fun wait(ms: Long) = apply {
            test.advanceTimeBy(ms)
            test.runCurrent()
        }

        fun probes(peer: String = PC) = core.sent.count { it == CoreCommand.Probe(peer) }
        fun wakes() = core.sent.filterIsInstance<CoreCommand.Wake>()
        fun yes(near: Boolean = true) = on(CoreEvent.Presence(PC, if (near) Reachability.LOCAL else Reachability.CLOUD, STATE))
        fun no() = on(CoreEvent.Presence(PC, Reachability.NONE))

        /** Contesta el ayudante; [ready]: está en condiciones de encender el PC. */
        fun helper(ready: Boolean = true) = on(CoreEvent.Presence(WATCHER, Reachability.CLOUD, STATE.copy(kind = DeviceKind.WATCHER, wakeReady = ready)))
        fun noHelper() = on(CoreEvent.Presence(WATCHER, Reachability.NONE))
        fun off() = on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN)).no()
        fun joined(peer: Peer, byCable: Boolean = false) = on(CoreEvent.PeerUpdated(peer, RECORD, newlyPaired = true, byCable = byCable))
        fun introduced(peer: Peer) = on(CoreEvent.PeerUpdated(peer, RECORD, newlyPaired = false, byCable = false))
    }

    protected companion object {
        const val BOOT = 77_000L
        const val WALL = 1_798_000_000_000L
        val PC = "a".repeat(26)
        val PHONE = "p".repeat(26)
        val WATCHER = "w".repeat(26)
        /** Dos redes, como las distingue [networkId]. */
        const val CASA = "192.168.1.0/24 192.168.1.1"
        const val OTRO = "10.0.0.0/8 10.0.0.1"
        val CABLE: Mac = listOf(6, 5, 4, 3, 2, 1)
        val pc = Peer(PC, DeviceKind.PC, "PC de la sala", macs = listOf(listOf(1, 2, 3, 4, 5, 255)))
        val watcher = Peer(WATCHER, DeviceKind.WATCHER, "Televisor", via = PC)
        val HOME = PathInfo(PathKind.LOCAL, "192.168.1.10:47820")
        val RECORD = kotlinx.serialization.json.JsonObject(emptyMap())
        val STATE = HostState(DeviceKind.PC, "PC de la sala", "0.1.0", true, false, false, emptyList(), true, true, listOf(Codec.H264))
        fun member(id: String, kind: DeviceKind, online: Boolean, seen: Long = WALL, farewell: FarewellReason? = null) =
            CloudMember(id, kind, online, seen, farewell)
        fun cloud(vararg members: CloudMember) = CoreEvent.Cloud(true, members.toList())
    }
}
