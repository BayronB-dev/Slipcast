package dev.mirror.app.ui

import android.app.Application
import android.content.Intent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.WindowInsets
import androidx.compose.ui.test.hasScrollAction
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.graphics.Insets
import androidx.core.view.WindowInsetsCompat
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.RoborazziOptions
import com.github.takahirom.roborazzi.captureRoboImage
import dev.mirror.app.Features
import dev.mirror.app.R
import dev.mirror.app.core.AlertsView
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Delivery
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Helper
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.Link
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Nearby
import dev.mirror.app.core.Now
import dev.mirror.app.core.Outdated
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Refusal
import dev.mirror.app.core.SendProblem
import dev.mirror.app.core.SendStep
import dev.mirror.app.core.Silence
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import dev.mirror.app.core.WakeBlock
import dev.mirror.app.core.WakeFailure
import dev.mirror.app.core.WakeStep
import dev.mirror.app.service.Brand
import dev.mirror.app.service.Permissions
import dev.mirror.app.service.PermissionsState
import dev.mirror.app.session.Ending
import dev.mirror.app.session.Phase
import dev.mirror.app.session.SessionState
import dev.mirror.app.session.ui.SessionBar
import dev.mirror.app.session.ui.SessionOverlay
import dev.mirror.app.session.ui.SessionUi
import dev.mirror.app.session.ui.TabPlace
import dev.mirror.app.share.ShareSheet
import dev.mirror.app.share.Sheet
import dev.mirror.app.share.SheetActions
import dev.mirror.app.share.SlidingSheet
import dev.mirror.app.ui.componentes.Dialogo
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
import dev.mirror.app.ui.settings.Licenses
import dev.mirror.app.ui.settings.LicensesScreen
import dev.mirror.app.ui.settings.PermissionsScreen
import dev.mirror.app.ui.settings.QuickSpot
import dev.mirror.app.ui.settings.SettingsActions
import dev.mirror.app.ui.settings.SettingsScreen
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.MirrorTema
import dev.mirror.app.ui.theme.pared
import java.io.File
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Rule
import org.junit.Test
import org.junit.rules.ExternalResource
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Fotos de cada pantalla en la JVM, con el tamaño del moto g60 y su Android 12. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = MOTO)
class Capturas {
    /** Con -Pidioma=en salen las mismas en inglés. Antes que la pantalla, que nace con el idioma que haya. */
    @get:Rule(order = 0) val idioma = object : ExternalResource() {
        override fun before() {
            if (IDIOMA != "es") RuntimeEnvironment.setQualifiers("+$IDIOMA")
        }
    }

    @get:Rule(order = 1) val rule = createComposeRule()

    @OptIn(ExperimentalRoborazziApi::class)
    private fun foto(nombre: String, letra: Float = 1f, esperar: Long = 2500, alFinal: Boolean = false, contenido: @Composable () -> Unit) {
        rule.mainClock.autoAdvance = false
        rule.setContent {
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, letra)) {
                MirrorTema { Box(Modifier.fillMaxSize().pared()) { contenido() } }
            }
        }
        rule.mainClock.advanceTimeBy(esperar)
        if (alFinal) {
            rule.onNode(hasScrollAction()).performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 100_000f) }
            rule.mainClock.advanceTimeBy(1000)
        }
        // La última raíz es el diálogo, si lo hay.
        val raices = rule.onAllNodes(isRoot())
        raices[0].captureRoboImage(
            "${System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }}/$nombre.png",
            RoborazziOptions(recordOptions = RoborazziOptions.RecordOptions(resizeScale = if (nombre in ENTERAS) 1.0 else 0.5)),
        )
    }

    private fun inicio(
        nombre: String, vista: PcView, letra: Float = 1f, unsaved: Boolean = false, cannotControl: Boolean = false, helpers: Boolean = Features.HELPERS,
    ) = foto(nombre, letra) { HomeScreen(vista, HomeActions(), unsaved = unsaved, cannotControl = cannotControl, helpers = helpers, now = { AHORA }) }

    // --- Inicio ---

    @Test fun inicio_buscando() = inicio("01-inicio-buscando", vista(PcStatus.Searching, Link.SEARCHING))
    @Test fun inicio_despierto() = inicio("02-inicio-despierto", vista(PcStatus.On(near = true), Link.HOME))
    @Test fun inicio_fuera() = inicio("03-inicio-fuera", vista(PcStatus.On(near = false, locked = true), Link.DIRECT))
    @Test fun inicio_rele() = inicio("04-inicio-rele", vista(PcStatus.On(near = false, busy = true), Link.RELAY).copy(connected = true))
    @Test fun inicio_cortado() = inicio("05-inicio-cortado", vista(PcStatus.On(near = true, busy = true), Link.BROKEN).copy(connected = true))
    @Test fun inicio_apagado() = inicio("06-inicio-apagado", APAGADO)
    @Test fun inicio_despertando() = inicio(
        "07-inicio-despertando",
        vista(PcStatus.Starting(AHORA.mono - 22_000), Link.SEARCHING).copy(wake = WakeStep(AHORA.mono - 22_000, 48_000, sent = true, helped = false)),
    )
    @Test fun inicio_no_desperto() = inicio(
        "08-inicio-no-desperto", APAGADO.copy(wakeFailure = WakeFailure.NO_ANSWER, wakeDoubtful = true, wakeReady = false),
    )
    @Test fun inicio_silencio() = inicio("09-inicio-hay-corriente", vista(PcStatus.Silent(Silence.HOUSE_ALIVE), Link.NONE))
    @Test fun inicio_sin_red() = inicio("10-inicio-sin-red", vista(PcStatus.Silent(Silence.PHONE_OFFLINE), Link.NONE))
    @Test fun inicio_pc_antiguo() = inicio("10b-inicio-pc-antiguo", vista(PcStatus.OtherVersion(Outdated.OTHER), Link.NONE))
    @Test fun inicio_celular_antiguo() = inicio("10c-inicio-celular-antiguo", vista(PcStatus.OtherVersion(Outdated.THIS), Link.NONE))
    @Test @Config(qualifiers = NOCHE)
    fun oscuro_celular_antiguo() = inicio("10d-oscuro-celular-antiguo", vista(PcStatus.OtherVersion(Outdated.THIS), Link.NONE))
    @Test fun letra_grande_pc_antiguo() = inicio("10e-pc-antiguo-letra-200", vista(PcStatus.OtherVersion(Outdated.OTHER), Link.NONE), letra = 2f)
    @Test fun inicio_apagandose() = inicio(
        "11-inicio-apagandose", vista(PcStatus.On(near = true), Link.HOME).copy(power = PowerStep.Accepted(PowerAction.SHUTDOWN)),
    )
    @Test fun inicio_reiniciando() = inicio("12-inicio-reiniciando", vista(PcStatus.Restarting, Link.SEARCHING))
    @Test fun inicio_sin_guardar() = inicio("13-inicio-sin-guardar", vista(PcStatus.On(near = true), Link.HOME), unsaved = true)

    @Test fun inicio_ofrece_entrar_al_abrir() = foto("14b-inicio-ofrece-entrar") {
        HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), offerEnter = true, now = { AHORA })
    }
    @Test @Config(qualifiers = NOCHE) fun inicio_ofrece_entrar_de_noche() = foto("14c-oscuro-inicio-ofrece-entrar") {
        HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), offerEnter = true, now = { AHORA })
    }

    private fun ofreceManejar(nombre: String, letra: Float = 1f) = foto(nombre, letra) {
        HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), offerControl = true, now = { AHORA })
    }

    @Test fun inicio_ofrece_manejar() = ofreceManejar("14d-inicio-ofrece-manejar")
    @Test @Config(qualifiers = NOCHE) fun inicio_ofrece_manejar_de_noche() = ofreceManejar("14e-oscuro-inicio-ofrece-manejar")
    @Test @Config(qualifiers = MINIMA) fun minima_ofrece_manejar() = ofreceManejar("14f-minima-inicio-ofrece-manejar", letra = 2f)
    @Test fun un_pc_pide_permiso() = foto("26c-un-pc-pide-permiso") {
        Dialogo(
            stringResource(R.string.permiso_pc_ver, "Despacho-PC"), stringResource(R.string.permiso_pc_ver_detalle), stringResource(R.string.permiso_pc_si), {}, {},
            Mirror.colores.celular, R.drawable.arcilla_permisos, stringResource(R.string.permiso_pc_no),
        )
    }

    @Test fun inicio_lo_cerro_el_celular() = foto("14d-inicio-lo-cerro-el-celular") { LoCerro() }
    @Test @Config(qualifiers = NOCHE) fun inicio_lo_cerro_el_celular_de_noche() = foto("14e-oscuro-inicio-lo-cerro-el-celular") { LoCerro() }
    @Test @Config(qualifiers = MINIMA) fun minima_lo_cerro_el_celular() = foto("81e-minima-lo-cerro-el-celular", letra = 2f) { LoCerro() }

    @Composable
    private fun LoCerro() = HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), closed = true, now = { AHORA })

    /** Cada caso del inicio, en claro, en oscuro y en la pantalla mínima con la letra al doble. Ahí el aviso queda al final. */
    private fun sinImagen(nombre: String, letra: Float = 1f) = foto(nombre, letra, alFinal = letra > 1f) {
        HomeScreen(vista(PcStatus.On(near = true, noPicture = true), Link.HOME), HomeActions(), now = { AHORA })
    }
    private fun olvidado(nombre: String, letra: Float = 1f) = inicio(nombre, vista(PcStatus.Silent(Silence.FORGOTTEN), Link.NONE), letra)
    private fun sinVentana(nombre: String, letra: Float = 1f) =
        foto(nombre, letra, alFinal = letra > 1f) { HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), cannotShow = true, now = { AHORA }) }
    private fun nueva(nombre: String, paso: Update, letra: Float = 1f, consejo: String? = null) = foto(nombre, letra, alFinal = letra > 1f) {
        HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), newVersion = { UpdateNotice(paso, UpdateActions(), it, consejo) }, now = { AHORA })
    }

    @Test fun inicio_sin_imagen() = sinImagen("90-inicio-pc-sin-imagen")
    @Test @Config(qualifiers = NOCHE) fun inicio_sin_imagen_de_noche() = sinImagen("90b-oscuro-pc-sin-imagen")
    @Test @Config(qualifiers = MINIMA) fun minima_sin_imagen() = sinImagen("90c-minima-pc-sin-imagen", letra = 2f)
    @Test fun inicio_olvidado() = olvidado("91-inicio-olvidado")
    @Test @Config(qualifiers = NOCHE) fun inicio_olvidado_de_noche() = olvidado("91b-oscuro-olvidado")
    @Test @Config(qualifiers = MINIMA) fun minima_olvidado() = olvidado("91c-minima-olvidado", letra = 2f)
    @Test fun inicio_sin_ventana() = sinVentana("92-inicio-falta-la-ventana")
    @Test @Config(qualifiers = MINIMA) fun minima_sin_ventana() = sinVentana("92c-minima-falta-la-ventana", letra = 2f)

    @Test fun nueva_se_ofrece() = nueva("93-nueva-se-ofrece", Update.Offered(later = false))
    @Test @Config(qualifiers = NOCHE) fun nueva_se_ofrece_de_noche() = nueva("93b-oscuro-nueva-se-ofrece", Update.Offered(later = false))
    @Test @Config(qualifiers = MINIMA) fun minima_nueva_se_ofrece() = nueva("93c-minima-nueva-se-ofrece", Update.Offered(later = false), letra = 2f)
    @Test fun nueva_trayendo() = nueva("94-nueva-trayendo", Update.Fetching(6_000_000, 13_830_000))
    @Test @Config(qualifiers = NOCHE) fun nueva_trayendo_de_noche() = nueva("94b-oscuro-nueva-trayendo", Update.Fetching(6_000_000, 13_830_000))
    @Test @Config(qualifiers = MINIMA) fun minima_nueva_trayendo() = nueva("94c-minima-nueva-trayendo", Update.Fetching(6_000_000, 13_830_000), letra = 2f)
    @Test fun nueva_permiso() = nueva("95-nueva-permiso", Update.Permission(tried = false))
    @Test @Config(qualifiers = NOCHE) fun nueva_permiso_de_noche() = nueva("95b-oscuro-nueva-permiso", Update.Permission(tried = false))
    @Test @Config(qualifiers = MINIMA) fun minima_nueva_permiso() = nueva("95c-minima-nueva-permiso", Update.Permission(tried = false), letra = 2f)
    @Test fun nueva_instalando() = nueva("96-nueva-instalando", Update.Installing)
    @Test fun nueva_por_contestar() = nueva("96b-nueva-por-contestar", Update.Confirm(Intent()))
    @Test fun nueva_rechazada() = nueva("97-nueva-rechazada", Update.Failed(UpdateProblem.REFUSED))
    @Test fun nueva_pc_calla() = nueva("97a-nueva-pc-calla", Update.Failed(UpdateProblem.PC_GONE))
    @Test fun nueva_cortada() = nueva("97i-nueva-cortada", Update.Failed(UpdateProblem.CUT))
    @Test @Config(qualifiers = MINIMA) fun minima_nueva_cortada() = nueva("97j-minima-nueva-cortada", Update.Failed(UpdateProblem.CUT), letra = 2f)
    @Test fun nueva_sin_espacio() = nueva("97b-nueva-sin-espacio", Update.Failed(UpdateProblem.NO_SPACE))
    @Test fun nueva_bloqueada() = nueva("97c-nueva-bloqueada", Update.Failed(UpdateProblem.BLOCKED))
    @Test fun nueva_fallo() = nueva("97d-nueva-fallo", Update.Failed(UpdateProblem.UNKNOWN))
    @Test @Config(qualifiers = NOCHE) fun nueva_fallo_de_noche() = nueva("97e-oscuro-nueva-fallo", Update.Failed(UpdateProblem.UNKNOWN))
    @Test fun nueva_samsung() = nueva("97f-nueva-samsung", Update.Permission(tried = true), consejo = SAMSUNG.update)
    @Test @Config(qualifiers = NOCHE) fun nueva_samsung_de_noche() = nueva("97g-oscuro-nueva-samsung", Update.Permission(tried = true), consejo = SAMSUNG.update)
    @Test @Config(qualifiers = MINIMA) fun minima_nueva_samsung() = nueva("97h-minima-nueva-samsung", Update.Permission(tried = true), letra = 2f, consejo = SAMSUNG.update)

    // --- Sin imagen, dentro de la sesión ---

    private fun final(nombre: String, por: Ending, letra: Float = 1f) = foto(nombre, letra) {
        SessionOverlay(
            SessionUi(MutableStateFlow(SessionState(Phase.ENDED, por)), MutableStateFlow(AppSettings()), MutableStateFlow(emptyMap()), PC.name, TabPlace()),
            TodasLasPantallas.Nada,
        )
    }

    @Test fun final_pantalla_apagada() = final("98-final-pantalla-apagada", Ending.SCREEN_OFF)
    @Test @Config(qualifiers = NOCHE) fun final_pantalla_apagada_de_noche() = final("98b-oscuro-final-pantalla-apagada", Ending.SCREEN_OFF)
    @Test @Config(qualifiers = MINIMA, fontScale = 2f) fun minima_final_pantalla_apagada() = final("98c-minima-final-pantalla-apagada", Ending.SCREEN_OFF, letra = 2f)
    @Test fun final_no_puede() = final("99-final-no-puede", Ending.CANNOT_SHOW)
    @Test @Config(qualifiers = NOCHE) fun final_no_puede_de_noche() = final("99b-oscuro-final-no-puede", Ending.CANNOT_SHOW)
    @Test @Config(qualifiers = MINIMA, fontScale = 2f) fun minima_final_no_puede() = final("99c-minima-final-no-puede", Ending.CANNOT_SHOW, letra = 2f)
    @Test @Config(qualifiers = TUMBADO) fun final_no_puede_tumbado() = final("99d-final-no-puede-tumbado", Ending.CANNOT_SHOW)

    /** Los controles, con el PC a la vista. */
    private fun controles(nombre: String, letra: Float = 1f, abre: SessionUi.() -> Unit) = foto(nombre, letra) {
        Box(Modifier.fillMaxSize().background(Color(0xFF55606B))) {
            val viendo = SessionState(Phase.LIVE, picture = true)
            val ui = SessionUi(MutableStateFlow(viendo), MutableStateFlow(AppSettings()), MutableStateFlow(emptyMap()), PC.name, TabPlace()).apply(abre)
            Box(Modifier.align(Alignment.BottomCenter)) { SessionBar(ui, TodasLasPantallas.Nada) }
            SessionOverlay(ui, TodasLasPantallas.Nada)
        }
    }

    @Test fun menu_de_la_sesion() = controles("99e-menu-de-la-sesion") { menu = true }
    @Test @Config(qualifiers = MINIMA) fun minima_menu_de_la_sesion() = controles("99f-minima-menu-de-la-sesion", letra = 2f) { menu = true }
    @Test fun barra_de_teclas() = controles("99g-barra-de-teclas") { bar = true }
    @Test @Config(qualifiers = MINIMA) fun minima_barra_de_teclas() = controles("99h-minima-barra-de-teclas", letra = 2f) { bar = true }

    @Test fun inicio_sin_accesibilidad() = inicio("14-inicio-sin-accesibilidad", vista(PcStatus.On(near = true), Link.HOME), cannotControl = true)
    @Test fun inicio_sin_ayudante() = inicio(
        "15-inicio-apagado-fuera", vista(PcStatus.Off(AHORA.wall - 90_000_000), Link.NONE).copy(wakeBlock = WakeBlock.NO_HELPER),
    )

    // --- Encender y arrepentirse ---

    @Test fun encender_otra_red() = inicio("16-encender-otra-red", APAGADO.copy(wakeBlock = WakeBlock.NO_HELPER, strangeNetwork = true))
    @Test fun encender_sin_ayudante() = inicio(
        "17a-encender-sin-ayudante", APAGADO.copy(wakeBlock = WakeBlock.NO_HELPER, strangeNetwork = true), helpers = true,
    )
    @Test fun encender_ayudante_ausente() = inicio(
        "17-encender-ayudante-ausente", APAGADO.copy(wakeBlock = WakeBlock.HELPER_OFFLINE, helpers = AUSENTE), helpers = true,
    )
    @Test fun encender_ayudante_no_puede() = inicio(
        "18-encender-ayudante-no-puede", APAGADO.copy(wakeBlock = WakeBlock.HELPER_UNABLE, helpers = mapOf("w" to Helper.UNABLE)), helpers = true,
    )
    @Test fun encender_no_salio() = inicio(
        "19-encender-no-salio", APAGADO.copy(wakeFailure = WakeFailure.UNSENT, helpers = mapOf("w" to Helper.ONLINE)),
    )
    @Test fun encender_no_salio_por_el_wifi() = inicio("19a-encender-no-salio-por-el-wifi", APAGADO.copy(wakeFailure = WakeFailure.UNSENT))
    @Test fun encender_tarda() = inicio("19b-encender-tarda", despertando(100_000))
    @Test fun apagar_sin_respuesta() = inicio(
        "19f-apagar-sin-respuesta", vista(PcStatus.On(near = true), Link.HOME).copy(power = PowerStep.Refused(PowerAction.SHUTDOWN, Refusal.NO_ANSWER)),
    )
    @Test fun apagar_cancelando() = inicio(
        "19c-apagar-cancelando", vista(PcStatus.On(near = true), Link.HOME).copy(power = PowerStep.Cancelling(PowerAction.SHUTDOWN)),
    )
    @Test fun apagar_tarde() = inicio(
        "19d-apagar-tarde", vista(PcStatus.On(near = true), Link.HOME).copy(power = PowerStep.Refused(PowerAction.SHUTDOWN, Refusal.TOO_LATE)),
    )
    @Test fun inicio_ayudante_ausente() = inicio(
        "19e-inicio-ayudante-ausente", vista(PcStatus.On(near = true), Link.HOME).copy(helpers = AUSENTE),
    )

    @Test @Config(qualifiers = NOCHE)
    fun oscuro_no_desperto() = inicio("27-oscuro-no-desperto", APAGADO.copy(wakeFailure = WakeFailure.NO_ANSWER))
    @Test @Config(qualifiers = NOCHE)
    fun oscuro_apagandose() = inicio("28-oscuro-apagandose", vista(PcStatus.On(near = false), Link.DIRECT).copy(power = PowerStep.Accepted(PowerAction.SHUTDOWN)))
    @Test @Config(qualifiers = NOCHE)
    fun oscuro_sin_ayudante() = inicio("29-oscuro-sin-ayudante", APAGADO.copy(wakeBlock = WakeBlock.NO_HELPER))

    @Test fun letra_grande_no_desperto() = inicio(
        "22b-no-desperto-letra-200", APAGADO.copy(wakeFailure = WakeFailure.NO_ANSWER, wakeDoubtful = true), letra = 2f,
    )
    @Test fun letra_grande_sin_ayudante() = inicio("22c-sin-ayudante-letra-200", APAGADO.copy(wakeBlock = WakeBlock.NO_HELPER, strangeNetwork = true), letra = 2f)

    private fun despertando(desde: Long, helped: Boolean = false) =
        vista(PcStatus.Starting(AHORA.mono - desde), Link.SEARCHING).copy(wake = WakeStep(AHORA.mono - desde, 48_000, sent = !helped, helped = helped))

    @Test @Config(qualifiers = NOCHE)
    fun inicio_oscuro() = inicio("20-inicio-oscuro", vista(PcStatus.On(near = true), Link.HOME))

    @Test @Config(qualifiers = NOCHE)
    fun inicio_oscuro_despertando() = inicio(
        "21-inicio-oscuro-despertando",
        vista(PcStatus.Starting(AHORA.mono - 30_000), Link.SEARCHING).copy(wake = WakeStep(AHORA.mono - 30_000, 48_000, sent = true, helped = false)),
    )

    @Test fun inicio_letra_grande() = inicio("22-inicio-letra-200", vista(PcStatus.On(near = true), Link.HOME), letra = 2f)

    @Test @Config(qualifiers = "es-w914dp-h411dp-land-420dpi")
    fun inicio_apaisado() = inicio("23-inicio-apaisado", vista(PcStatus.On(near = true), Link.HOME))

    @Test @Config(qualifiers = "es-w320dp-h533dp-240dpi")
    fun inicio_pequeno() = inicio("24-inicio-pequeno", vista(PcStatus.Silent(Silence.UNKNOWN), Link.NONE))

    @Test @Config(qualifiers = "es-w800dp-h1280dp-240dpi")
    fun inicio_tableta() = inicio("25-inicio-tableta", vista(PcStatus.On(near = true), Link.HOME))

    /** Antes de apagarlo por primera vez. Un diálogo es otra ventana: la letra grande le viene del sistema. */
    private fun sinProbar(nombre: String, letra: Float = 1f) = foto(nombre, letra) {
        Dialogo(
            stringResource(R.string.apagar_pregunta, PC.name), stringResource(shutdownText(vista(PcStatus.On(near = true), Link.HOME), Features.HELPERS)),
            stringResource(R.string.apagar), {}, {}, Mirror.colores.dormido, R.drawable.arcilla_apagar,
        )
    }

    @Test fun apagar_sin_probar() = sinProbar("26d-apagar-sin-probar")
    @Test @Config(qualifiers = NOCHE) fun apagar_sin_probar_de_noche() = sinProbar("26e-oscuro-apagar-sin-probar")
    @Test @Config(qualifiers = MINIMA, fontScale = 2f) fun minima_apagar_sin_probar() = sinProbar("26f-minima-apagar-sin-probar", letra = 2f)
    @Test fun encender_sin_cable() = inicio("16b-encender-sin-direccion", APAGADO.copy(wakeBlock = WakeBlock.NO_ADDRESS))
    @Test @Config(qualifiers = MINIMA) fun minima_encender_sin_cable() = inicio("81f-minima-sin-direccion", APAGADO.copy(wakeBlock = WakeBlock.NO_ADDRESS), letra = 2f)

    @Test fun confirmar_apagar() = foto("26-confirmar-apagar") {
        // Un diálogo es otra ventana: se retrata su contenido sobre el fondo.
        Dialogo(
            stringResource(R.string.apagar_pregunta, PC.name), stringResource(shutdownText(vista(PcStatus.On(near = false), Link.DIRECT).copy(noWayBack = true), Features.HELPERS)),
            stringResource(R.string.apagar), {}, {}, Mirror.colores.error, R.drawable.arcilla_apagar,
        )
    }
    @Test @Config(qualifiers = NOCHE) fun confirmar_reiniciar_oscuro() = foto("26b-oscuro-confirmar-reiniciar") {
        Dialogo(stringResource(R.string.reiniciar_pregunta, PC.name), stringResource(R.string.reiniciar_aviso), stringResource(R.string.reiniciar), {}, {}, icono = R.drawable.arcilla_reiniciar)
    }

    /** Una vez, antes de que Android pregunte si puede grabar audio. */
    private fun ofrecerSonido(nombre: String, letra: Float = 1f) = foto(nombre, letra) {
        Dialogo(
            stringResource(R.string.oferta_sonido), stringResource(R.string.oferta_sonido_detalle), stringResource(R.string.oferta_sonido_si), {}, {},
            Mirror.colores.celular, R.drawable.arcilla_sonido, stringResource(R.string.nueva_ahora_no),
        )
    }

    @Test fun ofrecer_sonido() = ofrecerSonido("26g-ofrecer-sonido")
    @Test fun explicar_notificaciones() = foto("26j-explicar-notificaciones") { ExplainAlerts {} }
    @Test @Config(qualifiers = MINIMA, fontScale = 2f) fun minima_explicar_notificaciones() = foto("26k-minima-explicar-notificaciones", letra = 2f) { ExplainAlerts {} }
    @Test @Config(qualifiers = NOCHE) fun ofrecer_sonido_oscuro() = ofrecerSonido("26h-oscuro-ofrecer-sonido")
    @Test @Config(qualifiers = MINIMA, fontScale = 2f) fun minima_ofrecer_sonido() = ofrecerSonido("26i-minima-ofrecer-sonido", letra = 2f)

    // --- Unir ---

    private fun unir(nombre: String, estado: Pairing = Pairing.Idle, cerca: Nearby? = Nearby(true), letra: Float = 1f, perdida: Boolean = false, vuelve: Boolean = false) =
        foto(nombre, letra) { JoinScreen(estado, cerca, JoinActions(), onBack = if (vuelve) ({}) else null, lost = perdida) }

    @Test fun unir_buscando() = unir("30-unir-buscando")
    @Test fun unir_encontrado() = unir("30a-unir-encontrado", cerca = CERCA)
    @Test fun unir_varios() = unir("30b-unir-varios", cerca = Nearby(true, listOf(MIO, NearPc("Portátil", "192.168.1.11:47820"))))
    @Test fun unir_tarda() = unir("30c-unir-tarda", cerca = Nearby(true, late = true))
    @Test fun unir_sin_red() = unir("30d-unir-sin-red", cerca = Nearby(false))
    @Test fun unir_numero() = unir("31-unir-numero", NUMERO, CERCA)
    @Test fun unir_no_coincide() = unir("31a-unir-no-coincide", NUMERO.copy(left = 2), CERCA)
    @Test fun unir_aceptar() = unir("31b-unir-aceptar", Pairing.Confirm, CERCA)
    @Test fun unir_unidos() = unir("31c-unir-unidos", Pairing.Joined(PC), CERCA)
    @Test fun unir_uniendo() = unir("31d-unir-uniendo", Pairing.Joining)
    @Test fun unir_no_aceptado() = unir("31e-unir-no-aceptado", Pairing.Failed(PairingError.DECLINED), CERCA)
    @Test fun unir_sin_respuesta() = unir("31f-unir-sin-respuesta", Pairing.Failed(PairingError.NO_ANSWER))
    @Test fun unir_perdida() = unir("31g-unir-perdida", perdida = true)
    @Test fun unir_otro_pc() = unir("31h-unir-otro-pc", cerca = CERCA, vuelve = true)

    @Test @Config(qualifiers = NOCHE) fun unir_oscuro() = unir("32-oscuro-unir", cerca = CERCA)
    @Test @Config(qualifiers = NOCHE) fun unir_oscuro_buscando() = unir("32a-oscuro-unir-buscando")
    @Test @Config(qualifiers = NOCHE) fun unir_oscuro_numero() = unir("32b-oscuro-unir-numero", NUMERO.copy(left = 1), CERCA)
    @Test @Config(qualifiers = NOCHE) fun unir_oscuro_aceptar() = unir("32c-oscuro-unir-aceptar", Pairing.Confirm, CERCA)
    @Test fun unir_letra_grande() = unir("33-unir-letra-200", cerca = CERCA, letra = 2f)
    @Test fun unir_numero_letra_grande() = unir("33a-unir-numero-letra-200", NUMERO.copy(left = 2), CERCA, letra = 2f)
    @Test fun unir_aceptar_letra_grande() = unir("33b-unir-aceptar-letra-200", Pairing.Confirm, CERCA, letra = 2f)
    @Test @Config(qualifiers = TUMBADO) fun unir_tumbado() = unir("34-unir-tumbado", cerca = CERCA)
    @Test @Config(qualifiers = TUMBADO) fun unir_numero_tumbado() = unir("34a-unir-numero-tumbado", NUMERO, CERCA)
    @Test @Config(qualifiers = MINIMA) fun minima_unir() = unir("85-minima-unir", cerca = CERCA, letra = 2f, perdida = true)
    @Test @Config(qualifiers = MINIMA) fun minima_numero() = unir("85a-minima-unir-numero", NUMERO.copy(left = 2), CERCA, letra = 2f)
    @Test @Config(qualifiers = MINIMA) fun minima_numero_letra_normal() = unir("85b-minima-unir-numero-letra-100", NUMERO, CERCA)
    @Test @Config(qualifiers = "es-w800dp-h1280dp-240dpi") fun unir_numero_tableta() = unir("34b-unir-numero-tableta", NUMERO, CERCA)

    // --- La cámara y el cable ---

    @Test fun camara() = foto("35-camara") { Camara() }
    @Test fun camara_con_un_pc_cerca() = foto("35a-camara-con-un-pc-cerca") { Camara(cerca = CERCA) }
    @Test fun camara_con_varios_cerca() = foto("35b-camara-con-varios-cerca") { Camara(cerca = Nearby(true, listOf(MIO, NearPc("Portátil", "b")))) }
    @Test fun camara_sin_permiso() = foto("36-camara-sin-permiso") { Camara(CameraAccess.ASK) }
    @Test fun camara_negada() = foto("36a-camara-negada") { Camara(CameraAccess.BLOCKED, CERCA) }
    @Test fun camara_codigo_ajeno() = foto("36b-camara-codigo-ajeno") { Camara(ajeno = true) }
    @Test fun camara_sin_red() = foto("36c-camara-sin-red") { Camara(cerca = Nearby(false)) }
    @Test @Config(qualifiers = TUMBADO) fun camara_tumbada() = foto("38-camara-tumbada") { Camara(cerca = CERCA) }
    @Test @Config(qualifiers = TUMBADO) fun camara_tumbada_negada() = foto("38b-camara-tumbada-negada", letra = 1.5f) { Camara(CameraAccess.BLOCKED) }
    @Test @Config(qualifiers = NOCHE) fun camara_oscura() = foto("37-oscuro-camara") { Camara(cerca = CERCA, ajeno = true) }
    @Test @Config(qualifiers = NOCHE) fun camara_oscura_sin_permiso() = foto("37b-oscuro-camara-sin-permiso") { Camara(CameraAccess.ASK) }
    @Test fun cable() = foto("39-cable") { CableScreen({}, {}) }
    @Test @Config(qualifiers = NOCHE) fun cable_oscuro() = foto("39b-oscuro-cable") { CableScreen({}, {}) }
    @Test fun cable_con_guia() = foto("39c-cable-xiaomi") { CableScreen({}, {}, guide = XIAOMI.debugging) }
    @Test @Config(qualifiers = NOCHE) fun cable_con_guia_oscuro() = foto("39d-oscuro-cable-xiaomi") { CableScreen({}, {}, guide = XIAOMI.debugging) }
    @Test @Config(qualifiers = "es-w411dp-h1300dp-420dpi") fun cable_con_guia_entero() = foto("39e-cable-samsung-entero") { CableScreen({}, {}, guide = SAMSUNG.debugging) }
    @Test @Config(qualifiers = MINIMA) fun minima_cable_con_guia() = foto("82b-minima-cable-xiaomi", letra = 2f) { CableScreen({}, {}, guide = XIAOMI.debugging) }

    @Composable
    private fun Camara(acceso: CameraAccess = CameraAccess.READY, cerca: Nearby? = Nearby(true), ajeno: Boolean = false) =
        ScanContent(acceso, cerca, ajeno, {}, ScanActions()) { Box(it.background(Color(0xFF55606B))) }

    // --- Ajustes y permisos ---

    @Test fun ajustes() = foto("40-ajustes") { Ajustes() }
    @Test @Config(qualifiers = "es-w411dp-h2500dp-420dpi")
    fun ajustes_enteros() = foto("41-ajustes-enteros") { Ajustes() }
    @Test @Config(qualifiers = "es-w411dp-h2500dp-night-420dpi")
    fun ajustes_oscuros() = foto("42-ajustes-oscuros") { Ajustes(Update.Offered(later = true)) }
    @Test @Config(qualifiers = "es-w411dp-h2500dp-420dpi")
    fun ajustes_informe_guardado() = foto("41b-ajustes-informe-guardado") { Ajustes(Update.Permission(tried = false), guardado = true) }
    @Test @Config(qualifiers = "es-w320dp-h6000dp-240dpi")
    fun minima_ajustes() = foto("86-minima-ajustes", letra = 2f) { Ajustes(Update.Offered(later = true), guardado = false) }

    private fun licencias(nombre: String, letra: Float = 1f) = foto(nombre, letra) { LicensesScreen(LICENCIAS, {}) }
    @Test fun licencias() = licencias("45-licencias")
    @Test @Config(qualifiers = NOCHE) fun licencias_de_noche() = licencias("45b-oscuro-licencias")
    @Test @Config(qualifiers = MINIMA) fun minima_licencias() = licencias("87-minima-licencias", letra = 2f)

    // --- Lo peor: pantalla mínima con la letra al doble ---

    @Test @Config(qualifiers = MINIMA)
    fun minima_inicio() = inicio("80-minima-inicio", vista(PcStatus.Silent(Silence.HOUSE_ALIVE), Link.NONE), letra = 2f)
    @Test @Config(qualifiers = MINIMA)
    fun minima_despertando() = inicio(
        "81-minima-despertando", vista(PcStatus.Starting(AHORA.mono - 22_000), Link.SEARCHING).copy(wake = WakeStep(AHORA.mono - 22_000, 48_000, true, false)), letra = 2f,
    )
    @Test @Config(qualifiers = MINIMA)
    fun minima_celular_antiguo() = inicio("81b-minima-celular-antiguo", vista(PcStatus.OtherVersion(Outdated.THIS), Link.NONE), letra = 2f)
    @Test @Config(qualifiers = MINIMA)
    fun minima_no_desperto() = inicio("81c-minima-no-desperto", APAGADO.copy(wakeFailure = WakeFailure.NO_ANSWER), letra = 2f)
    @Test @Config(qualifiers = MINIMA)
    fun minima_otra_red() = inicio("81d-minima-otra-red", APAGADO.copy(wakeBlock = WakeBlock.NO_HELPER, strangeNetwork = true), letra = 2f)
    @Test @Config(qualifiers = MINIMA) fun minima_camara() = foto("82-minima-camara", letra = 2f) { Camara(CameraAccess.BLOCKED) }
    @Test @Config(qualifiers = MINIMA) fun minima_permisos() = foto("83-minima-permisos", letra = 2f) { Permisos(PermissionsState()) }
    /** Un diálogo es otra ventana: la letra grande tiene que venirle del sistema. */
    @Test @Config(qualifiers = MINIMA, fontScale = 2f) fun minima_dialogo() = foto("84-minima-dialogo", letra = 2f) {
        Dialogo(
            stringResource(R.string.ayudante_pregunta), stringResource(R.string.ayudante_aviso), stringResource(R.string.ayudante_usar), {}, {},
            icono = R.drawable.arcilla_despertar,
        )
    }

    /** Con las barras del sistema: arriba 40 dp y abajo los tres botones. */
    private fun conBarras(nombre: String, contenido: @Composable () -> Unit) = foto(nombre) {
        val px = { dp: Int -> (dp * 2.625f).toInt() }
        val barras = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, px(40), 0, 0))
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, px(48))).build()
        DeviceConfigurationOverride(DeviceConfigurationOverride.WindowInsets(barras)) {
            Box(Modifier.fillMaxSize().pared()) {
                contenido()
                Box(Modifier.fillMaxWidth().height(40.dp).background(Color(0x33000000)))
                Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(48.dp).background(Color(0x33000000)))
            }
        }
    }

    @Test fun barras_inicio() = conBarras("70-barras-inicio") { HomeScreen(vista(PcStatus.On(near = true), Link.HOME), HomeActions(), now = { AHORA }) }
    @Test fun barras_ajustes() = conBarras("71-barras-ajustes") { Ajustes() }
    @Test fun barras_unir() = conBarras("72-barras-unir") { JoinScreen(Pairing.Idle, CERCA, JoinActions()) }

    @Test fun ajustes_letra_grande() = foto("43-ajustes-letra-200", letra = 2f) { Ajustes() }

    @Composable
    private fun Ajustes(nueva: Update? = null, guardado: Boolean? = null) = SettingsScreen(
        AppSettings(), listOf(PC, PC.copy(id = "b", name = "Portátil")), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", missing = 2, version = "0.4.0",
        actions = SettingsActions(licenses = {}), tile = QuickSpot.OFFERED, widget = QuickSpot.PLACED,
        newVersion = nueva?.let { { UpdateNotice(it, UpdateActions(), inSettings = true) } }, reported = guardado,
    )

    @Test @Config(qualifiers = "es-w411dp-h2500dp-420dpi")
    fun ajustes_con_ayudante() = foto("44-ajustes-con-ayudante") {
        SettingsScreen(
            AppSettings(), listOf(PC, PC.copy(id = "w", name = "Televisor", kind = DeviceKind.WATCHER, via = PC.id)), setOf(PC.id), PC.id, mapOf("w" to Helper.ONLINE),
            "moto g(60)", missing = 0, version = "0.1.0", actions = SettingsActions(becomeHelper = {}),
        )
    }

    @Test fun permisos_faltan() = foto("50-permisos-faltan") { Permisos(PermissionsState(notifications = true, battery = true)) }
    @Test fun permisos_listos() = foto("51-permisos-listos") {
        Permisos(PermissionsState(capture = true, secureSettings = true, accessibility = true, ime = true, battery = true, notifications = true))
    }

    @Test @Config(qualifiers = NOCHE) fun permisos_oscuros() = foto("52-oscuro-permisos") { Permisos(PermissionsState(notifications = true, battery = true)) }

    /** Lo que solo ve quien lo necesita: cada caso en claro, en oscuro y en la pantalla mínima con la letra al doble. */
    private fun permiso(nombre: String, letra: Float = 1f, estado: PermissionsState, marca: Brand = Brand(), paso: Int? = null) =
        foto(nombre, letra) { Permisos(estado, marca, paso) }

    private fun ventanas(nombre: String, letra: Float = 1f) = permiso(nombre, letra, LISTO.copy(windows = false), XIAOMI)
    private fun lo_cierra(nombre: String, letra: Float = 1f) = permiso(nombre, letra, LISTO.copy(stay = false), SAMSUNG)
    private fun pasos(nombre: String, paso: Int, letra: Float = 1f) = permiso(nombre, letra, PermissionsState(ime = true), SAMSUNG, paso)
    private fun protegido(nombre: String, letra: Float = 1f) = permiso(nombre, letra, LISTO.copy(accessibility = false, shielded = true))

    @Test fun permisos_ventanas() = ventanas("53-permisos-ventanas-de-xiaomi")
    @Test @Config(qualifiers = NOCHE) fun permisos_ventanas_oscuro() = ventanas("53b-oscuro-permisos-ventanas-de-xiaomi")
    @Test @Config(qualifiers = MINIMA) fun minima_ventanas() = ventanas("83b-minima-ventanas-de-xiaomi", letra = 2f)
    @Test fun permisos_lo_cierra() = lo_cierra("54-permisos-lo-cierra-el-celular")
    @Test @Config(qualifiers = NOCHE) fun permisos_lo_cierra_oscuro() = lo_cierra("54b-oscuro-permisos-lo-cierra-el-celular")
    @Test @Config(qualifiers = MINIMA) fun minima_lo_cierra() = lo_cierra("83c-minima-lo-cierra-el-celular", letra = 2f)
    @Test fun permisos_primer_paso() = pasos("55-permisos-paso-1", 1)
    @Test fun permisos_segundo_paso() = pasos("55a-permisos-paso-2", 2)
    @Test @Config(qualifiers = NOCHE) fun permisos_tercer_paso_oscuro() = pasos("55b-oscuro-permisos-paso-3", 3)
    @Test @Config(qualifiers = MINIMA) fun minima_primer_paso() = pasos("83d-minima-permisos-paso-1", 1)
    @Test @Config(qualifiers = MINIMA) fun minima_segundo_paso_letra() = pasos("83h-minima-permisos-paso-2-letra-200", 2, letra = 2f)
    @Test @Config(qualifiers = MINIMA) fun minima_primer_paso_letra() = pasos("83f-minima-permisos-paso-1-letra-200", 1, letra = 2f)
    @Test @Config(qualifiers = MINIMA) fun minima_permisos_final() = foto("83g-minima-permisos-final", letra = 2f, alFinal = true) { Permisos(PermissionsState(), paso = 1) }
    @Test @Config(qualifiers = TUMBADO) fun tumbado_segundo_paso() = pasos("55c-tumbado-permisos-paso-2", 2)
    @Test fun permisos_por_ahora() = permiso("57-permisos-listo-por-ahora", estado = LISTO.copy(secureSettings = false, lasting = false))
    @Test fun permisos_notificaciones() = foto("58-permisos-leer-notificaciones") { Permisos(LISTO.copy(alertsWanted = true)) }
    @Test fun permisos_protegido() = protegido("56-permisos-proteccion-avanzada")
    @Test @Config(qualifiers = NOCHE) fun permisos_protegido_oscuro() = protegido("56b-oscuro-permisos-proteccion-avanzada")
    @Test @Config(qualifiers = MINIMA) fun minima_protegido() = protegido("83e-minima-proteccion-avanzada", letra = 2f)

    @Composable
    private fun Permisos(estado: PermissionsState, marca: Brand = Brand(), paso: Int? = null) = PermissionsScreen(
        estado, Permissions.relevant(estado, marca), { Permissions.canFixHere(estado, it) }, {}, {}, brand = marca, step = paso,
    )

    // --- Notificaciones en el PC ---

    private fun apps(nombre: String, cuantas: Int, letra: Float = 1f, alFinal: Boolean = false) = foto(nombre, letra, alFinal = alFinal) {
        AlertAppsScreen(APPS.entries.take(cuantas).associate { it.toPair() }, setOf("com.4"), { _, _ -> }, {})
    }

    @Test fun apps_una() = apps("70-apps-una", 1)
    @Test fun apps_cinco() = apps("70b-apps-cinco", 5)
    @Test fun apps_cuarenta() = apps("70c-apps-cuarenta", 40)
    @Test fun apps_cuarenta_final() = apps("70d-apps-cuarenta-final", 40, alFinal = true)
    @Test @Config(qualifiers = NOCHE) fun apps_oscuro() = apps("70e-oscuro-apps", 5)
    @Test @Config(qualifiers = MINIMA) fun apps_minima() = apps("70f-minima-apps", 5, letra = 2f)

    /** El grupo «Desde el PC» entero, que queda a mitad de Ajustes. */
    private fun avisos(nombre: String, avisos: AlertsView, deja: Boolean = true, letra: Float = 1f) = foto(nombre, letra) {
        SettingsScreen(
            AppSettings(), listOf(PC), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", missing = if (deja) 0 else 1, version = "0.5.0",
            actions = SettingsActions(licenses = {}), alerts = avisos, alertsAllowed = deja, tile = QuickSpot.PLACED, widget = QuickSpot.PLACED,
        )
    }

    @Test @Config(qualifiers = ALTO) fun avisos_apagados() = avisos("71-ajustes-notificaciones-apagadas", AlertsView())
    @Test @Config(qualifiers = ALTO) fun avisos_sin_permiso() = avisos("71b-ajustes-notificaciones-sin-permiso", AlertsView(on = true), deja = false)
    @Test @Config(qualifiers = ALTO) fun avisos_encendidos() = avisos("71c-ajustes-notificaciones", AlertsView(on = true, apps = APPS, muted = setOf("com.4")))
    @Test @Config(qualifiers = "es-w411dp-h2200dp-night-420dpi")
    fun avisos_oscuro() = avisos("71d-oscuro-ajustes-notificaciones", AlertsView(on = true, outdated = setOf(PC.id), apps = APPS))
    @Test @Config(qualifiers = "es-w320dp-h5200dp-240dpi")
    fun avisos_letra() = avisos("71e-minima-ajustes-notificaciones-letra-200", AlertsView(on = true, apps = APPS), deja = false, letra = 2f)

    // --- Compartir desde otra app ---

    /** La hoja sobre lo que haya detrás, ya oscurecido. */
    private fun hoja(nombre: String, que: Sheet, letra: Float = 1f) = foto(nombre, letra) {
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.45f))) { SlidingSheet(leaving = false, {}, {}) { ShareSheet(que, SheetActions()) } }
    }

    private fun envio(nombre: String, paso: SendStep, camino: PathKind? = PathKind.LOCAL, letra: Float = 1f, seAvisa: Boolean = true) =
        hoja(nombre, Sheet.Going(Delivery(1, PC.id, PC.name, FOTOS, null, paso, camino), seAvisa), letra)

    @Test @Config(qualifiers = MOTO) fun compartir_conectando() = envio("100-compartir-conectando", SendStep.Connecting, camino = null)
    @Test @Config(qualifiers = MOTO) fun compartir_va() = envio("101-compartir-va", VA)
    /** El bulto a mitad del cable: el PC acaba de confirmar algo más. */
    @Test @Config(qualifiers = MOTO) fun compartir_viaja() = foto("101b-compartir-viaja", esperar = 1_270) {
        var paso by remember { mutableStateOf(VA) }
        LaunchedEffect(Unit) {
            delay(1_000)
            paso = VA.copy(sent = 60)
        }
        ShareSheet(Sheet.Going(Delivery(1, PC.id, PC.name, FOTOS, null, paso, PathKind.LOCAL)), SheetActions())
    }
    @Test @Config(qualifiers = NOCHE) fun compartir_va_de_noche() = envio("101c-oscuro-compartir-va", VA)
    @Test @Config(qualifiers = MINIMA) fun minima_compartir_va() = envio("101d-minima-compartir-va", VA, letra = 2f)
    @Test @Config(qualifiers = MINIMA) fun minima_compartir_letra_normal() = envio("101e-minima-compartir-letra-100", VA)
    @Test @Config(qualifiers = TUMBADO) fun compartir_tumbado() = envio("101f-compartir-tumbado", VA)
    @Test @Config(qualifiers = "es-w800dp-h1280dp-240dpi") fun compartir_en_tableta() = envio("101g-tableta-compartir", VA)
    @Test @Config(qualifiers = MOTO) fun compartir_espera_a_la_otra_app() = envio("100b-compartir-espera-a-la-otra-app", SendStep.Preparing(tied = true), camino = null)
    @Test @Config(qualifiers = MINIMA) fun minima_compartir_espera_a_la_otra_app() =
        envio("100c-minima-compartir-espera-a-la-otra-app", SendStep.Preparing(tied = true), camino = null, letra = 2f)
    @Test @Config(qualifiers = MOTO) fun compartir_sin_avisos() = envio("101h-compartir-sin-avisos", VA, seAvisa = false)
    @Test @Config(qualifiers = NOCHE) fun compartir_sin_avisos_de_noche() = envio("101i-oscuro-compartir-sin-avisos", VA, seAvisa = false)
    @Test @Config(qualifiers = MINIMA) fun minima_compartir_sin_avisos() = envio("101j-minima-compartir-sin-avisos", VA, letra = 2f, seAvisa = false)
    @Test @Config(qualifiers = TUMBADO) fun tumbado_compartir_sin_avisos() = envio("101k-tumbado-compartir-sin-avisos", VA, seAvisa = false)
    @Test @Config(qualifiers = MOTO) fun compartir_se_corto() = envio("102-compartir-se-corto", SendStep.Broken)
    @Test @Config(qualifiers = MOTO) fun compartir_llego() = envio("103-compartir-llego", SendStep.Done)
    @Test @Config(qualifiers = NOCHE) fun compartir_llego_de_noche() = envio("103b-oscuro-compartir-llego", SendStep.Done)
    @Test @Config(qualifiers = MOTO) fun compartir_copiado() =
        hoja("104-compartir-copiado", Sheet.Going(Delivery(1, PC.id, PC.name, emptyList(), "https://www.ejemplo.com/recetas/pan?pagina=2", SendStep.Done, PathKind.LOCAL)))
    @Test @Config(qualifiers = MOTO) fun compartir_no_responde() =
        envio("105-compartir-no-responde", SendStep.Failed(SendProblem.NO_ANSWER, 0, again = true), camino = null)
    @Test @Config(qualifiers = MOTO) fun compartir_a_medias() = envio("106-compartir-a-medias", SendStep.Failed(SendProblem.NO_SPACE, 1, again = true))
    @Test @Config(qualifiers = MINIMA) fun minima_compartir_falla() =
        envio("106b-minima-compartir-falla", SendStep.Failed(SendProblem.CANNOT_WRITE, 0, again = true), letra = 2f)
    @Test @Config(qualifiers = MOTO) fun compartir_pc_antiguo() = envio("107-compartir-pc-antiguo", SendStep.Failed(SendProblem.OLD_PC, 0, again = false))
    @Test @Config(qualifiers = MOTO) fun compartir_a_cual() =
        hoja("108-compartir-a-cual", Sheet.Choose(listOf(PC, PC.copy(id = "b", name = "DESKTOP-4F8J2K1")), PC.id, FOTOS.take(1), null))
    @Test @Config(qualifiers = NOCHE) fun compartir_a_cual_de_noche() =
        hoja("108b-oscuro-compartir-a-cual", Sheet.Choose(listOf(PC, PC.copy(id = "b", name = "DESKTOP-4F8J2K1")), PC.id, emptyList(), "Reunión el lunes a las nueve en la sala grande"))
    @Test @Config(qualifiers = MOTO) fun compartir_sin_pc() = hoja("109-compartir-sin-pc", Sheet.NoPc)
    @Test @Config(qualifiers = MOTO) fun compartir_no_se_puede() = hoja("110-compartir-no-se-puede", Sheet.Nothing)

    // --- Ayudante ---

    private fun ayudante(
        nombre: String, vista: PcView?, falta: HelperNeed? = null, riesgo: HelperRisk? = null, televisor: Boolean = false, letra: Float = 1f,
    ) = foto(nombre, letra) { HelperScreen(vista, falta, riesgo, televisor, canScan = !televisor, HelperActions(), now = { AHORA }) }

    @Test fun ayudante() = ayudante("60-ayudante", APAGADO)
    @Test fun ayudante_con_riesgo() = ayudante("60b-ayudante-bateria", vista(PcStatus.On(near = true), Link.HOME), riesgo = HelperRisk.BATTERY)
    @Test fun ayudante_bloqueado() = ayudante("60c-ayudante-bloqueo", APAGADO, riesgo = HelperRisk.LOCKED)
    @Test fun ayudante_sin_uso() = ayudante("60j-ayudante-sin-uso", vista(PcStatus.On(near = true), Link.HOME), riesgo = HelperRisk.UNUSED)
    @Test fun ayudante_sin_red() = ayudante("60d-ayudante-sin-red", vista(PcStatus.Silent(Silence.PHONE_OFFLINE), Link.NONE), HelperNeed.NETWORK)
    @Test fun ayudante_sin_celular() = ayudante("60e-ayudante-sin-celular", vista(PcStatus.On(near = true), Link.HOME), HelperNeed.PHONE)
    @Test fun ayudante_no_desperto() = ayudante("60f-ayudante-no-desperto", APAGADO.copy(wakeFailure = WakeFailure.NO_ANSWER))
    @Test fun ayudante_sin_unir() = ayudante("60g-ayudante-sin-unir", null, HelperNeed.PC)
    @Test @Config(qualifiers = NOCHE) fun ayudante_oscuro() = ayudante("60h-ayudante-oscuro", APAGADO, riesgo = HelperRisk.LOCKED)
    @Test fun ayudante_letra_grande() = ayudante("60i-ayudante-letra-200", APAGADO, riesgo = HelperRisk.LOCKED, letra = 2f)

    @Test @Config(qualifiers = TELEVISOR)
    fun televisor() = ayudante("61-ayudante-televisor", APAGADO, televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_reposo() = ayudante("61b-televisor-reposo", vista(PcStatus.On(near = true), Link.HOME), riesgo = HelperRisk.STANDBY, televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_sin_internet() = ayudante("61c-televisor-sin-internet", APAGADO, HelperNeed.INTERNET, televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_despertando() = ayudante("61d-televisor-despertando", despertando(22_000), televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_no_desperto() = ayudante("61e-televisor-no-desperto", APAGADO.copy(wakeFailure = WakeFailure.NO_ANSWER), televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_sin_unir() = ayudante("62-ayudante-televisor-sin-unir", null, HelperNeed.PC, televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_que_dejo_de_serlo() = foto("62b-televisor-que-dejo-de-serlo") { FormerHelperScreen({}) }
    @Test @Config(qualifiers = "es-w960dp-h540dp-land-television-night-xhdpi")
    fun televisor_oscuro() = ayudante("61f-televisor-oscuro", APAGADO, televisor = true)
    @Test @Config(qualifiers = TELEVISOR)
    fun televisor_dejar() = foto("64-televisor-dejar") {
        Dialogo(
            stringResource(R.string.ayudante_dejar_pregunta), stringResource(R.string.ayudante_dejar_aviso), stringResource(R.string.ayudante_dejar), {}, {},
            icono = R.drawable.arcilla_desconectar,
        )
    }

    /** La portada de Slipcast entre las aplicaciones de un televisor: de aquí sale `drawable-nodpi/portada.webp`. */
    @Test @Config(qualifiers = "es-w320dp-h180dp-land-television-xhdpi")
    fun televisor_portada() = foto("65-portada") {
        Row(Modifier.fillMaxSize().padding(start = 14.dp, end = 22.dp), Arrangement.Center, Alignment.CenterVertically) {
            Image(painterResource(R.drawable.pareja), null, Modifier.size(144.dp))
            Text("Slipcast", color = Mirror.colores.tinta, style = Mirror.titulo.copy(fontSize = 34.sp), maxLines = 1)
        }
    }

    private companion object {
        /** A tamaño real, para juzgar la nitidez. */
        val ENTERAS = setOf("02-inicio-despierto", "30a-unir-encontrado", "31-unir-numero", "65-portada")
        val AHORA = Now(mono = 5_000_000, wall = 1_798_000_000_000)
        val PC = Peer("a", DeviceKind.PC, "PC de la sala", listOf(listOf(1, 2, 3, 4, 5, 6)))
        val MIO = NearPc("Despacho-PC", "192.168.1.10:47820")
        val CERCA = Nearby(true, listOf(MIO))
        val NUMERO = Pairing.Digits(MIO.name, "048291", 3)
        fun vista(estado: PcStatus, enlace: Link) = PcView(PC, estado, enlace)
        val APAGADO = vista(PcStatus.Off(AHORA.wall - 3_600_000), Link.NONE)
        val AUSENTE = mapOf("w" to Helper.OFFLINE)
        val LISTO = PermissionsState(true, true, true, true, true, true)
        val FOTOS = listOf("IMG_20261226_055512.jpg", "WhatsApp Image 2026-12-26 at 05.55.12.jpeg", "Vacaciones.mp4")
        val VA = SendStep.Going(1, 45, 100)
        /** Como quedará el archivo: primero, de quién es cada cosa; después, cada licencia entera. */
        val LICENCIAS = Licenses.paragraphs(
            """
            Slipcast lleva dentro el trabajo de otras personas. Aquí está de quién es cada parte y con qué condiciones la comparte.

            androidx.activity 1.13.1, Apache-2.0
            androidx.camera 1.7.0, Apache-2.0 y BSD-3-Clause
            str0m 0.26.0, MIT o Apache-2.0
            Tabler Icons 3.61, MIT

            Apache License
            Version 2.0, January 2004
            http://www.apache.org/licenses/

            TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

            1. Definitions.

            "License" shall mean the terms and conditions for use, reproduction, and distribution as defined by Sections 1 through 9 of this document.

            "Licensor" shall mean the copyright owner or entity authorized by the copyright owner that is granting the License.
            """.trimIndent(),
        )
        /** Como las hay: alguna con el nombre largo, y dos que se llaman igual. */
        val APPS = listOf("WhatsApp", "Gmail", "Mensajes", "Banco", "Aplicación de mensajería de la universidad", "Mensajes")
            .let { reales -> (reales + (7..40).map { "Aplicación $it" }) }.withIndex().associate { (n, nombre) -> "com.${n + 1}" to nombre }
        private val IDIOMA = System.getProperty("idioma") ?: "es"
        private val MARCAS = Brand.read(File("src/main/res/raw${if (IDIOMA == "en") "" else "-$IDIOMA"}/marcas.json").readText())
        val XIAOMI = Brand.pick(MARCAS, "Xiaomi", "Redmi")
        val SAMSUNG = Brand.pick(MARCAS, "samsung", "samsung")
    }
}

private const val MOTO = "es-w411dp-h914dp-420dpi"
private const val NOCHE = "es-w411dp-h914dp-night-420dpi"
private const val TUMBADO = "es-w914dp-h411dp-land-420dpi"
private const val MINIMA = "es-w320dp-h533dp-240dpi"
private const val ALTO = "es-w411dp-h2200dp-420dpi"
private const val TELEVISOR = "es-w960dp-h540dp-land-television-xhdpi"
