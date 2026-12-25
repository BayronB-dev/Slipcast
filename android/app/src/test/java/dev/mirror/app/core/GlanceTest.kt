package dev.mirror.app.core

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Lo que se ve del PC con la app cerrada, sin preguntarle nada. */
@OptIn(ExperimentalCoroutinesApi::class)
class GlanceTest : RepositoryBench() {
    private val App.mood get() = repository.glance.value?.mood
    private val App.tap get() = repository.glance.value?.tap

    /** Lo que se vería cambiar, en orden, desde ahora. */
    private fun TestScope.changes(app: App): List<Mood?> {
        val seen = mutableListOf<Mood?>()
        backgroundScope.launch { app.repository.glance.collect { seen += it?.mood } }
        runCurrent()
        return seen
    }

    private fun online(online: Boolean, farewell: FarewellReason? = null) =
        cloud(member(PHONE, DeviceKind.PHONE, true), member(PC, DeviceKind.PC, online, farewell = farewell))
    private val reconnecting = CoreEvent.Cloud(online = true, members = emptyList())

    private fun App.asked() = core.sent.filterIsInstance<CoreCommand.Probe>().size

    @Test
    fun sin_pc_no_hay_nada_que_ensenar() = runTest {
        val app = App(this)
        assertNull(app.repository.glance.value)
        app.joined(pc)
        assertEquals(Glance(PC, "PC de la sala", Mood.UNKNOWN, Tap.ENTER), app.repository.glance.value)
        app.repository.forget(PC)
        runCurrent()
        assertNull(app.repository.glance.value)
    }

    /** Con la app cerrada, todo un día del PC contado por la nube y por él mismo. */
    @Test
    fun un_dia_entero_sin_abrir_la_app() = runTest {
        val app = App(this, pc)
        val seen = changes(app)
        app.on(online(true))
        app.wait(3_600_000).on(CoreEvent.Farewell(PC, FarewellReason.SUSPEND)).on(online(false, FarewellReason.SUSPEND))
        assertEquals(Tap.WAKE, app.tap)
        app.wait(3_600_000).on(online(true))
        assertEquals(Tap.ENTER, app.tap)
        app.wait(3_600_000).on(online(false, FarewellReason.RESTART))
        assertEquals("no hay nada que despertar", Tap.OPEN, app.tap)
        app.wait(60_000).on(online(true))
        // Se queda sin corriente: nadie se despide.
        app.wait(3_600_000).on(online(false))
        app.wait(3_600_000).on(online(true)).on(online(false, FarewellReason.SHUTDOWN))
        assertEquals(
            listOf(
                Mood.UNKNOWN, Mood.AWAKE, Mood.SUSPENDED, Mood.AWAKE, Mood.RESTARTING, Mood.AWAKE, Mood.AWAY, Mood.AWAKE, Mood.OFF,
            ),
            seen,
        )
        assertEquals("y no se le preguntó nada", 0, app.asked())
    }

    @Test
    fun apagado_solo_se_ofrece_despertarlo_si_desde_aqui_se_puede() = runTest {
        val app = App(this, pc)
        app.on(online(false, FarewellReason.SHUTDOWN))
        assertEquals(Mood.OFF to Tap.WAKE, app.mood to app.tap)
        app.join(null)
        assertEquals("fuera de casa, la app explica por qué no", Mood.OFF to Tap.OPEN, app.mood to app.tap)
        // Vuelve, y esta vez se va sin despedirse.
        app.wait(60_000).on(online(true)).on(online(false))
        assertEquals("puede fallar solo el internet de su casa", Mood.AWAY to Tap.ENTER, app.mood to app.tap)
        assertEquals(Tap.WAKE, app.join(CASA).tap)
    }

    /** Si no, al abrir la app diría «Apagado desde ayer» de un PC que esta mañana estaba encendido. */
    @Test
    fun una_despedida_de_antes_de_volver_no_se_recuerda() = runTest {
        val app = App(this, pc).on(online(false, FarewellReason.SHUTDOWN))
        app.wait(60_000).on(online(true))
        assertEquals("tampoco si Android cierra la app ahora", emptyMap<String, SavedFarewell>(), app.notes.value.farewells)
        app.wait(60_000).on(online(false))
        app.open().wait(2000).no().wait(1000).no()
        assertEquals(PcStatus.Silent(Silence.UNKNOWN), app.status)
        assertEquals(emptyMap<String, SavedFarewell>(), app.notes.value.farewells)
    }

    @Test
    fun la_despedida_vale_mas_que_lo_que_la_nube_aun_no_sabe() = runTest {
        val app = App(this, pc).on(online(true))
        app.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertEquals(Mood.OFF, app.mood)
        assertEquals("la de otro equipo no es la suya", Mood.OFF, app.on(CoreEvent.Farewell(WATCHER, FarewellReason.RESTART)).mood)
    }

    /** Al apagarse, Slipcast sigue en marcha unos segundos, y la nube aún lo cuenta como conectado. */
    @Test
    fun la_nube_atrasada_no_hace_olvidar_la_despedida() = runTest {
        val app = App(this, pc).on(online(true)).on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        app.wait(5000).on(online(true)).wait(5000).on(online(false))
        assertEquals(Mood.OFF, app.mood)
    }

    /** Cada vez que se enciende la pantalla, el núcleo vuelve a entrar en la nube. */
    @Test
    fun volver_a_la_nube_no_se_nota() = runTest {
        val app = App(this, pc).on(online(true))
        val seen = changes(app)
        repeat(20) {
            app.wait(900_000).on(CoreEvent.Cloud(online = false, members = emptyList()))
            app.wait(700).on(reconnecting).wait(100).on(online(true))
        }
        assertEquals("nada cambió: no hay nada que volver a dibujar", listOf(Mood.AWAKE), seen)
        // Sin internet de verdad, ya no se sabe.
        app.on(CoreEvent.Cloud(online = false, members = emptyList())).wait(Repository.DOUBT_MS - 1)
        assertEquals(Mood.AWAKE, app.mood)
        assertEquals(Mood.UNKNOWN, app.wait(1).mood)
    }

    @Test
    fun con_la_app_abierta_vale_lo_que_contesta_el_pc() = runTest {
        // Solo en casa: sin nube.
        val app = App(this, pc)
        val seen = changes(app)
        app.open().yes()
        assertEquals(Mood.AWAKE, app.mood)
        repeat(30) { app.wait(5000).yes() }
        app.close().wait(Repository.DOUBT_MS - 1)
        assertEquals(Mood.AWAKE, app.mood)
        app.wait(1)
        assertEquals("ya nadie le pregunta y nadie más lo ve", listOf(Mood.UNKNOWN, Mood.AWAKE, Mood.UNKNOWN), seen)
        val asked = app.asked()
        app.wait(24 * 3_600_000)
        assertEquals("con la app cerrada no se gasta batería", asked, app.asked())
    }

    /** Al pasar de una pantalla a otra, la nueva empieza a mirar antes de que termine la vieja. */
    @Test
    fun la_pantalla_que_se_va_no_ciega_a_la_que_llega() = runTest {
        val app = App(this, pc)
        val old = backgroundScope.launch { app.repository.watch() }
        app.open()
        old.cancel()
        app.yes().wait(Repository.DOUBT_MS)
        assertEquals(Mood.AWAKE, app.mood)
    }

    @Test
    fun despertarlo_desde_fuera_se_cuenta_hasta_que_vuelve() = runTest {
        val app = App(this, pc).on(online(false, FarewellReason.SHUTDOWN))
        val seen = changes(app)
        app.repository.wake()
        runCurrent()
        assertEquals(Mood.WAKING to Tap.OPEN, app.mood to app.tap)
        app.wait(45_000).on(online(true))
        assertEquals(listOf(Mood.OFF, Mood.WAKING, Mood.AWAKE), seen)
        assertEquals(0, app.asked())
    }

    @Test
    fun si_no_despierta_no_se_queda_despertando_para_siempre() = runTest {
        val app = App(this, pc).on(online(false, FarewellReason.SHUTDOWN))
        app.repository.wake()
        app.wait(PcMemory.WAKE_MS - 1)
        assertEquals(Mood.WAKING, app.mood)
        app.wait(1)
        assertEquals("se puede repetir", Mood.AWAY to Tap.WAKE, app.mood to app.tap)

        // Al repetirlo, la espera empieza de cero: no se da por fallida a los tres segundos.
        app.wait(600_000)
        app.repository.wake()
        val start = currentTime
        app.open()
        assertEquals(BOOT + start, app.view!!.wake!!.since)
        app.wait(1500).no().wait(1500).no().wait(1500).no()
        assertNull(app.view!!.wakeFailure)
        assertEquals(Mood.WAKING, app.mood)
    }

    @Test
    fun donde_no_se_puede_despertar_no_se_intenta() = runTest {
        val app = App(this, pc, wifi = emptyList()).on(online(false, FarewellReason.SHUTDOWN))
        app.repository.wake()
        runCurrent()
        assertEquals("se queda como estaba", Mood.OFF, app.mood)
        assertEquals(emptyList<Long>(), app.packets)
    }

    @Test
    fun una_sesion_se_ve_la_empiece_quien_la_empiece() = runTest {
        val app = App(this, pc).on(online(true))
        app.on(CoreEvent.Connected(PC, HOME))
        assertEquals(Mood.CONNECTED to Tap.ENTER, app.mood to app.tap)
        app.on(CoreEvent.Interrupted(PC))
        assertEquals("se está recuperando", Mood.CONNECTED, app.mood)
        app.repository.disconnect()
        assertEquals(CoreCommand.Disconnect(PC), app.core.sent.last())
        assertEquals(Mood.AWAKE, app.on(CoreEvent.Disconnected(PC, DisconnectReason.LOCAL)).mood)
        app.repository.lock()
        assertEquals(CoreCommand.Power(PC, PowerAction.LOCK), app.core.sent.last())
    }

    @Test
    fun con_versiones_que_no_se_entienden_no_se_promete_entrar() = runTest {
        val app = App(this, pc).on(online(true)).on(CoreEvent.OtherVersion(PC, Outdated.OTHER))
        app.open().on(CoreEvent.OtherVersion(PC, Outdated.OTHER))
        assertEquals(Mood.OUTDATED to Tap.OPEN, app.mood to app.tap)
        assertEquals(Mood.AWAKE, app.yes().mood)
    }

    /** Entrar no serviría: hay que abrir Slipcast, que lo explica y deja unirlos otra vez. */
    @Test
    fun si_el_pc_olvido_este_celular_no_se_promete_entrar() = runTest {
        val app = App(this, pc).on(online(true)).on(CoreEvent.Forgotten(PC)).on(CoreEvent.Cloud(online = false, members = emptyList()))
        assertEquals(Mood.FORGOTTEN to Tap.OPEN, app.mood to app.tap)
        assertEquals(Mood.UNKNOWN to Tap.ENTER, app.joined(pc).run { mood to tap })
    }

    @Test
    fun es_siempre_el_pc_elegido() = runTest {
        val laptop = pc.copy(id = "l".repeat(26), name = "Portátil")
        val app = App(this, laptop, pc)
        app.on(cloud(member(laptop.id, DeviceKind.PC, false, farewell = FarewellReason.SHUTDOWN), member(PC, DeviceKind.PC, true)))
        assertEquals(Mood.AWAKE, app.mood)
        app.repository.select(laptop.id)
        runCurrent()
        assertEquals(Glance(laptop.id, "Portátil", Mood.OFF, Tap.WAKE), app.repository.glance.value)
    }

    // --- Entrar al abrir ---

    @Test
    fun para_entrar_solo_hace_falta_que_conteste_despues_de_abrir() = runTest {
        val app = App(this, pc).open().yes().close().wait(60_000)
        val opened = BOOT + currentTime
        var entered: String? = null
        backgroundScope.launch { entered = app.repository.awake(opened) }
        app.open().wait(100)
        assertNull("lo que se sabía de antes no basta", entered)
        app.yes()
        assertEquals(PC, entered)
    }

    @Test
    fun no_se_le_quita_el_pc_a_quien_lo_esta_usando() = runTest {
        val app = App(this, pc)
        var asked = 0
        var entered: String? = null
        backgroundScope.launch {
            entered = app.repository.awake(BOOT)
            asked++
        }
        app.open().on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(busy = true)))
        assertEquals(1, asked)
        assertNull(entered)
    }

    /** Lo primero que se vería al abrir la app, cada vez, sería que no se puede. */
    @Test
    fun no_entra_solo_en_un_pc_que_no_puede_mostrar_su_pantalla() = runTest {
        val app = App(this, pc)
        var asked = 0
        var entered: String? = null
        backgroundScope.launch {
            entered = app.repository.awake(BOOT)
            asked++
        }
        app.open().on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(codecs = emptyList())))
        assertEquals(1, asked)
        assertNull(entered)
    }
}
