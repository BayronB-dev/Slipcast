package dev.mirror.app.session

import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.SessionWant
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.ViewRequest
import kotlin.math.min
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * La sesión con un PC: la abre, pide su imagen, la pausa al salir de la app y la retoma al
 * volver. [request] dice qué imagen conviene ahora, sin pasar de los cuadros por segundo dados.
 */
class SessionLink(
    private val core: MirrorCore,
    val peer: String,
    /** El PC está viendo este celular por la misma conexión. */
    private val watched: () -> Boolean,
    /** Por la misma conexión va o viene algo: un archivo, o la versión nueva de la app. */
    private val carrying: () -> Boolean,
    private val request: (maxFps: Int) -> ViewRequest,
) {
    private val current = MutableStateFlow(SessionState())
    val state: StateFlow<SessionState> get() = current

    /** La última imagen pedida; null mientras no se pide ninguna. */
    private var asked: ViewRequest? = null

    /** Si la última petición completa llevaba sonido. */
    private var askedAudio = true
    private val pace = PaceGuard()
    private var maxFps = 120

    /** Los segundos que lleva la conexión abierta sin dar una imagen que se espera. */
    private var dark = 0

    fun on(event: CoreEvent) {
        if (event.peer != peer) return
        // En pausa nadie espera una explicación: al volver se conecta de nuevo.
        val unseen = asked == null && current.value.phase != Phase.ENDED &&
            event is CoreEvent.Disconnected && event.reason != DisconnectReason.FORGOTTEN
        current.value = if (unseen) current.value.searching() else current.value.after(event)
        // Al reconectar, el núcleo repite la última petición completa, con el sonido que tenía.
        val audio = asked?.audio
        if (event is CoreEvent.Connected && audio != null && audio != askedAudio) core.send(CoreCommand.SetAudio(peer, audio))
        if (event is CoreEvent.Connected) dark = 0
        if (event is CoreEvent.Stats) {
            // El PC lo cuenta antes, si puede. Si calla, tampoco se espera para siempre.
            dark = if (asked != null && current.value.phase == Phase.PREPARING) dark + 1 else 0
            if (dark == DARK_S) current.value = current.value.after(CoreEvent.VideoProblem(peer, "sin imagen", fatal = true))
            val fps = min(asked?.maxFps ?: 0, current.value.stream?.fps ?: 0)
            if (pace.tooFast(event.stats.decodeUs, fps)) {
                maxFps = 60
                refresh()
            }
        }
    }

    /** Pide ver el PC. Conecta si hace falta; si ya hay conexión, solo cambia lo que se ve. */
    fun show() {
        if (current.value.phase == Phase.ENDED) current.value = current.value.searching()
        val view = request(maxFps)
        dark = 0
        asked = view
        askedAudio = view.audio
        core.setActivePeer(peer)
        core.setAudioEnabled(view.audio)
        core.send(CoreCommand.Connect(peer, SessionWant(viewPc = true, viewPhone = watched()), view))
    }

    /** Volver a la app retoma lo que se perdió solo, pero no le quita el PC a otro celular. */
    fun resume() {
        val ending = current.value.ending
        if (current.value.phase != Phase.ENDED || ending == Ending.NO_ANSWER || ending == Ending.LOST || ending?.picture == true) show()
    }

    /** Cambiaron los ajustes: pide lo que haga falta, y nada si da igual. */
    fun refresh() {
        val before = asked ?: return
        val view = request(maxFps)
        when {
            view == before -> return
            // Callar o devolver el sonido no obliga a empezar el video de nuevo.
            view == before.copy(audio = view.audio) -> {
                asked = view
                core.setAudioEnabled(view.audio)
                core.send(CoreCommand.SetAudio(peer, view.audio))
            }
            else -> show()
        }
    }

    /** La app pasa a segundo plano: la conexión sigue, pero sin imagen ni sonido. */
    fun pause() {
        if (asked == null) return
        asked = null
        current.value = current.value.withoutPicture()
        core.setAudioEnabled(false)
        core.send(CoreCommand.StopView(peer, StreamKind.PC_SCREEN))
    }

    /** Termina. La conexión se queda si el PC está viendo este celular o si va algo por ella. */
    fun leave() {
        core.setAudioEnabled(false)
        core.send(
            if (watched() || carrying()) CoreCommand.StopView(peer, StreamKind.PC_SCREEN) else CoreCommand.Disconnect(peer),
        )
        asked = null
        core.setActivePeer(null)
    }

    private companion object {
        /** Más de lo que tarda en despertar un monitor, y de lo que espera el PC antes de avisar. */
        const val DARK_S = 12
    }
}
