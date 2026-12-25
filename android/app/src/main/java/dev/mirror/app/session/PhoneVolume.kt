package dev.mirror.app.session

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import android.os.Build

/** A qué volumen se oye este celular, en los pasos que da Android. */
data class Volume(val now: Int = 0, val max: Int = 1)

/** El volumen multimedia de este celular, que es el de sus teclas. [onChange] avisa también de lo que se cambia con ellas. */
internal class PhoneVolume(private val context: Context, private val onChange: (Volume) -> Unit) {
    private val audio = context.getSystemService(AudioManager::class.java)
    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = onChange(read())
    }

    fun watch() {
        val filter = IntentFilter().apply { CHANGES.forEach(::addAction) }
        // Solo los envía Android, pero al no ser públicos no deja escucharlos sin decir que son para esta app.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        else context.registerReceiver(receiver, filter)
        onChange(read())
    }

    fun unwatch() = context.unregisterReceiver(receiver)

    fun step(up: Boolean) {
        val before = read()
        val direction = if (up) AudioManager.ADJUST_RAISE else AudioManager.ADJUST_LOWER
        audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, 0)
        // Con audífonos, Android pide confirmar antes de pasar de cierto volumen: que se vea su aviso.
        if (up && before.now < before.max && read() == before) {
            audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI)
        }
        onChange(read())
    }

    private fun read() = Volume(audio.getStreamVolume(AudioManager.STREAM_MUSIC), audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC))

    private companion object {
        /** El volumen, el silencio y por dónde suena: cada salida tiene su volumen. Android no les pone nombre público. */
        val CHANGES = listOf(
            "android.media.VOLUME_CHANGED_ACTION", "android.media.STREAM_MUTE_CHANGED_ACTION", "android.media.STREAM_DEVICES_CHANGED_ACTION",
        )
    }
}
