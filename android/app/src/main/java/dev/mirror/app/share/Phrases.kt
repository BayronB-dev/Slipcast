package dev.mirror.app.share

import android.content.Context
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import androidx.core.net.toUri
import dev.mirror.app.R
import dev.mirror.app.core.Delivery
import dev.mirror.app.core.SendProblem
import dev.mirror.app.core.SendStep
import kotlin.math.floor

/** Un texto con lo que le falta. La hoja y los avisos dicen lo mismo, y cada uno lo lee a su manera. */
internal class Phrase(@param:StringRes private val text: Int, private vararg val with: Any) {
    fun read(context: Context): String = context.getString(text, *with)

    @Composable
    fun read(): String = stringResource(text, *with)
}

/** A quién va, o cómo acabó. */
internal fun Delivery.title(): Phrase = when (val step = step) {
    SendStep.Done -> Phrase(if (text != null) R.string.compartir_copiado else R.string.compartir_enviado, pc)
    is SendStep.Failed -> when {
        // Ahí está todo lo que hay que decir.
        step.why == SendProblem.OLD_PC -> Phrase(R.string.compartir_pc_antiguo, pc)
        step.arrived > 0 -> Phrase(R.string.compartir_a_medias, step.arrived, files.size)
        else -> Phrase(R.string.compartir_fallo, pc)
    }
    else -> Phrase(R.string.compartir_enviando, pc)
}

/** Lo que hace falta saber: qué se espera, dónde quedó o por qué no llegó. Null: con el título basta, o sigue en marcha. */
internal fun Delivery.detail(): Phrase? = when (val step = step) {
    SendStep.Preparing(tied = true) -> Phrase(if (files.size == 1) R.string.compartir_entrega else R.string.compartir_entrega_varios)
    SendStep.Done -> Phrase(if (text != null) R.string.compartir_pegar else if (files.size == 1) R.string.compartir_donde else R.string.compartir_donde_varios)
    is SendStep.Failed -> when (step.why) {
        SendProblem.NO_ANSWER -> Phrase(R.string.compartir_sin_respuesta, pc)
        SendProblem.CUT -> Phrase(R.string.compartir_cortado, pc)
        SendProblem.OLD_PC -> null
        SendProblem.OLD_PHONE -> Phrase(R.string.compartir_celular_antiguo, pc)
        SendProblem.NO_SPACE -> Phrase(R.string.compartir_sin_espacio, pc)
        SendProblem.NOBODY_THERE -> Phrase(R.string.compartir_sin_nadie, pc)
        SendProblem.CANNOT_WRITE -> if (text != null) Phrase(R.string.compartir_sin_copiar) else Phrase(R.string.compartir_sin_permiso, pc)
        SendProblem.TOO_MANY -> Phrase(R.string.compartir_demasiados, pc)
        SendProblem.STOPPED -> Phrase(R.string.compartir_detenido, pc)
        SendProblem.UNREADABLE -> Phrase(R.string.compartir_ilegible)
        SendProblem.NO_SPACE_HERE -> Phrase(R.string.compartir_sin_espacio_aqui)
    }
    else -> null
}

/** Lo que dice la barra mientras va. */
internal fun SendStep.progress(): Phrase = when (this) {
    is SendStep.Preparing -> Phrase(R.string.compartir_preparando)
    SendStep.Waiting -> Phrase(R.string.compartir_espera)
    SendStep.Broken -> Phrase(R.string.compartir_volviendo)
    is SendStep.Going -> Phrase(R.string.compartir_avance, percent)
    SendStep.Connecting, SendStep.Done, is SendStep.Failed -> Phrase(R.string.compartir_conectando)
}

/** Sin llegar a 100 hasta que esté todo. */
internal val SendStep.Going.percent: Int get() = floor(share * 100).toInt()

/** De 0 a 1. */
internal val SendStep.Going.share: Float get() = if (size > 0) (sent.toDouble() / size).toFloat().coerceIn(0f, 1f) else 0f

/** Lo que va: su icono, cómo se llama y lo que hay que añadir. */
internal class What(@param:DrawableRes val icon: Int, val name: Phrase?, val words: String, val more: Phrase?) {
    fun read(context: Context): String = name?.read(context) ?: words

    @Composable
    fun read(): String = name?.read() ?: words
}

/** [step]: null, todavía no se eligió el PC. */
internal fun whatOf(files: List<String>, text: String?, step: SendStep? = null): What = when {
    text != null -> link(text)?.let { What(R.drawable.arcilla_internet, null, it, Phrase(R.string.compartir_enlace)) }
        ?: What(R.drawable.arcilla_hoja, null, excerpt(text), Phrase(R.string.compartir_texto))
    files.size == 1 -> What(R.drawable.arcilla_archivo, null, shortName(files.single()), null)
    step is SendStep.Going -> What(
        R.drawable.arcilla_archivo, null, shortName(files[step.index]), Phrase(R.string.compartir_cual, step.index + 1, files.size),
    )
    else -> What(R.drawable.arcilla_archivo, Phrase(R.string.compartir_archivos, files.size), "", null)
}

internal val Delivery.what: What get() = whatOf(files, text, step)

/** A dónde lleva, si es solo un enlace. La dirección entera no cabe, y suele acabar en letras sueltas. */
private fun link(text: String): String? {
    val alone = text.trim()
    if (alone.any { it.isWhitespace() }) return null
    val place = alone.toUri().takeIf { it.scheme == "https" || it.scheme == "http" }?.host?.removePrefix("www.")
    return place?.ifEmpty { null }?.let(::shortName)
}

/** El principio de un texto, en un renglón o dos. */
private fun excerpt(text: String): String {
    // De uno enorme no hace falta mirarlo todo.
    val start = text.trimStart().take(EXCERPT * 4).trimEnd().split(Regex("\\s+")).joinToString(" ", transform = ::shortName)
    return if (start.length <= EXCERPT) start else start.take(start.lastIndexOf(' ', EXCERPT)) + "…"
}

/** Sin lo de en medio, si es muy largo: el principio dice de qué es, y el final, de qué clase. */
internal fun shortName(name: String): String {
    val letters = name.codePoints().toArray()
    if (letters.size <= LONGEST) return name
    fun isLoose(letter: Char) = !letter.isLetterOrDigit() && !letter.isSurrogate()
    return String(letters, 0, LONGEST - TAIL - 1).trimEnd(::isLoose) + "…" + String(letters, letters.size - TAIL, TAIL).trimStart(::isLoose)
}

private const val EXCERPT = 80

/** Letras de una palabra. */
private const val LONGEST = 32
private const val TAIL = 11
