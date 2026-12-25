package dev.mirror.app.session.gestures

import dev.mirror.app.core.MouseButton

/** Lo que quieren decir los dedos. Las distancias van en dp de pantalla. */
sealed interface GestureAction {
    /** Panel táctil: desplaza el cursor; ya trae la aceleración. */
    data class MoveBy(val dx: Float, val dy: Float) : GestureAction

    /** Toque directo: lleva el cursor a ese punto de la vista. */
    data class MoveTo(val x: Float, val y: Float) : GestureAction
    data class Click(val button: MouseButton) : GestureAction

    /** Aprieta el botón izquierdo y lo deja así hasta [DragEnd]. */
    data object DragStart : GestureAction
    data object DragEnd : GestureAction

    /** Recorrido de los dedos: positivo hacia la derecha y hacia abajo. */
    data class Scroll(val dx: Float, val dy: Float) : GestureAction

    /** Se acabó el desplazamiento, incluida la inercia. */
    data object ScrollEnd : GestureAction

    /** Amplía la vista por [factor] alrededor de un punto y la mueve [dx], [dy]. */
    data class Zoom(val factor: Float, val x: Float, val y: Float, val dx: Float, val dy: Float) : GestureAction
    data object ToggleKeyboard : GestureAction

    /** El gesto pasó a significar otra cosa sin que se vea en pantalla: que se sienta. */
    data object Buzz : GestureAction
}
