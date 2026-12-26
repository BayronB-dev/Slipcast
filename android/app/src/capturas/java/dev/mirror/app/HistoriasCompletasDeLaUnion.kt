package dev.mirror.app

import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PcStatus
import java.io.File
import java.net.DatagramSocket
import java.net.InetAddress
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Unirse al PC de verdad: el servicio que se instala, en consola, y la ventana que enseña el código, cada uno en
 * su proceso. Donde hacen falta dos celulares, el otro es el simulado. A Windows le contesta la consola.
 *
 *     MIRROR_HOST=ruta/slipcast-host.exe bash scripts/nativo.sh historias
 *
 * El celular simulado, `mirror-sim.exe`, se busca al lado de ese.
 */
@RunWith(RobolectricTestRunner::class)
// Como las demás: con otro modo, Robolectric cargaría la app aparte, y el núcleo nativo solo se puede cargar una vez.
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = MirrorApp::class, sdk = [31])
class HistoriasCompletasDeLaUnion : Historias() {
    override val graph get() = (RuntimeEnvironment.getApplication() as MirrorApp).graph
    private val repository get() = graph.repository
    private val folder = Files.createTempDirectory("mirror-union").toFile()
    private val processes = mutableListOf<Process>()

    @Before
    fun find() {
        assumeTrue("falta slipcast-host", HOST != null)
        startService()
    }

    @After
    fun stop() {
        processes.asReversed().forEach { it.destroy().also { _ -> it.waitFor() } }
        folder.deleteRecursively()
    }

    private fun launch(exe: String, vararg arguments: String) = ProcessBuilder(exe, *arguments).start().also { processes += it }

    /** El servicio del PC. [answer]: lo que contesta la persona cuando Windows le pregunta. */
    private inner class Service(answer: String) {
        private val pipe = "\\\\.\\pipe\\slipcast-union-${System.nanoTime()}"
        val port = DatagramSocket(0, InetAddress.getLoopbackAddress()).use { it.localPort }
        val near = NearPc("PC de la sala", "127.0.0.1:$port")
        private val data = File(folder, "pc-$port")
        private var process = start(answer)

        private fun start(answer: String): Process {
            // Dice que su agente está listo cuando ya atiende a todos.
            fun starts() = File(data, "registro/servicio.log").run { if (exists()) readText().split("listo en la sesión").size - 1 else 0 }
            val before = starts()
            return launch(
                HOST!!, "consola", "--datos", data.path, "--puerto", "$port", "--local", "--sintetico", "--interfaz", pipe, "--al-unir", answer,
            ).also {
                thread(isDaemon = true) { it.inputStream.readBytes() }
                thread(isDaemon = true) { it.errorStream.readBytes() }
                until("que arranque el servicio", 30_000) { starts() > before }
            }
        }

        fun window(vararg more: String) = Window(launch(HOST!!, "emparejar", "--interfaz", pipe, *more))

        fun restart(answer: String) {
            process.destroy()
            process.waitFor()
            process = start(answer)
        }
    }

    /** La ventana con la pantalla de unir a la vista. */
    private inner class Window(private val process: Process) {
        private val codes = CopyOnWriteArrayList<String>()
        private val notes = CopyOnWriteArrayList<String>()

        init {
            thread(isDaemon = true) { process.inputStream.bufferedReader().forEachLine { codes += it } }
            thread(isDaemon = true) { process.errorStream.bufferedReader().forEachLine { notes += it } }
        }

        /** El código que enseña ahora, cuando ya van [count]. */
        fun code(count: Int = 1): String {
            until("el código número $count") { codes.size >= count }
            return codes.last()
        }

        fun says(text: String, times: Int = 1, limitMs: Long = 15_000) = until("«$text», $times veces, en $notes", limitMs) { notes.count { text in it } >= times }

        fun type(digits: String) = process.outputStream.run { write("$digits\n".toByteArray()); flush() }

        fun close() = process.destroy().also { process.waitFor() }
    }

    /** Otro celular, en su propio proceso. */
    private fun other(name: String, vararg how: String): Process {
        val exe = File(File(HOST!!).parentFile, "mirror-sim.exe")
        assumeTrue("falta mirror-sim", exe.exists())
        return launch(exe.path, "--datos", File(folder, name).path, "--unir", *how).also { thread(isDaemon = true) { it.errorStream.readBytes() } }
    }

    private val digits get() = repository.pairing.value as? Pairing.Digits

    /** Un número que no es ese. */
    private fun mistaken(digits: String) = digits.dropLast(1) + (digits.last().digitToInt() + 1) % 10

    private fun chooses(pc: NearPc): String {
        repository.join(pc)
        until("las cifras") { digits?.left == 3 }
        return digits!!.digits
    }

    private fun ends(how: Pairing, limitMs: Long = 15_000) {
        until("$how, y va por ${repository.pairing.value}", limitMs) { repository.pairing.value == how }
        repository.pairingSeen()
    }

    private fun joined(): String {
        until("unidos, y va por ${repository.pairing.value}") { repository.pairing.value is Pairing.Joined }
        repository.pairingSeen()
        return graph.peers.value.single().id
    }

    private fun forget(id: String) {
        repository.forget(id)
        pass(500)
        assertEquals(0, graph.peers.value.size)
    }

    @Test
    fun las_tres_vias_y_los_permisos_que_da_cada_una() {
        val service = Service("si")
        service.window().run {
            repository.pair(code())
            forget(joined())
            says("Unido con")
        }
        service.window().run {
            code()
            val number = chooses(service.near)
            says("Escribe el número")
            type(mistaken(number))
            until("el segundo intento, con las mismas cifras") { digits == Pairing.Digits("PC de la sala", number, 2) }
            type(number)
            joined()
            says("Unido con")
            assertEquals("ni con el código ni de cerca puede el PC manejar este celular", emptySet<String>(), graph.allowed.value)
            forget(graph.peers.value.single().id)
        }
        service.window("--cable").run {
            // Lo mismo que hace la preparación por cable: lo pide y pregunta hasta verse en la lista.
            val answer = byCable("dev.mirror.EMPAREJAR", code())!!
            until("verse en la lista, tras $answer") { graph.peers.value.isNotEmpty() && graph.peers.value.single().id in byCable("dev.mirror.ESTADO")!! }
            says("Unido con")
            assertEquals("por cable van los dos permisos", setOf(joined()), graph.allowed.value)
        }
    }

    @Test
    fun lo_que_no_acaba_bien_se_explica_en_los_dos() {
        val service = Service("no")
        service.window().run {
            val first = code()
            repository.pair(first)
            ends(Pairing.Failed(PairingError.DECLINED))
            says("se contestó que no")
            assertNotEquals("con otro código a la vista", first, code(2))
            // Tres números que no son.
            val number = chooses(service.near)
            for (left in listOf(2, 1)) {
                type(mistaken(number))
                until("quedan $left") { digits?.left == left }
            }
            type(mistaken(number))
            ends(Pairing.Failed(PairingError.WRONG_DIGITS))
            says("no coincidió ninguna de las tres veces")
            // La persona se arrepiente en el celular.
            chooses(service.near)
            says("Escribe el número", times = 4)
            repository.cancelPairing()
            assertEquals(Pairing.Idle, repository.pairing.value)
            says("dejó de responder")
            // Cierra la ventana: el código que enseñaba ya no vale.
            val last = code(4)
            close()
            pass(300)
            repository.pair(last)
            ends(Pairing.Failed(PairingError.NO_ANSWER))
        }
        assertEquals(0, graph.peers.value.size)
    }

    @Test
    fun dos_celulares_a_la_vez() {
        val service = Service("si")
        service.window().run {
            code()
            val other = other("otro", "--cerca", service.near.addr, "--cifras", "048291")
            says("Escribe el número")
            // El segundo enseña su número y espera: el que se escribe es del otro.
            val mine = chooses(service.near)
            type(mine)
            says("Escribe el número", times = 2)
            assertEquals("el fallo no es suyo", 3, digits?.left)
            type("048291")
            says("Unido con «Celular simulado»")
            assertEquals(0, other.waitFor())
            ends(Pairing.Failed(PairingError.NO_ANSWER))
        }
        // Los dos con el mismo código: alguien más lo leyó, y no entra ninguno.
        val quiet = Service("callar")
        quiet.window().run {
            val shared = code()
            repository.pair(shared)
            until("que falte aceptar") { repository.pairing.value == Pairing.Confirm }
            val other = other("otro-mas", "--invitacion", shared)
            ends(Pairing.Failed(PairingError.EXPIRED))
            says("Dos celulares usaron el mismo código")
            assertNotEquals(0, other.waitFor())
            assertNotEquals(shared, code(2))
        }
        assertEquals(0, graph.peers.value.size)
    }

    /** Quien lee el código no se cuela mientras se escribe el número de este celular. */
    @Test
    fun otro_con_el_codigo_espera_a_que_se_escriba_el_numero() {
        val service = Service("si")
        service.window().run {
            val shown = code()
            val number = chooses(service.near)
            says("Escribe el número")
            val other = other("intruso", "--invitacion", shown)
            pass(3_000)
            assertTrue("no se le preguntó a nadie", digits?.left == 3)
            type(number)
            joined()
            assertNotEquals("el otro se queda fuera", 0, other.waitFor())
        }
    }

    @Test
    fun si_el_servicio_se_reinicia_a_mitad_se_empieza_de_nuevo() {
        val service = Service("si")
        val before = service.window()
        val old = before.code()
        chooses(service.near)
        before.says("Escribe el número")
        service.restart("si")
        ends(Pairing.Failed(PairingError.NO_ANSWER))
        repository.pair(old)
        ends(Pairing.Failed(PairingError.NO_ANSWER))
        service.window().run { repository.pair(code()) }
        val peer = joined()
        // Y lo unido sigue ahí al volver.
        service.restart("no")
        watchHome()
        until("que conteste", 60_000) { graph.repository.pc.value?.status is PcStatus.On }
        assertEquals(peer, graph.repository.pc.value!!.peer.id)
    }

    private companion object {
        val HOST: String? = System.getenv("MIRROR_HOST")?.takeIf { File(it).exists() }
    }
}
