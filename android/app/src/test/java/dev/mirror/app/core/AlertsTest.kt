package dev.mirror.app.core

import dev.mirror.app.session.FakeCore
import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** El camino de una notificación entre el oyente de Android y el núcleo, con PC de distintas versiones. */
@OptIn(ExperimentalCoroutinesApi::class)
class AlertsTest {
    @get:Rule val folder = TemporaryFolder()
    private val core = FakeCore()
    private val settings = MutableStateFlow(AppSettings(alerts = true))
    private val allowed = MutableStateFlow(setOf("pc"))
    private lateinit var notes: Stored<Notes>

    /** Cada vez que se pide mantener despierto el celular o se le deja dormir. */
    private var awake = false

    /** [versions]: lo que ya se sabía de cada PC. */
    private fun TestScope.start(vararg versions: Pair<String, String> = arrayOf("pc" to "0.5.0")): Alerts {
        val thread = StandardTestDispatcher(testScheduler)
        notes = Stored(File(folder.root, "notas.json"), Notes.serializer(), Notes(versions = versions.toMap()), backgroundScope, thread)
        val alerts = Alerts(core, "com.getslipcast.app", settings, settings::update, allowed, notes, backgroundScope, { currentTime }, { awake = it }, thread)
        runCurrent()
        return alerts
    }

    private fun notice(key: String = "a", app: String = "com.ejemplo", text: String = "Hola") = PhoneNotice(key, app, "Ejemplo", "Ana", text)

    private fun TestScope.post(alerts: Alerts, notice: PhoneNotice) {
        alerts.posted { notice }
        runCurrent()
    }

    /** Lo que se le pidió al núcleo desde la última vez. */
    private fun asked(): List<CoreCommand> = core.sent.map { (it as FakeCore.Command).command }.also { core.sent.clear() }

    private fun shown(pc: String = "pc", key: String = "a", text: String = "Hola") =
        CoreCommand.Alert(pc, alertKey(key), "com.ejemplo", "Ejemplo", "Ana", text)

    private fun state(version: String) =
        HostState(DeviceKind.PC, "PC", version, userSession = true, locked = false, busy = false, macs = emptyList(), wakeReady = true, remoteReady = false, codecs = emptyList())

    private fun TestScope.answer(alerts: Alerts, pc: String, version: String) {
        alerts.on(CoreEvent.Presence(pc, Reachability.LOCAL, state(version)))
        runCurrent()
    }

    @Test
    fun va_a_todos_los_pc_que_pueden_ver_el_celular_y_a_ninguno_mas() = runTest {
        allowed.value = setOf("pc", "oficina")
        val alerts = start("pc" to "0.5.0", "oficina" to "0.6.1", "vecino" to "0.5.0")
        post(alerts, notice())
        assertEquals(listOf(shown(), shown("oficina")), asked())
        alerts.removed("a")
        runCurrent()
        assertEquals(listOf("pc", "oficina").map { CoreCommand.AlertGone(it, alertKey("a")) }, asked())
    }

    @Test
    fun apagadas_o_sin_ningun_pc_permitido_ni_se_leen() = runTest {
        val alerts = start()
        settings.value = AppSettings(alerts = false)
        runCurrent()
        alerts.posted { error("lo que dicen es de la persona") }
        settings.value = AppSettings(alerts = true)
        allowed.value = emptySet()
        runCurrent()
        assertFalse("sin nadie que las reciba no están encendidas", alerts.view.value.on)
        alerts.posted { error("lo que dicen es de la persona") }
        runCurrent()
        assertEquals(emptyList<CoreCommand>(), asked())
    }

    // --- Versiones ---

    /** Una 0.4 no sabría leerla ni contestar, y el celular insistiría en vano con cada una. */
    @Test
    fun a_un_pc_con_una_version_anterior_no_se_le_manda_nada_y_se_dice() = runTest {
        val alerts = start("pc" to "0.4.4")
        assertEquals(setOf("pc"), alerts.view.value.outdated)
        assertEquals("por si ya lo actualizaron", listOf(CoreCommand.Probe("pc")), asked())
        post(alerts, notice())
        assertEquals(emptyList<CoreCommand>(), asked())
        assertEquals("tampoco sale en la lista", emptyMap<String, String>(), alerts.view.value.apps)
        // Al rato se le vuelve a preguntar.
        advanceTimeBy(61 * 60_000L)
        post(alerts, notice("b"))
        assertEquals(listOf(CoreCommand.Probe("pc")), asked())
        answer(alerts, "pc", "0.5.0")
        assertEquals(emptySet<String>(), alerts.view.value.outdated)
        post(alerts, notice("c"))
        assertEquals(listOf(shown(key = "c")), asked())
    }

    @Test
    fun del_que_no_se_sabe_la_version_se_pregunta_y_se_espera_la_respuesta() = runTest {
        val alerts = start(*emptyArray())
        assertEquals("nada más encenderlas", listOf(CoreCommand.Probe("pc")), asked())
        advanceTimeBy(60 * 60_000L)
        post(alerts, notice())
        assertEquals(listOf(CoreCommand.Probe("pc")), asked())
        answer(alerts, "pc", "0.5.0")
        assertEquals("esperaba a que contestara", listOf(shown()), asked())
        assertEquals("se recuerda", mapOf("pc" to "0.5.0"), notes.value.versions)
    }

    @Test
    fun el_que_no_contesta_no_retrasa_a_los_demas_mas_de_tres_segundos() = runTest {
        allowed.value = setOf("pc", "apagado")
        val alerts = start("pc" to "0.5.0")
        advanceTimeBy(60 * 60_000L)
        asked()
        post(alerts, notice())
        assertEquals(listOf(CoreCommand.Probe("apagado")), asked())
        advanceTimeBy(3_001)
        assertEquals(listOf(shown()), asked())
        post(alerts, notice("b"))
        assertEquals("ni se espera otra vez enseguida", listOf(shown(key = "b")), asked())
        // La nube cuenta que volvió: puede que ahora sí conteste.
        val back = CloudMember("apagado", DeviceKind.PC, online = true, lastSeenMs = 0)
        alerts.on(CoreEvent.Cloud(online = true, listOf(back)))
        post(alerts, notice("c"))
        assertEquals(listOf(CoreCommand.Probe("apagado")), asked())
    }

    // --- Lo que elige la persona ---

    @Test
    fun las_que_ya_avisaron_salen_en_la_lista_y_se_pueden_quitar() = runTest {
        val alerts = start()
        post(alerts, notice())
        asked()
        runCurrent()
        assertEquals(mapOf("com.ejemplo" to "Ejemplo"), alerts.view.value.apps)
        settings.value = settings.value.copy(mutedApps = setOf("com.ejemplo"))
        runCurrent()
        assertEquals("la que ya estaba en el PC se retira", listOf(CoreCommand.AlertGone("pc", alertKey("a"))), asked())
        post(alerts, notice("b"))
        assertEquals(emptyList<CoreCommand>(), asked())
        assertEquals("sigue en la lista, para volver a ponerla", setOf("com.ejemplo"), alerts.view.value.apps.keys)
    }

    @Test
    fun apagarlas_retira_del_pc_las_que_hubiera() = runTest {
        val alerts = start()
        post(alerts, notice())
        asked()
        settings.value = settings.value.copy(alerts = false)
        runCurrent()
        assertEquals(listOf(CoreCommand.AlertGone("pc", alertKey("a"))), asked())
    }

    // --- Un PC deja de tener permiso ---

    private fun gone(pc: String, vararg keys: String) = keys.map { CoreCommand.AlertGone(pc, alertKey(it)) }.toSet<CoreCommand>()

    @Test
    fun al_quitarle_el_permiso_al_unico_pc_se_retiran_de_el_todas() = runTest {
        val alerts = start()
        post(alerts, notice())
        post(alerts, notice("b"))
        asked()
        allowed.value = emptySet()
        runCurrent()
        assertEquals(gone("pc", "a", "b"), asked().toSet())
        alerts.removed("a")
        runCurrent()
        assertEquals("allí ya no queda ninguna", emptyList<CoreCommand>(), asked())
        assertTrue("hasta que ese PC lo confirme", awake)
        advanceTimeBy(13_000)
        assertFalse(awake)
    }

    @Test
    fun al_quitarselo_a_uno_de_dos_el_otro_conserva_las_suyas() = runTest {
        allowed.value = setOf("pc", "oficina")
        val alerts = start("pc" to "0.5.0", "oficina" to "0.5.0")
        post(alerts, notice())
        post(alerts, notice("b"))
        asked()
        allowed.value = setOf("pc")
        runCurrent()
        assertEquals(gone("oficina", "a", "b"), asked().toSet())
        alerts.removed("a")
        runCurrent()
        assertEquals(gone("pc", "a"), asked().toSet())
    }

    /** Slipcast ya no sabe qué envió antes de reiniciarse, y en el PC siguen a la vista. */
    @Test
    fun tras_reiniciarse_slipcast_tambien_se_retiran_las_de_antes() = runTest {
        val alerts = start()
        alerts.connected { listOf(notice(), notice("b")) }
        runCurrent()
        assertEquals("no son noticia", emptyList<CoreCommand>(), asked())
        settings.value = settings.value.copy(alerts = false)
        runCurrent()
        assertEquals(gone("pc", "a", "b"), asked().toSet())
    }

    /** Se verían apagadas, y el siguiente PC que se permitiera empezaría a recibirlas sin que nadie lo hubiera querido. */
    @Test
    fun al_quedarse_sin_ningun_pc_se_apagan_de_verdad() = runTest {
        val alerts = start("pc" to "0.5.0", "nuevo" to "0.5.0")
        allowed.value = emptySet()
        runCurrent()
        assertFalse(settings.value.alerts)
        allowed.value = setOf("nuevo")
        runCurrent()
        assertFalse(alerts.view.value.on)
        post(alerts, notice())
        assertEquals(emptyList<CoreCommand>(), asked())
        // Encenderlas después de permitir uno es quererlas.
        settings.value = settings.value.copy(alerts = true)
        runCurrent()
        post(alerts, notice("b"))
        assertEquals(listOf(shown("nuevo", "b")), asked())
    }

    /** Al encender el celular, el almacén de claves puede no contestar todavía, y se sigue sin ninguno. */
    @Test
    fun arrancar_sin_ver_los_pc_no_las_apaga() = runTest {
        allowed.value = emptySet()
        val alerts = start("pc" to "0.5.0")
        runCurrent()
        assertTrue(settings.value.alerts)
        allowed.value = setOf("pc")
        runCurrent()
        assertTrue(alerts.view.value.on)
    }

    // --- Batería ---

    @Test
    fun el_celular_puede_dormir_en_cuanto_el_pc_confirma() = runTest {
        val alerts = start()
        assertFalse(awake)
        post(alerts, notice())
        assertTrue(awake)
        advanceTimeBy(400)
        alerts.on(CoreEvent.AlertEnded("pc", alertKey("a"), ok = true))
        runCurrent()
        assertFalse(awake)
    }

    @Test
    fun si_nadie_confirma_no_se_queda_despierto() = runTest {
        val alerts = start()
        post(alerts, notice())
        advanceTimeBy(11_000)
        assertTrue("el núcleo insiste diez segundos", awake)
        advanceTimeBy(1_500)
        assertFalse(awake)
    }

    @Test
    fun una_que_no_va_al_pc_no_despierta_nada() = runTest {
        val alerts = start()
        post(alerts, notice().copy(silent = true))
        alerts.posted { null }
        alerts.removed("a")
        runCurrent()
        assertFalse(awake)
        assertEquals(emptyList<CoreCommand>(), asked())
    }

    @Test
    fun una_rafaga_sale_entera_a_su_ritmo() = runTest {
        val alerts = start()
        repeat(14) { alerts.posted { notice("$it") } }
        runCurrent()
        assertEquals(AlertPlan.BURST, asked().size)
        advanceTimeBy(4_001)
        assertEquals((10..13).map { shown(key = "$it") }, asked())
    }

    @Test
    fun solo_valen_las_versiones_que_saben_ensenarlas() {
        for (version in listOf("0.5.0", "0.5.1", "0.10.0", "1.0.0")) assertTrue(version, Alerts.shows(version))
        for (version in listOf("0.4.4", "0.4.10", "0.1.0", "", "rara")) assertFalse(version, Alerts.shows(version))
    }
}
