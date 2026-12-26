package dev.mirror.app.share

import android.content.Context
import android.content.Intent
import android.content.res.AssetFileDescriptor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.core.content.IntentCompat
import dev.mirror.app.R
import dev.mirror.app.core.CannotLoad
import dev.mirror.app.core.Cargo
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.Loaded
import dev.mirror.app.core.MAX_SHARED_TEXT
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.SendProblem
import dev.mirror.app.service.FileNames
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

/**
 * Lo que otra app comparte con Slipcast, o null si no trae nada que se pueda enviar. Pregunta los nombres a la otra app: puede
 * tardar.
 */
internal fun cargoOf(context: Context, intent: Intent, now: LocalDateTime = LocalDateTime.now()): Cargo? {
    // Una app puede meter en el intent cosas que aquí no existen, y solo leerlo falla.
    val (uris, text) = runCatching { intent.streams() to intent.words() }.getOrElse { return null }
    if (uris.isNotEmpty()) {
        val sources = uris.distinct().map { uri -> uri.takeIf { it.isFrom(context) }?.let { Source(it, context.nameOf(it)) } }
        // Con alguno bueno, los demás se cuentan como que no se pudieron leer.
        return if (sources.all { it == null }) null else SharedFiles(context, sources)
    }
    if (text.isBlank()) return null
    // Una letra a medias no se puede convertir, y el envío entero se perdería.
    val bytes = text.toByteArray()
    if (bytes.size <= MAX_SHARED_TEXT) return SharedText(bytes.decodeToString())
    val name = context.getString(R.string.compartir_texto_archivo, DateTimeFormatter.ofPattern("yyyy-MM-dd HH.mm").format(now))
    return LongText(name, bytes, folder(context))
}

private fun Intent.streams(): List<Uri> {
    val given = when (action) {
        Intent.ACTION_SEND -> listOf(IntentCompat.getParcelableExtra(this, Intent.EXTRA_STREAM, Uri::class.java))
        Intent.ACTION_SEND_MULTIPLE -> IntentCompat.getParcelableArrayListExtra(this, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        else -> return emptyList()
    }
    val streams = given.filterNotNull()
    // Al compartir un enlace, lo que va ahí es la miniatura que se enseña al elegir la app.
    if (streams.isNotEmpty() || words().isNotBlank()) return streams
    return clipData?.run { (0 until itemCount).mapNotNull { getItemAt(it).uri } }.orEmpty()
}

private fun Intent.words(): String = when (action) {
    Intent.ACTION_SEND -> getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
    Intent.ACTION_SEND_MULTIPLE -> getCharSequenceArrayListExtra(Intent.EXTRA_TEXT)?.joinToString("\n")
    else -> null
}.orEmpty()

/**
 * Solo lo que da otra app por la vía de Android. Con una ruta, o con una dirección de la propia Slipcast, cualquiera podría
 * hacerle enviar lo que guarda ella y nadie más puede leer.
 */
private fun Uri.isFrom(context: Context): Boolean {
    // Puede llevar delante el usuario de Android al que pertenece.
    val authority = authority?.substringAfterLast('@').orEmpty()
    return scheme == "content" && authority.isNotEmpty() &&
        context.packageManager.resolveContentProvider(authority, 0)?.packageName != context.packageName
}

private fun Context.nameOf(uri: Uri): String {
    val told = asking {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { row ->
            if (row.moveToFirst()) row.getString(0) else null
        }
    }
    val name = FileNames.clean((told?.ifBlank { null } ?: uri.lastPathSegment.orEmpty()).toByteArray().decodeToString(), getString(R.string.archivo_sin_nombre))
    // Sin extensión, Windows no sabría con qué abrirlo.
    return if (FileNames.saysItsKind(name)) name else name.ending(asking { contentResolver.getType(uri) })
}

/** Con la extensión de ese tipo, si se conoce. La de unos bytes cualesquiera no diría nada. */
private fun String.ending(type: String?): String {
    val extension = type?.takeIf { it != "application/octet-stream" }?.let(MimeTypeMap.getSingleton()::getExtensionFromMimeType)
    return if (extension == null) this else "${trimEnd('.')}.$extension"
}

/** Lo que contesta la otra app, o null: puede fallar de cualquier manera, y su fallo no es de Slipcast. */
private fun <T> asking(question: () -> T?): T? = try {
    question()
} catch (e: Exception) {
    Log.w(LOG_TAG, "la app que comparte no contestó: ${e.javaClass.simpleName}")
    null
}

/** Para lo que hay que copiar antes de enviarlo. */
private fun folder(context: Context) = File(context.cacheDir, "envios")

/** Lo que quedara de otra vez, si Android cerró Slipcast a mitad de un envío. */
internal fun dropCopies(context: Context) {
    folder(context).deleteRecursively()
}

/** [type]: en qué lo convirtió su app para entregarlo; null si va tal cual. [onClose]: lo que haya que recoger después. */
private class OpenFile(
    override val size: Long, private val file: ParcelFileDescriptor, private val type: String? = null, private val onClose: () -> Unit = {},
) : Loaded {
    override fun handTo(core: MirrorCore, peer: String, id: Long, name: String) {
        val fits = type == null || MimeTypeMap.getSingleton().getMimeTypeFromExtension(FileNames.extension(name)) == type
        core.sendFile(peer, id, if (fits) name else name.ending(type), size, file.dup())
    }

    override fun close() {
        runCatching { file.close() }
        onClose()
    }
}

internal class SharedText(override val text: String) : Cargo {
    override val files get() = emptyList<String>()
    override suspend fun load(index: Int): Loaded = throw IllegalStateException("un texto no se abre")
}

/** Un texto que no cabe en un mensaje: va como archivo. */
internal class LongText(name: String, private val content: ByteArray, private val folder: File) : Cargo {
    override val files = listOf(name)
    override val text get() = null
    override suspend fun load(index: Int): Loaded = copied(folder, content.inputStream(), content.size.toLong(), null, folder::getUsableSpace) { false }
}

internal class Source(val uri: Uri, val name: String)

/** [sources]: null, los que no se van a leer. */
internal class SharedFiles(
    context: Context,
    private val sources: List<Source?>,
    private val folder: File = folder(context),
    private val free: () -> Long = { context.cacheDir.usableSpace },
) : Cargo {
    private class Opened(val file: AssetFileDescriptor, val type: String? = null)

    private val app = context.applicationContext
    private val resolver = app.contentResolver
    private val opened = arrayOfNulls<Opened>(sources.size)

    /**
     * Las que Slipcast se concede a sí misma: el permiso que dio la otra app se acaba con la hoja, y así se puede cerrar aunque
     * tarde en entregarlas. Al terminar de abrirlas se las quita.
     */
    private val lent = sources.mapNotNull { it?.uri }.filterTo(HashSet()) { asking { app.grantUriPermission(app.packageName, it, READ) } != null }

    @Volatile private var closed = false

    override val files = sources.map { it?.name ?: context.getString(R.string.archivo_sin_nombre) }
    override val text get() = null

    /** Hay apps que no admiten esa concesión. */
    override val tied = !lent.containsAll(sources.mapNotNull { it?.uri })

    /** Varios a la vez: la otra app puede tener que traer cada uno de internet. */
    override suspend fun open() = try {
        coroutineScope {
            sources.forEachIndexed { index, source ->
                if (source != null) launch {
                    val file = if (closed) null else read(source.uri)
                    synchronized(opened) { if (!closed) opened[index] = file else file?.let(::release) }
                }
            }
        }
    } finally {
        giveBack()
    }

    /** Lo que no es un archivo, como un documento de Google, su app lo entrega convertido si se le dice en qué. */
    private fun read(uri: Uri): Opened? {
        asking { resolver.openAssetFileDescriptor(uri, "r") }?.let { return Opened(it) }
        val types = asking { resolver.getStreamTypes(uri, "*/*") }.orEmpty()
        val type = types.find { it == "application/pdf" } ?: types.firstOrNull() ?: return null
        return asking { resolver.openTypedAssetFileDescriptor(uri, type, null) }?.let { Opened(it, type) }
    }

    private fun giveBack() = synchronized(lent) {
        // Diciendo a quién: si no, Android se lo quitaría a todas las apps que lo tengan.
        lent.forEach { runCatching { app.revokeUriPermission(app.packageName, it, READ) } }
        lent.clear()
    }

    override suspend fun load(index: Int): Loaded {
        val (source, type) = synchronized(opened) { opened[index].also { opened[index] = null } }?.run { file to type }
            ?: throw CannotLoad(SendProblem.UNREADABLE)
        val whole = source.parcelFileDescriptor.statSize
        val part = source.declaredLength
        // Un archivo de verdad se lee tal cual. De lo que llega poco a poco no se sabe cuánto mide ni se puede volver a empezar.
        if (whole >= 0 && source.startOffset == 0L && part <= whole) {
            return OpenFile(if (part == AssetFileDescriptor.UNKNOWN_LENGTH) whole else part, source.parcelFileDescriptor, type)
        }
        return source.use { file ->
            val stream = asking { file.createInputStream() } ?: throw CannotLoad(SendProblem.UNREADABLE)
            copied(folder, stream, part.coerceAtLeast(0), type, free) { closed }
        }
    }

    override fun close() {
        synchronized(opened) {
            closed = true
            for ((index, file) in opened.withIndex()) {
                file?.let(::release)
                opened[index] = null
            }
        }
        giveBack()
    }

    /** Ya no hace falta: si falla al cerrarse, da igual. */
    private fun release(opened: Opened) {
        runCatching { opened.file.close() }
    }

    private companion object {
        const val READ = Intent.FLAG_GRANT_READ_URI_PERMISSION
    }
}

/** [size]: lo que se sabe que va a ocupar, o cero. [type]: ver [OpenFile]. [stopped]: ya no se quiere. */
private fun copied(folder: File, from: InputStream, size: Long, type: String?, free: () -> Long, stopped: () -> Boolean): Loaded = from.use { input ->
    // Primero la carpeta: de una que no existe, Android dice que no tiene sitio.
    folder.mkdirs()
    if (free() - size < SPARE_BYTES) throw CannotLoad(SendProblem.NO_SPACE_HERE)
    val copy = File.createTempFile("envio", null, folder)
    try {
        copy.outputStream().use { output ->
            val piece = ByteArray(1 shl 16)
            var unchecked = 0
            while (true) {
                val read = input.read(piece)
                if (read < 0) break
                if (stopped()) throw IOException("ya no se quiere")
                output.write(piece, 0, read)
                unchecked += read
                if (unchecked < CHECK_BYTES) continue
                unchecked = 0
                if (free() < SPARE_BYTES) throw CannotLoad(SendProblem.NO_SPACE_HERE)
            }
        }
        OpenFile(copy.length(), ParcelFileDescriptor.open(copy, ParcelFileDescriptor.MODE_READ_ONLY), type) { copy.delete() }
    } catch (e: Exception) {
        copy.delete()
        throw e as? CannotLoad ?: CannotLoad(if (free() < SPARE_BYTES) SendProblem.NO_SPACE_HERE else SendProblem.UNREADABLE)
    }
}

/** Lo que se le deja libre al celular, igual que al recibir. */
private const val SPARE_BYTES = 100L * 1024 * 1024
private const val CHECK_BYTES = 4 * 1024 * 1024
