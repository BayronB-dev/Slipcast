package dev.mirror.app.control

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.sign

/** Un trozo del recorrido de un dedo. Los tiempos cuentan desde el comienzo del segmento. */
internal data class Stroke(
    val finger: Int,
    val fromX: Int,
    val fromY: Int,
    val toX: Int,
    val toY: Int,
    val start: Long,
    val duration: Long,
    /** Sigue donde quedó el segmento anterior, con el dedo todavía apoyado. */
    val continues: Boolean,
    val willContinue: Boolean,
)

/**
 * Convierte los toques del PC en segmentos para `AccessibilityService.dispatchGesture`.
 *
 * Android impone las reglas: hay que esperar la respuesta de cada segmento para no acumular
 * retraso, incluir en todos cada dedo apoyado desde el píxel exacto donde quedó y no empezar
 * un dedo nuevo en el instante 0 de una continuación. Si alguien toca la pantalla, el gesto
 * se cancela: lo que seguía pulsado se da por perdido y la siguiente pulsación empieza de cero.
 *
 * No conoce Android ni el tiempo: quien la usa pide [next] tras cada cambio, tras cada
 * respuesta y en [wakeAt]. Todo en píxeles y milisegundos, desde un solo hilo.
 */
internal class GestureEngine(private var screen: Screen) {
    /** [slop]: lo que Android deja mover un dedo antes de considerarlo un desplazamiento. */
    class Screen(val width: Int, val height: Int, val density: Float, val slop: Int)

    /** Un dedo que Android ya tiene por apoyado. Su orden en la lista es el que Android conoce. */
    private class Finger(val id: Int, var x: Int, var y: Int, val downAt: Long) {
        val startX = x
        val startY = y
        var targetX = x
        var targetY = y

        /** 0 si todavía no se ha movido. */
        var movedAt = 0L
        var dragged = false
        val moves get() = targetX != x || targetY != y
    }

    private class Change(val id: Int, val down: Boolean, val x: Int, val y: Int) {
        /** Hasta dónde se movió antes de que Android supiera que estaba apoyado. */
        var laterX = x
        var laterY = y
    }

    private val fingers = ArrayList<Finger>()
    private val changes = ArrayDeque<Change>()
    private val pressed = HashSet<Int>()

    /** Pulsaciones desde la última vez que no había ningún dedo apoyado. */
    private var pressedInGesture = 0
    private var inFlight = false
    private var aborting = false

    /** Lo que abrió el gesto en vuelo, por si Android no llega ni a empezarlo. */
    private var opened = emptyList<Change>()
    private var retries = 0
    private var notBefore = 0L
    private var lastUpAt = 0L
    private var lastUpWasTap = false

    private var pointerX = screen.width / 2
    private var pointerY = screen.height / 2

    /** Lo que le falta recorrer al dedo de la rueda. */
    private var scrollX = 0f
    private var scrollY = 0f
    private var scrollingX = false
    private var scrollingY = false

    /** Cuándo volver a llamar a [next] aunque no pase nada más. */
    var wakeAt: Long? = null
        private set

    fun down(finger: Int, x: Int, y: Int) {
        if (finger in pressed) release(finger)
        point(x, y)
        if (pressed.isEmpty()) pressedInGesture = 0
        if (++pressedInGesture > MAX_FINGERS) return
        pressed += finger
        changes += Change(finger, true, x, y)
        scrollX = 0f
        scrollY = 0f
    }

    /** Con el dedo sin apoyar solo dice dónde está el ratón: ahí actuará la rueda. */
    fun move(finger: Int, x: Int, y: Int) {
        point(x, y)
        if (finger !in pressed) return
        val pending = changes.lastOrNull { it.id == finger && it.down }
        if (pending != null) {
            pending.laterX = x
            pending.laterY = y
        } else {
            fingers.find { it.id == finger }?.let {
                it.targetX = x
                it.targetY = y
            }
        }
    }

    fun up(finger: Int, x: Int, y: Int) {
        point(x, y)
        if (pressed.remove(finger)) changes += Change(finger, false, x, y)
    }

    /** Se perdió la suelta de una pulsación anterior: soltarla donde estaba, sin arrastrar nada. */
    private fun release(finger: Int) {
        val pending = changes.lastOrNull { it.id == finger && it.down }
        val held = fingers.find { it.id == finger }
        when {
            pending != null -> up(finger, pending.laterX, pending.laterY)
            held != null -> up(finger, held.targetX, held.targetY)
        }
    }

    /** En muescas; positivo hacia arriba y hacia la derecha, como la rueda. */
    fun scroll(dx: Float, dy: Float) {
        if (pressed.isNotEmpty()) return
        val notch = NOTCH_DP * screen.density
        scrollX = (scrollX - dx * notch).coerceIn(-screen.width.toFloat(), screen.width.toFloat())
        scrollY = (scrollY + dy * notch).coerceIn(-screen.height.toFloat(), screen.height.toFloat())
    }

    /** Suelta todo sin que cuente como pulsación. */
    fun cancelAll() {
        changes.clear()
        pressed.clear()
        opened = emptyList()
        scrollX = 0f
        scrollY = 0f
        aborting = fingers.isNotEmpty()
    }

    fun resize(screen: Screen) {
        cancelAll()
        this.screen = screen
        point(pointerX, pointerY)
    }

    /** Cuándo habrá reaccionado la app al último toque; null si aún queda alguno por entregar. */
    fun settledAt(now: Long): Long? =
        if (aborting || changes.isNotEmpty()) null else max(now, lastUpAt + SETTLE_MS)

    /** El segmento que toca enviar ahora, o null si no hay nada o si aún falta una respuesta. */
    fun next(now: Long): List<Stroke>? {
        wakeAt = null
        if (inFlight) return null
        val strokes = if (aborting) abort() else advance(now)
        inFlight = strokes != null
        return strokes
    }

    /** Android terminó el segmento, o lo canceló. */
    fun finished(ok: Boolean, now: Long) {
        inFlight = false
        val lost = opened
        opened = emptyList()
        if (ok) {
            if (lost.isNotEmpty()) retries = 0
            return
        }
        for (change in lost) fingers.find { it.id == change.id }?.let {
            change.laterX = it.targetX
            change.laterY = it.targetY
        }
        fingers.clear()
        aborting = false
        scrollX = 0f
        scrollY = 0f
        if (lost.isNotEmpty() && retries < MAX_RETRIES) {
            // No llegó a empezar: repetirlo no duplica nada y evita perder un clic.
            retries++
            notBefore = now + RETRY_MS
            lost.asReversed().forEach(changes::addFirst)
        } else {
            retries = 0
        }
        pressed.clear()
        for (change in changes) if (change.down) pressed += change.id else pressed -= change.id
    }

    private fun advance(now: Long): List<Stroke>? {
        // Sueltas de dedos que Android ya canceló.
        while (changes.firstOrNull()?.let { !it.down && fingers.none { f -> f.id == it.id } } == true) changes.removeFirst()
        val change = changes.firstOrNull()
        return when {
            fingers.firstOrNull()?.id == WHEEL -> roll(now)
            change == null -> if (fingers.isEmpty()) startRolling(now) else drag(now)
            change.down -> press(now)
            else -> lift(now)
        }
    }

    private fun drag(now: Long): List<Stroke>? =
        if (fingers.none { it.moves }) null else fingers.map { follow(it, now, MOVE_MS) }

    private fun press(now: Long): List<Stroke>? {
        if (now < notBefore) {
            wakeAt = notBefore
            return drag(now)
        }
        val first = fingers.isEmpty()
        val start = when {
            !first -> 1L
            // Dos toques más juntos que esto no cuentan como doble toque.
            lastUpWasTap -> max(0L, lastUpAt + DOUBLE_TAP_MS - now)
            else -> 0L
        }
        val strokes = fingers.mapTo(ArrayList()) { follow(it, now, MOVE_MS) }
        val fresh = ArrayList<Change>()
        while (true) {
            val change = changes.firstOrNull() ?: break
            if (!change.down || fingers.any { it.id == change.id }) break
            fresh += changes.removeFirst()
            fingers += Finger(change.id, change.x, change.y, now + start).apply {
                targetX = change.laterX
                targetY = change.laterY
            }
            strokes += Stroke(change.id, change.x, change.y, change.x, change.y, start, 1, continues = false, willContinue = true)
        }
        if (first) opened = fresh
        return strokes
    }

    private fun lift(now: Long): List<Stroke> {
        val leaving = HashSet<Int>()
        var duration = MOVE_MS
        while (true) {
            val change = changes.firstOrNull() ?: break
            val finger = fingers.find { it.id == change.id }
            if (change.down || finger == null || !leaving.add(change.id)) break
            changes.removeFirst()
            finger.targetX = change.x
            finger.targetY = change.y
            settle(finger, now)
            duration = max(duration, finger.downAt + MIN_PRESS_MS - now)
        }
        val strokes = fingers.map { follow(it, now, duration, willContinue = it.id !in leaving) }
        lastUpAt = now + duration
        lastUpWasTap = fingers.size == 1 && !fingers[0].dragged
        fingers.removeAll { it.id in leaving }
        return strokes
    }

    /**
     * Android 11 y 12 calculan el impulso al soltar con los últimos movimientos, sin mirar cuánto
     * hace de ellos. Un dedo real parado tiembla y eso lo frena; aquí hay que imitarlo.
     */
    private fun settle(finger: Finger, now: Long) {
        val stopped = finger.movedAt != 0L && now - finger.movedAt >= STOPPED_MS
        if (stopped && !finger.moves) finger.targetX += if (finger.x + 1 < screen.width) 1 else -1
    }

    private fun follow(finger: Finger, now: Long, duration: Long, willContinue: Boolean = true): Stroke {
        val stroke = Stroke(
            finger.id, finger.x, finger.y, finger.targetX, finger.targetY, 0, duration, continues = true, willContinue,
        )
        if (finger.moves) {
            finger.movedAt = now + duration
            finger.x = finger.targetX
            finger.y = finger.targetY
            finger.dragged = finger.dragged ||
                abs(finger.x - finger.startX) > screen.slop || abs(finger.y - finger.startY) > screen.slop
        }
        return stroke
    }

    /** Seguir un gesto desde otro punto es la única forma de que Android lo cancele sin soltarlo. */
    private fun abort(): List<Stroke>? {
        aborting = false
        val finger = fingers.firstOrNull() ?: return null
        val x = if (finger.x > 0) finger.x - 1 else 1
        return listOf(Stroke(finger.id, x, finger.y, x, finger.y, 0, 1, continues = true, willContinue = false))
    }

    // --- Rueda: un dedo propio que hace deslizamientos cortos donde está el ratón ---

    private val left get() = (EDGE_DP * screen.density).toInt()
    private val right get() = max(left, screen.width - left)
    private val top get() = left
    private val bottom get() = max(top, screen.height - (BOTTOM_DP * screen.density).toInt())
    private val maxPull get() = (MAX_PULL_DP * screen.density).toInt()

    private fun startRolling(now: Long): List<Stroke>? {
        if (abs(scrollX) < 1 && abs(scrollY) < 1) return null
        val x = room(pointerX, scrollX, left, right)
        val y = room(pointerY, scrollY, top, bottom)
        fingers += Finger(WHEEL, x, y, now)
        scrollingX = false
        scrollingY = false
        return listOf(Stroke(WHEEL, x, y, x, y, 0, 1, continues = false, willContinue = true))
    }

    /** El punto más cercano al ratón desde el que cabe el recorrido sin tocar los bordes del sistema. */
    private fun room(pointer: Int, scroll: Float, low: Int, high: Int): Int {
        val needed = (screen.slop + abs(scroll)).toInt().coerceAtMost(maxPull)
        val from = if (scroll < 0) (low + needed).coerceAtMost(high) else low
        val to = if (scroll > 0) (high - needed).coerceAtLeast(from) else high
        return pointer.coerceIn(from, to)
    }

    private fun roll(now: Long): List<Stroke>? {
        val finger = fingers[0]
        if (changes.isEmpty()) {
            // Tirar mucho hacia abajo en una lista que ya está arriba la recargaría.
            val lowest = minOf(bottom, finger.startY + maxPull)
            val dx = travel(finger.x, scrollX, scrollingX, left, right)
            val dy = travel(finger.y, scrollY, scrollingY, top, lowest)
            if (dx != 0 || dy != 0) {
                scrollX -= if (scrollingX || dx == 0) dx else dx - sign(scrollX).toInt() * screen.slop
                scrollY -= if (scrollingY || dy == 0) dy else dy - sign(scrollY).toInt() * screen.slop
                scrollingX = scrollingX || dx != 0
                scrollingY = scrollingY || dy != 0
                finger.targetX += dx
                finger.targetY += dy
                // Repartir un salto grande en unos milisegundos lo hace fluido.
                val duration = (max(abs(dx), abs(dy)) / screen.density / DP_PER_MS).toLong().coerceIn(MOVE_MS, MAX_ROLL_MS)
                return listOf(follow(finger, now, duration))
            }
        }
        // Soltar sin haber movido sería un clic: hay uno esperando o aquí no cabe el deslizamiento.
        if (finger.movedAt == 0L) return abort()
        val restAt = finger.movedAt + STOPPED_MS
        if (now < restAt) {
            wakeAt = restAt
            return null
        }
        settle(finger, now)
        fingers.clear()
        return listOf(follow(finger, now, MOVE_MS, willContinue = false))
    }

    private fun travel(at: Int, scroll: Float, scrolling: Boolean, low: Int, high: Int): Int {
        val step = scroll.toInt()
        if (step == 0) return 0
        val wanted = if (scrolling) step else step + sign(scroll).toInt() * screen.slop
        val moved = (at + wanted).coerceIn(low, max(low, high)) - at
        // Menos que esto Android lo tomaría por un clic.
        return if (!scrolling && abs(moved) <= screen.slop) 0 else moved
    }

    private fun point(x: Int, y: Int) {
        pointerX = x.coerceIn(0, max(0, screen.width - 1))
        pointerY = y.coerceIn(0, max(0, screen.height - 1))
    }

    companion object {
        /** Identificador del dedo de la rueda; los del PC van de 0 a 255. */
        const val WHEEL = -1

        /** Lo que avanza el contenido con una muesca. */
        const val NOTCH_DP = 80f

        /** Los que Android distingue en un gesto; no reutiliza ninguno hasta que se levantan todos. */
        private const val MAX_FINGERS = 10
        private const val MOVE_MS = 1L
        private const val MIN_PRESS_MS = 20L
        private const val DOUBLE_TAP_MS = 45L
        private const val STOPPED_MS = 41L
        private const val SETTLE_MS = 100L
        private const val RETRY_MS = 50L
        private const val MAX_RETRIES = 2
        private const val EDGE_DP = 48f
        private const val BOTTOM_DP = 64f
        private const val MAX_PULL_DP = 120f
        private const val DP_PER_MS = 3f
        private const val MAX_ROLL_MS = 32L
    }
}
