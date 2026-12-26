package dev.mirror.app.quick

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import androidx.core.content.edit
import dev.mirror.app.R
import dev.mirror.app.core.Glance
import dev.mirror.app.core.Mood
import dev.mirror.app.core.Tap
import dev.mirror.app.graph
import dev.mirror.app.spoken
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * El botón de los ajustes rápidos: dice cómo está el PC, entra, y con una sesión abierta la corta. Android lo
 * pone en marcha solo mientras el panel está a la vista.
 */
class QuickTile : TileService() {
    private val scope = MainScope()
    private var showing: Job? = null
    private val quick get() = graph.quick

    override fun onTileAdded() {
        super.onTileAdded()
        TileNote.write(this, placed = true)
    }

    override fun onTileRemoved() {
        TileNote.write(this, placed = false)
        super.onTileRemoved()
    }

    override fun onStartListening() {
        super.onStartListening()
        showing = scope.launch { quick?.glance?.collect(::show) }
    }

    override fun onStopListening() {
        showing?.cancel()
        super.onStopListening()
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    override fun onClick() {
        super.onClick()
        val glance = quick?.glance?.value
        // Cortar no enseña nada, y puede correr prisa: no hace falta desbloquear.
        if (glance?.mood == Mood.CONNECTED) return quick?.disconnect() ?: Unit
        // Aquí se toca sin querer: encender el PC se deja para la app.
        val next = if (glance?.tap == Tap.ENTER) Quick.enter(this, glance.id) else Quick.home(this)
        if (isLocked) unlockAndRun { open(next) } else open(next)
    }

    @SuppressLint("StartActivityAndCollapseDeprecated")
    private fun open(intent: Intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startActivityAndCollapse(PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(intent)
        }
    }

    private fun show(glance: Glance?) {
        // Android puede haberlo soltado justo ahora.
        val tile = qsTile ?: return
        val state = spoken().getString(glance?.mood.text)
        tile.icon = Icon.createWithResource(this, R.drawable.ic_aviso_mirror)
        tile.label = glance?.name ?: getString(R.string.app_name)
        tile.subtitle = state
        tile.stateDescription = state
        tile.state = if (glance?.mood == Mood.CONNECTED) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.updateTile()
    }
}

/** Si el botón está puesto: Android se lo dice al propio botón, pero no deja preguntarlo. */
internal object TileNote {
    fun placed(context: Context) = store(context).getBoolean(TILE, false)
    fun write(context: Context, placed: Boolean) = store(context).edit { putBoolean(TILE, placed) }

    private fun store(context: Context) = context.getSharedPreferences("accesos", Context.MODE_PRIVATE)
    private const val TILE = "boton"
}
