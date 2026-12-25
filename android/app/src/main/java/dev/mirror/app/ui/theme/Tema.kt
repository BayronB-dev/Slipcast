package dev.mirror.app.ui.theme

import android.animation.ValueAnimator
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.LocalTextStyle
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.TextUnit
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.mirror.app.R

private val LocalPaleta = staticCompositionLocalOf { Tokens.claro }

/** Falso si el usuario quitó las animaciones en el sistema, y en lo que va sobre el video: nada se mueve por adorno. */
val LocalMovimiento = staticCompositionLocalOf { true }

@OptIn(ExperimentalTextApi::class)
private fun corte(peso: Int) = Font(
    R.font.mirror_redonda,
    weight = FontWeight(peso),
    variationSettings = FontVariation.Settings(FontVariation.weight(peso)),
)

private val Redonda = FontFamily(
    listOf(
        Tokens.Texto.CUERPO_PESO, Tokens.Texto.NOTA_PESO, 560,
        Tokens.Texto.SECCION_PESO, Tokens.Texto.BOTON_PESO, Tokens.Texto.TITULO_PESO,
    ).distinct().map(::corte),
)

private fun estilo(tamano: TextUnit, alto: TextUnit, peso: Int, renglones: LineBreak = LineBreak.Simple) =
    TextStyle(fontFamily = Redonda, fontSize = tamano, lineHeight = alto, fontWeight = FontWeight(peso), lineBreak = renglones)

object Mirror {
    val colores: Paleta
        @Composable @ReadOnlyComposable
        get() = LocalPaleta.current

    // Lo corto se reparte entre sus renglones: sin una palabra sola en el último.
    val titulo = estilo(Tokens.Texto.tituloTamano, Tokens.Texto.tituloAlto, Tokens.Texto.TITULO_PESO, LineBreak.Heading)
    val seccion = estilo(Tokens.Texto.seccionTamano, Tokens.Texto.seccionAlto, Tokens.Texto.SECCION_PESO, LineBreak.Heading)
    val boton = estilo(Tokens.Texto.botonTamano, Tokens.Texto.botonAlto, Tokens.Texto.BOTON_PESO, LineBreak.Heading)
    val cuerpo = estilo(Tokens.Texto.cuerpoTamano, Tokens.Texto.cuerpoAlto, Tokens.Texto.CUERPO_PESO)
    val accion = cuerpo.copy(fontWeight = FontWeight(560))
    val nota = estilo(Tokens.Texto.notaTamano, Tokens.Texto.notaAlto, Tokens.Texto.NOTA_PESO)
}

@Composable
fun MirrorTema(oscuro: Boolean = isSystemInDarkTheme(), contenido: @Composable () -> Unit) {
    val paleta = if (oscuro) Tokens.oscuro else Tokens.claro
    var movimiento by remember { mutableStateOf(ValueAnimator.areAnimatorsEnabled()) }
    LifecycleResumeEffect(Unit) {
        movimiento = ValueAnimator.areAnimatorsEnabled()
        onPauseOrDispose {}
    }
    CompositionLocalProvider(
        LocalPaleta provides paleta,
        LocalMovimiento provides movimiento,
        LocalContentColor provides paleta.tinta,
        LocalTextStyle provides Mirror.cuerpo,
        content = contenido,
    )
}
