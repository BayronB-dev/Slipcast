package dev.mirror.app.session.screen

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.lerp
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

/**
 * De la pantalla de arcilla del PC a la de verdad. Mientras se conecta, el video espera detrás de la de
 * arcilla, de su tamaño; con la primera imagen se abre en ella una ventana y las dos crecen juntas hasta el
 * sitio de siempre. Son solo cuentas, en píxeles: ni la imagen ni los toques esperan a que acabe.
 *
 * Si la escena no llegó a verse, o la ventana cambia de forma a mitad de camino, la imagen pasa a su sitio de
 * golpe. Las horas son las de cada cuadro, en nanosegundos: quien pregunte en el mismo cuadro ve lo mismo.
 */
@Stable
class Entrance {
    /** Hay una ventana abierta en la escena: desde la primera imagen hasta que deja de haber. */
    var open by mutableStateOf(false)
        private set

    /** Cuánto de camino lleva: 0, donde la pantalla de arcilla; 1, en su sitio. */
    private var share by mutableFloatStateOf(1f)

    /** Milisegundos desde que se abrió. */
    private var gone by mutableFloatStateOf(0f)

    /** Cuánto se ve por la ventana: el video aparece en un instante, no de golpe. */
    val clarity get() = min(1f, gone / CLEAR_MS)

    /** Cuánto se ha oscurecido lo que rodea a la ventana, hasta quedar en negro. */
    val dusk get() = min(1f, gone / DUSK_MS).let { 1 - (1 - it) * (1 - it) }

    /** Aún va de camino. */
    val moving get() = open && share < 1f

    /** La última pantalla de arcilla que se vio. Solo cuenta mientras quede camino. */
    private var clay = Rect.Zero
    private var clayRadius = 0f
    private var startedAt = 0L

    /** Desde cuándo tapa la escena todo lo que hay detrás; 0, no se sabe. Al abrir la sesión, desde el principio. */
    private var coveredAt = Long.MIN_VALUE
    private var picture = false

    /** El sitio de siempre. */
    private var place = Rect.Zero

    /** Dónde se ve el video ahora. */
    var video = Rect.Zero
        private set

    /** Se llama cuando el video cambia de sitio sin que lo pida quien lo coloca. */
    var onMove: () -> Unit = {}

    /** Dónde está la pantalla de arcilla en la ventana. Solo la cuenta una escena que se está viendo. */
    fun clayAt(screen: Rect, radius: Float, now: Long) {
        if (picture) return
        // Mientras aparece sobre la última imagen, el video no debe moverse.
        if (coveredAt == 0L) coveredAt = now + COVER_NS
        if (now < coveredAt || share == 0f && screen == clay) return
        clay = screen
        clayRadius = radius
        share = 0f
        onMove()
    }

    /** La escena se fue. Si el video ya salió de ella, sigue su camino. */
    fun clayGone() {
        if (picture) return
        share = 1f
        onMove()
    }

    /** Hay imagen o deja de haberla. */
    fun picture(there: Boolean) {
        if (there == picture) return
        picture = there
        if (there) {
            open = share == 0f
            gone = 0f
            startedAt = 0
        } else {
            open = false
            coveredAt = 0
        }
        if (!open) share = 1f
    }

    /** La ventana cambió de tamaño: lo que se veía crecer ya no está donde estaba. */
    fun cut() {
        if (moving) share = 1f
    }

    /** Avanza hasta la hora de este cuadro. */
    fun step(now: Long) {
        if (!moving) return
        if (startedAt == 0L) startedAt = now
        gone = (now - startedAt) / 1e6f
        share = if (gone >= ENTER_MS) 1f else 1 - (1 - (gone / ENTER_MS).pow(2)).pow(2.2f)
    }

    /** Coloca el video sabiendo cuál es su sitio de siempre. */
    fun place(left: Float, top: Float, width: Float, height: Float) {
        // Se pregunta con cada movimiento del cursor, y casi nunca cambia.
        if (place.left != left || place.top != top || place.width != width || place.height != height) {
            place = Rect(left, top, left + width, top + height)
        }
        // Sin restos de redondeo: ahí se queda.
        video = if (share == 1f) place else towardsPlace(around(clay))
    }

    /**
     * El video entero, sin deformar, de modo que cubra la pantalla de arcilla aunque no tengan la misma forma.
     * Y algo más: entre el marco y él no asoma el fondo ni si llegara un cuadro tarde.
     */
    private fun around(screen: Rect): Rect {
        val scale = max(screen.width / place.width, screen.height / place.height) * SPARE
        val x = place.width * scale / 2
        val y = place.height * scale / 2
        return Rect(screen.center.x - x, screen.center.y - y, screen.center.x + x, screen.center.y + y)
    }

    /** La ventana de la escena: del tamaño de la pantalla de arcilla al principio y del video al final. */
    val window: Rect get() = towardsPlace(clay)
    val windowRadius: Float get() = clayRadius * (1 - share)

    private fun towardsPlace(from: Rect) = lerp(from, place, share)

    /** Un punto de la ventana, donde estaría si el video ya hubiera llegado: así se toca lo que se ve. */
    fun settledX(x: Float) = if (moving) place.left + (x - video.left) / video.width * place.width else x
    fun settledY(y: Float) = if (moving) place.top + (y - video.top) / video.height * place.height else y

    companion object {
        /** Lo que tarda la imagen en llegar a su sitio, y en irse la escena de la que salió. */
        const val ENTER_MS = 350
        private const val CLEAR_MS = 110f
        private const val DUSK_MS = 270f
        private const val SPARE = 1.04f

        /** Lo que tarda en taparla la escena, con un margen. */
        private const val COVER_NS = 320_000_000L
    }
}
