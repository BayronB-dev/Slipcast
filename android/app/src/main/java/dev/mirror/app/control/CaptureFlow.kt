package dev.mirror.app.control

import dev.mirror.app.core.Codec
import dev.mirror.app.core.Quality
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.ViewRequest
import kotlin.math.min
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/**
 * Cuándo se captura, a qué tamaño y qué hacer si algo falla. No conoce Android: lo que sí lo
 * conoce está detrás de [Stage]. [scope] debe ir en un solo hilo.
 */
internal class CaptureFlow<S : Any>(private val scope: CoroutineScope, private val stage: Stage<S>, size: Pair<Int, Int>) {
    interface Stage<S> {
        /** Consigue la proyección, preguntando si hace falta. Falso si no se puede. */
        suspend fun hold(): Boolean

        /** Volver a pedirla obligaría a tocar el celular: mejor no soltarla nunca. */
        val keepsAsking: Boolean
        fun limits(codec: Codec): EncoderLimits?

        /** Arranca el codificador, o lo cambia de tamaño, y devuelve dónde dibujar. */
        fun encode(peer: String, plan: CapturePlan, codec: Codec): S?

        /** Dibuja la pantalla ahí; con null, deja de dibujar sin soltar la proyección. */
        fun draw(surface: S?, plan: CapturePlan? = null)
        fun stopEncoding()
        fun release()

        /** Se acabó, y no porque lo pidiera quien miraba. */
        fun ended(peer: String, reason: StreamEndReason)
    }

    /** Cada petición es distinta de la anterior aunque pida lo mismo. */
    private class Wanted(val peer: String, val view: ViewRequest)

    private val wanted = MutableStateFlow<Wanted?>(null)
    private val screen = MutableStateFlow(size)
    private var holding = false
    private var encoding = false
    private var expiry: Job? = null

    /** Fallos recientes del codificador. */
    private var failures = 0
    private var forgiveness: Job? = null

    private val shown = MutableStateFlow<String?>(null)

    /** Quién quiere ver este celular, aunque aún no haya imagen. */
    val viewer: StateFlow<String?> = wanted.map { it?.peer }.stateIn(scope, SharingStarted.Eagerly, null)

    /** Quién lo está viendo ya. */
    val showing: StateFlow<String?> = shown.asStateFlow()

    private val loop = scope.launch {
        combine(wanted, screen, ::Pair).collectLatest { (wanted, size) -> if (wanted == null) rest() else show(wanted, size) }
    }

    /** Repetirlo empieza de nuevo: el PC pudo reconectar y necesita saber otra vez cómo es la imagen. */
    fun start(peer: String, view: ViewRequest) = launch {
        failures = 0
        val previous = wanted.value
        wanted.value = Wanted(peer, view)
        if (previous != null && previous.peer != peer) stage.ended(previous.peer, StreamEndReason.STOPPED_LOCALLY)
    }

    /** Con [peer], solo si es quien está mirando. */
    fun stop(peer: String? = null) = launch {
        if (peer == null || wanted.value?.peer == peer) wanted.value = null
    }

    fun cut() = launch { wanted.value?.let { end(it, StreamEndReason.STOPPED_LOCALLY) } }

    fun resized(width: Int, height: Int) {
        screen.value = width to height
    }

    /** El codificador falló: otra vez, y con menos tamaño y menos cuadros a la segunda. */
    fun failed() = launch {
        val old = wanted.value ?: return@launch
        failures++
        forgiveness?.cancel()
        forgiveness = launch {
            delay(FORGIVE_MS)
            failures = 0
        }
        wanted.value = Wanted(old.peer, old.view)
    }

    /** Hay proyección sin haberla pedido desde aquí. */
    fun gained() = launch {
        holding = true
        if (wanted.value == null) expireLater()
    }

    /** Android la quitó: la cortaron desde el sistema o empezó a capturar otra app. */
    fun lost() = launch {
        holding = false
        expiry?.cancel()
        stopEncoding()
        wanted.value?.let { end(it, StreamEndReason.STOPPED_LOCALLY) }
    }

    /** Para todo, incluso a mitad de una pregunta. */
    suspend fun finish() {
        loop.cancelAndJoin()
        rest()
        expiry?.cancel()
    }

    private suspend fun show(wanted: Wanted, size: Pair<Int, Int>) {
        expiry?.cancel()
        val codec = wanted.view.codecs.firstOrNull { stage.limits(it) != null }
        val limits = codec?.let(stage::limits)
        // La calidad sola no basta: el visor ya suele pedir menos tamaño del que ella permite.
        val view = if (failures < 2) wanted.view else wanted.view.run {
            copy(quality = Quality.SPEED, maxFps = min(maxFps, 60), maxWidth = maxWidth * 3 / 4, maxHeight = maxHeight * 3 / 4)
        }
        // Si falló, sin pasar de lo que promete y sin apurarlo: otro códec en marcha pudo dejarlo sin margen.
        val plan = limits?.let { CapturePlan.choose(size.first, size.second, view, it, strict = failures > 0) }
            ?.let { if (failures > 0) it.copy(speed = it.fps) else it }
        if (plan == null || failures > MAX_FAILURES) return end(wanted, StreamEndReason.FAILED)
        // Un respiro tras un fallo, por si otra app tiene ocupado el codificador.
        delay(300L * failures)
        holding = stage.hold()
        if (!holding) return end(wanted, StreamEndReason.PERMISSION_MISSING)

        // Desde aquí no se cede el turno: o cambia todo o no cambia nada.
        stage.draw(null)
        val surface = stage.encode(wanted.peer, plan, codec) ?: run {
            failed()
            return
        }
        encoding = true
        stage.draw(surface, plan)
        shown.value = wanted.peer
    }

    private fun end(which: Wanted, reason: StreamEndReason) {
        // Si entretanto se pidió otra cosa, esto ya no le importa a nadie.
        if (wanted.compareAndSet(which, null)) stage.ended(which.peer, reason)
    }

    private fun rest() {
        shown.value = null
        if (holding) stage.draw(null)
        stopEncoding()
        expireLater()
    }

    private fun stopEncoding() {
        if (encoding) stage.stopEncoding()
        encoding = false
    }

    /** Se conserva un rato por si vuelven; después se suelta y desaparece el icono de pantalla compartida. */
    private fun expireLater() {
        expiry?.cancel()
        if (!holding || stage.keepsAsking) return
        expiry = scope.launch {
            delay(KEEP_MS)
            holding = false
            stage.release()
        }
    }

    private fun launch(block: suspend CoroutineScope.() -> Unit) = scope.launch(block = block)

    companion object {
        const val KEEP_MS = 5 * 60_000L
        private const val FORGIVE_MS = 60_000L
        private const val MAX_FAILURES = 3
    }
}
