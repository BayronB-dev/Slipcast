package dev.mirror.app.ui.pair

import android.app.Application
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.IntSize
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.RoborazziOptions
import com.github.takahirom.roborazzi.captureRoboImage
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Link
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Nearby
import dev.mirror.app.core.Now
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.ui.BackAndForth
import dev.mirror.app.ui.FollowUnion
import dev.mirror.app.ui.Place
import dev.mirror.app.ui.asLeft
import dev.mirror.app.ui.escena.Cara
import dev.mirror.app.ui.escena.Escenario
import dev.mirror.app.ui.escena.VERTICAL
import dev.mirror.app.ui.home.HomeActions
import dev.mirror.app.ui.home.HomeScreen
import dev.mirror.app.ui.pairingErrorText
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.MirrorTema
import dev.mirror.app.ui.theme.pared
import java.io.File
import kotlin.math.abs
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Unirse de principio a fin, con las pantallas de verdad y sin núcleo: qué se ve, qué se puede tocar y cómo se cuenta. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = MOTO)
class UnirEnVivo {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()

    private var pairing by mutableStateOf<Pairing>(Pairing.Idle)
    private var nearby by mutableStateOf<Nearby?>(Nearby(true))
    private var view by mutableStateOf<PcView?>(null)
    private val places = mutableStateListOf(Place.ROOT)
    private val done = mutableListOf<Any>()

    /** Las mismas pantallas y el mismo camino que [dev.mirror.app.ui.MirrorUi], que necesita el núcleo. */
    @Composable
    private fun App() {
        val scene = remember { mutableStateOf(IntSize.Zero) }
        val path = (if (view == null || pairing is Pairing.Joined) listOf(Place.JOIN) else listOf(Place.ROOT)) + places.drop(1)
        FollowUnion(pairing, path, places) { pairing = Pairing.Idle }
        BackAndForth(path, { places.removeAt(places.lastIndex) }) { place ->
            val leaving = place != path.last()
            when (place) {
                Place.JOIN -> JoinScreen(
                    asLeft(pairing, leaving), asLeft(nearby, leaving),
                    JoinActions({ done += it }, { places += Place.SCAN }, { done += "cable" }, { done += "red" }, { done += "cancelar"; pairing = Pairing.Idle }),
                    arrival = transition, scene = scene,
                )
                Place.SCAN -> ScanContent(
                    CameraAccess.READY, nearby, false, {}, ScanActions(back = { places.removeAt(places.lastIndex) }), arrival = transition, scene = scene,
                ) { Box(it.background(Color(0xFF55606B))) }
                else -> view?.let { HomeScreen(it, HomeActions(), now = { Now(0, 0) }) }
            }
        }
    }

    private var alive by mutableStateOf(true)
    private var saved = SaveableStateRegistry(null) { true }

    private fun open(moving: Boolean = true) {
        rule.mainClock.autoAdvance = false
        rule.setContent {
            if (alive) MirrorTema {
                CompositionLocalProvider(LocalMovimiento provides moving, LocalSaveableStateRegistry provides saved) { Box(Modifier.fillMaxSize().pared()) { App() } }
            }
        }
        pass(800)
    }

    /** Girar el celular es volver a crearlo todo con lo que se guardó. */
    private fun turnPhone() {
        saved = SaveableStateRegistry(rule.runOnUiThread { saved.performSave() }) { true }
        alive = false
        pass(32)
        alive = true
        pass(48)
    }

    /** Las imágenes que faltan se leen aparte, en tiempo de verdad. */
    private fun pass(ms: Long) {
        rule.waitForIdle()
        for (i in 0 until ms step 16) {
            rule.mainClock.advanceTimeBy(16)
            rule.waitForIdle()
        }
        Thread.sleep(8)
    }

    /** Lo que se lee: textos y, donde los hay, lo que dice en su lugar el lector de pantalla. */
    private fun sees(vararg texts: String) = texts.forEach { rule.onNodeWithText(it).assertIsDisplayed() }
    private fun missing(vararg texts: String) = texts.forEach { rule.onAllNodesWithText(it).assertCountEquals(0) }
    private fun hears(part: String) = rule.onNode(hasContentDescription(part, substring = true) and SemanticsMatcher.keyIsDefined(SemanticsProperties.LiveRegion)).assertExists()

    private fun press(text: String) {
        rule.onNodeWithText(text).performClick()
        pass(400)
    }

    private fun turn(pairing: Pairing = this.pairing, nearby: Nearby? = this.nearby) {
        this.pairing = pairing
        this.nearby = nearby
        pass(500)
    }

    private fun faces() = Escenario.abre(VERTICAL, Escenario.contado!!).motor.run { pc.face to phone.face }

    private fun joined() {
        view = PcView(PC, PcStatus.On(near = true), Link.HOME)
        pairing = Pairing.Joined(PC)
    }

    @OptIn(ExperimentalRoborazziApi::class)
    private fun film(name: String, vararg moments: Long): List<File> {
        var now = 0L
        return moments.map { moment ->
            pass(moment - now)
            now = moment
            File("${System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }}/unir-$name-${"%04d".format(moment)}.png").also {
                rule.onAllNodes(isRoot())[0].captureRoboImage(it, RoborazziOptions(recordOptions = RoborazziOptions.RecordOptions(resizeScale = 0.4)))
            }
        }
    }

    private fun wholeStory(name: String) {
        open()
        nearby = CERCA
        film("$name-1-aparece", 0, 96, 208, 400, 700, 1200, 2000)
        pairing = NUMERO
        film("$name-2-numero", 32, 112, 208, 304, 400, 560, 1200)
        pairing = NUMERO.copy(left = 2)
        film("$name-3-no-coincide", 32, 80, 128, 176, 240, 400, 900)
        pairing = Pairing.Confirm
        film("$name-4-aceptar", 48, 144, 240, 336, 480, 700, 1200)
        joined()
        film("$name-5-unidos", 96, 304, 496, 608, 800, 1200, 1480)
        film("$name-6-inicio", 32, 96, 160, 224, 320, 480, 1000)
    }

    @Test fun de_cerca() = wholeStory("dia")
    @Test @Config(qualifiers = NOCHE) fun de_cerca_de_noche() = wholeStory("noche")
    @Test @Config(qualifiers = TUMBADO) fun de_cerca_tumbado() = wholeStory("tumbado")

    /** A la tercera se sacuden y vuelven al celular, igual que si uno se arrepiente. */
    @Test fun si_termina_mal() {
        open()
        turn(NUMERO.copy(left = 1), CERCA)
        pass(800)
        pairing = Pairing.Failed(PairingError.WRONG_DIGITS)
        film("mal", 48, 96, 240, 400, 640, 800, 1400)
    }

    /** El visor vuelve a ser el celular de la escena, y entonces el enchufe se acerca. */
    @Test fun con_el_codigo() {
        open()
        places += Place.SCAN
        film("codigo-1-camara", 48, 144, 240, 336, 480, 600, 1000)
        pairing = Pairing.Joining
        pass(48)
        pairing = Pairing.Confirm
        film("codigo-2-aceptar", 48, 144, 208, 240, 272, 336, 480, 700, 1300)
    }

    // --- Qué se dice y qué se puede hacer en cada momento ---

    @Test fun mientras_busca_dice_que_abrir_en_el_pc() {
        open()
        sees("Une tu PC con tu celular", "En el PC, abre Slipcast y elige «Añadir dispositivo» o «Ya tiene Slipcast».", "Escanear el código", "Usar el cable USB")
        missing("¿No aparece tu PC? Los dos deben estar en la misma red.", "Cancelar")
        turn(nearby = Nearby(true, late = true))
        sees("En el PC, abre Slipcast y elige «Añadir dispositivo» o «Ya tiene Slipcast».", "¿No aparece tu PC? Los dos deben estar en la misma red.")
        press("Usar el cable USB")
        assertEquals(listOf<Any>("cable"), done)
        press("Escanear el código")
        assertEquals(listOf(Place.ROOT, Place.SCAN), places.toList())
    }

    @Test fun al_aparecer_un_pc_el_boton_es_suyo() {
        open()
        assertEquals("ausente y gris", Cara.AUSENTE to Link.SEARCHING, Escenario.contado!!.run { pc to link })
        turn(nearby = CERCA)
        assertEquals("toma color y despierta", Cara.DESPIERTO, Escenario.contado!!.pc)
        assertEquals("y los dos se alegran de verse", Cara.FELIZ to Cara.FELIZ, faces())
        sees("Despacho-PC está en tu red.", "Unir con Despacho-PC", "Escanear el código", "Usar el cable USB")
        hears("Despacho-PC está en tu red.")
        press("Unir con Despacho-PC")
        assertEquals(listOf<Any>(CERCA.pcs.single()), done)
        turn(nearby = Nearby(true))
        missing("Unir con Despacho-PC")
        assertEquals("se fue", Cara.AUSENTE, Escenario.contado!!.pc)
    }

    /** Al volver de la cámara, por ejemplo. */
    @Test fun un_pc_que_ya_estaba_no_se_saluda_otra_vez() {
        nearby = CERCA
        open()
        assertEquals(Cara.DESPIERTO to Cara.DESPIERTO, faces())
    }

    @Test fun con_varios_se_toca_el_propio() {
        open()
        val other = NearPc("Portátil", "192.168.1.11:47820")
        turn(nearby = Nearby(true, CERCA.pcs + other))
        sees("Hay varios PC en tu red. Toca el tuyo.", "Despacho-PC", "Escanear el código")
        missing("Unir con Despacho-PC")
        rule.onNodeWithContentDescription("Unir con Portátil").performClick()
        assertEquals(listOf<Any>(other), done)
    }

    @Test fun sin_red_lleva_al_wifi_y_no_a_la_camara() {
        open()
        turn(nearby = Nearby(false))
        sees("Conecta este celular al Wi-Fi de tu casa.")
        missing("Escanear el código")
        assertEquals("no se busca", Link.NONE, Escenario.contado!!.link)
        press("Conectar al Wi-Fi")
        assertEquals(listOf<Any>("red"), done)
        turn(nearby = Nearby(true))
        sees("Escanear el código")
    }

    /** Un número de seis cifras se dicta de una en una, y al fallar hay que oírlo otra vez. */
    @Test fun el_numero_se_lee_cifra_a_cifra_y_se_dice_cuantos_intentos_quedan() {
        open()
        turn(NUMERO, CERCA)
        sees("Escribe este número en Despacho-PC", "Cancelar")
        rule.onNodeWithContentDescription("0, 4, 8, 2, 9, 1").assertIsDisplayed()
        hears("Escribe este número en Despacho-PC: 0, 4, 8, 2, 9, 1")
        turn(NUMERO.copy(left = 2))
        sees("No coincidió. Escríbelo otra vez.\nTe quedan 2 intentos.")
        hears("Te quedan 2 intentos. Escribe este número en Despacho-PC: 0, 4, 8, 2, 9, 1")
        assertEquals(Cara.PREOCUPADO, Escenario.contado!!.phone)
        turn(NUMERO.copy(left = 1))
        sees("No coincidió. Escríbelo otra vez.\nTe queda 1 intento.")
    }

    /** Si el PC callara, a los diez segundos ya habría fallado. */
    @Test fun si_el_pc_atiende_antes_a_otro_se_dice() {
        open()
        turn(Pairing.Joining)
        sees("Uniendo los dos equipos", "Cancelar")
        assertEquals("aún no contestó", Cara.AUSENTE, Escenario.contado!!.pc)
        pass(10_200)
        sees("Uniendo los dos equipos")
        pass(1_000)
        hears(BUSY)
        sees("Cancelar")
        missing("Uniendo los dos equipos")
        assertEquals("está ahí, pero no es momento de celebrar", Cara.DESPIERTO to Cara.DESPIERTO, faces())
        film("ocupado", 0)
        turn(Pairing.Confirm)
        turn(Pairing.Joining)
        sees("Uniendo los dos equipos")
    }

    @Test fun al_girar_mientras_atiende_a_otro_la_espera_no_empieza_de_cero() {
        open()
        turn(Pairing.Joining)
        pass(6_000)
        turnPhone()
        pass(3_000)
        sees("Uniendo los dos equipos")
        pass(2_500)
        hears(BUSY)
        // Y la de otro día es otra.
        turn(Pairing.Idle)
        turn(Pairing.Joining)
        turnPhone()
        pass(1_000)
        sees("Uniendo los dos equipos")
    }

    @Test fun falta_aceptar_y_despues_estan_unidos() {
        open()
        turn(Pairing.Confirm, CERCA)
        sees("Falta aceptar en el PC", "Windows pregunta si este celular puede unirse. Pulsa\u00A0Sí.", "Cancelar")
        hears("Windows pregunta si este celular puede unirse.")
        assertTrue("el enchufe espera junto al PC", Escenario.contado!!.waiting)
        joined()
        pass(700)
        sees("Despacho-PC", "Unidos")
        missing("Cancelar")
        assertEquals(Link.HOME, Escenario.contado!!.link)
        pass(2000)
        sees("Despacho-PC", "Despierto, en casa", "Entrar")
        missing("Unidos", "Une tu PC con tu celular")
    }

    /** La figura del PC no se apaga ni el cable se suelta mientras una pantalla sustituye a la otra. */
    @Test fun de_unidos_al_inicio_la_escena_no_cambia() {
        open()
        turn(Pairing.Confirm, CERCA)
        joined()
        pass(1400)
        repeat(60) {
            pass(16)
            val told = Escenario.contado!!
            assertEquals("cuadro $it", Triple(Cara.DESPIERTO, Link.HOME, false), Triple(told.pc, told.link, told.waiting))
        }
        sees("Entrar")
    }

    @Test fun cada_motivo_se_explica_y_se_puede_repetir() {
        open()
        for (reason in PairingError.entries) {
            turn(Pairing.Joining, CERCA)
            turn(Pairing.Failed(reason))
            hears(rule.activity.getString(pairingErrorText(reason)))
            sees("Unir con Despacho-PC", "Escanear el código")
            missing("Cancelar")
        }
        press("Unir con Despacho-PC")
        assertEquals(1, done.size)
    }

    /** Un código dañado falla antes de que se vea que empezó. */
    @Test fun un_codigo_que_falla_al_instante_tambien_se_explica() {
        open()
        press("Escanear el código")
        sees("Abre Slipcast en el PC, elige «Añadir dispositivo» o «Ya tiene Slipcast» y escanea el código.")
        turn(Pairing.Failed(PairingError.CORRUPT))
        pass(400)
        hears("El código no se leyó completo.")
        missing("Abre Slipcast en el PC, elige «Añadir dispositivo» o «Ya tiene Slipcast» y escanea el código.")
        assertEquals(listOf(Place.ROOT), places.toList())
    }

    // --- Arrepentirse ---

    @Test fun cancelar_esta_siempre_a_mano_y_tambien_con_el_gesto_de_volver() {
        open()
        val back = rule.activity.onBackPressedDispatcher
        assertFalse("en la primera, volver sale de la app", back.hasEnabledCallbacks())
        for (step in listOf(Pairing.Joining, NUMERO, NUMERO.copy(left = 1), Pairing.Confirm)) {
            turn(step, CERCA)
            press("Cancelar")
            assertEquals("$step", listOf<Any>("cancelar"), done)
            sees("Une tu PC con tu celular", "Unir con Despacho-PC")
            turn(step)
            assertTrue(back.hasEnabledCallbacks())
            rule.runOnUiThread { back.onBackPressed() }
            pass(500)
            assertEquals("$step", listOf<Any>("cancelar", "cancelar"), done)
            assertFalse(back.hasEnabledCallbacks())
            done.clear()
        }
    }

    /** El PC aparece justo cuando el dedo ya apretaba «Escanear el código». */
    @Test fun un_boton_que_cambia_bajo_el_dedo_no_hace_lo_que_no_se_leyo() {
        open()
        val button = rule.onNodeWithText("Escanear el código").fetchSemanticsNode().boundsInRoot.center
        rule.onRoot().performTouchInput { down(button) }
        pass(64)
        nearby = CERCA
        pass(100)
        rule.onRoot().performTouchInput { up() }
        pass(300)
        assertEquals(emptyList<Any>(), done)
        assertEquals(listOf(Place.ROOT), places.toList())
        press("Unir con Despacho-PC")
        assertEquals(1, done.size)
    }

    // --- La pantalla ---

    @Test fun la_pantalla_sigue_encendida_solo_mientras_se_une() {
        open()
        fun awake() = (rule.onAllNodes(isRoot())[0].fetchSemanticsNode().root as ViewRootForTest).view.keepScreenOn
        assertFalse(awake())
        for (step in listOf(Pairing.Joining, NUMERO, Pairing.Confirm)) {
            turn(step)
            assertTrue("$step", awake())
        }
        for (step in listOf(Pairing.Failed(PairingError.DECLINED), Pairing.Idle)) {
            turn(step)
            assertFalse("$step", awake())
        }
    }

    /** Con letra al doble en la pantalla más baja, el título lo empuja fuera: se ve sin tener que buscarlo. */
    @Test @Config(qualifiers = MINIMA_TUMBADA, fontScale = 2f) fun el_numero_se_ve_entero_en_la_pantalla_mas_baja() {
        open()
        turn(NUMERO.copy(pc = "Computador de la oficina"))
        pass(600)
        val screen = rule.onAllNodes(isRoot())[0].fetchSemanticsNode().boundsInRoot
        val number = rule.onNodeWithContentDescription("0, 4, 8, 2, 9, 1").fetchSemanticsNode()
        film("minima-numero", 0)
        assertTrue("$number en $screen", number.positionInRoot.y >= 0 && number.positionInRoot.y + number.size.height <= screen.bottom)
    }

    /** Cada una en su renglón ocuparían tres, y «Cancelar» se saldría de la pantalla. */
    @Test @Config(fontScale = 2f) fun con_letra_al_doble_las_dos_frases_van_seguidas() {
        open()
        turn(NUMERO.copy(left = 2), CERCA)
        sees("No coincidió. Escríbelo otra vez. Te quedan 2 intentos.", "Cancelar")
    }

    // --- La cámara, con un PC a la vista ---

    @Test fun desde_la_camara_se_une_sin_codigo() {
        val asked = mutableListOf<Any>()
        var near by mutableStateOf<Nearby?>(null)
        var access by mutableStateOf(CameraAccess.READY)
        rule.mainClock.autoAdvance = false
        rule.setContent {
            MirrorTema { ScanContent(access, near, false, {}, ScanActions(join = { asked += it }, choose = { asked += "elegir" }, cable = { asked += "cable" })) { Box(it) } }
        }
        pass(500)
        fun viewfinder() = rule.onNodeWithContentDescription("Cámara para leer el código del PC").fetchSemanticsNode().boundsInRoot
        val before = viewfinder()
        press("También puedes usar el cable USB")
        near = CERCA
        pass(300)
        assertEquals("al aparecer un PC el visor no se mueve", before, viewfinder())
        press("Unir con Despacho-PC sin código")
        near = Nearby(true, CERCA.pcs + NearPc("Portátil", "b"))
        pass(300)
        press("Elegir un PC de tu red")
        assertEquals(listOf<Any>("cable", CERCA.pcs.single(), "elegir"), asked)
        near = Nearby(false)
        pass(300)
        sees("Conecta este celular al Wi-Fi de tu casa.")
        access = CameraAccess.BLOCKED
        near = CERCA
        pass(300)
        sees("Abrir los permisos", "Unir con Despacho-PC sin código", "También puedes usar el cable USB")
    }

    // --- Las fichas ---

    /** Se arrepienta cuando se arrepienta, no queda ninguna fuera. */
    @Test fun las_fichas_vuelven_siempre_al_celular() {
        val chips = Chips()
        var number by mutableStateOf("")
        var popped = 0
        rule.mainClock.autoAdvance = false
        rule.setContent {
            Box(Modifier.fillMaxSize()) { ChipPlaces(chips, "048291") }
            LaunchedEffect(number) { if (number.isEmpty()) chips.comeBack(moving = true) { popped++ } else chips.leave(number, moving = true) { popped++ } }
        }
        fun out() = List(Chips.COUNT, chips::outOf)
        for (wait in listOf(0L, 40, 150, 320, 900, 2000)) {
            number = "048291"
            pass(wait)
            if (wait == 2000L) assertTrue("cada una en su sitio: ${out()}", chips.digits == "048291" && out().all { abs(it - 1f) < 0.01f })
            number = ""
            pass(700)
            assertEquals("tras $wait ms", "" to List(Chips.COUNT) { 0f }, chips.digits to out())
        }
        assertTrue("el celular nota cada una", popped >= 12)
    }

    /** Al girar el celular, el número sigue donde estaba: no hay que esperar a que salga otra vez. */
    @Test fun al_girar_las_fichas_ya_estan_en_su_sitio() {
        open()
        turn(NUMERO, CERCA)
        fun placed(): List<Boolean> {
            val image = rule.onNodeWithContentDescription("0, 4, 8, 2, 9, 1").captureToImage().toPixelMap()
            // Encima de cada cifra: la ficha es crema y el hueco, lila.
            return listOf(0.07f, 0.23f, 0.39f, 0.6f, 0.76f, 0.92f).map { x -> image[(image.width * x).toInt(), image.height / 7].run { red > blue } }
        }
        turnPhone()
        assertEquals(List(Chips.COUNT) { true }, placed())
        // En otro intento salen otras, de una en una.
        turn(Pairing.Idle)
        pass(600)
        pairing = NUMERO.copy(digits = "731058")
        pass(200)
        assertTrue("aún van de camino", rule.onNodeWithContentDescription("7, 3, 1, 0, 5, 8").captureToImage().toPixelMap().run { this[width * 92 / 100, height / 7].run { red < blue } })
    }

    /** Con las animaciones quitadas en el sistema, ni viajan ni se sacuden. Solo las palabras aparecen poco a poco. */
    @Test fun sin_animaciones_todo_esta_ya_en_su_sitio() {
        open(moving = false)
        nearby = CERCA
        for ((name, step) in listOf("numero" to NUMERO, "no-coincide" to NUMERO.copy(left = 2), "aceptar" to Pairing.Confirm)) {
            pairing = step
            val (soon, later) = film("quieto-$name", 400, 2000)
            assertArrayEquals(name, soon.readBytes(), later.readBytes())
        }
    }

    private companion object {
        val PC = Peer("a", DeviceKind.PC, "Despacho-PC", listOf(listOf(1, 2, 3, 4, 5, 6)))
        val CERCA = Nearby(true, listOf(NearPc("Despacho-PC", "192.168.1.10:47820")))
        val NUMERO = Pairing.Digits("Despacho-PC", "048291", 3)
        const val BUSY = "Tu PC está atendiendo a otro celular. Mira\u00A0su\u00A0pantalla."
    }
}

private const val MOTO = "es-w411dp-h914dp-420dpi"
private const val NOCHE = "es-w411dp-h914dp-night-420dpi"
private const val MINIMA_TUMBADA = "es-w533dp-h320dp-land-240dpi"
private const val TUMBADO = "es-w914dp-h411dp-land-420dpi"
