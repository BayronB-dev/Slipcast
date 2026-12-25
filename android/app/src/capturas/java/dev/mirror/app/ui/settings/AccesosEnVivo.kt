package dev.mirror.app.ui.settings

import android.app.StatusBarManager
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.os.Looper
import androidx.activity.ComponentActivity
import dev.mirror.app.R
import dev.mirror.app.quick.QuickTile
import dev.mirror.app.quick.QuickWidget
import dev.mirror.app.service.ServiceApp
import java.lang.reflect.Proxy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** Los accesos que pone Android con un toque, sobre su código auténtico. El otro extremo lo pone la prueba. */
@RunWith(RobolectricTestRunner::class)
@Config(application = ServiceApp::class, sdk = [31, 36])
class AccesosEnVivo {
    private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
    private val widgets get() = shadowOf(AppWidgetManager.getInstance(activity))
    private fun spots() = QuickSpots(activity).apply { refresh() }

    /** La barra de Android contesta eso cuando se le pide el botón. Devuelve lo que se le pidió. */
    private fun statusBar(answer: Int): List<Any?> {
        val asked = mutableListOf<Any?>()
        val service = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(Class.forName("com.android.internal.statusbar.IStatusBarService"))) { _, method, args ->
            if (method.name == "requestAddTile") {
                asked += args[0]
                args.last().run { javaClass.getMethod("onTileRequest", Int::class.java).apply { isAccessible = true }.invoke(this, answer) }
            }
            null
        }
        StatusBarManager::class.java.getDeclaredField("mService").apply { isAccessible = true }
            .set(activity.getSystemService(StatusBarManager::class.java), service)
        return asked
    }

    private fun QuickSpots.tileAfter(answer: Int): QuickSpot {
        val asked = statusBar(answer)
        placeTile()
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(listOf<Any?>(ComponentName(activity, QuickTile::class.java)), asked)
        return tile
    }

    @Test
    @Config(sdk = [36])
    fun el_boton_lo_pone_android_y_despues_se_dice_que_ya_esta() {
        val spots = spots()
        assertEquals(QuickSpot.OFFERED, spots.tile)
        assertEquals(QuickSpot.PLACED, spots.tileAfter(StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED))
        assertEquals("también al volver a abrir la app", QuickSpot.PLACED, spots().tile)
        // Si el usuario lo quitó por su cuenta, tocar la fila lo vuelve a ofrecer.
        assertEquals(QuickSpot.PLACED, spots().tileAfter(StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED))
    }

    /** También se pone y se quita desde el panel de Android, sin pasar por Slipcast. */
    @Test
    @Config(sdk = [36])
    fun si_el_boton_se_pone_o_se_quita_en_el_panel_se_nota() {
        val tile = Robolectric.buildService(QuickTile::class.java).create().get()
        tile.onTileAdded()
        assertEquals(QuickSpot.PLACED, spots().tile)
        tile.onTileRemoved()
        assertEquals(QuickSpot.OFFERED, spots().tile)
    }

    /** Tras varias negativas Android contesta que no sin preguntar: la fila no puede quedarse muda. */
    @Test
    @Config(sdk = [36])
    fun si_android_no_lo_pone_se_dice_como_ponerlo_a_mano() {
        for (answer in listOf(StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_NOT_ADDED, StatusBarManager.TILE_ADD_REQUEST_ERROR_APP_NOT_IN_FOREGROUND)) {
            assertEquals(QuickSpot.BY_HAND, spots().tileAfter(answer))
            assertEquals("otro día se puede volver a pedir", QuickSpot.OFFERED, spots().tile)
        }
    }

    @Test
    @Config(sdk = [31])
    fun antes_de_android_13_el_boton_solo_se_puede_poner_a_mano() {
        val spots = spots()
        assertEquals(QuickSpot.BY_HAND, spots.tile)
        spots.placeTile()
        assertEquals(QuickSpot.BY_HAND, spots.tile)
    }

    @Test
    fun el_widget_se_ofrece_si_la_pantalla_de_inicio_lo_admite() {
        widgets.setRequestPinAppWidgetSupported(false)
        assertEquals(QuickSpot.BY_HAND, spots().widget)
        widgets.setRequestPinAppWidgetSupported(true)
        val spots = spots()
        assertEquals(QuickSpot.OFFERED, spots.widget)
        spots.placeWidget()
        assertEquals("todavía no se sabe si el usuario aceptó", QuickSpot.OFFERED, spots.widget)
        val id = widgets.createWidget(QuickWidget::class.java, R.layout.quick_widget)
        spots.refresh()
        assertEquals("al volver ya se ve puesto", QuickSpot.PLACED, spots.widget)
        assertTrue(id > 0)
    }
}
