package dev.mirror.app.core

import java.security.MessageDigest

/** Una notificación de otra app, con lo que hace falta para decidir si va al PC. */
data class PhoneNotice(
    /** Como la llama Android mientras está a la vista. */
    val key: String,
    /** El identificador de la app que la puso, y cómo se llama. */
    val app: String,
    val name: String,
    val title: String,
    val text: String,
    /** No se puede quitar: es de algo que está en marcha. */
    val ongoing: Boolean = false,
    /** Alguien llama y aún no se contestó. */
    val ringing: Boolean = false,
    /** Resume las de su grupo, que llegan aparte. */
    val summary: Boolean = false,
    /** Su app pide que no salga de este celular. */
    val localOnly: Boolean = false,
    /** Un avance o lo que se está reproduciendo: cambia sin parar. */
    val moving: Boolean = false,
    /** No debe verse ni en la pantalla de bloqueo. */
    val secret: Boolean = false,
    /** Llega sin sonar ni asomarse. */
    val silent: Boolean = false,
    /** No molestar la calla. */
    val hushed: Boolean = false,
    /** Si ya estaba a la vista, que cambie no es un aviso nuevo. */
    val once: Boolean = false,
) {
    /** Lo que dice es de la persona: que no llegue a ningún registro. */
    override fun toString() = "PhoneNotice"
}

/**
 * Qué notificaciones de este celular van al PC, y cuándo. No sabe nada de Android ni de la red: se le cuenta lo que pasa
 * y dice qué toca enviar. Las horas son las del reloj monótono. [own]: el identificador de Slipcast.
 */
class AlertPlan(private val own: String) {
    sealed interface Step {
        class Show(val key: String, val notice: PhoneNotice) : Step

        /** Esa ya no está en el celular o, con [pc], ese ya no puede verla. */
        class Remove(val key: String, val pc: String? = null) : Step
        class Wait(val ms: Long) : Step
        data object Rest : Step
    }

    /** [print]: qué decía lo último que se envió, sin guardarlo. [sent]: el PC puede tenerla. */
    private class Known(val app: String, val print: Int, val sent: Boolean)

    private class Waiting(val notice: PhoneNotice, val since: Long)

    /** Las que están a la vista y no son noticia. */
    private val known = HashMap<String, Known>()

    /** Las que esperan su turno. De cada una, solo la última. */
    private val waiting = LinkedHashMap<String, Waiting>()

    /** Las que hay que retirar del PC. */
    private val leaving = LinkedHashSet<String>()

    /** Los que pueden verlas. */
    private var pcs = emptySet<String>()

    /** Las que hay que retirar solo de un PC, que ya no puede verlas: cuál y su clave. */
    private val goodbyes = LinkedHashSet<Pair<String, String>>()

    /** El oyente ya se conectó alguna vez. */
    private var started = false

    /** Hasta cuándo está pagado el ritmo: cada envío lo adelanta un poco. */
    private var paid = 0L

    val rests: Boolean get() = waiting.isEmpty() && leaving.isEmpty() && goodbyes.isEmpty()

    /** Quiénes pueden verlas ahora. Al que deja de poder se le retiran todas las que pueda tener. */
    fun allow(now: Set<String>) {
        for (pc in pcs - now) known.filterValues { it.sent }.keys.forEach { goodbyes += pc to it }
        pcs = now
        if (now.isNotEmpty()) return
        // Ya no hay más PC a los que ponerles ni quitarles nada.
        known.clear()
        waiting.clear()
        leaving.clear()
    }

    /** El oyente se conecta, y estas ya estaban. No son noticia, pero la primera vez el PC puede tenerlas: de antes de reiniciarse Slipcast. */
    fun connected(active: List<PhoneNotice>) {
        val here = active.filter { belongs(it) && !it.silent }.associateBy { it.key }
        (known.keys + waiting.keys - here.keys).forEach(::removed)
        for ((key, notice) in here) {
            waiting -= key
            leaving -= key
            known[key] = Known(notice.app, notice.print, sent = known[key]?.sent ?: !started)
        }
        started = true
    }

    /** Apareció, o cambió. [muted]: las apps que la persona quitó. */
    fun posted(notice: PhoneNotice, muted: Set<String>, now: Long) {
        val key = notice.key
        // También la llamada que se contestó: sigue con el mismo nombre, y ya no hay a qué acudir.
        if (!belongs(notice)) return removed(key)
        if (notice.silent || notice.hushed || notice.app in muted) return
        val before = known[key]
        val showing = before != null && key !in leaving
        // Si la quitó y la vuelve a poner enseguida, en el PC no hace falta ni que parpadee.
        leaving -= key
        when {
            before?.print == notice.print -> waiting -= key
            showing && notice.once && key !in waiting -> Unit
            // En su sitio de la fila: una que cambie sin parar no se quedaría siempre la última.
            else -> waiting[key] = Waiting(notice, now)
        }
    }

    fun removed(key: String) {
        waiting -= key
        if (key in known) leaving += key
    }

    /** La persona ya no quiere las de esas apps: las que el PC pueda tener se retiran. */
    fun drop(which: (String) -> Boolean) {
        waiting.values.removeIf { which(it.notice.app) }
        leaving += known.filterValues { it.sent && which(it.app) }.keys
    }

    /** Lo que toca ahora. Lo que devuelve ya se da por enviado. */
    fun next(now: Long): Step {
        waiting.values.removeIf { now - it.since > STALE_MS }
        if (rests) return Step.Rest
        paid = maxOf(paid, now)
        val ahead = paid - now - (BURST - 1) * EVERY_MS
        if (ahead > 0) return Step.Wait(ahead)
        paid += EVERY_MS
        // Primero lo que la persona no ha visto.
        val (key, next) = waiting.entries.firstOrNull() ?: return removal()
        waiting -= key
        known[key] = Known(next.notice.app, next.notice.print, sent = true)
        // Al que se le volvió a permitir le llega esta: la despedida de la anterior se la quitaría.
        goodbyes.removeIf { (pc, old) -> old == key && pc in pcs }
        return Step.Show(alertKey(key), next.notice)
    }

    private fun removal(): Step {
        goodbyes.firstOrNull()?.let { goodbye ->
            goodbyes -= goodbye
            return Step.Remove(alertKey(goodbye.second), goodbye.first)
        }
        val key = leaving.first()
        leaving -= key
        known -= key
        return Step.Remove(alertKey(key))
    }

    /** De las que se enseñan en el PC. */
    private fun belongs(notice: PhoneNotice) = notice.app != own && !notice.summary && !notice.localOnly && !notice.moving &&
        !notice.secret && (!notice.ongoing || notice.ringing) && (notice.title.isNotBlank() || notice.text.isNotBlank())

    private val PhoneNotice.print get() = 31 * title.hashCode() + text.hashCode()

    companion object {
        /** Seguidas que salen sin esperar. Después, una cada [EVERY_MS]: la nube admite dos mensajes por segundo. */
        const val BURST = 10
        const val EVERY_MS = 1_000L

        /** Lo que lleva más en la fila ya no es un aviso. */
        const val STALE_MS = 2 * 60_000L
    }
}

/** El número con el que viaja, el mismo aunque Slipcast se reinicie. La clave de Android lleva dentro datos de la otra app. */
internal fun alertKey(key: String): String {
    val hash = MessageDigest.getInstance("SHA-256").digest(key.toByteArray())
    return hash.take(8).fold(0uL) { number, byte -> (number shl 8) or byte.toUByte().toULong() }.toString()
}
