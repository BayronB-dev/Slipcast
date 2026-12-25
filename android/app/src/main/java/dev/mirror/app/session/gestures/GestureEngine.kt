package dev.mirror.app.session.gestures

import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.PointerMode
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max

/**
 * Interpreta los dedos. No sabe nada de Android: recibe posiciones en dp y tiempos en ms, y
 * entrega a [emit] lo que significan.
 *
 * El resultado depende de cuándo ocurrió cada toque y no de cuándo se atiende: cada método
 * resuelve antes lo que venció entretanto.
 */
class GestureEngine(private val longPressMs: Long = 500, private val emit: (GestureAction) -> Unit) {
    var mode = PointerMode.TRACKPAD
        set(value) {
            if (field != value) cancel()
            field = value
        }

    /** Ajuste del usuario: multiplica la velocidad del cursor. */
    var speed = 1f

    private enum class Phase {
        IDLE,

        /** Un dedo que todavía puede ser toque, pulsación larga o movimiento. */
        TOUCH,
        MOVE,

        /** Se cumplió la pulsación larga; falta ver si arrastra. */
        ARMED,
        DRAG,

        /** Dos dedos que aún no se sabe qué quieren. */
        PAIR,
        TRIPLE,
        SCROLL,
        PINCH,

        /** El gesto terminó, pero quedan dedos apoyados. */
        SPENT,
    }

    private class Finger(val id: Int, var x: Float, var y: Float) {
        /** Desde dónde se mide si se movió. */
        var fromX = x
        var fromY = y

        /** Última posición ya atendida. */
        var lastX = x
        var lastY = y
        val travel get() = hypot(x - fromX, y - fromY)

        fun restart() {
            fromX = lastX
            fromY = lastY
        }

        fun settle() {
            lastX = x
            lastY = y
        }
    }

    private val fingers = ArrayList<Finger>(5)
    private val acceleration = PointerAcceleration()
    private val velocity = VelocityTracker()
    private val inertia = Coasting()
    private var phase = Phase.IDLE
    private var lastMs = 0L

    /** Cuándo y dónde se apoyó el primer dedo. */
    private var startedAt = 0L
    private var aimX = 0f
    private var aimY = 0f

    /** Dónde y desde cuándo está quieto el dedo que aún no se decide. */
    private var restX = 0f
    private var restY = 0f
    private var restingSince = 0L

    /** Máximo de dedos a la vez en este gesto. */
    private var peak = 0

    /** Si todos se levantan ya, fue un toque. */
    private var tappable = false

    /** Este toque sigue de cerca a otro: puede ser el segundo de un doble clic. */
    private var repeated = false
    private var tapAt = LONG_AGO
    private var tapX = 0f
    private var tapY = 0f

    private var dragX = 0f
    private var dragY = 0f

    private var scrolling = false
    private var scrollX = true
    private var scrollY = true
    private var scrollers = 0
    private var spentAt = 0L
    private var pushed = 0f to 0f

    /** Cuándo hay que llamar a [advance] aunque nadie mueva un dedo; [NEVER] si no hace falta. */
    val wakeAt: Long
        get() = if (phase == Phase.TOUCH && tappable) startedAt + longPressMs else NEVER

    val touched get() = fingers.isNotEmpty()

    /** Queda inercia: llamar a [advance] en cada cuadro. */
    val coasting get() = inertia.active

    fun down(id: Int, x: Float, y: Float, t: Long) {
        advance(t)
        lastMs = t
        fingers += Finger(id, x, y)
        if (fingers.size == 1) {
            // Un toque que frena la inercia solo quería frenarla.
            tappable = !inertia.visible
            stopScroll()
            phase = Phase.TOUCH
            startedAt = t
            aimX = x
            aimY = y
            rest(x, y, t)
            peak = 1
            val near = if (mode == PointerMode.DIRECT) SAME_TARGET else SAME_PLACE
            repeated = t - tapAt <= SECOND_TAP_MS && hypot(x - tapX, y - tapY) <= near
            return
        }
        peak = max(peak, fingers.size)
        when (phase) {
            Phase.TOUCH -> gather(Phase.PAIR)
            Phase.MOVE, Phase.ARMED, Phase.SPENT -> {
                tappable = false
                stopScroll()
                gather(if (fingers.size == 2) Phase.PAIR else Phase.SPENT)
            }
            Phase.PAIR -> gather(Phase.TRIPLE)
            Phase.TRIPLE -> {
                tappable = false
                spend(t)
            }
            // Un dedo de más no cambia lo que ya está en marcha.
            Phase.DRAG, Phase.SCROLL, Phase.PINCH, Phase.IDLE -> Unit
        }
    }

    /** Nueva posición de un dedo apoyado. Al terminar con todos, llamar a [moved]. */
    fun place(id: Int, x: Float, y: Float) {
        val finger = fingers.find { it.id == id } ?: return
        finger.x = x
        finger.y = y
    }

    fun moved(t: Long) {
        if (fingers.isEmpty()) return
        advance(t)
        val first = fingers[0]
        when (phase) {
            Phase.TOUCH -> {
                val slack = if (mode == PointerMode.DIRECT) DIRECT_SLACK else tapSlack(t - startedAt)
                if (first.travel > slack) leaveTouch(first, slack, t)
                if (hypot(first.x - restX, first.y - restY) > CREEP) rest(first.x, first.y, t)
            }
            Phase.MOVE -> steer(first.x - first.lastX, first.y - first.lastY, t)
            Phase.ARMED -> if (first.travel > STILL) startDrag(first, STILL, t)
            Phase.DRAG -> drag(first.x - first.lastX, first.y - first.lastY, t)
            Phase.PAIR -> decide(t)
            Phase.SCROLL -> scroll(t)
            Phase.PINCH -> pinch()
            Phase.TRIPLE -> if (fingers.any { it.travel > DIRECT_SLACK }) tappable = false
            Phase.SPENT -> resume(first, t)
            Phase.IDLE -> Unit
        }
        fingers.forEach { it.settle() }
        lastMs = t
    }

    fun up(id: Int, t: Long) {
        advance(t)
        val index = fingers.indexOfFirst { it.id == id }
        if (index < 0) return
        fingers.removeAt(index)
        val last = fingers.isEmpty()
        when (phase) {
            Phase.TOUCH -> if (tappable) tap(t)
            Phase.ARMED -> if (mode == PointerMode.DIRECT) secondary()
            Phase.DRAG -> if (last) emit(GestureAction.DragEnd) else return
            Phase.SCROLL -> if (index < scrollers) {
                pushed = velocity.at(t)
                spend(t)
            }
            Phase.PAIR, Phase.TRIPLE, Phase.PINCH -> spend(t)
            Phase.MOVE, Phase.SPENT, Phase.IDLE -> Unit
        }
        if (!last) return
        if (phase == Phase.SPENT && tappable && t - startedAt <= MULTI_TAP_MS) multiTap()
        phase = Phase.IDLE
        // Los dedos nunca se levantan a la vez: se espera un momento al último.
        if (scrolling && !(t - spentAt <= TOGETHER_MS && inertia.start(pushed, t))) stopScroll()
    }

    /** Olvida los dedos y suelta lo que estuviera en marcha. */
    fun cancel() {
        if (phase == Phase.DRAG) emit(GestureAction.DragEnd)
        stopScroll()
        fingers.clear()
        phase = Phase.IDLE
        tapAt = LONG_AGO
    }

    /** Resuelve lo que depende solo del tiempo. */
    fun advance(t: Long) {
        if (t >= wakeAt) longPress(wakeAt)
        if (inertia.active) {
            val (dx, dy) = inertia.step(t)
            if (dx != 0f || dy != 0f) emit(GestureAction.Scroll(dx, dy))
            if (!inertia.active) stopScroll()
        }
    }

    // --- Un dedo ---

    private fun rest(x: Float, y: Float, t: Long) {
        restX = x
        restY = y
        restingSince = t
    }

    private fun longPress(t: Long) {
        val finger = fingers[0]
        finger.restart()
        val trackpad = mode == PointerMode.TRACKPAD
        if (trackpad && !repeated && t - restingSince < RESTING_MS) {
            // Lleva todo el rato moviéndose, muy despacio: quiere afinar, no arrastrar.
            tappable = false
            phase = Phase.MOVE
            acceleration.start(t)
            return
        }
        emit(GestureAction.Buzz)
        // Tras un toque se aprieta ya, para poder mantener pulsado algo sin moverse. Si no, se
        // espera a que arrastre: un dedo que solo descansaba no debe pulsar nada.
        if (trackpad && repeated) startDrag(finger, 0f, t) else phase = Phase.ARMED
    }

    private fun leaveTouch(finger: Finger, slack: Float, t: Long) {
        tappable = false
        when {
            mode == PointerMode.DIRECT -> {
                emit(GestureAction.MoveTo(aimX, aimY))
                beyond(finger, slack) { dx, dy -> startScroll(dx, dy, 1, t) }
            }
            repeated -> {
                emit(GestureAction.Buzz)
                startDrag(finger, slack, t)
            }
            else -> {
                phase = Phase.MOVE
                acceleration.start(lastMs)
                beyond(finger, slack) { dx, dy -> steer(dx, dy, t) }
            }
        }
    }

    private fun steer(dx: Float, dy: Float, t: Long) {
        val gain = speed * acceleration.gain(hypot(dx, dy), t)
        if (dx != 0f || dy != 0f) emit(GestureAction.MoveBy(dx * gain, dy * gain))
    }

    private fun startDrag(finger: Finger, slack: Float, t: Long) {
        phase = Phase.DRAG
        tapAt = LONG_AGO
        acceleration.start(lastMs)
        dragX = aimX
        dragY = aimY
        if (mode == PointerMode.DIRECT) emit(GestureAction.MoveTo(aimX, aimY))
        emit(GestureAction.DragStart)
        beyond(finger, slack) { dx, dy -> drag(dx, dy, t) }
    }

    /** Si el dedo que arrastra se levanta, sigue otro desde donde esté: nada se suelta ni salta. */
    private fun drag(dx: Float, dy: Float, t: Long) {
        if (mode == PointerMode.TRACKPAD) return steer(dx, dy, t)
        dragX += dx
        dragY += dy
        if (dx != 0f || dy != 0f) emit(GestureAction.MoveTo(dragX, dragY))
    }

    /** Lo recorrido de más al decidirse: así arranca sin retraso y sin salto. */
    private inline fun beyond(finger: Finger, slack: Float, use: (Float, Float) -> Unit) {
        val travel = finger.travel
        if (travel <= slack) return
        val part = 1 - slack / travel
        use((finger.x - finger.fromX) * part, (finger.y - finger.fromY) * part)
    }

    private fun tap(t: Long) {
        if (mode == PointerMode.TRACKPAD || !repeated) {
            tapX = aimX
            tapY = aimY
        }
        // Windows solo ve un doble clic si los dos caen casi en el mismo punto.
        if (mode == PointerMode.DIRECT) emit(GestureAction.MoveTo(tapX, tapY))
        emit(GestureAction.Click(MouseButton.LEFT))
        tapAt = t
    }

    private fun secondary() {
        if (mode == PointerMode.DIRECT) emit(GestureAction.MoveTo(aimX, aimY))
        emit(GestureAction.Click(MouseButton.RIGHT))
    }

    // --- Varios dedos ---

    private fun multiTap() = when (peak) {
        2 -> {
            emit(GestureAction.Buzz)
            secondary()
        }
        3 -> emit(GestureAction.ToggleKeyboard)
        else -> Unit
    }

    private fun gather(next: Phase) {
        phase = next
        fingers.forEach { it.restart() }
    }

    private fun spend(t: Long) {
        gather(Phase.SPENT)
        spentAt = t
    }

    private fun decide(t: Long) {
        val (a, b) = fingers
        val dx = (a.x - a.fromX + b.x - b.fromX) / 2
        val dy = (a.y - a.fromY + b.y - b.fromY) / 2
        val shift = hypot(dx, dy)
        val stretch = abs(hypot(a.x - b.x, a.y - b.y) - hypot(a.fromX - b.fromX, a.fromY - b.fromY))
        if (shift > SCROLL_START || stretch > DIRECT_SLACK) tappable = false
        when {
            // Aquí un dedo ya desplaza el contenido: dos mueven siempre la vista.
            mode == PointerMode.DIRECT -> if (max(shift, stretch) > DIRECT_SLACK) phase = Phase.PINCH
            shift > SCROLL_START && shift > 2 * stretch -> startScroll(dx, dy, 2, t)
            max(shift, stretch) > PINCH_START -> phase = Phase.PINCH
        }
    }

    private fun startScroll(dx: Float, dy: Float, fingers: Int, t: Long) {
        phase = Phase.SCROLL
        scrollers = fingers
        // Bajar por una página no debe moverla también de lado.
        scrollX = abs(dx) * 2 > abs(dy)
        scrollY = abs(dy) * 2 > abs(dx)
        velocity.start(lastMs)
    }

    private fun scroll(t: Long) {
        var dx = 0f
        var dy = 0f
        for (i in 0 until scrollers) {
            if (scrollX) dx += (fingers[i].x - fingers[i].lastX) / scrollers
            if (scrollY) dy += (fingers[i].y - fingers[i].lastY) / scrollers
        }
        velocity.add(dx, dy, t)
        if (dx == 0f && dy == 0f) return
        scrolling = true
        emit(GestureAction.Scroll(dx, dy))
    }

    private fun stopScroll() {
        inertia.stop()
        if (scrolling) emit(GestureAction.ScrollEnd)
        scrolling = false
    }

    private fun pinch() {
        val (a, b) = fingers
        val before = max(hypot(a.lastX - b.lastX, a.lastY - b.lastY), MIN_SPAN)
        val after = max(hypot(a.x - b.x, a.y - b.y), MIN_SPAN)
        val x = (a.lastX + b.lastX) / 2
        val y = (a.lastY + b.lastY) / 2
        val dx = (a.x + b.x) / 2 - x
        val dy = (a.y + b.y) / 2 - y
        if (after != before || dx != 0f || dy != 0f) emit(GestureAction.Zoom(after / before, x, y, dx, dy))
    }

    /** Un dedo que se quedó tras un gesto de dos vuelve a mover el cursor si se nota que quiere. */
    private fun resume(finger: Finger, t: Long) {
        if (finger.travel > DIRECT_SLACK) tappable = false
        val wants = finger.travel > RESUME && t - spentAt >= TOGETHER_MS
        if (mode == PointerMode.DIRECT || fingers.size != 1 || !wants) return
        stopScroll()
        phase = Phase.MOVE
        acceleration.start(lastMs)
    }

    companion object {
        const val NEVER = Long.MAX_VALUE
        private const val LONG_AGO = Long.MIN_VALUE / 2

        private const val SECOND_TAP_MS = 300L

        /** Varios dedos tardan más en apoyarse y levantarse que uno. */
        private const val MULTI_TAP_MS = 400L
        private const val TOGETHER_MS = 120L

        /** Lo que se mueve un dedo que se cree quieto. */
        private const val STILL = 4f
        private const val CREEP = 1.5f
        private const val RESTING_MS = 300L
        private const val DIRECT_SLACK = 8f
        private const val SCROLL_START = 6f
        private const val PINCH_START = 24f
        private const val RESUME = 12f
        private const val MIN_SPAN = 20f

        /** Dos toques seguidos en el panel, o sobre el mismo objetivo en toque directo. */
        private const val SAME_PLACE = 48f
        private const val SAME_TARGET = 20f

        /**
         * Cuánto puede moverse un toque sin dejar de serlo. Uno breve rueda más al apoyarse;
         * uno lento que se mueve ya quiere llevar el cursor.
         */
        private fun tapSlack(elapsed: Long): Float {
            val slow = ((elapsed - 100f) / 150f).coerceIn(0f, 1f)
            return 10f - (10f - STILL) * slow
        }
    }
}
