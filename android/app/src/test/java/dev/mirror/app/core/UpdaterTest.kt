package dev.mirror.app.core

import java.io.File
import java.io.IOException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Poner aquí la versión que lleva el PC, con un núcleo y un Android de mentira. */
@OptIn(ExperimentalCoroutinesApi::class)
class UpdaterTest : RepositoryBench() {
    private class FakeAndroid : Installer {
        override var allowed = true
        override var blocked = false
        var newer = true
        var breaks: Exception? = null
        /** Lo que llevaba dentro cada app que se le entregó. */
        val installed = mutableListOf<String>()
        override fun accepts(apk: File) = newer
        override fun install(apk: File) {
            breaks?.let { throw it }
            installed += apk.readText()
        }
    }

    /** El celular con la 0.4.0. Otro con la misma carpeta es la app después de cerrarse. */
    private inner class Phone(private val test: TestScope) {
        val app = App(test, pc).open()
        val android = FakeAndroid()
        /** Dónde escribe el núcleo lo que llega, por su número. */
        val files = mutableMapOf<Long, File>()
        var free = Long.MAX_VALUE
        private val updater = Updater(
            app.core, app.repository.pc, "0.4.0", app.notes, android, File(folder.root, "actualizacion"), { _, id, to -> files[id] = to },
            test.backgroundScope, StandardTestDispatcher(test.testScheduler), { free },
        )
        val state: Update? get() {
            test.runCurrent()
            return updater.state.value
        }
        val source: String? get() {
            test.runCurrent()
            return updater.source.value
        }

        fun on(vararg events: CoreEvent) = apply {
            events.forEach {
                app.on(it)
                updater.on(it)
                test.runCurrent()
            }
        }

        fun touch(what: Updater.() -> Unit) = apply {
            updater.what()
            test.runCurrent()
        }

        fun wait(ms: Long) = apply { app.wait(ms) }

        /** El PC contesta y dice qué versión lleva. */
        fun pcHas(version: String) = on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(appVersion = version)))

        /** Lo que se le pidió al núcleo desde la última vez, sin las preguntas del inicio. */
        fun asked() = app.core.sent.filterNot { it is CoreCommand.Probe }.also { app.core.sent.clear() }

        /** Hasta que el PC empieza a enviarla. */
        fun offered(id: Long = 7, version: String = "0.5.0") = pcHas("0.5.0").touch { start() }.on(CoreEvent.Connected(PC, HOME), offer(id, version))

        /** Llega entera. */
        fun arrives(id: Long = 7) = apply { files.getValue(id).writeText("la app nueva") }.on(CoreEvent.FileProgress(PC, id, SIZE, SIZE), CoreEvent.FileEnded(PC, id, true))
    }

    // --- Ofrecerla ---

    @Test
    fun una_version_es_mayor_por_sus_numeros() {
        for ((theirs, ours) in listOf("0.4.1" to "0.4.0", "0.10.0" to "0.9.9", "1.0.0" to "0.99.99", "0.5" to "0.4.9", "0.4.0.1" to "0.4.0")) {
            assertTrue("$theirs > $ours", isNewer(theirs, ours))
            assertFalse("$ours > $theirs", isNewer(ours, theirs))
        }
        for (odd in listOf("", "0.4.0", "0.4", "nueva", "0.x.1", "-1.0.0", "99999999999999999999.0.0")) assertFalse(odd, isNewer(odd, "0.4.0"))
    }

    @Test
    fun solo_se_ofrece_si_el_pc_lleva_una_mayor_y_contesta() = runTest {
        val phone = Phone(this)
        assertNull(phone.state)
        assertNull("la misma", phone.pcHas("0.4.0").state)
        assertNull("una anterior", phone.pcHas("0.3.0").state)
        assertEquals(Update.Offered(later = false), phone.pcHas("0.5.0").state)
        assertEquals("ofrecerla no pide nada", emptyList<CoreCommand>(), phone.asked())
        phone.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertNull("apagado no la puede dar", phone.state)
        assertEquals(Update.Offered(later = false), phone.wait(40_000).pcHas("0.5.0").state)
    }

    @Test
    fun ahora_no_la_deja_solo_en_ajustes_hasta_que_haya_otra() = runTest {
        val phone = Phone(this).pcHas("0.5.0").touch { later() }
        assertEquals(Update.Offered(later = true), phone.state)
        assertEquals("tampoco otro día", Update.Offered(later = true), Phone(this).pcHas("0.5.0").state)
        assertEquals("la siguiente es otra cosa", Update.Offered(later = false), phone.pcHas("0.6.0").state)
        assertEquals(emptyList<CoreCommand>(), phone.asked())
    }

    // --- Traerla ---

    @Test
    fun se_pide_al_tocar_y_se_instala_al_llegar() = runTest {
        val phone = Phone(this).pcHas("0.5.0")
        phone.asked()
        phone.touch { start() }
        assertEquals("sin pedir imagen", listOf<CoreCommand>(CoreCommand.Connect(PC, SessionWant())), phone.asked())
        assertEquals(Update.Fetching(0, 0), phone.state)
        assertEquals("que nadie cierre esta conexión", PC, phone.source)
        phone.touch { start() }
        assertEquals("tocarlo dos veces no la pide dos veces", emptyList<CoreCommand>(), phone.asked())
        phone.on(CoreEvent.Connected(PC, HOME))
        assertEquals(listOf<CoreCommand>(CoreCommand.WantApp(PC)), phone.asked())
        phone.on(offer())
        assertEquals(Update.Fetching(0, SIZE), phone.state)
        phone.on(CoreEvent.FileProgress(PC, 7, SIZE / 2, SIZE), CoreEvent.FileProgress(PC, 3, 1, 1))
        assertEquals("lo de otros archivos no cuenta", Update.Fetching(SIZE / 2, SIZE), phone.state)
        phone.arrives()
        assertEquals(Update.Installing, phone.state)
        assertEquals(listOf("la app nueva"), phone.android.installed)
        assertNull(phone.source)
    }

    /** Instalarla cierra la app: a quien entró al PC mientras llegaba no se le quita a mitad. */
    @Test
    fun espera_a_que_nadie_este_viendo_el_pc() = runTest {
        val phone = Phone(this).offered()
        phone.app.core.viewing.value = PC
        phone.arrives()
        assertEquals(emptyList<String>(), phone.android.installed)
        phone.app.core.viewing.value = null
        assertEquals(Update.Installing, phone.state)
        assertEquals(listOf("la app nueva"), phone.android.installed)
    }

    /** Puede estar viendo el PC, o el PC a él: conectar otra vez le cambiaría lo que ve. */
    @Test
    fun con_una_sesion_abierta_va_por_ella() = runTest {
        val phone = Phone(this).pcHas("0.5.0").on(CoreEvent.Connected(PC, HOME))
        phone.asked()
        phone.touch { start() }
        assertEquals(listOf<CoreCommand>(CoreCommand.WantApp(PC)), phone.asked())
    }

    @Test
    fun la_que_nadie_pidio_se_rechaza() = runTest {
        val phone = Phone(this).pcHas("0.5.0")
        phone.asked()
        phone.on(offer())
        assertEquals(listOf<CoreCommand>(CoreCommand.RefuseFile(PC, 7)), phone.asked())
        assertEquals(Update.Offered(later = false), phone.state)
        // Se pidió, pero se canceló antes de que contestara.
        phone.touch { start() }.on(CoreEvent.Connected(PC, HOME)).touch { cancel() }
        phone.asked()
        phone.on(offer())
        assertEquals(listOf<CoreCommand>(CoreCommand.RefuseFile(PC, 7)), phone.asked())
        assertTrue(phone.files.isEmpty())
    }

    @Test
    fun una_que_no_es_mayor_no_se_trae() = runTest {
        val phone = Phone(this).offered(version = "0.4.0")
        assertEquals(CoreCommand.RefuseFile(PC, 7), phone.asked().last())
        assertEquals(Update.Failed(UpdateProblem.UNKNOWN), phone.state)
    }

    @Test
    fun cancelar_corta_el_envio_y_la_vuelve_a_ofrecer() = runTest {
        val phone = Phone(this).offered()
        phone.asked()
        phone.touch { cancel() }
        assertEquals(listOf<CoreCommand>(CoreCommand.CancelFile(PC, 7)), phone.asked())
        assertEquals(Update.Offered(later = false), phone.state)
        assertNull(phone.source)
        phone.on(CoreEvent.FileEnded(PC, 7, false))
        assertEquals("ese final ya se sabía", Update.Offered(later = false), phone.state)
        assertEquals("y se puede repetir", Update.Installing, phone.offered(id = 8).arrives(8).state)
    }

    @Test
    fun si_el_pc_deja_de_contestar_se_dice() = runTest {
        val gone = Update.Failed(UpdateProblem.PC_GONE)
        assertEquals("no conecta", gone, Phone(this).pcHas("0.5.0").touch { start() }.on(CoreEvent.Disconnected(PC, DisconnectReason.UNREACHABLE)).state)
        assertEquals("se pierde", gone, Phone(this).offered().on(CoreEvent.Disconnected(PC, DisconnectReason.LOST)).state)
        val mute = Phone(this).pcHas("0.5.0").touch { start() }.on(CoreEvent.Connected(PC, HOME))
        assertEquals("todavía puede contestar", Update.Fetching(0, 0), mute.wait(Updater.PATIENCE_MS - 1).state)
        assertEquals("no la da", gone, mute.wait(1).state)
        assertEquals("se corta a mitad", gone, Phone(this).offered().on(CoreEvent.FileEnded(PC, 7, false)).state)
        val stuck = Phone(this).offered()
        repeat(5) { stuck.wait(Updater.PATIENCE_MS - 1).on(CoreEvent.FileProgress(PC, 7, it + 1L, SIZE)) }
        assertEquals("despacio, pero llega", Update.Fetching(5, SIZE), stuck.state)
        stuck.asked()
        assertEquals("se queda parado", gone, stuck.wait(Updater.PATIENCE_MS).state)
        assertTrue(CoreCommand.CancelFile(PC, 7) in stuck.asked())
        assertEquals("se puede repetir", Update.Fetching(0, 0), stuck.pcHas("0.5.0").touch { start() }.state)
    }

    /** Aquí, con «Cortar», o en el PC. En los dos casos el PC sigue ahí. */
    @Test
    fun si_alguien_corta_la_conexion_se_dice_eso_y_se_puede_repetir() = runTest {
        for (reason in listOf(DisconnectReason.LOCAL, DisconnectReason.REMOTE)) {
            val phone = Phone(this).offered().on(CoreEvent.Disconnected(PC, reason), CoreEvent.FileEnded(PC, 7, false))
            assertEquals("$reason", Update.Failed(UpdateProblem.CUT), phone.state)
            assertNull(phone.source)
            assertEquals(Update.Installing, phone.offered(id = 8).arrives(8).state)
        }
    }

    /** Sin ese PC, «Actualizar» no tendría a quién pedírsela, y con otro delante hablaría del que no es. */
    @Test
    fun al_olvidar_el_pc_no_queda_un_actualizar_que_no_hace_nada() = runTest {
        val gone = CoreEvent.Disconnected(PC, DisconnectReason.FORGOTTEN)
        val here = Phone(this).offered().apply { app.repository.forget(PC) }.on(gone)
        assertNull("lo olvidan aquí mientras llega", here.state)
        assertNull("nadie la sigue esperando", here.source)
        assertNull("lo olvida el PC", Phone(this).offered().on(gone, CoreEvent.PeerGone(PC, null)).state)
        val two = Phone(this).apply { app.joined(other) }.apply { app.repository.select(PC) }.offered()
        two.app.repository.forget(PC)
        assertNull("queda otro, que lleva la misma", two.on(gone).state)
        val newer = CoreEvent.Presence(other.id, Reachability.LOCAL, STATE.copy(appVersion = "0.5.0"))
        assertEquals("y si lleva una mayor, se ofrece la suya", Update.Offered(later = false), two.on(newer).state)
    }

    /** Lo que iba por la conexión anterior se perdió: el PC tiene que empezar otra vez. */
    @Test
    fun tras_un_corte_se_pide_de_nuevo_sin_molestar_a_nadie() = runTest {
        val phone = Phone(this).offered().on(CoreEvent.FileProgress(PC, 7, SIZE / 2, SIZE), CoreEvent.Interrupted(PC))
        phone.asked()
        phone.on(CoreEvent.Connected(PC, HOME))
        assertEquals(listOf(CoreCommand.CancelFile(PC, 7), CoreCommand.WantApp(PC)), phone.asked())
        phone.on(CoreEvent.FileEnded(PC, 7, false))
        assertEquals("el final de la primera no es el de esta", Update.Fetching(0, 0), phone.state)
        assertEquals(Update.Installing, phone.on(offer(8)).arrives(8).state)
    }

    @Test
    fun sin_sitio_lo_dice_antes_de_traerla() = runTest {
        val phone = Phone(this).apply { free = 99_000_000 }.offered()
        assertEquals(Update.Failed(UpdateProblem.NO_SPACE), phone.state)
        assertEquals(CoreCommand.RefuseFile(PC, 7), phone.asked().last())
        phone.free += 100_000_000
        assertEquals("liberando lo que se pide, cabe", Update.Fetching(0, SIZE), phone.offered(id = 8).state)
    }

    // --- El permiso ---

    @Test
    fun la_primera_vez_se_pide_permiso_y_despues_sigue_solo() = runTest {
        val phone = Phone(this).apply { android.allowed = false }.offered().arrives()
        assertEquals(Update.Permission(tried = false), phone.state)
        assertEquals("aún no fue a darlo", Update.Permission(tried = false), phone.touch { resumed() }.state)
        phone.touch { permitting() }.touch { resumed() }
        assertEquals("fue y volvió sin él", Update.Permission(tried = true), phone.state)
        phone.android.allowed = true
        assertEquals(Update.Installing, phone.touch { resumed() }.state)
        assertEquals("sin volver a traerla", listOf("la app nueva"), phone.android.installed)
        assertEquals(1, phone.files.size)
    }

    /** En Android 11, dar el permiso cierra la app. */
    @Test
    fun si_se_cerro_a_mitad_sigue_al_abrirla() = runTest {
        Phone(this).apply { android.allowed = false }.offered().arrives()
        val again = Phone(this)
        assertEquals("no hace falta el PC", Update.Installing, again.touch { resumed() }.state)
        assertEquals(listOf("la app nueva"), again.android.installed)
        // Y si dice que ahora no, no insiste cada vez que se abre.
        val other = Phone(this).apply { android.allowed = false }.touch { resumed() }
        assertEquals(Update.Permission(tried = false), other.state)
        assertNull(other.touch { later() }.state)
        assertNull(Phone(this).touch { resumed() }.state)
    }

    @Test
    fun la_que_ya_se_puso_por_el_cable_no_se_instala_otra_vez() = runTest {
        Phone(this).apply { android.allowed = false }.offered().arrives()
        val again = Phone(this).apply { android.newer = false }.touch { resumed() }
        assertNull(again.state)
        assertEquals(emptyList<String>(), again.android.installed)
        assertNull("y no queda nada", Phone(this).touch { resumed() }.state)
    }

    @Test
    fun una_a_medias_no_se_instala() = runTest {
        Phone(this).offered().files.getValue(7).writeText("la mit")
        val again = Phone(this).touch { resumed() }
        assertNull(again.state)
        assertEquals(emptyList<String>(), again.android.installed)
    }

    // --- Lo que contesta Android ---

    @Test
    fun si_android_no_la_instala_se_dice_y_no_insiste_solo() = runTest {
        for (why in listOf(UpdateProblem.REFUSED, UpdateProblem.BLOCKED, UpdateProblem.UNKNOWN)) {
            val phone = Phone(this).offered().arrives().touch { answered(Update.Failed(why)) }
            assertEquals(Update.Failed(why), phone.state)
            assertEquals(Update.Failed(why), phone.touch { resumed() }.state)
            assertEquals(1, phone.android.installed.size)
            assertNull("ni al volver a abrirla", Phone(this).touch { resumed() }.state)
            assertEquals("quien lo dejó para luego la encuentra en Ajustes", Update.Offered(later = true), phone.touch { later() }.state)
            phone.app.notes.update { it.copy(laterVersion = null) }
        }
    }

    @Test
    fun donde_no_se_puede_instalar_ni_se_trae() = runTest {
        val phone = Phone(this).apply { android.blocked = true }.pcHas("0.5.0")
        phone.asked()
        assertEquals(Update.Failed(UpdateProblem.BLOCKED), phone.touch { start() }.state)
        assertEquals(emptyList<CoreCommand>(), phone.asked())
    }

    @Test
    fun si_falla_al_entregarsela_a_android_tambien_se_dice() = runTest {
        fun failing(why: Exception) = Phone(this).apply { android.breaks = why }.offered().arrives().state
        assertEquals("no le cabe otra copia", Update.Failed(UpdateProblem.NO_SPACE), failing(IOException("sin sitio")))
        assertEquals(Update.Failed(UpdateProblem.UNKNOWN), failing(SecurityException("no")))
        val strange = Phone(this).apply { android.newer = false }.offered().arrives()
        assertEquals("no es Slipcast, o no es más nueva", Update.Failed(UpdateProblem.UNKNOWN), strange.state)
        assertEquals(emptyList<String>(), strange.android.installed)
    }

    private companion object {
        const val SIZE = 13_830_000L
        val other = Peer("b".repeat(26), DeviceKind.PC, "PC de la oficina")
        fun offer(id: Long = 7, version: String = "0.5.0") = CoreEvent.AppOffer(PC, id, version, SIZE)
    }
}
