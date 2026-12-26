package dev.mirror.app.ui

import android.annotation.SuppressLint
import android.app.Application
import android.graphics.drawable.AdaptiveIconDrawable
import android.graphics.drawable.Drawable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toDrawable
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureRoboImage
import dev.mirror.app.R
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.Aviso
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.Espera
import dev.mirror.app.ui.componentes.Fila
import dev.mirror.app.ui.componentes.FilaInterruptor
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.componentes.Selector
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.MirrorTema
import dev.mirror.app.ui.theme.hueco
import dev.mirror.app.ui.theme.pared
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Las piezas sueltas, a tamaño real, para juzgar el material. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [31], qualifiers = "es-w411dp-h914dp-420dpi")
class Piezas {
    @get:Rule val rule = createComposeRule()

    @OptIn(ExperimentalRoborazziApi::class)
    private fun foto(nombre: String, contenido: @Composable () -> Unit) {
        rule.mainClock.autoAdvance = false
        rule.setContent { MirrorTema { Box(Modifier.fillMaxSize().pared()) { contenido() } } }
        rule.mainClock.advanceTimeBy(2500)
        rule.onAllNodes(isRoot())[0].captureRoboImage("${System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }}/$nombre.png")
    }

    @Test fun lamina() = foto("90-piezas") { Lamina() }
    @Test @Config(qualifiers = "es-w411dp-h914dp-night-420dpi")
    fun lamina_oscura() = foto("90b-piezas-oscuras") { Lamina() }

    @Composable
    private fun Lamina() = Column(Modifier.padding(horizontal = 24.dp, vertical = 20.dp), Arrangement.spacedBy(14.dp)) {
        BotonPrincipal("Entrar", {}, Modifier.fillMaxWidth())
        BotonPrincipal("Despertar", {}, Modifier.fillMaxWidth(), Mirror.colores.celular)
        Espera("Despertando, 22 s", 0.42f, Modifier.fillMaxWidth())
        Espera("Reiniciando", null, Modifier.fillMaxWidth())
        Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
            for (icono in listOf(R.drawable.arcilla_bloquear, R.drawable.arcilla_reiniciar, R.drawable.arcilla_apagar)) IconoArcilla(icono, lado = 68.dp)
            Box(Modifier.size(50.dp).hueco(RoundedCornerShape(22.dp)))
        }
        Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
            IconoArcilla(R.drawable.arcilla_teclado, lado = 48.dp)
            IconoArcilla(R.drawable.arcilla_girar, lado = 48.dp)
            IconoArcilla(R.drawable.arcilla_ajustes, lado = 40.dp)
            IconoArcilla(R.drawable.arcilla_ok, lado = 28.dp)
            BotonPrincipal("Apagar", {}, color = Mirror.colores.error)
        }
        FilaInterruptor("Sonido del PC", true, {})
        FilaInterruptor("Desplazamiento natural", false, {}, detalle = "El contenido sigue a tus dedos.")
        Fila("Imagen", detalle = "Se adapta a tu red.", debajo = {
            Selector(listOf(1 to "Automática", 2 to "Fluida", 3 to "Nítida"), 2, {})
        })
        Aviso(R.drawable.celular_preocupado, "Para manejar este celular desde el PC, activa Slipcast en Accesibilidad.", alPulsar = {})
        Accion("Cancelar", {})
    }

    /** El icono con los recortes que ponen los lanzadores, y el de un solo color de los temas. */
    @SuppressLint("NewApi") // Lint no sabe que aquí se simula Android 16.
    @Test @Config(sdk = [36]) fun icono() = foto("92-icono") {
        // Uno nuevo para cada sitio: el tinte se queda en él.
        fun leido() = RuntimeEnvironment.getApplication().getDrawable(R.mipmap.ic_launcher) as AdaptiveIconDrawable
        Column(Modifier.fillMaxSize().padding(24.dp), Arrangement.spacedBy(24.dp)) {
            for (lado in listOf(108.dp, 48.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                    for (forma in listOf(CircleShape, RoundedCornerShape(30), RoundedCornerShape(16))) Capas(lado, forma, leido().background, leido().foreground)
                }
                for ((fondo, trazo) in listOf(0xFFD8E2FF to 0xFF2B4678, 0xFF2B4678 to 0xFFD8E2FF)) {
                    Capas(lado, CircleShape, fondo.toInt().toDrawable(), leido().monochrome!!.mutate().apply { setTint(trazo.toInt()) })
                }
            }
        }
    }

    /** Las capas miden la mitad más de lo que se ve. */
    @Composable
    private fun Capas(lado: Dp, forma: Shape, vararg capas: Drawable) = Box(
        Modifier.size(lado).clip(forma).drawBehind {
            val sobra = (size.width * 0.25f).toInt()
            for (capa in capas) {
                capa.setBounds(-sobra, -sobra, size.width.toInt() + sobra, size.height.toInt() + sobra)
                capa.draw(drawContext.canvas.nativeCanvas)
            }
        },
    )
}
