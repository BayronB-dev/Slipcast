package dev.mirror.app.core

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class ControlOfferTest {
    @get:Rule val folder = TemporaryFolder()
    private val file by lazy { File(folder.root, "notas.json") }
    private val allowed = MutableStateFlow(emptySet<String>())
    private val pc = Peer("pc", DeviceKind.PC, "PC de la sala")

    /** Como la app recién abierta, con lo que quedó guardado. */
    private fun TestScope.open() =
        ControlOffer(Stored(file, Notes.serializer(), Notes(), backgroundScope, StandardTestDispatcher(testScheduler)), allowed, backgroundScope)

    private fun TestScope.due(offer: ControlOffer): String? {
        runCurrent()
        return offer.due.value
    }

    @Test
    fun se_ofrece_al_unirse_sin_cable_hasta_que_se_conteste_y_nunca_mas() = runTest {
        val offer = open()
        assertNull("sin unirse a nadie no hay nada que ofrecer", due(offer))
        offer.joined(pc, byCable = false)
        assertEquals("pc", due(offer))
        assertEquals("cerrar la app sin contestar no cuenta", "pc", due(open()))
        offer.answered()
        assertNull(due(offer))
        assertNull("al volver a abrirla", due(open()))
    }

    @Test
    fun por_cable_o_con_el_permiso_dado_no_hace_falta() = runTest {
        val offer = open()
        offer.joined(pc, byCable = true)
        assertNull(due(offer))
        // Volver a unirse conserva el permiso que tuviera.
        allowed.value = setOf("pc")
        offer.joined(pc, byCable = false)
        assertNull(due(offer))
        allowed.value = emptySet()
        assertNull(due(offer))
        // Un ayudante que presenta el PC no maneja nada.
        offer.joined(Peer("tv", DeviceKind.WATCHER, "Televisor", via = "pc"), byCable = false)
        assertNull(due(offer))
    }

    /** Quien se lo da en Ajustes ya contestó: si después se lo quita, no es para que se lo vuelvan a ofrecer. */
    @Test
    fun darle_el_permiso_por_otro_lado_tambien_contesta() = runTest {
        val offer = open()
        offer.joined(pc, byCable = false)
        assertEquals("pc", due(offer))
        allowed.value = setOf("pc")
        assertNull(due(offer))
        allowed.value = emptySet()
        assertNull(due(offer))
    }
}
