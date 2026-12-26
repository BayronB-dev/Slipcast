package dev.mirror.app.share

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.lifecycleScope
import dev.mirror.app.SpokenActivity
import dev.mirror.app.core.Cargo
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.FileSender
import dev.mirror.app.core.Peer
import dev.mirror.app.core.SendStep
import dev.mirror.app.graph
import dev.mirror.app.quick.Quick
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Notices
import dev.mirror.app.service.Permissions
import dev.mirror.app.ui.theme.MirrorTema
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * La hoja que sale al elegir Slipcast en «Compartir», y la que abre el aviso de lo que se está enviando. Enviarlo es cosa de
 * [FileSender], y sigue aunque se cierre. Cuándo no se puede cerrar lo dice [Sheet.Going.stays].
 */
class ShareActivity : SpokenActivity() {
    private var sheet by mutableStateOf<Sheet?>(null)
    private var leaving by mutableStateOf(false)
    @Volatile private var cargo: Cargo? = null
    private var sender: FileSender? = null

    /** El envío que enseña. */
    private var delivery: Int? = null
    private var inView = false

    /** Un aviso puede contar cómo termina. Mientras no se le haya preguntado a la persona, se cuenta con que sí. */
    private val told = MutableStateFlow(true)

    /** Se quiso ocultar, y falta que la persona conteste a la pregunta de Android. */
    private var hiding = false

    override fun onCreate(savedInstanceState: Bundle?) {
        // Lo que hay detrás queda oscurecido, se use el tema que se use.
        enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT))
        super.onCreate(savedInstanceState)
        MirrorService.start(this)
        setContent {
            MirrorTema {
                sheet?.let { now -> SlidingSheet(leaving, ::close, ::gone) { ShareSheet(now, actions) } }
            }
        }
        lifecycleScope.launch {
            // Con la app cerrada, crearlo tarda.
            val graph = withContext(Dispatchers.Default) { graph }
            val sender = graph.sender?.takeIf { graph.helper == null } ?: return@launch finish()
            this@ShareActivity.sender = sender
            // El envío sigue aunque Android vuelva a crear la hoja.
            val known = savedInstanceState?.getInt(DELIVERY, 0)?.takeIf { it != 0 } ?: intent.identifier?.takeIf { intent.action == FOLLOW }?.toIntOrNull()
            if (known != null) return@launch follow(known)
            val cargo = withContext(Dispatchers.IO) {
                cargoOf(this@ShareActivity, intent).also {
                    this@ShareActivity.cargo = it
                    // La hoja se cerró entretanto: nadie más lo va a soltar.
                    if (!isActive) it?.close()
                }
            }
            val last = sender.last ?: graph.quick?.glance?.value?.id
            val pcs = graph.peers.value.filter { it.kind == DeviceKind.PC && it.via == null }.sortedByDescending { it.id == last }
            when {
                cargo == null -> sheet = Sheet.Nothing
                pcs.isEmpty() -> sheet = Sheet.NoPc
                pcs.size == 1 -> begin(pcs.single(), cargo)
                else -> sheet = Sheet.Choose(pcs, sender.last, cargo.files, cargo.text)
            }
        }
    }

    private val actions = SheetActions(
        choose = { pc -> cargo?.let { begin(pc, it) } },
        cancel = {
            delivery?.let { sender?.forget(it) }
            leaving = true
        },
        retry = { delivery?.let { sender?.retry(it) } },
        openApp = {
            startActivity(Quick.home(this))
            leaving = true
        },
        close = ::close,
    )

    private fun begin(pc: Peer, cargo: Cargo) {
        val sender = sender ?: return
        // Un segundo toque mientras cambia la hoja no lo envía dos veces, y uno mientras se va no lo envía.
        if (delivery == null && !leaving) follow(sender.send(pc, cargo))
    }

    private fun follow(id: Int) {
        val sender = sender ?: return
        delivery = id
        sender.watch(id, inView)
        lifecycleScope.launch {
            combine(sender.state, told) { all, told -> all[id]?.let { Sheet.Going(it, told) } }.collect { now ->
                when {
                    now != null -> sheet = now
                    // Se canceló: se la ve irse.
                    sheet != null && inView -> leaving = true
                    // Ya lo contó un aviso, o es de antes de que Android cerrara Slipcast.
                    else -> finish()
                }
                // Ya va: si tarda, querrá ocultarla, y entonces solo un aviso podrá contarle cómo termina.
                if (now?.delivery?.step is SendStep.Going && inView && !leaving) Permissions.offerNotifications(this@ShareActivity)
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        delivery?.let { outState.putInt(DELIVERY, it) }
    }

    override fun onStart() {
        super.onStart()
        look()
        inView = true
        delivery?.let { sender?.watch(it, true) }
    }

    override fun onStop() {
        inView = false
        // Con la pantalla apagada o detrás de otra app, sin avisos sigue siendo ella quien lo cuente al volver.
        if (!isChangingConfigurations && Notices.canTell(this)) delivery?.let { sender?.watch(it, false) }
        super.onStop()
    }

    override fun onDestroy() {
        val id = delivery
        // Sin enviar, nadie más lo va a soltar.
        if (id == null) cargo?.close() else if (!isChangingConfigurations) sender?.watch(id, false)
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        Permissions.answered(this)
        look()
        if (hiding && told.value) leaving = true
        hiding = false
    }

    private fun look() {
        told.value = Notices.canTell(this) || Permissions.canOfferNotifications(this)
    }

    /** Se quiere quitar de en medio. */
    private fun close() {
        val now = sheet as? Sheet.Going
        if (now?.stays == true) return
        // Si aún no se preguntó por los avisos, ahora es cuando hacen falta.
        hiding = now?.delivery?.step?.over == false && Permissions.offerNotifications(this)
        if (!hiding) leaving = true
    }

    /** Ya no se ve. */
    private fun gone() {
        val now = delivery?.let { sender?.state?.value?.get(it) }
        // Lo que terminó, bien o mal, ya se leyó.
        if (now?.step?.over == true) sender?.forget(now.id)
        finish()
    }

    companion object {
        private const val FOLLOW = "dev.mirror.SEGUIR"
        private const val DELIVERY = "envio"

        /** La hoja de un envío que ya está en marcha. */
        internal fun follow(context: Context, id: Int): Intent =
            Intent(FOLLOW, null, context, ShareActivity::class.java).setIdentifier(id.toString())
    }
}
