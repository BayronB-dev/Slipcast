package dev.mirror.app.session

import android.view.KeyEvent

/** Teclas del PC: scancodes del juego 1, con 0xE0 en el byte alto las extendidas. */
object Keys {
    const val ESC = 0x01
    const val BACKSPACE = 0x0E
    const val TAB = 0x0F
    const val Y = 0x15
    const val ENTER = 0x1C
    const val CTRL = 0x1D
    const val A = 0x1E
    const val D = 0x20
    const val SHIFT = 0x2A
    const val Z = 0x2C
    const val X = 0x2D
    const val C = 0x2E
    const val V = 0x2F
    const val ALT = 0x38
    const val HOME = 0xE047
    const val UP = 0xE048
    const val PAGE_UP = 0xE049
    const val LEFT = 0xE04B
    const val RIGHT = 0xE04D
    const val END = 0xE04F
    const val DOWN = 0xE050
    const val PAGE_DOWN = 0xE051
    const val DELETE = 0xE053
    const val WIN = 0xE05B

    /** De F1 a F12. */
    val functions = List(12) { if (it < 10) 0x3B + it else 0x57 + it - 10 }

    /**
     * Código del PC para la posición de una tecla física. Android entrega la numeración de Linux,
     * que en el bloque principal coincide con la del PC. Así la letra la decide la distribución
     * de Windows, como si el teclado estuviera conectado al PC. Null si no hay equivalente.
     */
    fun fromLinux(scanCode: Int): Int? = when (scanCode) {
        // 84 no existe y 85 es de teclados japoneses.
        in 1..83, 86, 87, 88 -> scanCode
        else -> extended[scanCode]
    }

    private val extended = mapOf(
        89 to 0x73, // Ro, en teclados brasileños y japoneses
        92 to 0x79,
        93 to 0x70,
        94 to 0x7B,
        96 to 0xE01C, // Intro numérico
        97 to 0xE01D, // Ctrl derecho
        98 to 0xE035, // / numérico
        99 to 0xE037, // Impr Pant
        100 to 0xE038, // AltGr
        102 to HOME,
        103 to UP,
        104 to PAGE_UP,
        105 to LEFT,
        106 to RIGHT,
        107 to END,
        108 to DOWN,
        109 to PAGE_DOWN,
        110 to 0xE052, // Insert
        111 to DELETE,
        121 to 0x7E, // . de miles en teclados brasileños
        124 to 0x7D,
        125 to WIN,
        126 to 0xE05C,
        127 to 0xE05D, // Menú
        140 to 0xE021, // Calculadora
        155 to 0xE06C, // Correo
        158 to 0xE06A, // Atrás del navegador
        159 to 0xE069,
        163 to 0xE019, // Pista siguiente
        164 to 0xE022, // Reproducir o pausar
        165 to 0xE010, // Pista anterior
        166 to 0xE024, // Detener
        172 to 0xE032, // Página de inicio
        173 to 0xE067, // Actualizar
        217 to 0xE065, // Buscar
    )

    /** Teclas de edición que un teclado en pantalla puede enviar como tales. */
    fun fromSoftKeyboard(keyCode: Int): Int? = when (keyCode) {
        KeyEvent.KEYCODE_ESCAPE -> ESC
        KeyEvent.KEYCODE_TAB -> TAB
        KeyEvent.KEYCODE_DPAD_UP -> UP
        KeyEvent.KEYCODE_DPAD_DOWN -> DOWN
        KeyEvent.KEYCODE_DPAD_LEFT -> LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT -> RIGHT
        KeyEvent.KEYCODE_MOVE_HOME -> HOME
        KeyEvent.KEYCODE_MOVE_END -> END
        KeyEvent.KEYCODE_PAGE_UP -> PAGE_UP
        KeyEvent.KEYCODE_PAGE_DOWN -> PAGE_DOWN
        KeyEvent.KEYCODE_FORWARD_DEL -> DELETE
        in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> functions[keyCode - KeyEvent.KEYCODE_F1]
        else -> null
    }
}
