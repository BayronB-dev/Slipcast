package dev.mirror.app.core

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class HelperRoleTest {
    private val pc = Peer("a".repeat(26), DeviceKind.PC, "PC de la sala")
    private val phone = Peer("p".repeat(26), DeviceKind.PHONE, "moto g60", via = pc.id)
    private val online = Connection(local = true, cloud = true)

    @Test
    fun solo_esta_listo_si_no_le_falta_nada() {
        assertNull(helperNeed(online, listOf(pc, phone)))
        assertEquals(HelperNeed.PC, helperNeed(online, emptyList()))
        assertEquals("con datos móviles la señal no llegaría al PC", HelperNeed.NETWORK, helperNeed(online.copy(local = false), listOf(pc, phone)))
        assertEquals(HelperNeed.INTERNET, helperNeed(online.copy(cloud = false), listOf(pc, phone)))
        assertEquals("nadie se lo puede pedir", HelperNeed.PHONE, helperNeed(online, listOf(pc)))
    }

    @Test
    fun al_conectarse_no_se_queja_antes_de_tiempo() = runTest {
        val connection = MutableStateFlow(Connection(local = true, cloud = false))
        val seen = mutableListOf<HelperNeed?>()
        backgroundScope.launch { helperNeeds(connection, MutableStateFlow(listOf(pc, phone))).collect { seen += it } }
        advanceTimeBy(3000)
        connection.value = online
        runCurrent()
        assertEquals("lo normal al arrancar", listOf(HelperNeed.CONNECTING, null), seen)
        connection.value = Connection(local = false, cloud = false)
        runCurrent()
        assertEquals("sin Wi-Fi no hay nada que esperar", HelperNeed.NETWORK, seen.last())
        connection.value = Connection(local = true, cloud = false)
        advanceTimeBy(14_000)
        assertEquals(HelperNeed.CONNECTING, seen.last())
        advanceTimeBy(2_000)
        assertEquals("ya es una avería", HelperNeed.INTERNET, seen.last())
    }
}
