package dev.mirror.app.service

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FileNamesTest {
    @Test
    fun un_nombre_normal_no_cambia() {
        assertEquals("foto año 2026 🙂.jpg", FileNames.clean("foto año 2026 🙂.jpg"))
        assertEquals("sin extensión", FileNames.clean("sin extensión"))
        assertEquals("copia.tar.gz", FileNames.clean("copia.tar.gz"))
    }

    @Test
    fun no_puede_salir_de_su_carpeta() {
        assertEquals("passwd", FileNames.clean("../../etc/passwd"))
        assertEquals("informe.docx", FileNames.clean("C:\\Users\\yo\\informe.docx"))
        assertEquals("archivo", FileNames.clean(".."))
        assertEquals("archivo", FileNames.clean("/"))
        assertEquals("archivo", FileNames.clean("   "))
        assertEquals("archivo", FileNames.clean(""))
    }

    @Test
    fun se_quitan_los_caracteres_que_android_no_admite() {
        assertEquals("a_b_c_d.txt", FileNames.clean("a:b*c?d.txt"))
        assertEquals("a_b.txt", FileNames.clean("a\u0000b.txt"))
        // Cambia el sentido del texto para disfrazar la extensión.
        assertEquals("foto_gpj.exe", FileNames.clean("foto\u202Egpj.exe"))
        // Con un punto delante quedaría oculto.
        assertEquals("nomedia", FileNames.clean(".nomedia"))
    }

    @Test
    fun los_larguisimos_se_acortan_sin_perder_la_extension() {
        val name = FileNames.clean("ñ".repeat(400) + ".jpeg")
        assertTrue(name.endsWith(".jpeg"))
        assertTrue("${name.toByteArray().size} bytes", name.toByteArray().size <= 200)
        val emojis = FileNames.clean("🙂".repeat(100))
        assertTrue(emojis.toByteArray().size <= 200)
        assertEquals("no se parte un emoji", 0, emojis.length % 2)
        assertTrue(FileNames.clean("a." + "b".repeat(400)).toByteArray().size <= 200)
    }

    @Test
    fun la_extension_en_minusculas() {
        assertEquals("jpg", FileNames.extension("FOTO.JPG"))
        assertEquals("", FileNames.extension("sin"))
        assertEquals("", FileNames.extension("acaba."))
    }
}
