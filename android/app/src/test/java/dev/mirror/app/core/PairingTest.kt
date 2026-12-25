package dev.mirror.app.core

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Unirse a un PC, con el código, de cerca o por cable. */
@OptIn(ExperimentalCoroutinesApi::class)
class PairingTest : RepositoryBench() {
    private val App.pairing get() = repository.pairing.value
    private val near = NearPc("PC de la sala", "192.168.1.10:47820")

    @Test
    fun con_el_codigo_solo_falta_aceptar_en_windows() = runTest {
        val app = App(this).open()
        assertNull(app.view)
        app.repository.pair(" SLIPCAST1:A B\n")
        assertEquals(Pairing.Joining, app.pairing)
        assertEquals(CoreCommand.AcceptInvite("SLIPCAST1:A B", cable = false), app.core.sent.single())
        app.repository.pair("SLIPCAST1:A B")
        app.on(CoreEvent.JoinConfirm)
        assertEquals(Pairing.Confirm, app.pairing)
        app.repository.pair("SLIPCAST1:A B")
        assertEquals("el código se lee varias veces por segundo", 1, app.core.sent.size)
        app.joined(pc)
        assertEquals(Pairing.Joined(pc), app.pairing)
        assertEquals(PC, app.view!!.peer.id)
        assertEquals(CoreCommand.Probe(PC), app.core.sent.last())
        app.repository.pairingSeen()
        assertEquals(Pairing.Idle, app.pairing)
    }

    @Test
    fun de_cerca_se_ensenan_las_cifras_hasta_que_se_escriben_bien() = runTest {
        val app = App(this)
        app.repository.join(near)
        assertEquals(Pairing.Joining, app.pairing)
        assertEquals(CoreCommand.JoinNear(near.addr), app.core.sent.single())
        app.on(CoreEvent.JoinDigits("048291", 3))
        assertEquals(Pairing.Digits("PC de la sala", "048291", 3), app.pairing)
        // Escribirlas no tiene prisa: mientras tanto quien vigila es el núcleo.
        app.wait(300_000)
        app.repository.pair("SLIPCAST1:AB")
        assertEquals("un código a la vista no estropea lo que ya está en marcha", 1, app.core.sent.size)
        app.on(CoreEvent.JoinDigits("048291", 2))
        assertEquals(Pairing.Digits("PC de la sala", "048291", 2), app.pairing)
        app.on(CoreEvent.JoinConfirm).wait(60_000)
        assertEquals(Pairing.Confirm, app.pairing)
        assertEquals(Pairing.Joined(pc), app.joined(pc).pairing)
    }

    @Test
    fun elegir_otro_pc_sustituye_al_anterior() = runTest {
        val app = App(this)
        app.repository.join(near)
        app.on(CoreEvent.JoinDigits("111111", 3))
        app.repository.join(NearPc("Portátil", "192.168.1.11:47820"))
        assertEquals(Pairing.Joining, app.pairing)
        app.on(CoreEvent.JoinDigits("222222", 3))
        assertEquals(Pairing.Digits("Portátil", "222222", 3), app.pairing)
    }

    @Test
    fun cada_motivo_llega_como_es() = runTest {
        val app = App(this)
        for (reason in PairingError.entries) {
            app.repository.pair("SLIPCAST1:AB")
            assertEquals("tras un fallo se puede repetir", Pairing.Joining, app.pairing)
            assertEquals(Pairing.Failed(reason), app.on(CoreEvent.PairingFailed(reason)).pairing)
        }
        app.repository.pairingSeen()
        assertEquals(Pairing.Idle, app.pairing)
    }

    @Test
    fun si_el_nucleo_no_contesta_no_se_espera_para_siempre() = runTest {
        val app = App(this)
        app.repository.pair("SLIPCAST1:AB")
        app.repository.pairingSeen()
        assertEquals("todavía no terminó", Pairing.Joining, app.pairing)
        app.wait(Repository.JOIN_LIMIT_MS - 1)
        assertEquals("el PC puede estar atendiendo antes a otro", Pairing.Joining, app.pairing)
        app.wait(1)
        assertEquals(Pairing.Failed(PairingError.NO_ANSWER), app.pairing)
        assertEquals("y el núcleo no sigue por su cuenta", CoreCommand.CancelJoin, app.core.sent.last())
        app.joined(pc).wait(60_000)
        assertEquals("más vale tarde", Pairing.Joined(pc), app.pairing)
    }

    @Test
    fun sin_ninguna_red_al_lado_se_dice_sin_intentarlo() = runTest {
        val app = App(this, wifi = emptyList())
        app.neighbors = false
        app.repository.pair("SLIPCAST1:AB")
        assertEquals(Pairing.NoNetwork, app.pairing)
        assertEquals(emptyList<CoreCommand>(), app.core.sent)
        // Sin Wi-Fi, pero con el PC conectado a la red que comparte este celular.
        app.neighbors = true
        app.repository.pair("SLIPCAST1:AB")
        assertEquals(CoreCommand.AcceptInvite("SLIPCAST1:AB", cable = false), app.core.sent.single())
    }

    @Test
    fun por_cable_no_hace_falta_red_al_lado_y_pasa_delante() = runTest {
        val app = App(this)
        app.repository.pair("SLIPCAST1:AB")
        app.neighbors = false
        app.repository.pair("SLIPCAST1:CD", cable = true)
        assertEquals(CoreCommand.AcceptInvite("SLIPCAST1:CD", cable = true), app.core.sent.last())
        assertEquals(Pairing.Confirm, app.on(CoreEvent.JoinConfirm).pairing)
    }

    @Test
    fun lo_que_llega_despues_de_cancelar_no_cuenta() = runTest {
        val app = App(this)
        app.repository.cancelPairing()
        assertEquals("no había nada que cancelar", emptyList<CoreCommand>(), app.core.sent)
        app.repository.join(near)
        app.on(CoreEvent.JoinDigits("048291", 3))
        app.repository.cancelPairing()
        assertEquals(CoreCommand.CancelJoin, app.core.sent.last())
        for (late in listOf(CoreEvent.JoinDigits("048291", 2), CoreEvent.JoinConfirm, CoreEvent.PairingFailed(PairingError.DECLINED))) {
            assertEquals("$late", Pairing.Idle, app.on(late).pairing)
        }
        app.wait(Repository.JOIN_LIMIT_MS)
        assertEquals(Pairing.Idle, app.pairing)
        assertEquals("si ya estaban unidos, lo están", Pairing.Joined(pc), app.joined(pc).pairing)
    }

    // --- Buscar los que hay cerca ---

    @Test
    fun busca_solo_mientras_se_mira() = runTest {
        val app = App(this)
        val nearby = app.repository.nearby
        app.on(CoreEvent.Near(listOf(near)))
        assertNull("nadie está mirando la lista", nearby.value)
        val looking = backgroundScope.launch { app.repository.seek() }
        app.wait(0)
        assertEquals(CoreCommand.Seek(on = true), app.core.sent.single())
        assertEquals(Nearby(network = true), nearby.value)
        app.on(CoreEvent.Near(emptyList())).on(CoreEvent.Near(listOf(near)))
        assertEquals(listOf(near), nearby.value!!.pcs)
        looking.cancel()
        runCurrent()
        assertEquals(CoreCommand.Seek(on = false), app.core.sent.last())
        assertNull(nearby.value)
        app.wait(3_600_000)
        assertEquals("no queda nada en marcha", 2, app.core.sent.size)
    }

    /** Al pasar de una pantalla a otra, la nueva empieza antes de que termine la vieja. */
    @Test
    fun la_busqueda_que_termina_no_apaga_la_que_empieza() = runTest {
        val app = App(this)
        val old = backgroundScope.launch { app.repository.seek() }
        app.wait(1000)
        backgroundScope.launch { app.repository.seek() }
        app.wait(1000)
        old.cancel()
        runCurrent()
        assertEquals(CoreCommand.Seek(on = true), app.core.sent.last())
        assertEquals(Nearby(network = true), app.repository.nearby.value)
    }

    @Test
    fun si_no_aparece_ninguno_se_puede_explicar_que_hacer() = runTest {
        val app = App(this)
        val nearby = app.repository.nearby
        backgroundScope.launch { app.repository.seek() }
        app.wait(Repository.NEARBY_LATE_MS - 1)
        assertEquals(Nearby(network = true), nearby.value)
        app.wait(1)
        assertEquals(Nearby(network = true, late = true), nearby.value)
        app.on(CoreEvent.Near(listOf(near)))
        assertEquals("se sigue buscando", listOf(near), nearby.value!!.pcs)
        // El núcleo se cansa a los diez minutos, y aquí todavía hay alguien mirando.
        app.wait(3_600_000)
        assertEquals("cada nueve minutos", 1 + 6, app.core.sent.count { it == CoreCommand.Seek(on = true) })
    }

    @Test
    fun sin_red_no_busca_y_empieza_en_cuanto_la_hay() = runTest {
        val app = App(this)
        app.neighbors = false
        val nearby = app.repository.nearby
        backgroundScope.launch { app.repository.seek() }
        app.wait(60_000)
        assertEquals(Nearby(network = false), nearby.value)
        assertEquals(0, app.core.sent.count { it == CoreCommand.Seek(on = true) })
        app.neighbors = true
        app.wait(Repository.NETWORK_EVERY_MS)
        assertEquals(Nearby(network = true), nearby.value)
        assertEquals(CoreCommand.Seek(on = true), app.core.sent.last())
        app.on(CoreEvent.Near(listOf(near)))
        app.neighbors = false
        app.wait(Repository.NETWORK_EVERY_MS)
        assertEquals("los de antes ya no están al lado", Nearby(network = false), nearby.value)
        assertEquals(CoreCommand.Seek(on = false), app.core.sent.last())
    }

    // --- Lo que cambia al unirse ---

    @Test
    fun volver_a_emparejar_el_mismo_pc_empieza_de_cero() = runTest {
        val app = App(this, pc).open().on(CoreEvent.Farewell(PC, FarewellReason.SHUTDOWN)).no()
        assertEquals(PcStatus.Searching, app.joined(pc).status)
    }

    @Test
    fun unir_un_ayudante_no_cambia_el_pc_del_inicio() = runTest {
        val app = App(this, pc).open().yes().joined(watcher.copy(via = null))
        assertEquals(Pairing.Joined(watcher.copy(via = null)), app.pairing)
        assertEquals(PC, app.view!!.peer.id)
        assertEquals(PcStatus.On(near = true), app.status)
    }
}
