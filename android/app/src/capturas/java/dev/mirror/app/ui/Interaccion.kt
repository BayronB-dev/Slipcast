package dev.mirror.app.ui

import android.Manifest.permission.RECORD_AUDIO
import android.app.Application
import android.content.Intent
import android.provider.Settings
import android.view.ViewTreeObserver
import androidx.activity.BackEventCompat
import androidx.activity.ComponentActivity
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotDisplayed
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasScrollAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isFocused
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.pressKey
import androidx.lifecycle.Lifecycle
import androidx.test.platform.app.InstrumentationRegistry
import com.github.takahirom.roborazzi.captureRoboImage
import dev.mirror.app.control.InputService
import dev.mirror.app.core.AlertsView
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Closures
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Helper
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.Link
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Nearby
import dev.mirror.app.core.Notes
import dev.mirror.app.core.Now
import dev.mirror.app.core.Outdated
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Quality
import dev.mirror.app.core.Refusal
import dev.mirror.app.core.Silence
import dev.mirror.app.core.Stored
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import dev.mirror.app.core.WakeBlock
import dev.mirror.app.core.WakeFailure
import dev.mirror.app.service.Brand
import dev.mirror.app.service.Permission
import dev.mirror.app.service.Permissions
import dev.mirror.app.service.PermissionsState
import dev.mirror.app.ui.componentes.rememberHundido
import dev.mirror.app.ui.helper.FormerHelperScreen
import dev.mirror.app.ui.helper.HelperActions
import dev.mirror.app.ui.helper.HelperRisk
import dev.mirror.app.ui.helper.HelperScreen
import dev.mirror.app.ui.home.HomeActions
import dev.mirror.app.ui.home.HomeScreen
import dev.mirror.app.ui.pair.CableScreen
import dev.mirror.app.ui.pair.CameraAccess
import dev.mirror.app.ui.pair.JoinActions
import dev.mirror.app.ui.pair.JoinScreen
import dev.mirror.app.ui.pair.ScanActions
import dev.mirror.app.ui.pair.ScanContent
import dev.mirror.app.ui.settings.AlertAppsScreen
import dev.mirror.app.ui.settings.PermissionsPlace
import dev.mirror.app.ui.settings.PermissionsScreen
import dev.mirror.app.ui.settings.QuickSpot
import dev.mirror.app.ui.settings.SettingsActions
import dev.mirror.app.ui.settings.SettingsScreen
import dev.mirror.app.ui.theme.MirrorTema
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowSystemClock

/** Lo que pasa al tocar, sin celular. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = "es-w411dp-h914dp-420dpi")
class Interaccion {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()

    private val hecho = mutableListOf<Any>()

    /** Las animaciones sin fin no dejarían la pantalla en reposo: con ellas, el reloj avanza a mano. */
    private fun ver(conEscena: Boolean = true, contenido: @Composable () -> Unit) {
        rule.mainClock.autoAdvance = !conEscena
        rule.setContent { MirrorTema { contenido() } }
        esperar()
    }

    private fun esperar(ms: Long = 1000) {
        // Primero se enteran de lo que cambió la prueba; después corre el tiempo.
        rule.waitForIdle()
        rule.mainClock.advanceTimeBy(ms)
        rule.waitForIdle()
    }

    private fun tocar(texto: String, enDialogo: Boolean = false) {
        if (enDialogo) rule.onNode(hasText(texto) and hasAnyAncestor(isDialog())).performClick() else rule.onNodeWithText(texto).performClick()
        esperar()
    }

    private fun inicio(vista: PcView) = ver {
        HomeScreen(
            vista,
            HomeActions(
                enter = { hecho += "entrar" }, wake = { hecho += "despertar" }, atHome = { hecho += "en casa" }, retry = { hecho += "reintentar" },
                power = { hecho += it }, cancelPower = { hecho += "cancelar" },
            ),
            helpers = false, now = { Now(0, 0) },
        )
    }

    // --- Inicio ---

    @Test
    fun apagar_pregunta_antes_y_bloquear_no() {
        inicio(vista(PcStatus.On(near = true)))
        tocar("Bloquear")
        assertEquals(listOf<Any>(PowerAction.LOCK), hecho)
        tocar("Apagar")
        rule.onNodeWithText("¿Apagar PC de la sala?").assertIsDisplayed()
        assertEquals("todavía no", 1, hecho.size)
        tocar("Cancelar", enDialogo = true)
        rule.onAllNodesWithText("¿Apagar PC de la sala?").assertCountEquals(0)
        assertEquals(1, hecho.size)
        tocar("Apagar")
        tocar("Apagar", enDialogo = true)
        assertEquals(listOf<Any>(PowerAction.LOCK, PowerAction.SHUTDOWN), hecho)
        rule.onAllNodesWithText("¿Apagar PC de la sala?").assertCountEquals(0)
    }

    @Test
    fun avisa_si_apagarlo_no_tiene_vuelta() {
        inicio(vista(PcStatus.On(near = false)).copy(noWayBack = true))
        tocar("Apagar")
        rule.onNodeWithText("Si lo apagas ahora, no podrás encenderlo hasta volver a casa.").assertIsDisplayed()
        tocar("Cancelar", enDialogo = true)
        tocar("Reiniciar")
        rule.onNodeWithText("Se cerrará lo que tenga abierto. Podrás entrar otra vez en un par de minutos.").assertIsDisplayed()
    }

    /** Recién unidos sin cable. No tapa nada: entrar sigue donde estaba. */
    @Test
    fun recien_unidos_se_ofrece_manejar_tambien_el_celular() {
        var ofrece by mutableStateOf(true)
        ver { HomeScreen(vista(PcStatus.On(near = true)), HomeActions(enter = { hecho += "entrar" }, answerControl = { hecho += it }), offerControl = ofrece, now = { Now(0, 0) }) }
        rule.onNodeWithText("¿Manejar también este celular desde PC de la sala?").assertIsDisplayed()
        tocar("Prepararlo")
        tocar("Ahora no")
        tocar("Entrar")
        assertEquals(listOf<Any>(true, false, "entrar"), hecho)
        ofrece = false
        esperar()
        rule.onAllNodesWithText("Prepararlo").assertCountEquals(0)
    }

    @Test
    fun el_boton_principal_sigue_al_estado_sin_moverse_del_sitio() {
        var vista by mutableStateOf(vista(PcStatus.Searching))
        ver { HomeScreen(vista, HomeActions(enter = { hecho += "entrar" }, retry = { hecho += "reintentar" }), now = { Now(0, 0) }) }
        val antes = rule.onNodeWithText("Entrar").fetchSemanticsNode().boundsInRoot
        tocar("Entrar")
        vista = vista(PcStatus.On(near = true))
        esperar()
        assertEquals("al encontrarlo no debe saltar bajo el dedo", antes, rule.onNodeWithText("Entrar").fetchSemanticsNode().boundsInRoot)
        vista = vista(PcStatus.Silent(Silence.MIRROR_CLOSED)).copy(wakeBlock = WakeBlock.NO_HELPER)
        esperar()
        tocar("Reintentar")
        assertEquals(listOf<Any>("entrar", "reintentar"), hecho)
        rule.onAllNodesWithText("Apagar").assertCountEquals(0)
    }

    @Test
    fun de_apagar_se_puede_uno_arrepentir_sin_sesion_abierta() {
        var vista by mutableStateOf(vista(PcStatus.On(near = false)))
        ver { HomeScreen(vista, HomeActions(cancelPower = { hecho += "cancelar" }), now = { Now(0, 0) }) }
        for (paso in listOf(PowerStep.Asked(PowerAction.SHUTDOWN), PowerStep.Accepted(PowerAction.SHUTDOWN))) {
            vista = vista.copy(power = paso)
            esperar()
            rule.onAllNodesWithText("Entrar").assertCountEquals(0)
            rule.onAllNodesWithText("Apagar").assertCountEquals(0)
            tocar("Cancelar")
        }
        assertEquals(listOf<Any>("cancelar", "cancelar"), hecho)
        vista = vista.copy(power = PowerStep.Cancelling(PowerAction.SHUTDOWN))
        esperar()
        rule.onNodeWithText("Cancelando").assertIsDisplayed()
        rule.onAllNodesWithText("Cancelar").assertCountEquals(0)
        vista = vista.copy(power = PowerStep.Refused(PowerAction.SHUTDOWN, Refusal.TOO_LATE))
        esperar()
        rule.onNodeWithText("Ya era tarde para cancelarlo.").assertIsDisplayed()
        // Bloquear es inmediato: ahí no hay nada que cancelar.
        vista = vista.copy(power = PowerStep.Asked(PowerAction.LOCK))
        esperar()
        rule.onNodeWithText("Entrar").assertIsDisplayed()
    }

    /** También cuando el PC ya se despidió y la conexión aún no se ha cerrado. */
    @Test
    fun conectado_siempre_se_puede_cortar() {
        var vista by mutableStateOf(vista(PcStatus.On(near = true)))
        ver { HomeScreen(vista, HomeActions(disconnect = { hecho += "cortar" }), now = { Now(0, 0) }) }
        rule.onAllNodesWithText("Cortar").assertCountEquals(0)
        val estados = listOf(PcStatus.On(near = false), PcStatus.Searching, PcStatus.Off(0), PcStatus.Restarting, PcStatus.Silent(Silence.MIRROR_CLOSED))
        for (estado in estados) for (bloqueo in listOf(null, WakeBlock.NO_HELPER)) {
            vista = vista(estado).copy(connected = true, strangeNetwork = true, wakeBlock = bloqueo)
            esperar()
            tocar("Cortar")
        }
        assertEquals(estados.size * 2, hecho.size)
    }

    /** Está encendido: ni se ofrece despertarlo ni nada que ahora no entendería. */
    @Test
    fun con_otra_version_se_dice_cual_hay_que_actualizar() {
        var vista by mutableStateOf(vista(PcStatus.OtherVersion(Outdated.OTHER)))
        ver { HomeScreen(vista, HomeActions(retry = { hecho += "reintentar" }), now = { Now(0, 0) }) }
        rule.onNodeWithText("Tu PC tiene una versión antigua de Slipcast", substring = true).assertIsDisplayed()
        for (algo in listOf("Entrar", "Despertar", "Apagar")) rule.onAllNodesWithText(algo).assertCountEquals(0)
        tocar("Reintentar")
        assertEquals(listOf<Any>("reintentar"), hecho)
        vista = vista.copy(status = PcStatus.OtherVersion(Outdated.THIS))
        esperar()
        rule.onNodeWithText("Conecta este celular con el cable", substring = true).assertIsDisplayed()
    }

    // --- Encender ---

    @Test
    fun solo_ofrece_despertar_si_puede_servir() {
        var vista by mutableStateOf(vista(PcStatus.Off(0)))
        ver {
            HomeScreen(
                vista, HomeActions(wake = { hecho += "despertar" }, atHome = { hecho += "en casa" }, retry = { hecho += "reintentar" }),
                helpers = true, now = { Now(0, 0) },
            )
        }
        tocar("Despertar")
        // Callado sin saber por qué: puede estar apagado, o ser la red.
        vista = vista(PcStatus.Silent(Silence.HOUSE_ALIVE))
        esperar()
        tocar("Despertar")
        tocar("Reintentar")
        assertEquals(listOf<Any>("despertar", "despertar", "reintentar"), hecho)

        for ((bloqueo, explicacion) in listOf(
            WakeBlock.NO_HELPER to "Desde fuera hace falta un ayudante", WakeBlock.HELPER_OFFLINE to "Tu ayudante no está en línea",
            WakeBlock.HELPER_UNABLE to "ahora no puede encenderlo", WakeBlock.HELPER_UNKNOWN to "Buscando a tu ayudante",
            WakeBlock.NO_ADDRESS to "conectado al router con un cable de red",
        )) {
            vista = vista(PcStatus.Off(0)).copy(wakeBlock = bloqueo)
            esperar()
            rule.onNodeWithText(explicacion, substring = true).assertIsDisplayed()
            rule.onAllNodesWithText("Despertar").assertCountEquals(0)
            rule.onAllNodesWithText("Estoy en casa").assertCountEquals(0)
        }
        // Un Wi-Fi que no se reconoce: solo el usuario sabe si es que cambió de router.
        vista = vista(PcStatus.Off(0)).copy(wakeBlock = WakeBlock.NO_HELPER, strangeNetwork = true)
        esperar()
        rule.onNodeWithText("Este no parece el Wi-Fi de tu casa", substring = true).assertIsDisplayed()
        tocar("Estoy en casa")
        assertEquals("en casa", hecho.last())
    }

    /** El usuario no tiene un equipo que se quede encendido en casa: ofrecérselo solo confundiría. */
    @Test
    fun sin_ayudantes_ninguna_pantalla_los_menciona() {
        var vista by mutableStateOf(vista(PcStatus.Off(0)).copy(wakeBlock = WakeBlock.NO_HELPER))
        ver { HomeScreen(vista, HomeActions(), helpers = false, now = { Now(0, 0) }) }
        rule.onNodeWithText("Para encenderlo, conéctate al Wi-Fi de tu casa.").assertIsDisplayed()
        rule.onAllNodesWithText("yudante", substring = true).assertCountEquals(0)
        vista = vista.copy(strangeNetwork = true)
        esperar()
        rule.onNodeWithText("el PC solo se puede encender desde allí", substring = true).assertIsDisplayed()
        rule.onAllNodesWithText("yudante", substring = true).assertCountEquals(0)
    }

    @Test
    fun si_no_desperto_dice_que_revisar() {
        inicio(vista(PcStatus.Off(0)).copy(wakeFailure = WakeFailure.NO_ANSWER))
        rule.onNodeWithText("Todavía no contesta. Si el PC no arranca, revisa esto:").assertExists()
        for (algo in listOf("corriente", "corte de luz", "cable de red", "mira los pasos en Slipcast, Ajustes, Encendido")) {
            rule.onNodeWithText(algo, substring = true).assertExists(algo)
        }
        // El usuario no quiere que el PC se encienda solo cuando vuelve la luz.
        rule.onAllNodesWithText("Restore AC", substring = true).assertCountEquals(0)
        rule.onAllNodesWithText("ErP", substring = true).assertCountEquals(0)
        rule.onAllNodesWithText("Wi-Fi de tu casa", substring = true).assertCountEquals(0)
        rule.onNodeWithText("Despertar").assertIsDisplayed()
    }

    /** Con una VPN que se lo lleva todo, Android no deja enviar nada por el Wi-Fi. */
    @Test
    fun si_la_senal_no_salio_dice_que_mirar() {
        inicio(vista(PcStatus.Off(0)).copy(wakeFailure = WakeFailure.UNSENT))
        rule.onNodeWithText("si usas una VPN, apágala", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Despertar").assertIsDisplayed()
    }

    /** A quien tiene la hora muy distinta el PC no le obedece, y desde aquí solo se ve que no contesta. */
    @Test
    fun si_el_pc_no_obedece_dice_que_mirar_la_hora() {
        inicio(vista(PcStatus.On(near = true)).copy(power = PowerStep.Refused(PowerAction.SHUTDOWN, Refusal.NO_ANSWER)))
        rule.onNodeWithText("la hora", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Apagar").assertIsDisplayed()
    }

    @Test
    fun con_el_pc_encendido_avisa_de_que_falta_el_ayudante() {
        var vista by mutableStateOf(vista(PcStatus.On(near = true)).copy(helpers = mapOf("w" to Helper.OFFLINE)))
        ver { HomeScreen(vista, HomeActions(), cannotControl = true, now = { Now(0, 0) }) }
        rule.onNodeWithText("Tu ayudante no está en línea. Fuera de casa no podrías encender el PC.").assertIsDisplayed()
        vista = vista.copy(helpers = mapOf("w" to Helper.ONLINE))
        esperar()
        rule.onAllNodesWithText("Tu ayudante", substring = true).assertCountEquals(0)
        rule.onNodeWithText("activa Slipcast en Accesibilidad", substring = true).assertIsDisplayed()
    }

    @Test
    fun ofrece_entrar_al_abrir_sin_tapar_lo_que_urge() {
        var sinAccesibilidad by mutableStateOf(false)
        ver {
            HomeScreen(
                vista(PcStatus.On(near = true)), HomeActions(enter = { hecho += "entrar" }, answerOffer = { hecho += it }),
                cannotControl = sinAccesibilidad, offerEnter = true, now = { Now(0, 0) },
            )
        }
        rule.onNodeWithText("Entrar").assertIsDisplayed()
        tocar("Activar")
        tocar("No")
        assertEquals(listOf<Any>(true, false), hecho)
        sinAccesibilidad = true
        esperar()
        rule.onAllNodesWithText("Activar").assertCountEquals(0)
        rule.onNodeWithText("activa Slipcast en Accesibilidad", substring = true).assertIsDisplayed()
    }

    /** Solo cabe uno: primero, lo que impide usarlo; al final, lo que solo se ofrece. */
    @Test
    fun los_avisos_del_inicio_salen_de_uno_en_uno_y_en_su_orden() {
        var quedan by mutableIntStateOf(6)
        ver {
            HomeScreen(
                vista(PcStatus.On(near = true, noPicture = quedan > 5)), HomeActions(), cannotControl = quedan > 4, cannotShow = quedan > 3, closed = quedan > 2,
                newVersion = if (quedan > 1) ({ UpdateNotice(Update.Offered(later = false), UpdateActions(), it) }) else null, offerEnter = quedan > 0, now = { Now(0, 0) },
            )
        }
        val avisos = listOf(
            "Este PC no puede mostrar su pantalla aquí. Abre Slipcast en el PC para saber por qué.",
            "Para manejar este celular desde el PC, activa Slipcast en Accesibilidad.",
            "Para ver este celular desde el PC falta un permiso. Toca aquí para darlo.",
            "Este celular cerró Slipcast y tu PC no podía encontrarlo. Toca aquí para evitarlo.",
            "Tu PC tiene una versión más nueva de Slipcast",
            "Slipcast puede entrar a tu PC en cuanto lo abras. Se cambia en Ajustes.",
        )
        for (aviso in avisos) {
            assertEquals(listOf(aviso), avisos.filter { rule.onAllNodesWithText(it, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() })
            quedan--
            esperar()
        }
        assertTrue(avisos.none { rule.onAllNodesWithText(it, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() })
    }

    @Test
    fun si_el_pc_olvido_este_celular_solo_se_ofrece_unirlos_otra_vez() {
        ver { HomeScreen(vista(PcStatus.Silent(Silence.FORGOTTEN)), HomeActions(join = { hecho += "unir" }), now = { Now(0, 0) }) }
        rule.onNodeWithText("Este celular ya no está unido a tu PC. Vuelve a unirlos para entrar.").assertIsDisplayed()
        for (algo in listOf("Entrar", "Despertar", "Reintentar")) rule.onAllNodesWithText(algo).assertCountEquals(0)
        tocar("Unir otra vez")
        assertEquals(listOf<Any>("unir"), hecho)
    }

    // --- La versión nueva ---

    private var version by mutableStateOf<Update>(Update.Offered(later = false))
    private var consejo by mutableStateOf<String?>(null)

    private fun versionNueva(enAjustes: Boolean = false) = ver(conEscena = false) {
        UpdateNotice(
            version, UpdateActions({ hecho += "actualizar" }, { hecho += "cancelar" }, { hecho += "ahora no" }, { hecho += "permitir" }, { hecho += "contestar" }),
            advice = consejo, inSettings = enAjustes,
        )
    }

    /** Lo que se lee y lo que hace cada botón, en orden. */
    private fun dice(paso: Update, vararg textos: String, botones: List<Pair<String, String>>) {
        version = paso
        hecho.clear()
        esperar()
        for (texto in textos) rule.onNodeWithText(texto, useUnmergedTree = true).assertIsDisplayed()
        rule.onAllNodes(hasClickAction()).assertCountEquals(botones.size)
        for ((nombre, _) in botones) tocar(nombre)
        assertEquals("$paso", botones.map { it.second }, hecho.toList())
    }

    @Test
    fun la_version_nueva_dice_en_cada_paso_que_pasa_y_que_se_puede_hacer() {
        versionNueva()
        val seguir = "Actualizar" to "actualizar"
        val luego = "Ahora no" to "ahora no"
        dice(Update.Offered(later = false), "Tu PC tiene una versión más nueva de Slipcast", "Ponla también aquí. Tarda menos de un minuto.", botones = listOf(seguir, luego))
        dice(Update.Fetching(0, 0), "Trayendo la versión nueva desde tu PC", botones = listOf("Cancelar" to "cancelar"))
        dice(Update.Fetching(5_600_000, 13_830_000), "6 de 14 MB", botones = listOf("Cancelar" to "cancelar"))
        dice(Update.Permission(tried = false), "Falta un permiso", botones = listOf("Abrir el permiso" to "permitir", luego))
        rule.onAllNodesWithText("Slipcast se cerrará al activarlo", substring = true, useUnmergedTree = true).assertCountEquals(0)
        dice(Update.Installing, "Slipcast se cerrará un momento para actualizarse.", botones = emptyList())
        dice(Update.Confirm(Intent()), "Slipcast se cerrará un momento para actualizarse.", botones = listOf("Actualizar" to "contestar", luego))
        dice(Update.Failed(UpdateProblem.PC_GONE), "Tu PC dejó de responder", "Inténtalo cuando esté encendido.", botones = listOf(seguir, luego))
        dice(Update.Failed(UpdateProblem.CUT), "Se cortó la conexión con tu PC", "La versión nueva no llegó. Toca Actualizar para traerla otra vez.", botones = listOf(seguir, luego))
        dice(Update.Failed(UpdateProblem.NO_SPACE), "Falta espacio en el celular", "Libera 100 MB y vuelve a intentarlo.", botones = listOf(seguir, luego))
        dice(Update.Failed(UpdateProblem.REFUSED), "No se instaló", "Puedes hacerlo cuando quieras.", botones = listOf(seguir, luego))
        // Queda el cable: repetirlo aquí no serviría.
        val vale = listOf("Entendido" to "ahora no")
        dice(Update.Failed(UpdateProblem.BLOCKED), "Este celular no deja instalar apps de fuera de la tienda", "Para actualizar Slipcast, conéctalo por cable a tu PC.", botones = vale)
        dice(Update.Failed(UpdateProblem.UNKNOWN), "Android no dejó instalar la versión nueva", "Conecta el celular por cable a tu PC para actualizarlo.", botones = vale)
    }

    /** En un Samsung el cable tampoco sirve hasta que se apaga eso, y entonces ya no hace falta. */
    @Test
    fun donde_la_marca_lo_impide_dice_como_quitarlo() {
        consejo = SAMSUNG.update
        versionNueva()
        val luego = "Ahora no" to "ahora no"
        for (why in listOf(UpdateProblem.BLOCKED, UpdateProblem.UNKNOWN)) dice(Update.Failed(why), consejo!!, botones = listOf("Actualizar" to "actualizar", luego))
        dice(Update.Permission(tried = false), "Falta un permiso", botones = listOf("Abrir el permiso" to "permitir", luego))
        dice(Update.Permission(tried = true), "Este celular no deja instalar apps de fuera de la tienda", consejo!!, botones = listOf("Actualizar" to "permitir", luego))
        consejo = null
        dice(Update.Permission(tried = true), "Falta un permiso", botones = listOf("Abrir el permiso" to "permitir", luego))
    }

    @Test
    fun en_ajustes_la_version_nueva_se_ofrece_siempre() {
        versionNueva(enAjustes = true)
        dice(Update.Offered(later = true), "Tu PC tiene una versión más nueva de Slipcast", botones = listOf("Actualizar" to "actualizar"))
    }

    @Test
    fun talkback_encuentra_titulos_y_nombres() {
        inicio(vista(PcStatus.On(near = true)))
        rule.onNodeWithContentDescription("Ajustes").assertIsDisplayed()
        rule.onNode(isHeading() and hasText("PC de la sala")).assertIsDisplayed()
        // El cambio de estado se lee solo, sin tocar nada.
        rule.onNode(hasText("Despierto, en casa") and SemanticsMatcher.keyIsDefined(SemanticsProperties.LiveRegion)).assertIsDisplayed()
    }

    // --- Atrás ---

    @Composable
    private fun Lugares(lugares: SnapshotStateList<Place>) =
        BackAndForth(lugares, { lugares.removeAt(lugares.lastIndex) }) { Text(it.name) }

    @Test
    fun avanzar_muestra_la_pantalla_nueva() {
        val lugares = mutableStateListOf(Place.ROOT)
        ver { Lugares(lugares) }
        for (lugar in listOf(Place.SETTINGS, Place.PERMISSIONS)) {
            lugares += lugar
            esperar()
            rule.onNodeWithText(lugar.name).assertIsDisplayed()
        }
        rule.onAllNodesWithText(Place.ROOT.name).assertCountEquals(0)
    }

    @Test
    fun atras_vuelve_y_en_la_primera_deja_salir() {
        val lugares = mutableStateListOf(Place.ROOT, Place.SETTINGS, Place.PERMISSIONS)
        ver { Lugares(lugares) }
        val atras = rule.activity.onBackPressedDispatcher
        for (esperado in listOf(Place.SETTINGS, Place.ROOT)) {
            assertTrue(atras.hasEnabledCallbacks())
            rule.runOnUiThread { atras.onBackPressed() }
            esperar()
            rule.onNodeWithText(esperado.name).assertIsDisplayed()
            assertEquals(esperado, lugares.last())
        }
        assertFalse("el sistema debe poder cerrar la app con su propia animación", atras.hasEnabledCallbacks())
        rule.onAllNodesWithText(Place.SETTINGS.name).assertCountEquals(0)
    }

    @Test
    fun el_gesto_de_atras_se_puede_arrepentir() {
        val lugares = mutableStateListOf(Place.ROOT, Place.SETTINGS)
        ver { Lugares(lugares) }
        val atras = rule.activity.onBackPressedDispatcher
        fun gesto(avance: Float) = BackEventCompat(0f, 500f, avance, BackEventCompat.EDGE_LEFT)
        rule.runOnUiThread { atras.dispatchOnBackStarted(gesto(0f)) }
        esperar(50)
        rule.runOnUiThread { atras.dispatchOnBackProgressed(gesto(0.4f)) }
        esperar(50)
        rule.onNodeWithText(Place.ROOT.name).assertExists("se asoma la pantalla anterior")
        rule.onNodeWithText(Place.SETTINGS.name).assertExists()
        rule.runOnUiThread { atras.dispatchOnBackCancelled() }
        esperar()
        assertEquals(Place.SETTINGS, lugares.last())
        rule.onNodeWithText(Place.SETTINGS.name).assertIsDisplayed()
        rule.onAllNodesWithText(Place.ROOT.name).assertCountEquals(0)

        rule.runOnUiThread { atras.dispatchOnBackStarted(gesto(0f)) }
        esperar(50)
        rule.runOnUiThread { atras.dispatchOnBackProgressed(gesto(0.7f)) }
        esperar(50)
        rule.runOnUiThread { atras.onBackPressed() }
        esperar()
        rule.onNodeWithText(Place.ROOT.name).assertIsDisplayed()
        rule.onAllNodesWithText(Place.SETTINGS.name).assertCountEquals(0)
    }

    /**
     * Esté donde esté quien usa el celular: con la cámara, siguiendo los pasos del cable o en otra cosa. Algunas
     * fallan tan pronto que no se llega a ver que empezaron.
     */
    @Test
    fun una_union_se_ve_siempre_en_su_pantalla() {
        val lugares = mutableStateListOf(Place.ROOT)
        var primera by mutableStateOf(Place.ROOT)
        var estado by mutableStateOf<Pairing>(Pairing.Idle)
        ver { FollowUnion(estado, listOf(primera) + lugares.drop(1), lugares) {} }
        val (inicio, unir) = Place.ROOT to Place.JOIN
        for (seVeEmpezar in listOf(true, false)) for ((desde, camino, hasta) in listOf(
            Triple(unir, listOf(inicio), listOf(inicio)),
            Triple(unir, listOf(inicio, Place.SCAN), listOf(inicio)),
            Triple(unir, listOf(inicio, Place.CABLE), listOf(inicio)),
            Triple(unir, listOf(inicio, Place.SETTINGS), listOf(inicio)),
            Triple(inicio, listOf(inicio), listOf(inicio, unir)),
            Triple(inicio, listOf(inicio, Place.SETTINGS, unir, Place.SCAN), listOf(inicio, Place.SETTINGS, unir)),
            Triple(inicio, listOf(inicio, Place.SETTINGS, Place.PERMISSIONS), listOf(inicio, Place.SETTINGS, Place.PERMISSIONS, unir)),
        )) {
            estado = Pairing.Idle
            primera = desde
            lugares.clear()
            lugares += camino
            esperar()
            if (seVeEmpezar) {
                estado = Pairing.Joining
                esperar()
                assertEquals("$desde, $camino", hasta, lugares.toList())
            }
            estado = Pairing.Failed(PairingError.DECLINED)
            esperar()
            assertEquals("el motivo se lee ahí mismo", hasta, lugares.toList())
        }
    }

    @Test
    fun al_unirse_por_el_cable_se_ve_y_se_acaba_en_el_inicio() {
        val lugares = mutableStateListOf(Place.ROOT, Place.SETTINGS)
        var estado by mutableStateOf<Pairing>(Pairing.Idle)
        ver {
            FollowUnion(estado, lugares, lugares) { estado = Pairing.Idle }
            Lugares(lugares)
        }
        estado = Pairing.Joined(PC)
        esperar(700)
        rule.onNodeWithText(Place.JOIN.name).assertIsDisplayed()
        esperar(3000)
        rule.onNodeWithText(Place.ROOT.name).assertIsDisplayed()
        assertEquals(listOf(Place.ROOT), lugares.toList())
        assertEquals("ya se vio", Pairing.Idle, estado)
    }

    // --- Las piezas ---

    /** Dentro de algo que se desplaza, Android avisa del toque corto cuando el dedo ya se levantó. */
    @Test
    fun un_toque_muy_corto_tambien_hunde_la_pieza() {
        val toques = MutableInteractionSource()
        var hundido = { 0f }
        ver { hundido = rememberHundido(toques) }
        val toque = PressInteraction.Press(Offset.Zero)
        toques.tryEmit(toque)
        toques.tryEmit(PressInteraction.Release(toque))
        val vista = List(60) {
            rule.mainClock.advanceTimeByFrame()
            hundido()
        }
        assertEquals("llega al fondo", 1f, vista.max(), 0.01f)
        assertTrue("rebota", vista.min() < -0.05f)
        esperar()
        assertEquals("y vuelve a su sitio", 0f, hundido(), 0.01f)
    }

    // --- La cámara ---

    @Test
    fun cada_situacion_de_la_camara_dice_que_hacer() {
        var acceso by mutableStateOf(CameraAccess.ASK)
        ver { ScanContent(acceso, null, false, { hecho += acceso }, ScanActions()) {} }
        tocar("Permitir la cámara")
        acceso = CameraAccess.BLOCKED
        esperar()
        tocar("Abrir los permisos")
        acceso = CameraAccess.BROKEN
        esperar()
        tocar("Reintentar")
        assertEquals(listOf<Any>(CameraAccess.ASK, CameraAccess.BLOCKED, CameraAccess.BROKEN), hecho)
    }

    @Test
    fun con_la_guia_de_su_marca_el_cable_lleva_a_los_ajustes() {
        var guia by mutableStateOf(listOf("Toca siete veces la versión.", "Activa la depuración."))
        ver { CableScreen({}, {}, guide = guia, onSettings = { hecho += "ajustes" }) }
        for (paso in guia) rule.onNodeWithText(paso).assertExists()
        rule.onAllNodesWithText("Número de compilación", substring = true).assertCountEquals(0)
        rule.onNodeWithText("pulsa Preparar por cable", substring = true).assertExists()
        rule.onNodeWithText("Abrir los ajustes").performScrollTo().performClick()
        esperar()
        assertEquals(listOf<Any>("ajustes"), hecho)
        // Un Motorola sigue viendo lo de siempre.
        guia = emptyList()
        esperar()
        rule.onNodeWithText("Número de compilación", substring = true).assertExists()
        rule.onAllNodesWithText("Abrir los ajustes").assertCountEquals(0)
    }

    /** Una tableta puede no tenerla: ninguna pantalla debe mandar a buscarla. */
    @Test
    fun sin_camara_no_se_habla_del_codigo() {
        var cerca by mutableStateOf(Nearby(true))
        var cable by mutableStateOf(false)
        ver { if (cable) CableScreen({}, null) else JoinScreen(Pairing.Idle, cerca, JoinActions(join = { hecho += it.name }, cable = { hecho += "cable" }), canScan = false) }
        tocar("Usar el cable USB")
        rule.onAllNodesWithText("código", substring = true).assertCountEquals(0)
        cerca = Nearby(true, listOf(NearPc(PC.name, "a")))
        esperar()
        tocar("Unir con PC de la sala")
        tocar("Usar el cable USB")
        rule.onAllNodesWithText("código", substring = true).assertCountEquals(0)
        cable = true
        esperar()
        rule.onAllNodesWithText("código", substring = true).assertCountEquals(0)
        assertEquals(listOf<Any>("cable", PC.name, "cable"), hecho)
    }

    // --- Ajustes ---

    @Test
    fun los_ajustes_cambian_al_tocar_la_fila_entera() {
        var ajustes by mutableStateOf(AppSettings())
        ver(conEscena = false) { SettingsScreen(ajustes, listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 0, "0.1.0", SettingsActions(update = { cambio -> ajustes = cambio(ajustes) }, forget = { hecho += it })) }
        rule.onNodeWithText("Sonido del PC").assertIsOn()
        tocar("Sonido del PC")
        rule.onNodeWithText("Sonido del PC").assertIsOff()
        assertFalse(ajustes.audio)
        tocar("Nítida")
        rule.onNodeWithText("Nítida").assertIsSelected()
        assertEquals(Quality.SHARP, ajustes.quality)
        tocar("Toque directo")
        rule.onAllNodesWithText("Velocidad del cursor").assertCountEquals(0)

        rule.onNodeWithContentDescription("Olvidar PC de la sala").performScrollTo().performClick()
        esperar()
        assertTrue("primero pregunta", hecho.isEmpty())
        tocar("Olvidar", enDialogo = true)
        assertEquals(listOf<Any>(PC.id), hecho)
    }

    /** Un permiso por PC. Los ayudantes que presentó un PC no ven nada, y no salen. */
    @Test
    fun cada_pc_tiene_su_permiso() {
        val portatil = PC.copy(id = "b", name = "Portátil")
        val televisor = Peer("w", DeviceKind.WATCHER, "Televisor", via = PC.id)
        var pueden by mutableStateOf(setOf(PC.id))
        ver(conEscena = false) {
            SettingsScreen(
                AppSettings(), listOf(PC, portatil, televisor), pueden, PC.id, emptyMap(), "moto g(60)", 0, "0.1.0",
                SettingsActions(allow = { id, si -> pueden = if (si) pueden + id else pueden - id }),
            )
        }
        fun permiso(nombre: String) = rule.onNode(hasText(nombre) and hasText("Puede ver y manejar este celular"))
        permiso("PC de la sala").performScrollTo().assertIsOn().performClick()
        esperar()
        permiso("PC de la sala").assertIsOff()
        permiso("Portátil").performScrollTo().assertIsOff().performClick()
        esperar()
        assertEquals(setOf("b"), pueden)
        rule.onAllNodesWithText("Puede ver y manejar este celular").assertCountEquals(2)
    }

    @Test
    fun entrar_con_un_toque_dice_lo_que_ya_esta_y_como_poner_lo_demas() {
        var ajustes by mutableStateOf(AppSettings())
        var sitio by mutableStateOf(QuickSpot.OFFERED)
        ver(conEscena = false) {
            SettingsScreen(
                ajustes, listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 0, "0.1.0",
                SettingsActions(update = { ajustes = it(ajustes) }, placeTile = { hecho += "botón" }, placeWidget = { hecho += "widget" }), tile = sitio, widget = sitio,
            )
        }
        tocar("Entrar al abrir")
        assertTrue(ajustes.enterOnOpen)
        tocar("Botón en los ajustes rápidos")
        tocar("Widget en la pantalla de inicio")
        assertEquals(listOf<Any>("botón", "widget"), hecho)
        sitio = QuickSpot.PLACED
        esperar()
        rule.onAllNodesWithText("Ya está puesto.").assertCountEquals(2)
        tocar("Botón en los ajustes rápidos")
        assertEquals("si lo quitaste, vuelve a ofrecerse", "botón", hecho.last())
        sitio = QuickSpot.BY_HAND
        esperar()
        rule.onNodeWithText("Abre los ajustes rápidos, toca el lápiz y arrastra Slipcast hasta tus botones.").assertIsDisplayed()
        rule.onNodeWithText("Mantén pulsada la pantalla de inicio, toca Widgets y elige Slipcast.").assertIsDisplayed()
        assertEquals("a mano no hay nada que tocar aquí", 3, hecho.size.also { tocar("Widget en la pantalla de inicio") })
        assertEquals(3, hecho.size)
    }

    @Test
    fun el_nombre_vacio_vuelve_al_del_modelo() {
        var ajustes by mutableStateOf(AppSettings(deviceName = "Mi celular"))
        ver(conEscena = false) { SettingsScreen(ajustes, listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 0, "0.1.0", SettingsActions(update = { cambio -> ajustes = cambio(ajustes) })) }
        fun cambiar(actual: String, nuevo: String) {
            rule.onNodeWithText(actual).performScrollTo().performClick()
            esperar()
            val campo = rule.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.EditableText))
            campo.assertIsFocused()
            campo.performTextClearance()
            campo.performTextInput(nuevo)
            tocar("Guardar", enDialogo = true)
        }
        cambiar("Mi celular", "  Celular de Ñandú ")
        assertEquals("Celular de Ñandú", ajustes.deviceName)
        cambiar("Celular de Ñandú", " ")
        assertEquals("", ajustes.deviceName)
        cambiar("moto g(60)", "moto g(60)")
        assertEquals("si no lo cambió, seguirá al modelo", "", ajustes.deviceName)
    }

    @Test
    fun el_ayudante_se_ve_en_ajustes_pero_no_se_puede_olvidar_desde_aqui() {
        val televisor = Peer("w", DeviceKind.WATCHER, "Televisor", via = PC.id)
        var estado by mutableStateOf(Helper.ONLINE)
        ver(conEscena = false) {
            SettingsScreen(AppSettings(), listOf(PC, televisor), setOf(PC.id), PC.id, mapOf("w" to estado), "moto g(60)", 0, "0.1.0", SettingsActions())
        }
        rule.onNodeWithText("Ayudante, en línea", substring = true).assertExists()
        rule.onAllNodesWithText("Usar como ayudante").assertCountEquals(0)
        rule.onNodeWithContentDescription("Olvidar PC de la sala").assertExists()
        rule.onAllNodesWithContentDescription("Olvidar Televisor").assertCountEquals(0)
        estado = Helper.OFFLINE
        esperar()
        rule.onNodeWithText("Ayudante, sin conexión", substring = true).assertExists()
    }

    @Test
    fun convertir_un_celular_viejo_en_ayudante_pregunta_antes() {
        ver(conEscena = false) {
            SettingsScreen(AppSettings(), listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 0, "0.1.0", SettingsActions(becomeHelper = { hecho += "ayudante" }))
        }
        rule.onNodeWithText("Usar como ayudante").performScrollTo().performClick()
        esperar()
        rule.onNodeWithText("dejará de servir para manejarlo", substring = true).assertIsDisplayed()
        assertTrue(hecho.isEmpty())
        tocar("Usar como ayudante", enDialogo = true)
        assertEquals(listOf<Any>("ayudante"), hecho)
    }

    @Test
    fun al_final_de_los_ajustes_estan_el_informe_y_las_licencias() {
        var guardado by mutableStateOf<Boolean?>(null)
        var licencias by mutableStateOf<(() -> Unit)?>({ hecho += "licencias" })
        ver(conEscena = false) {
            SettingsScreen(
                AppSettings(), listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 0, "0.4.0", SettingsActions(saveReport = { hecho += "informe" }, licenses = licencias),
                newVersion = { UpdateNotice(Update.Offered(later = true), UpdateActions(start = { hecho += "actualizar" }), inSettings = true) }, reported = guardado,
            )
        }
        for (algo in listOf("Actualizar", "Guardar informe", "Licencias")) {
            rule.onNodeWithText(algo).performScrollTo().performClick()
            esperar()
        }
        assertEquals(listOf<Any>("actualizar", "informe", "licencias"), hecho)
        fun informe(texto: String) = rule.onNode(hasText("Guardar informe") and hasText(texto)).assertExists()
        informe("Para contar un problema. No lleva nombres, direcciones ni lo que ves o escribes.")
        guardado = false
        esperar()
        informe("No se pudo guardar. Elige otra carpeta.")
        guardado = true
        esperar()
        informe("Guardado. Puedes leerlo antes de enviarlo.")
        // Compilada para desarrollar no las lleva: no se ofrece una pantalla vacía.
        licencias = null
        esperar()
        rule.onAllNodesWithText("Licencias").assertCountEquals(0)
        rule.onNode(isHeading() and hasText("Slipcast 0.4.0")).assertExists()
    }

    // --- Las notificaciones de este celular en el PC ---

    @Test
    fun las_notificaciones_dicen_lo_que_les_falta_para_llegar() {
        var avisos by mutableStateOf(AlertsView())
        var deja by mutableStateOf(false)
        ver(conEscena = false) {
            SettingsScreen(
                AppSettings(), listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 0, "0.5.0",
                SettingsActions(alerts = { hecho += it }, alertsPermission = { hecho += "permiso" }, alertApps = { hecho += "apps" }), alerts = avisos, alertsAllowed = deja,
            )
        }
        fun fila() = rule.onNodeWithText("Notificaciones en el PC")
        fila().performScrollTo().assertIsOff()
        rule.onAllNodesWithText("Qué apps avisan").assertCountEquals(0)
        rule.onAllNodesWithText("Falta un permiso de Android").assertCountEquals(0)
        tocar("Notificaciones en el PC")
        avisos = AlertsView(on = true, outdated = setOf(PC.id))
        esperar()
        fila().assertIsOn()
        rule.onNodeWithText("Actualiza Slipcast en PC de la sala para verlas allí.").assertExists()
        rule.onNodeWithText("Falta un permiso de Android").performScrollTo().performClick()
        rule.onNodeWithText("Todas. Cuando una avise en el PC, aquí podrás quitarla.").assertExists()
        tocar("Qué apps avisan")
        assertEquals("aún no hay ninguna que quitar", listOf<Any>(true, "permiso"), hecho)
        deja = true
        avisos = AlertsView(on = true, apps = APPS, muted = setOf("com.a", "ya no está"))
        esperar()
        rule.onAllNodesWithText("Falta un permiso de Android").assertCountEquals(0)
        rule.onNodeWithText("Todas menos una").assertExists()
        rule.onNodeWithText("Qué apps avisan").performScrollTo()
        tocar("Qué apps avisan")
        assertEquals("apps", hecho.last())
        avisos = avisos.copy(muted = setOf("com.a", "com.b"))
        esperar()
        rule.onNodeWithText("Todas menos 2").assertExists()
    }

    @Test
    fun cada_app_se_quita_y_se_pone_sin_moverse_de_sitio() {
        var quitadas by mutableStateOf(emptySet<String>())
        ver(conEscena = false) { AlertAppsScreen(APPS, quitadas, { app, si -> quitadas = if (si) quitadas - app else quitadas + app }, {}) }
        val antes = rule.onNodeWithText("WhatsApp").assertIsOn().fetchSemanticsNode().boundsInRoot
        tocar("WhatsApp")
        assertEquals(setOf("com.whatsapp"), quitadas)
        assertEquals(antes, rule.onNodeWithText("WhatsApp").assertIsOff().fetchSemanticsNode().boundsInRoot)
        tocar("WhatsApp")
        assertEquals(emptySet<String>(), quitadas)
        // Se llaman igual: se distinguen por su identificador.
        rule.onNode(hasText("Mensajes") and hasText("com.a")).assertIsOn()
        tocar("com.b")
        assertEquals(setOf("com.b"), quitadas)
    }

    @Test
    fun las_notificaciones_se_explican_antes_de_encenderlas() {
        ver { ExplainAlerts { hecho += it } }
        rule.onNodeWithText("Viajan cifradas de un equipo al otro", substring = true).assertIsDisplayed()
        tocar("Ahora no", enDialogo = true)
        tocar("Continuar", enDialogo = true)
        assertEquals(listOf<Any>(false, true), hecho)
    }

    // --- Permisos ---

    @Test
    fun los_permisos_se_piden_de_uno_en_uno() {
        var estado by mutableStateOf(PermissionsState(ime = true, secureSettings = false))
        ver { PermissionsScreen(estado, Permission.entries, { it != Permission.SECURE_SETTINGS }, { hecho += it }, {}) }
        tocar("Activar")
        estado = estado.copy(accessibility = true, capture = true, notifications = true)
        esperar()
        tocar("Activar")
        assertEquals(listOf<Any>(Permission.ACCESSIBILITY, Permission.BATTERY), hecho)
        estado = estado.copy(battery = true)
        esperar()
        rule.onAllNodesWithText("Activar").assertCountEquals(0)
        rule.onNodeWithText("No falta ningún permiso.", substring = true).assertIsDisplayed()
    }

    /** Sin el cable, el de verlo sin preguntar no se consigue nunca: no debe tapar a los demás. */
    @Test
    fun un_permiso_que_no_se_puede_dar_no_tapa_a_los_demas() {
        val losDeSiempre = Permission.entries - Permission.WINDOWS - Permission.STAY
        ver { PermissionsScreen(PermissionsState(accessibility = true), losDeSiempre, { it != Permission.SECURE_SETTINGS }, { hecho += it }, {}) }
        tocar("Activar")
        // Con el reloj a mano, desplazarse también lo es.
        rule.onNode(hasScrollAction()).performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 100_000f) }
        esperar()
        for (otro in listOf("Seguir disponible en reposo", "Escribir desde el PC", "Repararse solo")) {
            rule.onNodeWithText(otro).assertIsDisplayed().performClick()
            esperar()
        }
        assertEquals("el que solo da el PC no se puede pulsar", listOf<Any>(Permission.CAPTURE, Permission.BATTERY, Permission.KEYBOARD), hecho)
    }

    /** A un celular ya listo no le falta nada, pero quien quiera oírlo lo encuentra y sabe para qué es antes de que Android pregunte. */
    @Test
    fun el_de_oirlo_en_el_pc_es_opcional() {
        permisosDeVerdad(Brand()) { PermissionsState(true, true, true, true, true, true) }
        rule.onNodeWithText("No falta ningún permiso.", substring = true).assertIsDisplayed()
        val fila = rule.onNodeWithText("Slipcast no usa el micrófono", substring = true).performScrollTo()
        fila.performClick()
        esperar()
        assertEquals(RECORD_AUDIO, shadowOf(rule.activity).lastRequestedPermission.requestedPermissions.single())
        // Negado dos veces, Android ya no lo pregunta.
        fila.performClick()
        esperar()
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, abierto())
    }

    /** Tarda en salir, no contesta por un toque que iba a otra cosa, y si algo más urgente la tapa vuelve después. */
    @Test
    fun oirlo_en_el_pc_se_ofrece_con_calma() {
        var toca by mutableStateOf(true)
        ver { OfferSound(toca) { hecho += it } }
        rule.onNodeWithText("el micrófono no se usa", substring = true).assertIsDisplayed()
        toca = false
        esperar()
        rule.onAllNodesWithText(OFERTA).assertCountEquals(0)
        toca = true
        esperar(700)
        rule.onAllNodesWithText(OFERTA).assertCountEquals(0)
        esperar(200)
        rule.onNodeWithText("Continuar").performClick()
        assertTrue("aún no dio tiempo a leerla", hecho.isEmpty())
        esperar()
        tocar("Ahora no", enDialogo = true)
        tocar("Continuar", enDialogo = true)
        assertEquals(listOf<Any>(false, true), hecho)
    }

    /** Aquí nadie mueve el foco al abrirse otra ventana, así que se avisa a mano, como haría Android. */
    private fun foco(tiene: Boolean) = rule.runOnUiThread {
        ViewTreeObserver::class.java.getDeclaredMethod("dispatchOnWindowFocusChange", Boolean::class.java).apply { isAccessible = true }
            .invoke(rule.activity.window.decorView.viewTreeObserver, tiene)
    }

    /** Su propia ventana le quita el foco a la de la app: no por eso se va. */
    @Test
    fun oirlo_en_el_pc_sigue_a_la_vista_sin_el_foco() {
        ver { OfferSound(true) { hecho += it } }
        rule.onNodeWithText(OFERTA).assertIsDisplayed()
        foco(false)
        esperar()
        rule.onNodeWithText(OFERTA).assertIsDisplayed()
    }

    /** Quien está contestando si apaga el PC no puede encontrarse otra bajo el dedo. */
    @Test
    fun oirlo_en_el_pc_no_se_pone_encima_de_otra_pregunta() {
        var toca by mutableStateOf(false)
        ver { OfferSound(toca) { hecho += it } }
        foco(false)
        toca = true
        esperar(5_000)
        rule.onAllNodesWithText(OFERTA).assertCountEquals(0)
        foco(true)
        esperar(700)
        rule.onAllNodesWithText(OFERTA).assertCountEquals(0)
        esperar(400)
        rule.onNodeWithText(OFERTA).assertIsDisplayed()
    }

    /** En segundo plano no corre el tiempo: al volver, no salta a la cara. */
    @Test
    fun oirlo_en_el_pc_no_se_ofrece_si_la_app_no_esta_delante() {
        var toca by mutableStateOf(false)
        ver { OfferSound(toca) { hecho += it } }
        rule.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        toca = true
        esperar(10_000)
        rule.onAllNodesWithText(OFERTA).assertCountEquals(0)
        rule.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        esperar(2_000)
        rule.onNodeWithText(OFERTA).assertIsDisplayed()
    }

    /** Cerrar la pregunta de Android no es decir que no, y darlo «solo esta vez» caduca: en los dos casos se puede volver a preguntar. */
    @Test
    fun el_de_oirlo_se_puede_volver_a_pedir_si_no_se_nego() {
        ver(conEscena = false) {}
        fun pedir() = rule.runOnUiThread { Permissions.fix(rule.activity, Permission.SOUND) }
        fun contestar(tras: Long) = rule.runOnUiThread {
            ShadowSystemClock.advanceBy(Duration.ofMillis(tras))
            Permissions.answered(rule.activity)
        }
        fun preguntado() = Permissions.soundAsked(rule.activity)
        fun ajustes() = generateSequence { abierto() }.toList().contains(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
        assertFalse(preguntado())
        pedir()
        assertTrue(preguntado())
        contestar(tras = 3_000)
        assertFalse("la cerró sin contestar", preguntado())
        pedir()
        shadowOf(rule.activity.packageManager).setShouldShowRequestPermissionRationale(RECORD_AUDIO, true)
        contestar(tras = 3_000)
        assertTrue("dijo que no", preguntado())
        assertFalse(ajustes())
        // La segunda negativa: Android ya no pregunta más.
        pedir()
        shadowOf(rule.activity.packageManager).setShouldShowRequestPermissionRationale(RECORD_AUDIO, false)
        contestar(tras = 3_000)
        assertFalse(ajustes())
        pedir()
        assertTrue(ajustes())
    }

    /** Apagado en los ajustes de Android, contesta que no sin enseñar nada: el botón no puede quedarse mudo. */
    @Test
    fun el_de_oirlo_lleva_a_los_ajustes_si_android_no_pregunta() {
        ver(conEscena = false) {}
        rule.runOnUiThread {
            Permissions.fix(rule.activity, Permission.SOUND)
            Permissions.answered(rule.activity)
        }
        assertTrue(generateSequence { abierto() }.toList().contains(Settings.ACTION_APPLICATION_DETAILS_SETTINGS))
    }

    /** La captura se pide cada vez que se bloquea desde Android 15, y antes, tras cada reinicio. */
    @Test
    fun el_de_verlo_dice_cuando_pregunta_android() = diceCuandoPregunta("después de cada reinicio")

    @Test @Config(sdk = [36])
    fun el_de_verlo_dice_cuando_pregunta_android_desde_la_15() = diceCuandoPregunta("cada vez que se bloquea la pantalla")

    private fun diceCuandoPregunta(cuando: String) {
        ver { PermissionsScreen(PermissionsState(accessibility = true), listOf(Permission.CAPTURE), { true }, {}, {}) }
        rule.onNodeWithText(cuando, substring = true).assertIsDisplayed()
    }

    @get:Rule val carpeta = TemporaryFolder()

    /** La pantalla con sus botones de verdad, en un celular de esa marca. [cerrada]: el celular la cerró por su cuenta. */
    private fun permisosDeVerdad(marca: Brand, cerrada: Boolean = false, estado: () -> PermissionsState): Closures {
        val ambito = CoroutineScope(Dispatchers.Unconfined)
        val notas = Stored(carpeta.newFile(), Notes.serializer(), Notes(missedBoot = cerrada), ambito, Dispatchers.Unconfined)
        val cierres = Closures(notas, ambito, System::currentTimeMillis)
        ver {
            val pendiente by cierres.due.collectAsState()
            var elegido by remember { mutableStateOf<Permission?>(null) }
            PermissionsPlace(estado().copy(stay = !pendiente), marca, cierres, {}, elegido, { elegido = it }) { hecho += "encenderlas" }
        }
        return cierres
    }

    private fun abierto(): String? = shadowOf(rule.activity).nextStartedActivity?.action

    /** Android tapa la app con sus ajustes, y la persona vuelve. */
    private fun irYVolver() {
        rule.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        rule.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        esperar()
    }

    private val pasos = listOf("Inténtalo.", "Permítelo en ⋮.", "Inténtalo otra vez.")

    /** En qué paso va: los de antes están hechos, y los de después no dicen nada. */
    private fun vaPorElPaso(cual: Int) = pasos.forEachIndexed { n, paso ->
        val dice = if (n + 1 < cual) "Hecho" else if (n + 1 == cual) "El paso que toca" else null
        val nodo = rule.onNodeWithText(paso).fetchSemanticsNode()
        assertEquals(paso, dice, nodo.config.getOrNull(SemanticsProperties.StateDescription))
    }

    private fun sinPasos() = pasos.forEach { rule.onAllNodesWithText(it).assertCountEquals(0) }

    /** Desde Android 13. Que esté bloqueado no se puede preguntar: los pasos están antes de intentarlo, y avanzan con la persona. */
    @Test @Config(sdk = [36])
    fun los_pasos_para_desbloquear_un_permiso_se_ven_antes_de_intentarlo() {
        var estado by mutableStateOf(PermissionsState(capture = true, battery = true, notifications = true))
        permisosDeVerdad(Brand(restricted = pasos)) { estado }
        vaPorElPaso(1)
        rule.onNodeWithText("Con el cable USB se hace solo: en el PC, Preparar por cable.").assertExists()
        tocar("Activar")
        assertEquals(Settings.ACTION_ACCESSIBILITY_SETTINGS, abierto())
        irYVolver()
        vaPorElPaso(2)
        tocar("Abrir la información de Slipcast")
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, abierto())
        irYVolver()
        vaPorElPaso(3)
        tocar("Activar")
        assertEquals(Settings.ACTION_ACCESSIBILITY_SETTINGS, abierto())
        irYVolver()
        // Tampoco esta vez: es que no llegó a permitirlo.
        vaPorElPaso(2)
        tocar("Abrir la información de Slipcast")
        abierto()
        irYVolver()
        estado = estado.copy(accessibility = true)
        esperar()
        sinPasos()
        rule.onNodeWithText("No falta ningún permiso.", substring = true).assertIsDisplayed()
    }

    /** Con la pantalla mínima y la letra grande no cabe ni un paso entero: al volver se ve el que toca, no el que ya se hizo. */
    @Test @Config(sdk = [36], qualifiers = "es-w320dp-h533dp-240dpi", fontScale = 1.5f)
    fun el_paso_que_toca_se_trae_a_la_vista() {
        permisosDeVerdad(SAMSUNG) { PermissionsState() }
        val (_, segundo, tercero) = SAMSUNG.restricted
        rule.onNodeWithText(tercero).assertIsNotDisplayed()
        tocar("Activar")
        irYVolver()
        rule.onNodeWithText(segundo).assertIsDisplayed()
        tocar("Abrir la información de Slipcast")
        irYVolver()
        rule.onNodeWithText(tercero).assertIsDisplayed()
    }

    /** El lector de pantalla no sabe leer los tres puntos del menú. */
    @Test @Config(sdk = [36])
    fun los_tres_puntos_se_dicen_con_palabras() {
        permisosDeVerdad(Brand(restricted = pasos)) { PermissionsState() }
        rule.onNodeWithContentDescription("Permítelo en los tres puntos.").assertExists()
    }

    /** Recién activada, o en un celular que tarda en ponerla en marcha, no es que Android no dejara. */
    @Test @Config(sdk = [36])
    fun si_ya_figura_como_activada_no_esta_bloqueada() {
        permisosDeVerdad(Brand(restricted = pasos)) { PermissionsState(capture = true, battery = true, notifications = true) }
        tocar("Activar")
        Settings.Secure.putString(rule.activity.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES, InputService.id(rule.activity))
        irYVolver()
        vaPorElPaso(1)
    }

    /** El cable ya lo permitió. Si aun así Android no deja, los pasos hacen falta igual. */
    @Test @Config(sdk = [36])
    fun preparado_por_cable_los_pasos_solo_salen_si_no_se_consigue() {
        permisosDeVerdad(Brand(restricted = pasos)) { PermissionsState(capture = true, secureSettings = true, battery = true, notifications = true) }
        sinPasos()
        rule.onNodeWithText("Activa Slipcast en Accesibilidad.", substring = true).assertIsDisplayed()
        tocar("Activar")
        esperar(8_000)
        irYVolver()
        vaPorElPaso(2)
    }

    /**
     * El desbloqueo es de la app entera, y con uno dado lo normal es que el otro no pida nada. Pero al actualizar con un APK
     * descargado Android vuelve a bloquear los que falten: si se vuelve sin él, los pasos.
     */
    @Test @Config(sdk = [36])
    fun con_un_permiso_ya_dado_los_pasos_solo_salen_si_el_otro_no_se_consigue() {
        permisosDeVerdad(Brand(restricted = pasos)) { PermissionsState(capture = true, accessibility = true, ime = true, battery = true, notifications = true, alertsWanted = true) }
        sinPasos()
        tocar("Activar")
        assertEquals(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS, abierto())
        rule.onNodeWithText("Para enseñar en tu PC las notificaciones de este celular.").assertIsDisplayed()
        irYVolver()
        tocar("Abrir la información de Slipcast")
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, abierto())
    }

    @Test
    fun en_android_12_no_hay_interruptor_bloqueado() {
        permisosDeVerdad(Brand(restricted = pasos)) { PermissionsState(capture = true) }
        sinPasos()
        tocar("Activar")
        irYVolver()
        sinPasos()
    }

    /** Leer las notificaciones lo bloquea Android igual. Pedido desde la lista, al volver se sigue con él aunque falten otros. */
    @Test @Config(sdk = [36])
    fun leer_las_notificaciones_tiene_los_mismos_pasos() {
        var estado by mutableStateOf(PermissionsState(alertsWanted = true))
        permisosDeVerdad(Brand(restricted = pasos)) { estado }
        rule.onNode(isHeading() and hasText("Manejarlo desde el PC")).assertExists()
        rule.onNode(hasText("Leer las notificaciones") and hasText("Falta")).performScrollTo().performClick()
        esperar()
        assertEquals(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS, abierto())
        irYVolver()
        rule.onNode(isHeading() and hasText("Leer las notificaciones")).assertExists()
        vaPorElPaso(2)
        // El desbloqueo es de la app entera: con uno dado, los demás ya se dejan.
        estado = estado.copy(alerts = true)
        esperar()
        rule.onNode(isHeading() and hasText("Manejarlo desde el PC")).assertExists()
        sinPasos()
    }

    /** Darlo sin encenderlas no serviría de nada: primero se explica y se encienden. */
    @Test
    fun leer_las_notificaciones_es_opcional_hasta_que_se_encienden() {
        permisosDeVerdad(Brand()) { PermissionsState(true, true, true, true, true, true) }
        rule.onNodeWithText("No falta ningún permiso.", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Opcional. Para enseñar en tu PC las notificaciones de este celular.").performScrollTo().performClick()
        esperar()
        assertEquals(listOf<Any>("encenderlas"), hecho)
        assertEquals(null, abierto())
    }

    /** Sin el cable, dura hasta que se reinicie: decir que está todo listo sería mentira. */
    @Test
    fun verlo_aceptado_a_mano_no_es_para_siempre() {
        var dura by mutableStateOf(false)
        permisosDeVerdad(Brand()) { PermissionsState(true, true, true, true, true, true, lasting = dura) }
        rule.onNodeWithText("Listo por ahora. Conecta el cable una vez", substring = true).assertIsDisplayed()
        rule.onNode(hasText("Verlo sin preguntar") and hasText("Listo por ahora")).assertExists()
        dura = true
        esperar()
        rule.onAllNodesWithText("Listo por ahora", substring = true).assertCountEquals(0)
    }

    @Test
    fun repararse_solo_es_opcional() {
        permisosDeVerdad(Brand()) { PermissionsState(capture = true, accessibility = true, ime = true, battery = true, notifications = true) }
        rule.onNodeWithText("No falta ningún permiso.", substring = true).assertIsDisplayed()
        rule.onNode(hasText("Repararse solo") and hasText("Opcional. Lo concede el PC por el cable.", substring = true)).assertExists()
    }

    /** Se llega por el aviso del inicio: es lo primero que se ve, aunque falte algo más. */
    @Test
    fun a_quien_se_la_cierra_el_celular_se_le_dice_donde_evitarlo() {
        var estado by mutableStateOf(PermissionsState(accessibility = true, capture = true, ime = true, notifications = true))
        val cierres = permisosDeVerdad(Brand(stay = Brand.Fix("Añade Slipcast a la lista.")), cerrada = true) { estado }
        rule.onNodeWithText("Añade Slipcast a la lista.").assertIsDisplayed()
        tocar("Activar")
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, abierto())
        assertFalse("en el inicio ya no se repite", cierres.due.value)
        irYVolver()
        // Pueden ser varios pasos con nombres largos: quien vuelve a leerlos los encuentra, detrás de lo que falte.
        rule.onNodeWithText("Deja que Slipcast siga conectado", substring = true).assertIsDisplayed()
        estado = estado.copy(battery = true)
        esperar()
        rule.onNodeWithText("Añade Slipcast a la lista.").assertIsDisplayed()
    }

    @Test
    fun con_la_proteccion_avanzada_se_explica_y_no_se_pide_nada() {
        permisosDeVerdad(Brand()) { PermissionsState(capture = true, ime = true, battery = true, notifications = true, shielded = true) }
        rule.onNodeWithText("Verlo desde el PC sí se puede.", substring = true).assertIsDisplayed()
        rule.onAllNodesWithText("Activar").assertCountEquals(0)
        rule.onNodeWithText("Lo impide la Protección avanzada.").performScrollTo().assertIsDisplayed()
    }

    @Test
    fun el_aviso_de_que_la_cerro_lleva_a_los_permisos() {
        ver { HomeScreen(vista(PcStatus.On(near = true)), HomeActions(permissions = { hecho += "permisos" }), closed = true, offerEnter = true, now = { Now(0, 0) }) }
        rule.onAllNodesWithText("puede entrar a tu PC", substring = true).assertCountEquals(0)
        rule.onNodeWithText("Este celular cerró Slipcast", substring = true).performScrollTo().performClick()
        assertEquals(listOf<Any>("permisos"), hecho)
    }

    // --- Televisor ---

    private var pc by mutableStateOf<PcView?>(null)
    private var riesgo by mutableStateOf<HelperRisk?>(null)

    /** Nadie toca la pantalla: Android lo sabe, y entonces todo lo que se pulsa admite el foco. */
    private fun conMando(contenido: @Composable () -> Unit) {
        // Para las ventanas que se abran; la de la prueba ya estaba abierta.
        InstrumentationRegistry.getInstrumentation().setInTouchMode(false)
        ver {
            val entrada = LocalInputModeManager.current
            LaunchedEffect(Unit) { entrada.requestInputMode(InputMode.Keyboard) }
            contenido()
        }
    }

    private fun televisor() = conMando {
        HelperScreen(
            pc, need = null, riesgo, television = true, canScan = false,
            HelperActions(wake = { hecho += "despertar" }, fix = { hecho += it }, leave = { hecho += "dejar" }), now = { Now(0, 0) },
        )
    }

    /** Con un diálogo abierto, la ventana de detrás conserva su propio foco. */
    private val enfocado: SemanticsMatcher
        get() = if (rule.onAllNodes(isDialog()).fetchSemanticsNodes().isEmpty()) isFocused() else isFocused() and hasAnyAncestor(isDialog())

    private fun pulsar(tecla: Key) {
        rule.onNode(enfocado).performKeyInput { pressKey(tecla) }
        esperar()
    }

    private fun conFoco(texto: String) = rule.onNode(hasText(texto, substring = true) and enfocado).assertIsDisplayed()

    @Test @Config(qualifiers = TELEVISOR)
    fun con_un_mando_siempre_hay_por_donde_empezar() {
        televisor()
        conFoco("Dejar de ser ayudante")
        pc = vista(PcStatus.Off(0))
        esperar()
        conFoco("Despertar")
        rule.onNodeWithText("Despertar").captureRoboImage("${System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }}/63-foco.png")
        pc = pc!!.copy(status = PcStatus.On(near = true))
        esperar()
        conFoco("Dejar de ser ayudante")
        riesgo = HelperRisk.STANDBY
        esperar()
        conFoco("este televisor corta la red")
    }

    @Test @Config(qualifiers = TELEVISOR)
    fun con_las_flechas_se_llega_a_todo() {
        pc = vista(PcStatus.Off(0))
        riesgo = HelperRisk.STANDBY
        televisor()
        conFoco("Despertar")
        pulsar(Key.DirectionCenter)
        pulsar(Key.DirectionDown)
        conFoco("este televisor corta la red")
        pulsar(Key.DirectionCenter)
        pulsar(Key.DirectionDown)
        conFoco("Dejar de ser ayudante")
        pulsar(Key.DirectionUp)
        pulsar(Key.DirectionUp)
        conFoco("Despertar")
        assertEquals(listOf<Any>("despertar", HelperRisk.STANDBY), hecho)
    }

    @Test @Config(qualifiers = TELEVISOR)
    fun con_las_flechas_se_puede_dejar_de_ser_ayudante() {
        pc = vista(PcStatus.On(near = true))
        televisor()
        pulsar(Key.DirectionCenter)
        rule.onNodeWithText("¿Dejar de ser ayudante?").assertIsDisplayed()
        conFoco("Cancelar")
        pulsar(Key.DirectionCenter)
        rule.onAllNodesWithText("¿Dejar de ser ayudante?").assertCountEquals(0)
        assertTrue("pulsar dos veces sin querer no lo quita", hecho.isEmpty())
        pulsar(Key.DirectionCenter)
        pulsar(Key.DirectionRight)
        pulsar(Key.DirectionCenter)
        assertEquals(listOf<Any>("dejar"), hecho)
    }

    @Test @Config(qualifiers = TELEVISOR)
    fun un_televisor_puede_volver_a_ser_ayudante() {
        conMando { FormerHelperScreen({ hecho += "volver" }) }
        conFoco("Usar como ayudante")
        pulsar(Key.DirectionCenter)
        assertEquals(listOf<Any>("volver"), hecho)
    }

    @Test
    fun el_ayudante_dice_lo_que_le_falta() {
        var falta by mutableStateOf<HelperNeed?>(null)
        pc = vista(PcStatus.Off(0))
        ver { HelperScreen(pc, falta, null, television = false, canScan = true, HelperActions(), now = { Now(0, 0) }) }
        rule.onNodeWithText("Listo para encenderlo cuando estés fuera.").assertIsDisplayed()
        rule.onNodeWithText("El PC está apagado desde", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Despertar").assertIsDisplayed()
        falta = HelperNeed.INTERNET
        esperar()
        rule.onNodeWithText("Sin internet.", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Despertar").assertIsDisplayed()
        falta = HelperNeed.NETWORK
        esperar()
        rule.onNodeWithText("Sin conexión.", substring = true).assertIsDisplayed()
        rule.onAllNodesWithText("Despertar").assertCountEquals(0)
    }

    private companion object {
        val PC = Peer("a", DeviceKind.PC, "PC de la sala", listOf(listOf(1, 2, 3, 4, 5, 6)))
        fun vista(estado: PcStatus) = PcView(PC, estado, if (estado is PcStatus.On) Link.HOME else Link.NONE)
        const val OFERTA = "¿Oír este celular en tu PC?"
        val APPS = mapOf("com.whatsapp" to "WhatsApp", "com.a" to "Mensajes", "com.b" to "Mensajes")
        const val TELEVISOR = "es-w960dp-h540dp-land-television-xhdpi"
        val SAMSUNG = Brand.pick(Brand.read(File("src/main/res/raw-es/marcas.json").readText()), "samsung", "samsung")
    }
}
