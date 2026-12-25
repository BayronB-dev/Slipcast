package dev.mirror.app.core

import android.os.SystemClock

/** Lo que se puede afirmar del PC. Las pantallas lo traducen a cara, cable y palabras. */
sealed interface PcStatus {
    /** Se está preguntando y nadie contestó todavía. */
    data object Searching : PcStatus

    /** Responde. [near]: por la red local, sin pasar por internet. */
    data class On(
        val near: Boolean,
        val locked: Boolean = false,
        val userSession: Boolean = true,
        val busy: Boolean = false,
        /** Sabe que no puede mostrar su pantalla: entrar no serviría. */
        val noPicture: Boolean = false,
    ) : PcStatus

    /** [since]: hora Unix en ms en que se despidió. */
    data class Suspended(val since: Long) : PcStatus
    data class Off(val since: Long) : PcStatus
    data object Restarting : PcStatus

    /** Se le envió la señal de encendido en [since] (reloj monótono) y aún no responde. */
    data class Starting(val since: Long) : PcStatus

    data class Silent(val why: Silence) : PcStatus

    /** Contesta, pero con una versión de Slipcast que no se entiende con esta. */
    data class OtherVersion(val which: Outdated) : PcStatus

    /** Está apagado, o puede estarlo: tiene sentido encenderlo. */
    val wakeable: Boolean
        get() = when (this) {
            is Off, is Suspended -> true
            is Silent -> why == Silence.UNKNOWN || why == Silence.HOUSE_ALIVE || why == Silence.HOUSE_SILENT
            else -> false
        }
}

/** Por qué calla el PC, hasta donde se sabe. */
enum class Silence {
    UNKNOWN,
    /** El ayudante sigue en línea: hay corriente e internet en casa. */
    HOUSE_ALIVE,
    /** El ayudante tampoco está en línea. */
    HOUSE_SILENT,
    /** El que no tiene red es este celular. */
    PHONE_OFFLINE,
    /** El PC avisó de que Slipcast se cerraba allí. */
    MIRROR_CLOSED,
    /** Dijo que reiniciaba y no ha vuelto. */
    RESTART_STUCK,
    /** El punto de encuentro dice que olvidó a este celular: hay que unirlos otra vez. */
    FORGOTTEN,
}

/** Qué se sabe de los ayudantes de un PC, de menos a más útil: si hay varios, cuenta el mejor. */
enum class Helper {
    NONE,
    OFFLINE,
    /** Aún no contestó, y la nube no dice nada de él. */
    UNKNOWN,
    /** Contesta, pero ahora no puede: no está en la red de casa o su hora está mal. */
    UNABLE,
    ONLINE,
}

/**
 * Lo que se sabe de un ayudante. Lo que contesta él vale más que lo que dice la nube, que tarda un
 * minuto en notar que alguien se fue. Una sola pregunta perdida no dice nada.
 */
data class HelperMemory(
    /** Si la nube lo ve; null si no dice nada de él. */
    private val listed: Boolean? = null,
    /** Lo último que contestó: si está listo. Null si no se le preguntó o dejó de contestar. */
    private val ready: Boolean? = null,
    private val misses: Int = 0,
) {
    val status: Helper
        get() = when {
            ready != null -> if (ready) Helper.ONLINE else Helper.UNABLE
            listed == false || misses >= 2 -> Helper.OFFLINE
            listed == true -> Helper.ONLINE
            else -> Helper.UNKNOWN
        }

    /** Al volver a la nube, lo que no contestó antes deja de contar. */
    fun listed(online: Boolean?) = copy(listed = online, misses = if (online == true && listed != true) 0 else misses)

    fun answered(state: HostState?) = copy(ready = state?.wakeReady ?: true, misses = 0)
    fun missed() = copy(ready = ready.takeIf { misses == 0 }, misses = misses + 1)

    /** Se preguntó hace demasiado: hay que volver a comprobarlo. */
    fun doubted() = copy(ready = null, misses = 0)

    /** Una pregunta sin respuesta que aún hay que confirmar. */
    val doubtful: Boolean get() = misses == 1
}

/** Por qué no sirvió el último intento de encenderlo. */
enum class WakeFailure {
    /** La señal no pudo salir por ninguna vía. */
    UNSENT,
    NO_ANSWER,
}

/** Cómo se dibuja el cable. */
enum class Link { NONE, SEARCHING, HOME, DIRECT, RELAY, BROKEN }

/** El mismo instante en el reloj monótono y en hora Unix, en ms. La hora puede saltar; los plazos, no. */
data class Now(val mono: Long, val wall: Long) {
    companion object {
        fun current() = Now(SystemClock.elapsedRealtime(), System.currentTimeMillis())
    }
}

/** Lo que puede cambiar la opinión sobre el PC. */
sealed interface PcNews {
    /** La pantalla quedó a la vista y se empieza a preguntar. */
    data object Look : PcNews
    /** El usuario pide volver a intentarlo. */
    data object Retry : PcNews

    data class Probed(val reachable: Reachability, val state: HostState? = null) : PcNews
    data class OtherVersion(val which: Outdated) : PcNews
    data class SessionUp(val path: PathKind) : PcNews
    data object SessionBroken : PcNews
    data class SessionOver(val reason: DisconnectReason) : PcNews

    /** El PC avisó de por qué dejaría de responder, hace [ageMs]. */
    data class Farewell(val reason: FarewellReason, val ageMs: Long = 0) : PcNews
    /** Lo que se sabe del ayudante dice si en casa hay corriente e internet. */
    data class House(val helper: Helper) : PcNews
    data class PhoneNetwork(val online: Boolean) : PcNews
    /** El punto de encuentro dice que ese PC ya no conoce a este celular. */
    data object Forgotten : PcNews

    /** El PC aceptó una acción de energía pedida desde aquí. */
    data class Ordered(val action: PowerAction) : PcNews
    data object OrderCancelled : PcNews
    data object WakeSent : PcNews
    /** La señal de encendido no pudo salir por ninguna vía. */
    data object WakeUnsent : PcNews

    /** Venció [PcMemory.deadline]. */
    data object Tick : PcNews
}

/**
 * Lo que se sabe del PC y lo que se muestra. Es inmutable: cada noticia da otra memoria.
 *
 * Una respuesta basta para afirmar que está encendido. El silencio, en cambio, se confirma:
 * hacen falta dos preguntas perdidas, porque una red inalámbrica pierde alguna a menudo.
 */
data class PcMemory(
    val shown: PcStatus = PcStatus.Searching,
    val farewell: Goodbye? = null,
    val order: Order? = null,
    val wakeFailure: WakeFailure? = null,
    /** Lo que tardó en responder la última vez que se encendió desde aquí. */
    val wokeInMs: Long? = null,
    /** La señal enviada desde aquí lo encendió estando apagado. */
    val woke: Boolean = false,
    private val last: PcStatus.On? = null,
    private val aliveAt: Long? = null,
    /** Lo último que contestó no se entendía. */
    private val outdated: Outdated? = null,
    private val misses: Int = 0,
    private val lookingSince: Long? = null,
    private val wakingSince: Long? = null,
    private val session: Session = Session.NONE,
    private val offlineSince: Long? = null,
    private val helper: Helper = Helper.NONE,
    private val forgotten: Boolean = false,
) {
    /** Se le envió la señal de encendido y aún no contesta. */
    val waking: Boolean get() = wakingSince != null

    /** [at] en el reloj monótono; [since], la misma hora en Unix. */
    data class Goodbye(val reason: FarewellReason, val at: Long, val since: Long)
    data class Order(val action: PowerAction, val at: Long, val since: Long)
    enum class Session { NONE, LOCAL, DIRECT, RELAY, BROKEN }

    val link: Link
        get() = when {
            session == Session.BROKEN -> Link.BROKEN
            session == Session.RELAY -> Link.RELAY
            shown == PcStatus.Silent(Silence.FORGOTTEN) -> Link.NONE
            shown is PcStatus.On -> if (shown.near) Link.HOME else Link.DIRECT
            shown is PcStatus.Searching || shown is PcStatus.Starting || shown is PcStatus.Restarting -> Link.SEARCHING
            // Se sabe por qué calla, pero en esta visita aún no se ha comprobado.
            farewell != null && lookingSince != null && farewell.at < lookingSince && misses == 0 && offlineSince == null -> Link.SEARCHING
            else -> Link.NONE
        }

    fun next(news: PcNews, now: Now): PcMemory = absorb(news, now).judge(now)

    /** Cuándo puede cambiar lo que se muestra aunque no haya noticias. */
    fun deadline(mono: Long): Long? = listOfNotNull(
        lookingSince?.plus(GRACE_MS),
        lookingSince?.plus(CONFIRM_MS),
        aliveAt?.plus(CONFIRM_MS),
        aliveAt?.plus(FRESH_MS),
        offlineSince?.plus(OFFLINE_MS),
        wakingSince?.plus(WAKE_MS),
        farewell?.at?.plus(CLOSED_MS),
        farewell?.at?.plus(RESTART_MS),
    ).filter { it > mono }.minOrNull()

    /** Pausa antes de la siguiente pregunta. Null: no hace falta, la sesión abierta ya lo dice. */
    fun probeDelay(): Long? = when {
        session != Session.NONE && session != Session.BROKEN -> null
        shown is PcStatus.Searching || shown is PcStatus.On && misses > 0 -> 800
        shown is PcStatus.Starting || shown is PcStatus.Restarting -> 1500
        shown is PcStatus.On -> 5000
        else -> 3000
    }

    private fun absorb(news: PcNews, now: Now): PcMemory = when (news) {
        PcNews.Look -> copy(lookingSince = now.mono, misses = 0)
        PcNews.Retry -> copy(lookingSince = now.mono, misses = 0, aliveAt = null, shown = PcStatus.Searching)
        is PcNews.Probed -> probed(news, now)
        is PcNews.OtherVersion ->
            if (leaving(now)) this else alive(last?.near ?: false, null, now).copy(outdated = news.which)
        is PcNews.SessionUp -> alive(news.path == PathKind.LOCAL, null, now).copy(
            session = when (news.path) {
                PathKind.LOCAL -> Session.LOCAL
                PathKind.DIRECT -> Session.DIRECT
                PathKind.RELAY -> Session.RELAY
            },
        )
        PcNews.SessionBroken -> if (session == Session.NONE) this else copy(session = Session.BROKEN)
        is PcNews.SessionOver -> sessionOver(news.reason, now)
        is PcNews.Farewell -> goodbye(news, now)
        is PcNews.House -> copy(helper = news.helper)
        is PcNews.PhoneNetwork -> phoneNetwork(news.online, now)
        is PcNews.Ordered -> copy(order = Order(news.action, now.mono, now.wall))
        PcNews.OrderCancelled -> copy(order = null)
        PcNews.WakeSent -> when {
            shown is PcStatus.On -> this
            wakingSince != null -> copy(wakeFailure = null)
            else -> copy(wakingSince = now.mono, wakeFailure = null, misses = 0)
        }
        PcNews.WakeUnsent -> if (wakingSince == null) this else copy(wakingSince = null, wakeFailure = WakeFailure.UNSENT)
        // Es más nuevo que lo último que contestó. Si vuelve a contestar, es que lo conoce.
        PcNews.Forgotten -> copy(forgotten = true, aliveAt = null)
        PcNews.Tick -> this
    }

    private fun probed(news: PcNews.Probed, now: Now): PcMemory = when {
        news.reachable != Reachability.NONE ->
            if (leaving(now)) this else alive(news.reachable == Reachability.LOCAL, news.state, now)
        // Sin red en el celular, que nadie conteste no dice nada del PC.
        offlineSince != null -> this
        else -> copy(misses = misses + 1)
    }

    /** Acaba de despedirse: que conteste no quiere decir que siga encendido ni que haya vuelto. */
    private fun leaving(now: Now) = farewell != null && now.mono - farewell.at < farewell.reason.lingerMs

    private fun alive(near: Boolean, state: HostState?, now: Now) = copy(
        // Su lista de códecs va vacía cuando sabe que no puede, y también recién arrancado, cuando aún no lo sabe.
        last = if (state != null) PcStatus.On(near, state.locked, state.userSession, state.busy, noPicture = state.remoteReady && state.codecs.isEmpty())
        else (last ?: PcStatus.On(near)).copy(near = near),
        aliveAt = now.mono,
        outdated = null,
        misses = 0,
        farewell = null,
        offlineSince = null,
        // Solo es una medida buena si se estuvo mirando desde que se envió la señal y no estaba ya encendido.
        wokeInMs = wakingSince?.takeIf { lookingSince != null && lookingSince <= it }?.let { now.mono - it }?.takeIf { it >= BOOT_MS } ?: wokeInMs,
        // Salir de una suspensión es más fácil que arrancar: eso no lo prueba.
        woke = woke || wakingSince != null && now.mono - wakingSince >= BOOT_MS && farewell?.reason != FarewellReason.SUSPEND,
        forgotten = false,
        wakingSince = null,
        wakeFailure = null,
    )

    private fun sessionOver(reason: DisconnectReason, now: Now): PcMemory {
        val over = copy(session = Session.NONE)
        return when (reason) {
            DisconnectReason.LOST, DisconnectReason.UNREACHABLE -> over.copy(misses = maxOf(misses, 2))
            DisconnectReason.FORGOTTEN -> over
            // Cerrarla estando cortada no prueba que el PC siga ahí.
            else -> if (session == Session.NONE || session == Session.BROKEN) over else over.copy(aliveAt = now.mono, misses = 0)
        }
    }

    private fun goodbye(news: PcNews.Farewell, now: Now): PcMemory {
        val told = Goodbye(news.reason, now.mono - news.ageMs, now.wall - news.ageMs)
        val known = farewell
        return when {
            // Desde entonces ya volvió a responder.
            aliveAt != null && aliveAt > told.at + told.reason.lingerMs -> this
            // La misma, contada otra vez por la nube, o una anterior.
            known != null && (known.since > told.since + SAME_MS || known.reason == told.reason && known.since > told.since - SAME_MS) -> this
            else -> copy(farewell = told, session = Session.NONE, order = null)
        }
    }

    private fun phoneNetwork(online: Boolean, now: Now): PcMemory = when {
        !online -> if (offlineSince != null) this else copy(offlineSince = now.mono)
        offlineSince == null -> this
        else -> {
            val back = copy(offlineSince = null, misses = 0, lookingSince = lookingSince?.let { now.mono })
            if (shown == PcStatus.Silent(Silence.PHONE_OFFLINE)) back.copy(aliveAt = null, shown = PcStatus.Searching) else back
        }
    }

    private fun judge(now: Now): PcMemory {
        var memory = this
        val silent = misses >= 2 && now.mono - maxOf(aliveAt ?: 0, lookingSince ?: 0) >= CONFIRM_MS
        if (order != null && now.mono - order.at >= ORDER_MS) memory = memory.copy(order = null)
        if (wakingSince != null && silent && now.mono - wakingSince >= WAKE_MS) {
            memory = memory.copy(wakingSince = null, wakeFailure = WakeFailure.NO_ANSWER)
        }
        if (farewell?.reason == FarewellReason.RESTART && now.mono - farewell.at >= RESTART_FORGET_MS) {
            memory = memory.copy(farewell = null)
        }
        val expected = memory.order
        if (silent && memory.farewell == null && expected != null) {
            val reason = when (expected.action) {
                PowerAction.SHUTDOWN -> FarewellReason.SHUTDOWN
                PowerAction.RESTART -> FarewellReason.RESTART
                PowerAction.SUSPEND -> FarewellReason.SUSPEND
                PowerAction.LOCK -> null
            }
            memory = memory.copy(farewell = reason?.let { Goodbye(it, expected.at, expected.since) }, order = null)
        }
        return memory.copy(shown = memory.status(now.mono, silent))
    }

    private fun status(now: Long, silent: Boolean): PcStatus {
        val on = last ?: PcStatus.On(near = false)
        return when {
            session != Session.NONE && session != Session.BROKEN -> on.copy(busy = true)
            offlineSince != null && now - offlineSince >= OFFLINE_MS -> PcStatus.Silent(Silence.PHONE_OFFLINE)
            wakingSince != null -> PcStatus.Starting(wakingSince)
            // Es lo que hay que arreglar, calle por lo que calle.
            forgotten -> PcStatus.Silent(Silence.FORGOTTEN)
            farewell != null -> explain(farewell, now)
            session == Session.BROKEN -> on.copy(busy = true)
            silent -> PcStatus.Silent(guess())
            lookingSince == null -> shown
            aliveAt != null && (aliveAt >= lookingSince || now - aliveAt < FRESH_MS) -> outdated?.let(PcStatus::OtherVersion) ?: on
            now - lookingSince < GRACE_MS -> shown
            else -> PcStatus.Searching
        }
    }

    private fun explain(told: Goodbye, now: Long): PcStatus = when (told.reason) {
        FarewellReason.SHUTDOWN -> PcStatus.Off(told.since)
        FarewellReason.SUSPEND -> PcStatus.Suspended(told.since)
        FarewellReason.RESTART ->
            if (now - told.at < RESTART_MS) PcStatus.Restarting else PcStatus.Silent(Silence.RESTART_STUCK)
        // Suele ser una actualización: vuelve en segundos.
        FarewellReason.SERVICE_STOP ->
            if (now - told.at < CLOSED_MS) PcStatus.Searching else PcStatus.Silent(Silence.MIRROR_CLOSED)
    }

    private fun guess(): Silence = when (helper) {
        Helper.ONLINE, Helper.UNABLE -> Silence.HOUSE_ALIVE
        Helper.OFFLINE -> Silence.HOUSE_SILENT
        Helper.NONE, Helper.UNKNOWN -> Silence.UNKNOWN
    }

    companion object {
        /** Al volver a la app, lo que ya se veía aguanta este tiempo: la respuesta suele llegar antes. */
        private const val GRACE_MS = 500L
        private const val CONFIRM_MS = 3000L
        private const val FRESH_MS = 10_000L
        private const val OFFLINE_MS = 2000L
        private const val SAME_MS = 90_000L
        private const val ORDER_MS = 120_000L
        private const val CLOSED_MS = 20_000L
        private const val RESTART_MS = 300_000L
        private const val RESTART_FORGET_MS = 3_600_000L
        /** Ningún PC arranca en menos: si contesta antes, no estaba apagado. */
        private const val BOOT_MS = 10_000L

        /** Lo que Slipcast puede seguir contestando después de despedirse. */
        private val FarewellReason.lingerMs
            get() = when (this) {
                // Windows cierra antes lo que haya abierto: en este PC, hasta 20 s. En volver a arrancar tarda 45.
                FarewellReason.SHUTDOWN, FarewellReason.RESTART -> 30_000L
                FarewellReason.SUSPEND, FarewellReason.SERVICE_STOP -> 5000L
            }

        /** Un arranque completo en este PC ronda el minuto; con actualizaciones pendientes, bastante más. */
        const val WAKE_MS = 150_000L
    }
}
