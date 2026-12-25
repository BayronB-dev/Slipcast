package dev.mirror.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn

/**
 * «Entrar al abrir» no viene activado, y casi nadie busca en los ajustes: se ofrece una sola vez, desde la
 * tercera entrada a mano hasta que se conteste o se entre otra vez sin hacerle caso.
 */
class EnterOffer(private val notes: Stored<Notes>, private val settings: Stored<AppSettings>, scope: CoroutineScope) {
    /** Hay que ofrecerlo ahora. */
    val due: StateFlow<Boolean> = combine(notes.flow, settings.flow, ::isDue)
        .stateIn(scope, SharingStarted.Eagerly, isDue(notes.value, settings.value))

    /** El usuario abrió la app y pulsó «Entrar». Lo que se entra desde fuera de ella no cuenta: ahí ya sobra un toque. */
    fun entered() = notes.update { it.copy(entries = minOf(it.entries + 1, ENTRIES + 1)) }

    fun answer(yes: Boolean) {
        notes.update { it.copy(entries = ENTRIES + 1) }
        if (yes) settings.update { it.copy(enterOnOpen = true) }
    }

    private fun isDue(notes: Notes, settings: AppSettings) = notes.entries == ENTRIES && !settings.enterOnOpen

    private companion object {
        const val ENTRIES = 3
    }
}
