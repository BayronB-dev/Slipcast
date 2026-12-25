package dev.mirror.app.session.typing

import kotlin.math.max
import kotlin.math.min

/**
 * El texto que el teclado del celular cree estar editando. Con él puede corregir, proponer y
 * deslizar como en cualquier campo; [takeSteps] dice cómo dejar igual el del PC.
 *
 * Solo contiene lo escrito desde el último [clear]: lo que ya hubiera en el PC no se conoce.
 * Sigue las reglas de `InputConnection`; las posiciones son unidades UTF-16.
 */
class EditorBuffer {
    var text = ""
        private set
    var start = 0
        private set
    var end = 0
        private set

    /** Tramo que el teclado aún puede cambiar entero; -1 si no hay. */
    var composingStart = -1
        private set
    var composingEnd = -1
        private set

    /** Lo que ya tiene el PC. */
    private var sent = ""
    private var sentCaret = 0
    private val steps = ArrayList<TypingStep>()

    val isEmpty get() = text.isEmpty()
    private val composing get() = composingStart >= 0

    fun commit(text: CharSequence, cursor: Int) {
        insert(text, cursor)
        finishComposing()
    }

    fun compose(text: CharSequence, cursor: Int) {
        val at = insert(text, cursor)
        composingStart = if (text.isEmpty()) -1 else at
        composingEnd = if (text.isEmpty()) -1 else at + text.length
    }

    /** Sustituye el tramo en composición, o la selección. Devuelve dónde empieza lo nuevo. */
    private fun insert(new: CharSequence, cursor: Int): Int {
        val a = if (composing) composingStart else start
        val b = if (composing) composingEnd else end
        text = text.replaceRange(a, b, new)
        val caret = if (cursor > 0) a + new.length + cursor - 1 else a + cursor
        start = caret.coerceIn(0, text.length)
        end = start
        return a
    }

    fun composeRegion(from: Int, to: Int) {
        val a = min(from, to).coerceIn(0, text.length)
        val b = max(from, to).coerceIn(0, text.length)
        composingStart = if (a == b) -1 else a
        composingEnd = if (a == b) -1 else b
    }

    fun finishComposing() {
        composingStart = -1
        composingEnd = -1
    }

    /** Borra alrededor de la selección sin tocar lo que está en composición. */
    fun delete(before: Int, after: Int) {
        var a = start
        var b = end
        if (composing) {
            a = min(a, composingStart)
            b = max(b, composingEnd)
        }
        val from = (a - before.coerceAtLeast(0)).coerceAtLeast(0)
        val to = (b + after.coerceAtLeast(0)).coerceAtMost(text.length)
        if (before > 0 && end == 0) {
            // Aquí no queda nada, pero en el PC puede haber texto anterior: el usuario lo ve.
            sync()
            steps += TypingStep.Erase(1)
        }
        text = text.removeRange(b, to).removeRange(from, a)
        val removed = a - from
        start -= removed
        end -= removed
        if (composing) {
            composingStart -= removed
            composingEnd -= removed
        }
    }

    fun deleteCodePoints(before: Int, after: Int) {
        var from = if (composing) min(start, composingStart) else start
        var to = if (composing) max(end, composingEnd) else end
        val a = from
        val b = to
        repeat(before.coerceAtLeast(0)) { if (from > 0) from = text.offsetByCodePoints(from, -1) }
        repeat(after.coerceAtLeast(0)) { if (to < text.length) to = text.offsetByCodePoints(to, 1) }
        delete(if (before > 0) max(a - from, 1) else 0, to - b)
    }

    /** Tecla Retroceso: borra la selección o lo último, contando un emoji como uno. */
    fun backspace() {
        if (start == end) {
            var last = 0
            while (last < end) {
                start = last
                last = text.nextUnit(last)
            }
        }
        finishComposing()
        if (end == 0) return delete(1, 0)
        text = text.removeRange(start, end)
        end = start
    }

    fun select(from: Int, to: Int) {
        if (from !in 0..text.length || to !in 0..text.length) return
        start = min(from, to)
        end = max(from, to)
    }

    /** Lo que se escriba ahora ya no tiene que ver con lo anterior. */
    fun clear() {
        text = ""
        start = 0
        end = 0
        finishComposing()
        sent = ""
        sentCaret = 0
        steps.clear()
    }

    /** Lo pendiente de hacer en el PC, en orden. Se da por hecho. */
    fun takeSteps(): List<TypingStep> {
        sync()
        val taken = steps.toList()
        steps.clear()
        return taken
    }

    private fun sync() {
        // Una selección sin más cambios no se ve en el PC: se espera a saber para qué es.
        if (text == sent && start != end) return
        steps += typingSteps(sent, sentCaret, text, end)
        sent = text
        sentCaret = end
    }
}
