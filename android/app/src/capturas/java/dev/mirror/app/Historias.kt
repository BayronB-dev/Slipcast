package dev.mirror.app

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.os.Looper
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.CoreHost
import dev.mirror.app.core.NativeCore
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Pairing
import dev.mirror.app.service.CableReceiver
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.addEncoder
import java.io.File
import java.security.Security
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ServiceController
import org.robolectric.shadows.ShadowChoreographer

/** Lo que comparten las historias con el núcleo de verdad: otros equipos, el tiempo y el servicio. */
abstract class Historias {
    protected abstract val graph: Graph
    private val context get() = RuntimeEnvironment.getApplication()
    private val computers = mutableListOf<Computer>()
    private var service: ServiceController<MirrorService>? = null
    protected val events = CopyOnWriteArrayList<CoreEvent>()

    @Before
    fun prepare() {
        assumeTrue("faltan el núcleo y el PC de prueba", PC != null)
        // El Android simulado trae un Wi-Fi, y por él la señal de encendido saldría a la red de verdad.
        shadowOf(context.getSystemService(ConnectivityManager::class.java)).clearAllNetworks()
        graph.repository.network(online = true, local = emptyList())
        addEncoder()
        // Los cuadros avanzan con el reloj de la prueba; si no, una animación sin fin no termina.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun close() {
        service?.destroy()
        pass(200)
        computers.forEach(Computer::close)
    }

    // --- El tiempo: el de Android lo mueve la prueba; el del núcleo es el de verdad ---

    protected fun pass(ms: Long) {
        val end = System.nanoTime() + ms * 1_000_000
        do {
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(10))
            Thread.sleep(10)
        } while (System.nanoTime() < end)
    }

    /** Salta en el reloj de Android sin esperar de verdad. */
    protected fun skip(seconds: Long) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(seconds))
        pass(300)
    }

    protected fun until(what: String, limitMs: Long = 8_000, done: () -> Boolean) {
        val end = System.nanoTime() + limitMs * 1_000_000
        while (!done()) {
            if (System.nanoTime() > end) fail("no pasó a tiempo: $what")
            pass(20)
        }
    }

    // --- Las piezas ---

    /** Otro equipo, en su propio proceso. [role]: un PC, un «ayudante» o un «celular». */
    protected inner class Computer(name: String = "PC de la sala", role: String = "pc") {
        private val process = ProcessBuilder(PC, name, role).redirectErrorStream(true).start()
        private val heard = CopyOnWriteArrayList<Pair<String, String>>()
        private val orders = process.outputStream.bufferedWriter()

        init {
            computers += this
            thread(isDaemon = true) {
                process.inputStream.bufferedReader().forEachLine { line ->
                    val all = runCatching { Json.parseToJsonElement(line).jsonObject }.getOrNull() ?: return@forEachLine
                    heard += all.getValue("suceso").jsonPrimitive.content to all.getValue("texto").jsonPrimitive.content
                }
            }
        }

        fun order(text: String) {
            orders.write(text + "\n")
            orders.flush()
        }

        fun count(event: String, with: String = "") = heard.count { it.first == event && with in it.second }

        /** Abre la pantalla de unir. Al aviso de Windows contesta que sí, salvo que se le diga otra cosa. */
        fun invite(cable: Boolean = false): String {
            val before = count("Invite")
            order(if (cable) "invitar cable" else "invitar")
            until("la invitación") { count("Invite") > before }
            return heard.last { it.first == "Invite" }.second
        }

        /** Lo que saldría en la lista de cercanos. */
        fun near(name: String): NearPc {
            until("el puerto") { count("Listening") > 0 }
            return NearPc(name, "127.0.0.1:" + heard.first { it.first == "Listening" }.second.filter(Char::isDigit))
        }

        /** Hace algo y espera a que ese equipo se entere. */
        fun <T> after(event: String, with: String = "", action: () -> T): T {
            val before = count(event, with)
            val result = action()
            until("$event $with en el otro equipo") { count(event, with) > before }
            return result
        }

        fun close() = process.destroy().also { process.waitFor() }
    }

    protected fun startService() {
        service = Robolectric.buildService(MirrorService::class.java).create().startCommand(0, 1)
        val core = graph.core
        thread(isDaemon = true) { runBlocking { core.events.collect { events += it } } }
        pass(200)
    }

    protected fun service(): MirrorService = service!!.get()

    /** Como si la pantalla de inicio estuviera a la vista. */
    protected fun watchHome() {
        val repository = graph.repository
        thread(isDaemon = true) { runBlocking { repository.watch() } }
    }

    protected fun pair(computer: Computer): String {
        val invite = computer.invite()
        val known = graph.peers.value.map { it.id }
        graph.repository.pair(invite)
        until("emparejado") { graph.repository.pairing.value is Pairing.Joined && graph.peers.value.any { it.id !in known } }
        graph.repository.pairingSeen()
        return graph.peers.value.last().id
    }

    /** Lo que hace el PC para unirse por el cable: lo pide y pregunta hasta verse en la lista. */
    protected fun pairByCable(computer: Computer): String {
        val known = graph.peers.value.map { it.id }
        val answer = byCable("dev.mirror.EMPAREJAR", computer.invite(cable = true))!!
        assertTrue(answer, "\"ok\":true" in answer || context.getString(R.string.cable_falta_aceptar) in answer)
        until("verse en la lista") { graph.peers.value.any { it.id !in known && it.id in byCable("dev.mirror.ESTADO")!! } }
        return graph.peers.value.first { it.id !in known }.id
    }

    protected fun byCable(action: String, invite: String? = null): String? {
        var answer: String? = null
        val receiver = CableReceiver()
        context.registerReceiver(receiver, IntentFilter(action))
        val order = Intent(action).apply { invite?.let { putExtra("invite", it) } }
        context.sendOrderedBroadcast(order, null, object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                answer = resultData
            }
        }, null, Activity.RESULT_CANCELED, null, null)
        until("la respuesta por el cable", 15_000) { answer != null }
        context.unregisterReceiver(receiver)
        return answer
    }

    /** Lo que quedaría en disco si el equipo se apagara ahora: otro proceso lo lee de cero. */
    protected fun afterRestart(helpers: Boolean = Features.HELPERS): Graph {
        // Se guarda en otro hilo, que con el equipo ocupado tarda: hasta que diga lo mismo que la app, o se vea que no.
        repeat(20) {
            pass(300)
            val read = Graph(context, helpers)
            if (read.peers.value.map { it.id } == graph.peers.value.map { it.id }) return read
        }
        return Graph(context, helpers)
    }

    protected fun peersAfterRestart(): List<String> = afterRestart().peers.value.map { it.id }

    /** Lo que pasa cuando la app se cierra del todo: su núcleo deja de existir. */
    protected fun stopCore() {
        val handle = CoreHost::class.java.getDeclaredField("handle").apply { isAccessible = true }.getLong(graph.core)
        NativeCore.destroy(handle)
    }

    private companion object {
        val PC: String? = System.getenv("MIRROR_PC")?.takeIf { File(it).exists() }

        init {
            Security.addProvider(FakeKeystore())
        }
    }
}
