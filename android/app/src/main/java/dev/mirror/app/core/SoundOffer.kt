package dev.mirror.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn

/**
 * Android no deja que una app se dé a sí misma el permiso de oír lo que suena, y casi nadie lo busca en los ajustes: se
 * ofrece una sola vez. A quien diga que no le queda en Permisos.
 */
class SoundOffer(private val notes: Stored<Notes>, scope: CoroutineScope) {
    /** Todavía no se contestó. */
    val due: StateFlow<Boolean> = notes.flow.map { !it.soundOffered }.stateIn(scope, SharingStarted.Eagerly, !notes.value.soundOffered)

    fun answered() = notes.update { it.copy(soundOffered = true) }
}
