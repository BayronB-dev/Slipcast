package dev.mirror.app.session

import android.os.ParcelFileDescriptor
import android.view.Surface
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.CursorListener
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.RemoteInputListener
import java.nio.ByteBuffer
import kotlinx.coroutines.flow.MutableSharedFlow

/** Anota lo que se le pide al núcleo, en orden y con su hora. */
class FakeCore : MirrorCore {
    sealed interface Sent
    data class Pointer(val x: Int, val y: Int) : Sent
    data class Button(val button: MouseButton, val down: Boolean, val x: Int, val y: Int) : Sent
    data class Wheel(val dx: Int, val dy: Int) : Sent
    data class Key(val code: Int, val down: Boolean) : Sent
    data class Text(val text: String) : Sent
    data class Command(val command: CoreCommand) : Sent

    var now = 100_000L
    val sent = mutableListOf<Sent>()
    val times = mutableListOf<Long>()

    private fun note(what: Sent) {
        sent += what
        times += now
    }

    /** Teclas en texto corto: "+1D" pulsa, "-1D" suelta, "a" escribe. */
    fun typed(): List<String> = sent.mapNotNull {
        when (it) {
            is Key -> (if (it.down) "+" else "-") + "%X".format(it.code)
            is Text -> it.text
            is Button -> (if (it.down) "+" else "-") + it.button
            is Wheel -> "rueda"
            is Command -> "orden"
            is Pointer -> null
        }
    }

    override val deviceId = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
    override val events = MutableSharedFlow<CoreEvent>(extraBufferCapacity = 64)
    override fun send(command: CoreCommand) = note(Command(command))
    override fun setActivePeer(peer: String?) = Unit
    override fun pointer(x: Int, y: Int) = note(Pointer(x, y))
    override fun button(button: MouseButton, down: Boolean, x: Int, y: Int) = note(Button(button, down, x, y))
    override fun wheel(dx: Int, dy: Int) = note(Wheel(dx, dy))
    override fun key(code: Int, down: Boolean) = note(Key(code, down))
    override fun text(text: String) = note(Text(text))
    override fun setVideoSurface(surface: Surface?) = Unit
    override fun setAudioEnabled(enabled: Boolean) = Unit
    override var cursorListener: CursorListener? = null
    override fun startCapture(peer: String, width: Int, height: Int, fps: Int, speed: Int, codec: Codec): Surface? = null
    override fun stopCapture() = Unit
    override fun startSound(peer: String) = Unit
    override fun sound(samples: ByteBuffer, frames: Int) = Unit
    override fun stopSound() = Unit
    override var remoteInputListener: RemoteInputListener? = null
    override fun acceptFile(peer: String, id: Long, file: ParcelFileDescriptor) = Unit
}
