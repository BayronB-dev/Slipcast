package dev.mirror.app.service

import dev.mirror.app.MainActivity
import dev.mirror.app.control.InputService
import dev.mirror.app.control.RemoteIme
import dev.mirror.app.quick.QuickTile
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Test
import org.w3c.dom.Element

/** Las puertas de la app hacia las demás apps del celular. */
class ManifestTest {
    /**
     * Quien le escribe al receptor del cable une este celular con el PC que quiera, aunque esté en otra red, y le deja
     * manejarlo sin preguntar. DUMP solo lo tienen adb y el sistema: sin él, podría hacerlo cualquier app.
     */
    @Test
    fun las_demas_apps_solo_pueden_abrirla() {
        val manifest = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File("src/main/AndroidManifest.xml"))
        val parts = listOf("activity", "activity-alias", "service", "receiver", "provider").flatMap { tag ->
            manifest.getElementsByTagName(tag).let { nodes -> List(nodes.length) { nodes.item(it) as Element } }
        }
        val open = parts.filter { it.getAttribute("android:exported") != "false" }
        assertEquals(
            mapOf(
                MainActivity::class.java.name to "",
                QuickTile::class.java.name to "android.permission.BIND_QUICK_SETTINGS_TILE",
                InputService::class.java.name to "android.permission.BIND_ACCESSIBILITY_SERVICE",
                RemoteIme::class.java.name to "android.permission.BIND_INPUT_METHOD",
                CableReceiver::class.java.name to "android.permission.DUMP",
            ),
            open.associate { "dev.mirror.app" + it.getAttribute("android:name") to it.getAttribute("android:permission") },
        )
    }
}
