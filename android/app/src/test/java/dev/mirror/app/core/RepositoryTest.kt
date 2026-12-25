package dev.mirror.app.core

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RepositoryTest : RepositoryBench() {
    // --- Estado ---

    @Test
    fun la_otra_version_se_cuenta_y_se_sigue_preguntando() = runTest {
        val app = App(this, pc).open()
        app.on(CoreEvent.OtherVersion(PC, Outdated.OTHER))
        assertEquals(PcStatus.OtherVersion(Outdated.OTHER), app.status)
        assertEquals("ya contestó: no espera a que venza el plazo", 2, app.wait(3000).probes())
        assertEquals("la de otro equipo no dice nada de este", PcStatus.On(near = true), app.yes().on(CoreEvent.OtherVersion(WATCHER, Outdated.THIS)).status)
    }

    @Test
    fun pregunta_solo_con_la_pantalla_a_la_vista() = runTest {
        val app = App(this, pc)
        app.wait(60_000)
        assertEquals(0, app.probes())
        app.open()
        assertEquals(CoreCommand.Probe(PC), app.core.sent.single())
        assertEquals(PcStatus.Searching, app.status)
        app.yes()
        assertEquals(PcStatus.On(near = true), app.status)
        assertEquals(1, app.probes())
        app.wait(5000)
        assertEquals(2, app.probes())
        app.yes().close()
        app.wait(600_000)
        assertEquals("sin mirar no se gasta batería", 2, app.probes())
    }

    @Test
    fun no_acumula_preguntas_si_el_nucleo_tarda() = runTest {
        val app = App(this, pc).open()
        app.wait(7000)
        assertEquals(1, app.probes())
        app.wait(1001)
        app.wait(800)
        assertEquals("se dio por perdida", 2, app.probes())
    }

    @Test
    fun una_respuesta_tardia_no_vale_por_la_siguiente() = runTest {
        val app = App(this, pc).open()
        app.wait(8001).yes()
        app.wait(5000)
        assertEquals(2, app.probes())
        app.wait(3000)
        assertEquals("sigue esperando la segunda", 2, app.probes())
    }

    @Test
    fun el_silencio_se_confirma_y_reintentar_pregunta_ya() = runTest {
        val app = App(this, pc).open()
        app.wait(2000).no()
        assertEquals(PcStatus.Searching, app.status)
        app.wait(800).wait(2000).no()
        assertEquals(PcStatus.Silent(Silence.UNKNOWN), app.status)
        val before = app.probes()
        app.repository.retry()
        runCurrent()
        assertEquals(PcStatus.Searching, app.status)
        assertEquals(before + 1, app.probes())
    }

    @Test
    fun al_cambiar_de_red_no_espera_a_la_pregunta_en_curso() = runTest {
        val app = App(this, pc).open()
        app.wait(500)
        assertEquals(1, app.probes())
        app.join(null)
        assertEquals(2, app.probes())
    }

    @Test
    fun los_plazos_vencen_sin_que_pase_nada() = runTest {
        val app = App(this, pc).open().yes()
        app.on(CoreEvent.Farewell(PC, FarewellReason.SERVICE_STOP))
        assertEquals(PcStatus.Searching, app.status)
        // El núcleo no contesta nada en todo este rato.
        app.wait(21_000)
        assertEquals(PcStatus.Silent(Silence.MIRROR_CLOSED), app.status)
    }

    @Test
    fun con_una_sesion_abierta_no_pregunta() = runTest {
        val app = App(this, pc).open().yes()
        app.on(CoreEvent.Connected(PC, PathInfo(PathKind.RELAY, "1.2.3.4:5")))
        assertEquals(Link.RELAY, app.view!!.link)
        assertTrue(app.view!!.connected)
        val before = app.probes()
        app.wait(60_000)
        assertEquals(before, app.probes())
        app.on(CoreEvent.Disconnected(PC, DisconnectReason.LOCAL))
        assertFalse(app.view!!.connected)
        assertEquals("al terminar, vuelve a preguntar", before + 1, app.probes())
    }

    @Test
    fun sabe_cuando_el_pc_mira_este_celular() = runTest {
        val app = App(this, pc).open().yes().on(CoreEvent.Connected(PC, HOME))
        assertFalse(app.view!!.watching)
        app.viewer.value = PC
        runCurrent()
        assertTrue(app.view!!.watching)
        app.viewer.value = WATCHER
        runCurrent()
        assertFalse("mira otro equipo", app.view!!.watching)
        app.repository.disconnect()
        assertTrue(CoreCommand.Disconnect(PC) in app.core.sent)
    }

    @Test
    fun lo_de_otros_equipos_no_se_mezcla() = runTest {
        val app = App(this, pc).open().yes()
        app.on(CoreEvent.Presence(WATCHER, Reachability.NONE)).on(CoreEvent.Farewell(WATCHER, FarewellReason.SHUTDOWN))
        app.on(CoreEvent.Connected(WATCHER, HOME))
        assertEquals(PcStatus.On(near = true), app.status)
        assertFalse(app.view!!.connected)
    }

    // --- Lo que cuenta el PC de sí mismo ---

    /** Lo dice con la lista de códecs vacía, antes de que nadie entre. */
    @Test
    fun si_el_pc_no_puede_mostrar_su_pantalla_se_sabe_sin_entrar() = runTest {
        val app = App(this, pc).open()
        fun told(state: HostState) = app.on(CoreEvent.Presence(PC, Reachability.LOCAL, state)).status
        assertEquals("recién arrancado todavía no lo sabe", PcStatus.On(near = true), told(STATE.copy(codecs = emptyList(), remoteReady = false)))
        assertEquals(PcStatus.On(near = true, noPicture = true), told(STATE.copy(codecs = emptyList())))
        assertEquals("se arregló", PcStatus.On(near = true), told(STATE))
    }

    @Test
    fun se_sabe_que_version_lleva_el_pc() = runTest {
        val app = App(this, pc).open()
        assertNull(app.view!!.version)
        app.on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(appVersion = "0.5.0")))
        assertEquals("0.5.0", app.view!!.version)
        assertEquals("al abrir una sesión no la cuenta otra vez", "0.5.0", app.on(CoreEvent.Connected(PC, HOME)).view!!.version)
        assertNull("cada PC lleva la suya", app.joined(pc.copy(id = "l".repeat(26))).view!!.version)
    }

    /** Ese PC ya no contesta: sin el punto de encuentro, parecería apagado para siempre. */
    @Test
    fun si_el_pc_olvido_este_celular_se_dice_y_no_se_borra_nada() = runTest {
        val app = App(this, pc).open().on(CoreEvent.Forgotten(WATCHER))
        assertEquals("lo de otro no dice nada de este", PcStatus.Searching, app.status)
        app.on(CoreEvent.Forgotten(PC))
        assertEquals(PcStatus.Silent(Silence.FORGOTTEN), app.status)
        assertEquals(listOf(pc), app.peers.value)
        app.wait(2000).no().wait(5000).no().on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertEquals("es lo que hay que arreglar, calle por lo que calle", PcStatus.Silent(Silence.FORGOTTEN), app.status)
        assertEquals("si contesta, lo conoce", PcStatus.On(near = true), app.wait(40_000).yes().status)
        assertEquals("unidos otra vez", PcStatus.Searching, app.on(CoreEvent.Forgotten(PC)).joined(pc).status)
    }

    // --- Recordar entre aperturas ---

    @Test
    fun recuerda_desde_cuando_esta_apagado() = runTest {
        val first = App(this, pc)
        // La app no está a la vista: solo el servicio en segundo plano.
        first.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        first.wait(60_000)
        val again = App(this, pc).open()
        assertEquals(PcStatus.Off(WALL), again.status)
        again.wait(10_000).yes()
        again.wait(1000)
        assertEquals("ya volvió: no hay nada que recordar", PcStatus.Searching, App(this, pc).open().status)
    }

    @Test
    fun un_reinicio_de_ayer_no_sigue_en_marcha() = runTest {
        App(this, pc).on(CoreEvent.Farewell(PC, FarewellReason.RESTART)).wait(20 * 3_600_000L)
        val app = App(this, pc).open()
        assertEquals(PcStatus.Searching, app.status)
    }

    // --- Punto de encuentro ---

    @Test
    fun la_nube_dice_desde_cuando_aunque_la_hora_del_celular_este_mal() = runTest {
        val app = App(this, pc).open()
        val server = 1_600_000_000_000L // muy lejos de WALL
        app.wait(500).on(cloud(member(PHONE, DeviceKind.PHONE, true, server), member(PC, DeviceKind.PC, false, server - 3_600_000, FarewellReason.SUSPEND)))
        assertEquals(PcStatus.Suspended(WALL + 500 - 3_600_000), app.status)
    }

    /** Un celular dormido sigue en línea hasta media hora sin decir nada: lo último que dijo no es la hora que es. */
    @Test
    fun que_este_celular_lleve_rato_callado_no_cambia_desde_cuando() = runTest {
        val app = App(this, pc).open()
        val minute = 60_000L
        app.on(cloud(member(PHONE, DeviceKind.PHONE, true, WALL - 25 * minute), member(PC, DeviceKind.PC, false, WALL - 65 * minute, FarewellReason.SHUTDOWN)))
        assertEquals(PcStatus.Off(WALL - 65 * minute), app.status)
        // Con la hora del celular mal, vale la última que se le conoce al servidor, sea de quien sea.
        val server = 1_600_000_000_000L
        val other = App(this, pc).open()
        other.on(cloud(member(PHONE, DeviceKind.PHONE, true, server - 25 * minute), member(WATCHER, DeviceKind.WATCHER, false, server), member(PC, DeviceKind.PC, false, server - 65 * minute, FarewellReason.SUSPEND)))
        assertEquals(PcStatus.Suspended(WALL - 65 * minute), other.status)
    }

    @Test
    fun el_ayudante_en_linea_matiza_el_silencio() = runTest {
        val app = App(this, pc).open()
        app.on(cloud(member(PHONE, DeviceKind.PHONE, true), member(WATCHER, DeviceKind.WATCHER, true)))
        app.wait(2000).no().wait(800).wait(2000).no()
        assertEquals(PcStatus.Silent(Silence.HOUSE_ALIVE), app.status)
        app.on(cloud(member(PHONE, DeviceKind.PHONE, true), member(WATCHER, DeviceKind.WATCHER, false)))
        assertEquals(PcStatus.Silent(Silence.HOUSE_SILENT), app.status)
        app.on(CoreEvent.Cloud(online = false, members = emptyList()))
        assertEquals(PcStatus.Silent(Silence.UNKNOWN), app.status)
    }

    @Test
    fun si_el_pc_aparece_en_la_nube_pregunta_enseguida() = runTest {
        val app = App(this, pc).open()
        app.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN)).no()
        val before = app.probes()
        app.wait(100).on(cloud(member(PC, DeviceKind.PC, true)))
        assertEquals(before + 1, app.probes())
    }

    // --- Energía ---

    @Test
    fun pedir_apagar_hasta_que_se_apaga() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.power(PowerAction.SHUTDOWN)
        runCurrent()
        assertEquals(CoreCommand.Power(PC, PowerAction.SHUTDOWN), app.core.sent.last())
        assertEquals(PowerStep.Asked(PowerAction.SHUTDOWN), app.view!!.power)
        app.on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        assertEquals(PowerStep.Accepted(PowerAction.SHUTDOWN), app.view!!.power)
        app.wait(12_000).on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertNull(app.view!!.power)
        assertTrue(app.status is PcStatus.Off)
    }

    @Test
    fun si_el_pc_no_puede_o_no_contesta_se_dice_y_luego_se_quita() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.power(PowerAction.RESTART)
        app.wait(Repository.POWER_LIMIT_MS)
        assertEquals(PowerStep.Refused(PowerAction.RESTART, Refusal.NO_ANSWER), app.view!!.power)
        app.on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        assertEquals("contestó tarde, pero lo va a hacer", PowerStep.Accepted(PowerAction.RESTART), app.view!!.power)
        app.repository.cancelPower()
        app.repository.power(PowerAction.RESTART)
        app.wait(Repository.POWER_LIMIT_MS)
        app.wait(Repository.NOTICE_MS)
        assertNull(app.view!!.power)
        for ((result, why) in listOf(PowerResult.FAILED to Refusal.FAILED, PowerResult.UNSUPPORTED to Refusal.UNSUPPORTED)) {
            app.repository.power(PowerAction.SUSPEND)
            app.on(CoreEvent.PowerDone(PC, result))
            assertEquals(PowerStep.Refused(PowerAction.SUSPEND, why), app.view!!.power)
        }
    }

    @Test
    fun bloquear_no_deja_avisos_y_comprueba_como_quedo() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.power(PowerAction.LOCK)
        app.wait(100)
        val before = app.probes()
        app.on(CoreEvent.PowerDone(PC, PowerResult.DONE))
        assertNull(app.view!!.power)
        assertEquals(before + 1, app.probes())
    }

    @Test
    fun bloquear_tras_el_aviso_del_pc_se_anuncia_hasta_que_se_bloquea() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.power(PowerAction.LOCK)
        app.on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        app.wait(5000).yes()
        assertEquals("todavía no", PowerStep.Accepted(PowerAction.LOCK), app.view!!.power)
        app.wait(5000).on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(locked = true)))
        assertNull(app.view!!.power)
        assertEquals(PcStatus.On(near = true, locked = true), app.status)
    }

    /** Sin sesión abierta, que es lo normal desde el inicio. */
    private fun App.shuttingDown() = apply {
        repository.power(PowerAction.SHUTDOWN)
        on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        assertTrue(view!!.power!!.reversible)
    }

    private fun App.cancel() = apply {
        repository.cancelPower()
        wait(10)
        assertEquals(CoreCommand.CancelPower(PC), core.sent.last())
        assertEquals("hasta que conteste no se da por hecho", PowerStep.Cancelling(PowerAction.SHUTDOWN), view!!.power)
    }

    @Test
    fun arrepentirse_de_apagar_sin_sesion_abierta() = runTest {
        val app = App(this, pc).open().yes().shuttingDown().cancel()
        app.on(CoreEvent.PowerDone(PC, PowerResult.CANCELLED))
        assertNull(app.view!!.power)
        assertEquals(PcStatus.On(near = true), app.status)
        // Lo cancelado no explica un silencio posterior.
        app.wait(5000).no().wait(3000).no()
        assertEquals(PcStatus.Silent(Silence.UNKNOWN), app.status)
    }

    @Test
    fun arrepentirse_antes_de_que_el_pc_conteste() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.power(PowerAction.SHUTDOWN)
        app.cancel()
        app.on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        assertEquals("esa respuesta se cruzó por el camino", PowerStep.Cancelling(PowerAction.SHUTDOWN), app.view!!.power)
        app.on(CoreEvent.PowerDone(PC, PowerResult.CANCELLED))
        assertNull(app.view!!.power)
    }

    @Test
    fun arrepentirse_tarde_se_dice() = runTest {
        val app = App(this, pc).open().yes().shuttingDown().cancel()
        app.on(CoreEvent.PowerDone(PC, PowerResult.FAILED))
        assertEquals(PowerStep.Refused(PowerAction.SHUTDOWN, Refusal.TOO_LATE), app.view!!.power)
        app.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertTrue(app.status is PcStatus.Off)
        assertNull("ya se ve que está apagado", app.view!!.power)
        app.wait(60_000)
        assertNull(app.view!!.power)
    }

    @Test
    fun si_se_apaga_mientras_se_cancelaba_se_ve_apagado_y_nada_mas() = runTest {
        val app = App(this, pc).open().yes().shuttingDown().cancel()
        app.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertTrue(app.status is PcStatus.Off)
        assertNull(app.view!!.power)
        app.wait(Repository.POWER_LIMIT_MS + 1000)
        assertNull("ya no hay ninguna respuesta que esperar", app.view!!.power)
    }

    @Test
    fun si_nadie_contesta_a_la_cancelacion_no_se_da_por_hecha() = runTest {
        val app = App(this, pc).open().yes().shuttingDown().cancel()
        app.wait(Repository.POWER_LIMIT_MS)
        assertEquals(PowerStep.Refused(PowerAction.SHUTDOWN, Refusal.CANCEL_UNHEARD), app.view!!.power)
        app.no().wait(3000).no()
        assertTrue("al final se apagó, y se sabe por qué calla", app.status is PcStatus.Off)
        assertNull(app.view!!.power)
    }

    @Test
    fun la_cuenta_atras_del_pc_no_deshace_la_cancelacion() = runTest {
        val app = App(this, pc).open().yes().on(CoreEvent.Connected(PC, HOME))
        app.on(CoreEvent.PowerCountdown(PC, PowerAction.SHUTDOWN, 10))
        assertEquals(PowerStep.Accepted(PowerAction.SHUTDOWN), app.view!!.power)
        app.cancel().on(CoreEvent.PowerCountdown(PC, PowerAction.SHUTDOWN, 9))
        assertEquals(PowerStep.Cancelling(PowerAction.SHUTDOWN), app.view!!.power)
        app.on(CoreEvent.PowerCountdown(PC, PowerAction.SHUTDOWN, 0))
        assertNull("terminó", app.view!!.power)
    }

    @Test
    fun cancelar_en_el_pc_tambien_se_nota_aqui() = runTest {
        val app = App(this, pc).open().yes().on(CoreEvent.Connected(PC, HOME))
        app.on(CoreEvent.PowerCountdown(PC, PowerAction.SHUTDOWN, 10)).on(CoreEvent.CancelPower(PC))
        assertNull(app.view!!.power)
        app.on(CoreEvent.Disconnected(PC, DisconnectReason.LOST)).wait(5000)
        assertEquals(PcStatus.Silent(Silence.UNKNOWN), app.status)
    }

    @Test
    fun solo_se_cancela_lo_que_se_puede_cancelar() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.cancelPower()
        app.repository.power(PowerAction.LOCK)
        app.repository.cancelPower()
        runCurrent()
        assertTrue(app.core.sent.none { it is CoreCommand.CancelPower })
        assertEquals("bloquear es inmediato", PowerStep.Asked(PowerAction.LOCK), app.view!!.power)
    }

    @Test
    fun una_orden_aceptada_que_no_se_cumple_deja_de_anunciarse() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.power(PowerAction.SHUTDOWN)
        app.on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        repeat(9) { app.wait(5000).yes() }
        assertNull("alguien lo canceló en el PC", app.view!!.power)
        // Una respuesta repetida o tardía no la resucita.
        app.on(CoreEvent.PowerDone(PC, PowerResult.SCHEDULED))
        assertNull(app.view!!.power)
    }

    @Test
    fun apagar_fuera_de_casa_sin_ayudante_no_tiene_vuelta() = runTest {
        assertFalse("en casa siempre se puede volver a encender", App(this, pc).open().yes(near = true).view!!.noWayBack)
        assertTrue(App(this, pc).open().yes(near = false).view!!.noWayBack)
        val app = App(this, pc, watcher).open().yes(near = false)
        assertTrue("hay ayudante, pero no se sabe si está", app.view!!.noWayBack)
        assertFalse(app.on(cloud(member(WATCHER, DeviceKind.WATCHER, true))).view!!.noWayBack)
        assertTrue("está, pero no en el Wi-Fi de casa", app.helper(ready = false).view!!.noWayBack)
        assertFalse(app.helper().view!!.noWayBack)
        assertTrue("se quedó sin corriente", app.noHelper().noHelper().view!!.noWayBack)
    }

    // --- A quién pedirle que lo encienda ---

    @Test
    fun el_ayudante_que_presenta_el_pc_cuenta_desde_que_llega() = runTest {
        val app = App(this, pc, wifi = emptyList()).open().off()
        assertEquals(WakeBlock.NO_HELPER, app.view!!.wakeBlock)
        app.introduced(watcher)
        assertEquals("nadie emparejó nada: no hay nada que celebrar", Pairing.Idle, app.repository.pairing.value)
        assertEquals("se le pregunta ya", 1, app.probes(WATCHER))
        assertEquals(WakeBlock.HELPER_UNKNOWN, app.view!!.wakeBlock)
        app.helper()
        assertEquals(mapOf(WATCHER to Helper.ONLINE), app.view!!.helpers)
        assertTrue(app.view!!.canWake)
        app.on(CoreEvent.PeerGone(WATCHER, via = PC))
        assertEquals("el PC ya no lo conoce", WakeBlock.NO_HELPER, app.view!!.wakeBlock)
        assertEquals(listOf(pc), app.peers.value)
    }

    @Test
    fun se_pregunta_al_ayudante_aunque_la_nube_diga_que_esta() = runTest {
        val app = App(this, pc, watcher, wifi = emptyList()).open().off().on(cloud(member(WATCHER, DeviceKind.WATCHER, true)))
        assertTrue("no hace falta esperar para ofrecerlo", app.view!!.canWake)
        assertEquals(1, app.probes(WATCHER))
        app.wait(2500).noHelper()
        assertEquals("una pregunta perdida se repite enseguida", 2, app.probes(WATCHER))
        assertTrue(app.view!!.canWake)
        app.wait(2500).noHelper()
        assertEquals("la nube aún no se enteró de que se quedó sin corriente", WakeBlock.HELPER_OFFLINE, app.view!!.wakeBlock)
        app.wait(Repository.HELPERS_EVERY_MS)
        assertEquals("se sigue preguntando, sin prisa", 3, app.probes(WATCHER))
        assertTrue(app.helper().view!!.canWake)
        assertEquals(WakeBlock.HELPER_UNABLE, app.helper(ready = false).view!!.wakeBlock)
        app.close().wait(60_000)
        assertEquals("sin mirar no se gasta batería", 3, app.probes(WATCHER))
    }

    @Test
    fun el_ayudante_tambien_sirve_sin_nube() = runTest {
        val app = App(this, pc, watcher, wifi = listOf(OTRO)).open().off()
        // En casa sin internet: el ayudante contesta por la red local.
        app.on(CoreEvent.Presence(WATCHER, Reachability.LOCAL, STATE.copy(kind = DeviceKind.WATCHER)))
        app.wait(3000).no()
        assertEquals(mapOf(WATCHER to Helper.ONLINE), app.view!!.helpers)
        app.repository.wake()
        runCurrent()
        assertEquals(listOf(CoreCommand.Wake(WATCHER, PC, pc.macs)), app.wakes())
    }

    @Test
    fun lo_que_contesto_el_ayudante_hace_rato_se_comprueba_otra_vez() = runTest {
        val app = App(this, pc, watcher, wifi = emptyList()).open().off().helper().close()
        app.wait(3_600_000).open()
        assertEquals("pudo quedarse sin corriente", WakeBlock.HELPER_UNKNOWN, app.view!!.wakeBlock)
        assertTrue(app.helper().view!!.canWake)
    }

    @Test
    fun si_este_celular_no_llega_a_la_nube_no_se_culpa_a_la_casa() = runTest {
        fun quiet(vararg said: CoreEvent) = App(this, pc, watcher).open().apply { said.forEach(::on) }.noHelper().noHelper()
            .wait(2000).no().wait(800).wait(2000).no().status
        assertEquals(PcStatus.Silent(Silence.UNKNOWN), quiet())
        assertEquals(PcStatus.Silent(Silence.HOUSE_SILENT), quiet(cloud(member(WATCHER, DeviceKind.WATCHER, true))))
    }

    @Test
    fun el_ayudante_de_otro_pc_no_cuenta() = runTest {
        val laptop = pc.copy(id = "l".repeat(26), name = "Portátil")
        val app = App(this, laptop, pc, watcher.copy(via = laptop.id), wifi = emptyList()).open().off()
        app.on(cloud(member(WATCHER, DeviceKind.WATCHER, true)))
        assertEquals(WakeBlock.NO_HELPER, app.view!!.wakeBlock)
        app.wait(2000).no().wait(800).wait(2000).no()
        app.repository.select(laptop.id)
        app.on(CoreEvent.Farewell(laptop.id, FarewellReason.SHUTDOWN))
        assertTrue(app.view!!.canWake)
    }

    // --- Dónde está este celular ---

    @Test
    fun reconoce_el_wifi_de_casa_y_el_que_no_lo_es() = runTest {
        val app = App(this, pc).open()
        assertTrue("aún no lo ha visto en ninguna red: vale cualquiera", app.off().view!!.canWake)
        app.wait(10_000).yes().join(OTRO).off()
        assertEquals(WakeBlock.NO_HELPER, app.view!!.wakeBlock)
        assertTrue(app.view!!.strangeNetwork)
        app.join(null)
        assertFalse("con datos móviles no hay ninguna red que reconocer", app.view!!.strangeNetwork)
        assertTrue(app.join(CASA).view!!.canWake)

        // Y lo recuerda aunque la app se cierre.
        val again = App(this, pc, wifi = listOf(OTRO)).open()
        assertEquals(WakeBlock.NO_HELPER, again.view!!.wakeBlock)
        // Cambió de router y el PC está apagado: solo lo sabe el usuario.
        again.repository.atHome()
        runCurrent()
        assertTrue(again.view!!.canWake && !again.view!!.strangeNetwork)
        runCurrent()
        assertTrue(App(this, pc, wifi = listOf(OTRO)).open().view!!.canWake)
        assertTrue("la de antes sigue valiendo", App(this, pc).open().view!!.canWake)
    }

    @Test
    fun una_red_igual_a_la_de_casa_no_engana_si_el_pc_contesta_por_internet() = runTest {
        val app = App(this, pc).open().yes()
        app.join(CASA).yes(near = false)
        assertTrue("también en casa puede adelantarse la nube", app.off().view!!.canWake)
        app.wait(10_000).yes(near = false).yes(near = false).off()
        assertEquals("está encendido y lejos: esta casa es otra", WakeBlock.NO_HELPER, app.view!!.wakeBlock)
        assertTrue("al cambiar de red se vuelve a empezar", app.join(CASA).view!!.canWake)
        app.wait(10_000).yes(near = false).yes(near = false).yes()
        assertTrue(app.off().view!!.canWake)

        val session = App(this, pc).open().yes().on(CoreEvent.Connected(PC, PathInfo(PathKind.DIRECT, "1.2.3.4:5"))).off()
        assertFalse("una sesión ya eligió el mejor camino", session.view!!.canWake)
    }

    // --- Encender ---

    @Test
    fun despertar_por_la_red_local_hasta_que_responde() = runTest {
        val app = App(this, pc).open().off()
        assertTrue(app.view!!.canWake)
        app.repository.wake()
        runCurrent()
        val wake = app.view!!.wake!!
        assertEquals(WakeStep(BOOT + currentTime, Repository.FIRST_WAKE_MS, sent = true, helped = false), wake)
        assertTrue(app.packets.isNotEmpty())
        repeat(20) { app.wait(1500).wait(500).no() }
        assertTrue(app.status is PcStatus.Starting)
        assertFalse("nadie sabe todavía si se deja", app.view!!.proven)
        app.wait(1500).yes()
        assertEquals(PcStatus.On(near = true), app.status)
        assertNull(app.view!!.wake)
        assertTrue(app.view!!.proven)
        app.wait(1000)
        // La próxima vez ya sabe lo que suele tardar, y que se puede.
        val next = App(this, pc).open().off()
        assertTrue(next.view!!.proven)
        next.repository.wake()
        runCurrent()
        assertEquals(41_500L, next.view!!.wake!!.usualMs)
    }

    /** Apagado del todo es más difícil: ahí mandan el BIOS y el controlador de la tarjeta. */
    @Test
    fun despertarlo_de_una_suspension_no_prueba_que_se_encienda() = runTest {
        fun woken(reason: FarewellReason, after: Long) = App(this, pc.copy(id = "$reason$after")).run {
            val id = view!!.peer.id
            open().on(CoreEvent.Farewell(id, reason)).wait(40_000)
            repository.wake()
            wait(after).on(CoreEvent.Presence(id, Reachability.LOCAL, STATE))
            view!!.proven
        }
        assertFalse(woken(FarewellReason.SUSPEND, after = 20_000))
        assertFalse("ningún PC arranca tan pronto: ya estaba encendido", woken(FarewellReason.SHUTDOWN, after = 5_000))
        assertTrue(woken(FarewellReason.SHUTDOWN, after = 20_000))
    }

    @Test
    fun en_casa_lo_intenta_a_la_vez_por_el_wifi_y_por_el_ayudante() = runTest {
        val app = App(this, pc, watcher).open().yes().wait(10_000).off()
        app.repository.wake()
        runCurrent()
        assertEquals("aunque no se sepa si está", listOf(CoreCommand.Wake(WATCHER, PC, pc.macs)), app.wakes())
        assertTrue(app.packets.isNotEmpty() && app.view!!.wake!!.sent)
        app.on(CoreEvent.WakeResult(WATCHER, sent = false)).noHelper().noHelper()
        app.wait(Repository.HELPERS_LIMIT_MS)
        assertTrue("que el ayudante no pueda da igual: ya salió de aquí", app.status is PcStatus.Starting)
    }

    @Test
    fun despertar_por_un_ayudante_desde_fuera() = runTest {
        // Con el Wi-Fi de otro sitio: ahí la señal no serviría de nada.
        App(this, pc).open().yes().close()
        val app = App(this, pc, watcher, wifi = listOf(OTRO)).open().off().helper()
        app.repository.wake()
        app.wait(1000)
        assertEquals(listOf(CoreCommand.Wake(WATCHER, PC, pc.macs)), app.wakes())
        assertTrue(app.packets.isEmpty())
        assertFalse(app.view!!.wake!!.helped)
        app.on(CoreEvent.WakeResult(WATCHER, sent = true))
        assertTrue(app.view!!.wake!!.helped)
        assertFalse(app.view!!.wake!!.sent)
        // Tras fallar, el segundo intento empieza de cero.
        repeat(80) { app.wait(1500).wait(500).no() }
        assertEquals(WakeFailure.NO_ANSWER, app.view!!.wakeFailure)
        assertFalse("la señal salió en casa, seguro", app.view!!.wakeDoubtful)
        app.repository.wake()
        runCurrent()
        assertFalse(app.view!!.wake!!.helped)
    }

    @Test
    fun si_el_ayudante_no_puede_se_dice_enseguida() = runTest {
        val app = App(this, pc, watcher, wifi = emptyList()).open().off().helper()
        app.repository.wake()
        app.wait(1000)
        assertTrue(app.status is PcStatus.Starting)
        app.on(CoreEvent.WakeResult(WATCHER, sent = false))
        assertEquals(WakeFailure.UNSENT, app.view!!.wakeFailure)
        assertTrue(app.status is PcStatus.Off)

        app.repository.wake()
        app.wait(Repository.HELPERS_LIMIT_MS - 100)
        assertTrue("puede tardar un poco en contestar", app.status is PcStatus.Starting)
        app.wait(200)
        assertEquals("y si no contesta, tampoco se espera un minuto", WakeFailure.UNSENT, app.view!!.wakeFailure)
    }

    /** Muchas casas tienen los mismos números: que la red sea conocida no asegura que sea la suya. */
    @Test
    fun si_no_desperto_puede_ser_que_no_este_en_casa() = runTest {
        val app = App(this, pc).open().yes().wait(10_000).off()
        app.repository.wake()
        repeat(80) { app.wait(1500).wait(500).no() }
        assertEquals(WakeFailure.NO_ANSWER, app.view!!.wakeFailure)
        assertTrue(app.view!!.wakeDoubtful)
    }

    /** Pulsar «Despertar» justo después de apagarlo: mientras Windows se cierra, la tarjeta no escucha. */
    @Test
    fun insiste_por_si_el_pc_aun_se_estaba_apagando() = runTest {
        val app = App(this, pc, watcher).open().yes().wait(10_000).off().helper()
        val start = currentTime
        app.repository.wake()
        repeat(50) { app.wait(1500).wait(500).no() }
        assertEquals(3, app.wakes().size)
        assertTrue("al minuto sigue saliendo", app.packets.any { it - start in 60_000..75_000 })
        app.repository.wake()
        app.wait(20_000).yes().wait(1000)
        val sent = app.packets.size
        app.wait(120_000)
        assertEquals("ya contestó: no hay nada que despertar", sent, app.packets.size)
        assertEquals(4, app.wakes().size)
    }

    /** Slipcast sigue contestando en el PC hasta que Windows termina de cerrarse. */
    @Test
    fun insiste_aunque_el_pc_conteste_mientras_se_apaga() = runTest {
        val app = App(this, pc).open().yes().on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN)).wait(3000)
        app.repository.wake()
        runCurrent()
        val start = currentTime
        repeat(8) { app.wait(2000).yes() }
        assertTrue("todavía no se apagó: no puede haber despertado", app.status is PcStatus.Starting)
        repeat(20) { app.wait(1500).wait(500).no() }
        assertTrue("la segunda tanda ya le llega apagado", app.packets.any { it - start >= 30_000 })
        app.yes()
        assertEquals(PcStatus.On(near = true), app.status)
        assertEquals(currentTime - start, app.notes.value.wakeMs)
    }

    @Test
    fun un_corte_de_red_a_mitad_de_la_espera_no_la_deja_a_medias() = runTest {
        val app = App(this, pc).open().off().wait(40_000)
        app.repository.wake()
        runCurrent()
        val start = currentTime
        app.wait(27_000)
        app.networks.clear()
        app.repository.network(online = false, local = emptyList())
        app.wait(5000)
        assertEquals(PcStatus.Silent(Silence.PHONE_OFFLINE), app.status)
        app.join(CASA).wait(40_000)
        assertTrue(app.status is PcStatus.Starting)
        assertTrue("la última tanda sale igual", app.packets.any { it - start >= 60_000 })
    }

    /** Con el cable suelto un rato, el PC cuenta la del Wi-Fi, que apagado no lo despierta. */
    @Test
    fun recuerda_tambien_la_tarjeta_que_el_pc_usaba_antes() = runTest {
        val wifi: Mac = listOf(2, 2, 2, 2, 2, 2)
        fun App.tells(mac: Mac) = on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(macs = listOf(mac))))
        // Al abrir una sesión, el PC también cuenta la que usa en ese momento.
        val app = App(this, pc.copy(macs = listOf(wifi)), watcher).open().tells(CABLE).wait(5000).tells(wifi).off()
        app.repository.wake()
        runCurrent()
        assertEquals(listOf(wifi, CABLE), app.wakes().single().macs)
    }

    @Test
    fun la_direccion_fisica_la_cuenta_el_pc_al_contestar() = runTest {
        val app = App(this, pc.copy(macs = emptyList())).open()
        assertEquals(WakeBlock.NO_ADDRESS, app.view!!.wakeBlock)
        app.on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(macs = listOf(CABLE)))).wait(10_000).off()
        assertTrue(app.view!!.canWake)
        val again = App(this, pc.copy(macs = emptyList()), watcher).open()
        assertTrue("y se recuerda", again.view!!.canWake)
        again.repository.wake()
        runCurrent()
        assertEquals(listOf(CABLE), again.wakes().single().macs)
        // Si cambió de tarjeta, la última va primero y la otra por si acaso.
        val both = App(this, pc, watcher).open()
        both.repository.wake()
        runCurrent()
        assertEquals(listOf(CABLE) + pc.macs, both.wakes().single().macs)
    }

    @Test
    fun recuerda_si_su_windows_no_se_deja_encender() = runTest {
        val app = App(this, pc).open().yes()
        assertTrue(app.view!!.wakeReady)
        app.on(CoreEvent.Presence(PC, Reachability.LOCAL, STATE.copy(wakeReady = false))).wait(10_000).off()
        assertFalse(app.view!!.wakeReady)
        assertFalse(App(this, pc).open().view!!.wakeReady)
    }

    @Test
    fun un_ayudante_sin_presentar_no_sirve_para_encender() = runTest {
        val app = App(this, pc, wifi = emptyList()).open().on(cloud(member(WATCHER, DeviceKind.WATCHER, true)))
        assertFalse(app.view!!.canWake)
        app.wait(2000).no().wait(800).wait(2000).no()
        assertEquals("pero sí dice algo de la casa", PcStatus.Silent(Silence.HOUSE_ALIVE), app.status)
    }

    @Test
    fun si_la_senal_no_sale_no_se_hace_esperar() = runTest {
        val app = App(this, pc).open().off()
        app.networks.clear()
        app.repository.wake()
        app.wait(10)
        assertEquals(WakeFailure.UNSENT, app.view!!.wakeFailure)
        assertTrue(app.status is PcStatus.Off)
    }

    // --- Elegir y olvidar ---

    @Test
    fun con_dos_pc_manda_el_elegido() = runTest {
        val laptop = pc.copy(id = "l".repeat(26), name = "Portátil")
        val app = App(this, pc, laptop).open()
        assertEquals("el último emparejado", laptop.id, app.view!!.peer.id)
        app.on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN))
        assertEquals(PcStatus.Searching, app.status)
        app.repository.select(PC)
        app.wait(10)
        assertEquals(PC, app.view!!.peer.id)
        assertEquals("se enteró aunque no lo estuviera mostrando", PcStatus.Off(WALL), app.status)
        assertEquals(CoreCommand.Probe(PC), app.core.sent.last())
        app.wait(40_000).yes().repository.select(PC)
        runCurrent()
        assertEquals("elegir el mismo no hace dudar de él", PcStatus.On(near = true), app.status)
        assertEquals("y lo recuerda", PC, App(this, pc, laptop).view!!.peer.id)
    }

    @Test
    fun al_elegir_otro_pc_se_aprovecha_lo_que_ya_se_sabia_de_la_casa() = runTest {
        val laptop = pc.copy(id = "l".repeat(26), name = "Portátil")
        val app = App(this, pc, laptop).open()
        app.on(cloud(member(PHONE, DeviceKind.PHONE, true), member(PC, DeviceKind.PC, false, WALL - 3_600_000, FarewellReason.SHUTDOWN), member(WATCHER, DeviceKind.WATCHER, true)))
        app.wait(600_000)
        app.repository.select(PC)
        app.wait(10)
        assertEquals("la hora es la de entonces, no la de ahora", PcStatus.Off(WALL - 3_600_000), app.status)
        app.repository.network(online = false, local = emptyList())
        app.wait(3000)
        app.repository.select(laptop.id)
        app.wait(3000)
        assertEquals("sigue sin red", PcStatus.Silent(Silence.PHONE_OFFLINE), app.status)
        app.repository.network(online = true, local = listOf(CASA))
        app.wait(2000).no().wait(800).wait(2000)
        app.on(CoreEvent.Presence(laptop.id, Reachability.NONE)).wait(3000).on(CoreEvent.Presence(laptop.id, Reachability.NONE))
        assertEquals(PcStatus.Silent(Silence.HOUSE_ALIVE), app.status)
    }

    @Test
    fun olvidar_y_ser_olvidado() = runTest {
        val app = App(this, pc).open().yes()
        app.repository.forget(PC)
        runCurrent()
        assertEquals(CoreCommand.Forget(PC), app.core.sent.last())
        assertNull(app.view)
        val other = App(this, pc).open().on(CoreEvent.PeerGone(PC))
        assertNull(other.view)
        assertEquals(emptyList<Peer>(), other.peers.value)
        assertNotNull("no se despide de quien ya no lo conoce", other.core.sent.none { it is CoreCommand.Forget }.takeIf { it })
    }

    @Test
    fun al_olvidar_un_pc_no_queda_nada_suyo() = runTest {
        val laptop = pc.copy(id = "l".repeat(26), name = "Portátil")
        val app = App(this, laptop, pc, watcher, watcher.copy(via = laptop.id)).open().yes().off()
        app.on(CoreEvent.Farewell(WATCHER, FarewellReason.SHUTDOWN))
        app.repository.forget(PC)
        runCurrent()
        assertEquals(listOf(laptop, watcher.copy(via = laptop.id)), app.peers.value)
        assertEquals(laptop.id, app.view!!.peer.id)
        assertEquals(Notes(pc = laptop.id), app.notes.value)
    }
}
