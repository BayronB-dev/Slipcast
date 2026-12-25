package dev.mirror.app.control

import android.content.Context
import android.hardware.display.DisplayManager
import android.media.AudioManager
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.view.Display
import android.view.ViewConfiguration
import dev.mirror.app.core.GlobalAction
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.RemoteInput
import dev.mirror.app.core.RemoteInputListener
import dev.mirror.app.core.TouchPhase

/**
 * Aplica en este celular lo que se hace desde el PC, en el mismo orden en que llega. Los toques
 * van en un hilo propio con prioridad de pantalla; lo escrito, en el principal.
 */
internal class RemoteControl(
    private val context: Context,
    private val keyboard: RemoteKeyboard,
    private val waker: ScreenWaker,
    private val listener: Listener,
) : RemoteInputListener {
    /** Se llama desde el hilo principal. */
    interface Listener {
        /** El PC tocó o escribió algo por primera vez desde que mira. */
        fun onControlled()
        fun onWakeAsked()
    }

    private val thread = HandlerThread("mirror-entrada", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)
    private val main = Handler(Looper.getMainLooper())
    private val displays = context.getSystemService(DisplayManager::class.java)
    private val audio = context.getSystemService(AudioManager::class.java)

    private val waiting = ArrayDeque<RemoteInput>()
    private val keys = KeyTranslator()
    private var service: InputService? = null
    private var injector: GestureInjector? = null
    private var size = ScreenCapture.screenSize(displays)
    private var used = false

    /** Cuándo llegó lo último del PC, y si por él está apartado el teclado de la pantalla. */
    private var lastInput = 0L
    private var folded = false

    @Volatile private var enabled = false

    private val resume = Runnable { drain() }
    private val rest = Runnable { unfoldIfIdle() }
    private val repeat = Runnable {
        keys.repeat(SystemClock.uptimeMillis())?.let(::type)
        scheduleRepeat()
    }
    private val rotation = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(id: Int) = Unit
        override fun onDisplayRemoved(id: Int) = Unit
        override fun onDisplayChanged(id: Int) {
            if (id == Display.DEFAULT_DISPLAY) resized()
        }
    }

    init {
        displays.registerDisplayListener(rotation, handler)
    }

    /** Mientras no esté permitido, todo lo que llega se ignora. */
    fun enable(on: Boolean) {
        if (enabled == on) return
        enabled = on
        handler.post {
            used = false
            folded = false
            handler.removeCallbacks(rest)
        }
        if (!on) {
            releaseAll()
            main.post(keyboard::end)
        }
    }

    /** Se cortó la red o dejó de mirar: nada debe quedar pulsado ni ejecutarse después. */
    fun releaseAll() {
        handler.post {
            waiting.clear()
            release()
        }
    }

    fun close() {
        enable(false)
        displays.unregisterDisplayListener(rotation)
        thread.quitSafely()
    }

    override fun onInput(events: List<RemoteInput>) {
        if (enabled) handler.post {
            lastInput = SystemClock.uptimeMillis()
            waiting += events
            drain()
        }
    }

    override fun onTouchMove(packed: IntArray) {
        if (enabled) handler.post {
            lastInput = SystemClock.uptimeMillis()
            val gestures = gestures() ?: return@post
            for (i in 0..packed.size - 3 step 3) gestures.engine.move(packed[i], x(packed[i + 1]), y(packed[i + 2]))
            gestures.pump()
        }
    }

    private fun drain() {
        handler.removeCallbacks(resume)
        while (true) {
            val event = waiting.firstOrNull() ?: return
            // Lo escrito espera a que la app reaccione al toque anterior, que quizá eligió el campo.
            // Solo se nota cuando todo llega de golpe tras un tirón de la red.
            if (event is RemoteInput.Text || event is RemoteInput.Key) {
                val now = SystemClock.uptimeMillis()
                val at = gestures()?.engine.let { if (it == null) now else it.settledAt(now) ?: (now + 10) }
                if (at > now) {
                    handler.postAtTime(resume, at)
                    return
                }
            }
            waiting.removeFirst()
            apply(event)
        }
    }

    private fun apply(event: RemoteInput) {
        if (!enabled) return
        if (!used && event != RemoteInput.ReleaseAll && InputService.current.value != null) {
            used = true
            main.post(keyboard::begin)
            main.post(listener::onControlled)
        }
        when (event) {
            is RemoteInput.Touch -> touch(event.id, event.phase, event.x, event.y)
            is RemoteInput.Button -> button(event)
            is RemoteInput.Wheel -> gestures()?.run {
                engine.scroll(event.dx / 120f, event.dy / 120f)
                pump()
            }
            is RemoteInput.Key -> key(event)
            is RemoteInput.Text -> {
                fold()
                main.post { keyboard.type(event.text) }
            }
            is RemoteInput.Global -> global(event.action)
            RemoteInput.ReleaseAll -> release()
        }
    }

    private fun touch(finger: Int, phase: TouchPhase, x: Int, y: Int) {
        val gestures = gestures() ?: return
        when (phase) {
            TouchPhase.DOWN -> if (waker.screenOn) gestures.engine.down(finger, x(x), y(y)) else main.post(listener::onWakeAsked)
            TouchPhase.UP -> gestures.engine.up(finger, x(x), y(y))
            // Android cancela el gesto entero, no un solo dedo.
            TouchPhase.CANCEL -> gestures.engine.cancelAll()
        }
        gestures.pump()
    }

    private fun button(event: RemoteInput.Button) {
        when (event.button) {
            MouseButton.LEFT -> touch(MOUSE, if (event.down) TouchPhase.DOWN else TouchPhase.UP, event.x, event.y)
            MouseButton.RIGHT, MouseButton.BACK -> if (event.down) global(GlobalAction.BACK)
            MouseButton.MIDDLE -> if (event.down) global(GlobalAction.HOME)
            MouseButton.FORWARD -> if (event.down) global(GlobalAction.RECENTS)
        }
    }

    private fun key(event: RemoteInput.Key) {
        if (event.down) {
            fold()
            keys.press(event.code, SystemClock.uptimeMillis())?.let(::type)
        } else {
            keys.release(event.code)
        }
        scheduleRepeat()
    }

    private fun type(action: KeyAction) {
        if (action == KeyAction.Back) global(GlobalAction.BACK) else main.post { keyboard.press(action) }
    }

    /** Con el teclado del PC en las manos, el de la pantalla sobra. */
    private fun fold() {
        if (folded) return
        folded = true
        // Aquí ya pudo terminar la sesión: apartado sin nadie que lo devuelva, el celular quedaría sin teclado.
        main.post { if (enabled) keyboard.fold(true) }
        handler.postDelayed(rest, IDLE_MS)
    }

    /** Si el PC lleva un rato quieto, quizá alguien tiene el celular en la mano. */
    private fun unfoldIfIdle() {
        val left = lastInput + IDLE_MS - SystemClock.uptimeMillis()
        if (left > 0) {
            handler.postDelayed(rest, left)
            return
        }
        folded = false
        main.post { keyboard.fold(false) }
    }

    private fun scheduleRepeat() {
        handler.removeCallbacks(repeat)
        keys.wakeAt?.let { handler.postAtTime(repeat, it) }
    }

    private fun global(action: GlobalAction) {
        when (action) {
            GlobalAction.WAKE_SCREEN -> main.post(listener::onWakeAsked)
            // El de multimedia: el del timbre exigiría permiso para cambiar «No molestar».
            GlobalAction.VOLUME_UP -> volume(AudioManager.ADJUST_RAISE)
            GlobalAction.VOLUME_DOWN -> volume(AudioManager.ADJUST_LOWER)
            else -> InputService.current.value?.perform(action)
        }
    }

    private fun volume(direction: Int) =
        audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI)

    private fun release() {
        keys.releaseAll()
        scheduleRepeat()
        gestures()?.run {
            engine.cancelAll()
            pump()
        }
    }

    /** Android puede reiniciar la accesibilidad: cada instancia del servicio lleva sus propios gestos. */
    private fun gestures(): GestureInjector? {
        val current = InputService.current.value
        if (current !== service) {
            injector?.close()
            service = current
            injector = current?.let { GestureInjector(it, handler, screen()) }
        }
        return injector
    }

    private fun resized() {
        val now = ScreenCapture.screenSize(displays)
        if (now == size) return
        size = now
        injector?.run {
            engine.resize(screen())
            pump()
        }
    }

    private fun screen() = GestureEngine.Screen(
        size.first, size.second, context.resources.displayMetrics.density,
        ViewConfiguration.get(context).scaledTouchSlop,
    )

    // De 0 a 65535 sobre la imagen, que ocupa la pantalla entera.
    private fun x(value: Int) = (value.coerceIn(0, 65535) * (size.first - 1) + 32767) / 65535
    private fun y(value: Int) = (value.coerceIn(0, 65535) * (size.second - 1) + 32767) / 65535

    private companion object {
        /** El botón izquierdo como un dedo más; los del PC van de 0 a 255. */
        const val MOUSE = 256
        const val IDLE_MS = 20_000L
    }
}
