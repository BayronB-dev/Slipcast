package dev.mirror.app.core

import org.junit.Assert.assertEquals
import org.junit.Test

class ViewingTest {
    private val picture = ViewRequest(StreamKind.PC_SCREEN, listOf(Codec.H264), 1920, 1080, 60, true, Quality.AUTO)

    private fun after(vararg commands: CoreCommand) = commands.fold(null as String?) { now, command -> command.viewing(now) }

    @Test
    fun se_sabe_que_pc_se_esta_viendo_por_lo_que_se_pide() {
        val enter = CoreCommand.Connect("pc", SessionWant(viewPc = true), picture)
        assertEquals("pc", after(enter))
        assertEquals("pc", after(enter, CoreCommand.Probe("pc"), CoreCommand.SetAudio("pc", false)))
        assertEquals("la app pasó a segundo plano", null, after(enter, CoreCommand.StopView("pc", StreamKind.PC_SCREEN)))
        assertEquals("pc", after(enter, CoreCommand.StopView("pc", StreamKind.PC_SCREEN), enter))
        assertEquals(null, after(enter, CoreCommand.Disconnect("pc")))
        assertEquals(null, after(enter, CoreCommand.Forget("pc")))
        assertEquals("pc", after(CoreCommand.StartView("pc", picture)))
    }

    @Test
    fun atender_una_llamada_no_es_ver_al_pc() {
        val answer = CoreCommand.Connect("pc", SessionWant(viewPhone = true))
        assertEquals(null, after(answer))
        val enter = CoreCommand.Connect("pc", SessionWant(viewPc = true), picture)
        assertEquals("se había perdido, y ahora solo conecta para que lo vean", null, after(enter, answer))
    }

    @Test
    fun lo_que_se_haga_con_otro_equipo_no_cuenta() {
        val enter = CoreCommand.Connect("pc", SessionWant(viewPc = true), picture)
        assertEquals("pc", after(enter, CoreCommand.Disconnect("otro"), CoreCommand.StopView("otro", StreamKind.PC_SCREEN)))
        assertEquals("pc", after(enter, CoreCommand.Connect("otro", SessionWant(viewPhone = true))))
        assertEquals("otro", after(enter, CoreCommand.Connect("otro", SessionWant(viewPc = true), picture)))
        assertEquals("pc", after(enter, CoreCommand.StopView("pc", StreamKind.PHONE_SCREEN)))
    }
}
