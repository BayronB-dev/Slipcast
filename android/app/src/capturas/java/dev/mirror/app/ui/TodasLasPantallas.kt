package dev.mirror.app.ui

import android.app.Application
import android.graphics.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.ForcedSize
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.then
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.core.graphics.createBitmap
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.DesktopState
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Link
import dev.mirror.app.core.MonitorInfo
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Nearby
import dev.mirror.app.core.Now
import dev.mirror.app.core.Outdated
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Silence
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import dev.mirror.app.core.WakeBlock
import dev.mirror.app.core.WakeFailure
import dev.mirror.app.service.Brand
import dev.mirror.app.service.Permissions
import dev.mirror.app.service.PermissionsState
import dev.mirror.app.session.Ending
import dev.mirror.app.session.ModifierKey
import dev.mirror.app.session.Phase
import dev.mirror.app.session.SessionState
import dev.mirror.app.session.Volume
import dev.mirror.app.session.ui.SessionActions
import dev.mirror.app.session.ui.SessionBar
import dev.mirror.app.session.ui.SessionOverlay
import dev.mirror.app.session.ui.SessionUi
import dev.mirror.app.session.ui.Shortcut
import dev.mirror.app.session.ui.TabPlace
import dev.mirror.app.ui.home.HomeActions
import dev.mirror.app.ui.home.HomeScreen
import dev.mirror.app.ui.pair.CableScreen
import dev.mirror.app.ui.pair.CameraAccess
import dev.mirror.app.ui.pair.JoinActions
import dev.mirror.app.ui.pair.JoinScreen
import dev.mirror.app.ui.pair.ScanActions
import dev.mirror.app.ui.pair.ScanContent
import dev.mirror.app.ui.settings.LicensesScreen
import dev.mirror.app.ui.settings.PermissionsScreen
import dev.mirror.app.ui.settings.QuickSpot
import dev.mirror.app.ui.settings.SettingsActions
import dev.mirror.app.ui.settings.SettingsScreen
import dev.mirror.app.ui.theme.MirrorTema
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Lo que tiene que cumplir cualquier pantalla. Las nuevas, a la lista. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = "es-w411dp-h914dp-420dpi")
class TodasLasPantallas {
    @get:Rule val rule = createComposeRule()

    private val pantallas: List<Pair<String, @Composable () -> Unit>> = listOf(
        "inicio, buscando" to { Inicio(vista(PcStatus.Searching, Link.SEARCHING)) },
        "inicio" to { Inicio(EN_CASA, sinAccesibilidad = true) },
        "inicio, conectado" to { Inicio(EN_CASA.copy(connected = true)) },
        "inicio, apagado" to { Inicio(vista(PcStatus.Off(0), Link.NONE)) },
        "inicio, reiniciando" to { Inicio(vista(PcStatus.Restarting, Link.SEARCHING)) },
        "inicio, apagándose" to { Inicio(EN_CASA.copy(power = PowerStep.Accepted(PowerAction.SHUTDOWN))) },
        "inicio, despidiéndose" to {
            Inicio(vista(PcStatus.Off(0), Link.NONE).copy(connected = true, strangeNetwork = true, wakeBlock = WakeBlock.NO_HELPER))
        },
        "inicio, no despertó" to { Inicio(vista(PcStatus.Off(0), Link.NONE).copy(wakeFailure = WakeFailure.NO_ANSWER)) },
        "inicio, versión antigua" to { Inicio(vista(PcStatus.OtherVersion(Outdated.THIS), Link.NONE)) },
        "inicio, lo cerró el celular" to { HomeScreen(EN_CASA, HomeActions(), closed = true, now = { Now(mono = 5_000_000, wall = 1_798_000_000_000) }) },
        "inicio, el PC no tiene imagen" to { Inicio(vista(PcStatus.On(near = true, noPicture = true), Link.HOME)) },
        "inicio, el PC olvidó este celular" to { Inicio(vista(PcStatus.Silent(Silence.FORGOTTEN), Link.NONE)) },
        "inicio, sin conocer su cable" to { Inicio(vista(PcStatus.Off(0), Link.NONE).copy(wakeBlock = WakeBlock.NO_ADDRESS)) },
        "inicio, falta la ventana" to { HomeScreen(EN_CASA, HomeActions(), cannotShow = true, now = { Now(mono = 5_000_000, wall = 1_798_000_000_000) }) },
        "inicio, versión nueva" to { VersionNueva(Update.Offered(later = false)) },
        "inicio, trayendo la versión nueva" to { VersionNueva(Update.Fetching(6_000_000, 13_830_000)) },
        "inicio, falta el permiso de instalar" to { VersionNueva(Update.Permission(tried = false)) },
        "inicio, instalando" to { VersionNueva(Update.Installing) },
        "inicio, la marca no deja instalar" to { VersionNueva(Update.Permission(tried = true), SAMSUNG.update) },
        "inicio, no se pudo instalar" to { VersionNueva(Update.Failed(UpdateProblem.UNKNOWN)) },
        "inicio, ofrece entrar al abrir" to { HomeScreen(EN_CASA, HomeActions(), offerEnter = true, now = { Now(mono = 5_000_000, wall = 1_798_000_000_000) }) },
        "unir, clave perdida" to { Unir(perdida = true) },
        "unir, tarda" to { Unir(cerca = Nearby(true, late = true)) },
        "unir, sin red" to { Unir(cerca = Nearby(false)) },
        "unir, encontrado" to { Unir(cerca = CERCA) },
        "unir, varios" to { Unir(cerca = Nearby(true, CERCA.pcs + NearPc("LAPTOP-9QX2M7RT", "b"))) },
        "unir, el número" to { Unir(Pairing.Digits(PC.name, "048291", 3), CERCA) },
        "unir, no coincide" to { Unir(Pairing.Digits(PC.name, "048291", 2), CERCA) },
        "unir, falta aceptar" to { Unir(Pairing.Confirm, CERCA) },
        "unir, sin respuesta" to { Unir(Pairing.Failed(PairingError.NO_ANSWER), CERCA) },
        "unidos" to { Unir(Pairing.Joined(PC)) },
        "cámara" to { Camara(CameraAccess.READY, ajeno = true) },
        "cámara, bloqueada" to { Camara(CameraAccess.BLOCKED) },
        "cable" to { CableScreen({}, {}) },
        "cable, con guía" to { CableScreen({}, {}, guide = XIAOMI.debugging) },
        "permisos" to { Permisos(PermissionsState(battery = true)) },
        "permisos, ventanas de Xiaomi" to { Permisos(LISTO.copy(windows = false), XIAOMI) },
        "permisos, lo cierra el celular" to { Permisos(LISTO.copy(stay = false), SAMSUNG) },
        "permisos, interruptor bloqueado" to { Permisos(PermissionsState(), XIAOMI, bloqueado = true) },
        "permisos, Protección avanzada" to { Permisos(LISTO.copy(accessibility = false, shielded = true)) },
        "ajustes" to { Ajustes(QuickSpot.PLACED) },
        "ajustes, a mano" to { Ajustes(QuickSpot.BY_HAND) },
        "ajustes, versión nueva e informe" to { Ajustes(QuickSpot.PLACED, Update.Offered(later = true), guardado = false) },
        // Sin las direcciones web: con letra grande no caben en un renglón, y partirlas es lo suyo.
        "licencias" to { LicensesScreen(listOf("androidx.activity 1.13.1, Apache-2.0", "Apache License, Version 2.0, January 2004"), {}) },
        "sesión, buscando" to { Sesion(SessionState()) },
        "sesión, terminada" to { Sesion(SessionState(Phase.ENDED, Ending.CLOSED)) },
        "sesión, pantalla apagada" to { Sesion(SessionState(Phase.ENDED, Ending.SCREEN_OFF)) },
        "sesión, el PC no puede" to { Sesion(SessionState(Phase.ENDED, Ending.CANNOT_SHOW)) },
        "sesión, cortada" to { Sesion(SessionState(Phase.INTERRUPTED, picture = true)) },
        "sesión, bloqueado" to { Sesion(VIENDO.copy(desktop = DesktopState(locked = true))) },
        "sesión, menú" to { Sesion(VIENDO.copy(monitors = listOf(0, 1).map { MonitorInfo(it, "", 1920, 1080, 60, it == 0) })) { menu = true; volume = Volume(8, 15) } },
        "sesión, teclas" to { Sesion(VIENDO) { bar = true } },
    )

    @Composable
    private fun Inicio(vista: PcView, sinAccesibilidad: Boolean = false) =
        HomeScreen(vista, HomeActions(), cannotControl = sinAccesibilidad, now = { Now(mono = 5_000_000, wall = 1_798_000_000_000) })

    @Composable
    private fun VersionNueva(paso: Update, consejo: String? = null) = HomeScreen(
        EN_CASA, HomeActions(), newVersion = { UpdateNotice(paso, UpdateActions(), it, consejo) }, now = { Now(mono = 5_000_000, wall = 1_798_000_000_000) },
    )

    @Composable
    private fun Unir(estado: Pairing = Pairing.Idle, cerca: Nearby? = Nearby(true), perdida: Boolean = false) =
        JoinScreen(estado, cerca, JoinActions(), lost = perdida)

    @Composable
    private fun Camara(acceso: CameraAccess, ajeno: Boolean = false) = ScanContent(acceso, CERCA, ajeno, {}, ScanActions()) {}

    @Composable
    private fun Permisos(estado: PermissionsState, marca: Brand = Brand(), bloqueado: Boolean = false) = PermissionsScreen(
        estado, Permissions.relevant(estado, marca), { Permissions.canFixHere(estado, it) }, {}, {}, brand = marca, locked = bloqueado,
    )

    @Composable
    private fun Ajustes(acceso: QuickSpot, nueva: Update? = null, guardado: Boolean? = null) = SettingsScreen(
        AppSettings(), listOf(PC, PC.copy(id = "b", name = "LAPTOP-9QX2M7RT")), setOf(PC.id), PC.id, emptyMap(), "moto g(60)", 2, "1", SettingsActions(licenses = {}),
        tile = acceso, widget = acceso, newVersion = nueva?.let { { UpdateNotice(it, UpdateActions(), inSettings = true) } }, reported = guardado,
    )

    @Composable
    private fun Sesion(estado: SessionState, abre: SessionUi.() -> Unit = {}) = Box(Modifier.fillMaxSize()) {
        val ui = SessionUi(MutableStateFlow(estado), MutableStateFlow(AppSettings()), MutableStateFlow(emptyMap()), PC.name, TabPlace()).apply(abre)
        Box(Modifier.align(Alignment.BottomCenter)) { SessionBar(ui, Nada) }
        SessionOverlay(ui, Nada)
    }

    private var cual by mutableIntStateOf(0)
    private var tamano by mutableStateOf(DpSize(411.dp, 914.dp))
    private var letra by mutableStateOf(1f)

    private fun ver() {
        rule.mainClock.autoAdvance = false
        rule.setContent {
            DeviceConfigurationOverride(DeviceConfigurationOverride.ForcedSize(tamano) then DeviceConfigurationOverride.FontScale(letra)) {
                MirrorTema { Box(Modifier.fillMaxSize()) { key(cual) { pantallas[cual].second() } } }
            }
        }
    }

    private fun pasa(ms: Long) {
        rule.waitForIdle()
        rule.mainClock.advanceTimeBy(ms)
        rule.waitForIdle()
    }

    // --- En reposo no se dibuja ---

    private val aparte = Canvas(createBitmap(4, 4))

    /** En cuántos cuadros hay que volver a dibujar la ventana, por lo que sea, mientras pasa ese tiempo. */
    private fun dibujos(ms: Long): Int {
        val ventana = (rule.onAllNodes(isRoot())[0].fetchSemanticsNode().root as ViewRootForTest).view
        return (0 until ms step 32).count {
            // Aquí no se dibuja solo: así lo siguiente que quede pendiente es nuevo.
            rule.runOnUiThread { ventana.draw(aparte) }
            pasa(32)
            ventana.isDirty
        }
    }

    @Test
    fun en_reposo_ninguna_dibuja() {
        ver()
        pasa(1_000)
        assertTrue("buscando se dibuja sin parar", dibujos(1_000) > 25)
        for ((n, pantalla) in pantallas.withIndex()) {
            cual = n
            // Las imágenes que faltan se leen aparte, en tiempo de verdad.
            repeat(10) {
                pasa(100)
                Thread.sleep(15)
            }
            // El minuto sin novedades tras el que dejan de moverse, y lo que tardan en posarse.
            pasa(75_000)
            assertEquals(pantalla.first, 0, dibujos(5_000))
        }
        cual = 1
        pasa(3_000)
        val parpadeos = dibujos(20_000)
        assertTrue("antes de ese rato, solo los parpadeos: $parpadeos", parpadeos in 1..2 * 10)
    }

    // --- Los textos caben ---

    /** Los que se cortan o parten una palabra en dos renglones; tras un guion no la parten. */
    private fun malPuestos(): List<String> =
        rule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsActions.GetTextLayoutResult), useUnmergedTree = true).fetchSemanticsNodes().mapNotNull { nodo ->
            val texto = mutableListOf<TextLayoutResult>().also { nodo.config[SemanticsActions.GetTextLayoutResult].action!!(it) }.single()
            val letras = texto.layoutInput.text.text
            val partida = (0 until texto.lineCount - 1).map(texto::getLineEnd).any { !letras[it - 1].isWhitespace() && letras[it - 1] != '-' && !letras[it].isWhitespace() }
            letras.takeIf { partida || (0 until texto.lineCount).any(texto::isLineEllipsized) }
        }

    private fun enTodosLosTamanos(mira: (medida: Pair<Int, Int>, escala: Float) -> Unit) {
        for (medida in listOf(320 to 533, 360 to 640, 411 to 914, 640 to 360, 914 to 411)) for (escala in listOf(1f, 1.15f, 1.3f, 2f)) {
            tamano = DpSize(medida.first.dp, medida.second.dp)
            letra = escala
            mira(medida, escala)
        }
    }

    @Test
    fun ningun_texto_se_corta_ni_parte_una_palabra() {
        ver()
        val fallos = mutableListOf<String>()
        enTodosLosTamanos { medida, escala ->
            for ((n, pantalla) in pantallas.withIndex()) {
                cual = n
                pasa(700)
                malPuestos().mapTo(fallos) { "${pantalla.first}, $medida, letra $escala: $it" }
            }
        }
        assertEquals(fallos.joinToString("\n"), 0, fallos.size)
    }

    /** Al unir hay una sola cosa que hacer en cada momento, y no puede quedar bajo el borde. */
    @Test
    fun al_unir_lo_que_toca_hacer_se_ve_sin_desplazar() {
        ver()
        val fallos = mutableListOf<String>()
        for ((medida, escala) in listOf((320 to 533) to 1f, (360 to 640) to 1f, (360 to 640) to 1.3f, (411 to 914) to 2f)) {
            tamano = DpSize(medida.first.dp, medida.second.dp)
            letra = escala
            for ((n, pantalla) in pantallas.withIndex()) if (pantalla.first.startsWith("unir")) {
                cual = n
                pasa(700)
                val primero = rule.onAllNodes(hasClickAction()).fetchSemanticsNodes().first()
                if (primero.boundsInRoot.height < primero.size.height - 1) fallos += "${pantalla.first}, $medida, letra $escala"
            }
        }
        assertEquals(fallos.joinToString("\n"), 0, fallos.size)
    }

    /** Lo que avisa la cámara dura unos segundos: tiene que verse entero, sin desplazar nada. */
    @Test
    fun lo_que_avisa_la_camara_se_ve_entero() {
        ver()
        cual = pantallas.indexOfFirst { it.first == "cámara" }
        val fallos = mutableListOf<String>()
        enTodosLosTamanos { medida, escala ->
            pasa(700)
            val aviso = rule.onNodeWithText("Ese código no es de Slipcast. Escanea el que aparece en el PC.").fetchSemanticsNode()
            if (aviso.boundsInRoot.height < aviso.size.height - 1) fallos += "$medida, letra $escala: ${aviso.boundsInRoot.height} de ${aviso.size.height}"
        }
        assertEquals(fallos.joinToString("\n"), 0, fallos.size)
    }

    internal object Nada : SessionActions {
        override fun openMenu() = Unit
        override fun toggleKeyboard() = Unit
        override fun toggleSoftKeyboard() = Unit
        override fun keyDown(code: Int) = Unit
        override fun keyUp(code: Int) = Unit
        override fun latch(modifier: ModifierKey) = Unit
        override fun run(shortcut: Shortcut) = Unit
        override fun change(change: (AppSettings) -> AppSettings) = Unit
        override fun volume(up: Boolean) = Unit
        override fun pickMonitor(index: Int) = Unit
        override fun turn() = Unit
        override fun lockPc() = Unit
        override fun cancelPower() = Unit
        override fun moveTab(place: TabPlace) = Unit
        override fun retry() = Unit
        override fun leave() = Unit
        override fun covered(from: Int?) = Unit
    }

    private companion object {
        /** Como los llama Windows de fábrica: sin espacios por donde partirse. */
        val PC = Peer("a", DeviceKind.PC, "DESKTOP-4F8J2K1", listOf(listOf(1, 2, 3, 4, 5, 6)))
        fun vista(estado: PcStatus, enlace: Link) = PcView(PC, estado, enlace)
        val EN_CASA = vista(PcStatus.On(near = true), Link.HOME)
        val CERCA = Nearby(true, listOf(NearPc(PC.name, "a")))
        val VIENDO = SessionState(Phase.LIVE, picture = true)
        val LISTO = PermissionsState(true, true, true, true, true, true)
        private val MARCAS = Brand.read(File("src/main/res/raw/marcas.json").readText())
        val XIAOMI = Brand.pick(MARCAS, "Xiaomi", "Redmi")
        val SAMSUNG = Brand.pick(MARCAS, "samsung", "samsung")
    }
}
