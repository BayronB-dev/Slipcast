package dev.mirror.app.service

import dev.mirror.app.core.PhoneState
import kotlin.math.abs
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** Con quién hay sesión. */
internal class Sessions {
    private val attempts = HashSet<String>()
    private val connected = MutableStateFlow(emptySet<String>())

    /** Con quién hay conexión, aunque ahora mismo esté cortada. */
    val live: StateFlow<Set<String>> = connected.asStateFlow()

    /** Hay sesión, o se está intentando. */
    val any: Boolean get() = attempts.isNotEmpty() || live.value.isNotEmpty()

    fun connecting(peer: String) {
        attempts += peer
    }

    fun connected(peer: String) = connected.update { it + peer }

    fun ended(peer: String) {
        attempts -= peer
        connected.update { it - peer }
    }

    fun has(peer: String): Boolean = peer in attempts || peer in live.value
}

/**
 * Las conexiones de [live] por las que no pasa nada: ni se ve al PC ([seen]), ni él ve este
 * celular ([viewer]), ni envía archivos ([senders]). Mantenerlas gastaría batería para nada.
 */
internal fun unused(live: Set<String>, seen: String?, viewer: String?, senders: Set<String>): Set<String> =
    live - senders - setOfNotNull(seen, viewer)

/** Evita despertar la radio por cada punto de batería. */
internal fun worthTelling(told: PhoneState?, now: PhoneState): Boolean {
    if (told == null || told.copy(battery = now.battery) != now) return true
    val low = told.battery > LOW_BATTERY && now.battery <= LOW_BATTERY
    val full = told.battery < 100 && now.battery == 100
    return low || full || abs(told.battery - now.battery) >= 5
}

private const val LOW_BATTERY = 15
