package dev.mirror.app.ui.settings

import android.content.Context
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.mirror.app.R
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.clearOfNavigation
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens

/** Lo escribe scripts/licencias.py al empaquetar. En desarrollo no está, y entonces no se ofrece. */
internal object Licenses {
    private const val FILE = "licencias.txt"

    fun exist(context: Context): Boolean = runCatching { context.assets.open(FILE).close() }.isSuccess

    /** Por párrafos: entero no cabría en una sola pieza de texto. */
    fun read(context: Context): List<String> = context.assets.open(FILE).bufferedReader().use { paragraphs(it.readText()) }

    internal fun paragraphs(text: String): List<String> = text.split(Regex("\\R\\h*\\R")).map { it.trim('\n', '\r') }.filter { it.isNotBlank() }
}

/** De quién es lo que Slipcast lleva dentro, y con qué condiciones. */
@Composable
fun LicensesScreen(text: List<String>, onBack: () -> Unit, modifier: Modifier = Modifier) = Screen(stringResource(R.string.licencias), onBack, modifier) {
    LazyColumn(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        items(text) { Text(it, Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(bottom = Tokens.Espacio.e4), Mirror.colores.tintaSuave, style = Mirror.nota) }
        item { Spacer(Modifier.clearOfNavigation()) }
    }
}
