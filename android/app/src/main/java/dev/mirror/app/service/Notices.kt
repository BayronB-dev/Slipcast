package dev.mirror.app.service

import android.annotation.SuppressLint
import android.app.DownloadManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.core.app.NotificationCompat
import dev.mirror.app.MainActivity
import dev.mirror.app.R
import dev.mirror.app.control.ProjectionActivity
import dev.mirror.app.core.Delivery
import dev.mirror.app.core.Glance
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.Mood
import dev.mirror.app.core.SendStep
import dev.mirror.app.core.Tap
import dev.mirror.app.quick.Quick
import dev.mirror.app.quick.text
import dev.mirror.app.share.ShareActivity
import dev.mirror.app.share.detail
import dev.mirror.app.share.percent
import dev.mirror.app.share.title
import dev.mirror.app.share.what
import dev.mirror.app.spoken
import dev.mirror.app.ui.helperText

/** Los avisos de Slipcast: el discreto de siempre, lo que hay que permitir y los archivos. */
internal class Notices(private val base: Context) {
    private val manager = base.getSystemService(NotificationManager::class.java)

    /** El idioma puede cambiar con el servicio en marcha: cada aviso se escribe con el que haya entonces. */
    private val context get() = base.spoken()

    init {
        nameChannels()
    }

    /** Android los guarda con el nombre que se les dio: al cambiar de idioma hay que dárselo otra vez. */
    fun nameChannels() {
        fun channel(id: String, name: Int, importance: Int) =
            NotificationChannel(id, context.getString(name), importance).apply { setShowBadge(false) }
        manager.createNotificationChannels(
            listOf(
                channel(STATUS, R.string.aviso_canal_estado, NotificationManager.IMPORTANCE_LOW),
                channel(REQUESTS, R.string.aviso_canal_solicitudes, NotificationManager.IMPORTANCE_HIGH),
                channel(FILES, R.string.aviso_canal_archivos, NotificationManager.IMPORTANCE_DEFAULT),
                channel(VERSIONS, R.string.nueva_canal, NotificationManager.IMPORTANCE_HIGH),
            ),
        )
    }

    /**
     * El que mantiene el servicio en marcha. Con alguien mirando, dice quién y deja cortar; si no, dice cómo
     * está el PC y deja entrar o despertarlo.
     */
    fun status(paired: Boolean, viewer: String?, controlling: Boolean, pc: Glance?): Notification {
        val text = when {
            viewer != null && controlling -> context.getString(R.string.aviso_manejando, viewer)
            viewer != null -> context.getString(R.string.aviso_viendo, viewer)
            paired -> context.getString(R.string.aviso_listo)
            else -> context.getString(R.string.aviso_sin_pc)
        }
        return standing(text)
            // Android retrasa unos segundos estos avisos; este no debe tardar cuando alguien mira.
            .setForegroundServiceBehavior(
                if (viewer != null) NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE else NotificationCompat.FOREGROUND_SERVICE_DEFAULT,
            )
            .apply {
                if (viewer != null) {
                    addAction(0, context.getString(R.string.aviso_cortar), cut())
                } else if (pc != null) {
                    if (pc.mood != Mood.UNKNOWN) setContentText(context.getString(R.string.quick_aviso, pc.name, context.getString(pc.mood.text)))
                    val action = when (pc.tap) {
                        Tap.ENTER -> R.string.entrar
                        Tap.WAKE -> R.string.despertar
                        Tap.OPEN -> null
                    }
                    if (action != null) addAction(0, context.getString(action), open(Quick.open(context, pc)))
                }
            }
            .build()
    }

    /** El de un ayudante: si puede encender [pc] o qué se lo impide. Sin [pc], todavía no está unido. */
    fun helper(need: HelperNeed?, pc: String?): Notification =
        if (pc == null) standing(context.getString(R.string.ayudante_unir)).build()
        else standing(context.getString(R.string.ayudante_cuida, pc)).setContentText(context.getString(helperText(need))).build()

    /** El que está siempre, sin molestar. */
    private fun standing(title: String) = builder(STATUS)
        .setContentTitle(title)
        .setContentIntent(open(Quick.home(context)))
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setSilent(true)
        .setShowWhen(false)
        .setCategory(Notification.CATEGORY_SERVICE)
        .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)

    /**
     * Un PC sin permiso quiere ver este celular o, con [file], enviarle un archivo. Se queda hasta que se
     * conteste, aunque el PC se canse de esperar: así la próxima vez entra sin preguntar. [alert]: que suene,
     * aunque ya estuviera a la vista.
     */
    fun askForAccess(peer: String, name: String, file: Boolean, alert: Boolean) {
        val detail = context.getString(if (file) R.string.permiso_pc_archivo_detalle else R.string.permiso_pc_ver_detalle)
        val refuse = PendingIntent.getService(context, 0, MirrorService.refusal(context, peer), FLAGS)
        val notice = builder(REQUESTS)
            .setContentTitle(context.getString(if (file) R.string.permiso_pc_archivo else R.string.permiso_pc_ver, name))
            .setContentText(detail)
            .setStyle(NotificationCompat.BigTextStyle().bigText(detail))
            // No como desde su icono: «entrar al abrir» llevaría al PC, y aquí se viene a contestarle.
            .setContentIntent(open(Intent(context, MainActivity::class.java)))
            .setDeleteIntent(refuse)
            .addAction(0, context.getString(R.string.permiso_pc_si), open(AllowActivity.intent(context, peer)))
            .addAction(0, context.getString(R.string.permiso_pc_no), refuse)
            .setOnlyAlertOnce(!alert)
            .build()
        manager.notify(peer, ACCESS_ID, notice)
    }

    fun accessAnswered(peer: String) = manager.cancel(peer, ACCESS_ID)

    /** Pide que toquen el celular para poder verlo. Con la pantalla bloqueada se abre solo. */
    fun askForCapture(asker: String) {
        val answer = open(ProjectionActivity.intent(context))
        val notice = builder(REQUESTS)
            .setContentTitle(context.getString(R.string.aviso_pedir, asker))
            .setContentText(context.getString(R.string.aviso_pedir_detalle))
            .setContentIntent(answer)
            .setFullScreenIntent(answer, true)
            .setAutoCancel(true)
            .build()
        show(REQUEST_ID, notice)
    }

    fun captureAnswered() = manager.cancel(REQUEST_ID)

    /** Slipcast acaba de cerrarse delante de quien lo actualizó: por aquí vuelve a él. */
    fun updated() = show(
        UPDATED_ID,
        builder(VERSIONS)
            .setContentTitle(context.getString(R.string.nueva_lista))
            .setContentText(context.getString(R.string.nueva_lista_detalle))
            .setContentIntent(open(Quick.home(context)))
            .setAutoCancel(true)
            .build(),
    )

    fun fileProgress(id: Int, name: String, percent: Int) = show(
        id,
        builder(FILES)
            .setContentTitle(context.getString(R.string.archivo_recibiendo, name))
            .setProgress(100, percent, false)
            .setOngoing(true)
            .setSilent(true)
            .build(),
    )

    /** Si Android cerró Slipcast a mitad de un archivo, nadie más quitaría su aviso, y en muchos celulares la persona no puede. */
    fun dropUnfinished() = manager.activeNotifications.filter { it.id >= FIRST_FILE_ID && it.isOngoing }.forEach { manager.cancel(it.id) }

    fun fileReady(id: Int, name: String, uri: Uri, type: String?) = show(
        id,
        builder(FILES)
            .setContentTitle(name)
            .setContentText(context.getString(R.string.archivo_listo))
            .setContentIntent(open(viewer(uri, type)))
            .setAutoCancel(true)
            .build(),
    )

    fun fileFailed(id: Int, name: String, noSpace: Boolean = false) = show(
        id,
        builder(FILES)
            .setContentTitle(context.getString(if (noSpace) R.string.archivo_sin_espacio else R.string.archivo_fallo, name))
            .setAutoCancel(true)
            .build(),
    )

    /**
     * Lo que se envía a un PC, mientras va y cuando acaba. Al tocarlo se abre su hoja, y al apartar el de uno que no pudo ser,
     * se olvida.
     */
    fun sending(delivery: Delivery) {
        val step = delivery.step
        val sheet = open(ShareActivity.follow(context, delivery.id))
        val stop = PendingIntent.getService(context, 0, MirrorService.dropDelivery(context, delivery.id), FLAGS)
        val text = delivery.detail()?.read(context) ?: delivery.what.read(context)
        val notice = builder(FILES).setContentTitle(delivery.title().read(context)).setContentText(text)
        when (step) {
            // Aquí ya no hay nada que ver: el archivo está en el PC.
            SendStep.Done -> notice.setContentIntent(open(Quick.home(context))).setAutoCancel(true)
            is SendStep.Failed -> notice.setContentIntent(sheet).setDeleteIntent(stop).setStyle(NotificationCompat.BigTextStyle().bigText(text))
            else -> notice.setContentIntent(sheet).setOngoing(true).setSilent(true).addExtras(Bundle().apply { putString(TO, delivery.pc) })
                .setProgress(100, (step as? SendStep.Going)?.percent ?: 0, step !is SendStep.Going)
                .addAction(0, context.getString(R.string.cancelar), stop)
        }
        manager.notify(SENDING, delivery.id, notice.build())
    }

    fun sendingOver(id: Int) = manager.cancel(SENDING, id)

    fun canTell() = canTell(context)

    /** Lo que se enviaba cuando Android cerró Slipcast ya no va a terminar: si su aviso solo desapareciera, parecería que llegó. */
    fun tellUnsent() = manager.activeNotifications.filter { it.tag == SENDING && it.isOngoing }.forEach { left ->
        val pc = left.notification.extras.getString(TO) ?: return@forEach sendingOver(left.id)
        val text = context.getString(R.string.compartir_interrumpido)
        val notice = builder(FILES).setContentTitle(context.getString(R.string.compartir_fallo, pc)).setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text)).setContentIntent(open(Quick.home(context))).setAutoCancel(true)
        manager.notify(SENDING, left.id, notice.build())
    }

    private fun builder(channel: String) = NotificationCompat.Builder(context, channel)
        .setSmallIcon(R.drawable.ic_aviso_mirror)
        .setColor(context.getColor(R.color.aviso_acento))

    /** Sin tipo conocido, o si es una app para instalar, es mejor llevar a la carpeta. */
    private fun viewer(uri: Uri, type: String?): Intent =
        if (type == null || type == "application/vnd.android.package-archive") {
            Intent(DownloadManager.ACTION_VIEW_DOWNLOADS)
        } else {
            Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }

    private fun open(intent: Intent): PendingIntent {
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        // Dos archivos distintos no deben compartir el mismo aviso guardado.
        return PendingIntent.getActivity(context, intent.data.hashCode(), intent, FLAGS)
    }

    private fun cut() = PendingIntent.getService(context, 0, MirrorService.intent(context, MirrorService.ACTION_CUT), FLAGS)

    /** Sin el permiso de avisos Android lo descarta, que es justo lo que el usuario eligió. */
    @SuppressLint("NotificationPermission")
    private fun show(id: Int, notice: Notification) = manager.notify(id, notice)

    companion object {
        const val STATUS_ID = 1
        const val REQUEST_ID = 2
        const val ACCESS_ID = 3
        const val UPDATED_ID = 4
        const val FIRST_FILE_ID = 100
        private const val STATUS = "estado"
        private const val REQUESTS = "solicitudes"
        private const val FILES = "archivos"
        private const val VERSIONS = "versiones"

        /** Con ella, los números de los envíos no se confunden con los de arriba. */
        private const val SENDING = "envio"

        /** En el aviso de un envío en marcha, cómo se llama su PC: lo único que queda de él si Android cierra Slipcast. */
        private const val TO = "dev.mirror.PC"
        private const val FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT

        /** Si el de un envío llegaría a verse: la persona puede tener apagados todos los de Slipcast, o solo esos. */
        fun canTell(context: Context): Boolean = context.getSystemService(NotificationManager::class.java).run {
            areNotificationsEnabled() && getNotificationChannel(FILES)?.importance != NotificationManager.IMPORTANCE_NONE
        }
    }
}
