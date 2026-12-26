package dev.mirror.app.session

import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.FarewellReason
import dev.mirror.app.core.LinkStats
import dev.mirror.app.core.NoPictureReason
import dev.mirror.app.core.PathInfo
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.SessionWant
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.core.StreamKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionStateTest {
    private val pc = "pc"
    private val home = PathInfo(PathKind.LOCAL, "192.168.1.10:47820")
    private val away = PathInfo(PathKind.DIRECT, "[2001:db8::1]:47820")
    private val stream = StreamInfo(StreamKind.PC_SCREEN, Codec.HEVC, 1920, 1080, 60, 1920, 1080, 0)

    private fun SessionState.through(vararg events: CoreEvent) = events.fold(this) { state, event -> state.after(event) }

    private val live = SessionState().through(
        CoreEvent.Connecting(pc, SessionWant(viewPc = true)),
        CoreEvent.Connected(pc, home),
        CoreEvent.StreamInfoChanged(pc, stream),
        CoreEvent.FirstFrame(pc),
    )

    @Test
    fun de_buscar_a_ver_la_imagen() {
        val connected = SessionState().after(CoreEvent.Connected(pc, home))
        assertEquals(Phase.PREPARING, connected.phase)
        assertTrue("ya se puede manejar", connected.live)
        assertEquals(Phase.LIVE, live.phase)
        assertEquals(stream, live.stream)
        assertEquals(home, live.path)
    }

    @Test
    fun un_corte_deja_la_ultima_imagen_y_vuelve_solo() {
        val cut = live.after(CoreEvent.Interrupted(pc))
        assertEquals(Phase.INTERRUPTED, cut.phase)
        assertTrue(cut.picture)
        assertFalse(cut.live)
        val again = cut.through(CoreEvent.Connecting(pc, SessionWant(viewPc = true)))
        assertEquals("sigue la imagen mientras busca", Phase.INTERRUPTED, again.phase)
        assertEquals(Phase.LIVE, again.after(CoreEvent.Connected(pc, away)).phase)
        assertEquals(Phase.LIVE, cut.after(CoreEvent.PathChanged(pc, away)).phase)
        assertEquals(Phase.LIVE, cut.after(CoreEvent.FirstFrame(pc)).phase)
    }

    @Test
    fun cada_final_tiene_su_motivo() {
        fun ending(reason: DisconnectReason) = live.after(CoreEvent.Disconnected(pc, reason)).ending
        assertEquals(Ending.NO_ANSWER, SessionState().after(CoreEvent.Disconnected(pc, DisconnectReason.UNREACHABLE)).ending)
        assertEquals(Ending.LOST, ending(DisconnectReason.LOST))
        assertEquals(Ending.CLOSED, ending(DisconnectReason.REMOTE))
        assertEquals(Ending.REJECTED, ending(DisconnectReason.REJECTED))
        assertEquals(Ending.FORGOTTEN, ending(DisconnectReason.FORGOTTEN))
        assertEquals(Ending.NO_VIDEO, live.after(CoreEvent.VideoProblem(pc, "sin decodificador", true)).ending)
        assertNull(live.after(CoreEvent.VideoProblem(pc, "reinicio", false)).ending)
    }

    @Test
    fun si_el_pc_aviso_de_que_se_apagaba_se_dice_eso() {
        val off = live.through(
            CoreEvent.Farewell(pc, FarewellReason.SHUTDOWN),
            CoreEvent.Interrupted(pc),
            CoreEvent.Disconnected(pc, DisconnectReason.LOST),
        )
        assertEquals(Ending.SHUTDOWN, off.ending)
        val back = live.through(CoreEvent.Farewell(pc, FarewellReason.SHUTDOWN), CoreEvent.Connected(pc, home))
        assertEquals("volvió, y esto es otra cosa", Ending.LOST, back.after(CoreEvent.Disconnected(pc, DisconnectReason.LOST)).ending)
    }

    @Test
    fun otro_celular_toma_el_control_y_lo_que_llega_despues_no_lo_tapa() {
        val taken = live.after(CoreEvent.StreamEnded(pc, StreamKind.PC_SCREEN, StreamEndReason.STOPPED_LOCALLY))
        assertEquals(Ending.TAKEN, taken.ending)
        val later = taken.through(
            CoreEvent.FirstFrame(pc),
            CoreEvent.Interrupted(pc),
            CoreEvent.Disconnected(pc, DisconnectReason.LOST),
        )
        assertEquals(Phase.ENDED, later.phase)
        assertEquals(Ending.TAKEN, later.ending)
        assertEquals("la que ya no se usa la cierra este celular", Ending.TAKEN, taken.after(CoreEvent.Disconnected(pc, DisconnectReason.LOCAL)).ending)
        assertEquals("si cuelga el PC, la cortaron en él", Ending.CLOSED, taken.after(CoreEvent.Disconnected(pc, DisconnectReason.REMOTE)).ending)
        val off = taken.through(CoreEvent.Farewell(pc, FarewellReason.SHUTDOWN), CoreEvent.Disconnected(pc, DisconnectReason.REMOTE))
        assertEquals("se apagó, y lo tenía otro", Ending.TAKEN, off.ending)
        assertEquals(Phase.SEARCHING, taken.searching().phase)
        assertNull(taken.searching().ending)
    }

    @Test
    fun si_la_imagen_vuelve_sola_se_sigue_donde_estaba() {
        // El decodificador se rinde, descansa unos segundos y lo intenta otra vez por su cuenta.
        val gone = live.after(CoreEvent.VideoProblem(pc, "sin decodificador", true))
        assertEquals(Phase.ENDED, gone.phase)
        val back = gone.after(CoreEvent.FirstFrame(pc))
        assertEquals(Phase.LIVE, back.phase)
        assertNull(back.ending)
    }

    @Test
    fun si_el_pc_no_tiene_imagen_se_dice_por_que() {
        val failed = CoreEvent.StreamEnded(pc, StreamKind.PC_SCREEN, StreamEndReason.FAILED)
        for ((why, ending) in mapOf(
            NoPictureReason.NO_SCREEN to Ending.SCREEN_OFF,
            NoPictureReason.NO_ENCODER to Ending.CANNOT_SHOW,
            NoPictureReason.MISSING_COMPONENT to Ending.CANNOT_SHOW,
            NoPictureReason.OTHER_GPU to Ending.CANNOT_SHOW,
            NoPictureReason.BROKEN to Ending.NO_VIDEO,
        )) {
            val told = live.through(CoreEvent.NoPicture(pc, why), failed)
            assertEquals("$why", ending, told.ending)
            val back = told.after(CoreEvent.FirstFrame(pc))
            assertEquals("si la imagen vuelve, la sesión sigue sola", Phase.LIVE to null, back.phase to back.ending)
            assertEquals("lo que dijo antes ya no explica lo de ahora", Ending.NO_VIDEO, back.after(failed).ending)
            assertEquals("ni al reintentar", Ending.NO_VIDEO, told.searching().after(failed).ending)
        }
        assertEquals("puede no dar el motivo", Ending.NO_VIDEO, live.after(failed).ending)
    }

    /** Al reintentar, el núcleo ya no avisa de que hay conexión. Las cifras solo llegan por ella. */
    @Test
    fun con_la_conexion_abierta_reintentar_no_busca_el_pc() {
        val again = live.after(CoreEvent.VideoProblem(pc, "sin imagen", true)).searching()
        assertEquals(Phase.PREPARING, again.after(CoreEvent.Stats(pc, LinkStats(1, 2, 3, 0f, 0f, 0, 0))).phase)
    }

    /** Lo cuenta el punto de encuentro, porque ese PC ya no le contesta. */
    @Test
    fun si_el_pc_olvido_este_celular_no_se_le_busca_mas() {
        assertEquals(Ending.FORGOTTEN, SessionState().after(CoreEvent.Forgotten(pc)).ending)
        assertEquals("si contesta, es que lo conoce", live, live.after(CoreEvent.Forgotten(pc)))
    }

    /** La conexión puede rehacerse sola, o abrirla el PC para ver el celular: aquí nadie pidió volver. */
    @Test
    fun terminada_la_sesion_una_conexion_nueva_no_la_reabre() {
        val taken = live.after(CoreEvent.StreamEnded(pc, StreamKind.PC_SCREEN, StreamEndReason.STOPPED_LOCALLY))
        val lost = live.after(CoreEvent.Disconnected(pc, DisconnectReason.LOST))
        for (ended in listOf(taken, lost)) {
            val after = ended.through(CoreEvent.Connecting(pc, SessionWant(viewPhone = true)), CoreEvent.Connected(pc, home))
            assertEquals(Phase.ENDED, after.phase)
            assertEquals(ended.ending, after.ending)
            assertEquals("al pedirlo, sí", Phase.PREPARING, ended.searching().after(CoreEvent.Connected(pc, home)).phase)
        }
    }

    @Test
    fun la_cuenta_atras_se_ve_y_se_quita_al_cancelarla() {
        val soon = live.after(CoreEvent.PowerCountdown(pc, PowerAction.LOCK, 9))
        assertEquals(PowerAction.LOCK to 9, soon.countdown)
        assertEquals(8, soon.after(CoreEvent.PowerCountdown(pc, PowerAction.LOCK, 8)).countdown?.second)
        assertNull(soon.after(CoreEvent.PowerCountdown(pc, PowerAction.LOCK, 0)).countdown)
        assertNull(soon.after(CoreEvent.CancelPower(pc)).countdown)
    }

    @Test
    fun dejar_de_verlo_a_proposito_o_el_final_del_otro_sentido_no_terminan_la_sesion() {
        for (event in listOf(
            CoreEvent.StreamEnded(pc, StreamKind.PC_SCREEN, StreamEndReason.REQUESTED),
            CoreEvent.StreamEnded(pc, StreamKind.PHONE_SCREEN, StreamEndReason.STOPPED_LOCALLY),
        )) assertEquals(live, live.after(event))
    }

    @Test
    fun al_volver_del_fondo_espera_la_imagen_nueva() {
        val back = live.withoutPicture()
        assertEquals(Phase.PREPARING, back.phase)
        assertTrue(back.returning)
        assertEquals(Phase.LIVE, back.after(CoreEvent.FirstFrame(pc)).phase)
        assertFalse(back.after(CoreEvent.FirstFrame(pc)).returning)
        assertFalse("reintentar es empezar", back.searching().after(CoreEvent.Connected(pc, home)).returning)
        val cut = live.after(CoreEvent.Interrupted(pc)).withoutPicture()
        assertEquals(Phase.PREPARING, cut.after(CoreEvent.Connected(pc, home)).phase)
    }
}
