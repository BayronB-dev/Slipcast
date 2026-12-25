package dev.mirror.app.control

import android.media.MediaCodecInfo
import android.media.MediaCodecInfo.VideoCapabilities.PerformancePoint
import android.media.MediaCodecList
import android.media.MediaFormat
import dev.mirror.app.core.Codec
import dev.mirror.app.core.Quality
import dev.mirror.app.core.ViewRequest
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sqrt

/** Lo que sostiene un codificador de este celular. */
internal interface EncoderLimits {
    /** Ancho y alto deben ser múltiplos de esto. */
    val step: Int

    /** Cuadros por segundo que da a ese tamaño; 0 si no lo admite. */
    fun fps(width: Int, height: Int): Double

    /** Los que se le pueden llegar a pedir. Pasado de ahí, se cierra. */
    fun top(width: Int, height: Int): Double

    /** Los que cabe esperar aunque no los prometa: los que promete a otro tamaño, repartidos entre los píxeles de este. */
    fun hoped(width: Int, height: Int): Double = fps(width, height)
}

/** Tamaño y ritmo con que se envía la pantalla. [speed]: a qué ritmo pedirle al codificador que trabaje. */
internal data class CapturePlan(val width: Int, val height: Int, val fps: Int, val speed: Int = fps) {
    companion object {
        /**
         * Null si el codificador no admite ningún tamaño con esa forma. [strict]: sin pasar de lo que promete, porque ya se
         * vio que no puede.
         */
        fun choose(sourceWidth: Int, sourceHeight: Int, view: ViewRequest, limits: EncoderLimits, strict: Boolean = false): CapturePlan? {
            if (sourceWidth <= 0 || sourceHeight <= 0) return null
            val wanted = view.maxFps.coerceIn(1, MAX_FPS)
            // Con nitidez se prefiere perder cuadros antes que tamaño. Los que pasan de 60 son un
            // regalo: no valen lo que un texto que se lee.
            val needed = min(wanted, if (view.quality == Quality.SHARP) 30 else 60)
            val scale = largestScale(sourceWidth, sourceHeight, view, wanted)

            /** El mayor tamaño que llega a los cuadros que hacen falta; si ninguno llega, el más fluido. */
            fun pick(smallest: Double, rate: (Int, Int) -> Double): Pick? {
                var best: Pick? = null
                for (step in 0..SCALE_STEPS * 3 / 4) {
                    val factor = max(scale * (1 - step.toDouble() / SCALE_STEPS), smallest)
                    val width = align(sourceWidth * factor, limits.step)
                    val height = align(sourceHeight * factor, limits.step)
                    val fps = rate(width, height)
                    // Un 5 % de margen: las cifras medidas de los codificadores son conservadoras.
                    if (fps >= needed * 0.95) return Pick(factor, width, height, fps, fps.roundToInt())
                    if (fps > (best?.rate ?: 0.0)) best = Pick(factor, width, height, fps, fps.toInt().coerceAtLeast(1))
                    if (factor == smallest) break
                }
                return best
            }

            val promised = pick(smallest = 0.0, limits::fps)
            // Muchos celulares prometen bastante menos de lo que dan. Creerles encogería la pantalla hasta que no se lee,
            // y eso es peor que perder algún cuadro.
            val readable = min(scale, READABLE / min(sourceWidth, sourceHeight))
            val hoped = if (strict || promised == null || promised.factor >= readable) null
            else pick(readable, limits::hoped)?.let { it.copy(fps = max(it.fps, min(LEAST_FPS, limits.top(it.width, it.height).toInt()))) }
            return (hoped ?: promised)?.let { plan(it.width, it.height, min(wanted, it.fps), limits) }
        }

        /** [rate]: los cuadros que da a ese tamaño. [fps]: los que se le pedirían. */
        private data class Pick(val factor: Double, val width: Int, val height: Int, val rate: Double, val fps: Int)

        /** Un codificador ahorra trabajando justo al ritmo pedido, y cada cuadro espera su turno. */
        private fun plan(width: Int, height: Int, fps: Int, limits: EncoderLimits) =
            CapturePlan(width, height, fps, min(fps * 2, (limits.top(width, height) * CHIP_SHARE).toInt()).coerceAtLeast(fps))

        private fun largestScale(width: Int, height: Int, view: ViewRequest, fps: Int): Double {
            // Una caja vertical es la forma del celular tal como la vio el PC: gira con él.
            val turned = view.maxHeight > view.maxWidth && width > height
            val boxWidth = if (turned) view.maxHeight else view.maxWidth
            val boxHeight = if (turned) view.maxWidth else view.maxHeight
            var scale = 1.0
            if (boxWidth >= MIN_SIDE) scale = min(scale, boxWidth.toDouble() / width)
            if (boxHeight >= MIN_SIDE) scale = min(scale, boxHeight.toDouble() / height)
            val short = min(width, height)
            when (view.quality) {
                Quality.SPEED -> scale = min(scale, 720.0 / short)
                Quality.AUTO -> if (fps > 30) scale = min(scale, sqrt(FULL_HD / (width.toDouble() * height)))
                Quality.SHARP -> Unit
            }
            return max(scale, min(1.0, MIN_SIDE.toDouble() / short))
        }

        private fun align(value: Double, step: Int): Int = max(1, (value / step).roundToInt()) * step

        private const val MAX_FPS = 120
        private const val MIN_SIDE = 160
        private const val SCALE_STEPS = 32

        /** Lado corto con el que todavía se lee el texto de una pantalla de celular. */
        private const val READABLE = 720.0

        /** Menos que esto no se le pide a ninguno, si lo admite: el que no llega se salta él mismo los que no puede. */
        private const val LEAST_FPS = 30

        /** Más píxeles que estos a 60 cuadros agobian a un celular de gama media. */
        private const val FULL_HD = 1920.0 * 1088

        /**
         * Cuánto de su máximo se le llega a pedir. El resto del chip es para el video que abra otra
         * app: sin ese sitio no arrancaría, o fallaría este al girar el celular.
         */
        private const val CHIP_SHARE = 2.0 / 3
    }
}

internal class CodecLimits private constructor(private val video: MediaCodecInfo.VideoCapabilities) : EncoderLimits {
    override val step: Int = maxOf(2, video.widthAlignment, video.heightAlignment)

    override fun top(width: Int, height: Int): Double =
        if (video.isSizeSupported(width, height)) video.getSupportedFrameRatesFor(width, height).upper else 0.0

    override fun fps(width: Int, height: Int): Double {
        val allowed = top(width, height)
        // Lo que garantiza en tiempo real. Lo «medido» puede venir de otra clase de prueba: el moto
        // g60 publica 16 cuadros por segundo a 1080p, y da 120.
        val sure = RATES.firstOrNull { rate -> promised.any { it.covers(PerformancePoint(width, height, rate)) } }
        if (sure != null) return min(allowed, sure.toDouble())
        val measured = if (allowed > 0) video.getAchievableFrameRatesFor(width, height)?.lower else null
        return if (measured == null) allowed else min(allowed, measured)
    }

    override fun hoped(width: Int, height: Int): Double {
        val allowed = top(width, height)
        val measured = if (allowed > 0) video.getAchievableFrameRatesFor(width, height)?.lower else null
        return min(allowed, max(measured ?: 0.0, pace.toDouble() / blocks(width, height)))
    }

    private val promised = video.supportedPerformancePoints.orEmpty()

    /** Los bloques por segundo que promete en el mejor de los tamaños corrientes. Android no deja leerlos, solo preguntar. */
    private val pace: Int by lazy {
        COMMON.maxOf { (width, height) ->
            val sure = (RATES + 30).firstOrNull { rate -> promised.any { it.covers(PerformancePoint(width, height, rate)) } }
            blocks(width, height) * (sure ?: 0)
        }
    }

    companion object {
        private val RATES = listOf(240, 120, 90, 60)
        private val COMMON = listOf(3840 to 2160, 2560 to 1440, 1920 to 1080, 1280 to 720)

        /** Un codificador trabaja por cuadros de 16 × 16 puntos. */
        private fun blocks(width: Int, height: Int) = (width + 15) / 16 * ((height + 15) / 16)

        private val hardware: Map<Codec, CodecLimits> by lazy {
            val encoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
                .filter { it.isEncoder && !it.isAlias && it.isHardwareAccelerated }
            Codec.entries.mapNotNull { codec ->
                val mime = codec.mime
                encoders.find { info -> info.supportedTypes.any { it.equals(mime, ignoreCase = true) } }
                    ?.getCapabilitiesForType(mime)?.videoCapabilities
                    ?.let { codec to CodecLimits(it) }
            }.toMap()
        }

        /** Los códecs que este celular codifica por hardware. */
        val available: List<Codec> get() = hardware.keys.toList()

        fun of(codec: Codec): CodecLimits? = hardware[codec]

        private val Codec.mime
            get() = when (this) {
                Codec.H264 -> MediaFormat.MIMETYPE_VIDEO_AVC
                Codec.HEVC -> MediaFormat.MIMETYPE_VIDEO_HEVC
            }
    }
}
