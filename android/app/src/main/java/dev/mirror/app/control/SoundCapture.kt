package dev.mirror.app.control

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.Process
import android.util.Log
import androidx.core.content.edit
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.PhoneSound
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield

/**
 * Lo que suena en este celular, hacia el PC; cuándo lo decide [flow]. Usa la misma proyección que la imagen.
 *
 * Android toma el sonido de cada app antes de aplicarle el volumen: con el celular en silencio, al PC le llega igual y
 * entero. Las apps que no dejan grabar lo que suena se oyen en el celular: [Withheld].
 */
internal class SoundCapture(
    context: Context,
    private val core: MirrorCore,
    private val projection: () -> MediaProjection?,
    showing: Flow<String?>,
    allowed: Flow<Boolean>,
) : SoundFlow.Stage {
    // Un solo hilo propio: cada 10 ms llega un trozo y no puede esperar a nadie.
    private val thread = Executors.newSingleThreadExecutor { work ->
        Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            work.run()
        }, "mirror-sonido")
    }
    private val scope = CoroutineScope(SupervisorJob() + thread.asCoroutineDispatcher())

    // Por si la vez anterior el proceso murió con el celular callado.
    private val hush = Hush(Speaker(context)).apply { end() }
    private val audio = context.getSystemService(AudioManager::class.java)
    val flow = SoundFlow(scope, this, showing, allowed)

    fun close() {
        scope.launch {
            flow.finish()
            scope.cancel()
            thread.shutdown()
        }
    }

    // --- Lo que pide SoundFlow, siempre en el hilo del sonido ---

    override fun answer(peer: String, state: PhoneSound) = core.send(CoreCommand.SetPhoneSound(peer, state))

    override suspend fun send(peer: String, tell: (PhoneSound) -> Unit) {
        // En números de coma flotante, como los quiere el núcleo; de 16 bits, donde Android no los dé así.
        val record = open(AudioFormat.ENCODING_PCM_FLOAT) ?: open(AudioFormat.ENCODING_PCM_16BIT) ?: return
        try {
            runCatching { record.startRecording() }.onFailure { Log.w(LOG_TAG, "no se pudo empezar a tomar el sonido", it) }
            if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) return
            core.startSound(peer)
            hush.begin()
            tell(PhoneSound.ON)
            pump(record, tell)
        } finally {
            record.release()
            core.stopSound()
            hush.end()
        }
    }

    /** Pasa cada trozo al núcleo. Vuelve si Android deja de darlos. */
    private suspend fun pump(record: AudioRecord, tell: (PhoneSound) -> Unit) {
        val samples = ByteBuffer.allocateDirect(FRAMES * CHANNELS * Float.SIZE_BYTES).order(ByteOrder.nativeOrder())
        val floats = samples.asFloatBuffer()
        val withheld = Withheld(hush, { audio.isMusicActive }, tell)
        val whole = if (record.audioFormat == AudioFormat.ENCODING_PCM_16BIT) ShortArray(FRAMES * CHANNELS) else null
        while (true) {
            // Cuántos valores llegaron o, si es negativo, qué falló.
            val read = if (whole == null) {
                record.read(samples, samples.capacity(), AudioRecord.READ_BLOCKING).let { if (it > 0) it / Float.SIZE_BYTES else it }
            } else {
                record.read(whole, 0, whole.size, AudioRecord.READ_BLOCKING).also { for (i in 0 until it) floats.put(i, whole[i] / 32768f) }
            }
            when {
                read > 0 -> {
                    core.sound(samples, read / CHANNELS)
                    withheld.heard((0 until read).all { floats[it] == 0f })
                }
                read == 0 -> delay(BLOCK_MS)
                else -> {
                    Log.w(LOG_TAG, "Android dejó de dar el sonido: $read")
                    return
                }
            }
            // Aquí se atiende lo que haya cambiado, también dejar de enviar.
            yield()
        }
    }

    @SuppressLint("MissingPermission") // Sin él, SoundFlow no llega hasta aquí.
    private fun open(encoding: Int): AudioRecord? {
        val projection = projection() ?: return null
        return try {
            val sources = AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                // El sonido del PC que suena aquí no debe volver a él.
                .excludeUid(Process.myUid())
                .build()
            val format = AudioFormat.Builder().setEncoding(encoding).setSampleRate(RATE).setChannelMask(AudioFormat.CHANNEL_IN_STEREO).build()
            val record = AudioRecord.Builder().setAudioFormat(format).setAudioPlaybackCaptureConfig(sources).build()
            if (record.state == AudioRecord.STATE_INITIALIZED) record else null.also { record.release() }
        } catch (e: RuntimeException) {
            Log.w(LOG_TAG, "Android no dio el sonido", e)
            null
        }
    }

    /** El volumen multimedia, sin mostrar nada en la pantalla. */
    private class Speaker(context: Context) : Hush.Phone {
        private val audio = context.getSystemService(AudioManager::class.java)
        private val memory = context.getSharedPreferences("sonido", Context.MODE_PRIVATE)

        override val quiet get() = audio.getStreamVolume(AudioManager.STREAM_MUSIC) == 0

        override fun mute(on: Boolean) {
            // Con «No molestar», algún celular no deja tocarlo.
            runCatching { audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, if (on) AudioManager.ADJUST_MUTE else AudioManager.ADJUST_UNMUTE, 0) }
                .onFailure { Log.w(LOG_TAG, "no se pudo cambiar el silencio: ${it.javaClass.simpleName}") }
        }

        override var ours: Boolean
            get() = memory.getBoolean(MUTED, false)
            set(value) = memory.edit(commit = true) { putBoolean(MUTED, value) }
    }

    private companion object {
        const val RATE = 48_000
        const val CHANNELS = 2
        const val BLOCK_MS = 10L
        const val FRAMES = (RATE * BLOCK_MS / 1000).toInt()
        const val MUTED = "callado"
    }
}
