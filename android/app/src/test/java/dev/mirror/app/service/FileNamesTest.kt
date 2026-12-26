package dev.mirror.app.service

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FileNamesTest {
    private fun clean(name: String) = FileNames.clean(name, nameless = "archivo")

    @Test
    fun un_nombre_normal_no_cambia() {
        assertEquals("foto año 2026 🙂.jpg", clean("foto año 2026 🙂.jpg"))
        assertEquals("sin extensión", clean("sin extensión"))
        assertEquals("copia.tar.gz", clean("copia.tar.gz"))
    }

    @Test
    fun no_puede_salir_de_su_carpeta() {
        assertEquals("passwd", clean("../../etc/passwd"))
        assertEquals("informe.docx", clean("C:\\Users\\yo\\informe.docx"))
        assertEquals("archivo", clean(".."))
        assertEquals("archivo", clean("/"))
        assertEquals("archivo", clean("   "))
        assertEquals("archivo", clean(""))
        assertEquals("lo dice quien lo pide, en su idioma", "file", FileNames.clean("", nameless = "file"))
    }

    @Test
    fun se_quitan_los_caracteres_que_android_no_admite() {
        assertEquals("a_b_c_d.txt", clean("a:b*c?d.txt"))
        assertEquals("a_b.txt", clean("a\u0000b.txt"))
        // Cambia el sentido del texto para disfrazar la extensión.
        assertEquals("foto_gpj.exe", clean("foto\u202Egpj.exe"))
        // Con un punto delante quedaría oculto.
        assertEquals("nomedia", clean(".nomedia"))
    }

    @Test
    fun los_larguisimos_se_acortan_sin_perder_la_extension() {
        val name = clean("ñ".repeat(400) + ".jpeg")
        assertTrue(name.endsWith(".jpeg"))
        assertTrue("${name.toByteArray().size} bytes", name.toByteArray().size <= 200)
        val emojis = clean("🙂".repeat(100))
        assertTrue(emojis.toByteArray().size <= 200)
        assertEquals("no se parte un emoji", 0, emojis.length % 2)
        assertTrue(clean("a." + "b".repeat(400)).toByteArray().size <= 200)
    }

    @Test
    fun lo_que_sigue_a_un_punto_cualquiera_no_dice_de_que_clase_es() {
        for (name in listOf("FOTO.JPG", "copia.tar.gz", "copia.7z", "canción.mp3", "modelo.blend", "a.torrent")) assertTrue(name, FileNames.saysItsKind(name))
        for (name in listOf("sin", "acaba.", "Acta 26.12.2026", "Sr. Pérez", "Contrato v1.2 final", "año.niño", "frase.quesiguesinparar")) {
            assertFalse(name, FileNames.saysItsKind(name))
        }
    }

    @Test
    fun la_extension_en_minusculas() {
        assertEquals("jpg", FileNames.extension("FOTO.JPG"))
        assertEquals("", FileNames.extension("sin"))
        assertEquals("", FileNames.extension("acaba."))
    }
}
