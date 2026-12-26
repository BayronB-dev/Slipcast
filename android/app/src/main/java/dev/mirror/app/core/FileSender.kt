package dev.mirror.app.core

import java.io.Closeable
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlin.random.Random
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.plus
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** Algo que la persona comparte con un PC, contado para la hoja y los avisos. */
data class Delivery(
    /** No se repite, tampoco si Slipcast se cierra y se vuelve a abrir. */
    val id: Int,
    val peer: String,
    /** Cómo se llama ese PC. */
    val pc: String,
    /** Los nombres de los archivos. Vacía si es un texto. */
    val files: List<String>,
    val text: String?,
    val step: SendStep,
    /** Por dónde va la conexión con él; null si no la hay. */
    val path: PathKind? = null,
)

sealed interface SendStep {
    /** Se está abriendo o copiando. [tied]: hace falta que siga la hoja, ver [Cargo.tied]. */
    data class Preparing(val tied: Boolean) : SendStep
    data object Connecting : SendStep
    /** El PC está recibiendo antes otra cosa. */
    data object Waiting : SendStep
    /** Va por el archivo [index], contando desde cero. [sent] y [size], en bytes, son de todos juntos. */
    data class Going(val index: Int, val sent: Long, val size: Long) : SendStep
    /** Se cortó, y se está volviendo a conectar. */
    data object Broken : SendStep
    data object Done : SendStep
    /** [arrived]: cuántos sí llegaron. [again]: se puede volver a intentar con los demás. */
    data class Failed(val why: SendProblem, val arrived: Int, val again: Boolean) : SendStep

    /** Ya no va a cambiar solo. */
    val over: Boolean get() = this is Done || this is Failed
}

enum class SendProblem {
    /** El PC no contesta. */
    NO_ANSWER,
    /** Había conexión y se cerró. */
    CUT,
    /** Su Slipcast es anterior al que sabe recibir. */
    OLD_PC,
    /** El de este celular ya no se entiende con el del PC. */
    OLD_PHONE,
    NO_SPACE,
    /** Nadie ha iniciado sesión en Windows. */
    NOBODY_THERE,
    CANNOT_WRITE,
    TOO_MANY,
    /** Lo detuvieron en el PC. */
    STOPPED,
    /** La app de la que viene no deja leerlo. */
    UNREADABLE,
    /** En este celular no cabe la copia que hay que hacer antes. */
    NO_SPACE_HERE,
}

/** Un archivo que ya se puede leer desde cualquier posición. */
interface Loaded : Closeable {
    val size: Long

    /** Se lo da al núcleo, y aquí sigue abierto: si no llega, sirve para volver a intentarlo. */
    @Throws(IOException::class)
    fun handTo(core: MirrorCore, peer: String, id: Long, name: String)
}

/** Lo que comparte la persona: unos archivos o un texto que cabe en un mensaje. */
interface Cargo : Closeable {
    val files: List<String>
    val text: String?

    /** El permiso para leerlos lo dio la otra app y se acaba con la hoja: hasta que estén abiertos, no se puede cerrar. */
    val tied: Boolean get() = false

    /** Abre los archivos: hay que hacerlo mientras dura el permiso que dio la otra app. */
    suspend fun open() = Unit

    /** Deja listo uno; si hace falta, lo copia antes. Falla con [CannotLoad] si se sabe por qué. */
    @Throws(IOException::class)
    suspend fun load(index: Int): Loaded

    /** Suelta lo abierto que no se llegó a usar, y lo que se esté copiando deja de copiarse. */
    override fun close() = Unit
}

class CannotLoad(val why: SendProblem) : IOException(why.name)

/**
 * Lleva a un PC lo que se comparte con Slipcast desde otra app. Sigue aunque se cierre la hoja, y mientras tanto nadie debe
 * cortar la conexión con ese PC: ver [targets].
 */
class FileSender(
    private val core: MirrorCore,
    private val notes: Stored<Notes>,
    scope: CoroutineScope,
    /** Un solo hilo para lo que toca la persona y lo que cuenta el núcleo: nada se cruza. */
    turn: CoroutineDispatcher,
    /** Donde se puede esperar a un disco o a otra app. */
    private val slow: CoroutineDispatcher,
    first: Int = Random.nextInt(1 shl 30),
) {
    private class Item(val name: String, val text: String?) {
        @Volatile var loaded: Loaded? = null
        var problem: SendProblem? = null
        var arrived = false
        var sent = 0L

        val ready get() = !arrived && (text != null || loaded != null)

        fun close() {
            loaded?.close()
            loaded = null
        }
    }

    private class Run(val id: Int, val peer: String, val cargo: Cargo) {
        val items = cargo.text?.let { listOf(Item("", it)) } ?: cargo.files.map { Item(it, null) }
        val news = Channel<CoreEvent>(Channel.UNLIMITED)

        /** Lo que tiene el núcleo, por el número con que lo conoce. */
        val pending = HashMap<Long, Item>()
        var prepared = false
        var job: Job? = null

        fun close() {
            items.forEach { it.close() }
            cargo.close()
        }
    }

    private class Undelivered(val why: SendProblem) : Exception()

    private val turn = scope + turn
    private val runs = LinkedHashMap<Int, Run>()
    private val deliveries = MutableStateFlow<Map<Int, Delivery>>(emptyMap())
    private val seen = MutableStateFlow<Set<Int>>(emptySet())

    /** Con quién hay conexión y por dónde va, aunque ahora mismo esté cortada. */
    private val live = HashMap<String, PathKind>()
    private val trying = HashSet<String>()

    /** La versión de Slipcast que dijo llevar cada PC. */
    private val versions = HashMap<String, String>()
    private val lastDelivery = AtomicInteger(first)
    private var lastTransfer = 0L

    /** Lo que está en marcha y lo que terminó sin que nadie lo haya leído, por su [Delivery.id]. */
    val state: StateFlow<Map<Int, Delivery>> = deliveries.asStateFlow()

    /** A quién se le está enviando algo: esa conexión hace falta, aunque no se vea nada. */
    val targets: Flow<Set<String>> = state.map(::targetsOf).distinctUntilChanged()

    fun isSending(peer: String): Boolean = peer in targetsOf(state.value)

    /** Lo que se está viendo en una hoja: de eso no hace falta ningún aviso. */
    val watched: StateFlow<Set<Int>> = seen.asStateFlow()

    /** El último PC al que se le envió algo. */
    val last: String? get() = notes.value.sharedWith

    /** Empieza enseguida, y devuelve con qué número seguirlo en [state]. Cuenta como que ya se está viendo: ver [watch]. */
    fun send(peer: Peer, cargo: Cargo): Int {
        val run = Run(lastDelivery.incrementAndGet(), peer.id, cargo)
        notes.update { it.copy(sharedWith = peer.id) }
        // Sin cambiar de hilo: quien esté a punto de cerrar esa conexión tiene que verlo ya.
        val delivery = Delivery(run.id, peer.id, peer.name, cargo.files, cargo.text, SendStep.Preparing(cargo.tied))
        watch(run.id, true)
        deliveries.update { it + (run.id to delivery) }
        turn.launch {
            runs[run.id] = run
            start(run)
        }
        return run.id
    }

    /** Otra vez, con lo que no llegó. */
    fun retry(id: Int) {
        turn.launch {
            val run = runs[id] ?: return@launch
            if (run.job?.isActive != true && run.items.any { it.ready }) start(run)
        }
    }

    /** Deja de enviarlo, si no había terminado, y se olvida de ello. */
    fun forget(id: Int) {
        turn.launch {
            val run = runs.remove(id) ?: return@launch
            run.job?.cancel()
            run.pending.keys.forEach { core.send(CoreCommand.CancelSend(it)) }
            run.close()
            deliveries.update { it - id }
        }
    }

    /** Una hoja lo enseña, o deja de hacerlo. */
    fun watch(id: Int, yes: Boolean) = seen.update { if (yes) it + id else it - id }

    /** Todo lo que cuenta el núcleo, en orden. */
    fun on(event: CoreEvent) {
        val peer = event.concerns ?: return
        turn.launch {
            when (event) {
                is CoreEvent.Connecting -> trying += peer
                is CoreEvent.Connected -> {
                    trying -= peer
                    live[peer] = event.path.kind
                }
                is CoreEvent.PathChanged -> live[peer] = event.path.kind
                is CoreEvent.Disconnected, is CoreEvent.PeerGone -> {
                    trying -= peer
                    live -= peer
                }
                is CoreEvent.Presence -> event.state?.let { versions[peer] = it.appVersion }
                else -> Unit
            }
            for (run in runs.values) if (run.peer == peer && run.job?.isActive == true) run.news.trySend(event)
        }
    }

    private fun start(run: Run) {
        run.job = turn.launch {
            try {
                val problem = try {
                    deliver(run)
                    null
                } catch (e: Undelivered) {
                    e.why
                }
                show(run, ending(run, problem))
            } finally {
                // Se canceló mientras se copiaba: lo que terminó de copiarse entretanto tampoco se quiere.
                if (run.id !in runs) run.close()
            }
        }
    }

    private fun show(run: Run, step: SendStep) = deliveries.update { all ->
        val now = all[run.id] ?: return@update all
        all + (run.id to now.copy(step = step, path = live[run.peer]))
    }

    /** Cómo se cuenta que terminó. Lo que ya no hace falta se suelta; lo que se puede repetir se queda abierto. */
    private fun ending(run: Run, problem: SendProblem?): SendStep {
        run.items.filter { it.problem == SendProblem.UNREADABLE }.forEach { it.close() }
        val missing = run.items.filter { !it.arrived }
        val why = problem ?: missing.firstNotNullOfOrNull { it.problem }
        val again = why != null && why != SendProblem.OLD_PC && why != SendProblem.OLD_PHONE && missing.any { it.ready }
        if (!again) run.close()
        return if (why == null) SendStep.Done else SendStep.Failed(why, run.items.size - missing.size, again)
    }

    /** Lo que solo afecta a un archivo queda en él; lo que afecta a todos sale como [Undelivered]. */
    private suspend fun deliver(run: Run) {
        if (!run.prepared) prepare(run)
        val items = run.items.filter { it.ready }.onEach { it.problem = null }
        if (items.isEmpty()) return
        val borrowed = connect(run)
        if (hand(run, items)) return
        if (!borrowed) throw Undelivered(SendProblem.CUT)
        // La que se iba a aprovechar la cerró justo entonces quien la había abierto: se abre otra.
        connect(run)
        if (!hand(run, items)) throw Undelivered(SendProblem.CUT)
    }

    private suspend fun prepare(run: Run) {
        withContext(slow) { run.cargo.open() }
        run.prepared = true
        show(run, SendStep.Preparing(tied = false))
        for ((index, item) in run.items.withIndex()) if (item.text == null) try {
            withContext(slow) { item.loaded = run.cargo.load(index) }
        } catch (e: IOException) {
            item.problem = (e as? CannotLoad)?.why ?: SendProblem.UNREADABLE
        }
    }

    /** Espera a que haya conexión y a saber que ese PC puede recibir. Devuelve si la conexión ya la había abierto otro. */
    private suspend fun connect(run: Run): Boolean {
        val peer = run.peer
        // Lo que se oyó antes ya está contado en [live] y [versions].
        generateSequence { run.news.tryReceive().getOrNull() }.forEach { _ -> }
        show(run, SendStep.Connecting)
        // Pedir otra sobre una sesión que se está viendo le quitaría la imagen. Y la que se está abriendo sirve igual.
        var borrowed = peer in live || peer in trying || core.viewing.value == peer
        if (!borrowed) core.send(CoreCommand.Connect(peer, SessionWant()))
        // Con una versión antigua se pregunta otra vez: pudieron actualizarlo.
        var version = versions[peer]?.takeUnless(::cannotReceive)
        var asked = 0
        fun ask() {
            asked++
            core.send(CoreCommand.Probe(peer))
        }
        if (version == null) ask()
        while (peer !in live || version == null) {
            when (val event = withTimeoutOrNull(PATIENCE_MS) { run.news.receive() }) {
                null -> throw Undelivered(SendProblem.NO_ANSWER)
                is CoreEvent.OtherVersion -> throw Undelivered(if (event.which == Outdated.THIS) SendProblem.OLD_PHONE else SendProblem.OLD_PC)
                is CoreEvent.PeerGone -> throw Undelivered(SendProblem.CUT)
                is CoreEvent.Disconnected -> {
                    if (!borrowed) throw Undelivered(if (event.reason in SILENT) SendProblem.NO_ANSWER else SendProblem.CUT)
                    borrowed = false
                    core.send(CoreCommand.Connect(peer, SessionWant()))
                }
                is CoreEvent.Presence -> {
                    version = event.state?.appVersion ?: version
                    if (version == null && asked < ASK_TIMES) ask()
                    // No la dice. Se le envía igual: el que no sabe recibir archivos los rechaza.
                    else if (version == null) version = ""
                }
                else -> show(run, SendStep.Connecting)
            }
        }
        if (cannotReceive(version)) throw Undelivered(SendProblem.OLD_PC)
        return borrowed
    }

    /**
     * Se lo entrega al núcleo y espera a que cada uno termine. Falso si se fue la conexión antes de que el PC dijera nada: con
     * otra, puede que sí.
     */
    private suspend fun hand(run: Run, items: List<Item>): Boolean {
        if (run.isBehind) show(run, SendStep.Waiting)
        val size = items.sumOf { it.loaded?.size ?: 0 }
        for (item in items) {
            item.sent = 0
            val id = ++lastTransfer
            if (item.text != null) core.send(CoreCommand.SendText(run.peer, id, item.text))
            else try {
                item.loaded?.handTo(core, run.peer, id, item.name)
            } catch (_: IOException) {
                item.problem = SendProblem.UNREADABLE
                continue
            }
            run.pending[id] = item
        }
        var answered = false
        var lost = false
        while (run.pending.isNotEmpty()) {
            when (val event = run.news.receive()) {
                is CoreEvent.SendProgress -> run.pending[event.id]?.let { item ->
                    answered = true
                    item.sent = event.sent
                    show(run, SendStep.Going(run.items.indexOf(item), items.sumOf { it.sent }, size))
                }
                is CoreEvent.SendEnded -> run.pending.remove(event.id)?.let { item ->
                    if (event.how == SendEnd.GONE) lost = true else answered = true
                    item.problem = problemOf(event.how, run.peer)
                    item.arrived = event.how == SendEnd.SENT
                    if (item.arrived) {
                        item.sent = item.loaded?.size ?: 0
                        // Si era una copia, deja su sitio libre ya.
                        item.close()
                    }
                }
                is CoreEvent.Interrupted -> show(run, SendStep.Broken)
                // Volvió, y el núcleo se lo ofrece otra vez.
                is CoreEvent.Connected -> show(run, if (run.isBehind) SendStep.Waiting else SendStep.Connecting)
                else -> Unit
            }
        }
        if (lost && answered) throw Undelivered(SendProblem.CUT)
        return !lost
    }

    /** Hay archivos de antes para el mismo PC. A los textos no les importa: no hacen fila. */
    private val Run.isBehind: Boolean
        get() = cargo.text == null &&
            runs.values.takeWhile { it !== this }.any { it.peer == peer && it.cargo.text == null && it.pending.isNotEmpty() }

    private fun problemOf(how: SendEnd, peer: String): SendProblem? = when (how) {
        SendEnd.SENT -> null
        SendEnd.CANCELLED, SendEnd.STOPPED -> SendProblem.STOPPED
        SendEnd.REFUSED -> if (versions[peer]?.let(::cannotReceive) == false) SendProblem.STOPPED else SendProblem.OLD_PC
        SendEnd.NO_SPACE -> SendProblem.NO_SPACE
        SendEnd.NOBODY_THERE -> SendProblem.NOBODY_THERE
        SendEnd.CANNOT_WRITE -> SendProblem.CANNOT_WRITE
        SendEnd.TOO_MANY -> SendProblem.TOO_MANY
        SendEnd.SILENT -> SendProblem.NO_ANSWER
        SendEnd.UNREADABLE -> SendProblem.UNREADABLE
        SendEnd.GONE -> SendProblem.CUT
    }

    private companion object {
        /** La primera versión que sabe recibir en el PC. */
        const val RECEIVES = "0.5.0"

        fun cannotReceive(version: String) = isNewer(RECEIVES, version)

        fun targetsOf(all: Map<Int, Delivery>) = all.values.filter { !it.step.over }.map { it.peer }.toSet()

        /** Nadie cerró la conexión: el PC dejó de contestar. */
        val SILENT = setOf(DisconnectReason.UNREACHABLE, DisconnectReason.LOST)

        /** Lo que puede callar el PC. El núcleo tarda hasta 10 s en rendirse al conectar. */
        const val PATIENCE_MS = 15_000L

        /** Cuántas veces se le pregunta la versión. */
        const val ASK_TIMES = 3
    }
}

/** El PC del que habla, si es de lo que cambia cómo va un envío. */
private val CoreEvent.concerns: String?
    get() = when (this) {
        is CoreEvent.Connecting -> peer
        is CoreEvent.Connected -> peer
        is CoreEvent.PathChanged -> peer
        is CoreEvent.Interrupted -> peer
        is CoreEvent.Disconnected -> peer
        is CoreEvent.PeerGone -> peer
        is CoreEvent.Presence -> peer
        is CoreEvent.OtherVersion -> peer
        is CoreEvent.SendProgress -> peer
        is CoreEvent.SendEnded -> peer
        else -> null
    }
