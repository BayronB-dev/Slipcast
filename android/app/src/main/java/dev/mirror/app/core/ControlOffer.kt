package dev.mirror.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/**
 * Unirse sin cable deja ver y manejar el PC desde este celular, pero no al revés, y los permisos que hacen falta están
 * escondidos: se ofrece prepararlo una sola vez por cada PC, hasta que se conteste. Por cable ya queda hecho.
 */
class ControlOffer(private val notes: Stored<Notes>, private val allowed: StateFlow<Set<String>>, scope: CoroutineScope) {
    /** El PC para el que hay que ofrecerlo; null si para ninguno. */
    val due: StateFlow<String?> = combine(notes.flow, allowed, ::pending).stateIn(scope, SharingStarted.Eagerly, pending(notes.value, allowed.value))

    init {
        // Si se le permite por otro camino, está contestado: quitárselo después es otra decisión.
        scope.launch { allowed.collect { if (notes.value.controlOffer in it) answered() } }
    }

    /** Se acaban de unir. */
    fun joined(peer: Peer, byCable: Boolean) {
        if (peer.kind == DeviceKind.PC && peer.via == null && !byCable && peer.id !in allowed.value) notes.update { it.copy(controlOffer = peer.id) }
    }

    fun answered() = notes.update { it.copy(controlOffer = null) }

    private fun pending(notes: Notes, allowed: Set<String>) = notes.controlOffer?.takeUnless { it in allowed }
}
