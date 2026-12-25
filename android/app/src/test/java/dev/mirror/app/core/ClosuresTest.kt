package dev.mirror.app.core

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class ClosuresTest {
    @get:Rule val folder = TemporaryFolder()
    private val minute = 60_000L
    private val day = 24 * 60 * minute
    private var clock = 100 * day

    /** Como la app recién abierta, con lo que quedó guardado. */
    private inner class App(private val test: TestScope) {
        private val disk = StandardTestDispatcher(test.testScheduler)
        private val notes = Stored(File(folder.root, "notas.json"), Notes.serializer(), Notes(), test.backgroundScope, disk)
        val closures = Closures(notes, test.backgroundScope) { clock }
        val due: Boolean get() {
            test.runCurrent()
            return closures.due.value
        }

        /** Murió hace [minutes], con el celular encendido desde hace [onFor]. */
        fun back(minutes: Long, ours: Boolean = false, onFor: Long = 3 * day) = apply {
            closures.started(Death(clock - minutes * minute, ours), clock, clock - onFor)
        }
    }

    @Test
    fun a_quien_no_le_pasa_no_se_le_dice_nada() = runTest {
        val app = App(this)
        assertFalse(app.due)
        app.closures.started(null, clock, clock - day)
        repeat(20) { app.back(minutes = 2) }
        assertFalse("volvió enseguida", app.due)
        repeat(20) { app.back(minutes = 600, ours = true) }
        assertFalse("se actualizó o falló ella", app.due)
        repeat(20) { app.back(minutes = 600, onFor = 5 * minute) }
        assertFalse("el celular estuvo apagado", app.due)
    }

    @Test
    fun una_vez_no_es_costumbre_y_dos_en_una_semana_si() = runTest {
        val app = App(this).back(minutes = 45)
        assertFalse(app.due)
        clock += 8 * day
        assertFalse("la otra ya queda lejos", app.back(minutes = 300).due)
        clock += 2 * day
        val later = App(this)
        assertTrue("se acuerda aunque se cierre", later.back(minutes = 300).due)
        later.closures.attended()
        assertFalse("ya fue a los ajustes", later.due)
        clock += day
        assertFalse(later.back(minutes = 60).due)
        clock += day
        assertTrue("no sirvió: se dice otra vez", later.back(minutes = 60).due)
    }

    /** Hay celulares que no la cierran, pero le apagan la accesibilidad. */
    @Test
    fun apagarle_la_accesibilidad_tambien_cuenta() = runTest {
        val app = App(this).back(minutes = 2)
        app.closures.repaired()
        assertFalse(app.due)
        app.closures.repaired()
        assertTrue(app.due)
    }

    /** Android la apaga también cuando la app se cierra a la fuerza o se actualiza: es parte de lo mismo. */
    @Test
    fun un_solo_cierre_no_cuenta_dos_veces() = runTest {
        val app = App(this).back(minutes = 45)
        app.closures.repaired()
        assertFalse("cerrarla y apagarle la accesibilidad fue una sola cosa", app.due)
        app.closures.attended()
        app.back(minutes = 600, ours = true)
        app.closures.repaired()
        app.closures.repaired()
        assertFalse("la primera fue por actualizarse", app.due)
        app.closures.repaired()
        assertTrue("las demás ya no", app.due)
    }

    @Test
    fun si_no_arranca_con_el_celular_se_dice_a_la_primera() = runTest {
        val app = App(this)
        app.closures.phoneStarted(boot = 7)
        app.closures.foundStopped(boot = 7, phoneOnSince = clock - day, installedAt = 0)
        assertFalse("Android sí avisó", app.due)
        app.closures.foundStopped(boot = 8, phoneOnSince = clock - day, installedAt = clock - minute)
        assertFalse("se acaba de instalar", app.due)
        app.closures.foundStopped(boot = 8, phoneOnSince = clock - day, installedAt = clock - 2 * day)
        assertTrue(app.due)
        app.closures.attended()
        app.closures.phoneStarted(boot = 9)
        app.closures.foundStopped(boot = 9, phoneOnSince = clock - day, installedAt = 0)
        assertFalse(app.due)
    }
}
