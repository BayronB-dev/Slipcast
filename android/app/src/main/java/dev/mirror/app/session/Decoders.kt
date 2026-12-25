package dev.mirror.app.session

import android.media.MediaCodecInfo.VideoCapabilities
import android.media.MediaCodecInfo.VideoCapabilities.PerformancePoint
import android.media.MediaCodecList
import dev.mirror.app.core.Codec

/** Qué video decodifica este celular por hardware. */
object Decoders {
    private val types = mapOf(Codec.HEVC to "video/hevc", Codec.H264 to "video/avc")
    private val sizes = listOf(3840 to 2160, 2560 to 1440, 1920 to 1080, 1280 to 720)

    /** La primera vez tarda unas decenas de milisegundos: no llamar desde el hilo de la interfaz. */
    val limits: List<DecoderLimits> by lazy {
        val decoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
            .filter { !it.isEncoder && it.isHardwareAccelerated && !it.isAlias }
        types.mapNotNull { (codec, type) ->
            decoders.filter { info -> info.supportedTypes.any { it.equals(type, ignoreCase = true) } }
                // Un fabricante puede declarar algo que Android no sabe leer: ese no sirve.
                .firstNotNullOfOrNull { info -> runCatching { limits(codec, info.getCapabilitiesForType(type).videoCapabilities) }.getOrNull() }
        }
    }

    private fun limits(codec: Codec, video: VideoCapabilities?): DecoderLimits? {
        val (long, short) = sizes.firstOrNull { (width, height) -> video?.isSizeSupported(width, height) == true } ?: return null
        return DecoderLimits(codec, long, short, video?.let(::fpsAt1080) ?: 0)
    }

    private fun fpsAt1080(video: VideoCapabilities): Int {
        if (!video.isSizeSupported(1920, 1080)) return 0
        // Lo medido por el fabricante vale más que lo prometido.
        video.getAchievableFrameRatesFor(1920, 1080)?.let { return it.lower.toInt() }
        val promised = video.supportedPerformancePoints ?: return 0
        return listOf(240, 120, 60).firstOrNull { fps -> promised.any { it.covers(PerformancePoint(1920, 1080, fps)) } } ?: 0
    }
}
