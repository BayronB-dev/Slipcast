package dev.mirror.app.service

import dev.mirror.app.core.PhoneState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionsTest {
    @Test
    fun se_sabe_quien_esta_conectado() {
        val sessions = Sessions()
        assertFalse(sessions.any)
        sessions.connecting("pc")
        assertTrue("también mientras se conecta hace falta seguir despierto", sessions.any)
        assertTrue(sessions.has("pc"))
        assertFalse(sessions.has("otro"))
        assertEquals(emptySet<String>(), sessions.live.value)
        sessions.connected("pc")
        assertEquals(setOf("pc"), sessions.live.value)
        sessions.ended("pc")
        assertFalse(sessions.any || sessions.has("pc") || sessions.live.value.isNotEmpty())
    }

    @Test
    fun una_conexion_sobra_cuando_no_se_ve_nada_ni_se_reciben_archivos() {
        val live = setOf("pc", "portatil")
        assertEquals(live, unused(live, seen = null, viewer = null, senders = emptySet()))
        assertEquals(setOf("portatil"), unused(live, seen = "pc", viewer = null, senders = emptySet()))
        assertEquals(setOf("pc"), unused(live, seen = null, viewer = "portatil", senders = emptySet()))
        assertEquals(emptySet<String>(), unused(live, seen = null, viewer = "pc", senders = setOf("portatil")))
        assertEquals(emptySet<String>(), unused(emptySet(), seen = null, viewer = null, senders = emptySet()))
    }

    private val state = PhoneState(
        screenOn = true, locked = false, canControl = true, canCapture = true, canType = true, battery = 60, charging = false,
    )

    @Test
    fun la_bateria_se_cuenta_cada_pocos_puntos() {
        assertFalse(worthTelling(state, state))
        assertFalse(worthTelling(state, state.copy(battery = 57)))
        assertTrue(worthTelling(state, state.copy(battery = 55)))
        assertTrue(worthTelling(state, state.copy(battery = 65)))
        assertTrue("queda poca", worthTelling(state.copy(battery = 16), state.copy(battery = 15)))
        assertTrue("terminó de cargar", worthTelling(state.copy(battery = 98), state.copy(battery = 100)))
        assertTrue(worthTelling(null, state))
    }

    @Test
    fun lo_demas_se_cuenta_enseguida() {
        assertTrue(worthTelling(state, state.copy(screenOn = false)))
        assertTrue(worthTelling(state, state.copy(locked = true)))
        assertTrue(worthTelling(state, state.copy(canControl = false)))
        assertTrue(worthTelling(state, state.copy(charging = true)))
    }
}
