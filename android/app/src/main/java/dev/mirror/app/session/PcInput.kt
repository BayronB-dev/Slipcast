package dev.mirror.app.session

import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.RemoteInput
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/** Teclas que combinan con la siguiente. */
enum class ModifierKey(val code: Int) { CTRL(Keys.CTRL), ALT(Keys.ALT), SHIFT(Keys.SHIFT), WIN(Keys.WIN) }

/** [ONCE] vale para lo siguiente que se pulse; [LOCKED], hasta que se quite. */
enum class Latch { ONCE, LOCKED }

/**
 * Todo lo que se pulsa en el PC sale por aquí. Recuerda lo que sigue pulsado para avisar de que
 * lo está, porque el PC suelta lo que deja de confirmarse, y para soltarlo pase lo que pase.
 *
 * [wakeAt] pide una llamada a [tick] en ese momento del reloj [now].
 */
class PcInput(
    private val core: MirrorCore,
    private val peer: () -> String?,
    private val now: () -> Long,
    private val wakeAt: (Long) -> Unit,
) {
    /**
     * Sin conexión no se acepta nada: el PC ya soltó todo, y lo que se pulse mientras tanto no
     * debe ejecutarse al volver.
     */
    var open = false
        set(value) {
            field = value
            if (!value) forget()
        }

    private val held = LinkedHashSet<Int>()
    private var refreshAt = 0L

    private val latches = MutableStateFlow(emptyMap<ModifierKey, Latch>())
    val modifiers: StateFlow<Map<ModifierKey, Latch>> get() = latches

    /** Lo próximo que se pulse será un atajo. */
    val combining get() = latches.value.keys.any { it != ModifierKey.SHIFT }

    /** Los de un solo uso que ya están pulsados por la acción en curso. */
    private val engaged = LinkedHashSet<ModifierKey>()

    /** Se usó una tecla con el modificador puesto. */
    private var combined = false
    private var wheelX = 0f
    private var wheelY = 0f

    // --- Teclas ---

    /** Pulsa sin contar con los modificadores de la barra: para teclados físicos. */
    fun press(code: Int) {
        if (!open || !held.add(code)) return
        if (ModifierKey.entries.none { it.code == code }) combined = true
        core.key(code, true)
        if (held.size == 1) {
            refreshAt = now() + REFRESH_MS
            wakeAt(refreshAt)
        }
    }

    fun release(code: Int) {
        if (held.remove(code)) core.key(code, false)
    }

    /** Una tecla de la barra; sigue pulsada hasta [keyUp]. */
    fun keyDown(code: Int) {
        begin()
        press(code)
    }

    fun keyUp(code: Int) {
        release(code)
        end()
    }

    fun tap(code: Int) {
        keyDown(code)
        keyUp(code)
    }

    /** Todas a la vez, en ese orden: por ejemplo Ctrl, Mayús y Esc. */
    fun chord(vararg codes: Int) {
        val pressed = codes.filter { it !in held }
        pressed.forEach(::press)
        pressed.reversed().forEach(::release)
        dropOnce()
    }

    /** Escribe. Con Ctrl, Alt o Win puestos, una letra es un atajo y el PC la recibe como tecla. */
    fun type(text: String) {
        if (!open || text.isEmpty()) return
        // Mayús+Intro salta de línea sin enviar el mensaje: tiene que llegar como tecla.
        if (text == "\n" && latches.value.isNotEmpty()) return tap(Keys.ENTER)
        val shortcut = combining && text.codePointCount(0, text.length) == 1
        if (shortcut) begin()
        core.text(if (ModifierKey.SHIFT in latches.value && !shortcut) text.uppercase() else text)
        combined = true
        if (shortcut) end() else dropOnce()
    }

    // --- Modificadores de la barra ---

    /** Un toque lo pone para lo siguiente, otro lo fija y el tercero lo quita. */
    fun latch(modifier: ModifierKey) {
        if (!open) return
        when (latches.value[modifier]) {
            null -> latches.value += modifier to Latch.ONCE
            Latch.ONCE -> {
                latches.value += modifier to Latch.LOCKED
                combined = false
                press(modifier.code)
            }
            Latch.LOCKED -> {
                latches.value -= modifier
                lift(modifier)
            }
        }
    }

    /** Antes de una tecla, un clic o un desplazamiento: pulsa los modificadores de un solo uso. */
    fun begin() {
        if (!open) return
        for ((modifier, latch) in latches.value) {
            if (latch == Latch.ONCE && engaged.add(modifier)) {
                combined = false
                press(modifier.code)
            }
        }
    }

    fun end() {
        val used = engaged.toList()
        engaged.clear()
        used.reversed().forEach(::lift)
        latches.value -= used
    }

    private fun lift(modifier: ModifierKey) {
        val alone = modifier == ModifierKey.WIN || modifier == ModifierKey.ALT
        // Soltar Win sin haber pulsado otra tecla abre el menú Inicio; Alt, el de la ventana.
        // Un Ctrl por medio lo evita.
        if (alone && !combined && modifier.code in held && Keys.CTRL !in held) {
            core.key(Keys.CTRL, true)
            core.key(Keys.CTRL, false)
        }
        release(modifier.code)
    }

    private fun dropOnce() {
        latches.value = latches.value.filterValues { it == Latch.LOCKED }
    }

    // --- Ratón. Posiciones de 0 a 65535. ---

    fun move(x: Int, y: Int) {
        if (open) core.pointer(x, y)
    }

    fun press(button: MouseButton, x: Int, y: Int) {
        if (!open) return
        begin()
        // Un aviso de posición atrasado movería el cursor con el botón ya apretado: con este,
        // más nuevo, el PC lo descarta.
        core.pointer(x, y)
        core.button(button, true, x, y)
    }

    fun release(button: MouseButton, x: Int, y: Int) {
        if (!open) return
        core.button(button, false, x, y)
        end()
    }

    /** En 1/120 de muesca. Las fracciones se guardan para la siguiente vez. */
    fun wheel(dx: Float, dy: Float) {
        if (!open) return
        wheelX += dx
        wheelY += dy
        val x = wheelX.toInt().coerceIn(-MAX_WHEEL, MAX_WHEEL)
        val y = wheelY.toInt().coerceIn(-MAX_WHEEL, MAX_WHEEL)
        if (x == 0 && y == 0) return
        wheelX -= x
        wheelY -= y
        core.wheel(x, y)
    }

    // --- Soltar ---

    /** Suelta todo aquí y en el PC. */
    fun releaseAll() {
        if (open) peer()?.let { core.send(CoreCommand.Input(it, listOf(RemoteInput.ReleaseAll))) }
        forget()
    }

    private fun forget() {
        held.clear()
        engaged.clear()
        latches.value = emptyMap()
        wheelX = 0f
        wheelY = 0f
    }

    /** Repite que lo pulsado sigue pulsado. */
    fun tick() {
        if (held.isEmpty() || now() < refreshAt) return
        for (code in held) core.key(code, true)
        refreshAt = now() + REFRESH_MS
        wakeAt(refreshAt)
    }

    private companion object {
        /** El PC deja de repetir una tecla a los 400 ms sin noticias y la suelta a los 1,5 s. */
        const val REFRESH_MS = 150L
        const val MAX_WHEEL = 32_000
    }
}
