package dev.mirror.app.control

import android.annotation.SuppressLint
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.PowerManager
import android.util.Log
import androidx.activity.ComponentActivity
import dev.mirror.app.core.LOG_TAG

/** Enciende la pantalla y la mantiene así mientras el PC mira. */
internal class ScreenWaker(private val context: Context) {
    private val power = context.getSystemService(PowerManager::class.java)
    private val keyguard = context.getSystemService(KeyguardManager::class.java)

    // Es la única forma de encender la pantalla desde un servicio; sin ella no habría nada que ver.
    @Suppress("DEPRECATION")
    private val lock = power.newWakeLock(
        PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP, "slipcast:pantalla",
    ).apply { setReferenceCounted(false) }

    val screenOn: Boolean get() = power.isInteractive
    val locked: Boolean get() = keyguard.isKeyguardLocked

    /** Repetirlo con la pantalla apagada la vuelve a encender. */
    @SuppressLint("WakelockTimeout")
    fun hold() = lock.acquire()

    fun release() {
        if (lock.isHeld) lock.release()
    }

    /** Quita el bloqueo si no tiene seguridad; si la tiene, muestra dónde escribir el PIN. */
    fun unlock() {
        if (locked) open(UnlockActivity::class.java)
    }

    /** Segundo intento donde Android no dejó encender la pantalla con el bloqueo. */
    fun insist() {
        if (!screenOn) open(UnlockActivity::class.java)
    }

    private fun open(activity: Class<*>) {
        // Sin accesibilidad Android lo ignora sin avisar cuando la app está en segundo plano.
        runCatching {
            context.startActivity(
                Intent(context, activity).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION),
            )
        }.onFailure { Log.w(LOG_TAG, "no se pudo quitar el bloqueo", it) }
    }
}

/**
 * Sin interfaz: enciende la pantalla y pide a Android que quite el bloqueo. Solo una actividad
 * puede pedirlo.
 */
class UnlockActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val keyguard = getSystemService(KeyguardManager::class.java)
        if (!keyguard.isKeyguardLocked) return finish()
        keyguard.requestDismissKeyguard(this, object : KeyguardManager.KeyguardDismissCallback() {
            override fun onDismissSucceeded() = finish()
            override fun onDismissCancelled() = finish()
            override fun onDismissError() = finish()
        })
    }

    override fun onStop() {
        // Si quedara debajo del bloqueo, reaparecería al desbloquear más tarde.
        if (!isChangingConfigurations) finish()
        super.onStop()
    }
}
