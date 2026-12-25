package dev.mirror.app.control

import android.accessibilityservice.AccessibilityService
import android.content.Context
import android.content.Intent
import android.os.Build
import android.view.accessibility.AccessibilityEvent
import androidx.annotation.RequiresApi
import dev.mirror.app.core.GlobalAction
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Permissions
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * El permiso de accesibilidad: con él se toca la pantalla, se pulsan Atrás o Inicio y, desde
 * Android 13, se escribe. No observa lo que hacen las demás apps ni lee su contenido.
 */
class InputService : AccessibilityService() {
    override fun onServiceConnected() {
        running.value = this
        Permissions.refresh(this)
        // Android mantiene enlazado este servicio: sirve de segunda vía para que Slipcast siga en marcha.
        MirrorService.start(this)
    }

    override fun onUnbind(intent: Intent?): Boolean {
        stopped()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        stopped()
        super.onDestroy()
    }

    private fun stopped() {
        if (running.compareAndSet(this, null)) Permissions.refresh(this)
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent) = Unit
    override fun onInterrupt() = Unit

    /** Lo que no hace la accesibilidad (volumen y encender la pantalla) devuelve falso. */
    fun perform(action: GlobalAction): Boolean {
        val code = when (action) {
            GlobalAction.BACK -> GLOBAL_ACTION_BACK
            GlobalAction.HOME -> GLOBAL_ACTION_HOME
            GlobalAction.RECENTS -> GLOBAL_ACTION_RECENTS
            GlobalAction.NOTIFICATIONS -> GLOBAL_ACTION_NOTIFICATIONS
            GlobalAction.QUICK_SETTINGS -> GLOBAL_ACTION_QUICK_SETTINGS
            GlobalAction.POWER_MENU -> GLOBAL_ACTION_POWER_DIALOG
            GlobalAction.LOCK_SCREEN -> GLOBAL_ACTION_LOCK_SCREEN
            GlobalAction.WAKE_SCREEN, GlobalAction.VOLUME_UP, GlobalAction.VOLUME_DOWN -> return false
        }
        return performGlobalAction(code)
    }

    /** El campo de texto con el foco, o null si no hay ninguno. */
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    internal fun editor(): Editor? {
        val method = inputMethod ?: return null
        return method.currentInputConnection?.let { AccessibilityEditor(it, method.currentInputEditorInfo) }
    }

    companion object {
        private val running = MutableStateFlow<InputService?>(null)

        /** El servicio en marcha, o null si la accesibilidad no está activa. */
        val current: StateFlow<InputService?> = running.asStateFlow()

        fun id(context: Context): String = Permissions.shortId(context, InputService::class.java)
    }
}
