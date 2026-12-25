package dev.mirror.app.session.screen

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.util.LruCache
import android.view.View
import androidx.core.graphics.drawable.toBitmap
import dev.mirror.app.R
import kotlin.math.max

/** Imagen de un cursor; ([hotX], [hotY]) es el píxel que señala. */
class CursorImage(val bitmap: Bitmap, val hotX: Int, val hotY: Int)

/**
 * El cursor del PC, dibujado aquí. Moverlo solo cambia la posición de esta vista: no obliga a
 * medir ni a redibujar nada.
 */
internal class CursorView(context: Context) : View(context) {
    private val density = resources.displayMetrics.density
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val images = LruCache<Int, CursorImage>(CACHED)

    /** Mientras no llega la forma de verdad. */
    private val arrow = CursorImage(checkNotNull(context.getDrawable(R.drawable.ic_sesion_cursor)).toBitmap(ARROW, ARROW), 0, 0)
    private var image = arrow
    private var shape = 0

    init {
        pivotX = 0f
        pivotY = 0f
        visibility = INVISIBLE
    }

    fun add(id: Int, image: CursorImage) {
        images.put(id, image)
        if (id == shape) use(image)
    }

    /** [scale]: píxeles de esta pantalla por cada uno del PC. */
    fun show(x: Float, y: Float, scale: Float, shape: Int) {
        if (shape != this.shape) {
            this.shape = shape
            // La posición puede llegar antes que la forma: mientras tanto sigue la anterior.
            images.get(shape)?.let(::use)
        }
        // Crece con la imagen, pero nunca tan pequeño que se pierda ni tan grande que tape.
        val side = max(image.bitmap.width, image.bitmap.height)
        val drawn = scale.coerceIn(SMALLEST * density / side, LARGEST * density / side)
        scaleX = drawn
        scaleY = drawn
        translationX = x - image.hotX * drawn
        translationY = y - image.hotY * drawn
        visibility = VISIBLE
    }

    fun hide() {
        visibility = INVISIBLE
    }

    private fun use(next: CursorImage) {
        if (next === image) return
        image = next
        invalidate()
    }

    override fun onDraw(canvas: Canvas) = canvas.drawBitmap(image.bitmap, 0f, 0f, paint)

    companion object {
        /** Lado máximo de una forma, en píxeles del PC. */
        const val SIDE = 128
        private const val ARROW = 64
        private const val CACHED = 96

        // En dp.
        private const val SMALLEST = 26f
        private const val LARGEST = 48f

        /** De RGBA sin premultiplicar. Null si las medidas no cuadran con los datos. */
        fun decode(width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray): CursorImage? {
            if (width !in 1..SIDE || height !in 1..SIDE || rgba.size < width * height * 4) return null
            val pixels = IntArray(width * height) { i ->
                fun part(n: Int) = rgba[i * 4 + n].toInt() and 0xFF
                (part(3) shl 24) or (part(0) shl 16) or (part(1) shl 8) or part(2)
            }
            return CursorImage(Bitmap.createBitmap(pixels, width, height, Bitmap.Config.ARGB_8888), hotX, hotY)
        }
    }
}
