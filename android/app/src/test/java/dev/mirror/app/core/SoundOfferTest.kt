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
class SoundOfferTest {
    @get:Rule val folder = TemporaryFolder()
    private val file by lazy { File(folder.root, "notas.json") }

    /** Como la app recién abierta, con lo que quedó guardado. */
    private fun TestScope.open() =
        SoundOffer(Stored(file, Notes.serializer(), Notes(), backgroundScope, StandardTestDispatcher(testScheduler)), backgroundScope)

    @Test
    fun se_ofrece_hasta_que_se_conteste_y_nunca_mas() = runTest {
        assertTrue(open().due.value)
        val offer = open()
        assertTrue("cerrar la app sin contestar no cuenta", offer.due.value)
        offer.answered()
        testScheduler.advanceUntilIdle()
        runCurrent()
        assertFalse(offer.due.value)
        assertFalse("al volver a abrirla", open().due.value)
    }

    /** Las notas de la 0.4.0 no saben nada de esto: a quien actualiza también se le ofrece, sin perder lo demás. */
    @Test
    fun a_quien_actualiza_tambien_se_le_ofrece() = runTest {
        file.writeText("""{"pc":"abc","entries":4}""")
        assertTrue(open().due.value)
    }
}
