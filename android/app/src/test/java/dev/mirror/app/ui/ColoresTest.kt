package dev.mirror.app.ui

import androidx.compose.ui.graphics.Color
import dev.mirror.app.ui.theme.Tokens
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Test
import org.w3c.dom.Element

/** Lo que se ve antes de que Compose dibuje, o donde no llega, tiene los colores del resto de la app. */
class ColoresTest {
    private fun elementos(ruta: String, etiqueta: String): List<Element> {
        val nodos = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File("src/main/res/$ruta")).getElementsByTagName(etiqueta)
        return List(nodos.length) { nodos.item(it) as Element }
    }

    private fun color(texto: String) = Color(texto.removePrefix("#").toLong(16) or 0xFF000000)

    @Test
    fun los_recursos_siguen_a_la_paleta() {
        for ((carpeta, paleta) in listOf("values" to Tokens.claro, "values-night" to Tokens.oscuro)) {
            val colores = listOf("colors", "colores_a3").flatMap { elementos("$carpeta/$it.xml", "color") }
                .associate { it.getAttribute("name") to color(it.textContent) }
            val esperados = mapOf(
                "mesa" to paleta.mesa, "mesa1" to paleta.mesa1, "mesa4" to paleta.mesa4,
                "teclado_tinta" to paleta.tinta, "teclado_tinta_suave" to paleta.tintaSuave,
            )
            for ((nombre, esperado) in esperados) assertEquals("$carpeta: $nombre", esperado, colores[nombre])
        }
        val acento = elementos("values/colores_a3.xml", "color").single { it.getAttribute("name") == "aviso_acento" }
        assertEquals(Tokens.claro.celular, color(acento.textContent))
    }

    @Test
    fun el_icono_cuelga_de_la_misma_pared() {
        val pared = elementos("drawable/icono_fondo.xml", "item").map { color(it.getAttribute("android:color")) }
        assertEquals(with(Tokens.claro) { listOf(mesa1, mesa2, mesa3, mesa4) }, pared)
    }
}
