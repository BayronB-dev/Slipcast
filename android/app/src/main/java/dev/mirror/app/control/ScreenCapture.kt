package dev.mirror.app.control

import android.app.KeyguardManager
import android.content.Context
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.Display
import android.view.Surface
import androidx.activity.result.ActivityResult
import androidx.core.content.edit
import dev.mirror.app.core.Codec
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.service.Permissions
import java.util.concurrent.Executors
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * La pantalla de este celular hacia el PC; cuándo y cómo lo decide [flow].
 *
 * Cada permiso de Android sirve para una proyección, y cada proyección, para una sola pantalla
 * virtual. Por eso se conservan entre sesiones, en pausa y sin superficie, y al girar se cambia de
 * tamaño la misma. El codificador es del núcleo: aquí solo se dibuja en su superficie.
 */
internal class ScreenCapture(private val context: Context, private val core: MirrorCore, private val host: Host) :
    CaptureFlow.Stage<Surface> {
    /** Se llama desde el hilo de la captura. */
    interface Host {
        /** Android exige que el servicio declare la captura antes de usarla y mientras dure. */
        fun projecting(active: Boolean)

        /** Android no dejó abrir la pregunta desde segundo plano: hay que pedir que la toquen. */
        fun askOnScreen(show: Boolean)

        /** Ya no se ve, y no porque lo pidiera el PC. */
        fun ended(peer: String, reason: StreamEndReason)
    }

    private class Held(val projection: MediaProjection, val display: VirtualDisplay, val callback: MediaProjection.Callback)

    // Un solo hilo propio: arrancar el codificador puede tardar y no debe frenar a nadie.
    private val thread = Executors.newSingleThreadExecutor { Thread(it, "mirror-captura") }
    private val scope = CoroutineScope(SupervisorJob() + thread.asCoroutineDispatcher())
    private val main = Handler(Looper.getMainLooper())
    private val displays = context.getSystemService(DisplayManager::class.java)
    private val manager = context.getSystemService(MediaProjectionManager::class.java)
    private val memory = context.getSharedPreferences("captura", Context.MODE_PRIVATE)

    @Volatile private var held: Held? = null

    /** La misma sirve para el sonido. Se puede leer desde cualquier hilo. */
    val projection: MediaProjection? get() = held?.projection

    /** Dónde se dibuja ahora; null en pausa. */
    private var canvas: Surface? = null

    /** La pregunta en curso. Vive aparte de quien la espera: al girar con ella abierta no se repite. */
    private var question: Deferred<Boolean>? = null
    private var opened = CompletableDeferred<Unit>()
    private var answered = CompletableDeferred<Boolean>()
    private val ready = MutableStateFlow(false)

    /** Hay una proyección lista: se puede ver sin que Android pregunte. */
    val prepared: StateFlow<Boolean> = ready.asStateFlow()

    val flow = CaptureFlow(scope, this, screenSize(displays))

    private val rotation = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(id: Int) = Unit
        override fun onDisplayRemoved(id: Int) = Unit
        override fun onDisplayChanged(id: Int) {
            if (id == Display.DEFAULT_DISPLAY) screenSize(displays).let { (width, height) -> flow.resized(width, height) }
        }
    }

    init {
        displays.registerDisplayListener(rotation, main)
        // Sin esperar turno: no debe perderse la respuesta de Android.
        scope.launch(start = CoroutineStart.UNDISPATCHED) { ProjectionActivity.answers.collect(::heard) }
        core.captureRefreshListener = { scope.launch { redraw() } }
    }

    /**
     * Pide la proyección por adelantado en los celulares donde ya se vio que, con la pantalla
     * bloqueada, Android no la da.
     */
    fun prepare() {
        if (!anticipates || !Permissions.captureAllowed(context)) return
        scope.launch { hold() }
    }

    fun close() {
        displays.unregisterDisplayListener(rotation)
        core.captureRefreshListener = null
        scope.launch {
            flow.finish()
            release()
            scope.cancel()
            thread.shutdown()
        }
    }

    // --- Lo que pide CaptureFlow, siempre en el hilo de la captura ---

    override val keepsAsking: Boolean get() = anticipates || !Permissions.captureAllowed(context)

    override suspend fun hold(): Boolean {
        if (held != null) return true
        val pending = question?.takeIf { it.isActive } ?: scope.async { ask() }.also { question = it }
        return pending.await()
    }

    override fun limits(codec: Codec): EncoderLimits? = CodecLimits.of(codec)

    override fun encode(peer: String, plan: CapturePlan, codec: Codec): Surface? {
        Log.i(LOG_TAG, "captura a ${plan.width}x${plan.height} y ${plan.fps} cuadros, a ritmo de ${plan.speed}, $codec")
        return core.startCapture(peer, plan.width, plan.height, plan.fps, plan.speed, codec)
    }

    override fun draw(surface: Surface?, plan: CapturePlan?) {
        val display = held?.display ?: return
        if (plan != null) display.resize(plan.width, plan.height, density())
        display.surface = surface
        canvas = surface
    }

    /**
     * Con la pantalla quieta Android no entrega nada: quitar y poner la superficie lo obliga. Entre
     * las dos órdenes hay que esperar, porque las que caen en un mismo cuadro se anulan.
     */
    private suspend fun redraw() {
        val display = held?.display ?: return
        val surface = canvas ?: return
        display.surface = null
        delay(REDRAW_MS)
        if (held?.display === display && canvas === surface) display.surface = surface
    }

    override fun stopEncoding() = core.stopCapture()

    override fun release() {
        val old = held ?: return
        forget()
        old.projection.unregisterCallback(old.callback)
        old.display.release()
        old.projection.stop()
        host.projecting(false)
    }

    override fun ended(peer: String, reason: StreamEndReason) = host.ended(peer, reason)

    // --- Conseguir la proyección ---

    private suspend fun ask(): Boolean {
        val allowed = Permissions.captureAllowed(context)
        opened = CompletableDeferred()
        answered = CompletableDeferred()
        try {
            context.startActivity(ProjectionActivity.intent(context))
            // Android no avisa cuando impide abrirla desde segundo plano: solo se nota en que no se abre.
            if (withTimeoutOrNull(OPEN_MS) { opened.await() } == null) host.askOnScreen(true)
            val given = withTimeoutOrNull(if (allowed) SILENT_MS else ASK_MS) { answered.await() } == true
            if (!given && allowed) anticipateNextTime()
            return given
        } finally {
            host.askOnScreen(false)
        }
    }

    private val anticipates get() = memory.getBoolean(ANTICIPATE, false)

    private fun anticipateNextTime() {
        // Si un Xiaomi no dejó abrir la ventana, no es que Android no la dé con la pantalla bloqueada: aprenderlo tendría
        // la pantalla compartida para siempre sin motivo.
        if (InputService.current.value == null || !Permissions.state.value.windows) return
        val locked = context.getSystemService(KeyguardManager::class.java).isKeyguardLocked
        if (locked) memory.edit { putBoolean(ANTICIPATE, true) }
    }

    private fun heard(event: ProjectionActivity.Event) {
        when (event) {
            ProjectionActivity.Event.Opened -> opened.complete(Unit)
            is ProjectionActivity.Event.Answered -> {
                if (held == null) held = event.result?.let(::project)
                ready.value = held != null
                answered.complete(held != null)
                if (held != null) flow.gained()
            }
        }
    }

    private fun project(result: ActivityResult): Held? {
        host.projecting(true)
        val projection = attempt { manager.getMediaProjection(result.resultCode, checkNotNull(result.data)) }
        val held = projection?.let { attempt { mirror(it) } }
        if (held == null) {
            projection?.stop()
            host.projecting(false)
        }
        return held
    }

    private fun mirror(projection: MediaProjection): Held? {
        val callback = object : MediaProjection.Callback() {
            override fun onStop() = lost(this)
        }
        projection.registerCallback(callback, main)
        // La pantalla virtual se crea ya, en pausa: el permiso caduca a los pocos minutos sin usarse.
        val (width, height) = screenSize(displays)
        val display = projection.createVirtualDisplay(
            "Slipcast", width, height, density(), DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, null, null, null,
        )
        return display?.let { Held(projection, it, callback) }
    }

    private fun <T> attempt(block: () -> T?): T? = try {
        block()
    } catch (e: RuntimeException) {
        Log.w(LOG_TAG, "Android no dio la captura", e)
        null
    }

    private fun lost(callback: MediaProjection.Callback) {
        scope.launch {
            val old = held?.takeIf { it.callback === callback } ?: return@launch
            forget()
            old.display.release()
            host.projecting(false)
            flow.lost()
        }
    }

    private fun forget() {
        held = null
        canvas = null
        ready.value = false
    }

    private fun density() = context.resources.configuration.densityDpi

    companion object {
        private const val ANTICIPATE = "anticipar"
        private const val REDRAW_MS = 50L
        private const val OPEN_MS = 1_500L
        private const val SILENT_MS = 6_000L
        private const val ASK_MS = 45_000L

        /** La pantalla entera, tal como está girada ahora. */
        @Suppress("DEPRECATION") // El reemplazo mide la ventana, y un servicio no tiene.
        fun screenSize(displays: DisplayManager): Pair<Int, Int> {
            val size = Point()
            displays.getDisplay(Display.DEFAULT_DISPLAY)?.getRealSize(size)
            return size.x to size.y
        }
    }
}
