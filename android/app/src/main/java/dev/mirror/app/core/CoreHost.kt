package dev.mirror.app.core

import android.media.MediaCodecInfo.CodecCapabilities
import android.media.MediaCodecList
import android.os.ParcelFileDescriptor
import android.util.Log
import android.view.Surface
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.flow.update
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonObject
import java.nio.ByteBuffer
import kotlin.concurrent.thread

/**
 * El núcleo nativo. Se crea uno por proceso y no se cierra.
 *
 * [seed] sale de [generateSeed] y no cambia nunca: es la identidad de este celular.
 * [records] son los [CoreEvent.PeerUpdated.record] guardados.
 */
class CoreHost(config: CoreConfig, seed: ByteArray, records: List<JsonObject>) : MirrorCore {
    companion object {
        /**
         * Crea la identidad de este celular. Se llama solo la primera vez y el resultado se guarda
         * cifrado: quien lo tenga puede hacerse pasar por él.
         */
        fun generateSeed(): ByteArray = NativeCore.generateSeed()
    }

    private val hub = CoreEventHub()
    private val handle = NativeCore.create(
        MirrorJson.encodeToString(CoreConfig.serializer(), config),
        seed,
        MirrorJson.encodeToString(ListSerializer(JsonObject.serializer()), records),
        hub,
    )

    override val deviceId: String = NativeCore.deviceId(seed)
    override val events: SharedFlow<CoreEvent> get() = hub.events
    override var cursorListener: CursorListener?
        get() = hub.cursorListener
        set(value) {
            hub.cursorListener = value
            if (value != null) NativeCore.replayCursor(handle)
        }
    override var remoteInputListener by hub::remoteInputListener
    override var captureRefreshListener by hub::captureRefreshListener

    init {
        // Preguntar por los códecs tarda la primera vez; el núcleo sabe arrancar sin la respuesta.
        thread(name = "mirror-codecs", isDaemon = true) {
            runCatching { DecoderInfo.available() }
                .onSuccess {
                    val json = MirrorJson.encodeToString(ListSerializer(DecoderInfo.serializer()), it)
                    NativeCore.setDecoders(handle, json)
                }
                .onFailure { Log.w(LOG_TAG, "no se pudo leer la lista de códecs", it) }
        }
    }

    private val seen = MutableStateFlow<String?>(null)
    override val viewing: StateFlow<String?> get() = seen

    override fun send(command: CoreCommand) {
        seen.update(command::viewing)
        NativeCore.command(handle, MirrorJson.encodeToString(CoreCommand.serializer(), command))
    }

    override fun setActivePeer(peer: String?) = NativeCore.setActivePeer(handle, peer)
    override fun pointer(x: Int, y: Int) = NativeCore.pointer(handle, x, y)
    override fun button(button: MouseButton, down: Boolean, x: Int, y: Int) =
        NativeCore.button(handle, button.ordinal, down, x, y)

    override fun wheel(dx: Int, dy: Int) = NativeCore.wheel(handle, dx, dy)
    override fun key(code: Int, down: Boolean) = NativeCore.key(handle, code, down)
    override fun text(text: String) = NativeCore.text(handle, text)

    override fun setVideoSurface(surface: Surface?) = NativeCore.setVideoSurface(handle, surface)
    override fun setAudioEnabled(enabled: Boolean) = NativeCore.setAudioEnabled(handle, enabled)

    override fun startCapture(peer: String, width: Int, height: Int, fps: Int, speed: Int, codec: Codec): Surface? =
        NativeCore.startCapture(handle, peer, width, height, fps, speed, codec.ordinal)

    override fun stopCapture() = NativeCore.stopCapture(handle)

    override fun startSound(peer: String) = NativeCore.startSound(handle, peer)
    override fun sound(samples: ByteBuffer, frames: Int) = NativeCore.sound(handle, samples, frames)
    override fun stopSound() = NativeCore.stopSound(handle)

    override fun acceptFile(peer: String, id: Long, file: ParcelFileDescriptor) =
        NativeCore.acceptFile(handle, peer, id, file.detachFd())

    override fun sendFile(peer: String, id: Long, name: String, size: Long, file: ParcelFileDescriptor) =
        NativeCore.sendFile(handle, peer, id, name, size, file.detachFd())
}

/** Reparte lo que llega del núcleo. Un fallo de quien escucha no debe detener a los demás. */
internal class CoreEventHub : NativeCore.Listener {
    // Sin límite: quien escucha puede retrasarse, pero no perder eventos ni frenar al núcleo.
    private val flow = MutableSharedFlow<CoreEvent>(extraBufferCapacity = Int.MAX_VALUE)

    /** Lo que llegó antes de que alguien escuchara; null desde el primero que lo hizo. */
    private var early: ArrayDeque<CoreEvent>? = ArrayDeque()

    /** Quien se suscribe primero recibe también lo que pasó desde que nació el núcleo. */
    val events: SharedFlow<CoreEvent> = flow.onSubscription {
        synchronized(this@CoreEventHub) {
            early?.forEach(flow::tryEmit)
            early = null
        }
    }

    @Volatile var cursorListener: CursorListener? = null
    @Volatile var remoteInputListener: RemoteInputListener? = null
    @Volatile var captureRefreshListener: (() -> Unit)? = null

    override fun onEvent(json: String) = guarded("evento") {
        val event = MirrorJson.decodeFromString(CoreEvent.serializer(), json)
        synchronized(this) { early?.addLast(event) ?: flow.tryEmit(event) }
    }

    override fun onCursor(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int) = guarded("cursor") {
        cursorListener?.onCursor(x, y, visible, shape, echo)
    }

    override fun onCursorShape(id: Int, width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray) =
        guarded("cursor") { cursorListener?.onCursorShape(id, width, height, hotX, hotY, rgba) }

    override fun onRemoteInput(json: String) = guarded("entrada") {
        remoteInputListener?.onInput(MirrorJson.decodeFromString(ListSerializer(RemoteInput.serializer()), json))
    }

    override fun onRemoteTouchMove(packed: IntArray) = guarded("entrada") {
        remoteInputListener?.onTouchMove(packed)
    }

    override fun onCaptureRefresh() = guarded("captura") { captureRefreshListener?.invoke() }

    private inline fun guarded(what: String, action: () -> Unit) {
        // Solo la clase del error: el mensaje podría citar texto del usuario.
        runCatching(action).onFailure { Log.e(LOG_TAG, "falló al atender $what: ${it.javaClass.name}") }
    }
}

/** Lo que el núcleo necesita saber de un decodificador para elegir el más rápido. */
@Serializable
internal data class DecoderInfo(
    val name: String,
    val codec: Codec,
    val hardware: Boolean,
    /** Declara FEATURE_LowLatency. */
    val lowLatency: Boolean,
) {
    companion object {
        private val types = mapOf(Codec.H264 to "video/avc", Codec.HEVC to "video/hevc")

        /** En el orden de preferencia de Android. */
        fun available(): List<DecoderInfo> {
            val decoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder }
            return types.flatMap { (codec, type) ->
                decoders.filter { info -> info.supportedTypes.any { it.equals(type, ignoreCase = true) } }
                    .map { info ->
                        val features = info.getCapabilitiesForType(type)
                        DecoderInfo(
                            name = info.name,
                            codec = codec,
                            hardware = info.isHardwareAccelerated,
                            lowLatency = features.isFeatureSupported(CodecCapabilities.FEATURE_LowLatency),
                        )
                    }
            }
        }
    }
}
