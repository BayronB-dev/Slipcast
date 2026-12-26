package dev.mirror.app.service

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.StatFs
import android.provider.MediaStore.Downloads
import android.util.Log
import android.webkit.MimeTypeMap
import dev.mirror.app.R
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.spoken
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Guarda en Descargas/Slipcast lo que envía el PC. El contenido lo escribe el núcleo. */
internal class FileReceiver(
    private val context: Context,
    private val core: MirrorCore,
    private val notices: Notices,
    private val scope: CoroutineScope,
    private val onBusy: (Boolean) -> Unit,
) {
    private class Incoming(val name: String, val type: String?, val uri: Uri, val notice: Int) {
        var percent = 0
        var shownAt = 0L
    }

    private val resolver = context.contentResolver
    private val files = HashMap<Pair<String, Long>, Incoming>()
    private val busy = MutableStateFlow(emptySet<String>())
    private var notice = Notices.FIRST_FILE_ID

    /** El aviso de lo último que no llegó: tras un corte, el PC lo vuelve a ofrecer desde el principio. */
    private var failed: Pair<Pair<String, String>, Int>? = null

    init {
        notices.dropUnfinished()
    }

    /** Quién está enviando algo ahora mismo. */
    val senders: StateFlow<Set<String>> = busy.asStateFlow()

    fun offered(offer: CoreEvent.FileOffer) {
        val name = FileNames.clean(offer.name, context.spoken().getString(R.string.archivo_sin_nombre))
        val id = failed?.takeIf { it.first == offer.peer to name }?.second ?: notice++
        failed = null
        scope.launch {
            if (!fits(offer.size)) return@launch refuse(offer, id, name, noSpace = true)
            val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(FileNames.extension(name))
            val (uri, output) = withContext(Dispatchers.IO) { create(name, type) } ?: return@launch refuse(offer, id, name)
            files[offer.peer to offer.id] = Incoming(name, type, uri, id)
            changed()
            notices.fileProgress(id, name, 0)
            core.acceptFile(offer.peer, offer.id, output)
        }
    }

    fun progress(event: CoreEvent.FileProgress) {
        val file = files[event.peer to event.id] ?: return
        val percent = if (event.size > 0) (event.received * 100 / event.size).toInt().coerceIn(0, 100) else 0
        val now = System.nanoTime() / 1_000_000
        if (percent == file.percent || now - file.shownAt < 500) return
        file.percent = percent
        file.shownAt = now
        notices.fileProgress(file.notice, file.name, percent)
    }

    fun ended(peer: String, id: Long, ok: Boolean) {
        val file = files.remove(peer to id) ?: return
        changed()
        if (!ok) failed = peer to file.name to file.notice
        scope.launch {
            val saved = withContext(Dispatchers.IO) { if (ok) publish(file.uri) else discard(file.uri) }
            when {
                saved -> notices.fileReady(file.notice, file.name, file.uri, file.type)
                // Si ya está llegando otra vez, el aviso es de ese intento.
                files.values.none { it.notice == file.notice } -> notices.fileFailed(file.notice, file.name)
            }
        }
    }

    private fun changed() {
        busy.value = files.keys.map { it.first }.toSet()
        onBusy(files.isNotEmpty())
    }

    /** Se fue el PC: lo que estaba a medias ya no llegará. */
    fun lost(peer: String) = files.keys.filter { it.first == peer }.forEach { (_, id) -> ended(peer, id, false) }

    /** Ese PC ya no tiene permiso: lo que estuviera enviando se corta. El núcleo avisa de cada uno en [ended]. */
    fun stop(peer: String) = files.keys.filter { it.first == peer }.forEach { (_, id) -> core.send(CoreCommand.CancelFile(peer, id)) }

    private fun refuse(offer: CoreEvent.FileOffer, notice: Int, name: String, noSpace: Boolean = false) {
        core.send(CoreCommand.RefuseFile(offer.peer, offer.id))
        notices.fileFailed(notice, name, noSpace)
    }

    private fun fits(size: Long): Boolean = runCatching {
        StatFs(Environment.getExternalStorageDirectory().path).availableBytes - size > SPARE_BYTES
    }.getOrDefault(true)

    /** Queda oculto para las demás apps hasta que esté completo. Si el nombre ya existe, Android le añade un número. */
    private fun create(name: String, type: String?): Pair<Uri, ParcelFileDescriptor>? = attempt {
        val values = ContentValues().apply {
            put(Downloads.DISPLAY_NAME, name)
            put(Downloads.MIME_TYPE, type ?: "application/octet-stream")
            put(Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Slipcast")
            put(Downloads.IS_PENDING, 1)
        }
        val uri = resolver.insert(Downloads.EXTERNAL_CONTENT_URI, values) ?: return@attempt null
        val output = attempt { resolver.openFileDescriptor(uri, "w") }
        if (output == null) discard(uri)
        output?.let { uri to it }
    }

    private fun publish(uri: Uri): Boolean =
        attempt { resolver.update(uri, ContentValues().apply { put(Downloads.IS_PENDING, 0) }, null, null) > 0 } == true

    private fun discard(uri: Uri): Boolean {
        attempt { resolver.delete(uri, null, null) }
        return false
    }

    private fun <T> attempt(block: () -> T?): T? = try {
        block()
    } catch (e: Exception) {
        Log.w(LOG_TAG, "no se pudo guardar un archivo: ${e.javaClass.simpleName}")
        null
    }

    private companion object {
        const val SPARE_BYTES = 100L * 1024 * 1024
    }
}
