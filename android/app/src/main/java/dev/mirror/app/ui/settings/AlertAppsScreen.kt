package dev.mirror.app.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.clearOfNavigation
import dev.mirror.app.ui.componentes.FilaInterruptor
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import java.text.Collator

/**
 * Qué apps avisan en el PC. Solo las que ya lo hicieron: Android no deja ver cuáles están instaladas. [apps]: cómo se llama
 * cada una, por su identificador. [onChange]: dejar o no que esa avise.
 */
@Composable
fun AlertAppsScreen(apps: Map<String, String>, muted: Set<String>, onChange: (String, Boolean) -> Unit, onBack: () -> Unit, modifier: Modifier = Modifier) {
    val sorted = remember(apps) { sortedByName(apps) }
    val width = Modifier.widthIn(max = 560.dp).fillMaxWidth()
    Screen(stringResource(R.string.notificaciones_apps), onBack, modifier) {
        LazyColumn(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            item {
                Text(
                    stringResource(R.string.notificaciones_apps_texto), width.padding(top = Tokens.Espacio.e2, bottom = Tokens.Espacio.e3),
                    Mirror.colores.tintaSuave, style = Mirror.cuerpo,
                )
            }
            items(sorted, { it.id }) { app -> FilaInterruptor(app.name, app.id !in muted, { onChange(app.id, it) }, width, app.id.takeIf { app.repeated }) }
            item { Spacer(Modifier.clearOfNavigation().padding(bottom = Tokens.Espacio.e4)) }
        }
    }
}

/** [repeated]: hay otra que se llama igual, como los «Mensajes» de dos fabricantes, y hace falta algo más para distinguirlas. */
internal data class AlertApp(val id: String, val name: String, val repeated: Boolean)

/** Por nombre, y no por lo último que avisó ni con las apagadas aparte: así ninguna cambia de sitio bajo el dedo. */
internal fun sortedByName(apps: Map<String, String>): List<AlertApp> {
    val names = apps.values.groupingBy { it }.eachCount()
    return apps.map { (id, name) -> AlertApp(id, name, names.getValue(name) > 1) }
        .sortedWith(compareBy<AlertApp, String>(Collator.getInstance()) { it.name }.thenBy { it.id })
}
