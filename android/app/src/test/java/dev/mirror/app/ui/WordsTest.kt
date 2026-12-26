package dev.mirror.app.ui

import dev.mirror.app.R
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Helper
import dev.mirror.app.core.Link
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.Silence
import dev.mirror.app.core.WakeBlock
import java.time.LocalDateTime
import java.time.ZoneId
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class WordsTest {
    private val zone = ZoneId.of("America/Bogota")
    private val spanish = Locale.forLanguageTag("es")

    private fun at(text: String) = LocalDateTime.parse(text).atZone(zone).toInstant().toEpochMilli()

    private fun say(then: String, now: String = "2026-12-22T23:30", hours24: Boolean = true) =
        since(at(then), at(now), zone, hours24, spanish, "d 'de' MMMM")

    /** Como lo pide `values`. */
    private fun sayInEnglish(then: String, hours24: Boolean = false) =
        since(at(then), at("2026-12-22T23:30"), zone, hours24, Locale.US, "MMMM d")

    @Test
    fun la_hora_se_dice_como_se_habla() {
        assertEquals(R.string.desde_las to "22:40", say("2026-12-22T22:40"))
        assertEquals(R.string.desde_la to "1:05", say("2026-12-22T01:05"))
        assertEquals("a las 13 en 24 horas", R.string.desde_las to "13:05", say("2026-12-22T13:05"))
        assertEquals(R.string.desde_las to "0:10", say("2026-12-22T00:10"))
    }

    @Test
    fun con_reloj_de_doce_horas() {
        val (text, hour) = say("2026-12-22T13:05", hours24 = false)
        assertEquals("la una de la tarde también es la", R.string.desde_la, text)
        assertEquals("1:05 p. m.", hour.replace('\u00a0', ' '))
        assertEquals(R.string.desde_las, say("2026-12-22T00:10", hours24 = false).first)
        assertEquals(R.string.desde_las, say("2026-12-22T11:10", hours24 = false).first)
    }

    @Test
    fun en_ingles_la_hora_y_el_dia_van_a_su_manera() {
        assertEquals(R.string.desde_las to "10:40 PM", sayInEnglish("2026-12-22T22:40").let { (text, hour) -> text to hour.replace('\u202f', ' ') })
        assertEquals("con el reloj de 24 horas también", R.string.desde_ayer_las to "22:40", sayInEnglish("2026-12-21T22:40", hours24 = true))
        assertEquals(R.string.desde_el to "December 20", sayInEnglish("2026-12-20T22:40"))
    }

    // --- Encender y apagar ---

    private val pc = Peer("a", DeviceKind.PC, "PC de la sala")
    private val off = PcView(pc, PcStatus.Off(0), Link.NONE)
    private val away = PcView(pc, PcStatus.On(near = false), Link.DIRECT, noWayBack = true)

    @Test
    fun se_dice_que_falta_para_poder_encenderlo() {
        fun say(block: WakeBlock?, lanOnly: Boolean = false, view: PcView = off) = wakeBlockText(view.copy(wakeBlock = block), lanOnly, helpers = true)
        assertNull("se puede: no falta nada", say(null))
        assertEquals(R.string.encender_sin_ayudante, say(WakeBlock.NO_HELPER))
        assertEquals(R.string.encender_otra_red_sin_ayudante, say(WakeBlock.NO_HELPER, view = off.copy(strangeNetwork = true)))
        assertEquals(R.string.encender_ayudante_ausente, say(WakeBlock.HELPER_OFFLINE))
        assertEquals("un ayudante no serviría: es una elección suya", R.string.encender_solo_casa, say(WakeBlock.NO_HELPER, lanOnly = true))
        assertEquals(R.string.encender_sin_direccion, say(WakeBlock.NO_ADDRESS, lanOnly = true))
        for (status in listOf(PcStatus.On(near = true), PcStatus.Searching, PcStatus.Silent(Silence.PHONE_OFFLINE))) {
            assertNull("con $status no viene al caso", say(WakeBlock.NO_HELPER, view = off.copy(status = status)))
        }
        assertNull("ya dice que no hay señal de la casa", say(WakeBlock.HELPER_OFFLINE, view = off.copy(status = PcStatus.Silent(Silence.HOUSE_SILENT))))
    }

    @Test
    fun si_no_se_ofrecen_ayudantes_no_se_habla_de_ellos() {
        fun say(view: PcView, lanOnly: Boolean = false) = wakeBlockText(view, lanOnly, helpers = false)
        val blocked = off.copy(wakeBlock = WakeBlock.NO_HELPER)
        assertEquals(R.string.encender_desde_casa, say(blocked))
        assertEquals("solo en casa o no, hay que estar en casa", R.string.encender_desde_casa, say(blocked, lanOnly = true))
        assertEquals(R.string.encender_otra_red, say(blocked.copy(strangeNetwork = true)))
        assertEquals(R.string.encender_sin_direccion, say(off.copy(wakeBlock = WakeBlock.NO_ADDRESS)))
        assertEquals(R.string.apagar_sin_vuelta, shutdownText(away, helpers = false))
        assertEquals(R.string.apagar_aviso, shutdownText(away.copy(noWayBack = false, proven = true), helpers = false))
    }

    @Test
    fun antes_de_apagar_se_dice_por_que_no_habria_vuelta_atras() {
        assertEquals(R.string.apagar_sin_ayudante, shutdownText(away, helpers = true))
        assertEquals(R.string.apagar_ayudante_ausente, shutdownText(away.copy(helpers = mapOf("w" to Helper.OFFLINE)), helpers = true))
        assertEquals(R.string.apagar_ayudante_no_puede, shutdownText(away.copy(helpers = mapOf("w" to Helper.UNABLE)), helpers = true))
        assertEquals(R.string.apagar_aviso, shutdownText(away.copy(noWayBack = false, proven = true), helpers = true))
        assertEquals("si nunca se encendió desde aquí, mejor probarlo antes", R.string.apagar_sin_probar, shutdownText(away.copy(noWayBack = false), helpers = true))
        assertEquals(R.string.apagar_windows_no_listo, shutdownText(away.copy(noWayBack = false, wakeReady = false), helpers = true))
        assertEquals("manda lo probado", R.string.apagar_aviso, shutdownText(away.copy(noWayBack = false, wakeReady = false, proven = true), helpers = true))
        assertEquals("fuera de casa da igual que funcione", R.string.apagar_sin_vuelta, shutdownText(away.copy(proven = true), helpers = false))
        assertEquals("con varios ayudantes cuenta el mejor", Helper.UNABLE, away.copy(helpers = mapOf("v" to Helper.OFFLINE, "w" to Helper.UNABLE)).helper)
    }

    @Test
    fun ayer_y_mucho_antes() {
        assertEquals(R.string.desde_ayer_las to "22:40", say("2026-12-21T22:40"))
        assertEquals("ayer aunque hayan pasado minutos", R.string.desde_ayer_las to "23:59", say("2026-12-21T23:59", "2026-12-22T00:03"))
        assertEquals(R.string.desde_ayer_la to "1:05", say("2026-12-21T01:05"))
        assertEquals(R.string.desde_el to "20 de diciembre", say("2026-12-20T22:40"))
    }
}
