package dev.mirror.app.service

import android.annotation.SuppressLint
import android.app.AlarmManager
import android.app.PendingIntent
import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock

/** Avisa cuando cambia de verdad cómo está conectado este celular. */
internal class NetworkWatch(context: Context, private val onChange: () -> Unit) {
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private val check = Runnable(::compare)
    private var last = snapshot()

    private val networks = Callback()
    private val default = Callback()

    init {
        // Todas las redes, también las que no tienen internet: en casa basta con la local.
        val any = NetworkRequest.Builder().removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build()
        connectivity.registerNetworkCallback(any, networks, handler)
        connectivity.registerDefaultNetworkCallback(default, handler)
    }

    fun close() {
        connectivity.unregisterNetworkCallback(networks)
        connectivity.unregisterNetworkCallback(default)
        handler.removeCallbacks(check)
    }

    private fun compare() {
        val now = snapshot()
        if (now == last) return
        last = now
        onChange()
    }

    /** La red preferida y las direcciones de cada una. Android avisa de mucho más, como la señal. */
    private fun snapshot(): Pair<Network?, Map<Network, Set<String>>> {
        @Suppress("DEPRECATION")
        val all = connectivity.allNetworks.associateWith { network ->
            connectivity.getLinkProperties(network)?.linkAddresses.orEmpty().map { it.toString() }.toSet()
        }
        return connectivity.activeNetwork to all.filterValues { it.isNotEmpty() }
    }

    private inner class Callback : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = later()
        override fun onLost(network: Network) = later()
        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) = later()

        /** Un cambio de red llega en varios avisos seguidos: se atienden juntos. */
        private fun later() {
            handler.removeCallbacks(check)
            handler.postDelayed(check, 200)
        }
    }
}

/** Mantiene despiertos el procesador y el Wi-Fi mientras alguien los necesita. */
internal class Locks(context: Context) {
    private val app = context.applicationContext
    private val reasons = HashSet<String>()
    private val cpu = app.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "slipcast:conexion").apply { setReferenceCounted(false) }
    private val moment = app.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "slipcast:momento").apply { setReferenceCounted(false) }

    // El ahorro de energía del Wi-Fi añade decenas de milisegundos a cada paquete.
    @Suppress("DEPRECATION")
    private val wifi = app.getSystemService(WifiManager::class.java).createWifiLock(
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) WifiManager.WIFI_MODE_FULL_HIGH_PERF
        else WifiManager.WIFI_MODE_FULL_LOW_LATENCY,
        "slipcast:wifi",
    ).apply { setReferenceCounted(false) }

    @SuppressLint("WakelockTimeout") // Se suelta al terminar la sesión, dure lo que dure.
    fun set(reason: String, needed: Boolean) {
        if (needed) reasons += reason else reasons -= reason
        if (reasons.isNotEmpty() == cpu.isHeld) return
        if (reasons.isNotEmpty()) {
            cpu.acquire()
            wifi.acquire()
        } else {
            cpu.release()
            wifi.release()
        }
    }

    /** Un rato corto: lo justo para que el núcleo atienda algo que acaba de llegar. */
    fun moment(milliseconds: Long) = moment.acquire(milliseconds)

    fun close() {
        reasons.clear()
        if (cpu.isHeld) cpu.release()
        if (wifi.isHeld) wifi.release()
        if (moment.isHeld) moment.release()
    }
}

/**
 * Con la pantalla apagada el procesador se duerme y con él los relojes del núcleo, que no nota que su conexión con el
 * punto de encuentro murió. Cada cierto tiempo, y al encender la pantalla, se le avisa para que lo compruebe.
 */
internal class DozeWatch(private val context: Context, private val onAwoke: () -> Unit) {
    private var slept = sleepTime()

    /** La última noticia del punto de encuentro, o la última vez que se le preguntó. */
    private var heard = SystemClock.elapsedRealtime()

    fun schedule() {
        val again = PendingIntent.getForegroundService(
            context, 0, MirrorService.intent(context, MirrorService.ACTION_WAKE_UP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        context.getSystemService(AlarmManager::class.java).setAndAllowWhileIdle(
            AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + EVERY_MS, again,
        )
    }

    /** Sonó la alarma. Si no durmió, los relojes del núcleo ya se encargan. */
    fun check() = if (sleepTime() - slept > LONG_MS) awoke() else Unit

    /**
     * Alguien mira el celular, y puede que solo el widget. El punto de encuentro ya no cuenta nada mientras nada cambia, y
     * que un PC se quede sin luz no lo nota hasta que alguien le habla.
     */
    fun screenOn() = if (SystemClock.elapsedRealtime() - heard > LONG_MS) awoke() else Unit

    fun heard() {
        heard = SystemClock.elapsedRealtime()
    }

    private fun awoke() {
        slept = sleepTime()
        heard()
        onAwoke()
    }

    /** Cuánto ha dormido el procesador desde que arrancó el celular. */
    private fun sleepTime() = SystemClock.elapsedRealtime() - SystemClock.uptimeMillis()

    private companion object {
        const val EVERY_MS = 15 * 60_000L
        const val LONG_MS = 60_000L
    }
}
