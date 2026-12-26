package dev.mirror.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.transformLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.Serializable

/** Todo lo que las pantallas muestran del PC elegido. */
data class PcView(
    val peer: Peer,
    val status: PcStatus,
    val link: Link,
    val power: PowerStep? = null,
    val wake: WakeStep? = null,
    val wakeFailure: WakeFailure? = null,
    /** La señal que no sirvió salió solo por este Wi-Fi, que puede no ser el de casa aunque se parezca. */
    val wakeDoubtful: Boolean = false,
    /** Por qué no se puede encender desde aquí y ahora; null si se puede intentar. */
    val wakeBlock: WakeBlock? = null,
    /** Lo último que dijo el PC: su Windows permite que lo enciendan. */
    val wakeReady: Boolean = true,
    /** Hay Wi-Fi o cable, pero no parece el de casa. */
    val strangeNetwork: Boolean = false,
    /** Hay una sesión abierta con él. */
    val connected: Boolean = false,
    /** El PC está viendo la pantalla de este celular. */
    val watching: Boolean = false,
    /** Los ayudantes que presentó este PC, por su identificador. */
    val helpers: Map<String, Helper> = emptyMap(),
    /** Si se apaga ahora, desde aquí no se podrá volver a encender. */
    val noWayBack: Boolean = false,
    /** Alguna vez se encendió desde aquí: se sabe que funciona. */
    val proven: Boolean = false,
    /** La versión de Slipcast que lleva; null mientras no la haya contado. */
    val version: String? = null,
) {
    val helper: Helper get() = helpers.values.maxOrNull() ?: Helper.NONE
    val canWake: Boolean get() = wakeBlock == null
}

enum class WakeBlock {
    /** Aún no se conoce la dirección física del PC: la cuenta él al contestar. */
    NO_ADDRESS,
    /** Fuera de casa y sin ayudante: no hay por dónde enviar la señal. */
    NO_HELPER,
    /** Fuera de casa, y aún no se sabe si el ayudante está. */
    HELPER_UNKNOWN,
    HELPER_OFFLINE,
    HELPER_UNABLE,
}

/** Una acción de energía pedida desde aquí. */
sealed interface PowerStep {
    val action: PowerAction

    data class Asked(override val action: PowerAction) : PowerStep
    /** El PC avisa en su pantalla unos segundos antes de hacerla. */
    data class Accepted(override val action: PowerAction) : PowerStep
    /** Se pidió deshacerla y el PC aún no contesta. */
    data class Cancelling(override val action: PowerAction) : PowerStep
    data class Refused(override val action: PowerAction, val why: Refusal) : PowerStep

    /** El estado del PC ya cuenta cómo acabó. */
    fun settled(status: PcStatus): Boolean = when (this) {
        is Asked -> false
        is Accepted -> status !is PcStatus.On || action == PowerAction.LOCK && status.locked
        is Cancelling -> status !is PcStatus.On
        is Refused -> (why == Refusal.TOO_LATE || why == Refusal.CANCEL_UNHEARD) && status !is PcStatus.On
    }

    /** Todavía hay tiempo de arrepentirse. Bloquear es inmediato y no hace perder nada. */
    val reversible: Boolean get() = (this is Asked || this is Accepted) && action != PowerAction.LOCK
}

enum class Refusal {
    NO_ANSWER,
    UNSUPPORTED,
    FAILED,
    /** Se quiso cancelar y el PC ya se estaba apagando. */
    TOO_LATE,
    /** Se quiso cancelar y no contestó: puede que lo haga igualmente. */
    CANCEL_UNHEARD,
}

/** Encendido en marcha. */
data class WakeStep(
    /** Reloj monótono. */
    val since: Long,
    /** Lo que tardó la última vez, o una estimación si es la primera. */
    val usualMs: Long,
    val sent: Boolean,
    /** Un ayudante confirmó que la envió desde casa. */
    val helped: Boolean,
)

/** Cómo va la unión con un PC. */
sealed interface Pairing {
    data object Idle : Pairing
    /** Se le habló al PC y aún no contesta. */
    data object Joining : Pairing
    /**
     * Enseñar estas cifras, que hay que escribir en [pc]. [left]: las veces que se puede intentar todavía. Son
     * tres, y las cifras no cambian de una a otra.
     */
    data class Digits(val pc: String, val digits: String, val left: Int) : Pairing
    /** Los dos equipos se reconocieron: falta aceptar el aviso de Windows. */
    data object Confirm : Pairing
    data class Joined(val peer: Peer) : Pairing
    data class Failed(val reason: PairingError) : Pairing
    /** No se intentó: este celular no está en ninguna red donde pueda haber un PC al lado. */
    data object NoNetwork : Pairing

    /** Todavía puede acabar bien. */
    val ongoing: Boolean get() = this == Joining || this is Digits || this == Confirm
}

/** Los PC cercanos con la pantalla de unir abierta. */
data class Nearby(
    /** Hay una red donde buscar. Sin ella ni se intenta. */
    val network: Boolean,
    val pcs: List<NearPc> = emptyList(),
    /** Ya debería haber aparecido alguno: si no hay ninguno, conviene explicar qué hacer. Se sigue buscando. */
    val late: Boolean = false,
)

/** Lo que conviene recordar entre aperturas. No es secreto. */
@Serializable
data class Notes(
    /** El PC elegido. */
    val pc: String? = null,
    /** El último al que se le envió algo con «Compartir»: lo recuerda [FileSender]. */
    val sharedWith: String? = null,
    val farewells: Map<String, SavedFarewell> = emptyMap(),
    val wakeMs: Long? = null,
    val wakes: Map<String, SavedWake> = emptyMap(),
    /** Veces que se pulsó «Entrar» en la app, hasta donde le importa a [EnterOffer]. */
    val entries: Int = 0,
    /** Lo que recuerda [Closures]: el último arranque del celular del que avisó Android, cuándo la cerró y si no la arrancó. */
    val boot: Int = 0,
    val closures: List<Long> = emptyList(),
    val missedBoot: Boolean = false,
    /** La versión a la que se dijo «Ahora no»: lo recuerda [Updater]. */
    val laterVersion: String? = null,
    /** Ya se ofreció oír este celular en el PC: lo recuerda [SoundOffer]. */
    val soundOffered: Boolean = false,
    /** El PC para el que falta ofrecer manejar este celular: lo recuerda [ControlOffer]. */
    val controlOffer: String? = null,
    /** Ya se explicó qué pasa con las notificaciones que van al PC. */
    val alertsTold: Boolean = false,
    /** Lo que recuerda [Alerts]: la versión que dijo llevar cada PC, y las apps que ya avisaron, con su nombre. */
    val versions: Map<String, String> = emptyMap(),
    val alertApps: Map<String, String> = emptyMap(),
)

@Serializable
data class SavedFarewell(val reason: FarewellReason, val since: Long)

/** Lo que hará falta saber para encender un PC cuando ya no pueda contarlo. */
@Serializable
data class SavedWake(
    val macs: List<Mac> = emptyList(),
    /** Su Windows lo permite. */
    val ready: Boolean = true,
    /** [LocalNetwork.id] de las redes en las que contestó de cerca. */
    val homes: List<String> = emptyList(),
    /** Alguna vez se encendió desde aquí. */
    val woke: Boolean = false,
)

/**
 * Convierte lo que cuenta el núcleo en lo que muestran las pantallas, y lo que piden las
 * pantallas en órdenes. [on] recibe todos los eventos, en orden y desde un solo hilo.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Repository(
    private val core: MirrorCore,
    private val peers: StateFlow<List<Peer>>,
    private val forgetPeer: (id: String, via: String?) -> Unit,
    private val notes: Stored<Notes>,
    /** El PC que está viendo este celular; lo sabe quien captura la pantalla. */
    viewer: StateFlow<String?>,
    private val waker: WakeOnLan,
    /** Este celular está en alguna red donde puede haber un PC al lado. */
    private val neighbors: () -> Boolean,
    private val clock: () -> Now,
    private val scope: CoroutineScope,
) : QuickAccess {
    private data class State(
        val id: String?,
        val memory: PcMemory,
        val about: SavedWake,
        val power: PowerStep? = null,
        val connected: Boolean = false,
        /** La versión de Slipcast que dijo llevar. */
        val version: String? = null,
        /** Lo último que dijo la nube: si lo ve. Null si no dice nada de él. */
        val listed: Boolean? = null,
        /** Cuándo dio señales de vida por última vez, en el reloj monótono. */
        val heard: Long? = null,
        val sent: Boolean = false,
        val helped: Boolean = false,
        /** Los ayudantes que contestaron que no pudieron. */
        val refused: Set<String> = emptySet(),
        /** Respuestas seguidas que llegaron por internet estando en esta red. */
        val distant: Int = 0,
        // Lo que sigue no depende del PC elegido.
        /** Wi-Fi y cable, por su [LocalNetwork.id]. */
        val networks: List<String> = emptyList(),
        val cloud: Boolean = false,
        /** Todos los que ve la nube o han contestado, también los que no son de este PC. */
        val helpers: Map<String, HelperMemory> = emptyMap(),
        /** Cuántas pantallas están preguntando por él. */
        val lookers: Int = 0,
    ) {
        val looked: Boolean get() = lookers > 0

        fun of(id: String?, memory: PcMemory, about: SavedWake) =
            State(id, memory, about, networks = networks, cloud = cloud, helpers = helpers, lookers = lookers)

        /** En una red como esta ya contestó de cerca. */
        val known: Boolean get() = networks.any { it in about.homes }

        /**
         * Desde aquí la señal puede llegarle. Mientras no se le haya visto de cerca en ninguna red, vale
         * cualquiera. Que conteste por internet dice que no, pero no a la primera: también en casa puede
         * adelantarse la nube.
         */
        val near: Boolean get() = networks.isNotEmpty() && distant < 2 && (known || about.homes.isEmpty() || "" in networks)
    }

    private val state = MutableStateFlow(choose(peers.value, notes.value.pc).let { State(it, recall(it), about(it)) })
    private val joining = MutableStateFlow<Pairing>(Pairing.Idle)
    /** El nombre del PC elegido entre los cercanos. */
    private var chosen = ""
    /** Lo último que se contó en [glance]. */
    private var told: Glance? = null
    private val found = MutableStateFlow<Nearby?>(null)
    /** Al cambiar de pantalla, la búsqueda que termina no debe apagar la que empieza. */
    private val seeking = Mutex()
    /** Llegó la respuesta a una pregunta. */
    private val answers = Channel<Unit>(Channel.CONFLATED)
    /** Conviene preguntar ya, sin esperar a la siguiente. */
    private val hurry = Channel<Unit>(Channel.CONFLATED)
    /** Lo mismo, a los ayudantes. */
    private val hurryHelpers = Channel<Unit>(Channel.CONFLATED)
    private var joinLimit: Job? = null
    private var powerLimit: Job? = null
    private var waking: Job? = null
    /** Lo último que se supo de la red y de la casa: también vale para el PC que se elija después. */
    @Volatile private var online = true
    @Volatile private var presence: Pair<CoreEvent.Cloud, Now>? = null

    /** Null: no hay ningún PC emparejado. */
    val pc: StateFlow<PcView?> =
        combine(state, peers, viewer, ::view).stateIn(scope, SharingStarted.Eagerly, view(state.value, peers.value, viewer.value))
    val pairing: StateFlow<Pairing> = joining.asStateFlow()

    /** Null: no se está buscando. */
    val nearby: StateFlow<Nearby?> = found.asStateFlow()
    override val glance: StateFlow<Glance?> = combine(state, peers) { now, all ->
        // Con la hora: despertarlo otra vez es otra espera, aunque se cuente igual.
        glanceOf(now, all) to (now.memory.shown as? PcStatus.Starting)?.since
    }.distinctUntilChanged().transformLatest { (next, waking) ->
        // Al despertar, este celular vuelve a entrar en la nube: mientras tanto vale lo que se sabía.
        if (next?.mood == Mood.UNKNOWN && told?.mood == Mood.AWAKE && told?.id == next.id) delay(DOUBT_MS)
        told = next
        emit(next)
        if (next?.mood == Mood.WAKING && waking != null) {
            delay(waking + PcMemory.WAKE_MS - clock().mono)
            told = glanceOf(state.value, peers.value, waking = false)
            emit(told)
        }
    }.stateIn(scope, SharingStarted.Eagerly, glanceOf(state.value, peers.value))
    val connection: StateFlow<Connection> =
        state.map(::connectionOf).stateIn(scope, SharingStarted.Eagerly, connectionOf(state.value))

    // --- Lo que piden las pantallas ---

    /** Pregunta por el PC y sus ayudantes sin parar. Llamarla solo mientras la pantalla está a la vista. */
    suspend fun watch(): Unit = coroutineScope {
        state.update { it.copy(lookers = it.lookers + 1) }
        try {
            news(PcNews.Look)
            launch { keepTime() }
            launch { askHelpers() }
            while (true) {
                val current = state.first { it.id != null && it.memory.probeDelay() != null }
                ask(current.id!!)
                withTimeoutOrNull(state.value.memory.probeDelay() ?: 0) { hurry.receive() }
            }
        } finally {
            state.update { it.copy(lookers = it.lookers - 1) }
        }
    }

    /**
     * Espera a que el PC elegido dé señales de vida después de [since], en el reloj monótono, y dice cuál es.
     * Null si no conviene entrar sin preguntar: lo está usando otro equipo, o no puede mostrar su pantalla.
     */
    suspend fun awake(since: Long): String? {
        val now = state.first { it.id != null && (it.heard ?: 0) >= since }
        return now.id.takeIf { (now.memory.shown as? PcStatus.On)?.run { !busy && !noPicture } == true }
    }

    fun retry() {
        news(PcNews.Retry)
        hurry.trySend(Unit)
        hurryHelpers.trySend(Unit)
    }

    fun select(id: String) {
        if (state.value.id == id) return
        notes.update { it.copy(pc = id) }
        state.update { it.of(id, recall(id), about(id)) }
        news(PcNews.PhoneNetwork(online))
        presence?.let { (event, at) -> cloud(event, at) } ?: house()
        news(PcNews.Look)
        answers.trySend(Unit)
        hurry.trySend(Unit)
    }

    /**
     * Busca los PC cercanos que se pueden unir, en [nearby]. Llamarla solo mientras la lista está a la vista:
     * enciende la radio cada segundo.
     */
    suspend fun seek(): Unit = seeking.withLock {
        try {
            val networks = flow {
                while (true) {
                    emit(neighbors())
                    // De la red que comparte este celular, Android no avisa.
                    delay(NETWORK_EVERY_MS)
                }
            }
            networks.distinctUntilChanged().collectLatest { network ->
                found.value = Nearby(network)
                core.send(CoreCommand.Seek(on = network))
                if (!network) return@collectLatest
                delay(NEARBY_LATE_MS)
                found.update { it?.copy(late = true) }
                while (true) {
                    // El núcleo la apaga a los diez minutos, por si alguien la olvidara.
                    delay(SEEK_AGAIN_MS)
                    core.send(CoreCommand.Seek(on = true))
                }
            }
        } finally {
            core.send(CoreCommand.Seek(on = false))
            found.value = null
        }
    }

    /**
     * Se une con un código. [cable]: llegó por adb, así que no hace falta que los dos estén en la misma red ni
     * espera a que termine otro intento.
     */
    fun pair(invite: String, cable: Boolean = false) {
        // La cámara lo lee varias veces por segundo.
        if (!cable && joining.value.ongoing) return
        if (!cable && !neighbors()) {
            joining.value = Pairing.NoNetwork
            return
        }
        begin()
        core.send(CoreCommand.AcceptInvite(invite.trim(), cable))
    }

    /** Se une a uno de [nearby]. Lo siguiente es [Pairing.Digits]. */
    fun join(pc: NearPc) {
        chosen = pc.name
        begin()
        core.send(CoreCommand.JoinNear(pc.addr))
    }

    private fun begin() {
        joining.value = Pairing.Joining
        joinLimit?.cancel()
        joinLimit = scope.launch {
            delay(JOIN_LIMIT_MS)
            // Que tampoco siga por su cuenta: el PC acabaría preguntando por un celular que ya dice que no pudo.
            if (joining.compareAndSet(Pairing.Joining, Pairing.Failed(PairingError.NO_ANSWER))) core.send(CoreCommand.CancelJoin)
        }
    }

    /** El usuario se arrepintió. */
    fun cancelPairing() {
        if (!joining.value.ongoing) return
        joinLimit?.cancel()
        joining.value = Pairing.Idle
        core.send(CoreCommand.CancelJoin)
    }

    /** La pantalla ya mostró cómo terminó el emparejamiento. */
    fun pairingSeen() {
        joining.update { if (it.ongoing) it else Pairing.Idle }
    }

    fun forget(id: String) {
        core.send(CoreCommand.Forget(id))
        drop(id)
    }

    override fun disconnect() = withPc { core.send(CoreCommand.Disconnect(it.id)) }

    fun power(action: PowerAction) = withPc { peer ->
        step(PowerStep.Asked(action), POWER_LIMIT_MS) { PowerStep.Refused(action, Refusal.NO_ANSWER) }
        core.send(CoreCommand.Power(peer.id, action))
    }

    override fun lock() = power(PowerAction.LOCK)

    /** No necesita sesión abierta. Hasta que el PC contesta no se da por hecho: puede ser tarde. */
    fun cancelPower() = withPc { peer ->
        val action = state.value.power?.takeIf { it.reversible }?.action ?: return@withPc
        step(PowerStep.Cancelling(action), POWER_LIMIT_MS) { PowerStep.Refused(action, Refusal.CANCEL_UNHEARD) }
        core.send(CoreCommand.CancelPower(peer.id))
    }

    /**
     * Lo intenta a la vez por la red local y por los ayudantes: no importa que lleguen las dos. Lo repite
     * durante el primer minuto, porque un PC que acaba de despedirse no escucha hasta que se apaga. No hace
     * nada si desde aquí no se puede: los accesos directos del icono lo ofrecen siempre.
     */
    override fun wake() = withPc { peer ->
        if (view(state.value, peers.value, null)?.canWake != true) return@withPc
        state.update { it.copy(sent = false, helped = false, refused = emptySet(), power = null) }
        // Una espera que venció sin que nadie mirara no cuenta para esta.
        val before = state.value.memory.shown as? PcStatus.Starting
        if (before != null && clock().mono - before.since >= PcMemory.WAKE_MS) news(PcNews.WakeUnsent)
        news(PcNews.WakeSent)
        hurry.trySend(Unit)
        waking?.cancel()
        waking = scope.launch {
            repeat(WAKE_ROUNDS) { round ->
                val now = state.value
                if (round > 0 && (now.id != peer.id || !now.memory.waking)) return@launch
                val pause = launch { delay(WAKE_ROUND_MS) }
                val helpers = helpersOf(peer.id, peers.value)
                val sent = send(peer, helpers)
                if (round == 0 && !sent && !helped(helpers)) {
                    news(PcNews.WakeUnsent)
                    pause.cancel()
                    return@launch
                }
                pause.join()
            }
        }
    }

    /** El usuario dice que esta red es la de su casa. */
    fun atHome() {
        state.update { it.copy(distant = 0) }
        learn { about, networks -> about.copy(homes = about.homes.plusHomes(networks)) }
    }

    // --- Lo que pasa ---

    /** [local]: [LocalNetwork.id] de las redes de Wi-Fi y cable, donde se puede difundir. */
    fun network(online: Boolean, local: List<String>) {
        this.online = online
        state.update { it.copy(networks = local, distant = 0) }
        news(PcNews.PhoneNetwork(online))
        if (online) {
            hurry.trySend(Unit)
            hurryHelpers.trySend(Unit)
        }
    }

    fun on(event: CoreEvent) {
        when (event) {
            is CoreEvent.PeerUpdated -> when {
                event.newlyPaired -> joined(event.peer)
                event.peer.via != null -> house()
            }
            is CoreEvent.Near -> found.update { it?.copy(pcs = event.pcs) }
            is CoreEvent.JoinDigits -> progress(Pairing.Digits(chosen, event.digits, event.left))
            CoreEvent.JoinConfirm -> progress(Pairing.Confirm)
            is CoreEvent.PairingFailed -> progress(Pairing.Failed(event.reason))
            is CoreEvent.PeerGone -> if (event.via == null) drop(event.peer) else {
                forgetPeer(event.peer, event.via)
                house()
            }
            is CoreEvent.Cloud -> cloud(event, clock()).also { presence = event to clock() }
            is CoreEvent.WakeResult -> state.update {
                if (event.sent) it.copy(helped = true) else it.copy(refused = it.refused + event.peer)
            }
            is CoreEvent.Farewell -> if (event.peer == state.value.id) {
                news(PcNews.Farewell(event.reason))
                // La nube puede tardar un minuto en enterarse.
                state.update { it.copy(listed = it.listed?.let { false }) }
            } else remember(event)
            is CoreEvent.Presence -> if (event.peer == state.value.id) answered(event) else helperAnswered(event)
            is CoreEvent.Forgotten -> if (event.peer == state.value.id) news(PcNews.Forgotten)
            is CoreEvent.OtherVersion -> if (event.peer == state.value.id) {
                news(PcNews.OtherVersion(event.which))
                answers.trySend(Unit)
            }
            else -> pc(event)
        }
    }

    /** Lo que llegue después de cancelar ya no le importa a nadie. */
    private fun progress(next: Pairing) = joining.update { if (it.ongoing) next else it }

    private fun joined(peer: Peer) {
        joinLimit?.cancel()
        joining.value = Pairing.Joined(peer)
        if (peer.kind != DeviceKind.PC) return
        // Aunque sea el mismo de antes: lo que se sabía era de otra instalación.
        notes.update { it.copy(farewells = it.farewells - peer.id) }
        state.update { it.copy(id = null) }
        select(peer.id)
    }

    /** Solo interesa lo que pasa con el PC elegido. */
    private fun pc(event: CoreEvent) {
        fun from(peer: String, action: () -> Unit) {
            if (peer == state.value.id) action()
        }
        when (event) {
            is CoreEvent.Connected -> from(event.peer) { connected(event.path) }
            is CoreEvent.PathChanged -> from(event.peer) { connected(event.path) }
            is CoreEvent.Interrupted -> from(event.peer) { news(PcNews.SessionBroken) }
            is CoreEvent.Disconnected -> from(event.peer) {
                state.update { it.copy(connected = false) }
                news(PcNews.SessionOver(event.reason))
            }
            is CoreEvent.PowerDone -> from(event.peer) { powerDone(event.result) }
            is CoreEvent.PowerCountdown -> from(event.peer) {
                if (event.seconds == 0) step(null) else if (state.value.power !is PowerStep.Cancelling) accepted(event.action)
            }
            is CoreEvent.CancelPower -> from(event.peer, ::cancelled)
            else -> Unit
        }
    }

    private fun answered(event: CoreEvent.Presence) {
        event.state?.let { told -> state.update { it.copy(version = told.appVersion) } }
        news(PcNews.Probed(event.reachable, event.state))
        if (event.reachable != Reachability.NONE) located(event.reachable == Reachability.LOCAL, event.state)
        answers.trySend(Unit)
    }

    private fun connected(path: PathInfo) {
        state.update { it.copy(connected = true) }
        news(PcNews.SessionUp(path.kind))
        // Por aquí ya se eligió el mejor camino: no hace falta que lo confirme otra respuesta.
        if (path.kind != PathKind.LOCAL) state.update { it.copy(distant = 2) }
        located(path.kind == PathKind.LOCAL, null)
    }

    /** Contestó: se anota lo que hará falta el día que no conteste. */
    private fun located(near: Boolean, told: HostState?) {
        state.update { it.copy(distant = if (near) 0 else it.distant + 1, heard = clock().mono) }
        learn { about, networks ->
            about.copy(
                // El PC cuenta solo la tarjeta que usa ahora. Si es la del Wi-Fi, quien lo despierta apagado es la de antes.
                macs = (told?.macs.orEmpty() + about.macs).distinct().take(MAX_MACS),
                ready = told?.wakeReady ?: about.ready,
                homes = if (near) about.homes.plusHomes(networks) else about.homes,
            )
        }
    }

    private fun helperAnswered(event: CoreEvent.Presence) {
        if (peers.value.none { it.id == event.peer && it.kind == DeviceKind.WATCHER }) return
        val after = state.updateAndGet {
            val known = it.helpers[event.peer] ?: HelperMemory()
            val now = if (event.reachable == Reachability.NONE) known.missed() else known.answered(event.state)
            it.copy(helpers = it.helpers + (event.peer to now))
        }
        if (after.helpers[event.peer]?.doubtful == true) hurryHelpers.trySend(Unit)
        house()
    }

    private fun powerDone(result: PowerResult) {
        if (result == PowerResult.CANCELLED) return cancelled()
        val step = state.value.power ?: return
        val cancelling = step is PowerStep.Cancelling
        when (result) {
            // Si ya se pidió cancelarla, esto se cruzó por el camino.
            PowerResult.SCHEDULED -> if (!cancelling) accepted(step.action)
            // El propio estado del PC lo cuenta: se le pregunta ya.
            PowerResult.DONE -> {
                news(PcNews.Ordered(step.action))
                step(null)
                hurry.trySend(Unit)
            }
            PowerResult.UNSUPPORTED -> refused(step.action, Refusal.UNSUPPORTED)
            PowerResult.FAILED -> refused(step.action, if (cancelling) Refusal.TOO_LATE else Refusal.FAILED)
            PowerResult.CANCELLED -> Unit
        }
    }

    private fun cancelled() {
        news(PcNews.OrderCancelled)
        step(null)
    }

    private fun accepted(action: PowerAction) {
        news(PcNews.Ordered(action))
        // Si para entonces sigue encendido, alguien lo canceló en el PC.
        step(PowerStep.Accepted(action), ACCEPTED_LIMIT_MS) { null }
    }

    private fun refused(action: PowerAction, why: Refusal) = step(PowerStep.Refused(action, why), NOTICE_MS) { null }

    /** Muestra [now] y, si nada lo cambia antes, pasa a [then] al cabo de [limit]. */
    private fun step(now: PowerStep?, limit: Long = 0, then: () -> PowerStep? = { null }) {
        powerLimit?.cancel()
        state.update { it.copy(power = now) }
        if (now == null) return
        powerLimit = scope.launch {
            delay(limit)
            val next = then()
            state.update { if (it.power == now) it.copy(power = next) else it }
            if (next != null) {
                delay(NOTICE_MS)
                state.update { if (it.power == next) it.copy(power = null) else it }
            }
        }
    }

    private fun cloud(event: CoreEvent.Cloud, at: Now) {
        val listed = event.members.filter { it.kind == DeviceKind.WATCHER }.associate { it.id to it.online }
        state.update { now ->
            val helpers = (now.helpers.keys + listed.keys).associateWith { (now.helpers[it] ?: HelperMemory()).listed(listed[it]) }
            now.copy(cloud = event.online, helpers = helpers)
        }
        house()

        val pc = event.members.find { it.id == state.value.id }
        if (pc?.online == true) {
            // Puede acabar de arrancar: se confirma preguntándole. Si nadie mira, basta con saber que volvió.
            if (state.value.memory.shown !is PcStatus.On) hurry.trySend(Unit)
            if (!state.value.looked) returned()
        } else if (pc?.farewell != null) {
            // La edad se mide con la hora del servidor, que no la dice: solo cuándo vio a cada uno por última
            // vez, y un celular dormido puede llevar media hora callado. La de este vale si encaja.
            val seen = event.members.maxOf { it.lastSeenMs }
            val serverThen = if (at.wall - seen in 0..QUIET_MS) at.wall else seen
            val age = serverThen - pc.lastSeenMs + clock().mono - at.mono
            news(PcNews.Farewell(pc.farewell, age))
        }
        // Lo último: así lo que se enseña fuera de la app cambia una sola vez.
        state.update { now -> now.copy(listed = event.members.find { it.id == now.id }?.online) }
    }

    /** Su última despedida ya no explica nada, salvo que sea de ahora mismo: Slipcast sigue un rato después de despedirse. */
    private fun returned() {
        val (id, left) = state.value.run { id to memory.farewell }
        if (id == null || left == null || clock().mono - left.at < LINGER_MS) return
        state.update { if (it.id == id) it.copy(memory = it.memory.copy(farewell = null)) else it }
        notes.update { it.copy(farewells = it.farewells - id) }
    }

    // --- Por dentro ---

    private suspend fun ask(id: String) {
        answers.tryReceive()
        hurry.tryReceive()
        core.send(CoreCommand.Probe(id))
        // Que el núcleo no conteste no debe dejar la pantalla esperando para siempre.
        withTimeoutOrNull(PROBE_LIMIT_MS) {
            select<Unit> {
                answers.onReceive {}
                // Algo cambió: lo preguntado antes ya no vale y no hay por qué esperarlo.
                hurry.onReceive { hurry.trySend(Unit) }
            }
        } ?: news(PcNews.Probed(Reachability.NONE))
    }

    /** Se les pregunta a ellos: la nube tarda en notar que alguien se quedó sin corriente. */
    private suspend fun askHelpers() {
        state.update { now -> now.copy(helpers = now.helpers.mapValues { it.value.doubted() }) }
        combine(state.map { it.id }, peers) { id, all -> helpersOf(id, all) }.distinctUntilChanged().collectLatest { helpers ->
            while (helpers.isNotEmpty()) {
                hurryHelpers.tryReceive()
                helpers.forEach { core.send(CoreCommand.Probe(it)) }
                withTimeoutOrNull(HELPERS_EVERY_MS) { hurryHelpers.receive() }
            }
        }
    }

    /** Envía la señal de encendido. Verdadero si salió por la red de este equipo. */
    private suspend fun send(peer: Peer, helpers: List<String>): Boolean {
        val macs = (state.value.about.macs + peer.macs).distinct()
        helpers.forEach { core.send(CoreCommand.Wake(it, peer.id, macs)) }
        // Lejos de casa, difundir aquí no serviría de nada: solo se intenta si no hay a quién pedírselo.
        return (state.value.near || helpers.isEmpty()) && waker.wake(macs) { state.update { it.copy(sent = true) } }
    }

    /** Espera a que alguno diga que la envió. No hace falta esperar más si ya todos dijeron que no. */
    private suspend fun helped(helpers: List<String>): Boolean {
        withTimeoutOrNull(HELPERS_LIMIT_MS) { state.first { it.helped || it.refused.containsAll(helpers) } }
        return state.value.helped
    }

    /** Avisa a la memoria cuando vence uno de sus plazos. */
    private suspend fun keepTime() = state.map { it.memory }.distinctUntilChanged().collectLatest { memory ->
        while (true) {
            val now = clock().mono
            delay((memory.deadline(now) ?: return@collectLatest) - now)
            news(PcNews.Tick)
        }
    }

    private fun news(news: PcNews) {
        val now = clock()
        val after = state.updateAndGet { before ->
            val memory = before.memory.next(news, now)
            before.copy(memory = memory, power = before.power?.takeUnless { it.settled(memory.shown) })
        }
        val id = after.id ?: return
        if (after.memory.woke) learn { about, _ -> about.copy(woke = true) }
        val farewell = after.memory.farewell?.let { SavedFarewell(it.reason, it.since) }
        notes.update { old ->
            old.copy(
                farewells = if (farewell == null) old.farewells - id else old.farewells + (id to farewell),
                wakeMs = after.memory.wokeInMs ?: old.wakeMs,
            )
        }
    }

    /** Cuenta a la memoria lo que dicen los ayudantes de la casa. */
    private fun house() {
        val now = state.value
        val own = helpersOf(now.id, peers.value)
        // Uno que este celular aún no conoce no le sirve para encender, pero también está en casa.
        val strangers = now.helpers.keys.filter { id -> peers.value.none { it.id == id } }
        val best = own.ifEmpty { strangers }.maxOfOrNull { (now.helpers[it] ?: HelperMemory()).status } ?: Helper.NONE
        // Si este celular no llega a la nube, que el ayudante calle no dice nada de la casa.
        news(PcNews.House(if (best == Helper.OFFLINE && !now.cloud) Helper.UNKNOWN else best))
    }

    /** Anota algo del PC elegido para cuando no pueda contarlo. */
    private fun learn(change: (about: SavedWake, networks: List<String>) -> SavedWake) {
        val id = state.value.id ?: return
        state.update { if (it.id == id) it.copy(about = change(it.about, it.networks)) else it }
        val about = state.value.takeIf { it.id == id }?.about ?: return
        if (notes.value.wakes[id] != about) notes.update { it.copy(wakes = it.wakes + (id to about)) }
    }

    /** La despedida de un PC que ahora no se muestra. */
    private fun remember(event: CoreEvent.Farewell) {
        if (peers.value.none { it.id == event.peer && it.kind == DeviceKind.PC }) return
        notes.update { it.copy(farewells = it.farewells + (event.peer to SavedFarewell(event.reason, clock().wall))) }
    }

    private fun about(id: String?) = notes.value.wakes[id] ?: SavedWake()

    private fun recall(id: String?): PcMemory {
        val saved = notes.value.farewells[id] ?: return PcMemory()
        val now = clock()
        return PcMemory(farewell = PcMemory.Goodbye(saved.reason, now.mono - (now.wall - saved.since).coerceAtLeast(0), saved.since))
    }

    private fun choose(peers: List<Peer>, wanted: String?): String? {
        val pcs = peers.filter { it.kind == DeviceKind.PC }
        return (pcs.find { it.id == wanted } ?: pcs.lastOrNull())?.id
    }

    private fun drop(id: String) {
        forgetPeer(id, null)
        notes.update { it.copy(farewells = it.farewells - id, wakes = it.wakes - id) }
        if (state.value.id != id) return
        val next = choose(peers.value.filter { it.id != id }, null)
        if (next != null) select(next) else state.update { it.of(null, PcMemory(), SavedWake()) }
    }

    private fun withPc(action: (Peer) -> Unit) {
        peers.value.find { it.id == state.value.id }?.let(action)
    }

    private fun connectionOf(state: State) = Connection(local = state.networks.isNotEmpty(), cloud = state.cloud)

    private fun view(state: State, peers: List<Peer>, viewer: String?): PcView? {
        val peer = peers.find { it.id == state.id } ?: return null
        val status = state.memory.shown
        val view = PcView(
            peer = peer,
            status = status,
            link = state.memory.link,
            power = state.power,
            wake = (status as? PcStatus.Starting)?.let {
                WakeStep(it.since, notes.value.wakeMs ?: FIRST_WAKE_MS, state.sent, state.helped)
            },
            wakeFailure = state.memory.wakeFailure,
            wakeDoubtful = !state.helped,
            wakeReady = state.about.ready,
            strangeNetwork = state.networks.isNotEmpty() && !state.near,
            connected = state.connected,
            watching = peer.id == viewer,
            helpers = helpersOf(peer.id, peers).associateWith { (state.helpers[it] ?: HelperMemory()).status },
            proven = state.about.woke,
            version = state.version,
        )
        return view.copy(
            wakeBlock = when {
                peer.macs.isEmpty() && state.about.macs.isEmpty() -> WakeBlock.NO_ADDRESS
                state.near -> null
                else -> when (view.helper) {
                    Helper.ONLINE -> null
                    Helper.UNABLE -> WakeBlock.HELPER_UNABLE
                    Helper.UNKNOWN -> WakeBlock.HELPER_UNKNOWN
                    Helper.OFFLINE -> WakeBlock.HELPER_OFFLINE
                    Helper.NONE -> WakeBlock.NO_HELPER
                }
            },
            noWayBack = status is PcStatus.On && !status.near && view.helper != Helper.ONLINE,
        )
    }

    /** [waking]: la señal de encendido salió hace poco y aún puede dar resultado. */
    private fun glanceOf(state: State, peers: List<Peer>, waking: Boolean = true): Glance? {
        val view = view(state, peers, null) ?: return null
        val shown = state.memory.shown
        val left = state.memory.farewell != null
        val mood = when {
            state.connected -> Mood.CONNECTED
            shown is PcStatus.OtherVersion -> Mood.OUTDATED
            shown == PcStatus.Silent(Silence.FORGOTTEN) -> Mood.FORGOTTEN
            // Si está en la nube es que volvió, aunque nadie se lo haya preguntado.
            state.listed == true || state.looked && shown is PcStatus.On -> Mood.AWAKE
            shown is PcStatus.Starting -> if (waking) Mood.WAKING else Mood.AWAY
            left && shown is PcStatus.Restarting -> Mood.RESTARTING
            left && shown is PcStatus.Suspended -> Mood.SUSPENDED
            left && shown is PcStatus.Off -> Mood.OFF
            state.listed == false -> Mood.AWAY
            else -> Mood.UNKNOWN
        }
        return Glance(view.peer.id, view.peer.name, mood, tapFor(mood, view.canWake))
    }

    companion object {
        /** El núcleo se rinde antes; esto es solo por si no contestara. */
        const val PROBE_LIMIT_MS = 8000L
        const val HELPERS_EVERY_MS = 10_000L
        /**
         * El núcleo se rinde en cuanto el PC calla 10 s. Si no calla es que atiende antes a otro celular, y eso
         * puede tardar: 45 s en escribir su número y 65 en aceptarlo.
         */
        const val JOIN_LIMIT_MS = 120_000L
        const val NEARBY_LATE_MS = 8000L
        const val NETWORK_EVERY_MS = 2000L
        const val SEEK_AGAIN_MS = 540_000L
        /** Lo que tarda este celular, como mucho, en volver a la nube después de dormir. */
        const val DOUBT_MS = 30_000L
        private const val LINGER_MS = 30_000L
        const val POWER_LIMIT_MS = 8000L
        /** El PC avisa 10 s en su pantalla; el resto es lo que tarda Windows en cerrar lo abierto. */
        const val ACCEPTED_LIMIT_MS = 45_000L
        const val NOTICE_MS = 8000L
        /** Lo que tarda este tipo de PC en arrancar y tener a Slipcast contestando. */
        const val FIRST_WAKE_MS = 60_000L
        const val WAKE_ROUNDS = 3
        const val WAKE_ROUND_MS = 30_000L
        /** Lo que el servidor deja callar a un celular, con un margen. */
        private const val QUIET_MS = 35 * 60_000L
        /** El núcleo repite la petición 5 s, y al ayudante enviarla puede costarle otros 2. */
        const val HELPERS_LIMIT_MS = 8000L
        private const val MAX_HOMES = 8
        private const val MAX_MACS = 4

        /** La de ahora, al final: si sobran, se olvida la que hace más que no se ve. */
        private fun List<String>.plusHomes(networks: List<String>): List<String> {
            val fresh = networks.filter { it.isNotEmpty() }
            return (this - fresh.toSet() + fresh).takeLast(MAX_HOMES)
        }

        private fun helpersOf(pc: String?, peers: List<Peer>): List<String> =
            if (pc == null) emptyList() else peers.filter { it.kind == DeviceKind.WATCHER && it.via == pc }.map { it.id }
    }
}
