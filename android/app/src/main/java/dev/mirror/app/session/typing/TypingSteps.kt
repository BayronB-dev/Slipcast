package dev.mirror.app.session.typing

/** Lo que hay que hacer en el PC para que su texto quede como el de aquí. */
sealed interface TypingStep {
    /** Retroceso, tantas veces. */
    data class Erase(val times: Int) : TypingStep
    data class Write(val text: String) : TypingStep

    /** Flechas: negativo hacia la izquierda. */
    data class Walk(val steps: Int) : TypingStep
}

/**
 * Pasos para llevar el PC de un texto a otro, sabiendo dónde está el cursor de escritura y dónde
 * debe quedar. Si detrás del cursor no cambió nada, basta borrar y volver a escribir: las flechas
 * solo se usan cuando el usuario movió el cursor, porque en una hoja de cálculo cambian de celda.
 */
internal fun typingSteps(before: String, caret: Int, after: String, target: Int): List<TypingStep> {
    val tail = before.length - caret
    val sameTail = tail == after.length - target && before.regionMatches(caret, after, target, tail)
    var oldEnd = caret
    var newEnd = target
    if (!sameTail) {
        val shared = before.commonPrefixWith(after).length
        val ending = before.drop(shared).commonSuffixWith(after.drop(shared)).length
        oldEnd = before.length - ending
        newEnd = after.length - ending
        while (!before.isBoundary(oldEnd)) {
            oldEnd++
            newEnd++
        }
    }
    var start = before.substring(0, oldEnd).commonPrefixWith(after.substring(0, newEnd)).length
    // Lo que Windows borra de una vez se reescribe entero.
    if (start < oldEnd) while (!before.isBoundary(start)) start--

    val steps = ArrayList<TypingStep>(4)
    fun walk(text: String, from: Int, to: Int) {
        val count = if (to < from) -text.units(to, from) else text.units(from, to)
        if (count != 0) steps += TypingStep.Walk(count)
    }
    if (before == after) {
        walk(before, caret, target)
        return steps
    }
    walk(before, caret, oldEnd)
    if (oldEnd > start) steps += TypingStep.Erase(before.units(start, oldEnd))
    if (newEnd > start) steps += TypingStep.Write(after.substring(start, newEnd))
    walk(after, newEnd, target)
    return steps
}

/** Cuántas veces hay que pulsar Retroceso para borrar ese tramo. */
internal fun String.units(from: Int, to: Int): Int {
    var count = 0
    var i = from
    while (i < to) {
        i = nextUnit(i)
        count++
    }
    return count
}

internal fun String.isBoundary(index: Int): Boolean {
    var i = 0
    while (i < index) i = nextUnit(i)
    return i == index
}

/**
 * Fin de lo que un solo Retroceso borra desde [start]: un carácter, o un emoji con todo lo que
 * lleva unido (tono de piel, familia, bandera). Contar de más se comería texto del usuario.
 */
internal fun String.nextUnit(start: Int): Int {
    val first = codePointAt(start)
    var i = start + Character.charCount(first)
    if (first in REGIONAL) {
        return if (i < length && codePointAt(i) in REGIONAL) i + 2 else i
    }
    while (i < length) {
        val next = codePointAt(i)
        i += when {
            next in VARIATIONS || next == KEYCAP || next in SKIN_TONES || next in TAGS -> Character.charCount(next)
            next == JOINER && first > LAST_LETTER && i + 1 < length -> 1 + Character.charCount(codePointAt(i + 1))
            else -> return i
        }
    }
    return i
}

private val REGIONAL = 0x1F1E6..0x1F1FF
private val VARIATIONS = 0xFE0E..0xFE0F
private val SKIN_TONES = 0x1F3FB..0x1F3FF
private val TAGS = 0xE0020..0xE007F
private const val KEYCAP = 0x20E3
private const val JOINER = 0x200D

/** Antes de los símbolos: ahí el carácter de unión es parte de la escritura de algunos idiomas. */
private const val LAST_LETTER = 0x1FFF
