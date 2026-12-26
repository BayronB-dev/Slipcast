package dev.mirror.app.service

import android.app.Application
import android.content.ContentProvider
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.content.res.Configuration
import android.graphics.SurfaceTexture
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.view.Surface
import dev.mirror.app.GraphOwner
import dev.mirror.app.Language
import dev.mirror.app.core.Alerts
import dev.mirror.app.core.AppGraph
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Closures
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.CursorListener
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.FileSender
import dev.mirror.app.core.Glance
import dev.mirror.app.core.HelperRole
import dev.mirror.app.core.Installer
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.Notes
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.core.QuickAccess
import dev.mirror.app.core.RemoteInputListener
import dev.mirror.app.core.Stored
import dev.mirror.app.core.Updater
import dev.mirror.app.core.viewing
import java.io.File
import java.io.FileNotFoundException
import java.nio.ByteBuffer
import java.nio.file.Files
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements

/** Anota lo que le piden los servicios; los avisos los pone la prueba en [events]. */
class ServiceCore : MirrorCore {
    override val deviceId = "este"
    override val events = MutableSharedFlow<CoreEvent>(extraBufferCapacity = 1000)
    override val viewing = MutableStateFlow<String?>(null)
    val sent: MutableList<CoreCommand> = Collections.synchronizedList(ArrayList())

    /** Un texto por cada captura que empieza, y "para" cuando se detiene. */
    val captures: MutableList<String> = Collections.synchronizedList(ArrayList())
    val files = HashMap<Long, ParcelFileDescriptor>()

    override fun send(command: CoreCommand) {
        viewing.update(command::viewing)
        sent += command
    }

    override fun startCapture(peer: String, width: Int, height: Int, fps: Int, speed: Int, codec: Codec): Surface? {
        captures += "$peer ${width}x$height@$fps"
        return Surface(SurfaceTexture(captures.size))
    }

    override fun stopCapture() {
        captures += "para"
    }

    /** Para quién se envía el sonido; null si para nadie. Android de mentira no da ninguno. */
    @Volatile var soundFor: String? = null

    override fun startSound(peer: String) {
        soundFor = peer
    }

    override fun sound(samples: ByteBuffer, frames: Int) = Unit

    override fun stopSound() {
        soundFor = null
    }

    override fun acceptFile(peer: String, id: Long, file: ParcelFileDescriptor) {
        files[id] = file
    }

    /** Lo que se está enviando al PC, por su número. */
    val shared = LinkedHashMap<Long, Shared>()

    class Shared(val name: String, val size: Long, val file: ParcelFileDescriptor)

    override fun sendFile(peer: String, id: Long, name: String, size: Long, file: ParcelFileDescriptor) {
        shared[id] = Shared(name, size, file)
    }

    override var remoteInputListener: RemoteInputListener? = null
    override var captureRefreshListener: (() -> Unit)? = null
    override var cursorListener: CursorListener? = null
    override fun setActivePeer(peer: String?) = Unit
    override fun pointer(x: Int, y: Int) = Unit
    override fun button(button: MouseButton, down: Boolean, x: Int, y: Int) = Unit
    override fun wheel(dx: Int, dy: Int) = Unit
    override fun key(code: Int, down: Boolean) = Unit
    override fun text(text: String) = Unit
    override fun setVideoSurface(surface: Surface?) = Unit
    override fun setAudioEnabled(enabled: Boolean) = Unit

    inline fun <reified T : CoreCommand> last(): T? = sent.filterIsInstance<T>().lastOrNull()
    inline fun <reified T : CoreCommand> count(): Int = sent.filterIsInstance<T>().size
}

class ServiceParts : AppGraph {
    override val core = ServiceCore()
    override val settings = MutableStateFlow(AppSettings())
    override val peers = MutableStateFlow(listOf(Peer("pc", DeviceKind.PC, "PC de la sala", macs = listOf(listOf(1, 2, 3, 4, 5, 6)))))
    override var helper: HelperRole? = null
    override var closures: Closures? = null
    override var alerts: Alerts? = null
    override val allowed = MutableStateFlow(setOf("pc"))
    override val quick = FakeQuick()

    /** Cómo está el PC para quien actualiza la app. */
    val pc = MutableStateFlow<PcView?>(null)

    /** El de verdad, con un Android que deja instalar. */
    override val updater: Updater by lazy {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val folder = Files.createTempDirectory("mirror-prueba").toFile()
        val notes = Stored(File(folder, "notas.json"), Notes.serializer(), Notes(), scope, Dispatchers.Unconfined)
        Updater(core, pc, "0.4.0", notes, FakeInstaller, File(folder, "nueva"), { _, _, to -> to.writeText("la app") }, scope, Dispatchers.Unconfined)
    }

    /** El de verdad, que oye lo que diga la prueba. */
    override val sender: FileSender by lazy {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val folder = Files.createTempDirectory("mirror-prueba").toFile()
        val notes = Stored(File(folder, "notas.json"), Notes.serializer(), Notes(), scope, Dispatchers.Unconfined)
        FileSender(core, notes, scope, Dispatchers.Unconfined, Dispatchers.Unconfined, first = 0).also { sender ->
            scope.launch { core.events.collect(sender::on) }
        }
    }
    override fun updateSettings(change: (AppSettings) -> AppSettings) = settings.update(change)
    override fun allow(peer: String, yes: Boolean) = allowed.update { if (yes) it + peer else it - peer }
    override fun joinByCable(invite: String) = core.send(CoreCommand.AcceptInvite(invite, cable = true))
}

object FakeInstaller : Installer {
    override val allowed = true
    override val blocked = false
    override fun accepts(apk: File) = true
    override fun install(apk: File) = Unit
}

/** Anota lo que se le pide; cómo está el PC lo pone la prueba. */
class FakeQuick : QuickAccess {
    override val glance = MutableStateFlow<Glance?>(null)
    val asked = ArrayList<String>()
    override fun wake() = plusAssign("despertar")
    override fun lock() = plusAssign("bloquear")
    override fun disconnect() = plusAssign("cortar")
    private fun plusAssign(what: String) {
        asked += what
    }
}

class ServiceApp : Application(), GraphOwner {
    override val graph = ServiceParts()

    /** Como la de verdad. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        Language.review(this)
    }

    /** Lo que Slipcast puede leer de otra app por su cuenta, sin ninguna hoja delante. */
    val lent: MutableSet<Uri> = ConcurrentHashMap.newKeySet()

    /** La otra app deja que quien recibe un archivo se lo conceda a alguien más. */
    var lends = true

    override fun grantUriPermission(toPackage: String?, uri: Uri, modeFlags: Int) {
        check(toPackage == packageName && modeFlags == Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (!lends) throw SecurityException("esa app no lo admite")
        lent += uri
    }

    /** Sin decir a quién se le quita, se le quitaría a todas las apps que lo tengan. */
    override fun revokeUriPermission(uri: Uri?, modeFlags: Int) = throw AssertionError("hay que decir a quién")

    override fun revokeUriPermission(targetPackage: String?, uri: Uri, modeFlags: Int) {
        check(targetPackage == packageName && modeFlags == Intent.FLAG_GRANT_READ_URI_PERMISSION)
        lent -= uri
    }
}

/** La pantalla virtual de Robolectric no declara modos y la comparación de Android falla. */
@Implements(className = "android.view.DisplayInfo", isInAndroidSdk = false)
class FakeDisplayInfo {
    @Implementation
    fun getRefreshRate(): Float = 120f
}

/** El almacén de archivos de Android, en una carpeta. */
class FakeMedia : ContentProvider() {
    override fun onCreate() = true

    override fun insert(uri: Uri, values: ContentValues?): Uri {
        val id = ++last
        rows[id] = ContentValues(values)
        return ContentUris.withAppendedId(uri, id)
    }

    override fun update(uri: Uri, values: ContentValues?, where: String?, args: Array<out String>?): Int {
        rows.getValue(ContentUris.parseId(uri)).putAll(values)
        return 1
    }

    override fun delete(uri: Uri, where: String?, args: Array<out String>?): Int {
        rows.remove(ContentUris.parseId(uri))
        return 1
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (full) throw FileNotFoundException()
        val access = ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_READ_WRITE or ParcelFileDescriptor.MODE_TRUNCATE
        return ParcelFileDescriptor.open(file(ContentUris.parseId(uri)), access)
    }

    override fun query(uri: Uri, columns: Array<out String>?, where: String?, args: Array<out String>?, order: String?) = null
    override fun getType(uri: Uri): String? = null

    companion object {
        val rows = LinkedHashMap<Long, ContentValues>()
        var full = false
        private var last = 0L
        fun file(id: Long) = File(System.getProperty("java.io.tmpdir"), "mirror-prueba-$id").apply { deleteOnExit() }
        fun reset() {
            rows.clear()
            full = false
            last = 0
        }
    }
}
