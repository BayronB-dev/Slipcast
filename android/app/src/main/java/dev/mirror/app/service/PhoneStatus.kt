package dev.mirror.app.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.UserManager
import android.provider.Settings
import dev.mirror.app.BuildConfig
import dev.mirror.app.control.CodecLimits
import dev.mirror.app.control.InputService
import dev.mirror.app.control.ScreenWaker
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.HelperRole
import dev.mirror.app.core.HostState
import dev.mirror.app.core.PhoneState

/** Cómo se llama este celular si no se le puso nombre en Slipcast: el de sus ajustes o, sin él, el modelo. */
internal fun phoneName(context: Context): String =
    Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.trim()?.ifBlank { null } ?: Build.MODEL

/** Lo que se le cuenta a un PC sin permiso: no puede verlo ni manejarlo sin que alguien toque este celular. */
internal fun PhoneState.forStranger() = copy(canControl = false, canCapture = false, canType = false)

/** Lo que este celular cuenta de sí mismo, y cuándo cambia. */
internal class PhoneStatus(private val context: Context, private val waker: ScreenWaker, private val listener: Listener) {
    interface Listener {
        /** Pantalla, bloqueo o batería. */
        fun onStatusChanged()
        fun onScreenOn()
        fun onUnlocked()
        fun onShutdown()
    }

    private var battery = 0
    var plugged = false
        private set
    private var charging = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_BATTERY_CHANGED -> read(intent)
                Intent.ACTION_SCREEN_ON -> listener.onScreenOn()
                Intent.ACTION_USER_PRESENT -> listener.onUnlocked()
                Intent.ACTION_SHUTDOWN -> listener.onShutdown()
            }
            listener.onStatusChanged()
        }
    }

    init {
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_BATTERY_CHANGED)
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
            addAction(Intent.ACTION_USER_PRESENT)
            addAction(Intent.ACTION_SHUTDOWN)
        }
        // Solo avisos que envía el sistema: ninguna otra app puede suplantarlos.
        context.registerReceiver(receiver, filter)?.let(::read)
    }

    fun close() = context.unregisterReceiver(receiver)

    fun phone(permissions: PermissionsState, prepared: Boolean): PhoneState {
        val control = InputService.current.value != null
        return PhoneState(
            screenOn = waker.screenOn,
            locked = waker.locked,
            canControl = control,
            canCapture = permissions.capture || prepared,
            canType = control && permissions.ime,
            battery = battery,
            charging = charging,
        )
    }

    fun host(settings: AppSettings, phone: PhoneState, busy: Boolean, helper: HelperRole?) = HostState(
        kind = if (helper != null) DeviceKind.WATCHER else DeviceKind.PHONE,
        name = settings.deviceName.ifBlank { phoneName(context) },
        appVersion = BuildConfig.VERSION_NAME,
        userSession = context.getSystemService(UserManager::class.java).isUserUnlocked,
        locked = phone.locked,
        busy = busy,
        // Android no da la dirección real a las apps, y un celular no se enciende por red.
        macs = emptyList(),
        wakeReady = helper != null && helper.waker.possible,
        remoteReady = phone.canControl && phone.canCapture,
        codecs = CodecLimits.available,
    )

    private fun read(intent: Intent) {
        val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
        val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, 100)
        if (level >= 0 && scale > 0) battery = level * 100 / scale
        // Sin batería, como un televisor, solo puede estar enchufado.
        plugged = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0 || !intent.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, 0)
        charging = status == BatteryManager.BATTERY_STATUS_CHARGING || status == BatteryManager.BATTERY_STATUS_FULL
    }
}
