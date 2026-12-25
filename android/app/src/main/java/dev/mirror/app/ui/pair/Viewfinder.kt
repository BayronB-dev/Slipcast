package dev.mirror.app.ui.pair

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import dev.mirror.app.ui.escena.MOLDE_CELULAR
import dev.mirror.app.ui.escena.encuadrar
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.aclarar
import dev.mirror.app.ui.theme.arcilla

/**
 * El visor: la figura del celular vista de cerca, tan grande como quepa. [content] va en su pantalla, y
 * recibe su ancho. [away], de 0 a 1, lo lleva hasta donde está el celular en una escena de tamaño [scene]
 * que empiece donde él: de ahí viene y ahí vuelve.
 */
@Composable
internal fun Viewfinder(
    modifier: Modifier = Modifier,
    away: () -> Float = { 0f },
    scene: () -> IntSize = { IntSize.Zero },
    content: @Composable BoxScope.(Dp) -> Unit,
) {
    val color = Mirror.colores.celular
    val dark = color.aclarar(-0.07f, croma = 1.15f)
    BoxWithConstraints(modifier, Alignment.TopCenter) {
        // Lo que sobresale del cuerpo: el botón, las patas y su sombra.
        val room = maxHeight - 32.dp
        val width = minOf(maxWidth - 48.dp, room * 0.8f)
        val height = minOf(room, width * 1.6f)
        Box(
            Modifier.offset(y = (room - height) / 2).size(width, height).graphicsLayer {
                val far = away()
                if (far == 0f || scene().width == 0) return@graphicsLayer
                val phone = phoneIn(scene())
                scaleX = 1f + (phone.width / (size.width - 2 * BEZEL.toPx()) - 1f) * far
                scaleY = 1f + (phone.height / (size.height - 2 * BEZEL.toPx()) - 1f) * far
                translationX = (phone.center.x - constraints.maxWidth / 2f) * far
                translationY = (phone.center.y - room.toPx() / 2) * far
            },
        ) {
            for (side in listOf(-1, 1)) {
                val foot = Modifier.align(Alignment.BottomCenter).offset(width * 0.17f * side, 15.dp).size(width * 0.24f, 40.dp)
                Box(foot.arcilla(dark, Tokens.Volumen.ficha, RoundedCornerShape(12.dp)))
            }
            Box(Modifier.align(Alignment.TopEnd).offset(6.dp, height * 0.2f).size(16.dp, height * 0.15f).arcilla(dark, 3.dp, RoundedCornerShape(5.dp)))
            // Asoma un poco por debajo del marco: así no se ve una raya entre los dos.
            val screen = Modifier.matchParentSize().padding(BEZEL - 1.dp).clip(RoundedCornerShape(RADIUS - BEZEL + 1.dp))
            Box(screen.background(Mirror.colores.crema), Alignment.Center) { content(width - BEZEL * 2) }
            // A media escala y ampliado al doble: el contorno sale igual de nítido y sus sombras ocupan la cuarta parte.
            Box(
                Modifier.size(width / 2, height / 2).graphicsLayer {
                    scaleX = 2f
                    scaleY = 2f
                    transformOrigin = TransformOrigin(0f, 0f)
                }.arcilla(color, Tokens.Volumen.boton / 2, Ring(RADIUS / 2, BEZEL / 2)),
            )
            Box(Modifier.align(Alignment.TopCenter).offset(y = BEZEL + 12.dp).size(width * 0.2f, 13.dp).arcilla(color, 2.5.dp, CircleShape))
        }
    }
}

/** La pantalla del celular en una escena de ese tamaño. */
private fun phoneIn(scene: IntSize): Rect = encuadrar(scene.width.toFloat(), scene.height.toFloat()).run {
    val (width, height) = MOLDE_CELULAR.pantalla
    Rect(Offset(x + (sitio.celularX - width / 2) * u, y + (sitio.celularY - height / 2) * u), Size(width * u, height * u))
}

private val BEZEL = 18.dp
private val RADIUS = 46.dp

/** Lo que queda de un rectángulo redondo al vaciarlo por dentro. */
private data class Ring(val radius: Dp, val thickness: Dp) : Shape {
    override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density): Outline = with(density) {
        val (r, t) = radius.toPx() to thickness.toPx()
        Outline.Generic(
            Path().apply {
                fillType = PathFillType.EvenOdd
                addRoundRect(RoundRect(0f, 0f, size.width, size.height, CornerRadius(r)))
                addRoundRect(RoundRect(t, t, size.width - t, size.height - t, CornerRadius(r - t)))
            },
        )
    }
}
