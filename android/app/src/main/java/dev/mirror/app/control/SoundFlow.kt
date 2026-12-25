package dev.mirror.app.control

import dev.mirror.app.core.PhoneSound
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Cuándo va al PC el sonido de este celular: mientras lo ve, lo pide y la persona lo permite. No conoce Android: lo que
 * sí lo conoce está detrás de [Stage]. [scope] debe ir en un solo hilo. [showing]: quién ve ya este celular.
 */
internal class SoundFlow(private val scope: CoroutineScope, private val stage: Stage, showing: Flow<String?>, allowed: Flow<Boolean>) {
    interface Stage {
        /** Envía lo que suena hasta que se cancele; [tell] dice cómo va, desde que empieza. Solo vuelve si Android no lo da. */
        suspend fun send(peer: String, tell: (PhoneSound) -> Unit)
        fun answer(peer: String, state: PhoneSound)
    }

    /** Cada petición es distinta de la anterior aunque pida lo mismo. */
    private class Wish(val peer: String, val on: Boolean)
    private data class Case(val wish: Wish, val allowed: Boolean)

    /** Lo último que pidió cada PC: lo que diga uno que todavía no mira no le quita el sonido al que sí. */
    private val wishes = MutableStateFlow(emptyMap<String, Wish>())

    /** A quién le va ahora, y lo último que se le dijo. */
    private var sending: Pair<String, PhoneSound>? = null

    private val loop = scope.launch {
        combine(wishes, showing, allowed) { wishes, viewer, allowed ->
            wishes[viewer]?.let { Case(it, allowed || !it.on) }
        }.distinctUntilChanged().collectLatest { if (it != null) attend(it.wish, it.allowed) }
    }

    /** Vale también antes de que haya imagen: se contesta cuando la haya. */
    fun ask(peer: String, on: Boolean) = scope.launch { request(peer, on) }

    /**
     * Pidió ver este celular, o verlo de otra forma. Sin sonido, solo se contesta a quien ya lo pidió alguna vez: una
     * versión anterior de Slipcast no entendería la respuesta.
     */
    fun viewed(peer: String, audio: Boolean) = scope.launch { if (audio || peer in wishes.value) request(peer, audio) }

    /** Para, y no vuelve hasta que todo queda como estaba. */
    suspend fun finish() = loop.cancelAndJoin()

    private fun request(peer: String, on: Boolean) {
        // Al reconectar o al cambiar de tamaño la ventana del PC se repite: basta con contestar, sin cortar el sonido. Pero
        // si lo último fue apagarlo, aunque todavía no se haya atendido, hay que empezar otra vez.
        val told = sending?.takeIf { it.first == peer && wishes.value[peer]?.on == true }
        if (on && told != null) return stage.answer(peer, told.second)
        wishes.update { it + (peer to Wish(peer, on)) }
    }

    private suspend fun attend(wish: Wish, allowed: Boolean) {
        if (!wish.on) return stage.answer(wish.peer, PhoneSound.OFF)
        if (!allowed) return stage.answer(wish.peer, PhoneSound.NO_PERMISSION)
        try {
            stage.send(wish.peer) { state ->
                sending = wish.peer to state
                stage.answer(wish.peer, state)
            }
        } finally {
            sending = null
        }
        stage.answer(wish.peer, PhoneSound.UNAVAILABLE)
    }
}

/** El celular callado mientras su sonido va al PC, para no oírlo dos veces. Solo se le devuelve si lo calló Slipcast. */
internal class Hush(private val phone: Phone) {
    interface Phone {
        /** Está en silencio o con el volumen a cero. */
        val quiet: Boolean
        fun mute(on: Boolean)

        /** Lo calló Slipcast. Queda guardado: si el proceso muere a la mitad, el siguiente sabe que hay que devolverlo. */
        var ours: Boolean
    }

    fun begin() {
        if (phone.quiet) return
        // Antes de callarlo: si el proceso muriera entre una cosa y otra, al revés se quedaría callado para siempre.
        phone.ours = true
        phone.mute(true)
    }

    fun end() {
        if (!phone.ours) return
        phone.mute(false)
        phone.ours = false
    }
}

/**
 * Hay apps que no dejan grabar lo que suena, y Android entrega silencio en su lugar. Con el celular callado no se oirían
 * en ningún sitio: esas suenan en él, y [tell] lo cuenta. [playing]: alguna app está sonando.
 */
internal class Withheld(private val hush: Hush, private val playing: () -> Boolean, private val tell: (PhoneSound) -> Unit) {
    private var silent = 0
    private var here = false

    /** Con cada trozo de 10 ms. */
    fun heard(silence: Boolean) {
        if (!silence) {
            silent = 0
            if (!here) return
            here = false
            hush.begin()
            tell(PhoneSound.ON)
        } else if (!here && ++silent % PATIENCE == 0 && playing()) {
            here = true
            hush.end()
            tell(PhoneSound.WITHHELD)
        }
    }

    companion object {
        /** Dos segundos: entre una canción y otra hay menos. */
        const val PATIENCE = 200
    }
}
