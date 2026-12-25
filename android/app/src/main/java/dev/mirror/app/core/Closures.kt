package dev.mirror.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn

/** La última vez que la app dejó de funcionar. [ours]: por un fallo suyo, al actualizarla o al cambiarle un permiso. */
data class Death(val at: Long, val ours: Boolean)

/**
 * Si el celular cierra Slipcast por su cuenta. Ningún fabricante deja preguntar si lo permite, así que se mira lo que ya
 * pasó y solo se le dice a quien le ocurre. Nada de esto sale del celular.
 */
class Closures(private val notes: Stored<Notes>, scope: CoroutineScope, private val now: () -> Long) {
    /** Hay que explicarle a la persona cómo evitarlo. */
    val due: StateFlow<Boolean> = notes.flow.map(::isDue).stateIn(scope, SharingStarted.Eagerly, isDue(notes.value))

    /** El último cierre ya está contado, o tuvo motivo. Con él, Android pudo apagarle también la accesibilidad. */
    @Volatile private var settled = false

    /** Al ponerse en marcha [at]. Si volvió enseguida, nadie lo notó; si el celular estuvo apagado, no la cerró nadie. */
    fun started(last: Death?, at: Long, phoneOnSince: Long) {
        if (last == null || last.at < phoneOnSince) return
        val noticed = at - last.at >= NOTICED_MS
        if (noticed && !last.ours) note()
        settled = noticed || last.ours
    }

    /** Hubo que volver a activar la accesibilidad. */
    fun repaired() {
        if (settled) settled = false else note()
    }

    /** Android avisó a la app de que el celular arrancó. [boot]: cuántas veces lo ha hecho. */
    fun phoneStarted(boot: Int) = notes.update { it.copy(boot = boot) }

    /** La persona abrió la app, que no estaba en marcha aunque el celular llevaba rato encendido. */
    fun foundStopped(boot: Int, phoneOnSince: Long, installedAt: Long) {
        // Recién instalada o actualizada, no pudo enterarse de ese arranque.
        if (notes.value.boot != boot && installedAt < phoneOnSince) notes.update { it.copy(missedBoot = true) }
    }

    /** La persona ya fue a los ajustes: se vuelve a contar desde cero. */
    fun attended() = notes.update { it.copy(closures = emptyList(), missedBoot = false) }

    private fun note() = notes.update { it.copy(closures = (it.closures + now()).takeLast(ENOUGH)) }

    private fun isDue(notes: Notes) = notes.missedBoot || notes.closures.count { now() - it < WEEK_MS } >= ENOUGH

    private companion object {
        /** Menos que esto puede ser que Android necesitara memoria y la devolviera a su sitio. */
        const val NOTICED_MS = 30 * 60_000L
        const val WEEK_MS = 7 * 24 * 60 * 60_000L

        /** Una vez pudo cerrarla la propia persona. */
        const val ENOUGH = 2
    }
}
