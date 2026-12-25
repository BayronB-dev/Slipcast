package dev.mirror.app.control

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK
import android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_DPAD_CENTER
import android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_DPAD_DOWN
import android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_HOME
import android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_RECENTS
import android.accessibilityservice.AccessibilityService.SHOW_MODE_AUTO
import android.accessibilityservice.AccessibilityService.SHOW_MODE_HIDDEN
import android.app.Activity
import android.content.ComponentName
import android.graphics.PathMeasure
import android.graphics.RectF
import android.inputmethodservice.InputMethodService
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings.Secure
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.InputMethodInfo
import android.view.inputmethod.InputMethodManager
import android.view.inputmethod.TextAttribute
import android.widget.EditText
import dev.mirror.app.R
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.GlobalAction
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.RemoteInput
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.TouchPhase
import dev.mirror.app.service.FakeDisplayInfo
import dev.mirror.app.service.ServiceApp
import dev.mirror.app.service.ServiceBench
import java.lang.reflect.Proxy
import java.time.Duration
import java.util.concurrent.CompletableFuture
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements

/** La app que se maneja: un campo de texto con el foco. */
class FieldActivity : Activity() {
    lateinit var field: EditText
    var submitted = 0

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        field = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT
            imeOptions = EditorInfo.IME_ACTION_SEND
            setOnEditorActionListener { _, action, _ ->
                submitted = action
                true
            }
        }
        setContentView(field)
        field.requestFocus()
    }
}

/** Tocar y escribir desde el PC sobre el código auténtico de Android. */
abstract class ControlBench : ServiceBench() {
    protected lateinit var phone: FieldActivity
    protected val field get() = phone.field

    /** Teclados que se pidió poner, en orden. */
    protected val switches = ArrayList<String>()
    protected var ime: RemoteIme? = null
    private var answered = 0

    @Before
    fun prepareField() {
        phone = Robolectric.buildActivity(FieldActivity::class.java).setup().get()
        fun info(id: String) = ComponentName.unflattenFromString(id)!!.let { InputMethodInfo(it.packageName, it.className, id, null) }
        shadowOf(app.getSystemService(InputMethodManager::class.java)).setEnabledInputMethodInfoList(listOf(info(USUAL), info(OWN)))
        keyboard(USUAL)
    }

    protected fun keyboard(): String? = Secure.getString(app.contentResolver, Secure.DEFAULT_INPUT_METHOD)
    protected fun keyboard(id: String) = Secure.putString(app.contentResolver, Secure.DEFAULT_INPUT_METHOD, id)

    /** Además de pasar el tiempo, contesta a cada gesto como Android, en el hilo que lo pidió. */
    override fun pass(ms: Long) = repeat((ms / 10).toInt().coerceAtLeast(1)) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(10))
        Thread.sleep(3)
        val listener = core.remoteInputListener ?: return@repeat
        val inputThread = listener.javaClass.getDeclaredField("handler").apply { isAccessible = true }.get(listener) as Handler
        val gestures = InputService.current.value?.let { shadowOf(it).gesturesDispatched }.orEmpty()
        while (answered < gestures.size) gestures[answered++].let { gesture -> inputThread.post { gesture.callback().onCompleted(gesture.description()) } }
    }

    /** Android enlaza el servicio; [switches] y los botones del sistema quedan anotados. */
    protected fun enableAccessibility(): InputService {
        val service = Robolectric.buildService(InputService::class.java).create().get()
        shadowOf(service).setCanDispatchGestures(true)
        val type = Class.forName("android.accessibilityservice.IAccessibilityServiceConnection")
        val connection = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(type)) { _, method, args ->
            if (method.name == "switchToInputMethod") switchTo(args[0] as String) else if (method.returnType == Boolean::class.java) true else null
        }
        val client = Class.forName("android.view.accessibility.AccessibilityInteractionClient")
        val add = client.methods.first { it.name == "addConnection" }
        if (add.parameterCount == 3) add.invoke(null, 7, connection, false) else add.invoke(null, 7, connection)
        AccessibilityService::class.java.getDeclaredField("mConnectionId").apply { isAccessible = true }.setInt(service, 7)
        InputService::class.java.getDeclaredMethod("onServiceConnected").apply { isAccessible = true }.invoke(service)
        return service
    }

    /** Lo que hace Android al cambiar de teclado: lo arranca y, un momento después, le da el campo. */
    private fun switchTo(id: String): Boolean {
        switches += id
        keyboard(id)
        Handler(Looper.getMainLooper()).postDelayed({
            ime?.onDestroy()
            ime = if (id != OWN) null else Robolectric.buildService(RemoteIme::class.java).create().get().also { own ->
                val info = EditorInfo()
                val bridge = object : InputConnectionWrapper(field.onCreateInputConnection(info), false) {
                    // Entre procesos Android entrega la tecla a la ventana; aquí, directamente al campo.
                    override fun sendKeyEvent(event: KeyEvent) = field.dispatchKeyEvent(event).let { true }
                }
                InputMethodService::class.java.declaredMethods.first { it.name == "doStartInput" }.apply { isAccessible = true }
                    .invoke(own, bridge as InputConnection, info, false)
            }
        }, 120)
        return true
    }

    protected fun input(vararg events: RemoteInput) {
        core.remoteInputListener!!.onInput(events.toList())
        pass(60)
    }

    protected fun tap(x: Int = 100, y: Int = 100) {
        input(RemoteInput.Touch(0, TouchPhase.DOWN, x, y))
        input(RemoteInput.Touch(0, TouchPhase.UP, x, y))
        pass(200)
    }

    protected fun keys(vararg codes: Int) {
        for (code in codes) core.remoteInputListener!!.onInput(listOf(RemoteInput.Key(code, true)))
        for (code in codes.reversed()) core.remoteInputListener!!.onInput(listOf(RemoteInput.Key(code, false)))
        pass(80)
    }

    protected companion object {
        const val USUAL = "com.google.latin/.LatinIME"
        val OWN: String get() = RemoteIme.id(RuntimeEnvironment.getApplication())
        const val BACKSPACE = 0x0E
        const val ENTER = 0x1C
        const val CTRL = 0x1D
        const val SHIFT = 0x2A
        const val LEFT = 0xE04B
        const val DOWN = 0xE050
        const val A = 0x1E
        const val C = 0x2E
        const val V = 0x2F
        const val X = 0x2D
        const val ESC = 0x01
    }
}

/** En Android 11 y 12 se escribe con un teclado propio, que ocupa el sitio del de siempre. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class ControlEnVivo : ControlBench() {
    @Test
    fun tocar_escribir_copiar_y_devolver_el_teclado() {
        val accessibility = enableAccessibility()
        startService()
        watch()
        assertTrue(core.last<CoreCommand.SetPhoneState>()!!.state.let { it.canControl && it.canType })

        // Un toque: el gesto sale en su sitio y se pone el teclado propio.
        tap(32768, 32768)
        val gestures = shadowOf(accessibility).gesturesDispatched
        val spot = RectF().also { PathMeasure().apply { gestures[0].description().getStroke(0).path.computeBounds(it, true) } }
        assertEquals(field.rootView.width / 2f, spot.left, 2f)
        assertEquals(listOf(OWN), switches)
        assertEquals("PC de la sala está manejando este celular", shadowOf(service.get()).lastForegroundNotification.title)

        input(RemoteInput.Text("Señor ñandú, ¿cómo está? 🙂"))
        assertEquals("Señor ñandú, ¿cómo está? 🙂", field.text.toString())
        repeat(2) { keys(BACKSPACE) }
        assertEquals("el emoji se borra entero", "Señor ñandú, ¿cómo está?", field.text.toString())
        repeat(3) { keys(SHIFT, LEFT) }
        input(RemoteInput.Text("n?"))
        assertEquals("Señor ñandú, ¿cómo esn?", field.text.toString())
        keys(CTRL, A)
        keys(CTRL, C)
        pass(100)
        assertEquals(CoreCommand.Clipboard("pc", "Señor ñandú, ¿cómo esn?"), core.last<CoreCommand.Clipboard>())
        keys(CTRL, X)
        assertEquals("", field.text.toString())
        keys(CTRL, V)
        assertEquals("Señor ñandú, ¿cómo esn?", field.text.toString())
        keys(ENTER)
        assertEquals(EditorInfo.IME_ACTION_SEND, phone.submitted)

        input(RemoteInput.Button(MouseButton.RIGHT, true, 0, 0), RemoteInput.Button(MouseButton.RIGHT, false, 0, 0))
        input(RemoteInput.Button(MouseButton.MIDDLE, true, 0, 0))
        input(RemoteInput.Global(GlobalAction.RECENTS))
        keys(ESC)
        assertEquals(
            listOf(GLOBAL_ACTION_BACK, GLOBAL_ACTION_HOME, GLOBAL_ACTION_RECENTS, GLOBAL_ACTION_BACK),
            shadowOf(accessibility).globalActionsPerformed.toList(),
        )

        // El PC deja de mirar: vuelve el teclado de siempre y ya no se puede tocar.
        arrive(CoreEvent.StopView("pc", StreamKind.PHONE_SCREEN))
        until("que vuelva el teclado") { keyboard() == USUAL }
        val before = shadowOf(accessibility).gesturesDispatched.size
        tap()
        assertEquals(before, shadowOf(accessibility).gesturesDispatched.size)
    }

    @Test
    fun escribir_nada_mas_empezar_no_pierde_letras() {
        enableAccessibility()
        startService()
        watch()
        for (letter in "hola") core.remoteInputListener!!.onInput(listOf(RemoteInput.Text(letter.toString())))
        until("que se escriba") { field.text.toString() == "hola" }
    }

    @Test
    fun quien_tiene_el_celular_recupera_su_teclado() {
        enableAccessibility()
        startService()
        watch()
        tap()
        assertEquals(OWN, keyboard())
        ime!!.onCreateInputView().findViewById<View>(R.id.teclado_salir).performClick()
        pass(300)
        assertEquals(USUAL, keyboard())
        tap()
        assertEquals("un toque del PC no se lo vuelve a quitar", USUAL, keyboard())
        input(RemoteInput.Text("sí"))
        until("que se escriba") { field.text.toString() == "sí" }
        assertEquals(OWN, keyboard())
        service.destroy()
        pass(300)
        assertEquals("al cerrar el servicio también se devuelve", USUAL, keyboard())
        startService()
    }

    @Test
    fun un_teclado_que_quedo_puesto_se_devuelve_al_arrancar() {
        enableAccessibility()
        app.getSharedPreferences("teclado", 0).edit().putString("anterior", USUAL).commit()
        keyboard(OWN)
        startService()
        assertEquals(USUAL, keyboard())
    }

    @Test
    fun un_corte_de_red_suelta_lo_pulsado() {
        val accessibility = enableAccessibility()
        startService()
        watch()
        input(RemoteInput.Touch(0, TouchPhase.DOWN, 100, 100))
        assertTrue(shadowOf(accessibility).gesturesDispatched.last().description().getStroke(0).willContinue())
        arrive(CoreEvent.Interrupted("pc"))
        assertFalse(shadowOf(accessibility).gesturesDispatched.last().description().getStroke(0).willContinue())
    }

    /** El usuario apaga la accesibilidad en los ajustes mientras el PC maneja el celular. */
    @Test
    fun si_quitan_la_accesibilidad_el_pc_se_entera_y_nada_falla() {
        val accessibility = enableAccessibility()
        startService()
        watch()
        input(RemoteInput.Touch(0, TouchPhase.DOWN, 100, 100))
        accessibility.onUnbind(null)
        accessibility.onDestroy()
        pass(100)
        assertFalse(core.last<CoreCommand.SetPhoneState>()!!.state.canControl)
        input(RemoteInput.Touch(0, TouchPhase.UP, 100, 100), RemoteInput.Text("a"), RemoteInput.Global(GlobalAction.HOME))
        // Al volver a activarla se sigue manejando con el servicio nuevo.
        val again = enableAccessibility()
        pass(100)
        assertTrue(core.last<CoreCommand.SetPhoneState>()!!.state.canControl)
        tap()
        assertTrue(shadowOf(again).gesturesDispatched.isNotEmpty())
    }
}

private var destination: InputConnection? = null

/** Robolectric rechaza el atributo nulo que la documentación de Android permite. */
@Implements(className = "com.android.internal.inputmethod.RemoteAccessibilityInputConnection", isInAndroidSdk = false)
class FakeTextBridge {
    @Implementation
    fun commitText(text: CharSequence, cursor: Int, attribute: TextAttribute?) {
        destination!!.commitText(text, cursor)
    }
}

/** Desde Android 13 escribe la accesibilidad, sin tocar el teclado del usuario. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(
    application = ServiceApp::class, sdk = [36], qualifiers = "es-w393dp-h895dp-440dpi",
    shadows = [FakeDisplayInfo::class, FakeTextBridge::class],
)
class ControlNuevoEnVivo : ControlBench() {
    /** El puente auténtico de Android hacia un campo auténtico. */
    private fun connectEditor(accessibility: InputService) {
        val info = EditorInfo()
        val real = field.onCreateInputConnection(info)!!
        destination = real
        val type = Class.forName("com.android.internal.inputmethod.IRemoteAccessibilityInputConnection")
        val bridge = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(type)) { _, method, args ->
            when (method.name) {
                "commitText" -> real.commitText(args[1] as CharSequence, args[2] as Int)
                "sendKeyEvent" -> field.dispatchKeyEvent(args[1] as KeyEvent)
                "performContextMenuAction" -> real.performContextMenuAction(args[1] as Int)
                "performEditorAction" -> real.performEditorAction(args[1] as Int)
                "getSurroundingText" -> {
                    @Suppress("UNCHECKED_CAST")
                    (args[4] as CompletableFuture<Any?>).complete(real.getSurroundingText(args[1] as Int, args[2] as Int, args[3] as Int))
                }
            }
            null
        }
        val constructor = Class.forName("com.android.internal.inputmethod.RemoteAccessibilityInputConnection")
            .declaredConstructors.first { it.parameterTypes.firstOrNull() == type }.apply { isAccessible = true }
        val args = constructor.parameterTypes.map {
            if (it == type) bridge else if (it == Int::class.java) 0 else it.getDeclaredConstructor().newInstance()
        }
        // Android lo crea al enlazar el servicio si su declaración pide el editor; ver input_service.xml.
        val method = accessibility.onCreateInputMethod()
        AccessibilityService::class.java.getDeclaredField("mInputMethod").apply { isAccessible = true }.set(accessibility, method)
        method.javaClass.declaredMethods.first { it.name == "startInput" && it.parameterCount == 2 }.apply { isAccessible = true }
            .invoke(method, constructor.newInstance(*args.toTypedArray()), info)
    }

    @Test
    fun se_escribe_por_la_accesibilidad() {
        val accessibility = enableAccessibility()
        startService()
        watch()
        input(RemoteInput.Text("sin campo no pasa nada"))
        keys(DOWN)
        keys(ENTER)
        assertEquals(listOf(GLOBAL_ACTION_DPAD_DOWN, GLOBAL_ACTION_DPAD_CENTER), shadowOf(accessibility).globalActionsPerformed.toList())
        connectEditor(accessibility)
        input(RemoteInput.Text("Señor ñandú 🙂"))
        repeat(2) { keys(BACKSPACE) }
        assertEquals("Señor ñandú", field.text.toString())
        repeat(5) { keys(SHIFT, LEFT) }
        keys(CTRL, C)
        pass(100)
        assertEquals(CoreCommand.Clipboard("pc", "ñandú"), core.last<CoreCommand.Clipboard>())
        input(RemoteInput.Text("avestruz"))
        assertEquals("Señor avestruz", field.text.toString())
        keys(ENTER)
        assertEquals(EditorInfo.IME_ACTION_SEND, phone.submitted)
        arrive(CoreEvent.TypeText("pc", "a".repeat(3_999) + "🙂fin"))
        pass(200)
        assertEquals("Señor avestruz" + "a".repeat(3_999) + "🙂fin", field.text.toString())
        assertEquals("no se cambia el teclado del usuario", emptyList<String>(), switches)
    }

    @Test
    fun el_teclado_de_la_pantalla_se_aparta_solo_mientras_se_escribe_desde_el_pc() {
        fun later(seconds: Long) {
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(seconds))
            pass(60)
        }
        val keyboard = enableAccessibility().softKeyboardController
        startService()
        watch()
        val showModes = ArrayList<Int>()
        keyboard.addOnShowModeChangedListener { _, mode -> showModes += mode }
        tap()
        assertEquals("solo con el ratón, quizá lo quiere pulsar", emptyList<Int>(), showModes)
        input(RemoteInput.Text("ho"))
        input(RemoteInput.Text("la"))
        until("que se aparte") { showModes.isNotEmpty() }
        assertEquals(listOf(SHOW_MODE_HIDDEN), showModes)
        repeat(3) {
            later(15)
            tap()
        }
        assertEquals("con el ratón también se está usando", listOf(SHOW_MODE_HIDDEN), showModes)
        later(21)
        assertEquals("nadie toca el PC", listOf(SHOW_MODE_HIDDEN, SHOW_MODE_AUTO), showModes)
        keys(BACKSPACE)
        until("que se aparte otra vez") { showModes.size == 3 }
        assertEquals(listOf(SHOW_MODE_HIDDEN, SHOW_MODE_AUTO, SHOW_MODE_HIDDEN), showModes)
        arrive(CoreEvent.StopView("pc", StreamKind.PHONE_SCREEN))
        pass(200)
        assertEquals("al terminar vuelve enseguida", SHOW_MODE_AUTO, showModes.last())
        val done = showModes.size
        later(60)
        assertEquals(done, showModes.size)
    }
}
