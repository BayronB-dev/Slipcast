package dev.mirror.app.ui.escena

import android.app.Application
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.WindowInsets
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.click
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeUp
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.core.graphics.Insets
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.test.platform.app.InstrumentationRegistry
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.RoborazziOptions
import com.github.takahirom.roborazzi.captureRoboImage
import dev.mirror.app.R
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Link
import dev.mirror.app.core.Now
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerStep
import dev.mirror.app.core.Refusal
import dev.mirror.app.session.screen.Entrance
import dev.mirror.app.session.ui.LocalEntrance
import dev.mirror.app.session.ui.ScenePage
import dev.mirror.app.session.ui.preparing
import dev.mirror.app.session.ui.searching
import dev.mirror.app.ui.componentes.AccionArcilla
import dev.mirror.app.ui.home.HomeActions
import dev.mirror.app.ui.home.HomeScreen
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.MirrorTema
import dev.mirror.app.ui.theme.pared
import kotlin.math.abs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Fotos de las historias que cuenta la escena, momento a momento. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = MOTO)
class EscenaEnVivo {
    @get:Rule val rule = createComposeRule()

    private var vista by mutableStateOf(vista(PcStatus.Searching, Link.SEARCHING))

    private fun ver(letra: Float = 1f, contenido: @Composable () -> Unit) {
        rule.mainClock.autoAdvance = false
        rule.setContent {
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, letra)) {
                MirrorTema { Box(Modifier.fillMaxSize().pared()) { contenido() } }
            }
        }
    }

    private fun inicio() = ver { HomeScreen(vista, HomeActions(), now = { AHORA }) }

    /** Lo que se lee aparte, como los cuerpos, tarda en tiempo real. */
    private fun pasa(ms: Long) {
        for (i in 0 until ms step 32) {
            rule.mainClock.advanceTimeBy(32)
            rule.waitForIdle()
            Thread.sleep(2)
        }
    }

    @OptIn(ExperimentalRoborazziApi::class)
    private fun foto(nombre: String, entera: Boolean = false) = rule.onAllNodes(isRoot())[0].captureRoboImage(
        "${System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }}/escena-$nombre.png",
        RoborazziOptions(recordOptions = RoborazziOptions.RecordOptions(resizeScale = if (entera) 1.0 else 0.5)),
    )

    /** Cada momento, en milisegundos desde el cambio. */
    private fun historia(nombre: String, de: PcView, a: PcView, vararg momentos: Long) {
        vista = de
        inicio()
        pasa(1500)
        vista = a
        var ahora = 0L
        for (momento in momentos) {
            pasa(momento - ahora)
            ahora = momento
            foto("$nombre-${"%04d".format(momento)}")
        }
    }

    @Test fun conecta() = historia("conecta", vista(PcStatus.Searching, Link.SEARCHING), EN_CASA, 0, 400, 700, 900, 1500, 3500)
    @Test @Config(qualifiers = NOCHE)
    fun conecta_de_noche() = historia("noche", vista(PcStatus.Searching, Link.SEARCHING), EN_CASA, 0, 400, 700, 900, 1500, 3500)
    @Test fun se_duerme() = historia("duerme", EN_CASA, vista(PcStatus.Off(0), Link.NONE), 200, 700, 1500, 3000)
    @Test @Config(qualifiers = NOCHE)
    fun se_duerme_de_noche() = historia("noche-duerme", EN_CASA, vista(PcStatus.Off(0), Link.NONE), 200, 700, 1500, 3000)
    @Test fun despierta() = historia("despierta", vista(PcStatus.Off(0), Link.NONE), vista(PcStatus.Starting(AHORA.mono), Link.SEARCHING), 300, 700, 1100, 2000)
    @Test fun reinicia() = historia("reinicia", EN_CASA, vista(PcStatus.Restarting, Link.SEARCHING), 200, 600, 800, 1200, 2500)
    @Test fun se_corta() = historia("corta", EN_CASA.copy(connected = true), EN_CASA.copy(link = Link.BROKEN, connected = true), 100, 300, 600, 2500)
    @Test fun rele() = historia("rele", vista(PcStatus.On(near = false), Link.DIRECT), vista(PcStatus.On(near = false), Link.RELAY), 0, 2000)
    @Test fun bloqueado_desde_otro_sitio() =
        historia("bloqueado", EN_CASA, vista(PcStatus.On(near = true, locked = true), Link.HOME), 100, 300, 600, 1500)
    @Test fun apagandose() = historia("apagandose", EN_CASA, EN_CASA.copy(power = PowerStep.Accepted(PowerAction.SHUTDOWN)), 300, 1500)

    private fun candado(nombre: String) {
        vista = EN_CASA
        inicio()
        pasa(1500)
        rule.onNodeWithText("Bloquear").performClick()
        vista = EN_CASA.copy(power = PowerStep.Asked(PowerAction.LOCK))
        pasa(64)
        foto("$nombre-ida-0000")
        // El PC dice que lo hizo, y aún tarda en contar que está bloqueado.
        vista = EN_CASA
        for (ms in listOf(64, 96, 96, 128, 1200)) {
            pasa(ms.toLong())
            foto("$nombre-ida-${"%04d".format(rule.mainClock.currentTime)}")
        }
        vista = vista(PcStatus.On(near = true, locked = true), Link.HOME)
        pasa(1000)
        vista = EN_CASA
        for (ms in listOf(200, 200, 160, 320, 600)) {
            pasa(ms.toLong())
            foto("$nombre-vuelta-${"%04d".format(rule.mainClock.currentTime)}")
        }
    }

    @Test fun el_candado_sale_de_su_boton_y_vuelve() = candado("candado")
    @Test @Config(qualifiers = NOCHE)
    fun el_candado_de_noche() = candado("noche-candado")

    // --- Las acciones ---

    private fun caben(nombre: String, letra: Float, filas: Int) {
        vista = EN_CASA.copy(connected = true)
        ver(letra) { HomeScreen(vista, HomeActions(), now = { AHORA }) }
        pasa(1500)
        rule.onRoot().performTouchInput { swipeUp() }
        pasa(900)
        foto(nombre)
        val sitios = listOf("Cortar", "Bloquear", "Reiniciar", "Apagar").map { rule.onNodeWithText(it).fetchSemanticsNode().boundsInRoot }
        assertEquals(filas, sitios.map { it.top }.distinct().size)
        val pantalla = rule.onAllNodes(isRoot())[0].fetchSemanticsNode().boundsInRoot
        for ((i, uno) in sitios.withIndex()) {
            assertTrue("$uno", uno.left >= pantalla.left && uno.right <= pantalla.right)
            assertTrue("zona táctil de $uno", uno.width >= 48 * 1.5f && uno.height >= 48 * 1.5f)
            for (otro in sitios.drop(i + 1)) assertFalse("$uno y $otro", uno.overlaps(otro))
        }
    }

    @Test @Config(qualifiers = MINIMA) fun cuatro_acciones_caben_en_320_dp() = caben("cuatro-320", 1f, filas = 1)
    @Test @Config(qualifiers = MINIMA) fun cuatro_acciones_caben_con_letra_al_doble() = caben("cuatro-320-letra-200", 2f, filas = 2)

    /** Mientras no se pueden usar, siguen a la vista pero no se leen ni se pulsan. */
    @Test fun una_accion_apagada_no_responde() {
        val hecho = mutableListOf<String>()
        var activa by mutableStateOf(false)
        var fuera by mutableStateOf(false)
        ver { AccionArcilla("Bloquear", R.drawable.arcilla_bloquear, { hecho += "bloquear" }, activa = activa, fuera = fuera) }
        pasa(600)
        rule.onAllNodesWithText("Bloquear").assertCountEquals(0)
        rule.onRoot().performTouchInput { click(Offset(90f, 90f)) }
        activa = true
        fuera = true
        pasa(600)
        rule.onRoot().performTouchInput { click(Offset(90f, 90f)) }
        assertEquals("ni apagada ni con la pieza fuera", emptyList<String>(), hecho)
        fuera = false
        pasa(600)
        rule.onNodeWithText("Bloquear").performClick()
        assertEquals(listOf("bloquear"), hecho)
    }

    /** Suelta, apretada, con el foco del teclado, atenuada y fuera de su sitio. */
    private fun estados(nombre: String) {
        val foco = FocusRequester()
        InstrumentationRegistry.getInstrumentation().setInTouchMode(false)
        ver {
            val entrada = LocalInputModeManager.current
            LaunchedEffect(Unit) { entrada.requestInputMode(InputMode.Keyboard) }
            Row(Modifier.padding(16.dp), Arrangement.spacedBy(6.dp)) {
                AccionArcilla("Apagar", R.drawable.arcilla_apagar, {}, Modifier.width(70.dp))
                AccionArcilla("Apretada", R.drawable.arcilla_apagar, {}, Modifier.width(70.dp))
                AccionArcilla("Foco", R.drawable.arcilla_apagar, {}, Modifier.width(70.dp).focusRequester(foco))
                AccionArcilla("Apagar", R.drawable.arcilla_apagar, {}, Modifier.width(70.dp), activa = false)
                AccionArcilla("Apagar", R.drawable.arcilla_apagar, {}, Modifier.width(70.dp), fuera = true, alColocar = {})
            }
        }
        pasa(100)
        rule.runOnUiThread { foco.requestFocus() }
        rule.onNodeWithText("Apretada").performTouchInput { down(center) }
        pasa(700)
        foto(nombre, entera = true)
    }

    @Test @Config(qualifiers = "es-w411dp-h130dp-420dpi") fun los_estados_de_una_accion() = estados("estados")
    @Test @Config(qualifiers = "es-w411dp-h130dp-night-420dpi") fun los_estados_de_noche() = estados("noche-estados")

    // --- Del inicio a la sesión ---

    /** Con las barras del sistema a la vista o, como en la sesión, escondidas. */
    @Composable
    private fun ConBarras(aLaVista: Boolean, contenido: @Composable () -> Unit) {
        val px = { dp: Int -> (dp * 2.625f).toInt() }
        val arriba = Insets.of(0, px(34), 0, 0)
        val abajo = Insets.of(0, 0, 0, px(24))
        val barras = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), if (aLaVista) arriba else Insets.NONE)
            .setInsets(WindowInsetsCompat.Type.navigationBars(), if (aLaVista) abajo else Insets.NONE)
            .setInsetsIgnoringVisibility(WindowInsetsCompat.Type.statusBars(), arriba)
            .setInsetsIgnoringVisibility(WindowInsetsCompat.Type.navigationBars(), abajo).build()
        DeviceConfigurationOverride(DeviceConfigurationOverride.WindowInsets(barras), contenido)
    }

    private fun entra(nombre: String, accesibilidad: Boolean) {
        var dentro by mutableStateOf(false)
        vista = EN_CASA
        ver {
            ConBarras(aLaVista = !dentro) {
                if (dentro) ScenePage("PC de la sala", searching, {}, {}, Modifier)
                else HomeScreen(vista, HomeActions(), cannotControl = !accesibilidad, now = { AHORA })
            }
        }
        pasa(1500)
        fun titulo() = rule.onNodeWithText("PC de la sala").fetchSemanticsNode().boundsInRoot
        fun figuras() = escenario.marco.run { listOf(u, x, y) }
        val antes = titulo() to figuras()
        foto("$nombre-0")
        dentro = true
        // El primer cuadro es para enterarse.
        pasa(64)
        rule.onNodeWithText("Buscando tu PC").assertExists()
        foto("$nombre-1")
        if (accesibilidad) assertEquals("nada salta al entrar", antes, titulo() to figuras())
        else assertTrue("va de camino: $antes y ${figuras()}", abs(figuras()[2] - antes.second[2]) < 20)
        pasa(600)
        foto("$nombre-2")
        assertEquals("el cable no se suelta para volver a ponerse", Link.HOME, Escenario.contado!!.link)
        pasa(1500)
        assertEquals("si no contesta, se nota que lo busca", Link.SEARCHING, Escenario.contado!!.link)
    }

    @Test fun al_entrar_la_escena_sigue_en_su_sitio() = entra("entra", accesibilidad = true)

    /** Con un aviso abajo, la escena del inicio es más pequeña que la de la sesión. */
    @Test fun al_entrar_con_un_aviso_la_escena_se_desliza_a_su_sitio() = entra("entra-aviso", accesibilidad = false)

    /** Mientras se ve el PC, el inicio sigue debajo, parado. Al salir, el de arcilla vuelve desde donde estaba la imagen. */
    @Test fun al_salir_el_pc_vuelve_a_su_sitio() {
        val entrada = Entrance()
        fun imagen() = entrada.place(0f, 648f, 1080f, 607.5f)
        var escena by mutableStateOf(false)
        vista = EN_CASA
        ver {
            HomeScreen(vista, HomeActions(), now = { AHORA })
            if (escena) CompositionLocalProvider(LocalEntrance provides entrada) { ScenePage("PC de la sala", preparing(PathKind.LOCAL), {}, {}, Modifier) }
        }
        pasa(1500)
        val sitio = motor.pc.scale.at
        escena = true
        pasa(1000)
        imagen()
        entrada.picture(true)
        for (i in 0 until 24) {
            rule.mainClock.advanceTimeBy(16)
            imagen()
        }
        assertTrue("creció con la imagen: ${motor.pc.scale.at}", motor.pc.scale.at > 2f)
        escena = false
        for (ms in listOf(16, 100, 100, 150, 900)) {
            pasa(ms.toLong())
            foto("sale-%04d".format(rule.mainClock.currentTime))
        }
        assertEquals("y vuelve", sitio, motor.pc.scale.at, 0.01f)
    }

    /** De un monitor de pie a uno ultraancho: la pantalla de arcilla está justo donde se le pide, y con esa forma. */
    @Test fun el_pc_toma_la_forma_de_la_imagen() {
        val estado = EscenaEstado()
        var pedida: Rect? = null
        var vista: Rect? = null
        estado.guia = object : EscenaEstado.Guia {
            override fun pantalla(sitio: Rect, radio: Float) { vista = sitio }
            override fun lleva(ahora: Long) = pedida
        }
        ver { Escena(Cara.FELIZ, Cara.FELIZ, Link.HOME, Modifier.fillMaxSize(), estado = estado) }
        pasa(500)
        for (forma in listOf(9 / 16f, 4 / 3f, 16 / 9f, 21 / 9f, 32 / 9f)) {
            val sitio = Rect(Offset(40f, 300f), Size(1000f, 1000f / forma)).also { pedida = it }
            estado.despierta()
            pasa(64)
            for ((quiere, tiene) in listOf(sitio.left to vista!!.left, sitio.top to vista!!.top, sitio.right to vista!!.right, sitio.bottom to vista!!.bottom)) {
                assertEquals("$forma: $sitio y $vista", quiere, tiene, 0.5f)
            }
        }
    }

    // --- El gasto ---

    private val escenario get() = Escenario.abre(VERTICAL, Escenario.contado!!)
    private val motor get() = escenario.motor
    private val cuadros get() = escenario.cuadro

    @Test fun en_reposo_solo_se_dibuja_para_parpadear() {
        vista = EN_CASA
        inicio()
        pasa(3000)
        var antes = cuadros
        pasa(20_000)
        // Cada parpadeo, dos cuadros: cerrar los ojos y abrirlos. Y hay uno cada 2,2 a 4,8 s.
        val parpadeos = cuadros - antes
        assertTrue("$parpadeos cuadros en 20 s", parpadeos in 1..2 * 10 + 2)
        pasa(60_000)
        antes = cuadros
        pasa(20_000)
        assertEquals("después de un rato, ni eso", antes, cuadros)
        // Buscando no para, pero tampoco para siempre.
        vista = vista(PcStatus.Searching, Link.SEARCHING)
        pasa(5_000)
        antes = cuadros
        pasa(1_000)
        assertTrue("buscando se mueve", cuadros - antes > 30)
        pasa(65_000)
        antes = cuadros
        pasa(20_000)
        assertEquals("y al rato se queda quieto", antes, cuadros)
    }

    @Test fun con_la_app_detras_no_se_dibuja() {
        val vida = object : LifecycleOwner {
            override val lifecycle = LifecycleRegistry(this)
        }
        vida.lifecycle.currentState = Lifecycle.State.RESUMED
        ver { CompositionLocalProvider(LocalLifecycleOwner provides vida) { HomeScreen(vista, HomeActions(), now = { AHORA }) } }
        pasa(1000)
        var antes = cuadros
        pasa(1000)
        assertTrue("buscando se mueve", cuadros - antes > 30)
        vida.lifecycle.currentState = Lifecycle.State.CREATED
        pasa(100)
        antes = cuadros
        pasa(5000)
        assertEquals("detrás, nada", antes, cuadros)
        vida.lifecycle.currentState = Lifecycle.State.RESUMED
        pasa(1000)
        assertTrue("al volver sigue", cuadros - antes > 30)
    }

    /** Con las animaciones quitadas en el sistema, las cosas pasan a estar como están: de golpe y sin bucles. */
    @Test fun sin_animaciones_todo_cambia_de_golpe() {
        ver { CompositionLocalProvider(LocalMovimiento provides false) { HomeScreen(vista, HomeActions(), now = { AHORA }) } }
        pasa(500)
        var antes = cuadros
        pasa(5000)
        assertEquals("buscando, pero quieta", antes, cuadros)
        vista = EN_CASA
        // El primer cuadro es para enterarse.
        pasa(64)
        assertTrue("enchufado y encendido", motor.plugged && motor.life.at == 1f)
        assertTrue("${cuadros - antes} dibujos: es un cambio, no una historia", cuadros - antes <= 2)
        antes = cuadros
        pasa(5000)
        assertEquals("y ni parpadea", antes, cuadros)
        foto("sin-animaciones")
    }

    // --- El dedo ---

    /** Las figuras lo siguen, y arrastrar sobre ellas desplaza la pantalla como en cualquier otro sitio. */
    @Test @Config(qualifiers = MINIMA) fun miran_al_dedo_sin_quitarle_el_toque_a_nadie() {
        vista = EN_CASA
        ver(2f) { HomeScreen(vista, HomeActions(), now = { AHORA }) }
        pasa(1000)
        fun boton() = rule.onNodeWithText("Entrar").fetchSemanticsNode().positionInRoot.y
        val antes = boton()
        rule.onRoot().performTouchInput { down(Offset(60f, 200f)) }
        pasa(400)
        assertTrue("el celular mira a la izquierda: ${motor.phone.lookX.at}", motor.phone.lookX.at < -0.04f)
        rule.onRoot().performTouchInput { repeat(10) { moveBy(Offset(0f, -12f)) } }
        pasa(100)
        assertTrue("se desplazó de $antes a ${boton()}", boton() < antes - 60)
        rule.onRoot().performTouchInput { up() }
        pasa(1000)
        assertEquals("al soltar, al frente", 0f, motor.phone.lookX.at, 0.005f)
    }

    // --- El candado dice la verdad ---

    @Test fun el_candado_se_cierra_cuando_el_pc_confirma_y_no_antes() {
        vista = EN_CASA
        inicio()
        pasa(1000)
        rule.onNodeWithText("Bloquear").performClick()
        vista = EN_CASA.copy(power = PowerStep.Asked(PowerAction.LOCK))
        pasa(1000)
        assertFalse("aún no contestó", Escenario.contado!!.locked)
        vista = EN_CASA.copy(power = PowerStep.Refused(PowerAction.LOCK, Refusal.NO_ANSWER))
        pasa(1000)
        assertFalse("no pudo", Escenario.contado!!.locked)
        vista = EN_CASA.copy(power = PowerStep.Asked(PowerAction.LOCK))
        pasa(100)
        // Lo hizo, y aún tarda en contar que está bloqueado.
        vista = EN_CASA
        pasa(3000)
        assertTrue(Escenario.contado!!.locked)
        vista = vista(PcStatus.On(near = true, locked = true), Link.HOME)
        pasa(10_000)
        assertTrue(Escenario.contado!!.locked)
        vista = EN_CASA
        pasa(100)
        assertFalse("se desbloqueó en el PC", Escenario.contado!!.locked)
    }

    private companion object {
        val AHORA = Now(mono = 5_000_000, wall = 1_798_000_000_000)
        val PC = Peer("a", DeviceKind.PC, "PC de la sala", listOf(listOf(1, 2, 3, 4, 5, 6)))
        fun vista(estado: PcStatus, enlace: Link) = PcView(PC, estado, enlace)
        val EN_CASA = vista(PcStatus.On(near = true), Link.HOME)
    }
}

private const val MOTO = "es-w411dp-h914dp-420dpi"
private const val NOCHE = "es-w411dp-h914dp-night-420dpi"
private const val MINIMA = "es-w320dp-h533dp-240dpi"
