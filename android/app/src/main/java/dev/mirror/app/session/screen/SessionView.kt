package dev.mirror.app.session.screen

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Choreographer
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.CursorListener
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.session.PcInput
import dev.mirror.app.session.gestures.GestureEngine
import dev.mirror.app.session.typing.PcKeyboard
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * La pantalla del PC, con lo que se hace sobre ella: dedos, ratón y teclado. El núcleo pinta
 * directamente en [video]; ampliar y mover la vista solo cambia dónde se coloca esa superficie, y así
 * llega también desde la pantalla de arcilla al entrar: ver [entrance].
 */
@SuppressLint("ViewConstructor")
class SessionView(
    context: Context,
    private val core: MirrorCore,
    peer: () -> String?,
) : ViewGroup(context), ScreenControl.Effects {
    private val density = resources.displayMetrics.density
    private val main = Handler(Looper.getMainLooper())

    private val pressed = Alarm { input.tick() }
    val input: PcInput = PcInput(core, peer, SystemClock::uptimeMillis, pressed::at)
    val keyboard = PcKeyboard(this, input)
    private val control = ScreenControl(input, density, SystemClock::uptimeMillis, this)
    private val longPress = max(ViewConfiguration.getLongPressTimeout(), 500).toLong()
    private val gestures = GestureEngine(longPress) { control.perform(it) }
    private val waiting = Alarm {
        gestures.advance(SystemClock.uptimeMillis())
        settle()
    }

    private val video = SurfaceView(context)
    private val cursor = CursorView(context)

    /** Lo que ocupa la imagen sin ampliar; el resto lo hace la escala de la vista. */
    private var fitWidth = 0
    private var fitHeight = 0
    private val safe = Rect()

    /** Con false no se atiende nada: no hay imagen o el PC no escucha. */
    var active = false
        set(value) {
            if (field == value) return
            field = value
            // Antes de cerrar la entrada: si solo falló la imagen, el PC no soltaría el botón de un arrastre.
            if (!value) releaseAll()
            input.open = value
            // Lo tecleado durante un corte no llegó: el teclado no debe contar con ello.
            if (value) keyboard.forget()
            render()
        }
    private var haptics = true

    val entrance = Entrance()

    /** Hay una imagen que enseñar, aunque sea vieja. */
    var picture = false
        set(value) {
            if (field == value) return
            field = value
            entrance.picture(value)
            settle()
        }

    /** Tres dedos o el menú. */
    var onToggleKeyboard: () -> Unit = {}

    init {
        entrance.onMove = ::render
        addView(video)
        addView(cursor)
        isFocusable = true
        isFocusableInTouchMode = true
        defaultFocusHighlightEnabled = false
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        // El puntero de Android sobraría: ya se ve el del PC en el mismo sitio.
        pointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
        video.pivotX = 0f
        video.pivotY = 0f
        video.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                val fastest = display?.supportedModes?.maxOfOrNull { it.refreshRate } ?: 60f
                // La pantalla, a tope aunque el video vaya a menos: es la que mueve el cursor.
                holder.surface.setFrameRate(fastest, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
                painting = holder
                core.setVideoSurface(holder.surface)
            }

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

            // Al volver de aquí la superficie deja de existir: el núcleo tiene que haberla soltado. Si
            // otra sesión ya puso la suya, la soltó entonces, y quitarla dejaría esa sesión a oscuras.
            override fun surfaceDestroyed(holder: SurfaceHolder) {
                if (painting !== holder) return
                painting = null
                core.setVideoSurface(null)
            }
        })
    }

    // --- Lo que cambia desde fuera ---

    fun apply(settings: AppSettings) {
        gestures.mode = settings.pointerMode
        gestures.speed = settings.pointerSpeed
        control.mode = settings.pointerMode
        control.naturalScroll = settings.naturalScroll
        haptics = settings.haptics
    }

    fun setStream(info: StreamInfo) {
        control.setStream(info)
        // Con un tamaño fijo, girar el celular no cambia la superficie ni molesta al decodificador.
        video.holder.setFixedSize(info.width, info.height)
        if (isLaidOut && fit()) requestLayout()
        render()
    }

    /** Zona sin muesca ni barras, como márgenes. */
    fun setSafeArea(left: Int, top: Int, right: Int, bottom: Int) {
        if (safe.left == left && safe.top == top && safe.right == right && safe.bottom == bottom) return
        safe.set(left, top, right, bottom)
        requestLayout()
    }

    /** Desde qué altura tapan el teclado y su barra; null si no hay nada. */
    fun setCovered(from: Int?) {
        control.setFloor(from?.toFloat() ?: Float.MAX_VALUE)
        settle()
    }

    /** Suelta todo lo pulsado, también en el PC. */
    fun releaseAll() {
        input.releaseAll()
        rest()
    }

    /** El núcleo dejó de contar las posiciones enviadas: la próxima vez empezará de cero. */
    fun restart() = control.cursor.restart()

    private fun rest() {
        gestures.cancel()
        control.rest()
        keyboard.forget()
        waiting.off()
        pressed.off()
    }

    // --- Colocación ---

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        val height = MeasureSpec.getSize(heightMeasureSpec)
        setMeasuredDimension(width, height)
        control.setArea(
            safe.left.toFloat(), safe.top.toFloat(), (width - safe.right).toFloat(), (height - safe.bottom).toFloat(),
        )
        fit()
        video.measure(exactly(fitWidth), exactly(fitHeight))
        cursor.measure(exactly(CursorView.SIDE), exactly(CursorView.SIDE))
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        video.layout(0, 0, fitWidth, fitHeight)
        cursor.layout(0, 0, CursorView.SIDE, CursorView.SIDE)
        render()
    }

    override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
        entrance.cut()
        // Sin esto, deslizar desde un lado para llevar el cursor sería el gesto de volver atrás.
        systemGestureExclusionRects = listOf(Rect(0, 0, width, height))
    }

    private fun exactly(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY)

    /** Devuelve si cambió. */
    private fun fit(): Boolean {
        val width = control.viewport.fitWidth.roundToInt().coerceAtLeast(1)
        val height = control.viewport.fitHeight.roundToInt().coerceAtLeast(1)
        if (width == fitWidth && height == fitHeight) return false
        fitWidth = width
        fitHeight = height
        return true
    }

    private fun render() {
        // El núcleo puede hablar del cursor antes de que la ventana tenga tamaño.
        if (fitWidth == 0) return
        val view = control.viewport
        entrance.place(view.left, view.top, view.width, view.height)
        val seen = entrance.video
        video.scaleX = seen.width / fitWidth
        video.scaleY = seen.height / fitHeight
        video.translationX = seen.left
        video.translationY = seen.top
        val pointer = control.cursor
        if (active && pointer.visible) {
            cursor.show(
                seen.left + pointer.drawU * seen.width, seen.top + pointer.drawV * seen.height,
                view.scale * seen.width / view.width, pointer.shape,
            )
        } else {
            cursor.hide()
        }
    }

    // --- Tiempo ---

    private val choreographer = Choreographer.getInstance()
    private var framePending = false
    private var lastFrameMs = 0L
    private val onFrame = Choreographer.FrameCallback { nanos ->
        framePending = false
        val now = nanos / 1_000_000
        val dt = if (lastFrameMs == 0L) 8f else (now - lastFrameMs).coerceIn(1, 64).toFloat()
        lastFrameMs = now
        gestures.advance(now)
        control.cursor.step(dt)
        control.viewport.step(dt)
        entrance.step(nanos)
        settle()
        if (!framePending) lastFrameMs = 0
    }

    /** Tras cualquier cambio: envía la posición, coloca todo y prepara lo que falte. */
    private fun settle() {
        control.flush()
        render()
        waiting.at(gestures.wakeAt)
        val moving = gestures.coasting || control.cursor.easing || control.viewport.gliding || entrance.moving
        if (moving && !framePending) {
            framePending = true
            choreographer.postFrameCallback(onFrame)
        }
    }

    /** Un aviso a una hora concreta; pedir otro sustituye al anterior. */
    private inner class Alarm(private val action: () -> Unit) {
        private var due = GestureEngine.NEVER
        private val ring = Runnable {
            due = GestureEngine.NEVER
            action()
        }

        fun at(time: Long) {
            if (time == due) return
            off()
            due = time
            if (time != GestureEngine.NEVER) main.postAtTime(ring, time)
        }

        fun off() {
            main.removeCallbacks(ring)
            due = GestureEngine.NEVER
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        // Cada muestra del ratón llega al momento, sin esperar al siguiente cuadro.
        requestUnbufferedDispatch(InputDevice.SOURCE_CLASS_POINTER)
    }

    override fun onDetachedFromWindow() {
        choreographer.removeFrameCallback(onFrame)
        framePending = false
        waiting.off()
        pressed.off()
        super.onDetachedFromWindow()
    }

    // --- Dedos ---

    // Todo toque es para el PC; los controles de la app van en otra vista, encima.
    override fun onInterceptTouchEvent(event: MotionEvent) = true

    /**
     * Lo que hay que sumar a un toque que empezó con la imagen aún de camino para que caiga en lo que se veía
     * bajo el dedo. No cambia hasta el siguiente: un dedo quieto no debe parecer que se mueve.
     */
    private var shiftX = 0f
    private var shiftY = 0f

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.isFromSource(InputDevice.SOURCE_MOUSE)) return onMouse(event)
        if (!active) return true
        val index = event.actionIndex
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                requestUnbufferedDispatch(event)
                shiftX = entrance.settledX(event.x) - event.x
                shiftY = entrance.settledY(event.y) - event.y
                // Quedaron dedos de un gesto cuyo final no llegó.
                if (gestures.touched) gestures.cancel()
                press(event, index)
            }
            MotionEvent.ACTION_POINTER_DOWN -> press(event, index)
            MotionEvent.ACTION_MOVE -> {
                // Si se juntaron varias muestras, cuentan para medir la velocidad.
                for (h in 0 until event.historySize) {
                    for (p in 0 until event.pointerCount) {
                        gestures.place(event.getPointerId(p), toX(event.getHistoricalX(p, h)), toY(event.getHistoricalY(p, h)))
                    }
                    gestures.moved(event.getHistoricalEventTime(h))
                }
                for (p in 0 until event.pointerCount) {
                    gestures.place(event.getPointerId(p), toX(event.getX(p)), toY(event.getY(p)))
                }
                gestures.moved(event.eventTime)
            }
            MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP -> gestures.up(event.getPointerId(index), event.eventTime)
            // Android se quedó con el gesto, por ejemplo para una captura de pantalla.
            MotionEvent.ACTION_CANCEL -> gestures.cancel()
        }
        settle()
        return true
    }

    private fun press(event: MotionEvent, index: Int) =
        gestures.down(event.getPointerId(index), toX(event.getX(index)), toY(event.getY(index)), event.eventTime)

    private fun toX(x: Float) = (x + shiftX) / density
    private fun toY(y: Float) = (y + shiftY) / density

    override fun buzz() {
        if (haptics) performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    override fun toggleKeyboard() = onToggleKeyboard()
    override fun clicked() = keyboard.forget()

    // --- Ratón físico ---

    override fun onGenericMotionEvent(event: MotionEvent) =
        if (event.isFromSource(InputDevice.SOURCE_MOUSE)) onMouse(event) else super.onGenericMotionEvent(event)

    private fun onMouse(event: MotionEvent): Boolean {
        if (!active) return true
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE, MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE ->
                control.hover(entrance.settledX(event.x), entrance.settledY(event.y))
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                val button = when (event.actionButton) {
                    MotionEvent.BUTTON_PRIMARY -> MouseButton.LEFT
                    MotionEvent.BUTTON_SECONDARY -> MouseButton.RIGHT
                    MotionEvent.BUTTON_TERTIARY -> MouseButton.MIDDLE
                    MotionEvent.BUTTON_BACK -> MouseButton.BACK
                    MotionEvent.BUTTON_FORWARD -> MouseButton.FORWARD
                    else -> return true
                }
                control.hover(entrance.settledX(event.x), entrance.settledY(event.y))
                control.mouseButton(button, event.actionMasked == MotionEvent.ACTION_BUTTON_PRESS)
            }
            MotionEvent.ACTION_SCROLL -> control.mouseWheel(
                event.getAxisValue(MotionEvent.AXIS_HSCROLL), event.getAxisValue(MotionEvent.AXIS_VSCROLL),
            )
            MotionEvent.ACTION_CANCEL -> releaseAll()
        }
        settle()
        return true
    }

    // --- Teclado ---

    override fun onCheckIsTextEditor() = keyboard.open
    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? = keyboard.connect(outAttrs)

    /** Antes que el teclado en pantalla, que convertiría las teclas en texto. */
    override fun dispatchKeyEventPreIme(event: KeyEvent) =
        active && keyboard.physicalKey(event) || super.dispatchKeyEventPreIme(event)

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        // Las teclas que se suelten en otra ventana no llegarán aquí.
        if (!hasWindowFocus && active) releaseAll()
    }

    private companion object {
        /** La superficie en la que pinta el núcleo, que es de todo el proceso. */
        var painting: SurfaceHolder? = null
    }

    // --- Cursor del PC ---

    private class Report(val x: Int, val y: Int, val visible: Boolean, val shape: Int, val echo: Int)

    /** Los avisos llegan en un hilo del núcleo, a veces más de cien por segundo: solo importa el último. */
    val cursorListener = object : CursorListener {
        private val latest = AtomicReference<Report?>()
        private val deliver = Runnable {
            val report = latest.getAndSet(null) ?: return@Runnable
            control.cursorReported(report.x, report.y, report.visible, report.shape, report.echo)
            settle()
        }

        override fun onCursor(x: Int, y: Int, visible: Boolean, shape: Int, echo: Int) {
            if (latest.getAndSet(Report(x, y, visible, shape, echo)) == null) main.post(deliver)
        }

        override fun onCursorShape(id: Int, width: Int, height: Int, hotX: Int, hotY: Int, rgba: ByteArray) {
            val image = CursorView.decode(width, height, hotX, hotY, rgba) ?: return
            main.post { cursor.add(id, image) }
        }
    }
}
