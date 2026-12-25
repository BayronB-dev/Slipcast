package dev.mirror.app.service

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Qué permisos se enseñan en cada celular. */
class PermissionsTest {
    private val all = Brand.read(File("src/main/res/raw/marcas.json").readText())
    private fun relevant(maker: String, state: PermissionsState = PermissionsState()) = Permissions.relevant(state, Brand.pick(all, maker, maker))

    @Test
    fun un_motorola_ve_los_de_siempre() {
        val usual = Permission.entries - Permission.WINDOWS - Permission.STAY
        for (maker in listOf("motorola", "Google", "samsung", "HMD Global")) assertEquals(maker, usual, relevant(maker))
    }

    @Test
    fun abrir_ventanas_es_cosa_de_xiaomi() {
        assertEquals(Permission.entries - Permission.STAY, relevant("Xiaomi"))
    }

    /** Nadie sabe si un celular lo permite: pedirlo sin motivo sería molestar a casi todos. */
    @Test
    fun que_no_lo_cierre_solo_se_pide_si_ya_paso_y_entonces_lo_primero() {
        val missing = relevant("samsung", PermissionsState(accessibility = true, stay = false)).first { !PermissionsState(accessibility = true, stay = false)[it] }
        assertEquals(Permission.STAY, missing)
    }

    @Test
    fun con_la_proteccion_avanzada_no_se_ofrece_activar_la_accesibilidad() {
        assertTrue(Permissions.canFixHere(PermissionsState(), Permission.ACCESSIBILITY))
        assertFalse(Permissions.canFixHere(PermissionsState(shielded = true), Permission.ACCESSIBILITY))
        assertTrue(Permissions.canFixHere(PermissionsState(shielded = true), Permission.CAPTURE))
        assertFalse(Permissions.canFixHere(PermissionsState(), Permission.SECURE_SETTINGS))
    }
}
