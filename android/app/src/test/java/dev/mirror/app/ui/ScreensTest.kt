package dev.mirror.app.ui

import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Link
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.Silence
import dev.mirror.app.service.Permission
import dev.mirror.app.service.PermissionsState
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.home.pcFace
import dev.mirror.app.ui.home.wakeProgress
import dev.mirror.app.ui.pair.ScanFilter
import dev.mirror.app.ui.pair.ScanFilter.Reading.INVITE
import dev.mirror.app.ui.pair.ScanFilter.Reading.REPEATED
import dev.mirror.app.ui.pair.ScanFilter.Reading.STRANGE
import dev.mirror.app.ui.settings.Licenses
import dev.mirror.app.ui.settings.missingHere
import dev.mirror.app.ui.settings.sortedByName
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Las decisiones que toman las pantallas, sin dibujarlas. */
class ScreensTest {
    // --- Lecturas de la cámara ---

    private var now = 0L
    private val filter = ScanFilter { now }

    @Test
    fun el_mismo_codigo_se_usa_una_sola_vez() {
        assertEquals(INVITE, filter.read("SLIPCAST1:A"))
        repeat(30) {
            now += 33
            assertEquals(REPEATED, filter.read("SLIPCAST1:A"))
        }
        assertEquals("el PC muestra otro", INVITE, filter.read("SLIPCAST1:B"))
    }

    /** Faltaba el Wi-Fi, y con él basta el mismo código que sigue delante. */
    @Test
    fun al_cabo_de_un_rato_el_mismo_vuelve_a_contar() {
        filter.read("SLIPCAST1:A")
        now += ScanFilter.AGAIN_MS - 1
        assertEquals("da tiempo a leer qué pasó", REPEATED, filter.read("SLIPCAST1:A"))
        now += 1
        assertEquals(INVITE, filter.read("SLIPCAST1:A"))
        assertEquals(REPEATED, filter.read("SLIPCAST1:A"))
    }

    @Test
    fun un_codigo_ajeno_no_estorba() {
        assertEquals(STRANGE, filter.read("https://ejemplo.com"))
        assertEquals(INVITE, filter.read("SLIPCAST1:A"))
        assertEquals(STRANGE, filter.read("https://ejemplo.com"))
        assertEquals(REPEATED, filter.read("SLIPCAST1:A"))
    }

    // --- La escena ---

    /** Su cara es el estado, y el texto de al lado lo confirma. */
    @Test
    fun la_cara_del_pc_dice_lo_mismo_que_el_texto() {
        fun face(status: PcStatus) = pcFace(PcView(Peer("a", DeviceKind.PC, "PC"), status, Link.HOME))
        assertEquals(Cara.DESPIERTO, face(PcStatus.On(near = true)))
        assertEquals("aunque lo use otro", Cara.PREOCUPADO, face(PcStatus.On(near = true, busy = true, noPicture = true)))
        assertEquals(Cara.AUSENTE, face(PcStatus.Silent(Silence.FORGOTTEN)))
    }

    // --- Avance al despertar ---

    @Test
    fun el_avance_sube_siempre_y_nunca_se_da_por_terminado() {
        assertNull("sin saber cuánto tarda no se inventa", wakeProgress(5000, 0))
        assertEquals(0f, wakeProgress(0, 48_000)!!, 0f)
        var before = -1f
        for (elapsed in 0..400_000L step 500) {
            val progress = wakeProgress(elapsed, 48_000)!!
            assertTrue("a los $elapsed ms: $progress", progress > before && progress < 0.99f)
            before = progress
        }
    }

    // --- Licencias ---

    /** Entero sería una sola pieza de texto de cien mil letras. */
    @Test
    fun las_licencias_se_leen_por_parrafos() {
        val text = "\nUna\nde dos renglones\r\n \t\r\nOtra\n\n\n  con sangría\n"
        assertEquals(listOf("Una\nde dos renglones", "Otra", "  con sangría"), Licenses.paragraphs(text))
    }

    // --- Qué apps avisan ---

    @Test
    fun las_apps_van_por_nombre_y_las_que_se_llaman_igual_se_distinguen() {
        val apps = mapOf("com.b" to "Mensajes", "com.x" to "WhatsApp", "com.a" to "Mensajes", "com.e" to "Álbum", "com.z" to "banco")
        val sorted = sortedByName(apps)
        assertEquals(listOf("com.e", "com.z", "com.a", "com.b", "com.x"), sorted.map { it.id })
        assertEquals(listOf("com.a", "com.b"), sorted.filter { it.repeated }.map { it.id })
    }

    // --- Permisos ---

    @Test
    fun lo_que_solo_da_el_cable_no_cuenta_como_pendiente() {
        val fixable = { permission: Permission -> permission != Permission.SECURE_SETTINGS }
        val none = PermissionsState(windows = false, stay = false)
        assertEquals(
            "ni lo opcional: a un celular ya listo no debe faltarle nada",
            Permission.entries - Permission.SECURE_SETTINGS - Permission.SOUND - Permission.ALERTS, missingHere(none, Permission.entries, fixable),
        )
        val byHand = PermissionsState(capture = true, accessibility = true, ime = true, battery = true, notifications = true)
        assertEquals(emptyList<Permission>(), missingHere(byHand, Permission.entries, fixable))
        assertEquals("solo los de esta versión de Android", listOf(Permission.BATTERY), missingHere(PermissionsState(), listOf(Permission.BATTERY), fixable))
    }
}
