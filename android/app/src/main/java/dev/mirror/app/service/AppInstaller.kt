package dev.mirror.app.service

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageInstaller.SessionParams
import android.content.pm.PackageManager
import android.os.Build
import android.os.UserManager
import android.provider.Settings
import android.util.Log
import androidx.core.content.IntentCompat
import androidx.core.net.toUri
import dev.mirror.app.core.Installer
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import dev.mirror.app.graph
import java.io.File
import kotlin.concurrent.thread

/** Actualiza Slipcast con el instalador de Android. Desde Android 12, solo pregunta la primera vez. */
internal class AppInstaller(private val context: Context) : Installer {
    private val packages = context.packageManager

    override val allowed get() = packages.canRequestPackageInstalls()

    /** Los ponen los administradores del celular y la Protección avanzada. */
    override val blocked: Boolean
        get() {
            val users = context.getSystemService(UserManager::class.java)
            return listOf(
                UserManager.DISALLOW_INSTALL_APPS, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES,
                UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES_GLOBALLY,
            ).any(users::hasUserRestriction)
        }

    override fun accepts(apk: File): Boolean {
        val inside = packages.getPackageArchiveInfo(apk.path, 0) ?: return false
        val own = packages.getPackageInfo(context.packageName, 0)
        return inside.packageName == own.packageName && inside.longVersionCode > own.longVersionCode
    }

    override fun install(apk: File) {
        val installer = packages.packageInstaller
        for (old in installer.mySessions) {
            // Al abandonarla contestaría que falló, y parecería que habla de la nueva.
            answer(old.sessionId, PendingIntent.FLAG_NO_CREATE)?.cancel()
            runCatching { installer.abandonSession(old.sessionId) }
        }
        val params = SessionParams(SessionParams.MODE_FULL_INSTALL).apply {
            // Con otra app dentro, Android se niega.
            setAppPackageName(context.packageName)
            setSize(apk.length())
            setInstallReason(PackageManager.INSTALL_REASON_USER)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) setRequireUserAction(SessionParams.USER_ACTION_NOT_REQUIRED)
            // Ni de una tienda ni un archivo suelto: con un archivo, Android 13 y 14 volverían a bloquear la accesibilidad.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) setPackageSource(PackageInstaller.PACKAGE_SOURCE_OTHER)
        }
        val id = installer.createSession(params)
        installer.openSession(id).use { session ->
            session.openWrite(apk.name, 0, apk.length()).use { output ->
                apk.inputStream().use { it.copyTo(output, 1 shl 16) }
                session.fsync(output)
            }
            session.commit(answer(id, PendingIntent.FLAG_UPDATE_CURRENT)!!.intentSender)
        }
        Log.i(LOG_TAG, "versión nueva entregada a Android")
    }

    /** Por dónde contesta. Android escribe la respuesta dentro, así que tiene que poder cambiarlo. */
    private fun answer(session: Int, how: Int): PendingIntent? {
        val changeable = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
        return PendingIntent.getBroadcast(context, session, Intent(context, InstallReceiver::class.java), how or changeable)
    }

    companion object {
        /** La pantalla de Android donde se deja que Slipcast instale apps. */
        fun permission(context: Context) =
            Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, "package:${context.packageName}".toUri())
    }
}

/** Lo que contesta Android al instalar la versión nueva. */
class InstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val next = answerOf(intent) ?: return
        // Si la app se cerró mientras Android preguntaba, crear sus piezas puede tardar.
        val pending: PendingResult? = goAsync()
        thread(name = "mirror-instalacion") {
            context.graph.updater?.answered(next)
            pending?.finish()
        }
    }
}

/** Null si salió bien, que casi nunca se llega a leer: Android ya cerró la app. */
internal fun answerOf(intent: Intent): Update? {
    val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
    if (status == PackageInstaller.STATUS_SUCCESS) return null
    val ask = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java)
    if (status == PackageInstaller.STATUS_PENDING_USER_ACTION && ask != null) return Update.Confirm(ask)
    Log.w(LOG_TAG, "Android no instaló la versión nueva: $status, ${intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)}")
    return Update.Failed(
        when (status) {
            // También contesta así si exige que quien hace la app esté registrado, y a eso la persona no dijo nada.
            PackageInstaller.STATUS_FAILURE_ABORTED -> if (intent.hasExtra(UNVERIFIED)) UpdateProblem.UNKNOWN else UpdateProblem.REFUSED
            PackageInstaller.STATUS_FAILURE_BLOCKED -> UpdateProblem.BLOCKED
            PackageInstaller.STATUS_FAILURE_STORAGE -> UpdateProblem.NO_SPACE
            else -> UpdateProblem.UNKNOWN
        },
    )
}

/** `PackageInstaller.EXTRA_DEVELOPER_VERIFICATION_FAILURE_REASON`, que solo existe desde Android 16 QPR2. */
private const val UNVERIFIED = "android.content.pm.extra.DEVELOPER_VERIFICATION_FAILURE_REASON"
