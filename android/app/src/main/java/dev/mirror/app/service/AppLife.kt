package dev.mirror.app.service

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Process
import android.os.SystemClock
import android.provider.Settings
import dev.mirror.app.core.Closures
import dev.mirror.app.core.Death
import kotlinx.coroutines.delay

// Lo que Android sabe de los arranques del celular y de los cierres de la app, para [Closures].

/** Al ponerse en marcha la app. */
internal fun Closures.appStarted(context: Context) {
    val now = System.currentTimeMillis()
    val awake = SystemClock.elapsedRealtime()
    // Esto solo sirve para dar un consejo: si el celular no contesta, la app arranca igual.
    val exits = runCatching { context.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, 5) }
    val last = exits.getOrDefault(emptyList()).filter { it.processName == context.packageName }.maxByOrNull { it.timestamp }
    started(last?.let { Death(it.timestamp, it.ours) }, at = now - (awake - Process.getStartElapsedRealtime()), phoneOnSince = now - awake)
}

/** Al avisar Android de que el celular arrancó. */
internal fun Closures.phoneStarted(context: Context) = phoneStarted(bootCount(context))

/** Al abrirla la persona. Si la app no estaba en marcha, puede ser que el celular no la dejara arrancar con él. */
internal suspend fun Closures.appOpened(context: Context) {
    val awake = SystemClock.elapsedRealtime()
    if (awake - Process.getStartElapsedRealtime() > JUST_BORN_MS || awake < SETTLED_MS) return
    // Con el celular ocupado, el aviso de que arrancó puede venir todavía de camino.
    delay(LATE_MS)
    val installed = context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime
    foundStopped(bootCount(context), System.currentTimeMillis() - SystemClock.elapsedRealtime(), installed)
}

private fun bootCount(context: Context) = Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, 0)

/** Falló ella, se actualizó, o Android la cerró por algo que hizo o que le cambiaron: no es cosa del fabricante. */
private val ApplicationExitInfo.ours
    get() = when (reason) {
        ApplicationExitInfo.REASON_EXIT_SELF, ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_CRASH_NATIVE,
        ApplicationExitInfo.REASON_ANR, ApplicationExitInfo.REASON_INITIALIZATION_FAILURE, ApplicationExitInfo.REASON_PERMISSION_CHANGE,
        ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE, ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE,
        ApplicationExitInfo.REASON_PACKAGE_UPDATED, ApplicationExitInfo.REASON_MEMORY_LIMITER, ApplicationExitInfo.REASON_ANOMALY,
        -> true
        // Android 17 también cuenta así su límite de memoria.
        ApplicationExitInfo.REASON_OTHER -> description?.contains("MemoryLimiter") == true
        else -> false
    }

/** Si su proceso nació hace menos, lo creó la persona al abrirla. */
private const val JUST_BORN_MS = 15_000L

/** Antes de esto el celular aún puede estar arrancando a los demás. */
private const val SETTLED_MS = 10 * 60_000L
private const val LATE_MS = 3 * 60_000L
