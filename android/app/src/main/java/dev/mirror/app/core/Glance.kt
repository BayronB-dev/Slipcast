package dev.mirror.app.core

import kotlinx.coroutines.flow.StateFlow

/**
 * Lo que se enseña del PC elegido con la app cerrada: en el aviso, en los ajustes rápidos y en el widget.
 * Sale de lo que ya se sabe: por esto nunca se le pregunta nada al PC.
 */
data class Glance(val id: String, val name: String, val mood: Mood, val tap: Tap)

enum class Mood {
    /** Hay una sesión abierta con él, la empezara quien la empezara. */
    CONNECTED,
    AWAKE,
    /** Se le envió la señal de encendido y aún no contesta. */
    WAKING,
    RESTARTING,
    SUSPENDED,
    OFF,
    /** No está en la nube y no se despidió. */
    AWAY,
    /** Su versión de Slipcast y la de este celular no se entienden. */
    OUTDATED,
    /** Ya no conoce a este celular. */
    FORGOTTEN,
    /** Hace rato que nadie dice nada de él. */
    UNKNOWN,
}

/** Lo que toca hacer al tocarlo. */
enum class Tap {
    ENTER,
    WAKE,
    /** Abrir Slipcast, que cuenta lo que pasa y lo que se puede hacer. */
    OPEN,
}

internal fun tapFor(mood: Mood, canWake: Boolean): Tap = when (mood) {
    Mood.CONNECTED, Mood.AWAKE, Mood.UNKNOWN -> Tap.ENTER
    Mood.OFF, Mood.SUSPENDED -> if (canWake) Tap.WAKE else Tap.OPEN
    // Puede que solo falle el internet de su casa: entonces desde la misma red sí se entra.
    Mood.AWAY -> if (canWake) Tap.WAKE else Tap.ENTER
    Mood.WAKING, Mood.RESTARTING, Mood.OUTDATED, Mood.FORGOTTEN -> Tap.OPEN
}

/** El PC elegido, para lo que se toca sin abrir la app. */
interface QuickAccess {
    /** Null: no hay ningún PC unido. Solo cambia cuando cambia lo que hay que enseñar. */
    val glance: StateFlow<Glance?>
    fun wake()
    fun lock()
    fun disconnect()
}
