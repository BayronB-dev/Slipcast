package dev.mirror.app.session

import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Codec
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.ViewRequest
import kotlin.math.max
import kotlin.math.min

/** Hasta dónde llega un decodificador de video por hardware. */
data class DecoderLimits(
    val codec: Codec,
    /** Lado largo y lado corto. */
    val maxLong: Int,
    val maxShort: Int,
    /** Cuadros por segundo que alcanza a 1080p; 0 si no se sabe. */
    val fpsAt1080: Int,
)

data class Screen(val width: Int, val height: Int, val hz: Float)

/**
 * Lo máximo que este celular puede mostrar y decodificar. Con eso, la red y la calidad elegida,
 * el PC decide en cada momento cuánto enviar.
 */
fun viewRequest(
    decoders: List<DecoderLimits>,
    screen: Screen,
    settings: AppSettings,
    monitor: Int,
    maxFps: Int = 120,
): ViewRequest {
    // HEVC primero: a igual tasa se ve mejor, y el celular lo decodifica más rápido.
    val usable = listOf(Codec.HEVC, Codec.H264).mapNotNull { codec -> decoders.find { it.codec == codec } }
    // Pedir menos que 1080p en una pantalla pequeña arruinaría el texto al ampliar.
    val long = max(max(screen.width, screen.height), 1920)
    val short = max(min(screen.width, screen.height), 1080)
    val refresh = screen.hz + 1
    // El PC envía siempre el primero: que el otro no llegue a tanto no importa.
    val reach = usable.firstOrNull()?.fpsAt1080 ?: 0
    val fps = listOf(120, 90).firstOrNull { rate -> rate <= min(refresh, maxFps.toFloat()) && reach >= rate * HEADROOM } ?: 60
    return ViewRequest(
        stream = StreamKind.PC_SCREEN,
        codecs = usable.map { it.codec }.ifEmpty { listOf(Codec.H264) },
        maxWidth = usable.minOfOrNull { it.maxLong }?.coerceAtMost(long) ?: long,
        maxHeight = usable.minOfOrNull { it.maxShort }?.coerceAtMost(short) ?: short,
        maxFps = fps,
        audio = settings.audio,
        quality = settings.quality,
        monitor = monitor,
    )
}

/** Un decodificador al límite hace cola, y cada cuadro en cola es retraso. */
private const val HEADROOM = 1.25f

/**
 * Vigila que el celular siga el ritmo pedido. Lo que declara un decodificador no siempre se
 * cumple, y menos con el equipo caliente.
 */
class PaceGuard {
    private var late = 0

    /** Con las cifras de cada segundo, devuelve si conviene pedir menos cuadros. */
    fun tooFast(decodeUs: Int, fps: Int): Boolean {
        // Más de dos cuadros a la vez dentro del decodificador es que se acumulan.
        late = if (fps > 60 && decodeUs.toLong() * fps > 2_000_000) late + 1 else 0
        return late >= 3
    }
}
