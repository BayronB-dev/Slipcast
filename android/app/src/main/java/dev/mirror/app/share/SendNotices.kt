package dev.mirror.app.share

import dev.mirror.app.core.Delivery
import dev.mirror.app.core.FileSender
import dev.mirror.app.core.SendStep
import dev.mirror.app.service.Notices
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.launch

/**
 * Lo que se envía al PC, contado en un aviso mientras no haya una hoja que lo enseñe. Va aparte de [FileSender] porque Android
 * limita cuántas veces por segundo se puede cambiar un aviso, y lo que se envía no espera a eso.
 */
internal class SendNotices(private val notices: Notices, private val sender: FileSender, scope: CoroutineScope) {
    /** Lo último que se contó de cada envío que tiene aviso. */
    private val shown = HashMap<Int, Delivery>()

    init {
        notices.tellUnsent()
        scope.launch {
            combine(sender.state, sender.watched) { all, watched -> all - watched }.conflate().collect { alone ->
                for (id in shown.keys - alone.keys) {
                    // El que dice que llegó se queda: es lo único que no hay que retirar.
                    if (shown.remove(id)?.step != SendStep.Done) notices.sendingOver(id)
                }
                alone.values.forEach(::show)
                delay(PAUSE_MS)
            }
        }
    }

    private fun show(delivery: Delivery) {
        if (shown.put(delivery.id, delivery) == delivery) return
        notices.sending(delivery)
        // Ya no queda nada que hacer con él. Y si falló y ese aviso no se ve, nadie va a repetirlo: que no se queden sus archivos
        // abiertos, ni ocupando sitio la copia.
        if (delivery.step == SendStep.Done || delivery.step is SendStep.Failed && !notices.canTell()) sender.forget(delivery.id)
    }

    private companion object {
        const val PAUSE_MS = 500L
    }
}
