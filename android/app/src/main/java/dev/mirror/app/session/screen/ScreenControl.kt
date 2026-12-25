package dev.mirror.app.session.screen

import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.PointerMode
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.session.PcInput
import dev.mirror.app.session.gestures.GestureAction
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Lleva los gestos y el ratón a la pantalla del PC: mueve el cursor, pulsa, desplaza y amplía.
 * Todo en el hilo de la interfaz.
 */
class ScreenControl(
    private val input: PcInput,
    private val density: Float,
    private val now: () -> Long,
    private val effects: Effects,
) {
    interface Effects {
        /** Vibración corta de confirmación. */
        fun buzz()
        fun toggleKeyboard()

        /** Se pulsó en el PC: el texto que se estaba escribiendo puede haber quedado en otro sitio. */
        fun clicked()
    }

    val viewport = Viewport(density)
    val cursor = CursorTracker(now)
    var mode = PointerMode.TRACKPAD
        set(value) {
            field = value
            aimed = true
        }
    var naturalScroll = true

    private var sourceWidth = 1920
    private var sourceHeight = 1080

    /** El cursor se movió y el PC aún no lo sabe. */
    private var pending = false
    private var sentX = -1
    private var sentY = -1

    /** En toque directo, si se tocó la imagen y no el margen. */
    private var aimed = true
    private var dragging = false
    private var scrolling = false

    private var clickAt = 0L
    private var clickX = 0
    private var clickY = 0

    private val wireX get() = (cursor.u * FULL).roundToInt()
    private val wireY get() = (cursor.v * FULL).roundToInt()

    fun setStream(info: StreamInfo) {
        sourceWidth = info.sourceWidth.coerceAtLeast(2)
        sourceHeight = info.sourceHeight.coerceAtLeast(2)
        viewport.setImage(sourceWidth, sourceHeight, cursor.u, cursor.v)
    }

    fun setArea(left: Float, top: Float, right: Float, bottom: Float) =
        viewport.setArea(left, top, right, bottom, cursor.u, cursor.v)

    /** Desde dónde tapa el teclado; [Float.MAX_VALUE] si no hay. */
    fun setFloor(y: Float) = viewport.setFloor(y, cursor.u, cursor.v)

    /** Tras atender todos los toques de una tanda, llamar a [flush]. */
    fun perform(action: GestureAction) {
        when (action) {
            is GestureAction.MoveBy -> move(
                cursor.u + action.dx * density / viewport.width,
                cursor.v + action.dy * density / viewport.height,
            )
            is GestureAction.MoveTo -> aim(action.x * density, action.y * density)
            is GestureAction.Click -> if (aimed) click(action.button)
            GestureAction.DragStart -> if (aimed) startDrag()
            GestureAction.DragEnd -> if (dragging) {
                dragging = false
                releaseButton(MouseButton.LEFT)
            }
            is GestureAction.Scroll -> if (aimed) scroll(action.dx, action.dy)
            GestureAction.ScrollEnd -> if (scrolling) {
                scrolling = false
                input.end()
            }
            is GestureAction.Zoom -> zoom(action)
            GestureAction.ToggleKeyboard -> effects.toggleKeyboard()
            GestureAction.Buzz -> effects.buzz()
        }
    }

    /** Envía la última posición, si cambió. Solo importa esa. */
    fun flush() {
        if (!pending) return
        pending = false
        if (wireX == sentX && wireY == sentY) return
        tally()
        input.move(sentX, sentY)
    }

    /** La posición actual sale ahora hacia el PC. */
    private fun tally() {
        pending = false
        sentX = wireX
        sentY = wireY
        if (input.open) cursor.sent()
    }

    private fun move(u: Float, v: Float) {
        val fromU = cursor.u
        val fromV = cursor.v
        place(u, v)
        viewport.follow(fromU, fromV, cursor.u, cursor.v)
    }

    private fun place(u: Float, v: Float) {
        cursor.moveTo(u, v)
        pending = true
    }

    private fun aim(px: Float, py: Float) {
        val slack = EDGE_SLACK * density
        aimed = dragging ||
            px >= viewport.left - slack && px <= viewport.left + viewport.width + slack &&
            py >= viewport.top - slack && py <= viewport.top + viewport.height + slack
        when {
            dragging -> move(viewport.u(px), viewport.v(py))
            // Sin arrastrar, la vista no se mueve: el segundo toque caería en otro sitio.
            aimed -> place(viewport.u(px), viewport.v(py))
        }
    }

    private fun click(button: MouseButton) {
        pressButton(button)
        releaseButton(button)
        effects.clicked()
    }

    private fun pressButton(button: MouseButton, y: Int = wireY) {
        tally()
        input.press(button, sentX, y)
        if (button != MouseButton.LEFT) return
        clickAt = now()
        clickX = sentX
        clickY = sentY
    }

    private fun releaseButton(button: MouseButton) {
        flush()
        input.release(button, sentX, sentY)
    }

    /**
     * Un toque seguido de otro sostenido son, para Windows, un clic y otra pulsación en el mismo
     * punto: un doble clic, que sobre un título maximiza la ventana en vez de moverla. Pulsar unos
     * píxeles más allá lo evita, y en vertical no estropea dónde empieza una selección de texto.
     */
    private fun startDrag() {
        dragging = true
        val soon = now() - clickAt < DOUBLE_CLICK_MS
        val near = abs(wireX - clickX) < pixelX(AWAY) && abs(wireY - clickY) < pixelY(AWAY)
        if (soon && near) {
            val away = pixelY(AWAY).roundToInt()
            pressButton(MouseButton.LEFT, if (wireY > FULL / 2) wireY - away else wireY + away)
            tally()
            input.move(sentX, sentY)
        } else {
            pressButton(MouseButton.LEFT)
        }
        effects.clicked()
    }

    private fun scroll(dx: Float, dy: Float) {
        if (!scrolling) {
            scrolling = true
            flush()
            input.begin()
        }
        // Lo que se ve sigue al dedo: tantos píxeles del PC como recorre sobre la imagen.
        val units = density / viewport.scale * WHEEL_PER_PIXEL
        val sign = if (naturalScroll || mode == PointerMode.DIRECT) 1 else -1
        input.wheel(-dx * units * sign, dy * units * sign)
    }

    private fun zoom(action: GestureAction.Zoom) {
        viewport.zoomBy(action.factor, action.x * density, action.y * density, action.dx * density, action.dy * density)
        if (mode == PointerMode.DIRECT) return
        // El cursor no se queda fuera de la vista: se pulsaría algo que no se ve.
        val u = viewport.visibleU(cursor.u)
        val v = viewport.visibleV(cursor.v)
        if (u != cursor.u || v != cursor.v) place(u, v)
    }

    // --- Ratón físico conectado al celular. Posiciones en píxeles de la vista. ---

    fun hover(px: Float, py: Float) {
        viewport.magnify(px, py)
        place(viewport.u(px), viewport.v(py))
    }

    fun mouseButton(button: MouseButton, down: Boolean) {
        if (down) {
            pressButton(button)
            effects.clicked()
        } else {
            releaseButton(button)
        }
    }

    /** En muescas: positivo hacia arriba y hacia la derecha. */
    fun mouseWheel(horizontal: Float, vertical: Float) {
        flush()
        input.begin()
        input.wheel(horizontal * NOTCH, vertical * NOTCH)
        input.end()
    }

    // --- Lo que cuenta el PC ---

    fun cursorReported(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int) {
        val moved = cursor.report(x / FULL, y / FULL, visible, shape, echo, 1f / (sourceWidth - 1), 1f / (sourceHeight - 1))
        if (moved && mode == PointerMode.TRACKPAD) viewport.reveal(cursor.u, cursor.v)
    }

    /** Lo que hubiera a medias ya no sigue: el PC soltó el botón. */
    fun rest() {
        dragging = false
        scrolling = false
        pending = false
        clickAt = 0
    }

    private fun pixelX(pixels: Float) = pixels * FULL / (sourceWidth - 1)
    private fun pixelY(pixels: Float) = pixels * FULL / (sourceHeight - 1)

    private companion object {
        const val FULL = 65535f
        const val NOTCH = 120f

        /** Una muesca mueve unos 100 píxeles en un navegador, y la mitad en otros programas. */
        const val WHEEL_PER_PIXEL = 1.5f

        /** Cerca del borde de la imagen vale como el borde. En dp. */
        const val EDGE_SLACK = 24f

        /** Windows admite hasta 900 ms entre clics, y 2 píxeles de diferencia. */
        const val DOUBLE_CLICK_MS = 1000L
        const val AWAY = 5f
    }
}
