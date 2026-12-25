package dev.mirror.app.ui.settings

import android.app.Activity
import android.app.StatusBarManager
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.graphics.drawable.Icon
import android.os.Build
import androidx.activity.compose.LocalActivity
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.mirror.app.R
import dev.mirror.app.quick.QuickTile
import dev.mirror.app.quick.QuickWidget
import dev.mirror.app.quick.TileNote

/** Cómo está un acceso de fuera de la app: el botón de los ajustes rápidos o el widget. */
enum class QuickSpot {
    /** Android lo pone con un toque. */
    OFFERED,
    PLACED,
    /** Solo lo puede poner el usuario, a mano. */
    BY_HAND,
}

/** Los accesos de fuera de la app, y cómo pedirle a Android que los ponga. [activity] es null solo en una vista previa. */
@Stable
class QuickSpots(private val activity: Activity?) {
    var tile by mutableStateOf(QuickSpot.BY_HAND)
        private set
    var widget by mutableStateOf(QuickSpot.BY_HAND)
        private set

    /** Lo que se sabe sin preguntar. */
    fun refresh() {
        val activity = activity ?: return
        tile = when {
            Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU -> QuickSpot.BY_HAND
            TileNote.placed(activity) -> QuickSpot.PLACED
            else -> QuickSpot.OFFERED
        }
        // Null donde no hay pantalla de inicio que los admita.
        val widgets: AppWidgetManager? = AppWidgetManager.getInstance(activity)
        widget = when {
            widgets?.getAppWidgetIds(widgetName(activity))?.isNotEmpty() == true -> QuickSpot.PLACED
            widgets?.isRequestPinAppWidgetSupported == true -> QuickSpot.OFFERED
            else -> QuickSpot.BY_HAND
        }
    }

    fun placeTile() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) activity?.askForTile {
            val placed = it == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED || it == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED
            TileNote.write(activity, placed)
            // Tras varias negativas Android deja de preguntar sin decirlo: queda ponerlo a mano.
            tile = if (placed) QuickSpot.PLACED else QuickSpot.BY_HAND
        }
    }

    /** Lo pregunta la pantalla de inicio; al volver se verá si quedó puesto. */
    fun placeWidget() {
        val activity = activity ?: return
        val asked = AppWidgetManager.getInstance(activity).requestPinAppWidget(widgetName(activity), null, null)
        if (!asked) widget = QuickSpot.BY_HAND
    }

    private fun widgetName(context: Context) = ComponentName(context, QuickWidget::class.java)
}

@RequiresApi(Build.VERSION_CODES.TIRAMISU)
private fun Activity.askForTile(done: (Int) -> Unit) = getSystemService(StatusBarManager::class.java).requestAddTileService(
    ComponentName(this, QuickTile::class.java), getString(R.string.app_name),
    Icon.createWithResource(this, R.drawable.ic_aviso_mirror), mainExecutor, done,
)

@Composable
internal fun rememberQuickSpots(): QuickSpots {
    val activity = LocalActivity.current
    val spots = remember(activity) { QuickSpots(activity).apply { refresh() } }
    LifecycleResumeEffect(spots) {
        spots.refresh()
        onPauseOrDispose {}
    }
    return spots
}
