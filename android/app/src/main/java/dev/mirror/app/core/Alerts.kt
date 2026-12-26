package dev.mirror.app.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** Lo que cuenta la app de «Notificaciones en el PC». */
data class AlertsView(
    /** Encendidas, y con algún PC que pueda recibirlas. */
    val on: Boolean = false,
    /** Los PC que pueden ver este celular y no saben enseñarlas: llevan una versión anterior. */
    val outdated: Set<String> = emptySet(),
    /** Las apps que ya enviaron alguna, por su identificador, y cómo se llaman. */
    val apps: Map<String, String> = emptyMap(),
    val muted: Set<String> = emptySet(),
)

/**
 * Manda las notificaciones de este celular a los PC que pueden verlo. Apagado de fábrica, y al quedarse sin ninguno: por eso
 * [change] cambia [settings]. [AlertPlan] decide cuáles y a qué ritmo. [awake]: que el celular no se duerma mientras haya algo que
 * enviar o que confirmar; se repite mientras dure.
 */
class Alerts(
    private val core: MirrorCore,
    own: String,
    private val settings: StateFlow<AppSettings>,
    private val change: ((AppSettings) -> AppSettings) -> Unit,
    private val allowed: StateFlow<Set<String>>,
    private val notes: Stored<Notes>,
    private val scope: CoroutineScope,
    private val clock: () -> Long,
    private val awake: (Boolean) -> Unit,
    /** De una en una y en orden: nada de lo de aquí dentro lleva candado. */
    private val serial: CoroutineDispatcher = Dispatchers.Default.limitedParallelism(1),
) {
    private val plan = AlertPlan(own)

    /** Hay algo nuevo que mirar. */
    private val news = Channel<Unit>(Channel.CONFLATED)

    /** Las que el PC no ha confirmado, por PC y número, y cuándo se dejan de esperar. */
    private val flying = HashMap<Pair<String, String>, Long>()

    /** Cuándo se le preguntó la versión a cada PC del que no se sabe, o que la tenía antigua. */
    private val asked = HashMap<String, Long>()

    /** Los que ve la nube. */
    private var online = emptySet<String>()

    val view: StateFlow<AlertsView> = combine(settings, allowed, notes.flow, ::viewOf)
        .stateIn(scope, SharingStarted.Eagerly, viewOf(settings.value, allowed.value, notes.value))

    private fun viewOf(settings: AppSettings, allowed: Set<String>, notes: Notes) = AlertsView(
        settings.alerts && allowed.isNotEmpty(), allowed.filter { pc -> notes.versions[pc]?.let(::shows) == false }.toSet(), notes.alertApps, settings.mutedApps,
    )

    init {
        scope.launch(serial) {
            while (true) {
                news.receive()
                if (plan.rests && flying.isEmpty()) continue
                do awake(true) while (step())
                awake(false)
            }
        }
        scope.launch(serial) {
            var before = allowed.value
            combine(allowed, view) { pcs, now -> Triple(pcs, now.on, now.muted) }.distinctUntilChanged().collect { (_, on, muted) ->
                val pcs = allowed.value
                // Se verían apagadas, y el siguiente PC que se permitiera empezaría a recibirlas sin que nadie lo hubiera querido.
                // Solo si los había: al encender el celular, sus claves pueden tardar y la lista llega vacía.
                if (pcs.isEmpty() && before.isNotEmpty()) change { if (allowed.value.isEmpty()) it.copy(alerts = false) else it }
                before = pcs
                // Antes que lo demás: de un PC que ya no puede verlas hay que retirar también las que se apagan a la vez.
                plan.allow(pcs)
                plan.drop { !on || it in muted }
                if (on) ask(clock())
                news.trySend(Unit)
            }
        }
    }

    // --- Lo que cuenta el oyente de Android. Leer cada una lleva su tiempo, y él espera: se hace aquí.

    fun connected(active: () -> List<PhoneNotice>) = act { plan.connected(active()) }

    /** [notice] en null: no se pudo leer. */
    fun posted(notice: () -> PhoneNotice?) = act {
        if (settings.value.alerts && allowed.value.isNotEmpty()) notice()?.let { plan.posted(it, settings.value.mutedApps, clock()) }
    }

    fun removed(key: String) = act { plan.removed(key) }

    private fun act(what: () -> Unit) {
        scope.launch(serial) {
            what()
            news.trySend(Unit)
        }
    }

    // --- Lo que cuenta el núcleo

    fun on(event: CoreEvent) {
        when (event) {
            is CoreEvent.Presence -> event.state?.takeIf { it.kind == DeviceKind.PC }?.let { told(event.peer, it.appVersion) }
            is CoreEvent.AlertEnded -> act { flying -= event.peer to event.key }
            is CoreEvent.Cloud -> act {
                val now = event.members.filter { it.online }.map { it.id }.toSet()
                // Quizá vuelve porque lo actualizaron, y la nube no sabe de versiones.
                asked -= now - online
                online = now
            }
            else -> Unit
        }
    }

    private fun told(pc: String, version: String) {
        if (notes.value.versions[pc] != version) notes.update { it.copy(versions = it.versions + (pc to version)) }
        news.trySend(Unit)
    }

    // --- Envío, siempre en [serial]

    /** Hace lo que toque. Falso si ya no queda nada que enviar ni que esperar. */
    private suspend fun step(): Boolean {
        val now = clock()
        flying.values.removeIf { it <= now }
        if (!plan.rests) {
            val answer = ask(now)
            if (answer > now) return waited(answer - now)
        }
        when (val next = plan.next(now)) {
            is AlertPlan.Step.Show -> send(next.key, now, allowed.value) { pc ->
                CoreCommand.Alert(pc, next.key, next.notice.app, next.notice.name, next.notice.title, next.notice.text)
            }.let { sent -> if (sent) remember(next.notice) }
            is AlertPlan.Step.Remove -> send(next.key, now, next.pc?.let(::setOf) ?: allowed.value) { pc -> CoreCommand.AlertGone(pc, next.key) }
            is AlertPlan.Step.Wait -> return waited(next.ms)
            AlertPlan.Step.Rest -> return waited((flying.values.minOrNull() ?: return false) - now)
        }
        return true
    }

    /** Espera eso, o a que haya algo nuevo que mirar. */
    private suspend fun waited(ms: Long): Boolean {
        withTimeoutOrNull(ms) { news.receive() }
        return true
    }

    /**
     * Pregunta su versión a los PC de los que no se sabe, y de vez en cuando a los que la tenían antigua, por si los
     * actualizaron. Devuelve hasta cuándo conviene esperar a los primeros.
     */
    private fun ask(now: Long): Long = allowed.value.maxOfOrNull { pc ->
        val version = notes.value.versions[pc]
        if (version?.let(::shows) == true) return@maxOfOrNull 0L
        val last = asked[pc]
        val again = if (version == null) AGAIN_MS else OUTDATED_AGAIN_MS
        val since = if (last != null && now - last < again) last else now.also {
            asked[pc] = it
            core.send(CoreCommand.Probe(pc))
        }
        if (version == null) since + ANSWER_MS else 0L
    } ?: 0L

    /** Falso si ninguno de esos PC sabe enseñarlas. */
    private fun send(key: String, now: Long, to: Set<String>, command: (String) -> CoreCommand): Boolean {
        val pcs = to.filter { notes.value.versions[it]?.let(::shows) == true }
        for (pc in pcs) {
            flying[pc to key] = now + CONFIRM_MS
            core.send(command(pc))
        }
        return pcs.isNotEmpty()
    }

    /** Desde ahora sale en «Qué apps avisan». */
    private fun remember(notice: PhoneNotice) {
        if (notes.value.alertApps[notice.app] != notice.name) notes.update { it.copy(alertApps = it.alertApps + (notice.app to notice.name)) }
    }

    companion object {
        /** La primera versión que sabe enseñarlas en el PC. */
        private const val SINCE = "0.5.0"

        internal fun shows(version: String) = version == SINCE || isNewer(version, SINCE)

        /** Algo más de lo que el núcleo insiste con una. */
        private const val CONFIRM_MS = 12_000L

        /** Y de lo que espera a que un PC diga cómo está. */
        private const val ANSWER_MS = 3_000L
        private const val AGAIN_MS = 60_000L
        private const val OUTDATED_AGAIN_MS = 60 * 60_000L
    }
}
