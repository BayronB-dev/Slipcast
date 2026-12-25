package dev.mirror.app.session

import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.LinkStats
import dev.mirror.app.core.NoPictureReason
import dev.mirror.app.core.PathInfo
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.Quality
import dev.mirror.app.core.SessionWant
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.core.StreamKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionLinkTest {
    private val core = FakeCore()
    private var settings = AppSettings()
    private var monitor = 0
    private val decoders = listOf(DecoderLimits(Codec.HEVC, 4096, 2176, 234))
    private var watched = false
    private var updating = false
    private fun link() = SessionLink(core, "pc", { watched }, { updating }) { maxFps ->
        viewRequest(decoders, Screen(1080, 2460, 120f), settings, monitor, maxFps)
    }

    private fun commands() = core.sent.map { (it as FakeCore.Command).command }.also { core.sent.clear() }

    private fun SessionLink.live() = apply {
        show()
        on(CoreEvent.Connected("pc", PathInfo(PathKind.LOCAL, "192.168.1.10:47820")))
        on(CoreEvent.StreamInfoChanged("pc", StreamInfo(StreamKind.PC_SCREEN, Codec.HEVC, 1920, 1080, 120, 1920, 1080, 0)))
        on(CoreEvent.FirstFrame("pc"))
        commands()
    }

    @Test
    fun al_abrir_se_conecta_y_pide_la_imagen_a_la_vez() {
        val link = link()
        link.show()
        val connect = commands().single() as CoreCommand.Connect
        assertEquals(SessionWant(viewPc = true), connect.want)
        assertEquals(120, connect.view!!.maxFps)
        assertEquals(Phase.SEARCHING, link.state.value.phase)
    }

    @Test
    fun lo_de_otros_equipos_no_le_afecta() {
        val link = link().live()
        link.on(CoreEvent.Disconnected("otro", DisconnectReason.LOST))
        assertEquals(Phase.LIVE, link.state.value.phase)
    }

    @Test
    fun en_segundo_plano_deja_de_pedir_video_y_al_volver_continua() {
        val link = link().live()
        link.pause()
        assertEquals(listOf<CoreCommand>(CoreCommand.StopView("pc", StreamKind.PC_SCREEN)), commands())
        link.pause()
        assertEquals("ya estaba en pausa", emptyList<CoreCommand>(), commands())
        settings = settings.copy(quality = Quality.SHARP)
        link.refresh()
        assertEquals("no pide nada mientras no se ve", emptyList<CoreCommand>(), commands())
        link.resume()
        val again = commands().single() as CoreCommand.Connect
        assertEquals(Quality.SHARP, again.view!!.quality)
        assertEquals("sigue conectado", Phase.PREPARING, link.state.value.phase)
    }

    @Test
    fun tras_demasiado_tiempo_fuera_se_desconecta_y_al_volver_conecta_de_nuevo() {
        val link = link().live()
        link.pause()
        commands()
        link.leave()
        assertEquals(listOf<CoreCommand>(CoreCommand.Disconnect("pc")), commands())
        for (reason in listOf(DisconnectReason.LOCAL, DisconnectReason.LOST)) {
            link.on(CoreEvent.Disconnected("pc", reason))
            assertEquals(Phase.SEARCHING, link.state.value.phase)
        }
        link.resume()
        assertTrue(commands().single() is CoreCommand.Connect)
    }

    @Test
    fun si_se_corta_desde_la_notificacion_mientras_se_ve_lo_dice() {
        val link = link().live()
        link.on(CoreEvent.Disconnected("pc", DisconnectReason.LOCAL))
        assertEquals(Ending.CLOSED, link.state.value.ending)
    }

    @Test
    fun al_volver_reintenta_lo_que_se_perdio_solo_pero_no_echa_a_otro() {
        val lost = link().live()
        lost.on(CoreEvent.Disconnected("pc", DisconnectReason.LOST))
        lost.resume()
        assertEquals(Phase.SEARCHING, lost.state.value.phase)
        commands()
        val taken = link().live()
        taken.on(CoreEvent.StreamEnded("pc", StreamKind.PC_SCREEN, StreamEndReason.STOPPED_LOCALLY))
        taken.resume()
        assertEquals(emptyList<CoreCommand>(), commands())
        assertEquals(Ending.TAKEN, taken.state.value.ending)
        // Ni aunque pase tanto tiempo fuera que la conexión se cierre.
        taken.pause()
        taken.leave()
        taken.on(CoreEvent.Disconnected("pc", DisconnectReason.LOCAL))
        commands()
        taken.resume()
        assertEquals(emptyList<CoreCommand>(), commands())
        assertEquals(Ending.TAKEN, taken.state.value.ending)
        taken.show()
        assertTrue("al pedirlo, sí", commands().single() is CoreCommand.Connect)
    }

    @Test
    fun cambiar_la_calidad_o_la_pantalla_pide_otra_imagen_y_el_sonido_no() {
        val link = link().live()
        link.refresh()
        assertEquals("nada cambió", emptyList<CoreCommand>(), commands())
        settings = settings.copy(audio = false)
        link.refresh()
        assertEquals(listOf<CoreCommand>(CoreCommand.SetAudio("pc", false)), commands())
        monitor = 1
        link.refresh()
        assertEquals(1, (commands().single() as CoreCommand.Connect).view!!.monitor)
    }

    /** Al reconectar, el núcleo repite la última petición completa, que tenía el sonido de antes. */
    @Test
    fun el_sonido_elegido_durante_la_sesion_sobrevive_a_un_corte() {
        val link = link().live()
        val again = CoreEvent.Connected("pc", PathInfo(PathKind.LOCAL, "192.168.1.10:47820"))
        link.on(CoreEvent.Interrupted("pc"))
        link.on(again)
        assertEquals("nada cambió", emptyList<CoreCommand>(), commands())
        settings = settings.copy(audio = false)
        link.refresh()
        commands()
        link.on(CoreEvent.Interrupted("pc"))
        link.on(again)
        assertEquals(listOf<CoreCommand>(CoreCommand.SetAudio("pc", false)), commands())
        // Una petición completa ya lo lleva dentro.
        monitor = 1
        link.refresh()
        commands()
        link.on(again)
        assertEquals(emptyList<CoreCommand>(), commands())
        link.pause()
        commands()
        link.on(again)
        assertEquals("en pausa no hay sonido que pedir", emptyList<CoreCommand>(), commands())
    }

    @Test
    fun si_el_celular_no_da_abasto_pide_60_una_sola_vez() {
        val link = link().live()
        fun second(decodeUs: Int) = link.on(CoreEvent.Stats("pc", LinkStats(4_000, 0, 0, 0f, 100f, decodeUs, 30_000)))
        repeat(5) { second(8_000) }
        assertEquals(emptyList<CoreCommand>(), commands())
        repeat(3) { second(22_000) }
        assertEquals(60, (commands().single() as CoreCommand.Connect).view!!.maxFps)
        repeat(10) { second(40_000) }
        assertEquals(emptyList<CoreCommand>(), commands())
    }

    /** Un segundo con la conexión abierta. */
    private fun SessionLink.second() = on(CoreEvent.Stats("pc", LinkStats(4_000, 0, 0, 0f, 0f, 0, 0)))
    private val connected = CoreEvent.Connected("pc", PathInfo(PathKind.LOCAL, "192.168.1.10:47820"))

    /** El PC lo cuenta antes, si puede. Si calla, aquí no se espera para siempre. */
    @Test
    fun si_en_doce_segundos_no_hay_imagen_lo_dice() {
        val link = link()
        link.show()
        link.on(connected)
        repeat(11) { link.second() }
        assertEquals("todavía puede llegar", Phase.PREPARING, link.state.value.phase)
        link.second()
        assertEquals(Ending.NO_VIDEO, link.state.value.ending)
        // Reintentar por la misma conexión, y otra vez nada.
        link.show()
        link.second()
        assertEquals(Phase.PREPARING, link.state.value.phase)
        repeat(11) { link.second() }
        assertEquals(Ending.NO_VIDEO, link.state.value.ending)
        link.on(CoreEvent.FirstFrame("pc"))
        assertEquals("si llega después, la sesión sigue sola", Phase.LIVE, link.state.value.phase)
        repeat(30) { link.second() }
        assertEquals(Phase.LIVE, link.state.value.phase)
    }

    @Test
    fun el_plazo_de_la_imagen_empieza_con_cada_conexion_y_no_corre_en_segundo_plano() {
        val link = link()
        link.show()
        link.on(connected)
        repeat(10) { link.second() }
        link.on(CoreEvent.Interrupted("pc"))
        link.on(connected)
        repeat(11) { link.second() }
        assertEquals("tras un corte se empieza de nuevo", Phase.PREPARING, link.state.value.phase)
        link.pause()
        repeat(50) { link.second() }
        assertEquals("nadie la espera", Phase.PREPARING, link.state.value.phase)
        link.resume()
        repeat(11) { link.second() }
        assertEquals(Phase.PREPARING, link.state.value.phase)
        link.second()
        assertEquals("tampoco llegó al volver", Ending.NO_VIDEO, link.state.value.ending)
    }

    /** Al irse deja de pedirla: si al volver no la pidiera otra vez, no llegaría nunca. */
    @Test
    fun al_volver_se_pide_otra_vez_la_imagen_que_faltaba() {
        for (why in listOf(NoPictureReason.NO_SCREEN, NoPictureReason.NO_ENCODER, NoPictureReason.BROKEN)) {
            val link = link().live()
            link.on(CoreEvent.NoPicture("pc", why))
            link.on(CoreEvent.StreamEnded("pc", StreamKind.PC_SCREEN, StreamEndReason.FAILED))
            assertEquals(Phase.ENDED, link.state.value.phase)
            link.pause()
            commands()
            link.resume()
            assertTrue("$why", commands().singleOrNull() is CoreCommand.Connect)
        }
    }

    @Test
    fun si_el_pc_ve_el_celular_salir_no_le_corta_la_conexion() {
        val link = link()
        watched = true
        link.show()
        assertEquals(SessionWant(viewPc = true, viewPhone = true), (commands().single() as CoreCommand.Connect).want)
        link.leave()
        assertEquals(listOf<CoreCommand>(CoreCommand.StopView("pc", StreamKind.PC_SCREEN)), commands())
        // Aunque dejara de verlo sin que el PC lo pidiera: al cortar desde el aviso, por ejemplo.
        watched = false
        link.leave()
        assertEquals(listOf<CoreCommand>(CoreCommand.Disconnect("pc")), commands())
    }

    /** Se quedaría a medias, y parecería que el PC dejó de contestar. */
    @Test
    fun salir_no_corta_la_version_nueva_que_esta_llegando() {
        val link = link().live()
        updating = true
        link.leave()
        assertEquals(listOf<CoreCommand>(CoreCommand.StopView("pc", StreamKind.PC_SCREEN)), commands())
        updating = false
        link.leave()
        assertEquals(listOf<CoreCommand>(CoreCommand.Disconnect("pc")), commands())
    }
}
