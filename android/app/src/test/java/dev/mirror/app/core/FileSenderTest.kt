package dev.mirror.app.core

import java.io.File
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Compartir algo con un PC, con un núcleo de mentira. */
@OptIn(ExperimentalCoroutinesApi::class)
class FileSenderTest : RepositoryBench() {
    /** Tres fotos, o las que se digan. [gate]: abrirlas no termina hasta que se complete. [tied]: ver [Cargo.tied]. */
    private class Photos(override val files: List<String> = listOf("a.jpg", "b.jpg", "c.jpg"), override val tied: Boolean = false) : Cargo {
        override val text get() = null
        val gate = CompletableDeferred<Unit>()
        val broken = HashMap<Int, SendProblem>()

        /** Los que están abiertos ahora mismo. */
        val open = HashSet<Int>()
        var closed = false

        /** Lo que se le dio al núcleo: el archivo y su número. */
        val handed = ArrayList<Pair<String, Long>>()
        var hands: IOException? = null
        var fails: IOException? = null

        override suspend fun open() = gate.await()

        override suspend fun load(index: Int): Loaded {
            broken[index]?.let { throw CannotLoad(it) }
            fails?.let { throw it }
            open += index
            return object : Loaded {
                override val size = SIZE
                override fun handTo(core: MirrorCore, peer: String, id: Long, name: String) {
                    hands?.let { throw it }
                    assertTrue("ya estaba cerrado", index in open)
                    handed += name to id
                }
                override fun close() {
                    open -= index
                }
            }
        }

        override fun close() {
            closed = true
        }
    }

    private class Words(override val text: String) : Cargo {
        override val files get() = emptyList<String>()
        override suspend fun load(index: Int): Loaded = error("no hay nada que abrir")
    }

    private inner class Phone(private val test: TestScope) {
        val core = FakeCore()
        val notes = Stored(File(folder.root, "notas.json"), Notes.serializer(), Notes(), test.backgroundScope, StandardTestDispatcher(test.testScheduler))
        private val sender = StandardTestDispatcher(test.testScheduler).let { FileSender(core, notes, test.backgroundScope, it, it, first = 0) }
        val last get() = sender.last

        fun send(cargo: Cargo, to: Peer = pc): Int = sender.send(to, cargo).also { test.runCurrent() }

        /** Abiertas y listas. */
        fun photos(cargo: Photos = Photos()): Photos = cargo.also {
            it.gate.complete(Unit)
            send(it)
        }

        fun on(vararg events: CoreEvent) = apply {
            events.forEach {
                sender.on(it)
                test.runCurrent()
            }
        }

        fun touch(what: FileSender.() -> Unit) = apply {
            sender.what()
            test.runCurrent()
        }

        fun wait(ms: Long) = apply {
            test.advanceTimeBy(ms)
            test.runCurrent()
        }

        fun step(id: Int = 1): SendStep? = sender.state.value[id]?.step
        fun delivery(id: Int = 1): Delivery? = sender.state.value[id]
        fun sending(peer: String = PC) = sender.isSending(peer)
        fun asked() = core.sent.toList().also { core.sent.clear() }

        fun says(version: String?) = on(CoreEvent.Presence(PC, Reachability.LOCAL, version?.let { STATE.copy(appVersion = it) }))

        /** Con conexión y sabiendo que el PC puede recibir. */
        fun ready() = on(CoreEvent.Connected(PC, HOME)).says("0.5.0").also { asked() }
    }

    private fun ended(id: Long, how: SendEnd) = CoreEvent.SendEnded(PC, id, how)
    private fun failed(why: SendProblem, arrived: Int = 0, again: Boolean = true) = SendStep.Failed(why, arrived, again)

    @Test
    fun conecta_sin_pedir_imagen_y_envia_todo() = runTest {
        val phone = Phone(this)
        val photos = Photos()
        phone.send(photos)
        assertEquals(SendStep.Preparing(tied = false), phone.step())
        assertTrue("que nadie corte esa conexión", phone.sending())
        assertEquals(emptyList<CoreCommand>(), phone.asked())
        photos.gate.complete(Unit)
        runCurrent()
        assertEquals(SendStep.Connecting, phone.step())
        assertEquals(listOf(CoreCommand.Connect(PC, SessionWant()), CoreCommand.Probe(PC)), phone.asked())
        phone.on(CoreEvent.Connecting(PC, SessionWant()), CoreEvent.Connected(PC, HOME))
        assertEquals("falta saber si puede recibir", 0, photos.handed.size)
        phone.says("0.5.0")
        assertEquals(listOf("a.jpg" to 1L, "b.jpg" to 2L, "c.jpg" to 3L), photos.handed)
        assertEquals(PathKind.LOCAL, phone.delivery()!!.path)

        phone.on(CoreEvent.SendProgress(PC, 1, 0, SIZE), CoreEvent.SendProgress(PC, 1, SIZE / 2, SIZE))
        assertEquals(SendStep.Going(0, SIZE / 2, 3 * SIZE), phone.step())
        phone.on(ended(1, SendEnd.SENT), CoreEvent.SendProgress(PC, 2, 10, SIZE))
        assertEquals("cuenta los que ya llegaron", SendStep.Going(1, SIZE + 10, 3 * SIZE), phone.step())
        phone.on(ended(2, SendEnd.SENT), ended(3, SendEnd.SENT))
        assertEquals(SendStep.Done, phone.step())
        assertFalse(phone.sending())
        assertTrue(photos.open.isEmpty() && photos.closed)
        assertEquals("una sola conexión", emptyList<CoreCommand>(), phone.asked())
        phone.touch { forget(1) }
        assertNull(phone.delivery())
    }

    @Test
    fun la_hoja_hace_falta_hasta_que_estan_abiertas_si_su_app_no_presta_el_permiso() = runTest {
        val phone = Phone(this)
        val photos = Photos(tied = true)
        phone.send(photos)
        assertEquals(SendStep.Preparing(tied = true), phone.step())
        photos.gate.complete(Unit)
        runCurrent()
        assertEquals(SendStep.Connecting, phone.step())
    }

    /** Pedir otra conexión le quitaría la imagen a quien está viendo el PC, o al PC que ve este celular. */
    @Test
    fun con_una_sesion_abierta_o_abriendose_va_por_ella() = runTest {
        val open = Phone(this).ready()
        assertEquals(3, open.photos().handed.size)
        assertEquals(emptyList<CoreCommand>(), open.asked())

        val opening = Phone(this).on(CoreEvent.Connecting(PC, SessionWant(viewPc = true))).says("0.5.0")
        val photos = opening.photos()
        assertEquals(emptyList<CoreCommand>(), opening.asked())
        opening.on(CoreEvent.Connected(PC, HOME))
        assertEquals(3, photos.handed.size)

        // La acaba de pedir otra pantalla y el núcleo aún no lo contó.
        val asked = Phone(this).says("0.5.0")
        asked.core.viewing.value = PC
        asked.photos()
        assertEquals(emptyList<CoreCommand>(), asked.asked())
    }

    /** Al salir de una sesión se cierra su conexión, y se puede compartir algo justo entonces. */
    @Test
    fun si_se_cierra_la_que_iba_a_aprovechar_abre_otra() = runTest {
        val phone = Phone(this).ready()
        val photos = phone.photos()
        val closed = arrayOf(CoreEvent.Disconnected(PC, DisconnectReason.LOCAL), ended(1, SendEnd.GONE), ended(2, SendEnd.GONE), ended(3, SendEnd.GONE))
        phone.on(*closed)
        assertEquals(listOf<CoreCommand>(CoreCommand.Connect(PC, SessionWant())), phone.asked())
        phone.on(CoreEvent.Connected(PC, HOME))
        assertEquals(listOf("a.jpg" to 4L, "b.jpg" to 5L, "c.jpg" to 6L), photos.handed.drop(3))
        // La segunda era suya: si también se cierra, alguien la cortó a propósito.
        phone.on(CoreEvent.Disconnected(PC, DisconnectReason.LOCAL), ended(4, SendEnd.GONE), ended(5, SendEnd.GONE), ended(6, SendEnd.GONE))
        assertEquals(failed(SendProblem.CUT), phone.step())
        assertEquals(emptyList<CoreCommand>(), phone.asked())

        // Mientras esperaba a que otra terminara de abrirse.
        val waiting = Phone(this).says("0.5.0").on(CoreEvent.Connecting(PC, SessionWant(viewPc = true)))
        waiting.photos()
        waiting.on(CoreEvent.Disconnected(PC, DisconnectReason.LOCAL))
        assertEquals(listOf<CoreCommand>(CoreCommand.Connect(PC, SessionWant())), waiting.asked())
    }

    @Test
    fun un_corte_no_lo_termina_y_perder_la_conexion_si() = runTest {
        val phone = Phone(this).ready()
        val photos = phone.photos()
        phone.on(ended(1, SendEnd.SENT), CoreEvent.SendProgress(PC, 2, 10, SIZE), CoreEvent.Interrupted(PC))
        assertEquals(SendStep.Broken, phone.step())
        phone.on(CoreEvent.Connected(PC, HOME), CoreEvent.SendProgress(PC, 2, 0, SIZE))
        assertEquals("el núcleo volvió a empezar ese", SendStep.Going(1, SIZE, 3 * SIZE), phone.step())
        phone.on(CoreEvent.Interrupted(PC), CoreEvent.Disconnected(PC, DisconnectReason.LOST), ended(2, SendEnd.GONE), ended(3, SendEnd.GONE))
        assertEquals(failed(SendProblem.CUT, arrived = 1), phone.step())
        assertEquals("los que faltan siguen abiertos", setOf(1, 2), photos.open)
        assertFalse(phone.sending())
        phone.asked()

        // Reintentar: solo los que faltan.
        photos.handed.clear()
        phone.touch { retry(1) }
        assertTrue(phone.sending())
        assertEquals(listOf<CoreCommand>(CoreCommand.Connect(PC, SessionWant())), phone.asked())
        phone.touch { retry(1) }
        assertEquals("tocarlo dos veces no lo envía dos veces", emptyList<CoreCommand>(), phone.asked())
        phone.on(CoreEvent.Connected(PC, HOME))
        assertEquals(listOf("b.jpg", "c.jpg"), photos.handed.map { it.first })
        val (b, c) = photos.handed.map { it.second }
        phone.on(CoreEvent.SendProgress(PC, b, 10, SIZE))
        assertEquals(SendStep.Going(1, 10, 2 * SIZE), phone.step())
        phone.on(ended(b, SendEnd.SENT), ended(c, SendEnd.SENT))
        assertEquals(SendStep.Done, phone.step())
        assertTrue(photos.open.isEmpty())
    }

    @Test
    fun si_el_pc_no_responde_se_dice() = runTest {
        val away = Phone(this)
        away.photos()
        away.on(CoreEvent.Presence(PC, Reachability.NONE), CoreEvent.Disconnected(PC, DisconnectReason.UNREACHABLE))
        assertEquals(failed(SendProblem.NO_ANSWER), away.step())
        val mute = Phone(this)
        mute.photos()
        mute.wait(15_000)
        assertEquals("ni el núcleo dice nada", failed(SendProblem.NO_ANSWER), mute.step())
        val silent = Phone(this).ready()
        silent.photos(Photos(listOf("a.jpg")))
        silent.on(ended(1, SendEnd.SILENT))
        assertEquals(failed(SendProblem.NO_ANSWER), silent.step())
    }

    @Test
    fun a_un_pc_que_no_sabe_recibir_se_le_pide_que_se_actualice() = runTest {
        val old = failed(SendProblem.OLD_PC, again = false)
        val phone = Phone(this)
        val photos = phone.photos()
        phone.on(CoreEvent.Connected(PC, HOME)).says("0.4.4")
        assertEquals(old, phone.step())
        assertTrue("no se le ofrece nada, y no queda nada abierto", photos.handed.isEmpty() && photos.open.isEmpty())
        // Lo actualizaron: no vale lo que se sabía.
        phone.asked()
        val again = phone.photos()
        assertEquals(listOf<CoreCommand>(CoreCommand.Probe(PC)), phone.asked())
        phone.says("0.5.0")
        assertEquals(3, again.handed.size)

        // Uno que no la dice, y rechaza lo que se le ofrece.
        val shy = Phone(this)
        shy.photos(Photos(listOf("a.jpg")))
        shy.on(CoreEvent.Connected(PC, HOME)).says(null).says(null)
        assertEquals("insiste antes de darla por desconocida", 3, shy.asked().count { it is CoreCommand.Probe })
        shy.says(null).on(ended(1, SendEnd.REFUSED))
        assertEquals(old, shy.step())

        // O sus versiones no se entienden.
        for ((which, why) in listOf(Outdated.OTHER to SendProblem.OLD_PC, Outdated.THIS to SendProblem.OLD_PHONE)) {
            val apart = Phone(this)
            apart.photos()
            apart.on(CoreEvent.OtherVersion(PC, which), CoreEvent.Disconnected(PC, DisconnectReason.REJECTED))
            assertEquals(failed(why, again = false), apart.step())
        }
    }

    @Test
    fun lo_que_le_pasa_a_uno_no_para_a_los_demas() = runTest {
        val phone = Phone(this).ready()
        val photos = Photos().apply { broken[0] = SendProblem.UNREADABLE }
        phone.photos(photos)
        assertEquals(listOf("b.jpg", "c.jpg"), photos.handed.map { it.first })
        phone.on(ended(1, SendEnd.SENT), ended(2, SendEnd.SENT))
        assertEquals("el que no se pudo leer, tampoco se podrá después", failed(SendProblem.UNREADABLE, arrived = 2, again = false), phone.step())

        val full = Phone(this).ready()
        val big = full.photos()
        full.on(ended(1, SendEnd.NO_SPACE), ended(2, SendEnd.SENT), ended(3, SendEnd.NO_SPACE))
        assertEquals(failed(SendProblem.NO_SPACE, arrived = 1), full.step())
        assertEquals(setOf(0, 2), big.open)

        val none = Phone(this).ready()
        none.photos(Photos(listOf("a.jpg")).apply { broken[0] = SendProblem.NO_SPACE_HERE })
        assertEquals(failed(SendProblem.NO_SPACE_HERE, again = false), none.step())
        assertEquals("no hay nada por lo que conectar", emptyList<CoreCommand>(), none.asked())

        val odd = Phone(this).ready()
        odd.photos(Photos(listOf("a.jpg")).apply { fails = IOException("al cerrar la tubería") })
        assertEquals("un fallo que nadie esperaba tampoco cierra la app", failed(SendProblem.UNREADABLE, again = false), odd.step())

        val locked = Phone(this).ready()
        locked.photos(Photos(listOf("a.jpg")).apply { hands = IOException() })
        assertEquals(failed(SendProblem.UNREADABLE, again = false), locked.step())
    }

    @Test
    fun cada_motivo_del_pc_se_cuenta_como_es() = runTest {
        val why = mapOf(
            SendEnd.NO_SPACE to SendProblem.NO_SPACE, SendEnd.NOBODY_THERE to SendProblem.NOBODY_THERE,
            SendEnd.CANNOT_WRITE to SendProblem.CANNOT_WRITE, SendEnd.TOO_MANY to SendProblem.TOO_MANY,
            SendEnd.STOPPED to SendProblem.STOPPED,
            // Uno que sí sabe recibir: no es que esté sin actualizar.
            SendEnd.REFUSED to SendProblem.STOPPED,
        )
        for ((how, problem) in why) {
            val phone = Phone(this).ready()
            phone.photos(Photos(listOf("a.jpg")))
            phone.on(ended(1, how))
            assertEquals(failed(problem), phone.step())
        }
    }

    @Test
    fun un_texto_se_queda_en_el_portapapeles_y_no_hace_fila() = runTest {
        val phone = Phone(this).ready()
        phone.photos()
        phone.on(CoreEvent.SendProgress(PC, 1, 0, SIZE))
        phone.send(Words("https://ejemplo.com/año"))
        assertEquals(listOf<CoreCommand>(CoreCommand.SendText(PC, 4, "https://ejemplo.com/año")), phone.asked())
        assertEquals(SendStep.Connecting, phone.step(2))
        // Otras fotos sí esperan a las primeras.
        phone.photos()
        assertEquals(SendStep.Waiting, phone.step(3))
        phone.on(ended(4, SendEnd.SENT))
        assertEquals(SendStep.Done, phone.step(2))
        assertTrue("quedan las fotos", phone.sending())
        phone.on(CoreEvent.SendProgress(PC, 5, 0, SIZE))
        assertEquals(SendStep.Going(0, 0, 3 * SIZE), phone.step(3))
    }

    @Test
    fun un_texto_que_no_llego_se_puede_repetir() = runTest {
        val phone = Phone(this).ready()
        phone.send(Words("hola"))
        phone.on(ended(1, SendEnd.NOBODY_THERE))
        assertEquals(failed(SendProblem.NOBODY_THERE), phone.step())
        phone.asked()
        phone.touch { retry(1) }
        assertEquals(listOf<CoreCommand>(CoreCommand.SendText(PC, 2, "hola")), phone.asked())
    }

    @Test
    fun cancelar_se_lo_dice_al_nucleo_y_lo_suelta_todo() = runTest {
        val phone = Phone(this).ready()
        val photos = phone.photos()
        phone.on(ended(1, SendEnd.SENT))
        phone.asked()
        phone.touch { forget(1) }
        assertEquals("solo los que quedaban", setOf<CoreCommand>(CoreCommand.CancelSend(2), CoreCommand.CancelSend(3)), phone.asked().toSet())
        assertNull(phone.delivery())
        assertTrue(photos.open.isEmpty() && photos.closed)
        assertFalse(phone.sending())
        phone.on(ended(2, SendEnd.CANCELLED), ended(3, SendEnd.CANCELLED))
        assertNull(phone.delivery())

        // Antes de tenerlas abiertas: no se llega a conectar.
        val slow = Phone(this)
        val opening = Photos()
        slow.send(opening)
        slow.touch { forget(1) }
        opening.gate.complete(Unit)
        runCurrent()
        assertEquals(emptyList<CoreCommand>(), slow.asked())
        assertTrue(opening.closed && opening.open.isEmpty())
    }

    @Test
    fun se_acuerda_del_ultimo_pc_y_no_mezcla_unos_con_otros() = runTest {
        val phone = Phone(this).ready()
        assertNull(phone.last)
        val other = pc.copy(id = "o".repeat(26), name = "Portátil")
        phone.send(Photos().apply { gate.complete(Unit) }, other)
        assertEquals(other.id, phone.last)
        assertTrue(phone.sending(other.id))
        assertFalse(phone.sending())
        phone.on(CoreEvent.Disconnected(PC, DisconnectReason.LOST))
        assertEquals("lo de otro PC no le afecta", SendStep.Connecting, phone.step())
        phone.on(CoreEvent.PeerGone(other.id))
        assertEquals("lo olvidaron a mitad", failed(SendProblem.CUT), phone.step())
    }

    @Test
    fun mientras_lo_ensena_una_hoja_no_hace_falta_un_aviso() = runTest {
        val phone = Phone(this)
        phone.send(Photos())
        phone.touch { assertEquals(setOf(1), watched.value) }
        phone.touch { watch(1, false) }.touch { assertEquals(emptySet<Int>(), watched.value) }
    }

    private companion object {
        const val SIZE = 1_000_000L
    }
}
