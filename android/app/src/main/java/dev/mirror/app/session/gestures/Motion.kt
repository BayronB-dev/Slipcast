package dev.mirror.app.session.gestures

import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.pow

/**
 * Cuánto avanza el cursor por cada dp del dedo. Despacio, menos que el dedo, para acertar en
 * un píxel; deprisa, varias veces más, para cruzar la pantalla de un gesto.
 */
internal class PointerAcceleration {
    private var speed = 0f
    private var lastMs = 0L

    fun start(t: Long) {
        speed = 0f
        lastMs = t
    }

    /** [distance] en dp recorridos desde la muestra anterior. */
    fun gain(distance: Float, t: Long): Float {
        val dt = (t - lastMs).toFloat()
        if (dt > 0) {
            // Suavizar la velocidad evita que el ruido del panel se convierta en tirones.
            speed += (distance * 1000 / dt - speed) * (1 - exp(-dt / SMOOTHING_MS))
            lastMs = t
        }
        return curve(speed)
    }

    companion object {
        private const val SMOOTHING_MS = 25f
        private const val SLOW = 0.55f
        private const val FAST = 4.3f

        /** Velocidad, en dp/s, a la que la ganancia queda a medio camino. */
        private const val MIDDLE = 600f
        private const val SHAPE = 1.4f

        fun curve(speed: Float): Float {
            val s = (speed / MIDDLE).pow(SHAPE)
            return SLOW + (FAST - SLOW) * s / (1 + s)
        }
    }
}

/** Velocidad de los dedos en el momento de levantarlos. */
internal class VelocityTracker {
    private class Sample(val t: Long, val x: Float, val y: Float)

    private val samples = ArrayDeque<Sample>()
    private var x = 0f
    private var y = 0f

    fun start(t: Long) {
        samples.clear()
        x = 0f
        y = 0f
        samples += Sample(t, x, y)
    }

    fun add(dx: Float, dy: Float, t: Long) {
        x += dx
        y += dy
        samples += Sample(t, x, y)
        while (samples.size > 2 && t - samples.first().t > WINDOW_MS) samples.removeFirst()
    }

    /** En dp/s. Cero si los dedos ya estaban quietos: quien frena no quiere inercia. */
    fun at(t: Long): Pair<Float, Float> {
        val first = samples.firstOrNull() ?: return 0f to 0f
        val last = samples.last()
        val dt = last.t - first.t
        if (dt <= 0 || t - last.t > STILL_MS) return 0f to 0f
        return (last.x - first.x) * 1000 / dt to (last.y - first.y) * 1000 / dt
    }

    private companion object {
        const val WINDOW_MS = 90L
        const val STILL_MS = 45L
    }
}

/** El desplazamiento sigue solo y se frena poco a poco. */
internal class Coasting {
    private var vx = 0f
    private var vy = 0f
    private var lastMs = 0L
    var active = false
        private set

    /** Todavía se nota que se mueve. */
    val visible get() = active && hypot(vx, vy) > VISIBLE

    /** Devuelve si hay impulso suficiente. Velocidades en dp/s. */
    fun start(velocity: Pair<Float, Float>, t: Long): Boolean {
        val (x, y) = velocity
        val speed = hypot(x, y)
        active = speed >= MIN_START
        val limit = if (speed > MAX_START) MAX_START / speed else 1f
        vx = x * limit
        vy = y * limit
        lastMs = t
        return active
    }

    /** Lo recorrido desde la última vez. */
    fun step(t: Long): Pair<Float, Float> {
        // La hora de un cuadro puede ser algo anterior a la del último toque.
        if (t <= lastMs) return 0f to 0f
        val dt = (t - lastMs).toFloat()
        lastMs = t
        val rest = exp(-dt / FRICTION_MS)
        val distance = FRICTION_MS / 1000 * (1 - rest)
        val moved = vx * distance to vy * distance
        vx *= rest
        vy *= rest
        if (hypot(vx, vy) < MIN_SPEED) active = false
        return moved
    }

    fun stop() {
        active = false
    }

    private companion object {
        const val FRICTION_MS = 325f
        const val MIN_START = 120f
        const val MAX_START = 6000f
        const val MIN_SPEED = 15f
        const val VISIBLE = 80f
    }
}
