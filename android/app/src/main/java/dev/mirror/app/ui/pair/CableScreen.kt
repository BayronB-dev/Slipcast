package dev.mirror.app.ui.pair

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.Steps
import dev.mirror.app.ui.clearOfNavigation
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens

/**
 * Cómo unirlos por el cable, que además concede los permisos permanentes. Lo que pase después se ve en [JoinScreen].
 * [onScan] en null: no hay cámara. [guide]: cómo se activa la depuración en esta marca, si no es como siempre; con ella,
 * [onSettings] lleva a donde se hace.
 */
@Composable
fun CableScreen(
    onBack: () -> Unit,
    onScan: (() -> Unit)?,
    modifier: Modifier = Modifier,
    guide: List<String> = emptyList(),
    onSettings: () -> Unit = {},
) {
    Screen(null, onBack, modifier) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.widthIn(max = 480.dp).clearOfNavigation()) {
                // La pieza no llena su imagen: así su borde queda alineado con el texto.
                IconoArcilla(R.drawable.arcilla_cable, Modifier.padding(bottom = Tokens.Espacio.e4).offset(x = (-30).dp), 112.dp)
                Text(stringResource(R.string.cable_titulo), Modifier.semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo)
                Text(
                    stringResource(R.string.cable_texto), Modifier.padding(top = Tokens.Espacio.e1, bottom = Tokens.Espacio.e5),
                    Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                )
                val debugging = guide.ifEmpty { listOf(stringResource(R.string.cable_paso_1), stringResource(R.string.cable_paso_2)) }
                Steps(debugging + stringResource(R.string.cable_paso_3) + stringResource(R.string.cable_paso_4))
                if (guide.isNotEmpty()) {
                    BotonPrincipal(stringResource(R.string.cable_ajustes), onSettings, Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4), Mirror.colores.celular)
                }
                if (onScan != null) Accion(
                    stringResource(R.string.cable_escanear), onScan,
                    Modifier.padding(vertical = Tokens.Espacio.e4).offset(x = -Tokens.Espacio.e3), pieza = R.drawable.arcilla_qr,
                )
            }
        }
    }
}
