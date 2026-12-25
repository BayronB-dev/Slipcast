package dev.mirror.app.quick

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ShortcutManager
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Build
import android.os.Looper
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.util.Xml
import android.view.View
import android.view.View.MeasureSpec.EXACTLY
import android.view.View.MeasureSpec.makeMeasureSpec
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.TextView
import dev.mirror.app.MainActivity
import dev.mirror.app.R
import dev.mirror.app.core.Glance
import dev.mirror.app.core.Mood
import dev.mirror.app.core.Tap
import dev.mirror.app.service.ServiceApp
import dev.mirror.app.session.SessionActivity
import java.io.File
import java.io.FileOutputStream
import java.lang.reflect.Proxy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.xmlpull.v1.XmlPullParser

/** Entrar con un toque desde fuera de la app, sobre el código auténtico de Android. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31, 36], qualifiers = "es-w393dp-h895dp-440dpi")
class QuickEnVivo {
    private val app get() = RuntimeEnvironment.getApplication() as ServiceApp
    private val quick get() = app.graph.quick

    private fun put(mood: Mood, tap: Tap) = Glance("pc", "PC de la sala", mood, tap).also { quick.glance.value = it }

    private fun next(): Intent = checkNotNull(shadowOf(app).nextStartedActivity) { "no se abrió nada" }
    private fun Intent.entersPc() = component!!.className == SessionActivity::class.java.name && getStringExtra(SessionActivity.EXTRA_PEER) == "pc"
    private fun Intent.opensApp() = component!!.className == MainActivity::class.java.name

    // --- Botón de los ajustes rápidos ---

    private fun tile(): QuickTile = Robolectric.buildService(QuickTile::class.java).create().get().apply {
        // Desde Android 14, quien abre la actividad es el panel: aquí, de mentira.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val panel = Class.forName("android.service.quicksettings.IQSService")
            val opens = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(panel)) { _, method, args ->
                if (method.name == "startActivity") (args[1] as PendingIntent).send()
                null
            }
            TileService::class.java.getDeclaredField("mService").apply { isAccessible = true }.set(this, opens)
        }
        onStartListening()
        settle()
    }

    private fun settle() = shadowOf(Looper.getMainLooper()).idle()

    @Test
    fun el_boton_dice_como_esta_el_pc_mientras_se_mira() {
        val tile = tile()
        assertEquals("Une tu PC", tile.qsTile.subtitle)
        assertEquals("Slipcast", tile.qsTile.label)
        put(Mood.AWAKE, Tap.ENTER)
        settle()
        assertEquals("PC de la sala" to "Despierto", tile.qsTile.label to tile.qsTile.subtitle)
        assertEquals(Tile.STATE_INACTIVE, tile.qsTile.state)
        assertEquals("los lectores de pantalla lo dicen", "Despierto", tile.qsTile.stateDescription)
        put(Mood.CONNECTED, Tap.ENTER)
        settle()
        assertEquals("Conectado" to Tile.STATE_ACTIVE, tile.qsTile.subtitle to tile.qsTile.state)
        tile.onStopListening()
        put(Mood.OFF, Tap.WAKE)
        settle()
        assertEquals("con el panel cerrado no trabaja", "Conectado", tile.qsTile.subtitle)
        tile.onStartListening()
        settle()
        assertEquals("Apagado", tile.qsTile.subtitle)
    }

    @Test
    fun el_boton_entra_y_con_una_sesion_abierta_la_corta() {
        val tile = tile()
        put(Mood.AWAKE, Tap.ENTER)
        tile.onClick()
        assertTrue(next().entersPc())
        put(Mood.CONNECTED, Tap.ENTER)
        tile.onClick()
        assertEquals(listOf("cortar"), quick.asked)
        assertNull(shadowOf(app).nextStartedActivity)
        // Dormido no se le enciende desde aquí: es fácil tocarlo sin querer. La app lo explica y lo deja despertar.
        put(Mood.OFF, Tap.WAKE)
        tile.onClick()
        assertTrue(next().opensApp())
        quick.glance.value = null
        tile.onClick()
        assertTrue("sin PC, la app ayuda a unirlo", next().opensApp())
        assertEquals(listOf("cortar"), quick.asked)
    }

    @Test
    fun con_el_celular_bloqueado_pide_desbloquear_para_entrar_pero_no_para_cortar() {
        val tile = tile()
        shadowOf(tile).setLocked(true)
        put(Mood.CONNECTED, Tap.ENTER)
        tile.onClick()
        assertEquals(listOf("cortar"), quick.asked)
        assertTrue("sigue bloqueado", tile.isLocked)
        put(Mood.AWAKE, Tap.ENTER)
        tile.onClick()
        assertFalse("pasó por el desbloqueo", tile.isLocked)
        assertTrue(next().entersPc())
    }

    // --- Accesos directos del icono ---

    private fun hold(action: String): Intent {
        val activity = Robolectric.buildActivity(QuickActivity::class.java, Intent(action)).create().get()
        assertTrue("no se queda abierta", activity.isFinishing)
        return shadowOf(activity).nextStartedActivity
    }

    @Test
    fun los_accesos_directos_hacen_lo_que_dicen() {
        put(Mood.AWAKE, Tap.ENTER)
        assertTrue(hold(QuickActivity.ENTER).entersPc())
        assertTrue("se ve cómo va", hold(QuickActivity.WAKE).opensApp())
        assertTrue(hold(QuickActivity.LOCK).opensApp())
        assertEquals(listOf("despertar", "bloquear"), quick.asked)
        quick.glance.value = null
        assertTrue("sin PC, a unirlo", hold(QuickActivity.ENTER).opensApp())
        assertTrue("una orden desconocida solo abre la app", hold("otra").opensApp())
        assertEquals(2, quick.asked.size)
    }

    /** Leídos como hace Android, con sus propios recursos: lo que tuviera que buscar en los de la app no lo encontraría. */
    @Test
    fun los_accesos_directos_apuntan_a_esta_app() {
        val xml = app.resources.getXml(R.xml.quick_atajos)
        val found = mutableListOf<Pair<String?, ComponentName?>>()
        while (xml.next() != XmlPullParser.END_DOCUMENT) if (xml.eventType == XmlPullParser.START_TAG && xml.name == "intent") {
            Intent.parseIntent(Resources.getSystem(), xml, Xml.asAttributeSet(xml)).run { found += action to component }
        }
        assertEquals(listOf(QuickActivity.ENTER, QuickActivity.WAKE, QuickActivity.LOCK).map { it to ComponentName(app, QuickActivity::class.java) }, found)
    }

    /** Android los abre en nombre de Slipcast. A las demás apps no se les deja encender ni bloquear el PC. */
    @Test
    fun ninguna_otra_app_puede_usarlos() {
        val info = app.packageManager.getActivityInfo(ComponentName(app, QuickActivity::class.java), 0)
        assertFalse(info.exported)
        val tile = app.packageManager.getServiceInfo(ComponentName(app, QuickTile::class.java), PackageManager.GET_META_DATA)
        assertEquals("solo el sistema puede enlazarlo", "android.permission.BIND_QUICK_SETTINGS_TILE", tile.permission)
        assertTrue(tile.metaData.getBoolean("android.service.quicksettings.TOGGLEABLE_TILE"))
        val launcher = app.packageManager.getActivityInfo(ComponentName(app, MainActivity::class.java), PackageManager.GET_META_DATA)
        assertEquals(R.xml.quick_atajos, launcher.metaData.getInt("android.app.shortcuts"))
        assertNotEquals("caben los tres", 0, app.getSystemService(ShortcutManager::class.java).maxShortcutCountPerActivity)
    }

    // --- Widget ---

    private val widgets get() = shadowOf(AppWidgetManager.getInstance(app))
    private fun View.words() = findViewById<TextView>(R.id.quick_nombre).text.toString() to findViewById<TextView>(R.id.quick_estado).text.toString()
    private fun View.face() = shadowOf(findViewById<ImageView>(R.id.quick_figura).drawable).createdFromResId

    @Test
    fun el_widget_ensena_la_figura_el_nombre_y_el_estado() {
        put(Mood.AWAKE, Tap.ENTER)
        val id = widgets.createWidget(QuickWidget::class.java, R.layout.quick_widget)
        assertEquals("PC de la sala" to "Despierto", widgets.getViewFor(id).words())
        assertEquals(R.drawable.pc_despierto, widgets.getViewFor(id).face())
        widgets.getViewFor(id).findViewById<View>(android.R.id.background).performClick()
        assertTrue(next().entersPc())

        QuickWidget.show(app, put(Mood.OFF, Tap.WAKE))
        val asleep = widgets.getViewFor(id)
        assertEquals("PC de la sala" to "Apagado", asleep.words())
        assertEquals(R.drawable.pc_dormido, asleep.face())
        assertEquals("PC de la sala. Apagado", asleep.findViewById<View>(android.R.id.background).contentDescription)
        asleep.findViewById<View>(android.R.id.background).performClick()
        assertEquals(QuickActivity.WAKE, next().action)

        QuickWidget.show(app, null)
        assertEquals("Slipcast" to "Une tu PC", widgets.getViewFor(id).words())
        widgets.getViewFor(id).findViewById<View>(android.R.id.background).performClick()
        assertTrue(next().opensApp())
    }

    @Test
    fun el_widget_no_se_actualiza_por_su_cuenta() {
        val info = app.packageManager.getReceiverInfo(ComponentName(app, QuickWidget::class.java), PackageManager.GET_META_DATA)
        val provider = app.resources.getXml(info.metaData.getInt("android.appwidget.provider"))
        while (provider.next() != XmlPullParser.START_TAG) continue
        val ns = "http://schemas.android.com/apk/res/android"
        assertEquals("despertaría al celular", 0, provider.getAttributeIntValue(ns, "updatePeriodMillis", -1))
        // Sin ninguno puesto, un cambio del PC no hace nada.
        QuickWidget.show(app, put(Mood.AWAKE, Tap.ENTER))
        assertFalse(info.exported)
    }

    /** Fotos en claro y en oscuro, para mirarlas. */
    @Test
    @Config(sdk = [31])
    fun fotos_del_widget() {
        val folder = File(System.getProperty("capturas").orEmpty().ifEmpty { "build/capturas" }).apply { mkdirs() }
        for ((theme, qualifiers) in listOf("claro" to "+notnight", "oscuro" to "+night")) {
            RuntimeEnvironment.setQualifiers(qualifiers)
            for ((index, mood) in (Mood.entries + null).withIndex()) {
                val glance = mood?.let { Glance("pc", if (it == Mood.WAKING) "Despacho-PC de la oficina" else "Despacho-PC", it, Tap.ENTER) }
                val id = widgets.createWidget(QuickWidget::class.java, R.layout.quick_widget)
                QuickWidget.show(app, glance)
                for ((size, width, height) in listOf(Triple("2x2", 170, 190), Triple("4x2", 350, 190), Triple("minimo", 110, 110))) {
                    if (size != "2x2" && mood != Mood.WAKING) continue
                    val picture = picture(widgets.getViewFor(id), width, height)
                    FileOutputStream(File(folder, "widget-$theme-$index-${mood?.name?.lowercase() ?: "sin-pc"}-$size.png")).use { picture.compress(Bitmap.CompressFormat.PNG, 100, it) }
                }
            }
        }
    }

    private fun picture(widget: View, width: Int, height: Int): Bitmap {
        val density = app.resources.displayMetrics.density
        val (w, h) = (width * density).toInt() to (height * density).toInt()
        (widget.parent as? FrameLayout)?.removeView(widget)
        val frame = FrameLayout(app).apply { addView(widget, FrameLayout.LayoutParams(w, h)) }
        frame.measure(makeMeasureSpec(w, EXACTLY), makeMeasureSpec(h, EXACTLY))
        frame.layout(0, 0, w, h)
        return Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).also { frame.draw(Canvas(it)) }
    }
}
