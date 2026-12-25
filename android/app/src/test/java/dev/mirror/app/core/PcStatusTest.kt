package dev.mirror.app.core

import dev.mirror.app.core.PcNews.Farewell
import dev.mirror.app.core.PcNews.House
import dev.mirror.app.core.PcNews.Look
import dev.mirror.app.core.PcNews.Ordered
import dev.mirror.app.core.PcNews.PhoneNetwork
import dev.mirror.app.core.PcNews.Probed
import dev.mirror.app.core.PcNews.Retry
import dev.mirror.app.core.PcNews.SessionBroken
import dev.mirror.app.core.PcNews.SessionOver
import dev.mirror.app.core.PcNews.SessionUp
import dev.mirror.app.core.PcNews.Tick
import dev.mirror.app.core.PcNews.WakeSent
import dev.mirror.app.core.PcStatus.Off
import dev.mirror.app.core.PcStatus.On
import dev.mirror.app.core.PcStatus.OtherVersion
import dev.mirror.app.core.PcStatus.Restarting
import dev.mirror.app.core.PcStatus.Searching
import dev.mirror.app.core.PcStatus.Silent
import dev.mirror.app.core.PcStatus.Starting
import dev.mirror.app.core.PcStatus.Suspended
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PcStatusTest {
    /** Un celular con la app abierta. El tiempo avanza de plazo en plazo, como en la app. */
    private class Scene(var memory: PcMemory = PcMemory()) {
        var mono = 50_000L
        val seen = mutableListOf<PcStatus>()

        val now get() = Now(mono, WALL + mono)
        val shown get() = memory.shown

        fun news(vararg news: PcNews) = apply {
            for (one in news) {
                memory = memory.next(one, now)
                if (seen.lastOrNull() != shown) seen += shown
            }
        }

        fun wait(ms: Long) = apply {
            val end = mono + ms
            while (true) {
                val at = memory.deadline(mono) ?: break
                if (at > end) break
                assertTrue("un plazo ya vencido no avanza", at > mono)
                mono = at
                news(Tick)
            }
            mono = end
        }

        fun yes(near: Boolean = true, state: HostState? = STATE) =
            news(Probed(if (near) Reachability.LOCAL else Reachability.CLOUD, state))

        fun no() = news(Probed(Reachability.NONE))

        /** Preguntas sin respuesta, cada una con lo que tarda en darse por perdida. */
        fun silence(times: Int) = apply { repeat(times) { wait(2500).no() } }
    }

    private fun open() = Scene().news(PhoneNetwork(true), Look)
    private fun onAtHome() = open().yes().also { assertEquals(AT_HOME, it.shown) }

    // --- Encendido ---

    @Test
    fun una_respuesta_basta_para_decir_que_esta_encendido() {
        val scene = open()
        assertEquals(Searching, scene.shown)
        assertEquals(AT_HOME, scene.yes().shown)
        assertEquals(Link.HOME, scene.memory.link)
        assertEquals(On(near = false), scene.yes(near = false).shown)
        assertEquals(Link.DIRECT, scene.memory.link)
    }

    @Test
    fun cuenta_lo_que_el_pc_dice_de_si_mismo() {
        assertEquals(On(near = true, locked = true), open().yes(state = STATE.copy(locked = true)).shown)
        assertEquals(On(near = true, userSession = false), open().yes(state = STATE.copy(userSession = false)).shown)
        assertEquals(On(near = true, busy = true), open().yes(state = STATE.copy(busy = true)).shown)
        // Si una respuesta no trae detalles, valen los últimos.
        assertEquals(On(near = true, locked = true), open().yes(state = STATE.copy(locked = true)).yes(state = null).shown)
    }

    @Test
    fun una_pregunta_perdida_no_cambia_nada() {
        val scene = onAtHome()
        repeat(20) { scene.wait(5000).no().wait(900).yes() }
        scene.wait(9000).no().wait(5000)
        assertEquals("ni aunque la siguiente tarde", listOf(Searching, AT_HOME), scene.seen)
    }

    @Test
    fun dos_seguidas_sin_respuesta_si() {
        val scene = onAtHome().wait(5000).no()
        assertEquals(AT_HOME, scene.shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(2500).no().shown)
        assertEquals("sin pasar por nada intermedio", listOf(Searching, AT_HOME, Silent(Silence.UNKNOWN)), scene.seen)
        assertEquals(Link.NONE, scene.memory.link)
    }

    @Test
    fun respuestas_negativas_inmediatas_no_adelantan_la_conclusion() {
        // El núcleo puede contestar "nadie" al instante si la red acaba de cambiar.
        val scene = open().no().no().no()
        assertEquals(Searching, scene.shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(3000).shown)
    }

    @Test
    fun dos_negativas_justo_despues_de_una_respuesta_no_bastan() {
        val scene = onAtHome().wait(20_000).yes().wait(200).no().wait(200).no()
        assertEquals(AT_HOME, scene.shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(3000).shown)
    }

    // --- Versiones distintas ---

    @Test
    fun si_contesta_con_otra_version_no_se_cuenta_como_apagado() {
        val scene = open()
        repeat(5) { scene.news(PcNews.OtherVersion(Outdated.OTHER)).wait(3000) }
        assertEquals(listOf(Searching, OtherVersion(Outdated.OTHER)), scene.seen)
        assertFalse("está encendido", scene.shown.wakeable)
        assertEquals("si luego calla, ya no está", Silent(Silence.UNKNOWN), scene.silence(2).shown)
    }

    @Test
    fun al_actualizarlo_vuelve_a_estar_encendido() {
        val scene = open().news(PcNews.OtherVersion(Outdated.THIS))
        assertEquals(OtherVersion(Outdated.THIS), scene.shown)
        assertEquals(AT_HOME, scene.wait(3000).yes().shown)
        assertEquals("y al revés también", OtherVersion(Outdated.OTHER), scene.wait(5000).news(PcNews.OtherVersion(Outdated.OTHER)).shown)
    }

    // --- Al abrir y al volver ---

    @Test
    fun al_volver_enseguida_no_parpadea() {
        val scene = onAtHome().wait(1000).wait(4000).news(Look).wait(300).yes().wait(8000).yes()
        assertEquals(listOf(Searching, AT_HOME), scene.seen)
    }

    @Test
    fun al_volver_mucho_despues_espera_un_poco_antes_de_dudar() {
        val scene = onAtHome().wait(3_600_000)
        assertEquals("la respuesta suele llegar antes", AT_HOME, scene.news(Look).wait(300).shown)
        assertEquals(Searching, scene.wait(300).shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.silence(2).shown)
        // Otra vez, ahora con el PC encendido.
        assertEquals(AT_HOME, scene.wait(60_000).news(Look).wait(1000).yes().shown)
    }

    @Test
    fun reintentar_se_nota_al_instante() {
        val scene = open().silence(2)
        assertEquals(Silent(Silence.UNKNOWN), scene.shown)
        assertEquals(Searching, scene.news(Retry).shown)
        assertEquals(Link.SEARCHING, scene.memory.link)
        assertEquals(Searching, scene.wait(1000).no().shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(2500).no().shown)
    }

    @Test
    fun reintentar_no_borra_lo_que_se_sabe() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN))
        val off = scene.shown
        assertEquals(off, scene.wait(20_000).no().news(Retry).shown)
    }

    // --- Despedidas ---

    @Test
    fun la_despedida_se_cree_al_momento() {
        for ((reason, status) in listOf<Pair<FarewellReason, (Long) -> PcStatus>>(
            FarewellReason.SHUTDOWN to { Off(it) },
            FarewellReason.SUSPEND to { Suspended(it) },
            FarewellReason.RESTART to { Restarting },
        )) {
            val scene = onAtHome().wait(1000)
            assertEquals(status(scene.now.wall), scene.news(Farewell(reason)).shown)
        }
    }

    @Test
    fun una_respuesta_rezagada_no_resucita_al_pc() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN))
        val off = scene.shown
        scene.wait(200).yes().wait(1500).yes()
        assertEquals(off, scene.shown)
        assertEquals("si contesta más tarde, es que volvió", AT_HOME, scene.wait(40_000).yes().shown)
        // Y la despedida anterior ya no cuenta.
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(5000).no().wait(2500).no().shown)
    }

    /**
     * El PC se despide antes de pedirle a Windows que se apague, y Slipcast sigue contestando hasta que se
     * cierra la sesión: en este PC, 6 s lo normal y hasta 20 (62 apagados del registro de eventos).
     */
    @Test
    fun mientras_windows_se_cierra_no_vuelve_a_parecer_encendido() {
        for (reason in listOf(FarewellReason.SHUTDOWN, FarewellReason.RESTART)) {
            val scene = onAtHome().news(Farewell(reason))
            val gone = scene.shown
            repeat(7) { scene.wait(3000).yes() }
            assertEquals("$reason", listOf(Searching, AT_HOME, gone), scene.seen)
        }
        // Un programa con algo sin guardar puede impedirlo, y entonces hay que decirlo.
        assertEquals(AT_HOME, onAtHome().news(Farewell(FarewellReason.SHUTDOWN)).wait(40_000).yes().shown)
    }

    @Test
    fun reiniciar_tiene_un_limite() {
        val scene = onAtHome().news(Farewell(FarewellReason.RESTART))
        assertEquals(Restarting, scene.silence(100).shown)
        assertEquals(Link.SEARCHING, scene.memory.link)
        assertEquals(Silent(Silence.RESTART_STUCK), scene.silence(40).shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(3_600_000).no().shown)
        assertEquals(AT_HOME, scene.yes().shown)
    }

    @Test
    fun un_reinicio_normal_no_pasa_por_estados_raros() {
        val scene = onAtHome().wait(1000).news(Farewell(FarewellReason.RESTART)).silence(18).yes()
        assertEquals(listOf(Searching, AT_HOME, Restarting, AT_HOME), scene.seen)
    }

    @Test
    fun actualizar_mirror_en_el_pc_no_asusta() {
        val quick = onAtHome().news(Farewell(FarewellReason.SERVICE_STOP)).silence(3)
        assertEquals(Searching, quick.shown)
        assertEquals(AT_HOME, quick.yes().shown)
        val closed = onAtHome().news(Farewell(FarewellReason.SERVICE_STOP)).silence(10)
        assertEquals(Silent(Silence.MIRROR_CLOSED), closed.shown)
    }

    @Test
    fun recuerda_la_despedida_entre_aperturas() {
        val scene = Scene(PcMemory(farewell = PcMemory.Goodbye(FarewellReason.SHUTDOWN, at = -1, since = 1234)))
        scene.news(PhoneNetwork(true), Look)
        assertEquals("se sabe desde el primer cuadro", Off(1234), scene.shown)
        assertEquals("pero se está comprobando", Link.SEARCHING, scene.memory.link)
        assertEquals(Off(1234), scene.wait(2500).no().shown)
        assertEquals(Link.NONE, scene.memory.link)
        assertEquals(AT_HOME, scene.wait(4000).yes().shown)
        assertNull(scene.memory.farewell)
    }

    // --- Punto de encuentro ---

    @Test
    fun la_despedida_vieja_de_la_nube_no_contradice_a_una_respuesta() {
        // El PC responde por la red local, pero todavía no llegó a la nube desde que arrancó.
        val scene = onAtHome().wait(200).news(Farewell(FarewellReason.SHUTDOWN, ageMs = 8 * HOUR))
        assertEquals(AT_HOME, scene.shown)
        // Ni aunque la nube la repita cada vez que cambia otro equipo.
        scene.wait(3000).news(Farewell(FarewellReason.SHUTDOWN, ageMs = 8 * HOUR + 3000))
        assertEquals(listOf(Searching, AT_HOME), scene.seen)
    }

    @Test
    fun la_despedida_de_la_nube_explica_el_silencio() {
        val scene = open().wait(300).news(Farewell(FarewellReason.SHUTDOWN, ageMs = HOUR))
        val since = scene.now.wall - HOUR
        assertEquals(Off(since), scene.shown)
        // La misma, recalculada con unos segundos de diferencia, no mueve la hora que se muestra.
        scene.wait(10_000).news(Farewell(FarewellReason.SHUTDOWN, ageMs = HOUR - 9000))
        assertEquals(Off(since), scene.shown)
        assertEquals(AT_HOME, scene.yes().shown)
    }

    @Test
    fun la_nube_puede_recordar_una_despedida_anterior_a_la_ultima() {
        // Se apagó sin internet: solo lo supo este celular, por la red local.
        val told = PcMemory.Goodbye(FarewellReason.SHUTDOWN, at = -1, since = WALL)
        val scene = Scene(PcMemory(farewell = told)).news(PhoneNetwork(true), Look)
        assertEquals(Off(WALL), scene.news(Farewell(FarewellReason.SUSPEND, ageMs = 5 * HOUR)).shown)
        // Al revés sí manda la nube: es posterior.
        scene.mono += HOUR
        assertEquals(Suspended(scene.now.wall - 1000), scene.news(Farewell(FarewellReason.SUSPEND, ageMs = 1000)).shown)
    }

    @Test
    fun el_ayudante_matiza_el_silencio() {
        fun silent(helper: Helper) = open().news(House(helper)).silence(2).shown
        assertEquals(Silent(Silence.HOUSE_ALIVE), silent(Helper.ONLINE))
        assertEquals("contesta, así que hay corriente e internet", Silent(Silence.HOUSE_ALIVE), silent(Helper.UNABLE))
        assertEquals(Silent(Silence.HOUSE_SILENT), silent(Helper.OFFLINE))
        assertEquals(Silent(Silence.UNKNOWN), silent(Helper.UNKNOWN))
        assertEquals(Silent(Silence.UNKNOWN), silent(Helper.NONE))
    }

    @Test
    fun el_matiz_cambia_si_el_ayudante_cae_despues() {
        val scene = open().news(House(Helper.ONLINE)).silence(2)
        assertEquals(Silent(Silence.HOUSE_SILENT), scene.news(House(Helper.OFFLINE)).shown)
    }

    @Test
    fun solo_se_ofrece_encender_lo_que_puede_estar_apagado() {
        for (status in listOf(Off(1), Suspended(1), Silent(Silence.UNKNOWN), Silent(Silence.HOUSE_ALIVE), Silent(Silence.HOUSE_SILENT))) {
            assertTrue("$status", status.wakeable)
        }
        val others = listOf(Silence.PHONE_OFFLINE, Silence.MIRROR_CLOSED, Silence.RESTART_STUCK).map(::Silent)
        for (status in others + listOf(Searching, AT_HOME, Restarting, Starting(1))) assertFalse("$status", status.wakeable)
    }

    // --- Lo que se sabe de un ayudante ---

    @Test
    fun del_ayudante_vale_mas_lo_que_contesta_que_lo_que_dice_la_nube() {
        val none = HelperMemory()
        assertEquals(Helper.UNKNOWN, none.status)
        assertEquals(Helper.ONLINE, none.listed(true).status)
        assertEquals(Helper.OFFLINE, none.listed(false).status)
        assertEquals("está en casa aunque se quedara sin internet", Helper.ONLINE, none.listed(false).answered(STATE).status)
        assertEquals(Helper.UNABLE, none.listed(true).answered(STATE.copy(wakeReady = false)).status)
        assertEquals("se quedó sin corriente y la nube aún no lo notó", Helper.OFFLINE, none.listed(true).missed().missed().status)
    }

    @Test
    fun una_pregunta_perdida_no_descarta_a_un_ayudante() {
        val ready = HelperMemory().listed(true).answered(STATE)
        assertFalse(ready.doubtful)
        val doubt = ready.missed()
        assertTrue("hay que confirmarlo", doubt.doubtful)
        assertEquals(Helper.ONLINE, doubt.status)
        assertEquals(Helper.OFFLINE, doubt.missed().status)
        assertFalse(doubt.missed().doubtful)
        assertEquals(Helper.ONLINE, doubt.answered(STATE).missed().status)
    }

    @Test
    fun un_ayudante_que_vuelve_a_la_nube_vuelve_a_contar() {
        val gone = HelperMemory().listed(true).missed().missed()
        assertEquals("sigue en la lista, pero no contesta", Helper.OFFLINE, gone.listed(true).status)
        assertEquals(Helper.ONLINE, gone.listed(false).listed(true).status)
        assertEquals("lo de hace una hora hay que comprobarlo", Helper.UNKNOWN, HelperMemory().answered(STATE).doubted().status)
    }

    // --- La red de este celular ---

    @Test
    fun sin_red_en_el_celular_no_se_culpa_al_pc() {
        val scene = onAtHome().news(PhoneNetwork(false))
        assertEquals("un cambio de Wi-Fi a datos no asusta", AT_HOME, scene.wait(1000).shown)
        assertEquals(Silent(Silence.PHONE_OFFLINE), scene.wait(1500).shown)
        assertEquals(Searching, scene.news(PhoneNetwork(true)).shown)
        assertEquals(On(near = false), scene.wait(400).yes(near = false).shown)
    }

    @Test
    fun al_caer_la_red_del_celular_no_se_duda_antes_del_pc() {
        val scene = onAtHome().wait(5000).no().news(PhoneNetwork(false)).no().no().wait(3000)
        assertEquals(listOf(Searching, AT_HOME, Silent(Silence.PHONE_OFFLINE)), scene.seen)
    }

    @Test
    fun cambiar_de_red_no_arrastra_los_fallos_anteriores() {
        val scene = onAtHome().wait(5000).no().news(PhoneNetwork(false)).wait(500).news(PhoneNetwork(true))
        assertEquals(AT_HOME, scene.wait(1000).no().wait(2500).shown)
        assertEquals(On(near = false), scene.yes(near = false).shown)
        assertEquals(listOf(Searching, AT_HOME, On(near = false)), scene.seen)
    }

    @Test
    fun sin_red_no_se_olvida_que_estaba_apagado() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN))
        val off = scene.shown
        assertEquals(Silent(Silence.PHONE_OFFLINE), scene.news(PhoneNetwork(false)).wait(3000).shown)
        assertEquals(off, scene.news(PhoneNetwork(true)).shown)
    }

    // --- Sesión abierta ---

    @Test
    fun el_cable_sigue_a_la_sesion() {
        val scene = onAtHome().news(SessionUp(PathKind.LOCAL))
        assertEquals(On(near = true, busy = true), scene.shown)
        assertEquals(Link.HOME, scene.memory.link)
        assertEquals(Link.RELAY, scene.news(SessionUp(PathKind.RELAY)).memory.link)
        assertEquals(On(near = false, busy = true), scene.shown)
        scene.news(SessionBroken)
        assertEquals(Link.BROKEN, scene.memory.link)
        assertEquals("se cortó, pero nadie dice que el PC se fuera", On(near = false, busy = true), scene.wait(20_000).shown)
        assertEquals(Link.DIRECT, scene.news(SessionUp(PathKind.DIRECT)).memory.link)
        scene.news(SessionOver(DisconnectReason.LOCAL))
        assertEquals("salir no lo apaga", On(near = false), scene.shown)
    }

    @Test
    fun perder_la_sesion_cuenta_como_silencio_confirmado() {
        for (reason in listOf(DisconnectReason.LOST, DisconnectReason.UNREACHABLE)) {
            val scene = onAtHome().news(SessionUp(PathKind.LOCAL)).wait(60_000).news(SessionBroken).wait(30_000)
            assertEquals(Silent(Silence.UNKNOWN), scene.news(SessionOver(reason)).shown)
        }
    }

    @Test
    fun cerrar_una_sesion_cortada_no_prueba_que_el_pc_siga_ahi() {
        fun close(broken: Boolean): PcStatus {
            val scene = onAtHome().news(SessionUp(PathKind.LOCAL)).wait(60_000)
            if (broken) scene.news(SessionBroken)
            return scene.wait(5000).news(SessionOver(DisconnectReason.LOCAL)).no().no().shown
        }
        assertEquals(Silent(Silence.UNKNOWN), close(broken = true))
        assertEquals(AT_HOME, close(broken = false))
    }

    @Test
    fun apagar_en_plena_sesion_dice_apagado() {
        val scene = onAtHome().news(SessionUp(PathKind.LOCAL)).wait(60_000).news(Farewell(FarewellReason.SHUTDOWN))
        val off = scene.shown
        assertTrue(off is Off)
        assertEquals("acaba de decirlo: no hay nada que comprobar", Link.NONE, scene.memory.link)
        assertEquals(off, scene.news(SessionOver(DisconnectReason.REMOTE)).shown)
        assertEquals(Link.NONE, scene.wait(3000).no().memory.link)
        assertEquals(listOf(Searching, AT_HOME, On(near = true, busy = true), off), scene.seen)
    }

    // --- Órdenes de energía dadas desde aquí ---

    @Test
    fun lo_que_se_pidio_explica_el_silencio_aunque_no_llegue_la_despedida() {
        val scene = onAtHome().news(Ordered(PowerAction.SHUTDOWN))
        assertEquals("todavía hay una cuenta atrás en el PC", AT_HOME, scene.wait(8000).yes().shown)
        scene.wait(5000).no().wait(2500).no()
        assertTrue(scene.shown is Off)
        assertEquals(listOf(Searching, AT_HOME, scene.shown), scene.seen)

        assertEquals(Restarting, onAtHome().news(Ordered(PowerAction.RESTART)).silence(3).shown)
        assertTrue(onAtHome().news(Ordered(PowerAction.SUSPEND)).silence(3).shown is Suspended)
        assertEquals(Silent(Silence.UNKNOWN), onAtHome().news(Ordered(PowerAction.LOCK)).silence(3).shown)
    }

    @Test
    fun una_orden_cancelada_en_el_pc_se_olvida() {
        val scene = onAtHome().news(Ordered(PowerAction.SHUTDOWN))
        repeat(30) { scene.wait(5000).yes() }
        assertNull(scene.memory.order)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(5000).no().wait(2500).no().shown)
        assertNull(onAtHome().news(Ordered(PowerAction.SHUTDOWN), PcNews.OrderCancelled).memory.order)
    }

    @Test
    fun una_orden_cumplida_no_explica_el_silencio_siguiente() {
        val scene = onAtHome().news(Ordered(PowerAction.RESTART)).wait(10_000).news(Farewell(FarewellReason.RESTART))
        assertEquals(AT_HOME, scene.wait(40_000).yes().shown)
        assertEquals(Silent(Silence.UNKNOWN), scene.wait(5000).no().wait(2500).no().shown)
    }

    // --- Encender ---

    @Test
    fun despertar_a_quien_ya_contesta_no_cambia_nada() {
        assertEquals(AT_HOME, onAtHome().news(WakeSent).shown)
    }

    @Test
    fun despertar_hasta_que_responde() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN)).wait(60_000).no().news(WakeSent)
        val start = scene.mono
        assertEquals(Starting(start), scene.shown)
        assertEquals(Link.SEARCHING, scene.memory.link)
        // Repetir la orden no reinicia la cuenta.
        assertEquals(Starting(start), scene.silence(4).news(WakeSent).shown)
        assertEquals(AT_HOME, scene.silence(12).yes().shown)
        assertEquals(scene.mono - start, scene.memory.wokeInMs)
        assertNull(scene.memory.wakeFailure)
    }

    @Test
    fun si_no_despierta_vuelve_a_lo_que_se_sabia() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN))
        val off = scene.shown
        scene.wait(60_000).no().news(WakeSent).silence(50)
        assertTrue(scene.shown is Starting)
        scene.silence(12)
        assertEquals(off, scene.shown)
        assertEquals(WakeFailure.NO_ANSWER, scene.memory.wakeFailure)
        assertNull("si al final arranca, ya no falló", Scene(scene.memory).apply { mono = scene.mono + 1 }.yes().memory.wakeFailure)
        assertNull("volver a intentarlo borra el aviso", scene.news(WakeSent).memory.wakeFailure)
    }

    /** Pulsar «Despertar» nada más apagarlo: lo que contesta mientras se cierra no es que ya despertara. */
    @Test
    fun despertarlo_mientras_se_apaga_espera_a_que_arranque() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN)).wait(3000).news(WakeSent)
        val start = scene.mono
        repeat(8) { scene.wait(2000).yes() }
        assertEquals(Starting(start), scene.shown)
        assertEquals(AT_HOME, scene.silence(16).yes().shown)
        assertEquals(scene.mono - start, scene.memory.wokeInMs)
    }

    /** Si no, la próxima vez diría a los tres segundos que tarda más de lo normal. */
    @Test
    fun si_ya_estaba_encendido_no_se_aprende_cuanto_tarda() {
        val scene = open().silence(2).news(WakeSent).wait(2000).yes()
        assertEquals(AT_HOME, scene.shown)
        assertNull("ningún PC arranca en dos segundos", scene.memory.wokeInMs)
    }

    @Test
    fun el_plazo_para_despertar_no_vence_sin_haber_preguntado() {
        val scene = open().silence(2).news(WakeSent).wait(2000).wait(600_000).news(Look).wait(1000)
        assertTrue("se fue a otra app mientras arrancaba", scene.shown is Starting)
        assertEquals(AT_HOME, scene.yes().shown)
        assertNull(scene.memory.wakeFailure)
        assertNull("estuvo fuera: no se sabe cuánto tardó", scene.memory.wokeInMs)
    }

    @Test
    fun si_la_senal_no_pudo_salir_se_dice_enseguida() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN))
        val off = scene.shown
        assertEquals(off, scene.news(WakeSent).wait(100).news(PcNews.WakeUnsent).shown)
        assertEquals(WakeFailure.UNSENT, scene.memory.wakeFailure)
        assertNull("un aviso tardío no inventa un fallo", scene.wait(40_000).yes().news(PcNews.WakeUnsent).memory.wakeFailure)
    }

    @Test
    fun despertar_sin_red_dice_que_falta_red() {
        val scene = onAtHome().news(Farewell(FarewellReason.SHUTDOWN), PhoneNetwork(false)).wait(3000).news(WakeSent)
        assertEquals(Silent(Silence.PHONE_OFFLINE), scene.shown)
    }

    // --- Con qué frecuencia se pregunta ---

    @Test
    fun pregunta_mas_seguido_cuando_algo_puede_cambiar() {
        val on = onAtHome().memory.probeDelay()!!
        val doubt = onAtHome().wait(5000).no().memory.probeDelay()!!
        val waking = open().silence(2).news(WakeSent).memory.probeDelay()!!
        val searching = open().memory.probeDelay()!!
        assertTrue("confirmar una sospecha es urgente", doubt < on && doubt <= 1000)
        assertTrue(searching <= 1000 && waking <= 2000 && on in 3000..10_000)
        assertNull("la sesión ya dice si está vivo", onAtHome().news(SessionUp(PathKind.LOCAL)).memory.probeDelay())
    }

    // --- Con cualquier sucesión de noticias ---

    @Test
    fun ningun_plazo_se_salta() {
        // Avanzar de plazo en plazo debe dar lo mismo que comprobarlo a cada momento.
        repeat(400) { seed ->
            val random = Random(seed)
            var sparse = PcMemory()
            var dense = PcMemory()
            var mono = 10_000L
            repeat(40) { step ->
                val news = random.news()
                val now = Now(mono, WALL + mono)
                sparse = sparse.next(news, now)
                dense = dense.next(news, now)
                assertEquals("semilla $seed, paso $step: $news", dense, sparse)
                val end = mono + random.nextLong(1, if (random.nextInt(8) == 0) 400_000 else 4000)
                while (true) {
                    val at = sparse.deadline(mono) ?: break
                    if (at > end) break
                    mono = at
                    sparse = sparse.next(Tick, Now(mono, WALL + mono))
                }
                var t = now.mono
                while (t < end) {
                    t = minOf(end, t + 50)
                    dense = dense.next(Tick, Now(t, WALL + t))
                }
                mono = end
                assertEquals("semilla $seed tras el paso $step: $news", dense.shown, sparse.shown)
                sparse = sparse.next(Tick, Now(mono, WALL + mono))
                dense = sparse
            }
        }
    }

    @Test
    fun una_respuesta_fresca_siempre_gana() {
        repeat(300) { seed ->
            val random = Random(seed)
            val scene = Scene()
            repeat(30) { scene.news(random.news()).wait(random.nextLong(1, 5000)) }
            scene.news(PhoneNetwork(true), Look).wait(40_000).yes(near = false)
            assertTrue("semilla $seed: ${scene.memory}", scene.shown is On)
        }
    }

    private fun Random.news(): PcNews = when (nextInt(20)) {
        0, 1, 2 -> Probed(Reachability.LOCAL, STATE.copy(locked = nextBoolean()))
        3 -> Probed(Reachability.CLOUD, null)
        4, 5, 6 -> Probed(Reachability.NONE)
        7 -> Farewell(FarewellReason.entries.random(this), if (nextBoolean()) 0 else nextLong(1, 100_000))
        8 -> Look
        9 -> Look
        10 -> Retry
        11 -> SessionUp(PathKind.entries.random(this))
        12 -> SessionBroken
        13 -> SessionOver(DisconnectReason.entries.random(this))
        14 -> House(Helper.entries.random(this))
        15 -> PhoneNetwork(nextBoolean())
        16 -> Ordered(PowerAction.entries.random(this))
        17 -> WakeSent
        18 -> PcNews.OtherVersion(Outdated.entries.random(this))
        else -> Tick
    }

    private companion object {
        const val WALL = 1_798_000_000_000L
        const val HOUR = 3_600_000L
        val AT_HOME = On(near = true)
        val STATE = HostState(
            kind = DeviceKind.PC, name = "PC de la sala", appVersion = "0.1.0", userSession = true, locked = false,
            busy = false, macs = emptyList(), wakeReady = true, remoteReady = true, codecs = listOf(Codec.H264),
        )
    }
}
