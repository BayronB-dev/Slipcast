package dev.mirror.app

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element

/** Los textos en los dos idiomas. Lo que falte en uno saldría en el otro, y nadie lo vería hasta tenerlo delante. */
class TextsTest {
    /** Un texto o, si depende de una cantidad, sus formas por el nombre de cada una. */
    private class Entry(val forms: Map<String, String>, val translatable: Boolean)

    private fun elements(file: File, tag: String): List<Element> {
        val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).getElementsByTagName(tag)
        return List(nodes.length) { nodes.item(it) as Element }
    }

    /** Los de una carpeta, por archivo y nombre. */
    private fun texts(folder: String): Map<Pair<String, String>, Entry> = buildMap {
        for (file in File("src/main/res/$folder").listFiles { file -> file.name.startsWith("strings") }!!) {
            fun put(element: Element, forms: Map<String, String>) {
                val name = element.getAttribute("name")
                val repeated = put(file.name to name, Entry(forms, element.getAttribute("translatable") != "false"))
                assertEquals("$folder: $name está dos veces", null, repeated)
            }
            for (string in elements(file, "string")) put(string, mapOf("" to string.textContent))
            for (plural in elements(file, "plurals")) {
                val items = plural.getElementsByTagName("item")
                put(plural, List(items.length) { items.item(it) as Element }.associate { it.getAttribute("quantity") to it.textContent })
            }
        }
    }

    private val english = texts("values")
    private val spanish = texts("values-es")
    private val both = english.filterValues { it.translatable }.map { (at, entry) -> Triple(at.second, spanish[at], entry) }

    /** Cada frase con la suya. */
    private fun pairs(): List<Triple<String, String, String>> =
        both.flatMap { (name, es, en) -> en.forms.map { (quantity, text) -> Triple("$name $quantity".trim(), es!!.forms.getValue(quantity), text) } }

    @Test
    fun cada_texto_esta_en_los_dos_idiomas_y_en_el_mismo_archivo() {
        assertEquals(english.filterValues { it.translatable }.keys, spanish.keys)
        assertTrue("lo que no se traduce va solo en values", spanish.values.all { it.translatable })
        for ((name, es, en) in both) assertEquals("$name no tiene las mismas cantidades", es!!.forms.keys, en.forms.keys)
        assertTrue("se leyeron: ${both.size}", both.size > 450)
    }

    /** El idioma pesa más que la versión: sin su par en español, un Android 15 enseñaría el texto de los anteriores. */
    @Test
    fun los_que_cambian_con_la_version_de_android_cambian_en_los_dos() {
        val versions = File("src/main/res").list()!!.filter { Regex("values-v\\d+").matches(it) && texts(it).isNotEmpty() }
        assertEquals(listOf("values-v35"), versions)
        for (folder in versions) assertEquals(texts(folder).keys, texts(folder.replace("values-", "values-es-")).keys)
    }

    /** Con otro dato, o en otro orden sin decirlo, Android se cerraría al escribir la frase. */
    @Test
    fun los_dos_piden_los_mismos_datos() {
        fun data(text: String): List<String> {
            val found = Regex("%(\\d+\\$)?[.\\d]*([a-z%])").findAll(text).map { it.value }.filter { it != "%%" }.toList()
            assertTrue("con varios datos hay que numerarlos: $text", found.size < 2 || found.all { '$' in it })
            return found.sorted()
        }
        for ((name, es, en) in pairs()) assertEquals(name, data(es), data(en))
    }

    @Test
    fun en_cada_idioma_solo_hay_textos_en_ese_idioma() {
        val fine = setOf("No", "Normal", "%s")
        for ((name, es, en) in pairs()) {
            assertTrue("$name está sin traducir: $en", es != en || en in fine)
            assertTrue("$name tiene español: $en", !SPANISH.containsMatchIn(en))
            assertTrue("$name tiene inglés: $es", !ENGLISH.containsMatchIn(es))
        }
        for ((at, entry) in english) if (!entry.translatable) {
            assertTrue("${at.second} no se traduce, y dice algo", entry.forms.values.all { it == "Español" || !SPANISH.containsMatchIn(it) })
        }
    }

    /** Un punto de más o de menos se nota al leer una lista. Y cada idioma, con sus comillas. */
    @Test
    fun se_escriben_igual_de_bien_en_los_dos() {
        for ((name, es, en) in pairs()) {
            fun end(text: String) = text.last().takeIf { it in ".?:%" }
            assertEquals("$name acaba distinto: $es / $en", end(es), end(en))
            for (text in listOf(es, en)) assertTrue("$name: $text", '!' !in text && "  " !in text && text == text.trim())
            assertEquals("$name: $es", es.count { it == '«' }, es.count { it == '»' })
            assertEquals("$name: $en", en.count { it == '“' }, en.count { it == '”' })
            assertTrue("$name lleva las comillas del otro idioma", es.none { it in "“”" } && en.none { it in "«»‘’" })
        }
    }

    /** Con él se elige cómo se escriben las fechas, y si hay que volver a decir algo. */
    @Test
    fun cada_carpeta_dice_en_que_idioma_esta() {
        fun language(texts: Map<Pair<String, String>, Entry>) = texts.getValue("strings_idioma.xml" to "idioma_de_los_textos").forms.getValue("")
        assertEquals(Language.ENGLISH.tag to Language.SPANISH.tag, language(english) to language(spanish))
    }

    /** Los que se pueden elegir en la app, los que ofrece Android en sus ajustes y los que llegan al celular. */
    @Test
    fun android_ofrece_los_mismos_idiomas_que_la_app() {
        val known = Language.entries.map { it.tag }.toSet()
        assertEquals(known, elements(File("src/main/res/xml/idiomas.xml"), "locale").map { it.getAttribute("android:name") }.toSet())
        val kept = Regex("localeFilters \\+= listOf\\((.*)\\)").find(File("build.gradle.kts").readText())!!.groupValues[1]
        assertEquals(known, kept.split(", ").map { it.trim('"') }.toSet())
    }

    /** Un texto escrito en el código saldría igual en los dos idiomas. */
    @Test
    fun ninguna_frase_esta_escrita_en_el_codigo() {
        val found = File("src/main/java").walk().filter { it.extension == "kt" && it.name !in ONLY_SPANISH }.flatMap { file ->
            val code = file.readText().replace(Regex("/\\*.*?\\*/", RegexOption.DOT_MATCHES_ALL), "").lines().map { it.replace(Regex("(^|\\s)//.*"), "") }
            code.filter { line -> NOT_SHOWN.none { it in line } }.flatMap { line ->
                Regex("\"((?:[^\"\\\\]|\\\\.)*)\"").findAll(line).map { it.groupValues[1] }.filter { PHRASE.containsMatchIn(it) || SPANISH.containsMatchIn(it) }
            }.map { "${file.name}: $it" }
        }
        assertEquals(emptyList<String>(), found.toList())
    }

    private companion object {
        /** Letras que el inglés no usa, y palabras que delatan una frase a medio traducir. */
        val SPANISH = Regex("[áéíóúüñ¿¡«»]|\\b(el|la|los|las|un|una|de|con|sin|que|para|por|tu|su|este|esta|celular)\\b", RegexOption.IGNORE_CASE)
        val ENGLISH = Regex("\\b(the|your|you|it|is|and|with|from|phone|this|that)\\b", RegexOption.IGNORE_CASE)

        /** Dos palabras seguidas. */
        val PHRASE = Regex("\\p{L}{2,} \\p{L}{2,}")

        /** El informe es para quien arregla la app, y va siempre en español. */
        val ONLY_SPANISH = setOf("Report.kt")

        /** Lo que va al registro, a un fallo o a una herramienta. */
        val NOT_SHOWN = listOf("Log.", "Exception(", "VideoProblem(", "label = ", "ofPattern(")
    }
}
