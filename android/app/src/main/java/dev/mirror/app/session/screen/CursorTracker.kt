package dev.mirror.app.session.screen

import kotlin.math.abs
import kotlin.math.exp

/**
 * El cursor se mueve aquí en el mismo instante del toque, sin esperar al PC. Lo que cuenta el PC
 * solo lo corrige cuando ya incluye todo lo enviado: si no, sería una posición del pasado.
 *
 * Las posiciones van de 0 a 1 sobre la imagen.
 */
class CursorTracker(private val now: () -> Long) {
    var u = 0.5f
        private set
    var v = 0.5f
        private set

    /** Lo que falta por recorrer de la última corrección. */
    private var lagU = 0f
    private var lagV = 0f

    /** Dónde pintarlo. */
    val drawU get() = u + lagU
    val drawV get() = v + lagV

    /** Forma según el PC; 0 si aún no se sabe. */
    var shape = 0
        private set
    val visible get() = remoteVisible || guessed

    private var remoteVisible = false

    /** El PC lo tenía oculto y aquí ya se movió: se muestra sin esperar su respuesta. */
    private var guessed = false
    private var guessedAt = 0

    /** El PC lo mantiene oculto aunque se mueva, como en un juego. */
    private var hiddenOnPurpose = false

    /** Posiciones enviadas, y en qué número empezó a contar el PC. */
    private var sent = 0
    private var sentAt = 0L
    private var base = 0

    fun moveTo(u: Float, v: Float) {
        this.u = u.coerceIn(0f, 1f)
        this.v = v.coerceIn(0f, 1f)
        if (!visible && !hiddenOnPurpose) {
            guessed = true
            guessedAt = sent + 1
        }
    }

    /** Se entregó la posición actual al núcleo. */
    fun sent() {
        sent++
        sentAt = now()
    }

    /**
     * Aviso del PC. [echo] cuenta las posiciones que ya aplicó; [pixelU] y [pixelV] es lo que
     * mide uno de sus píxeles. Devuelve si la posición cambió.
     */
    fun report(u: Float, v: Float, visible: Boolean, shape: Int, echo: Int, pixelU: Float, pixelV: Float): Boolean {
        if (shape != 0) this.shape = shape
        // Tras un rato sin enviar nada no puede quedar nada en camino.
        val quiet = sent == 0 || now() - sentAt > QUIET_MS
        // Un cero no es una cuenta: el PC soltó la entrada y aún no aplicó ninguna posición nueva.
        val counted = echo != 0
        // Nunca puede haber aplicado más de lo enviado: así la cuenta se corrige sola si el núcleo
        // empezó otra.
        if (counted && (quiet || echo - base - sent > 0)) base = echo - sent
        remoteVisible = visible
        if (visible) {
            hiddenOnPurpose = false
            guessed = false
        } else if (guessed && counted && echo - base - guessedAt >= 0) {
            guessed = false
            hiddenOnPurpose = true
        }
        val current = if (counted) echo - base - sent >= 0 else quiet
        if (!current) return false
        // El PC redondea a píxeles: corregir eso borraría los movimientos finos.
        if (abs(u - this.u) <= pixelU * SAME_PIXELS && abs(v - this.v) <= pixelV * SAME_PIXELS) return false
        lagU += this.u - u
        lagV += this.v - v
        this.u = u
        this.v = v
        return true
    }

    /** Reparte la corrección en unos cuadros. Devuelve si queda algo. */
    fun step(dtMs: Float): Boolean {
        val rest = exp(-dtMs / EASE_MS)
        lagU *= rest
        lagV *= rest
        if (abs(lagU) < 0.0002f && abs(lagV) < 0.0002f) {
            lagU = 0f
            lagV = 0f
        }
        return easing
    }

    val easing get() = lagU != 0f || lagV != 0f

    /** El núcleo empieza a contar otra vez. */
    fun restart() {
        sent = 0
        base = 0
        guessed = false
        hiddenOnPurpose = false
    }

    private companion object {
        const val QUIET_MS = 1000L
        const val EASE_MS = 40f
        const val SAME_PIXELS = 1.5f
    }
}
