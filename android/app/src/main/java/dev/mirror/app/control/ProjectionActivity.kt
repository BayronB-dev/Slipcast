package dev.mirror.app.control

import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResult
import androidx.activity.result.contract.ActivityResultContracts.StartActivityForResult
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Permissions
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow

/**
 * Pide a Android el permiso para capturar la pantalla, que solo puede pedir una actividad. No tiene
 * interfaz: con el permiso concedido por cable se abre y se cierra sola, sin que se vea nada.
 */
class ProjectionActivity : ComponentActivity() {
    private var answered = false
    private val consent = registerForActivityResult(StartActivityForResult()) { answer(it) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Puede abrirse desde los ajustes de la app con el servicio aún parado: es quien usa el permiso.
        MirrorService.start(this)
        // Al girar la pantalla con el aviso abierto se vuelve a crear, pero la pregunta sigue en pie.
        if (savedInstanceState != null) return
        events.tryEmit(Event.Opened)
        val keyguard = getSystemService(KeyguardManager::class.java)
        if (!keyguard.isKeyguardLocked || Permissions.captureAllowed(this)) return ask()
        // El aviso de Android no se muestra sobre la pantalla de bloqueo.
        keyguard.requestDismissKeyguard(this, object : KeyguardManager.KeyguardDismissCallback() {
            override fun onDismissSucceeded() = ask()
            override fun onDismissCancelled() = answer(null)
            override fun onDismissError() = answer(null)
        })
    }

    override fun onDestroy() {
        if (isFinishing) answer(null)
        super.onDestroy()
    }

    private fun ask() {
        val manager = getSystemService(MediaProjectionManager::class.java)
        val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            // Sin esto Android ofrece compartir una sola aplicación.
            manager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
        } else {
            manager.createScreenCaptureIntent()
        }
        runCatching { consent.launch(intent) }.onFailure { answer(null) }
    }

    private fun answer(result: ActivityResult?) {
        if (answered) return
        answered = true
        events.tryEmit(Event.Answered(result?.takeIf { it.resultCode == RESULT_OK && it.data != null }))
        finish()
    }

    internal sealed interface Event {
        /** Android dejó abrir la actividad. */
        data object Opened : Event

        /** Null si se rechazó. */
        class Answered(val result: ActivityResult?) : Event
    }

    companion object {
        private val events = MutableSharedFlow<Event>(extraBufferCapacity = 8, onBufferOverflow = BufferOverflow.DROP_OLDEST)
        internal val answers: SharedFlow<Event> = events.asSharedFlow()

        fun intent(context: Context): Intent = Intent(context, ProjectionActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
    }
}
