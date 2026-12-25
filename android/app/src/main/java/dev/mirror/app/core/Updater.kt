package dev.mirror.app.core

import android.content.Intent
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.plus
import kotlinx.coroutines.withTimeoutOrNull

/** Cómo va poner en este celular la versión que lleva el PC. */
sealed interface Update {
    /** El PC lleva una versión mayor. [later]: la persona dijo «Ahora no», y ya solo se ofrece en Ajustes. */
    data class Offered(val later: Boolean) : Update
    /** El PC la está enviando. [size] es 0 hasta que se sabe. */
    data class Fetching(val received: Long, val size: Long) : Update
    /** Android tiene que dejar que Slipcast la instale. [tried]: la persona ya fue a permitirlo y volvió sin conseguirlo. */
    data class Permission(val tried: Boolean) : Update
    data object Installing : Update
    /** Android quiere preguntar antes: hay que abrir [ask]. */
    data class Confirm(val ask: Intent) : Update
    data class Failed(val why: UpdateProblem) : Update
}

enum class UpdateProblem {
    /** El PC dejó de contestar, o no la da. */
    PC_GONE,
    /** Alguien cortó la conexión, aquí o en el PC. */
    CUT,
    NO_SPACE,
    /** La persona le dijo que no a Android. */
    REFUSED,
    /** Este celular solo instala lo que viene de una tienda. */
    BLOCKED,
    UNKNOWN,
}

/** Lo que Android deja hacer para que una app se actualice a sí misma. */
interface Installer {
    /** La persona ya dejó que Slipcast instale su propia versión nueva. Se pide una sola vez. */
    val allowed: Boolean

    /** Aquí no se puede instalar nada de fuera de una tienda, y no hay nada que permitir. */
    val blocked: Boolean

    /** Es una versión nueva de esta misma app. */
    fun accepts(apk: File): Boolean

    /**
     * Se la entrega a Android. Bloquea mientras la copia. Lo que conteste llega a [Updater.answered], salvo que todo
     * vaya bien: entonces cierra la app a mitad y pone la nueva.
     */
    fun install(apk: File)
}

/**
 * Pone en este celular la versión que lleva el PC: la ofrece, la trae por la conexión de siempre y se la entrega a
 * Android. No hace nada hasta que la persona lo pide.
 */
class Updater(
    private val core: MirrorCore,
    private val pc: StateFlow<PcView?>,
    /** La versión de esta app. */
    private val own: String,
    private val notes: Stored<Notes>,
    private val installer: Installer,
    /** Solo guarda la app que se está poniendo. Si está entera, es que Slipcast se cerró antes de instalarla. */
    private val folder: File,
    /** Que el núcleo escriba en ese archivo lo que envíe el PC. */
    private val receive: (peer: String, id: Long, to: File) -> Unit,
    scope: CoroutineScope,
    disk: CoroutineDispatcher,
    private val free: () -> Long = folder::getUsableSpace,
) {
    /** Lo que le importa a la descarga en curso. */
    private class Listening(val peer: String, val news: Channel<CoreEvent> = Channel(Channel.UNLIMITED))

    /** Un solo hilo para lo que toca la persona, lo que llega y lo que contesta Android: nada se cruza. */
    private val turn = scope + disk
    private val apk = whole(folder)
    private val step = MutableStateFlow<Update?>(null)
    private val listening = MutableStateFlow<Listening?>(null)
    private var bringing: Job? = null

    /** La persona fue a la pantalla de Android donde se permite. */
    private var went = false

    /** El PC al que se le pidió la última vez. */
    @Volatile private var asked: String? = null

    /** Null: no hay nada que contar. */
    val state: StateFlow<Update?> = combine(step, pc, notes.flow) { step, pc, notes ->
        step?.takeUnless { it is Update.Failed && isOver(pc) } ?: offer(pc, notes)
    }.stateIn(scope, SharingStarted.Eagerly, null)

    /** El PC que la está enviando: mientras tanto hace falta la conexión, aunque no se vea nada. */
    val source: StateFlow<String?> = listening.map { it?.peer }.stateIn(scope, SharingStarted.Eagerly, null)

    /** La persona tocó «Actualizar». */
    fun start() {
        turn.launch { if (bringing?.isActive != true) bringing = turn.launch { bring() } }
    }

    /** «Cancelar», mientras llega. */
    fun cancel() {
        turn.launch { clear() }
    }

    /** «Ahora no»: esta versión ya solo se ofrece en Ajustes. */
    fun later() {
        turn.launch {
            clear()
            notes.update { it.copy(laterVersion = pc.value?.version ?: it.laterVersion) }
        }
    }

    /** La persona va a la pantalla de Android donde se permite. */
    fun permitting() {
        turn.launch { went = true }
    }

    /** La persona tiene Slipcast delante: puede volver de permitirlo, o de que Android cerrara la app a mitad. */
    fun resumed() {
        turn.launch {
            val now = step.value
            when {
                now is Update.Permission -> if (installer.allowed) install() else if (went) step.value = Update.Permission(tried = true)
                now != null || !folder.exists() -> Unit
                // Si no sirve, se quedó a medias o ya la puso el PC por el cable.
                apk.exists() && installer.accepts(apk) -> install()
                else -> clear()
            }
        }
    }

    /** Lo que contesta Android. */
    fun answered(next: Update) {
        turn.launch { if (next is Update.Failed) fail(next.why) else step.value = next }
    }

    /** Todo lo que cuenta el núcleo, en orden. */
    fun on(event: CoreEvent) {
        turn.launch { hear(event) }
    }

    private fun hear(event: CoreEvent) {
        val now = listening.value
        if (now != null && event.moves(now.peer)) now.news.trySend(event)
        // La que nadie pidió, o ya no se quiere.
        else if (event is CoreEvent.AppOffer) core.send(CoreCommand.RefuseFile(event.peer, event.id))
    }

    private fun offer(pc: PcView?, notes: Notes): Update? {
        val theirs = pc?.version?.takeIf { pc.status is PcStatus.On && isNewer(it, own) } ?: return null
        return Update.Offered(later = theirs == notes.laterVersion)
    }

    /** Lo que falló era con un PC que ya no está, o ahora se mira otro: «Actualizar» no tendría a quién pedírsela. */
    private fun isOver(pc: PcView?) = pc == null || asked != null && asked != pc.peer.id

    private suspend fun bring() {
        val from = pc.value?.peer?.id ?: return
        asked = from
        if (installer.blocked) return fail(UpdateProblem.BLOCKED)
        val problem = fetch(Listening(from))
        if (problem != null) return fail(problem)
        // Instalarla cierra Slipcast, y la persona pudo entrar al PC mientras llegaba.
        core.viewing.first { it == null }
        install()
    }

    /** La trae hasta [apk]. Null si llegó entera. */
    private suspend fun fetch(from: Listening): UpdateProblem? {
        val peer = from.peer
        var id: Long? = null
        listening.value = from
        step.value = Update.Fetching(0, 0)
        try {
            // Si ya hay sesión, conectar otra vez cambiaría lo que se está viendo por ella.
            core.send(if (pc.value?.connected == true) CoreCommand.WantApp(peer) else CoreCommand.Connect(peer, SessionWant()))
            while (true) {
                when (val event = withTimeoutOrNull(PATIENCE_MS) { from.news.receive() }) {
                    null -> return UpdateProblem.PC_GONE
                    is CoreEvent.Disconnected -> return if (event.reason in SILENT) UpdateProblem.PC_GONE else UpdateProblem.CUT
                    is CoreEvent.Connected -> {
                        // Tras un corte, lo que venía por la conexión anterior ya no llegará.
                        id?.let { core.send(CoreCommand.CancelFile(peer, it)) }
                        id = null
                        step.value = Update.Fetching(0, 0)
                        core.send(CoreCommand.WantApp(peer))
                    }
                    is CoreEvent.AppOffer -> {
                        problemWith(event)?.let { problem ->
                            core.send(CoreCommand.RefuseFile(peer, event.id))
                            return problem
                        }
                        id = event.id
                        step.value = Update.Fetching(0, event.size)
                    }
                    is CoreEvent.FileProgress -> if (event.id == id) step.value = Update.Fetching(event.received, event.size)
                    is CoreEvent.FileEnded -> if (event.id == id) {
                        id = null
                        return if (event.ok && File(folder, PART).renameTo(apk)) null else UpdateProblem.PC_GONE
                    }
                    else -> Unit
                }
            }
        } finally {
            listening.value = null
            id?.let { core.send(CoreCommand.CancelFile(peer, it)) }
            // Pudo contestar justo al cancelar.
            generateSequence { from.news.tryReceive().getOrNull() }.forEach(::hear)
        }
    }

    /** Por qué no se puede recibir lo que ofrece. Null: ya puede enviarlo. */
    private fun problemWith(offer: CoreEvent.AppOffer): UpdateProblem? {
        if (!isNewer(offer.version, own)) return UpdateProblem.UNKNOWN
        folder.mkdirs()
        // El archivo, la copia que hace Android y lo que ocupará una vez puesta.
        if (free() < maxOf(SPACE, 3 * offer.size)) return UpdateProblem.NO_SPACE
        return try {
            receive(offer.peer, offer.id, File(folder, PART))
            null
        } catch (_: IOException) {
            UpdateProblem.NO_SPACE
        }
    }

    private fun install() {
        if (installer.blocked) return fail(UpdateProblem.BLOCKED)
        if (!installer.accepts(apk)) return fail(UpdateProblem.UNKNOWN)
        if (!installer.allowed) {
            step.value = Update.Permission(tried = false)
            return
        }
        step.value = Update.Installing
        try {
            installer.install(apk)
        } catch (_: IOException) {
            fail(UpdateProblem.NO_SPACE)
        } catch (_: RuntimeException) {
            fail(UpdateProblem.UNKNOWN)
        }
    }

    /** Sin el archivo, no se vuelve a intentar hasta que la persona lo pida. */
    private fun fail(why: UpdateProblem) {
        folder.deleteRecursively()
        step.value = Update.Failed(why)
    }

    /** Como si no se hubiera pedido. */
    private suspend fun clear() {
        bringing?.cancelAndJoin()
        folder.deleteRecursively()
        step.value = null
        went = false
    }

    companion object {
        /** Dentro de los archivos de la app. Nunca en Descargas: Android trataría a la nueva como venida de fuera. */
        const val FOLDER = "actualizacion"
        private const val PART = "Mirror.parte"

        /** La app entera, si está. */
        fun whole(folder: File) = File(folder, "Slipcast.apk")

        /** El PC dejó de contestar. Los demás motivos son de alguien que cerró la conexión. */
        private val SILENT = setOf(DisconnectReason.UNREACHABLE, DisconnectReason.LOST)

        /** Lo que puede callar el PC. El núcleo tarda hasta 10 s en rendirse al conectar. */
        const val PATIENCE_MS = 15_000L

        /** Lo que se pide liberar si falta sitio: con eso tiene que bastar. */
        private const val SPACE = 100_000_000L
    }
}

/** Es de los que cambian cómo va la descarga desde ese PC. */
private fun CoreEvent.moves(from: String) = when (this) {
    is CoreEvent.Connected -> peer == from
    is CoreEvent.Disconnected -> peer == from
    is CoreEvent.AppOffer -> peer == from
    is CoreEvent.FileProgress -> peer == from
    is CoreEvent.FileEnded -> peer == from
    else -> false
}

/** Compara dos versiones por sus números: la 0.10 es mayor que la 0.9. Una que no se entiende no es mayor que ninguna. */
internal fun isNewer(theirs: String, ours: String): Boolean {
    val (new, old) = listOf(theirs, ours).map { version ->
        version.split('.').map { part -> part.toIntOrNull()?.takeIf { it >= 0 } ?: return false }
    }
    val parts = maxOf(new.size, old.size)
    fun List<Int>.filled() = this + List(parts - size) { 0 }
    return new.filled().zip(old.filled()).firstOrNull { (a, b) -> a != b }?.let { (a, b) -> a > b } ?: false
}
