package dev.mirror.app.control

import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Lo que hace Android con los gestos de accesibilidad, reducido a lo que importa aquí:
 * `GestureDescription.MotionEventGenerator` y `MotionEventInjector` de AOSP 12 y 17
 * (Apache-2.0). Rechaza lo mismo que rechaza Android y apunta los eventos que verían las apps.
 */
internal class AndroidGestureModel(private val sampleMs: Long = 8) {
    enum class Action { DOWN, POINTER_DOWN, MOVE, POINTER_UP, UP, CANCEL }

    /** [finger] es quien baja o sube; [at] es dónde está cada dedo apoyado. */
    data class Event(val time: Long, val action: Action, val finger: Int, val at: Map<Int, Pair<Int, Int>>)

    private class Described(val id: Int, val continuedId: Int, val stroke: Stroke) {
        val end = stroke.start + stroke.duration
        fun covers(time: Long) = time in stroke.start..end
        fun at(time: Long): Pair<Int, Int> {
            val f = (time - stroke.start).toFloat() / stroke.duration
            fun mix(a: Int, b: Int) = (a + (b - a) * f).roundToInt()
            return mix(stroke.fromX, stroke.toX) to mix(stroke.fromY, stroke.toY)
        }
    }

    private class Point(val id: Int, val continuedId: Int, val start: Boolean, val end: Boolean, val finger: Int, val at: Pair<Int, Int>)
    private class Last(var id: Int, val finger: Int, var end: Boolean, var at: Pair<Int, Int>)

    val events = ArrayList<Event>()
    /** Por qué se rechazó algo. Un motor correcto no provoca ninguno. */
    val rejections = ArrayList<String>()
    /** Hace fallar los próximos gestos nuevos, como cuando el filtro aún no está puesto. */
    var failFresh = 0

    private var nextId = 0
    private val continuing = HashMap<Int, Int>()
    private val last = ArrayList<Last>()
    /** Identificador de dedo de cada trazo. Android no los libera hasta que se levantan todos. */
    private val known = HashMap<Int, Int>()
    private val scheduled = ArrayDeque<Event>()
    private var open = false

    val busy get() = scheduled.isNotEmpty()
    val nextEventAt get() = scheduled.firstOrNull()?.time
    val touching get() = open

    /** Devuelve falso si Android contestaría «cancelado» enseguida. */
    fun dispatch(strokes: List<Stroke>, now: Long): Boolean {
        check(!busy) { "ya había un segmento en vuelo" }
        require(strokes.isNotEmpty() && strokes.size <= 10) { "trazos: ${strokes.size}" }
        val described = strokes.map { s ->
            require(s.duration > 0 && s.start >= 0) { "tiempos no válidos: $s" }
            require(minOf(s.fromX, s.fromY, s.toX, s.toY) >= 0) { "coordenadas negativas: $s" }
            val continued = if (s.continues) checkNotNull(continuing[s.finger]) { "no hay trazo que seguir: $s" } else -1
            Described(nextId++, continued, s)
        }
        continuing.clear()
        described.filter { it.stroke.willContinue }.forEach { continuing[it.stroke.finger] = it.id }

        val steps = steps(described)
        val first = steps.first().second
        if (first.any { !it.start }) {
            val why = mismatch(first)
            if (why != null) {
                rejections += why
                cancelInjected(now)
                return false
            }
        } else {
            cancelInjected(now)
            if (failFresh > 0) {
                failFresh--
                return false
            }
        }
        for ((time, points) in steps) play(now + time, points)
        if (scheduled.isEmpty()) {
            rejections += "segmento sin eventos: $strokes"
            return false
        }
        return true
    }

    /** Entrega los eventos hasta [now]. Devuelve verdadero cuando sale el último del segmento. */
    fun deliver(now: Long): Boolean {
        var done = false
        while (scheduled.isNotEmpty() && scheduled.first().time <= now) {
            emit(scheduled.removeFirst())
            done = scheduled.isEmpty()
        }
        return done
    }

    /** Alguien toca la pantalla de verdad. Devuelve si había un segmento en vuelo, que se cancela. */
    fun localTouch(now: Long): Boolean {
        val inFlight = busy
        cancelInjected(now)
        return inFlight
    }

    private fun steps(described: List<Described>): List<Pair<Long, List<Point>>> {
        val keys = described.flatMap { listOf(it.stroke.start, it.end) }.sorted()
        val steps = ArrayList<Pair<Long, List<Point>>>()
        var time = 0L
        var next: Long? = keys.first()
        while (next != null) {
            time = if (steps.lastOrNull()?.second.isNullOrEmpty()) next else min(next, time + sampleMs)
            val points = described.filter { it.covers(time) }.map {
                Point(it.id, it.continuedId, it.continuedId < 0 && time == it.stroke.start,
                    !it.stroke.willContinue && time == it.end, it.stroke.finger, it.at(time))
            }
            steps += time to points
            next = keys.firstOrNull { it > time }
        }
        return steps
    }

    private fun mismatch(first: List<Point>): String? {
        if (last.isEmpty()) return "se sigue un gesto que ya no existe"
        for (p in first) if (!p.start) {
            val pointer = known[p.continuedId] ?: return "trazo desconocido"
            val previous = last.find { it.id == p.continuedId } ?: return "trazo que no estaba apoyado"
            if (previous.end || previous.at != p.at) return "no empieza donde acabó: ${previous.at} y ${p.at}"
            known[p.id] = pointer
            previous.id = p.id
        }
        val missing = first.size - last.count { !it.end }
        return if (missing == 0) null else "dedos de más o de menos en el instante 0: $missing"
    }

    private fun play(time: Long, points: List<Point>) {
        var moved = false
        for (p in points) last.find { it.id == p.id }?.let {
            moved = moved || it.at != p.at
            it.at = p.at
            it.end = p.end
        }
        if (moved) schedule(time, Action.MOVE, -1)
        for (p in points) if (p.end) {
            val index = last.indexOfFirst { it.id == p.id }
            check(index >= 0) { "sube un dedo que no estaba" }
            schedule(time, if (last.size == 1) Action.UP else Action.POINTER_UP, p.finger)
            last.removeAt(index)
            if (last.isEmpty()) known.clear()
        }
        for ((i, p) in points.withIndex()) if (p.start) {
            last += Last(p.id, p.finger, p.end, p.at)
            known[p.id] = (0 until MAX_POINTERS).firstOrNull { it !in known.values } ?: MAX_POINTERS
            val pointers = last.map { known.getValue(it.id) }
            check(pointers.size == pointers.toSet().size) { "dos dedos con el mismo identificador" }
            // Android usa el puesto en el segmento como índice del dedo: si no coincide, el evento sale roto.
            check(i == last.lastIndex) { "índice de dedo equivocado: $i de ${last.size}" }
            schedule(time, if (last.size == 1) Action.DOWN else Action.POINTER_DOWN, p.finger)
        }
    }

    private fun schedule(time: Long, action: Action, finger: Int) {
        scheduled += Event(time, action, finger, last.associate { it.finger to it.at })
    }

    private fun emit(event: Event) {
        when (event.action) {
            Action.DOWN -> { check(!open) { "DOWN con el gesto abierto" }; open = true }
            Action.UP, Action.CANCEL -> { check(open) { "${event.action} sin gesto abierto" }; open = false }
            else -> check(open) { "${event.action} sin gesto abierto" }
        }
        events += event
    }

    private companion object {
        const val MAX_POINTERS = 10
    }

    private fun cancelInjected(now: Long) {
        scheduled.clear()
        if (open) emit(Event(now, Action.CANCEL, -1, emptyMap()))
        last.clear()
        known.clear()
    }
}
