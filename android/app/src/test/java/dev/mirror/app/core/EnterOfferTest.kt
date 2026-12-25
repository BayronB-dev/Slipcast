package dev.mirror.app.core

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class EnterOfferTest {
    @get:Rule val folder = TemporaryFolder()

    /** Como la app recién abierta, con lo que quedó guardado. */
    private inner class App(private val test: TestScope) {
        private val disk = StandardTestDispatcher(test.testScheduler)
        val notes = Stored(File(folder.root, "notas.json"), Notes.serializer(), Notes(), test.backgroundScope, disk)
        val settings = Stored(File(folder.root, "ajustes.json"), AppSettings.serializer(), AppSettings(), test.backgroundScope, disk)
        val offer = EnterOffer(notes, settings, test.backgroundScope)
        val due: Boolean get() {
            test.runCurrent()
            return offer.due.value
        }

        fun enter(times: Int) = apply { repeat(times) { offer.entered() } }
    }

    @Test
    fun se_ofrece_tras_la_tercera_entrada_aunque_sean_de_dias_distintos() = runTest {
        val app = App(this)
        assertFalse(app.settings.value.enterOnOpen)
        assertFalse(app.enter(2).due)
        val later = App(this)
        assertFalse(later.due)
        assertTrue(later.enter(1).due)
        assertTrue("hasta que se conteste", App(this).due)
    }

    @Test
    fun se_ofrece_una_sola_vez_se_conteste_lo_que_se_conteste() = runTest {
        val yes = App(this).enter(3)
        yes.offer.answer(yes = true)
        assertFalse(yes.due)
        assertTrue(yes.settings.value.enterOnOpen)
        yes.settings.update { it.copy(enterOnOpen = false) }
        assertFalse("quitarlo en Ajustes no vuelve a ofrecerlo", yes.enter(10).due)
    }

    @Test
    fun decir_que_no_o_no_hacer_caso_tambien_es_una_respuesta() = runTest {
        val no = App(this).enter(3)
        no.offer.answer(yes = false)
        assertFalse(no.due)
        assertFalse(no.settings.value.enterOnOpen)
        no.notes.update { Notes() }
        assertTrue(no.enter(3).due)
        assertFalse("entró otra vez sin tocarlo", no.enter(1).due)
        assertFalse(no.enter(50).due)
        assertEquals("deja de contar: no hay por qué escribir en disco en cada entrada", 4, no.notes.value.entries)
    }

    @Test
    fun a_quien_ya_lo_activo_no_se_le_ofrece() = runTest {
        val app = App(this)
        app.settings.update { it.copy(enterOnOpen = true) }
        assertFalse(app.enter(3).due)
    }
}
