package dev.mirror.app.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import dev.mirror.app.core.Updater
import dev.mirror.app.graph
import java.io.File
import kotlin.concurrent.thread

/** Vuelve a estar disponible tras reiniciar el celular o actualizar la app. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // Solo el sistema puede enviar estas dos; cualquier otra cosa no es para nosotros.
        if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            MirrorService.start(context)
        }
        if (intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            val folder = File(context.filesDir, Updater.FOLDER)
            // Se actualizó desde aquí. Por el cable, el resultado lo cuenta el PC.
            if (Updater.whole(folder).exists()) Notices(context).updated()
            folder.deleteRecursively()
        }
        if (intent.action == Intent.ACTION_BOOT_COMPLETED) {
            // Recién arrancado, crear las piezas de la app puede tardar: se espera fuera del hilo principal.
            val pending: PendingResult? = goAsync()
            thread(name = "mirror-arranque") {
                context.graph.closures?.phoneStarted(context)
                pending?.finish()
            }
        }
    }
}
