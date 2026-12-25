package dev.mirror.app.control

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityService.GestureResultCallback
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.graphics.Path
import android.os.Handler
import android.os.SystemClock
import android.util.Log
import dev.mirror.app.core.LOG_TAG

/** Entrega a Android los segmentos de [GestureEngine]. Todo ocurre en el hilo de [handler]. */
internal class GestureInjector(
    private val service: AccessibilityService,
    private val handler: Handler,
    screen: GestureEngine.Screen,
) {
    val engine = GestureEngine(screen)

    /** Los trazos que Android dejó abiertos: el segmento siguiente tiene que continuarlos. */
    private var open = emptyMap<Int, StrokeDescription>()
    private var sent: GestureDescription? = null

    private val advance = Runnable(::pump)
    private val forget = Runnable {
        Log.w(LOG_TAG, "Android no contestó a un gesto")
        sent?.let { finished(it, false) }
    }
    private val results = object : GestureResultCallback() {
        override fun onCompleted(gesture: GestureDescription) = finished(gesture, true)
        override fun onCancelled(gesture: GestureDescription) = finished(gesture, false)
    }

    /** Llamar después de cada cambio en [engine]. */
    fun pump() {
        handler.removeCallbacks(advance)
        val strokes = engine.next(SystemClock.uptimeMillis())
        if (strokes != null) send(strokes) else engine.wakeAt?.let { handler.postAtTime(advance, it) }
    }

    fun close() {
        handler.removeCallbacks(advance)
        handler.removeCallbacks(forget)
        sent = null
    }

    private fun send(strokes: List<Stroke>) {
        val builder = GestureDescription.Builder()
        val next = HashMap<Int, StrokeDescription>()
        for (stroke in strokes) {
            val path = Path()
            path.moveTo(stroke.fromX.toFloat(), stroke.fromY.toFloat())
            if (stroke.toX != stroke.fromX || stroke.toY != stroke.fromY) path.lineTo(stroke.toX.toFloat(), stroke.toY.toFloat())
            val previous = if (stroke.continues) open[stroke.finger] else null
            val description = previous?.continueStroke(path, stroke.start, stroke.duration, stroke.willContinue)
                ?: StrokeDescription(path, stroke.start, stroke.duration, stroke.willContinue)
            builder.addStroke(description)
            if (stroke.willContinue) next[stroke.finger] = description
        }
        open = next
        val gesture = builder.build()
        sent = gesture
        val accepted = try {
            service.dispatchGesture(gesture, results, handler)
        } catch (e: RuntimeException) {
            Log.w(LOG_TAG, "no se pudo enviar el gesto", e)
            false
        }
        if (accepted) {
            handler.postDelayed(forget, strokes.maxOf { it.start + it.duration } + ANSWER_MS)
        } else {
            handler.post { finished(gesture, false) }
        }
    }

    private fun finished(gesture: GestureDescription, ok: Boolean) {
        // Respuesta tardía a un gesto que ya se dio por perdido.
        if (gesture !== sent) return
        sent = null
        handler.removeCallbacks(forget)
        engine.finished(ok, SystemClock.uptimeMillis())
        pump()
    }

    private companion object {
        const val ANSWER_MS = 1_500L
    }
}
