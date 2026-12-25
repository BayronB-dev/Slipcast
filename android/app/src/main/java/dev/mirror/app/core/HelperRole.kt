package dev.mirror.app.core

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.transformLatest

/** Lo que tiene un equipo que se queda en casa para encender el PC. */
class HelperRole(
    val waker: WakeOnLan,
    /** Qué le falta para poder hacerlo; null si está listo. */
    val need: StateFlow<HelperNeed?>,
)

/** De lo primero que hay que resolver a lo último. */
enum class HelperNeed {
    /** No está unido con ningún PC. */
    PC,
    /** Ni Wi-Fi ni cable: la señal no tendría por dónde salir. */
    NETWORK,
    /** Hay red y se está entrando al punto de encuentro. */
    CONNECTING,
    /** No llega al punto de encuentro: desde fuera nadie puede pedirle nada. */
    INTERNET,
    /** El PC todavía no le presentó ningún celular que se lo pueda pedir. */
    PHONE,
}

/** Cómo está conectado este equipo. [cloud]: llega al punto de encuentro. */
data class Connection(val local: Boolean, val cloud: Boolean)

/** Al recuperar la red tarda un momento en llegar al punto de encuentro: no es una avería. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun helperNeeds(connection: Flow<Connection>, peers: Flow<List<Peer>>): Flow<HelperNeed?> =
    combine(connection, peers, ::helperNeed).distinctUntilChanged().transformLatest { need ->
        if (need == HelperNeed.INTERNET) {
            emit(HelperNeed.CONNECTING)
            delay(CONNECTING_MS)
        }
        emit(need)
    }

internal fun helperNeed(connection: Connection, peers: List<Peer>): HelperNeed? = when {
    peers.none { it.kind == DeviceKind.PC } -> HelperNeed.PC
    !connection.local -> HelperNeed.NETWORK
    !connection.cloud -> HelperNeed.INTERNET
    peers.none { it.via != null } -> HelperNeed.PHONE
    else -> null
}

private const val CONNECTING_MS = 15_000L
