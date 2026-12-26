package dev.mirror.app.session

import android.animation.ValueAnimator
import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import android.hardware.display.DisplayManager
import android.media.AudioManager
import android.os.Looper
import android.os.SystemClock
import android.view.Display
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceView
import android.view.View
import android.view.View.MeasureSpec.EXACTLY
import android.view.View.MeasureSpec.makeMeasureSpec
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import dev.mirror.app.Language
import dev.mirror.app.core.AppGraph
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DesktopState
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.Link
import dev.mirror.app.core.LinkStats
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.MonitorInfo
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.NoPictureReason
import dev.mirror.app.core.PathInfo
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PointerMode
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.Quality
import dev.mirror.app.core.RemoteInput
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.Updater
import dev.mirror.app.service.ServiceParts
import dev.mirror.app.session.screen.SessionView
import dev.mirror.app.ui.escena.Escenario
import dev.mirror.app.ui.escena.VERTICAL
import java.io.File
import java.time.Duration
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer

private val core = FakeCore()
private val settings = MutableStateFlow(AppSettings())

private object FakeGraph : AppGraph {
    override val core: MirrorCore = dev.mirror.app.session.core
    override val settings = dev.mirror.app.session.settings
    override val peers = MutableStateFlow(listOf(Peer("pc", DeviceKind.PC, "PC de la sala")))
    override var updater: Updater? = null
    override fun updateSettings(change: (AppSettings) -> AppSettings) {
        settings.value = change(settings.value)
    }
}

/** Desde la segunda vez, la lista de códecs ya está leída y la respuesta es inmediata. */
class QuickSessionActivity : FakeSessionActivity() {
    override val background = Dispatchers.Unconfined
}

open class FakeSessionActivity : SessionActivity() {
    override val graph: AppGraph get() = FakeGraph

    /** Cuántas veces pidió volver a nacer. Con los cuadros a mano, Robolectric no puede hacerlo: cada prueba sigue por su cuenta. */
    var reborn = 0
        private set

    override fun recreate() {
        reborn++
    }

    /** Robolectric no asocia la actividad a una pantalla. */
    override fun getDisplay(): Display? = getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
}

/**
 * La sesión entera sobre un Android simulado, con un núcleo de mentira: toques, teclado, ratón y
 * ciclo de vida llegan como en el celular. No comprueba el video ni el teclado del sistema.
 *
 *     gradle :app:testDebugUnitTest -Pcapturas=carpeta --tests '*SesionEnVivo*'
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = "es-w411dp-h937dp-420dpi")
class SesionEnVivo {
    private lateinit var controller: ActivityController<out FakeSessionActivity>
    private val activity get() = controller.get()
    private val commands get() = core.sent.filterIsInstance<FakeCore.Command>().map { it.command }
    private val screen get() = find<SessionView>()
    private val video get() = find<SurfaceView>()
    private val home = PathInfo(PathKind.LOCAL, "192.168.1.10:47820")
    private val stream = StreamInfo(StreamKind.PC_SCREEN, Codec.HEVC, 1920, 1080, 120, 1920, 1080, 0)

    @Before
    fun setUp() {
        // Los cuadros avanzan con el reloj de la prueba; si no, una animación sin fin no termina.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(8))
        settings.value = AppSettings()
        core.sent.clear()
    }

    /** Sin cerrar la ventana, Compose dejaría a medias un cuadro y no funcionaría en la siguiente. */
    @After
    fun tearDown() {
        if (!activity.isDestroyed) controller.pause().stop().destroy()
        pass(500)
        FakeGraph.updater?.cancel()
        FakeGraph.updater = null
    }

    // --- Manejar el tiempo y la ventana ---

    private val anywhere = Canvas(Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888))

    private fun pass(ms: Long) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    /** Pasa el tiempo y deja que la ventana se coloque y se dibuje, que aquí no ocurre solo. */
    private fun idle(ms: Long = 50) {
        for (i in 0 until ms step 40) {
            pass(40)
            val window = activity.window.decorView
            window.measure(makeMeasureSpec(window.width, EXACTLY), makeMeasureSpec(window.height, EXACTLY))
            window.layout(0, 0, window.width, window.height)
            window.draw(anywhere)
        }
    }

    /** Lo que se consulta en otro hilo, como los códecs, tarda en tiempo real. */
    private fun waitForCommands() {
        for (i in 1..500) {
            if (commands.any { it is CoreCommand.Connect }) return
            Thread.sleep(10)
            idle(40)
        }
    }

    private fun open(kind: Class<out FakeSessionActivity> = FakeSessionActivity::class.java) {
        controller = Robolectric.buildActivity(kind, Intent().putExtra(SessionActivity.EXTRA_PEER, "pc"))
        controller.create().start().resume().visible()
        waitForCommands()
    }

    private fun emit(vararg events: CoreEvent) {
        for (event in events) assertTrue(core.events.tryEmit(event))
        idle()
    }

    private fun live() {
        open()
        emit(CoreEvent.Connected("pc", home), CoreEvent.StreamInfoChanged("pc", stream), CoreEvent.FirstFrame("pc"))
        core.cursorListener!!.onCursor(32768, 32768, true, 0, 0)
        idle(600)
        core.sent.clear()
    }

    private fun photo(name: String) {
        val folder = System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }
        val window = activity.window.decorView
        val bitmap = Bitmap.createBitmap(window.width, window.height, Bitmap.Config.ARGB_8888)
        window.draw(Canvas(bitmap))
        File(folder).mkdirs()
        File(folder, "sesion-$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }

    private inline fun <reified T : View> find(): T = views().filterIsInstance<T>().first()

    private fun views(from: View = activity.window.decorView): Sequence<View> = sequence {
        yield(from)
        if (from is ViewGroup) for (i in 0 until from.childCount) yieldAll(views(from.getChildAt(i)))
    }

    /** Centro de lo que tenga ese texto o esa descripción; null si no se ve. */
    private fun spot(label: String): Pair<Float, Float>? = node(label)?.boundsInWindow?.center?.let { it.x to it.y }

    private fun node(label: String): SemanticsNode? {
        fun look(node: SemanticsNode): SemanticsNode? {
            val texts = node.config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty() +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            if (label in texts) return node
            return node.children.firstNotNullOfOrNull(::look)
        }
        return views().filterIsInstance<RootForTest>().firstNotNullOfOrNull { look(it.semanticsOwner.unmergedRootSemanticsNode) }
    }

    // --- Dedos, teclas y ratón ---

    private fun send(action: Int, points: List<Pair<Float, Float>>, down: Long, mouse: Int? = null, wheel: Float = 0f) {
        val tool = if (mouse == null) MotionEvent.TOOL_TYPE_FINGER else MotionEvent.TOOL_TYPE_MOUSE
        val source = if (mouse == null) InputDevice.SOURCE_TOUCHSCREEN else InputDevice.SOURCE_MOUSE
        val properties = Array(points.size) { MotionEvent.PointerProperties().apply { id = it; toolType = tool } }
        val coordinates = Array(points.size) {
            MotionEvent.PointerCoords().apply {
                x = points[it].first
                y = points[it].second
                setAxisValue(MotionEvent.AXIS_VSCROLL, wheel)
            }
        }
        val event = MotionEvent.obtain(
            down, SystemClock.uptimeMillis(), action, points.size, properties, coordinates, 0, mouse ?: 0, 1f, 1f, 0, 0, source, 0,
        )
        if (mouse != null && mouse != 0) {
            MotionEvent::class.java.getMethod("setActionButton", Int::class.javaPrimitiveType).invoke(event, mouse)
        }
        val touch = event.actionMasked in listOf(
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP, MotionEvent.ACTION_MOVE,
            MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_POINTER_UP,
        )
        activity.window.decorView.run { if (touch) dispatchTouchEvent(event) else dispatchGenericMotionEvent(event) }
        event.recycle()
    }

    /** Uno o varios dedos en línea recta. */
    private fun fingers(vararg paths: Pair<Pair<Float, Float>, Pair<Float, Float>>, ms: Long = 200, lift: Boolean = true): Long {
        val down = SystemClock.uptimeMillis()
        var now = paths.map { it.first }
        fun other(action: Int, index: Int) = action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        for (n in 1..paths.size) {
            send(if (n == 1) MotionEvent.ACTION_DOWN else other(MotionEvent.ACTION_POINTER_DOWN, n - 1), now.take(n), down)
            pass(12)
        }
        val steps = (ms / 8).toInt()
        for (i in 1..steps) {
            now = paths.map { (a, b) -> a.first + (b.first - a.first) * i / steps to a.second + (b.second - a.second) * i / steps }
            send(MotionEvent.ACTION_MOVE, now, down)
            pass(8)
        }
        if (lift) for (n in paths.size downTo 1) {
            send(if (n == 1) MotionEvent.ACTION_UP else other(MotionEvent.ACTION_POINTER_UP, n - 1), now.take(n), down)
            pass(10)
        }
        return down
    }

    /** Con el temblor de un dedo de verdad. */
    private fun tap(x: Float, y: Float) {
        fingers((x to y) to (x + 3 to y - 2), ms = 48)
        idle(40)
    }

    private fun tap(label: String) = checkNotNull(spot(label)) { "no se ve «$label»" }.let { (x, y) -> tap(x, y) }

    /** Lo que haría un teclado en pantalla al enfocarse en la sesión. */
    private fun keyboard(info: EditorInfo = EditorInfo()): InputConnection = screen.onCreateInputConnection(info)!!

    // --- Ver y manejar ---

    /** Como lo hace Android: cambia los textos y se lo dice a la pantalla y a lo que lleva dentro. */
    private fun speak(tag: String) {
        RuntimeEnvironment.setQualifiers("+$tag")
        val now = RuntimeEnvironment.getApplication().resources.configuration
        @Suppress("DEPRECATION") activity.resources.updateConfiguration(now, activity.resources.displayMetrics)
        activity.onConfigurationChanged(now)
        activity.window.decorView.dispatchConfigurationChanged(now)
        idle(200)
    }

    /** Desde Android 13 el idioma se puede cambiar en sus ajustes con la sesión abierta. */
    @Test
    @Config(sdk = [31, 36])
    fun al_cambiar_de_idioma_la_sesion_sigue_y_el_menu_cambia() {
        live()
        tap("Abrir el menú de la sesión")
        idle(500)
        assertTrue(spot("Datos de rendimiento") != null)
        assertEquals("Pantalla del PC", screen.contentDescription)
        core.sent.clear()
        speak("en")
        assertTrue("el menú sigue abierto", spot("Performance stats") != null)
        assertEquals("PC screen", screen.contentDescription)
        assertEquals("ni se despide ni pide nada", emptyList<CoreCommand>(), commands)
        speak("es")
        assertTrue(spot("Datos de rendimiento") != null)
    }

    /** En Android 12 lo cambia Slipcast, y la sesión que estaba detrás vuelve a nacer: sin despedirse del PC. */
    @Test
    fun si_se_eligio_otro_con_la_sesion_detras_vuelve_a_nacer_hablandolo() {
        live()
        controller.pause().stop()
        core.sent.clear()
        Language.choose(Robolectric.buildActivity(FakeSessionActivity::class.java).get(), Language.ENGLISH)
        controller.resume()
        assertEquals(1, activity.reborn)
        assertTrue("$commands", commands.none { it is CoreCommand.Disconnect })
        controller.pause().stop().destroy()
        open()
        idle(900)
        assertTrue(spot("Looking for your PC") != null)
        assertEquals("PC screen", screen.contentDescription)
        assertEquals("ya habla el elegido", 0, activity.reborn)
    }

    /** Visto en el celular: al volver a entrar, a veces se quedaba en «Buscando tu PC» sin pedirlo. */
    @Test
    fun entrar_otra_vez_tambien_pide_la_imagen() {
        open(QuickSessionActivity::class.java)
        assertTrue(commands.any { it is CoreCommand.Connect })
        // Al volver de otra app también se retoma, y fuera de la vista no se pide nada.
        controller.pause().stop()
        core.sent.clear()
        idle(200)
        assertTrue(commands.none { it is CoreCommand.Connect })
        controller.restart().start().resume()
        idle(200)
        assertTrue(commands.any { it is CoreCommand.Connect })
    }

    @Test
    fun de_buscar_a_ver_el_pc() {
        open()
        idle(900)
        assertTrue(spot("Buscando tu PC") != null)
        photo("01-buscando")
        emit(CoreEvent.Connected("pc", home))
        idle(1500)
        photo("02-preparando")
        emit(CoreEvent.StreamInfoChanged("pc", stream), CoreEvent.FirstFrame("pc"))
        idle(700)
        assertNull(spot("PC de la sala"))
        photo("03-viendo")
        tap("Abrir el menú de la sesión")
        idle(500)
        photo("04-menu")
        tap("Datos de rendimiento")
        tap("Nítida")
        assertEquals(Quality.SHARP, (commands.last() as CoreCommand.Connect).view!!.quality)
        tap("Teclado")
        emit(CoreEvent.Stats("pc", LinkStats(4_200, 20_000_000, 18_400_000, 0.4f, 118f, 6_100, 31_000)))
        tap("Ctrl")
        tap("Alt")
        tap("Alt")
        photo("05-barra")
        tap("F1–12")
        idle()
        photo("06-funciones")
        tap("Teclas")
        tap("Atajos")
        idle()
        photo("06b-atajos")
    }

    /** Lo que se ve con el dedo puesto. La pestaña sale entera cuando se la llevan. */
    @Test
    fun apretar_y_arrastrar() {
        live()
        val tab = spot("Abrir el menú de la sesión")!!
        fingers(tab to (tab.first - 320 to tab.second + 200), lift = false)
        idle()
        photo("16-pestana-en-la-mano")
        send(MotionEvent.ACTION_UP, listOf(tab.first - 320 to tab.second + 200), SystemClock.uptimeMillis())
        idle(200)
        activity.openMenu()
        idle(500)
        val lock = spot("Bloquear el PC")!!
        fingers(lock to lock, lift = false)
        idle()
        photo("17-menu-apretado")
        send(MotionEvent.ACTION_CANCEL, listOf(lock), SystemClock.uptimeMillis())
    }

    @Test
    fun el_dedo_maneja_el_pc() {
        live()
        tap(500f, 1700f)
        assertEquals(listOf("+LEFT", "-LEFT"), core.typed())
        // Un segundo toque sostenido arrastra, y Windows no debe ver un doble clic.
        fingers((505f to 1702f) to (700f to 1702f))
        val buttons = core.sent.filterIsInstance<FakeCore.Button>()
        assertEquals(4, buttons.size)
        assertTrue(abs(buttons[2].y - buttons[0].y) > 200 && buttons[3].x > buttons[2].x + 2_000)
        core.sent.clear()
        // Dos dedos desplazan y siguen por inercia; el toque que la frena no pulsa nada.
        fingers((400f to 1700f) to (400f to 1400f), (560f to 1700f) to (560f to 1400f), ms = 100)
        pass(60)
        tap(500f, 1700f)
        assertTrue(core.sent.size > 5 && core.sent.all { it is FakeCore.Wheel && it.dy < 0 })
        core.sent.clear()
        pass(500)
        assertTrue(core.sent.isEmpty())
    }

    @Test
    fun el_pellizco_amplia_sin_volver_a_colocar_el_video() {
        live()
        val size = video.width to video.height
        fingers((500f to 900f) to (300f to 900f), (580f to 900f) to (780f to 900f), ms = 300)
        assertTrue(video.scaleX > 2f)
        assertEquals(size, video.width to video.height)
        assertTrue(core.typed().isEmpty())
        val left = video.translationX
        repeat(3) { fingers((300f to 1900f) to (800f to 1900f), ms = 150) }
        assertTrue("la vista sigue al cursor", video.translationX < left)
    }

    @Test
    fun tres_dedos_y_el_gesto_de_volver() {
        live()
        fingers(*Array(3) { (300f + 200 * it to 1700f).let { point -> point to point } }, ms = 40)
        idle(200)
        assertTrue(spot("Esc") != null && core.typed().isEmpty())
        fun back() {
            activity.onBackPressedDispatcher.onBackPressed()
            idle(500)
        }
        back()
        assertNull("primero el teclado", spot("Esc"))
        back()
        assertTrue("luego el menú, donde está salir", spot("Desconectar") != null)
        back()
        assertNull(spot("Desconectar"))
        assertFalse(activity.isFinishing)
        back()
        tap("Desconectar")
        assertTrue(activity.isFinishing)
        assertEquals(CoreCommand.Disconnect("pc"), commands.last())
    }

    @Test
    fun escribir_con_el_teclado_del_celular() {
        live()
        activity.toggleKeyboard()
        idle(200)
        val typing = keyboard()
        for (word in listOf("t", "ta", "tam", "tamv", "tamvien")) typing.setComposingText(word, 1)
        typing.beginBatchEdit()
        typing.commitText("también", 1)
        typing.commitText(" ", 1)
        typing.endBatchEdit()
        typing.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
        typing.performEditorAction(EditorInfo.IME_ACTION_DONE)
        val erase = listOf("+E", "-E")
        assertEquals(
            listOf("t", "a", "m", "v", "ien") + erase + erase + erase + erase + "bién " + erase + "\n",
            core.typed(),
        )
        core.sent.clear()
        tap("Ctrl")
        typing.setComposingText("c", 1)
        idle()
        assertEquals(listOf("+1D", "c", "-1D"), core.typed())
        assertFalse("tras un atajo el teclado empieza de cero", typing.commitText("ch", 1))
        val next = keyboard()
        next.setComposingText("hola", 1)
        tap(300f, 900f)
        assertFalse("tras un clic, también", next.commitText("holas", 1))
    }

    @Test
    fun cambiar_de_pagina_con_una_tecla_apretada_no_la_deja_pegada() {
        live()
        activity.toggleKeyboard()
        idle(200)
        val arrow = spot("Flecha derecha")!!
        val other = spot("F1–12")!!
        val second = 1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT
        val down = SystemClock.uptimeMillis()
        send(MotionEvent.ACTION_DOWN, listOf(arrow), down)
        pass(200)
        send(MotionEvent.ACTION_POINTER_DOWN or second, listOf(arrow, other), down)
        pass(50)
        send(MotionEvent.ACTION_POINTER_UP or second, listOf(arrow, other), down)
        idle(100)
        assertTrue(spot("F12") != null)
        send(MotionEvent.ACTION_UP, listOf(arrow), down)
        idle(100)
        val typed = core.typed()
        assertEquals("+E04D", typed.first())
        assertEquals("-E04D", typed.last())
        core.sent.clear()
        pass(1000)
        assertEquals(emptyList<FakeCore.Sent>(), core.sent)
    }

    /** Como en un portátil: un dedo aprieta Ctrl y otro toca. */
    @Test
    fun con_un_dedo_en_una_tecla_los_demas_siguen_siendo_del_pc() {
        live()
        activity.toggleKeyboard()
        idle(200)
        val there = 500f to 700f
        val second = 1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT
        for ((label, before, after) in listOf(Triple("Ctrl", listOf("+1D"), listOf("-1D")), Triple("Flecha derecha", emptyList<String>(), emptyList<String>()))) {
            core.sent.clear()
            val key = spot(label)!!
            val down = SystemClock.uptimeMillis()
            send(MotionEvent.ACTION_DOWN, listOf(key), down)
            pass(120)
            send(MotionEvent.ACTION_POINTER_DOWN or second, listOf(key, there), down)
            pass(50)
            send(MotionEvent.ACTION_POINTER_UP or second, listOf(key, there), down)
            pass(50)
            assertEquals(label, before + "+LEFT" + "-LEFT" + after, core.typed().filterNot { "E04D" in it })
            send(MotionEvent.ACTION_UP, listOf(key), down)
            // Lo bastante para que el siguiente no sea un doble toque.
            idle(1_000)
        }
        assertEquals("la tecla se soltó", "-E04D", core.typed().last())
    }

    @Test
    fun teclado_y_raton_conectados_al_celular() {
        live()
        fun key(action: Int, code: Int, scan: Int, repeat: Int = 0) = activity.window.decorView.dispatchKeyEventPreIme(
            KeyEvent(SystemClock.uptimeMillis(), SystemClock.uptimeMillis(), action, code, repeat, 0, 5, scan, 0, InputDevice.SOURCE_KEYBOARD),
        )
        assertTrue(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SEMICOLON, 39))
        assertTrue(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SEMICOLON, 39, repeat = 1))
        assertTrue(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_SEMICOLON, 39))
        assertFalse("el volumen es del celular", key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_VOLUME_UP, 115))
        assertEquals(listOf("+27", "-27"), core.typed())
        core.sent.clear()
        val corner = listOf(video.translationX to video.translationY)
        val right = MotionEvent.BUTTON_SECONDARY
        send(MotionEvent.ACTION_HOVER_MOVE, corner, 0, mouse = 0)
        send(MotionEvent.ACTION_SCROLL, corner, 0, mouse = 0, wheel = 1f)
        for (action in listOf(
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE, MotionEvent.ACTION_UP,
        )) send(action, corner, 0, mouse = right)
        assertEquals(FakeCore.Pointer(0, 0), core.sent.first())
        assertEquals(FakeCore.Wheel(0, 120), core.sent[1])
        assertEquals(FakeCore.Button(MouseButton.RIGHT, true, 0, 0), core.sent[3])
        assertEquals(listOf("rueda", "+RIGHT", "-RIGHT"), core.typed())
    }

    /** Sin la barra no se ve que siguen puestos, y cada toque sería un Ctrl+clic. */
    @Test
    fun al_cerrar_la_barra_se_sueltan_los_modificadores_fijados() {
        live()
        activity.toggleKeyboard()
        idle(200)
        for (key in listOf("Ctrl", "Win")) repeat(2) { tap(key) }
        core.sent.clear()
        activity.onBackPressedDispatcher.onBackPressed()
        assertEquals("sin abrir el menú Inicio", listOf("-1D", "+1D", "-1D", "-E05B"), core.typed())
        core.sent.clear()
        tap(500f, 700f)
        pass(1000)
        assertEquals(listOf("+LEFT", "-LEFT"), core.typed())
    }

    // --- De la pantalla de arcilla a la de verdad ---

    /** Dónde se ve el video: izquierda, arriba, ancho y alto. */
    private fun seen() = listOf(video.translationX, video.translationY, video.width * video.scaleX, video.height * video.scaleY)

    /** A todo el ancho o a todo el alto, como siempre. */
    private fun assertInPlace() {
        val (left, top, width, height) = seen()
        val window = activity.window.decorView
        assertTrue("$left, $top, $width x $height", abs(width - window.width) < 1 || abs(height - window.height) < 1)
        assertEquals("sin deformar", 16 / 9f, width / height, 0.001f)
    }

    /** Un cuadro, con su colocación y su dibujo. */
    private fun frame(count: Int = 1) = repeat(count) {
        pass(8)
        val window = activity.window.decorView
        window.measure(makeMeasureSpec(window.width, EXACTLY), makeMeasureSpec(window.height, EXACTLY))
        window.layout(0, 0, window.width, window.height)
        window.draw(anywhere)
    }

    /** Conectado y con la escena delante: solo falta la imagen. */
    private fun ready(stream: StreamInfo = this.stream) {
        open()
        idle(600)
        emit(CoreEvent.Connected("pc", home), CoreEvent.StreamInfoChanged("pc", stream))
        core.cursorListener!!.onCursor(32768, 32768, true, 0, 0)
        idle(600)
        core.sent.clear()
    }

    private fun firstFrame() = assertTrue(core.events.tryEmit(CoreEvent.FirstFrame("pc")))

    /** Lo que se vería: el video, que está detrás de la ventana, y encima lo que dibuja la app. */
    private fun photoWithVideo(name: String) {
        val window = activity.window.decorView
        val bitmap = Bitmap.createBitmap(window.width, window.height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.BLACK)
        val (left, top, width, height) = seen()
        val desktop = Paint().apply { shader = LinearGradient(left, top, left + width, top + height, 0xFF5B7BE0.toInt(), 0xFFF2A9B4.toInt(), Shader.TileMode.CLAMP) }
        canvas.drawRect(left, top, left + width, top + height, desktop)
        desktop.shader = null
        for ((color, x, y, w, h) in listOf(
            listOf(0xFFFFFDF8, 0.09, 0.12, 0.52, 0.58), listOf(0xFFE7ECFB, 0.09, 0.12, 0.52, 0.08), listOf(0xFFF9D58C, 0.68, 0.2, 0.22, 0.3), listOf(0xCCF4EBF3, 0.0, 0.93, 1.0, 0.07),
        )) {
            desktop.color = color.toLong().toInt()
            canvas.drawRect(
                left + x.toFloat() * width, top + y.toFloat() * height,
                left + (x.toFloat() + w.toFloat()) * width, top + (y.toFloat() + h.toFloat()) * height, desktop,
            )
        }
        views().first { it is ComposeView }.draw(canvas)
        val folder = System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }
        File(folder).mkdirs()
        File(folder, "entrada-$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }

    @Test
    fun con_la_primera_imagen_el_video_crece_desde_la_pantalla_de_arcilla() {
        ready()
        val clay = seen()
        val window = activity.window.decorView
        assertTrue("espera detrás de la de arcilla: $clay", clay[2] < window.width * 0.6f && clay[1] > 0)
        photoWithVideo("claro-000")
        firstFrame()
        frame()
        val widths = mutableListOf(seen()[2])
        for (i in 1..50) {
            frame()
            widths += seen()[2]
            if (i % 6 == 0) photoWithVideo("claro-%03d".format(i * 8))
        }
        assertEquals("crece sin volver atrás", widths.sorted(), widths)
        assertTrue("no salta: $widths", widths.zipWithNext { a, b -> b - a }.max() < window.width * 0.05f)
        assertEquals("a los 350 ms está en su sitio", window.width.toFloat(), widths[44], 0.01f)
        assertInPlace()
        frame(20)
        assertNull("la escena se fue", spot("PC de la sala"))
    }

    @Test
    @Config(qualifiers = "es-w937dp-h411dp-land-night-420dpi")
    fun tumbado_y_de_noche_tambien_crece() {
        ready()
        firstFrame()
        for (i in 0..50) {
            if (i % 6 == 0) photoWithVideo("tumbado-%03d".format(i * 8))
            frame()
        }
        assertEquals("a todo lo alto", activity.window.decorView.height.toFloat(), seen()[3], 0.01f)
    }

    /** El marco toma la forma de la imagen y la rodea todo el camino. */
    private fun grows(name: String, width: Int, height: Int) {
        ready(stream.copy(width = width, height = height, sourceWidth = width, sourceHeight = height))
        firstFrame()
        for (i in 0..44) {
            if (i % 6 == 0) photoWithVideo("$name-%03d".format(i * 8))
            frame()
        }
        val (_, _, wide, high) = seen()
        assertEquals("sin deformar", width / height.toFloat(), wide / high, 0.001f)
    }

    @Test fun un_monitor_ultraancho_tambien_crece() = grows("ultraancho", 2560, 1080)
    @Test fun un_monitor_de_pie_tambien_crece() = grows("de-pie", 1080, 1920)

    /** También donde estaba «Salir», que aún se está desvaneciendo. */
    @Test
    fun los_toques_valen_desde_la_primera_imagen() {
        ready()
        val exit = spot("Salir")!!
        firstFrame()
        frame(2)
        fingers(exit to exit, ms = 24)
        assertEquals(listOf("+LEFT", "-LEFT"), core.typed())
        assertFalse(activity.isFinishing)
        frame(60)
        tap("Abrir el menú de la sesión")
        idle(500)
        assertTrue("después, los controles responden", spot("Desconectar") != null)
    }

    @Test
    fun mientras_crece_se_toca_lo_que_se_ve() {
        settings.value = AppSettings(pointerMode = PointerMode.DIRECT)
        ready()
        firstFrame()
        frame(20)
        val (left, top, width, height) = seen()
        assertTrue("a medio camino: $width", width < activity.window.decorView.width * 0.9f)
        val target = left + width * 0.25f to top + height * 0.75f
        fingers(target to target, ms = 48)
        idle(400)
        assertEquals("un dedo quieto es un toque, aunque la imagen crezca debajo", listOf("+LEFT", "-LEFT"), core.typed())
        val click = core.sent.filterIsInstance<FakeCore.Button>().first()
        assertEquals(0.25f, click.x / 65535f, 0.01f)
        assertEquals(0.75f, click.y / 65535f, 0.01f)
    }

    @Test
    fun si_la_ventana_cambia_a_mitad_la_imagen_va_a_su_sitio_de_golpe() {
        ready()
        firstFrame()
        frame(10)
        val window = activity.window.decorView
        // Pantalla partida: la mitad de alto.
        window.measure(makeMeasureSpec(window.width, EXACTLY), makeMeasureSpec(window.height / 2, EXACTLY))
        window.layout(0, 0, window.width, window.height / 2)
        assertInPlace()
    }

    private val figures get() = Escenario.abre(VERTICAL, Escenario.contado!!).motor

    /** Si no, el PC de arcilla se quedaría enorme, sin celular al lado, bajo el texto que explica qué pasó. */
    @Test
    fun si_la_imagen_falla_a_mitad_de_camino_las_figuras_vuelven_a_su_sitio() {
        ready()
        firstFrame()
        frame(25)
        assertTrue("iba creciendo", figures.pc.scale.at > 1.2f)
        emit(CoreEvent.VideoProblem("pc", "prueba", fatal = true))
        idle(2_000)
        photoWithVideo("fallo")
        val (pc, phone) = figures.pc to figures.phone
        assertEquals("el PC", listOf(1f, pc.homeX, pc.homeY), listOf(pc.scale.at, pc.x.at, pc.y.at).map { (it * 100).roundToInt() / 100f })
        assertEquals("el celular", phone.homeY, phone.y.at, 0.01f)
    }

    /** El primer dedo cae con la escena delante, el segundo mientras se va, y los dos son para el PC. */
    @Test
    fun un_gesto_de_dos_dedos_vale_aunque_empiece_mientras_crece() {
        ready()
        firstFrame()
        frame(2)
        fingers((400f to 1900f) to (400f to 1500f), (560f to 1900f) to (560f to 1500f), ms = 160)
        assertTrue("${core.sent}", core.sent.size > 5 && core.sent.all { it is FakeCore.Wheel })
        assertFalse(activity.isFinishing)
    }

    /** Se apoyó en «Salir» justo antes de que llegara la imagen: ya no quiere salir. */
    @Test
    fun levantar_el_dedo_de_salir_con_la_imagen_ya_puesta_no_sale() {
        ready()
        val exit = spot("Salir")!!
        val down = SystemClock.uptimeMillis()
        send(MotionEvent.ACTION_DOWN, listOf(exit), down)
        pass(16)
        firstFrame()
        frame(3)
        send(MotionEvent.ACTION_UP, listOf(exit), down)
        frame(60)
        assertFalse(activity.isFinishing)
        assertEquals("tampoco es un clic", emptyList<String>(), core.typed())
        tap(500f, 900f)
        assertEquals("y el siguiente ya vale", listOf("+LEFT", "-LEFT"), core.typed())
    }

    @Test
    fun irse_a_mitad_de_camino_y_volver_deja_la_imagen_entera() {
        ready()
        firstFrame()
        frame(12)
        controller.pause().stop()
        pass(2_000)
        controller.restart().resume()
        waitForCommands()
        emit(CoreEvent.Connected("pc", home))
        firstFrame()
        frame(60)
        assertInPlace()
        assertNull("sin restos de la escena", spot("PC de la sala"))
        core.sent.clear()
        tap(500f, 900f)
        assertEquals(listOf("+LEFT", "-LEFT"), core.typed())
    }

    @Test
    fun un_corte_a_mitad_de_camino_no_para_la_imagen() {
        ready()
        firstFrame()
        frame(12)
        emit(CoreEvent.Interrupted("pc"))
        idle(600)
        assertInPlace()
        assertTrue(spot("Se cortó. Volviendo a conectar") != null)
        emit(CoreEvent.Connected("pc", home))
        idle(400)
        assertInPlace()
        assertNull(spot("PC de la sala"))
    }

    @Test
    fun la_imagen_que_llega_antes_que_la_escena_no_crece() {
        controller = Robolectric.buildActivity(FakeSessionActivity::class.java, Intent().putExtra(SessionActivity.EXTRA_PEER, "pc")).create().start()
        for (event in listOf(CoreEvent.Connected("pc", home), CoreEvent.StreamInfoChanged("pc", stream), CoreEvent.FirstFrame("pc"))) core.events.tryEmit(event)
        pass(20)
        controller.resume().visible()
        frame(2)
        assertInPlace()
    }

    @Test
    fun al_volver_o_reconectar_la_imagen_sigue_donde_estaba() {
        live()
        val whole = seen()
        emit(CoreEvent.Interrupted("pc"))
        idle(600)
        emit(CoreEvent.Connected("pc", home))
        assertEquals("tras un corte", whole, seen())
        controller.pause().stop()
        pass(3_000)
        controller.restart().resume()
        waitForCommands()
        emit(CoreEvent.Connected("pc", home))
        firstFrame()
        frame(2)
        assertEquals("de vuelta en la app", whole, seen())
        // Si termina, la última imagen no se mueve mientras la escena la tapa.
        emit(CoreEvent.StreamEnded("pc", StreamKind.PC_SCREEN, StreamEndReason.STOPPED_LOCALLY))
        idle(160)
        assertEquals("al terminar", whole, seen())
        idle(900)
        tap("Entrar aquí")
        emit(CoreEvent.Connected("pc", home))
        idle(600)
        firstFrame()
        frame(3)
        assertTrue("y al entrar otra vez vuelve a crecer: ${seen()}", seen()[2] < whole[2] * 0.7f)
    }

    @Test
    fun sin_animaciones_la_imagen_aparece_en_su_sitio() {
        fun animations(scale: Float) = ValueAnimator::class.java.getMethod("setDurationScale", Float::class.javaPrimitiveType).invoke(null, scale)
        animations(0f)
        try {
            ready()
            firstFrame()
            frame(2)
            assertInPlace()
        } finally {
            animations(1f)
        }
    }

    // --- Cortes y ciclo de vida ---

    /** La conexión sigue viva, así que el PC no suelta el botón por su cuenta. */
    @Test
    fun si_falla_el_video_a_mitad_de_un_arrastre_el_pc_suelta() {
        live()
        val down = fingers((500f to 1500f) to (500f to 1500f), ms = 600, lift = false)
        send(MotionEvent.ACTION_MOVE, listOf(560f to 1500f), down)
        assertEquals(listOf("+LEFT"), core.typed())
        emit(CoreEvent.VideoProblem("pc", "prueba", fatal = true))
        assertEquals(listOf(CoreCommand.Input("pc", listOf(RemoteInput.ReleaseAll))), commands)
    }

    @Test
    fun un_corte_a_mitad_de_un_arrastre() {
        live()
        activity.toggleKeyboard()
        idle(200)
        tap("Alt")
        tap("Alt")
        val down = fingers((500f to 1500f) to (500f to 1500f), ms = 600, lift = false)
        send(MotionEvent.ACTION_MOVE, listOf(560f to 1500f), down)
        assertTrue("+LEFT" in core.typed())
        emit(CoreEvent.Interrupted("pc"))
        core.sent.clear()
        send(MotionEvent.ACTION_MOVE, listOf(660f to 1500f), down)
        send(MotionEvent.ACTION_UP, listOf(660f to 1500f), down)
        keyboard().commitText("perdido", 1)
        idle(600)
        assertTrue(spot("Se cortó. Volviendo a conectar") != null)
        photo("07-corte")
        assertEquals(emptyList<FakeCore.Sent>(), core.sent)
        emit(CoreEvent.Connected("pc", home))
        assertEquals("", keyboard().getTextBeforeCursor(99, 0).toString())
        assertTrue("Alt ya no está puesto", screen.input.modifiers.value.isEmpty())
        tap(500f, 700f)
        assertEquals(listOf("+LEFT", "-LEFT"), core.typed())
    }

    @Test
    fun segundo_plano() {
        live()
        controller.pause().stop()
        pass(100)
        assertEquals(
            listOf(CoreCommand.Input("pc", listOf(RemoteInput.ReleaseAll)), CoreCommand.StopView("pc", StreamKind.PC_SCREEN)),
            commands,
        )
        assertNull(core.cursorListener)
        core.sent.clear()
        pass(30_000)
        controller.restart().resume()
        waitForCommands()
        assertTrue("continúa con la misma conexión", commands.single() is CoreCommand.Connect)
        emit(CoreEvent.FirstFrame("pc"))
        controller.pause().stop()
        pass(61_000)
        assertEquals("un minuto fuera es demasiado", CoreCommand.Disconnect("pc"), commands.last())
        emit(CoreEvent.Disconnected("pc", DisconnectReason.LOCAL))
        core.sent.clear()
        controller.restart().resume()
        waitForCommands()
        idle(300)
        assertTrue(spot("Buscando tu PC") != null)
    }

    /** Desde el aviso del celular o desde el PC, alguien quiso terminar: no hace falta una pantalla que lo diga. */
    @Test
    fun si_la_sesion_se_corta_a_proposito_se_vuelve_al_inicio() {
        live()
        emit(CoreEvent.Disconnected("pc", DisconnectReason.LOCAL))
        idle(100)
        assertTrue(activity.isFinishing)
    }

    @Test
    fun si_la_cortan_desde_el_pc_tambien() {
        live()
        // El PC dice primero que su pantalla ya no va, igual que cuando la toma otro celular.
        emit(CoreEvent.StreamEnded("pc", StreamKind.PC_SCREEN, StreamEndReason.STOPPED_LOCALLY))
        assertFalse(activity.isFinishing)
        emit(CoreEvent.Disconnected("pc", DisconnectReason.REMOTE))
        idle(100)
        assertTrue(activity.isFinishing)
    }

    @Test
    fun otro_celular_toma_el_control() {
        live()
        emit(CoreEvent.StreamEnded("pc", StreamKind.PC_SCREEN, StreamEndReason.STOPPED_LOCALLY))
        idle(500)
        photo("08-otro-celular")
        controller.pause().stop()
        core.sent.clear()
        controller.restart().resume()
        idle(400)
        assertTrue("volver a la app no se lo quita", commands.isEmpty())
        tap("Entrar aquí")
        assertTrue(commands.single() is CoreCommand.Connect)
    }

    /** Lo que se lee sale del motivo que da el PC. Donde reintentar no serviría, no se ofrece. */
    @Test
    fun si_el_pc_no_tiene_imagen_dice_por_que_y_si_vuelve_sigue_sola() {
        live()
        fun dark(why: NoPictureReason?) {
            why?.let { emit(CoreEvent.NoPicture("pc", it)) }
            emit(CoreEvent.StreamEnded("pc", StreamKind.PC_SCREEN, StreamEndReason.FAILED))
            idle(500)
        }
        dark(NoPictureReason.NO_SCREEN)
        assertTrue(spot("La pantalla de tu PC está apagada o desconectada. Enciéndela y vuelve a intentarlo.") != null)
        photo("17-pantalla-apagada")
        tap("Reintentar")
        assertTrue(commands.last() is CoreCommand.Connect)
        emit(CoreEvent.FirstFrame("pc"))
        idle(700)
        assertNull(spot("Reintentar"))
        dark(NoPictureReason.OTHER_GPU)
        assertTrue(spot("Este PC no puede mostrar su pantalla aquí. Abre Slipcast en el PC para saber por qué.") != null)
        assertNull(spot("Reintentar"))
        assertTrue(spot("Salir") != null)
        // El PC sigue probando por su cuenta, y al final lo consigue.
        emit(CoreEvent.FirstFrame("pc"))
        idle(700)
        assertNull(spot("Salir"))
        dark(null)
        assertTrue(spot(NO_IMAGE) != null)
    }

    /** El PC lo cuenta antes, si puede: el celular tiene su propio plazo. */
    @Test
    fun si_el_pc_calla_y_no_llega_la_imagen_tambien_lo_dice() {
        open()
        emit(CoreEvent.Connected("pc", home))
        repeat(11) { emit(CoreEvent.Stats("pc", LinkStats(4_000, 0, 0, 0f, 0f, 0, 0))) }
        assertTrue(spot("Conectado. Preparando la imagen") != null)
        emit(CoreEvent.Stats("pc", LinkStats(4_000, 0, 0, 0f, 0f, 0, 0)))
        idle(500)
        assertTrue(spot(NO_IMAGE) != null)
        tap("Reintentar")
        emit(CoreEvent.Stats("pc", LinkStats(4_000, 0, 0, 0f, 0f, 0, 0)))
        idle(500)
        assertTrue("la conexión sigue abierta: no hay nada que buscar", spot("Conectado. Preparando la imagen") != null)
    }

    /** Al salir y volver a entrar deprisa, Android cierra la anterior cuando la nueva ya está abierta. */
    @Test
    fun una_sesion_que_se_cierra_tarde_no_deja_sorda_a_la_siguiente() {
        live()
        val old = controller
        old.get().leave()
        old.pause()
        open()
        old.stop().destroy()
        core.cursorListener!!.onCursor(1, 1, true, 0, 0)
        controller.pause().stop()
        assertNull("al irse la última, nadie escucha", core.cursorListener)
    }

    /** Mientras llega se puede entrar al PC, y salir de él no la deja a medias. */
    @Test
    fun salir_no_corta_la_version_nueva_que_esta_llegando() {
        val parts = ServiceParts()
        parts.pc.value = PcView(FakeGraph.peers.value.single(), PcStatus.On(near = true), Link.HOME, connected = true, version = "0.5.0")
        FakeGraph.updater = parts.updater.apply { start() }
        live()
        activity.leave()
        assertEquals(CoreCommand.StopView("pc", StreamKind.PC_SCREEN), commands.last())
    }

    @Test
    fun el_cursor_puede_llegar_antes_de_que_haya_ventana() {
        controller = Robolectric.buildActivity(
            FakeSessionActivity::class.java, Intent().putExtra(SessionActivity.EXTRA_PEER, "pc"),
        ).create().start()
        core.events.tryEmit(CoreEvent.Connected("pc", home))
        core.cursorListener!!.onCursorShape(9, 2, 2, 0, 0, ByteArray(16) { -1 })
        core.cursorListener!!.onCursor(100, 100, true, 9, 3)
        pass(50)
        controller.resume().visible()
        idle(100)
    }

    // --- Avisos y otras formas de pantalla ---

    @Test
    fun el_pc_bloqueado_ofrece_escribir_la_clave() {
        live()
        emit(CoreEvent.Desktop("pc", DesktopState(secure = true, locked = true)))
        idle(300)
        photo("09-bloqueado")
        tap("Teclado")
        idle(200)
        val info = EditorInfo()
        keyboard(info)
        assertEquals(EditorInfo.TYPE_CLASS_TEXT or EditorInfo.TYPE_TEXT_VARIATION_PASSWORD, info.inputType)
    }

    @Test
    fun bloquear_da_tiempo_a_arrepentirse() {
        live()
        tap("Abrir el menú de la sesión")
        idle(500)
        tap("Bloquear el PC")
        assertEquals(CoreCommand.Power("pc", PowerAction.LOCK), commands.last())
        emit(CoreEvent.PowerCountdown("pc", PowerAction.LOCK, 9))
        idle(300)
        photo("15-cuenta-atras")
        assertTrue(spot("Tu PC se bloqueará en 9 s") != null)
        tap("Cancelar")
        assertEquals(CoreCommand.CancelPower("pc"), commands.last())
        emit(CoreEvent.CancelPower("pc"))
        assertNull(spot("Cancelar"))
        emit(CoreEvent.PowerCountdown("pc", PowerAction.LOCK, 1))
        // Las esperas de Compose van con el reloj de verdad.
        for (i in 1..100) if (spot("Cancelar") != null) { Thread.sleep(50); idle(40) }
        assertNull("si se cumple, el aviso se va solo", spot("Cancelar"))
    }

    @Test
    fun el_volumen_se_cambia_desde_el_menu_y_sigue_a_las_teclas() {
        val audio = RuntimeEnvironment.getApplication().getSystemService(AudioManager::class.java)
        audio.setStreamVolume(AudioManager.STREAM_MUSIC, 6, 0)
        live()
        activity.openMenu()
        idle(500)
        fun level() = node("Volumen")!!.config[SemanticsProperties.ProgressBarRangeInfo].current * audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
        assertEquals(6f, level(), 0.01f)
        tap("Subir el volumen")
        tap("Subir el volumen")
        tap("Bajar el volumen")
        assertEquals(7, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
        assertEquals(7f, level(), 0.01f)
        photo("18-volumen")
        // Con las teclas del celular, Android lo cambia y lo cuenta.
        audio.setStreamVolume(AudioManager.STREAM_MUSIC, 3, 0)
        activity.sendBroadcast(Intent("android.media.VOLUME_CHANGED_ACTION"))
        idle(200)
        assertEquals(3f, level(), 0.01f)
        tap("Sonido")
        tap("Subir el volumen")
        assertEquals("sin sonido no hay nada que subir", 3, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
        assertTrue(SemanticsProperties.Disabled in node("Subir el volumen")!!.config)
        photo("19-volumen-sin-sonido")
    }

    /** Detrás va el video: con los controles a la vista y sin tocar nada, la interfaz no debe dibujar. */
    @Test
    fun los_controles_quietos_no_gastan() {
        live()
        fun changes() = Recomposer.runningRecomposers.value.sumOf { it.changeCount }
        fun still(what: String) {
            // Los avisos se van solos a los 5 s; las esperas de Compose van con el reloj de verdad.
            for (i in 1..200) if (spot(HINT) != null) { Thread.sleep(50); idle(40) }
            idle(1_000)
            val before = changes()
            idle(3_000)
            assertEquals("$what: cambió algo sin tocarla", before, changes())
            assertTrue("$what: espera otro cuadro", Recomposer.runningRecomposers.value.none { it.hasPendingWork })
        }
        still("la pestaña")
        activity.toggleKeyboard()
        still("la barra de teclas")
        activity.openMenu()
        still("el menú")
        for (switch in listOf("Sonido", "Fluida")) {
            tap(switch)
            assertTrue("$switch: cambia de golpe", Recomposer.runningRecomposers.value.none { it.hasPendingWork })
        }
    }

    /** El PC cuenta cómo va la conexión cada segundo. Si no se están enseñando, a la vista no cambia nada. */
    @Test
    fun las_cifras_de_cada_segundo_no_redibujan_los_controles() {
        live()
        // La barra de teclas va en su propia vista, que cerrada no ocupa nada ni se dibuja.
        val controls = views().filter { it is RootForTest && it.height > 0 }
        fun second(i: Int) = CoreEvent.Stats("pc", LinkStats(4_000 + i, 20_000_000, 18_000_000 + i, 0.1f * i, 118f, 6_100 + i, 31_000 + i))
        for (what in listOf<Pair<String, () -> Unit>>("la pestaña" to {}, "la barra" to { activity.toggleKeyboard() }, "el menú" to { activity.openMenu() })) {
            what.second()
            // Los avisos se van solos a los 5 s; las esperas de Compose van con el reloj de verdad.
            for (i in 1..200) if (spot(HINT) != null) { Thread.sleep(50); idle(40) }
            idle(1_000)
            // El lienzo de la prueba es una esquina: lo que no llega a ella hay que dibujarlo aparte.
            controls.forEach { it.draw(anywhere) }
            assertTrue("${what.first}: ya quieto", controls.none { it.isDirty })
            for (i in 1..5) {
                core.events.tryEmit(second(i))
                pass(1_000)
                assertTrue("${what.first}: se redibuja", controls.none { it.isDirty || it.isLayoutRequested })
            }
        }
        settings.value = AppSettings(showStats = true)
        idle(200)
        core.events.tryEmit(second(6))
        pass(100)
        assertTrue("al enseñarlas, sí", controls.any { it.isDirty })
    }

    @Test
    fun pegar_del_celular() {
        live()
        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        fun paste(text: String): List<FakeCore.Sent> {
            clipboard.setPrimaryClip(ClipData.newPlainText("", text))
            core.sent.clear()
            activity.run(dev.mirror.app.session.ui.Shortcut.PASTE_FROM_PHONE)
            pass(400)
            return core.sent.toList()
        }
        assertEquals(listOf<FakeCore.Sent>(FakeCore.Text("ñandú 🙂")), paste("ñandú 🙂"))
        // Con saltos de línea, escribirlo enviaría mensajes a medias.
        val long = paste("uno\ndos")
        assertEquals(FakeCore.Command(CoreCommand.Clipboard("pc", "uno\ndos")), long.first())
        assertEquals(listOf("orden", "+1D", "+2F", "-2F", "-1D"), core.typed())
    }

    @Test
    @Config(fontScale = 2f)
    fun con_letra_grande_caben_las_teclas_y_el_menu() {
        live()
        activity.toggleKeyboard()
        idle(200)
        photo("13-letra-grande-barra")
        activity.toggleKeyboard()
        activity.openMenu()
        idle(500)
        photo("14-letra-grande-menu")
        assertTrue(spot("Desconectar") != null)
    }

    @Test
    @Config(qualifiers = "es-w937dp-h411dp-land-night-420dpi")
    fun tumbado_y_de_noche() {
        open()
        idle(900)
        photo("10-tumbado-buscando")
        emit(CoreEvent.Connected("pc", home), CoreEvent.StreamInfoChanged("pc", stream), CoreEvent.FirstFrame("pc"))
        emit(CoreEvent.Monitors("pc", listOf(MonitorInfo(0, "A", 1920, 1080, 165, true), MonitorInfo(1, "B", 1920, 1080, 60, false))))
        idle(600)
        assertEquals("a todo lo alto", activity.window.decorView.height, video.height)
        tap("Abrir el menú de la sesión")
        idle(500)
        photo("11-tumbado-menu")
        assertTrue("sin desplazarse", spot("Desconectar")!!.second < activity.window.decorView.height)
        tap("2")
        assertEquals(1, (commands.last() as CoreCommand.Connect).view!!.monitor)
        activity.onBackPressedDispatcher.onBackPressed()
        activity.toggleKeyboard()
        idle(300)
        photo("12-tumbado-barra")
    }

    private companion object {
        const val HINT = "La pestaña del borde abre el menú. Un toque con tres dedos abre el teclado."
        const val NO_IMAGE = "No llega la imagen de tu PC. Vuelve a intentarlo y, si sigue igual, reinicia Slipcast en el PC."
    }
}
