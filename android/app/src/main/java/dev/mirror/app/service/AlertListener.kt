package dev.mirror.app.service

import android.app.Notification
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.PowerManager
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.os.BundleCompat
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.PhoneNotice
import dev.mirror.app.graph

/**
 * Oye las notificaciones de las demás apps, si la persona lo permite en Android y lo enciende en Ajustes. Aquí solo se leen:
 * qué se hace con ellas lo decide [dev.mirror.app.core.Alerts].
 */
class AlertListener : NotificationListenerService() {
    override fun onListenerConnected() {
        val alerts = graph.alerts
        // Tener el permiso no es quererlas. Sin nadie que las espere, Android no debe despertar a la app con cada una.
        if (alerts?.view?.value?.on != true) return requestUnbind()
        current = this
        val (active, ranking) = runCatching { activeNotifications.orEmpty() to currentRanking }.getOrNull() ?: return
        alerts.connected { active.mapNotNull { read(it, ranking) } }
    }

    override fun onListenerDisconnected() {
        if (current === this) current = null
    }

    override fun onDestroy() {
        if (current === this) current = null
        super.onDestroy()
    }

    override fun onNotificationPosted(notification: StatusBarNotification, ranking: RankingMap) {
        // La de Slipcast cambia a menudo, y no hay que leerla para saber que no va.
        if (notification.packageName != packageName) graph.alerts?.posted { read(notification, ranking) }
    }

    override fun onNotificationRemoved(notification: StatusBarNotification, ranking: RankingMap) {
        if (notification.packageName != packageName) graph.alerts?.removed(notification.key)
    }

    /** Null si no se deja leer: dentro puede llevar cosas de la otra app que esta no conoce. */
    private fun read(from: StatusBarNotification, ranking: RankingMap): PhoneNotice? =
        runCatching { notice(this, from, Ranking().takeIf { ranking.getRanking(from.key, it) }) }
            .onFailure { Log.w(LOG_TAG, "una notificación no se pudo leer: ${it.javaClass.simpleName}") }.getOrNull()

    companion object {
        @Volatile private var current: AlertListener? = null

        fun id(context: Context) = ComponentName(context, AlertListener::class.java)

        /** Se encendieron o se apagaron en Ajustes. */
        fun follow(context: Context, on: Boolean) {
            runCatching { if (on) requestRebind(id(context)) else current?.requestUnbind() }
                .onFailure { Log.w(LOG_TAG, "no se pudo cambiar el oyente de notificaciones: ${it.javaClass.simpleName}") }
        }
    }
}

/** Mantiene despierto el celular lo justo para que una notificación llegue al PC: al aparecer, Android solo lo despierta un instante. */
internal class AlertLock(private val context: Context) : (Boolean) -> Unit {
    private val lock = context.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "slipcast:avisos").apply { setReferenceCounted(false) }

    override fun invoke(busy: Boolean) {
        if (busy && !lock.isHeld) MirrorService.check(context)
        // Con plazo, por si nadie llegara a soltarlo.
        if (busy) lock.acquire(LIMIT_MS) else if (lock.isHeld) lock.release()
    }

    private companion object {
        const val LIMIT_MS = 15_000L
    }
}

internal fun notice(context: Context, from: StatusBarNotification, ranking: NotificationListenerService.Ranking?): PhoneNotice {
    val said = from.notification
    val extras = said.extras
    fun flag(which: Int) = said.flags and which != 0
    fun written(key: String) = legible(extras.getCharSequence(key))
    val title = written(Notification.EXTRA_TITLE).ifBlank { written(Notification.EXTRA_TITLE_BIG) }.replace('\n', ' ')
    val lines = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES)?.lastOrNull()
    val text = written(Notification.EXTRA_BIG_TEXT).ifBlank { written(Notification.EXTRA_TEXT) }.ifBlank { legible(lines) }
    val callType = extras.getInt(Notification.EXTRA_CALL_TYPE, 0)
    return PhoneNotice(
        from.key, from.packageName, nameOf(context, from),
        // El aviso de Windows va por su título: que no falte.
        title.ifBlank { text }, if (title.isBlank()) "" else text,
        ongoing = flag(Notification.FLAG_ONGOING_EVENT or Notification.FLAG_NO_CLEAR or Notification.FLAG_FOREGROUND_SERVICE) ||
            said.category == Notification.CATEGORY_SERVICE,
        // Las de antes de Android 12 no dicen de qué clase es la llamada, pero solo la que entra se abre a pantalla completa.
        ringing = said.category == Notification.CATEGORY_CALL &&
            (callType == Notification.CallStyle.CALL_TYPE_INCOMING || callType == 0 && said.fullScreenIntent != null),
        summary = flag(Notification.FLAG_GROUP_SUMMARY), localOnly = flag(Notification.FLAG_LOCAL_ONLY),
        moving = said.category == Notification.CATEGORY_PROGRESS || said.category == Notification.CATEGORY_TRANSPORT ||
            extras.getInt(Notification.EXTRA_PROGRESS_MAX) > 0 || extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE) ||
            extras.containsKey(Notification.EXTRA_MEDIA_SESSION),
        secret = said.visibility == Notification.VISIBILITY_SECRET || ranking?.channel?.lockscreenVisibility == Notification.VISIBILITY_SECRET,
        silent = ranking != null && ranking.importance in NotificationManager.IMPORTANCE_NONE until NotificationManager.IMPORTANCE_DEFAULT ||
            said.group == NotificationCompat.GROUP_KEY_SILENT && said.groupAlertBehavior == Notification.GROUP_ALERT_SUMMARY,
        hushed = ranking != null && (!ranking.matchesInterruptionFilter() || ranking.isSuspended),
        once = flag(Notification.FLAG_ONLY_ALERT_ONCE) && !hasNews(said),
    )
}

/**
 * Lo último de un chat lo escribió otra persona. Eso siempre es noticia: las apps de mensajes cambian la misma notificación con
 * cada mensaje y piden que no vuelva a avisar porque quien suena es el resumen del grupo.
 */
private fun hasNews(said: Notification): Boolean =
    NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(said)?.messages?.lastOrNull()?.person != null

/** Lo que cabe de sobra en un aviso, y sin letras a medias: con una, el núcleo no entendería la orden. */
private fun legible(text: CharSequence?): String = text?.take(MAX_TEXT)?.toString().orEmpty().encodeToByteArray().decodeToString().trim()

private const val MAX_TEXT = 1_000

/** Android no deja preguntar por las demás apps, pero con cada notificación dice de quién es. */
private fun nameOf(context: Context, from: StatusBarNotification): String {
    val apps = context.packageManager
    val app = BundleCompat.getParcelable(from.notification.extras, POSTED_BY, ApplicationInfo::class.java)?.takeIf { it.packageName == from.packageName }
        ?: runCatching { apps.getApplicationInfo(from.packageName, 0) }.getOrNull()
    return legible(app?.loadLabel(apps)).ifBlank { from.packageName }
}

/** `Notification.EXTRA_BUILDER_APPLICATION_INFO`, que no es pública. La pone Android, no la app. */
private const val POSTED_BY = "android.appInfo"
