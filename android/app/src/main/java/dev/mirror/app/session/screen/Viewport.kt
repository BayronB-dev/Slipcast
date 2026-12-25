package dev.mirror.app.session.screen

import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.min

/**
 * Dónde cae la imagen del PC dentro de la vista, en píxeles. Son solo cuentas: ampliar o mover
 * no vuelve a dibujar el video. Los puntos de la imagen ([u], [v]) van de 0 a 1.
 *
 * Lo que mueve un dedo se aplica al instante. Lo demás (el teclado que se abre, el cursor que
 * movió el PC) llega deslizándose: [step] avanza ese recorrido.
 */
class Viewport(private val density: Float) {
    // Zona despejada: sin la muesca.
    private var areaLeft = 0f
    private var areaTop = 0f
    private var areaRight = 1f
    private var areaBottom = 1f

    /** Hasta dónde se ve cuando el teclado tapa la parte de abajo. */
    private var floor = Float.MAX_VALUE

    private var imageWidth = 1920f
    private var imageHeight = 1080f

    /** Tamaño de la imagen entera, sin ampliar. */
    var fitWidth = 1f
        private set
    var fitHeight = 1f
        private set
    var zoom = 1f
        private set

    private var x = 0f
    private var y = 0f
    private var glideX = 0f
    private var glideY = 0f

    val left get() = x + glideX
    val top get() = y + glideY
    val width get() = fitWidth * zoom
    val height get() = fitHeight * zoom

    /** Píxeles de esta pantalla por cada píxel del PC. */
    val scale get() = width / imageWidth

    private val visibleBottom get() = floor.coerceIn(min(areaTop + MIN_VISIBLE * density, areaBottom), areaBottom)

    fun u(px: Float) = (px - left) / width
    fun v(py: Float) = (py - top) / height

    /** La vista cambió de tamaño, por ejemplo al girar: se conserva a la vista el punto ([u], [v]). */
    fun setArea(left: Float, top: Float, right: Float, bottom: Float, u: Float, v: Float) {
        val far = maxOf(right, left + 1)
        val low = maxOf(bottom, top + 1)
        if (left == areaLeft && top == areaTop && far == areaRight && low == areaBottom) return
        areaLeft = left
        areaTop = top
        areaRight = far
        areaBottom = low
        refit(u, v)
    }

    /** Tamaño en píxeles de la pantalla del PC. */
    fun setImage(width: Int, height: Int, u: Float, v: Float) {
        if (width <= 0 || height <= 0 || width.toFloat() == imageWidth && height.toFloat() == imageHeight) return
        imageWidth = width.toFloat()
        imageHeight = height.toFloat()
        refit(u, v)
    }

    private fun refit(u: Float, v: Float) {
        val fit = min((areaRight - areaLeft) / imageWidth, (areaBottom - areaTop) / imageHeight)
        fitWidth = imageWidth * fit
        fitHeight = imageHeight * fit
        x = (areaLeft + areaRight) / 2 - u * width
        y = (areaTop + visibleBottom) / 2 - v * height
        glideX = 0f
        glideY = 0f
        settle()
    }

    /** El teclado tapa desde [y]; [Float.MAX_VALUE] si no hay. Deja a la vista el punto dado. */
    fun setFloor(y: Float, u: Float, v: Float) {
        if (y == floor) return
        gliding {
            floor = y
            settle()
            bring(u, v)
        }
    }

    /** Pellizco: lo que estaba bajo los dedos sigue bajo los dedos. */
    fun zoomBy(factor: Float, px: Float, py: Float, dx: Float, dy: Float) {
        val before = zoom
        val fromX = left
        val fromY = top
        zoom = (zoom * factor).coerceIn(1f, MAX_ZOOM)
        val grown = zoom / before
        glideX = 0f
        glideY = 0f
        x = px + dx - (px - fromX) * grown
        y = py + dy - (py - fromY) * grown
        settle()
    }

    /**
     * El cursor pasó de un punto a otro llevado por un dedo. La vista lo acompaña para que no se
     * acerque al borde, y nunca corrige más de lo que él se movió: así no hay saltos.
     */
    fun follow(fromU: Float, fromV: Float, toU: Float, toV: Float) {
        x += chase(x, width, areaLeft, areaRight, fromU, toU)
        y += chase(y, height, areaTop, visibleBottom, fromV, toV)
        settle()
    }

    private fun chase(start: Float, size: Float, from: Float, to: Float, before: Float, after: Float): Float {
        val margin = margin(from, to)
        val now = start + after * size
        val then = start + before * size
        return when {
            now < from + margin -> (min(then, from + margin) - now).coerceAtLeast(0f)
            now > to - margin -> (maxOf(then, to - margin) - now).coerceAtMost(0f)
            else -> 0f
        }
    }

    /** Lleva la vista, deslizándola, hasta que el punto se vea con holgura. */
    fun reveal(u: Float, v: Float) = gliding { bring(u, v) }

    private fun bring(u: Float, v: Float) {
        val mx = margin(areaLeft, areaRight)
        val my = margin(areaTop, visibleBottom)
        val px = x + u * width
        val py = y + v * height
        x += px.coerceIn(areaLeft + mx, areaRight - mx) - px
        y += py.coerceIn(areaTop + my, visibleBottom - my) - py
        settle()
    }

    /**
     * Con un ratón de verdad la imagen ampliada se recorre como con una lupa: cada borde de la
     * pantalla enseña el de la imagen, y el cursor va siempre bajo el puntero.
     */
    fun magnify(px: Float, py: Float) {
        val nextX = slide(px, x, width, areaLeft, areaRight)
        val nextY = slide(py, y, height, areaTop, visibleBottom)
        val far = MARGIN * density
        if (abs(nextX - left) > far || abs(nextY - top) > far) {
            gliding {
                x = nextX
                y = nextY
            }
        } else {
            x = nextX
            y = nextY
        }
    }

    private fun slide(p: Float, start: Float, size: Float, from: Float, to: Float): Float {
        if (size <= to - from) return start
        val at = p.coerceIn(from, to)
        return at - (at - from) / (to - from) * size
    }

    /** El punto visible de la imagen más cercano, dejando sitio para ver el cursor entero. */
    fun visibleU(u: Float) = visible(u, x, width, areaLeft, areaRight)
    fun visibleV(v: Float) = visible(v, y, height, areaTop, visibleBottom)

    private fun visible(at: Float, start: Float, size: Float, from: Float, to: Float): Float {
        val inset = min(CURSOR_ROOM * density, (to - from) / 3)
        val low = if (start >= from) 0f else (from + inset - start) / size
        val high = if (start + size <= to) 1f else (to - inset - start) / size
        return at.coerceIn(low.coerceIn(0f, 1f), high.coerceIn(low.coerceIn(0f, 1f), 1f))
    }

    /** Avanza el deslizamiento. Devuelve si queda recorrido. */
    fun step(dtMs: Float): Boolean {
        val rest = exp(-dtMs / GLIDE_MS)
        glideX *= rest
        glideY *= rest
        if (abs(glideX) < 0.5f && abs(glideY) < 0.5f) {
            glideX = 0f
            glideY = 0f
        }
        return gliding
    }

    val gliding get() = glideX != 0f || glideY != 0f

    private inline fun gliding(change: () -> Unit) {
        val fromX = left
        val fromY = top
        change()
        glideX = fromX - x
        glideY = fromY - y
    }

    private fun margin(from: Float, to: Float) = min(MARGIN * density, (to - from) / 3)

    /** Lo que cabe se coloca; lo que no cabe no deja huecos y llega a mostrarse entero. */
    private fun settle() {
        x = place(x, width, areaLeft, areaRight, 0.5f)
        // En vertical queda sitio de sobra: algo más arriba, y el pulgar no tapa la imagen.
        y = place(y, height, areaTop, visibleBottom, 0.35f)
    }

    private fun place(start: Float, size: Float, from: Float, to: Float, bias: Float): Float {
        val room = to - from - size
        return if (room >= 0) from + room * bias else start.coerceIn(to - size, from)
    }

    private companion object {
        const val MAX_ZOOM = 5f

        // En dp.
        const val MARGIN = 48f
        const val CURSOR_ROOM = 24f
        const val MIN_VISIBLE = 48f
        const val GLIDE_MS = 60f
    }
}
