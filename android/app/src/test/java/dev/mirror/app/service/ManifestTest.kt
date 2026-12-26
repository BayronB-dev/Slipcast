package dev.mirror.app.service

import dev.mirror.app.MainActivity
import dev.mirror.app.SpokenActivity
import dev.mirror.app.control.InputService
import dev.mirror.app.control.RemoteIme
import dev.mirror.app.quick.QuickTile
import dev.mirror.app.session.SessionActivity
import dev.mirror.app.share.ShareActivity
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element

/** Lo que promete el manifiesto y nadie comprueba al compilar. */
class ManifestTest {
    private val manifest = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File("src/main/AndroidManifest.xml"))
    private fun parts(vararg tags: String) = tags.flatMap { tag -> manifest.getElementsByTagName(tag).let { nodes -> List(nodes.length) { nodes.item(it) as Element } } }
    private val Element.type get() = "dev.mirror.app" + getAttribute("android:name")

    /**
     * Quien le escribe al receptor del cable une este celular con el PC que quiera, aunque esté en otra red, y le deja
     * manejarlo sin preguntar. DUMP solo lo tienen adb y el sistema: sin él, podría hacerlo cualquier app.
     */
    @Test
    fun las_demas_apps_solo_pueden_abrirla() {
        val open = parts("activity", "activity-alias", "service", "receiver", "provider").filter { it.getAttribute("android:exported") != "false" }
        assertEquals(
            mapOf(
                MainActivity::class.java.name to "",
                // Cualquiera puede compartir con ella: ver SharedTest.
                ShareActivity::class.java.name to "",
                QuickTile::class.java.name to "android.permission.BIND_QUICK_SETTINGS_TILE",
                InputService::class.java.name to "android.permission.BIND_ACCESSIBILITY_SERVICE",
                RemoteIme::class.java.name to "android.permission.BIND_INPUT_METHOD",
                AlertListener::class.java.name to "android.permission.BIND_NOTIFICATION_LISTENER_SERVICE",
                CableReceiver::class.java.name to "android.permission.DUMP",
            ),
            open.associate { it.type to it.getAttribute("android:permission") },
        )
    }

    /**
     * Desde Android 13, al cambiar de idioma los textos cambian en su sitio. Si Android volviera a crear la sesión, se cortaría la
     * imagen del PC, y las demás perderían por dónde iban.
     */
    @Test
    fun ninguna_pantalla_vuelve_a_nacer_al_cambiar_de_idioma() {
        val screens = parts("activity").filter { SpokenActivity::class.java.isAssignableFrom(Class.forName(it.type)) }
        assertEquals(setOf(MainActivity::class.java.name, SessionActivity::class.java.name, ShareActivity::class.java.name), screens.map { it.type }.toSet())
        for (screen in screens) {
            val handled = screen.getAttribute("android:configChanges").split('|')
            assertTrue(screen.type, handled.containsAll(listOf("locale", "layoutDirection")))
        }
    }
}
