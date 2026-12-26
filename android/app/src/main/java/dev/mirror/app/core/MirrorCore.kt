package dev.mirror.app.core

import android.os.ParcelFileDescriptor
import android.view.Surface
import java.nio.ByteBuffer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * El núcleo, visto por el resto de la app. Hay uno por proceso, que nace con él y no se
 * cierra. Todo se puede llamar desde cualquier hilo y nada bloquea, salvo lo indicado.
 */
interface MirrorCore {
    /** Identificador de este celular. */
    val deviceId: String

    /** En orden y sin perder ninguno mientras se esté escuchando. */
    val events: SharedFlow<CoreEvent>

    fun send(command: CoreCommand)

    // --- Ver y manejar el PC. Ruta rápida, sin JSON. ---

    /** El PC cuya imagen se pidió, o null. Sale de las propias órdenes, las dé quien las dé. */
    val viewing: StateFlow<String?> get() = NOBODY

    /** A quién va dirigido lo que sigue. */
    fun setActivePeer(peer: String?)

    /** De 0 a 65535 sobre la imagen del PC. Solo importa la última posición. */
    fun pointer(x: Int, y: Int)
    fun button(button: MouseButton, down: Boolean, x: Int, y: Int)

    /** En 1/120 de muesca; positivo hacia arriba y hacia la derecha. */
    fun wheel(dx: Int, dy: Int)

    /** Scancode del juego 1; las teclas extendidas llevan 0xE0 en el byte alto. */
    fun key(code: Int, down: Boolean)
    fun text(text: String)

    /** Dónde se pinta el PC. Con null se deja de pintar; al volver, espera a que se libere la anterior. */
    fun setVideoSurface(surface: Surface?)

    /** Si el sonido del PC se oye en este celular. */
    fun setAudioEnabled(enabled: Boolean)

    /**
     * Se llama desde un hilo del núcleo; debe volver enseguida. Al ponerlo se repiten las formas ya
     * recibidas y la última posición.
     */
    var cursorListener: CursorListener?

    // --- Dejarse ver y manejar ---

    /**
     * Arranca el codificador y devuelve la superficie donde hay que dibujar la pantalla.
     * Llamarlo otra vez cambia de tamaño y devuelve otra. Null si no se pudo. [speed]: a cuántos
     * cuadros por segundo pedirle que trabaje, para que cada uno espere menos.
     */
    fun startCapture(peer: String, width: Int, height: Int, fps: Int, speed: Int, codec: Codec): Surface?
    fun stopCapture()

    /** A partir de aquí, lo que llegue por [sound] es para ese PC. */
    fun startSound(peer: String)

    /**
     * Lo que acaba de sonar en este celular: dos canales a 48 kHz, intercalados, en números de coma flotante. [samples] es
     * directo, y al volver ya se puede usar otra vez.
     */
    fun sound(samples: ByteBuffer, frames: Int)
    fun stopSound()

    /**
     * El otro equipo espera una imagen completa y con la pantalla quieta Android no entrega
     * ninguna. Hay que provocarla: `setSurface(null)` y, unos 50 ms después, `setSurface(superficie)`
     * en el VirtualDisplay. Seguidas no sirven: Android solo aplica la última y no nota ningún cambio.
     * Se repite cada medio segundo mientras haga falta. Se llama desde un hilo del núcleo; debe volver
     * enseguida.
     */
    var captureRefreshListener: (() -> Unit)?
        get() = null
        set(_) {}

    /** Se llama en orden desde un mismo hilo del núcleo; debe volver enseguida. */
    var remoteInputListener: RemoteInputListener?

    /** El núcleo escribe en [file] y lo cierra. */
    fun acceptFile(peer: String, id: Long, file: ParcelFileDescriptor)

    /**
     * Envía [size] bytes de [file], que se tiene que poder leer desde cualquier posición. El núcleo lo cierra. [id] lo elige
     * la app, y no se repite. Hace falta conexión: con ella o sin ella, termina con un [CoreEvent.SendEnded].
     */
    fun sendFile(peer: String, id: Long, name: String, size: Long, file: ParcelFileDescriptor) = Unit
}

private val NOBODY = MutableStateFlow<String?>(null)
private val NONE_ALLOWED = MutableStateFlow(emptySet<String>())

/** A qué PC se está viendo después de esta orden, si antes era [now]. */
internal fun CoreCommand.viewing(now: String?): String? = when (this) {
    is CoreCommand.Connect -> if (want.viewPc) peer else now.takeUnless { it == peer }
    is CoreCommand.StartView -> if (view.stream == StreamKind.PC_SCREEN) peer else now
    is CoreCommand.StopView -> now.takeUnless { it == peer && stream == StreamKind.PC_SCREEN }
    is CoreCommand.Disconnect -> now.takeUnless { it == peer }
    is CoreCommand.Forget -> now.takeUnless { it == peer }
    else -> now
}

interface CursorListener {
    /**
     * [echo]: cuántas posiciones enviadas con [MirrorCore.pointer] ya aplicó el PC. La cuenta empieza
     * en cero cada vez que [MirrorCore.setActivePeer] cambia de equipo; repetir el mismo no la reinicia.
     */
    fun onCursor(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int)

    /** Imagen de una forma, una sola vez por [id]. RGBA sin premultiplicar. */
    fun onCursorShape(id: Int, width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray)
}

interface RemoteInputListener {
    fun onInput(events: List<RemoteInput>)

    /** Movimiento de los dedos ya apoyados: solo importa el más reciente. Tríos id, x, y. */
    fun onTouchMove(packed: IntArray)
}

/** Lo que comparten las piezas de la app; lo crea [dev.mirror.app.MirrorApp]. */
interface AppGraph {
    val core: MirrorCore
    val settings: StateFlow<AppSettings>
    val peers: StateFlow<List<Peer>>
    fun updateSettings(change: (AppSettings) -> AppSettings)

    /** Los PC que pueden ver y manejar este celular. Los demás tienen que pedirlo. */
    val allowed: StateFlow<Set<String>> get() = NONE_ALLOWED
    fun allow(peer: String, yes: Boolean) = Unit

    /** Se une al PC que entregó esa invitación por adb. */
    fun joinByCable(invite: String) = Unit

    /** Null: aquí no hay nada que tocar sin abrir la app. */
    val quick: QuickAccess? get() = null

    /** Null: este equipo no es un ayudante. Para cambiarlo hay que volver a abrir la app. */
    val helper: HelperRole? get() = null

    /** Si el celular cierra Slipcast por su cuenta. */
    val closures: Closures? get() = null

    /** Null: la app no se actualiza sola. */
    val updater: Updater? get() = null

    /** Null: este equipo no manda sus notificaciones a ningún PC. */
    val alerts: Alerts? get() = null

    /** Null: desde aquí no se envía nada a un PC. */
    val sender: FileSender? get() = null

    /** Ese PC está viendo este celular, o a punto de verlo: dejar de verlo a él no debe cortarle la conexión. */
    fun isWatching(peer: String): Boolean = false

    /** Va o viene algo de ese PC, y tampoco debe cortarse. */
    fun isCarrying(peer: String): Boolean = updater?.source?.value == peer || sender?.isSending(peer) == true
}
