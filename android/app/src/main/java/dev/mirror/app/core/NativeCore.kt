package dev.mirror.app.core

import android.view.Surface
import java.nio.ByteBuffer

/**
 * Funciones de `libmirror.so` (crates/mirror-android/src/bridge.rs). El resto de la app usa
 * [MirrorCore]. Ninguna lanza excepciones salvo [create].
 */
internal object NativeCore {
    init {
        System.loadLibrary("mirror")
    }

    external fun generateSeed(): ByteArray

    /** Identificador que corresponde a una semilla; vacío si no es válida. */
    external fun deviceId(seed: ByteArray): String

    /** [records]: lista JSON con los registros recibidos en [CoreEvent.PeerUpdated]. */
    external fun create(config: String, seed: ByteArray, records: String, listener: Listener): Long

    /** Espera a que terminen sus hilos: [Listener] ya no recibe nada al volver. */
    external fun destroy(handle: Long)

    /** [json]: un [CoreCommand]. */
    external fun command(handle: Long, json: String)

    external fun setActivePeer(handle: Long, peer: String?)
    external fun pointer(handle: Long, x: Int, y: Int)

    /** [button]: posición en [MouseButton]. */
    external fun button(handle: Long, button: Int, down: Boolean, x: Int, y: Int)
    external fun wheel(handle: Long, dx: Int, dy: Int)
    external fun key(handle: Long, code: Int, down: Boolean)
    external fun text(handle: Long, text: String)

    /** [json]: lista de [DecoderInfo]. Sin ella se usa el decodificador que elija Android. */
    external fun setDecoders(handle: Long, json: String)

    /** Vuelve cuando la superficie anterior ya no se usa. */
    external fun setVideoSurface(handle: Long, surface: Surface?)
    external fun setAudioEnabled(handle: Long, enabled: Boolean)

    /** [codec]: posición en [Codec]. */
    external fun startCapture(handle: Long, peer: String, width: Int, height: Int, fps: Int, speed: Int, codec: Int): Surface?
    external fun stopCapture(handle: Long)
    external fun startSound(handle: Long, peer: String)

    /** [samples]: directo, con números de coma flotante en el orden de bytes del celular. Se lee antes de volver. */
    external fun sound(handle: Long, samples: ByteBuffer, frames: Int)
    external fun stopSound(handle: Long)

    /** Repite a [Listener] las formas del cursor ya recibidas y su última posición. */
    external fun replayCursor(handle: Long)

    /** El núcleo pasa a ser dueño de [fd] y lo cierra. */
    external fun acceptFile(handle: Long, peer: String, id: Long, fd: Int)

    /** Lo mismo con el que se envía. */
    external fun sendFile(handle: Long, peer: String, id: Long, name: String, size: Long, fd: Int)

    /**
     * Quita de un informe los nombres, las direcciones y las claves: la misma limpieza que usa el PC. [names]:
     * lista JSON de parejas, cada nombre que se conozca y con qué cambiarlo. Null si no se pudo: sin limpiar no
     * debe salir.
     */
    external fun clean(report: String, names: String): String?

    /** Todo llega en orden desde un mismo hilo, que espera a que se vuelva. */
    interface Listener {
        /** [json]: un [CoreEvent]. */
        fun onEvent(json: String)
        fun onCursor(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int)
        fun onCursorShape(id: Int, width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray)

        /** [json]: lista de [RemoteInput]. */
        fun onRemoteInput(json: String)

        /** Tríos id, x, y. */
        fun onRemoteTouchMove(packed: IntArray)
        fun onCaptureRefresh()
    }
}
