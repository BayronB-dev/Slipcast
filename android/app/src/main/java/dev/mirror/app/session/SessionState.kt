package dev.mirror.app.session

import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DesktopState
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.FarewellReason
import dev.mirror.app.core.LinkStats
import dev.mirror.app.core.MonitorInfo
import dev.mirror.app.core.NoPictureReason
import dev.mirror.app.core.PathInfo
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.core.StreamKind

enum class Phase {
    /** Aún no contesta. */
    SEARCHING,

    /** Conectado, pero todavía sin imagen. */
    PREPARING,
    LIVE,

    /** Sin datos: sigue la última imagen mientras se reconecta. */
    INTERRUPTED,
    ENDED,
}

enum class Ending {
    /** Alguien la cortó a propósito, aquí o en el PC: no hay nada que explicar, y se vuelve al inicio. */
    CLOSED,
    NO_ANSWER, LOST, REJECTED, FORGOTTEN, TAKEN, NO_VIDEO,
    /** El PC no tiene ninguna pantalla encendida. */
    SCREEN_OFF,
    /** Al PC le falta algo para poder mostrar su pantalla, y desde aquí no se arregla. */
    CANNOT_SHOW,
    SHUTDOWN, RESTART, SUSPEND;

    /** Solo falta la imagen: la conexión sigue, y puede volver sola. */
    val picture get() = this == NO_VIDEO || this == SCREEN_OFF || this == CANNOT_SHOW
}

/** Lo que se sabe de la sesión con el PC. Cambia solo con [after]. */
data class SessionState(
    val phase: Phase = Phase.SEARCHING,
    /** Por qué terminó, si [phase] es [Phase.ENDED]. */
    val ending: Ending? = null,
    /** Hay una imagen en pantalla, aunque sea vieja. */
    val picture: Boolean = false,
    /** Se vuelve de segundo plano: la imagen tarda un instante y no hay nada que explicar. */
    val returning: Boolean = false,
    val stream: StreamInfo? = null,
    val monitors: List<MonitorInfo> = emptyList(),
    val desktop: DesktopState = DesktopState(),
    val path: PathInfo? = null,
    val stats: LinkStats? = null,
    /** El PC hará esto dentro de tantos segundos si nadie lo cancela. */
    val countdown: Pair<PowerAction, Int>? = null,
    /** El PC avisó de que se apaga, y por qué. */
    val farewell: FarewellReason? = null,
    /** Por qué dice el PC que no hay imagen. */
    val why: NoPictureReason? = null,
) {
    /** Se puede manejar el PC. */
    val live get() = phase == Phase.LIVE || phase == Phase.PREPARING

    private val connected get() = if (picture) Phase.LIVE else Phase.PREPARING

    fun after(event: CoreEvent): SessionState = when (event) {
        // Al reconectar vuelve a llegar: la última imagen debe seguir a la vista. Y una sesión terminada
        // no se reabre sola: esa conexión puede ser para que el PC vea este celular.
        is CoreEvent.Connecting -> if (phase == Phase.INTERRUPTED || phase == Phase.ENDED) this else searching()
        is CoreEvent.Connected -> if (phase == Phase.ENDED) this else copy(phase = connected, path = event.path, farewell = null)
        is CoreEvent.PathChanged -> copy(path = event.path, phase = if (phase == Phase.INTERRUPTED) connected else phase)
        is CoreEvent.StreamInfoChanged -> if (event.info.stream == StreamKind.PC_SCREEN) copy(stream = event.info) else this
        // Si faltaba la imagen y vuelve sola, no hay nada que lamentar.
        is CoreEvent.FirstFrame -> if (phase == Phase.ENDED && ending?.picture != true) this
        else copy(phase = Phase.LIVE, ending = null, picture = true, returning = false, why = null)
        is CoreEvent.Interrupted -> if (phase == Phase.ENDED) this else copy(phase = Phase.INTERRUPTED)
        is CoreEvent.Farewell -> copy(farewell = event.reason)
        // El PC dice lo mismo al dársela a otro celular que cuando la cortan en él. Pero solo entonces cuelga.
        is CoreEvent.Disconnected ->
            if (ending == Ending.TAKEN && event.reason == DisconnectReason.REMOTE && farewell == null) copy(ending = Ending.CLOSED)
            else ended(endingFor(event.reason))
        is CoreEvent.PeerGone -> ended(Ending.FORGOTTEN)
        is CoreEvent.VideoProblem -> if (event.fatal) ended(Ending.NO_VIDEO) else this
        is CoreEvent.StreamEnded -> when {
            event.stream != StreamKind.PC_SCREEN || event.reason == StreamEndReason.REQUESTED -> this
            event.reason == StreamEndReason.STOPPED_LOCALLY -> ended(Ending.TAKEN)
            else -> ended(
                when (why) {
                    NoPictureReason.NO_SCREEN -> Ending.SCREEN_OFF
                    NoPictureReason.NO_ENCODER, NoPictureReason.MISSING_COMPONENT, NoPictureReason.OTHER_GPU -> Ending.CANNOT_SHOW
                    NoPictureReason.BROKEN, null -> Ending.NO_VIDEO
                },
            )
        }
        is CoreEvent.NoPicture -> copy(why = event.why)
        // Si contesta, es que lo conoce.
        is CoreEvent.Forgotten -> if (phase == Phase.SEARCHING) ended(Ending.FORGOTTEN) else this
        is CoreEvent.Monitors -> copy(monitors = event.monitors)
        is CoreEvent.Desktop -> copy(desktop = event.state)
        // Solo llegan con la conexión abierta. Al reintentar por la misma, nadie avisa otra vez de que la hay.
        is CoreEvent.Stats -> copy(stats = event.stats, phase = if (phase == Phase.SEARCHING) connected else phase)
        is CoreEvent.PowerCountdown -> copy(countdown = (event.action to event.seconds).takeIf { event.seconds > 0 })
        is CoreEvent.CancelPower -> copy(countdown = null)
        else -> this
    }

    /** Se vuelve a intentar desde el principio. */
    fun searching() = SessionState(monitors = monitors, stream = stream)

    /** La superficie se destruyó: al volver no hay imagen hasta el próximo cuadro. */
    fun withoutPicture() = copy(
        picture = false,
        returning = phase == Phase.LIVE,
        phase = if (phase == Phase.LIVE) Phase.PREPARING else phase,
    )

    // Lo primero que se supo explica mejor lo que pasó que lo que vino después.
    private fun ended(why: Ending) = if (phase == Phase.ENDED) this else copy(phase = Phase.ENDED, ending = why, stats = null)

    private fun endingFor(reason: DisconnectReason) = when (farewell) {
        FarewellReason.SHUTDOWN -> Ending.SHUTDOWN
        FarewellReason.RESTART -> Ending.RESTART
        FarewellReason.SUSPEND -> Ending.SUSPEND
        else -> when (reason) {
            DisconnectReason.UNREACHABLE -> Ending.NO_ANSWER
            DisconnectReason.LOST -> Ending.LOST
            DisconnectReason.REJECTED -> Ending.REJECTED
            DisconnectReason.FORGOTTEN -> Ending.FORGOTTEN
            DisconnectReason.LOCAL, DisconnectReason.REMOTE -> Ending.CLOSED
        }
    }
}

/** A qué equipo se refiere, si es de los que importan durante una sesión. */
internal val CoreEvent.peer: String?
    get() = when (this) {
        is CoreEvent.Connecting -> peer
        is CoreEvent.Connected -> peer
        is CoreEvent.PathChanged -> peer
        is CoreEvent.StreamInfoChanged -> peer
        is CoreEvent.FirstFrame -> peer
        is CoreEvent.Interrupted -> peer
        is CoreEvent.Farewell -> peer
        is CoreEvent.Disconnected -> peer
        is CoreEvent.PeerGone -> peer
        is CoreEvent.VideoProblem -> peer
        is CoreEvent.StreamEnded -> peer
        is CoreEvent.Monitors -> peer
        is CoreEvent.Desktop -> peer
        is CoreEvent.Stats -> peer
        is CoreEvent.PowerCountdown -> peer
        is CoreEvent.CancelPower -> peer
        is CoreEvent.PowerDone -> peer
        is CoreEvent.NoPicture -> peer
        is CoreEvent.Forgotten -> peer
        else -> null
    }
