package dev.mirror.app.quick

import androidx.compose.ui.graphics.Color
import dev.mirror.app.ui.theme.Tokens
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Test
import org.w3c.dom.Element

/** Lo que Android lee de los recursos y nadie comprueba al compilar. */
class QuickTest {
    private fun elements(path: String, tag: String): List<Element> {
        val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File("src/main/$path")).getElementsByTagName(tag)
        return List(nodes.length) { nodes.item(it) as Element }
    }

    /** Con otro nombre de clase, de orden o de app, el acceso directo no haría nada. El de la app lo pone Gradle. */
    @Test
    fun los_accesos_directos_apuntan_a_lo_que_hay() {
        val intents = elements("plantillas/quick_atajos.xml", "intent")
        assertEquals(listOf(QuickActivity.ENTER, QuickActivity.WAKE, QuickActivity.LOCK), intents.map { it.getAttribute("android:action") })
        assertEquals(setOf(QuickActivity::class.java.name), intents.map { it.getAttribute("android:targetClass") }.toSet())
        assertEquals(setOf("\${applicationId}"), intents.map { it.getAttribute("android:targetPackage") }.toSet())
    }

    @Test
    fun el_widget_tiene_los_colores_del_resto_de_la_app() {
        for ((folder, palette) in listOf("values" to Tokens.claro, "values-night" to Tokens.oscuro)) {
            val colors = elements("res/$folder/quick.xml", "color").associate {
                it.getAttribute("name") to Color(it.textContent.removePrefix("#").toLong(16) or 0xFF000000)
            }
            assertEquals(folder, mapOf("quick_tinta" to palette.tinta, "quick_tinta_suave" to palette.tintaSuave), colors)
        }
    }
}
