package dev.mirror.app.core

import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Modifier
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test

/** Solo existe en la biblioteca compilada para el PC: manda uno de cada aviso. */
internal object Rehearsal {
    external fun run(handle: Long, examples: String)
}

/**
 * El puente de verdad, cargado en la JVM de pruebas con `bash scripts/nativo.sh probar`. En
 * cualquier otra ocasión se saltan, porque la biblioteca del PC no está compilada.
 */
class CoreHostTest {
    private val examples = checkNotNull(javaClass.getResource("/contrato.json")).readText()
    private val config =
        """{"name":"moto g60","app_version":"0.1.0","kind":"phone","port":0,"lan_only":true}"""

    /** Anota lo que recibe. */
    private open class Recorder : NativeCore.Listener {
        val calls = LinkedBlockingQueue<Any>()
        val threads: MutableSet<String> = HashSet()

        private fun note(call: Any) {
            synchronized(threads) { threads += Thread.currentThread().name }
            calls += call
        }

        override fun onEvent(json: String) = note(json)
        override fun onCursor(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int) =
            note(listOf("cursor", x, y, visible, shape, echo))

        override fun onCursorShape(id: Int, width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray) =
            note(listOf("forma", id, width, height, hotX, hotY, rgba.toList()))

        override fun onRemoteInput(json: String) = note("entrada$json")
        override fun onRemoteTouchMove(packed: IntArray) = note(packed.toList())
        override fun onCaptureRefresh() = note("refresco")

        fun next(): Any = checkNotNull(calls.poll(5, TimeUnit.SECONDS)) { "no llegó nada" }
    }

    @Before
    fun load() {
        val loaded = runCatching { NativeCore }
        // El guion dice dónde está: si ahí no carga, es un fallo.
        if (System.getenv("MIRROR_PUENTE") != null) loaded.onFailure { throw it }
        assumeTrue("falta la biblioteca del PC", loaded.isSuccess)
    }

    private fun open(listener: NativeCore.Listener): Long =
        NativeCore.create(config, NativeCore.generateSeed(), "[]", listener)

    @Test
    fun cada_funcion_declarada_existe_en_la_biblioteca() {
        val natives = NativeCore::class.java.declaredMethods.filter { Modifier.isNative(it.modifiers) }
        assertTrue(natives.size >= 19)
        for (function in natives) {
            // Un identificador que no existe: ninguna debe hacer nada ni lanzar nada.
            val args = function.parameterTypes.map { type ->
                when (type) {
                    Long::class.java -> 12345L
                    Int::class.java -> 7
                    Boolean::class.java -> true
                    String::class.java -> "nada"
                    ByteArray::class.java -> ByteArray(3)
                    else -> null
                }
            }
            try {
                function.invoke(NativeCore, *args.toTypedArray())
                assertTrue("create debe quejarse", function.name != "create")
            } catch (e: InvocationTargetException) {
                val cause = e.targetException
                assertTrue("${function.name}: $cause", function.name == "create" && cause is RuntimeException)
            }
        }
    }

    @Test
    fun la_app_recibe_cada_aviso_tal_como_es() {
        val recorder = Recorder()
        val handle = open(recorder)
        assertTrue(recorder.next().toString().startsWith("""{"t":"listening","port":"""))
        Rehearsal.run(handle, examples)

        val all = MirrorJson.parseToJsonElement(examples).jsonObject
        val events = MirrorJson.decodeFromJsonElement(ListSerializer(CoreEvent.serializer()), all.getValue("events"))
        val inputs = ListSerializer(RemoteInput.serializer())
        // El cursor no espera su turno.
        val calls = List(events.size + 5) { recorder.next() }
        val cursor = listOf("cursor", 65535, 7, true, -1, 12)
        assertEquals(1, calls.count { it == cursor })
        val rest = calls.filter { it != cursor }
        val received = rest.take(events.size).map { MirrorJson.decodeFromString(CoreEvent.serializer(), it as String) }
        assertEquals(events, received)
        val (input, touches, shape, refresh) = rest.drop(events.size)
        assertEquals(
            MirrorJson.decodeFromJsonElement(inputs, all.getValue("inputs").jsonArray),
            MirrorJson.decodeFromString(inputs, (input as String).removePrefix("entrada")),
        )
        assertEquals(listOf(0, 1, 65535, 9, 32768, 2), touches)
        assertEquals(listOf("forma", -1, 3, 2, 1, 0, List(24) { (it * 11).toByte() }), shape)
        assertEquals("refresco", refresh)

        // Quien empieza a escuchar tarde recibe lo que hay del cursor.
        NativeCore.replayCursor(handle)
        assertEquals(setOf(cursor, shape), setOf(recorder.next(), recorder.next()))
        NativeCore.destroy(handle)
        assertEquals(setOf("mirror-avisos"), recorder.threads)
        NativeCore.destroy(handle)
    }

    @Test
    fun un_oyente_que_falla_no_deja_a_la_app_sin_avisos() {
        val recorder = object : Recorder() {
            override fun onEvent(json: String) {
                super.onEvent(json)
                error("fallo de la app")
            }
        }
        val handle = open(recorder)
        assertTrue(recorder.next().toString().contains("listening"))
        Rehearsal.run(handle, """{"events":[{"t":"capture_failed","text":"a"}],"inputs":[]}""")
        while (recorder.next() != "refresco") continue
        NativeCore.destroy(handle)
    }

    @Test
    fun el_nucleo_atiende_ordenes_y_cuenta_lo_que_pasa() = runBlocking(Dispatchers.Default) {
        val seed = CoreHost.generateSeed()
        assertEquals(32, seed.size)
        val host = CoreHost(MirrorJson.decodeFromString(CoreConfig.serializer(), config), seed, emptyList())
        assertTrue(host.deviceId, Regex("[a-z2-7]{26}").matches(host.deviceId))
        assertEquals("la identidad no cambia", host.deviceId, NativeCore.deviceId(seed))
        // Aunque nadie escuchara todavía, el primero que lo hace recibe el puerto.
        delay(200)
        val events = async { withTimeout(5_000) { host.events.take(2).toList() } }
        delay(50)
        host.send(CoreCommand.AcceptInvite("no es una invitación 🙂 \u0000 \uD83D", cable = false))
        val (first, second) = events.await()
        assertTrue("$first", first is CoreEvent.Listening && first.port > 0)
        assertEquals(CoreEvent.PairingFailed(PairingError.NOT_AN_INVITE), second)

        // Sin nadie a quien manejar no pasa nada, y nada de esto debe lanzar.
        host.setActivePeer("a".repeat(26))
        host.pointer(-1, 1 shl 20)
        host.button(MouseButton.FORWARD, true, 0, 0)
        host.wheel(Int.MAX_VALUE, Int.MIN_VALUE)
        host.key(0xE053, true)
        host.text("ñ 🙂 \uDE42")
        host.setActivePeer("esto no es un equipo")
        host.setActivePeer(null)
        host.setVideoSurface(null)
        host.setAudioEnabled(false)
        assertEquals(null, host.startCapture("a".repeat(26), 720, 1280, 60, 120, Codec.H264))
        host.stopCapture()
        host.sound(ByteBuffer.allocateDirect(3840).order(ByteOrder.nativeOrder()), 480)
        host.startSound("a".repeat(26))
        host.sound(ByteBuffer.allocateDirect(3840).order(ByteOrder.nativeOrder()), 480)
        host.sound(ByteBuffer.allocateDirect(8), 480)
        host.sound(ByteBuffer.allocate(3840), -1)
        host.stopSound()
        host.cursorListener = object : CursorListener {
            override fun onCursor(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int) = fail("no hay cursor")
            override fun onCursorShape(id: Int, width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray) =
                fail("no hay formas")
        }
        val again = async { withTimeout(5_000) { host.events.first() } }
        delay(50)
        host.send(CoreCommand.AcceptInvite("SLIPCAST1:abc", cable = false))
        assertEquals(CoreEvent.PairingFailed(PairingError.CORRUPT), again.await())
        val handle = CoreHost::class.java.getDeclaredField("handle").apply { isAccessible = true }.getLong(host)
        NativeCore.destroy(handle)
    }

    @Test
    fun el_informe_sale_limpio_o_no_sale() {
        val report = "«moto g(60)» conectado a 192.168.1.10:47820 🙂"
        assertEquals("«Celular 1» conectado a [dirección] 🙂", NativeCore.clean(report, """[["moto g(60)","Celular 1"]]"""))
        assertEquals(null, NativeCore.clean(report, "esto no es una lista"))
    }

    @Test
    fun abrir_y_cerrar_muchas_veces_no_deja_nada_colgado() {
        val before = Thread.getAllStackTraces().keys.count { it.name.startsWith("mirror-") }
        repeat(20) {
            val recorder = Recorder()
            val handle = open(recorder)
            assertNotNull(recorder.next())
            NativeCore.destroy(handle)
        }
        assertEquals(before, Thread.getAllStackTraces().keys.count { it.name.startsWith("mirror-") })
    }

    @Test
    fun una_identidad_danada_se_dice_en_vez_de_inventar_otra() {
        val errors = CopyOnWriteArrayList<String?>()
        for (seed in listOf(ByteArray(0), ByteArray(31), ByteArray(33))) {
            try {
                NativeCore.create(config, seed, "[]", Recorder())
                fail("aceptó ${seed.size} bytes")
            } catch (e: RuntimeException) {
                errors += e.message
            }
            assertEquals("", NativeCore.deviceId(seed).orEmpty())
        }
        assertArrayEquals(Array(3) { "la identidad no mide 32 bytes" }, errors.toTypedArray())
    }
}

/** El reparto de avisos, sin la biblioteca. */
class CoreEventHubTest {
    private val hub = CoreEventHub()

    private fun listening(port: Int) = """{"t":"listening","port":$port}"""

    @Test
    fun el_primero_que_escucha_recibe_lo_que_ya_paso_y_en_orden() = runBlocking {
        for (port in 1..500) hub.onEvent(listening(port))
        val first = async { hub.events.take(1_000).toList() }
        delay(50)
        for (port in 501..1_000) hub.onEvent(listening(port))
        assertEquals((1..1_000).map { CoreEvent.Listening(it) }, withTimeout(5_000) { first.await() })
        // El segundo, solo lo nuevo.
        val second = async { hub.events.first() }
        delay(50)
        hub.onEvent(listening(7))
        assertEquals(CoreEvent.Listening(7), withTimeout(5_000) { second.await() })
    }

    @Test
    fun quien_escucha_despacio_no_pierde_nada_ni_frena_al_nucleo() = runBlocking(Dispatchers.Default) {
        val slow = async { hub.events.take(300).toList().also { delay(1) } }
        delay(50)
        val start = System.nanoTime()
        for (port in 1..300) hub.onEvent(listening(port))
        assertTrue(System.nanoTime() - start < 1_000_000_000)
        assertEquals(300, withTimeout(5_000) { slow.await() }.size)
    }
}
