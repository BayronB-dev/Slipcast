package dev.mirror.app.service

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BrandTest {
    private val all = Brand.read(File("src/main/res/raw-es/marcas.json").readText())
    private val english = Brand.read(File("src/main/res/raw/marcas.json").readText())

    @Test
    fun cada_celular_se_reconoce_por_lo_que_dice_de_si_mismo() {
        for ((said, name) in listOf(
            ("samsung" to "samsung") to "samsung", ("Xiaomi" to "Redmi") to "xiaomi", ("Xiaomi" to "POCO") to "xiaomi",
            ("OnePlus" to "OnePlus") to "oppo", ("realme" to "realme") to "oppo", ("vivo" to "iQOO") to "vivo", ("HONOR" to "HONOR") to "honor",
            // Los de antes de separarse llevan los menús de Huawei.
            ("HUAWEI" to "HONOR") to "huawei",
            ("INFINIX" to "Infinix") to "transsion", ("motorola" to "motorola") to "motorola", ("Google" to "google") to "google",
            ("HMD Global" to "Nokia") to Brand.OTHER, ("" to "") to Brand.OTHER,
        )) assertEquals(name, Brand.name(all, said.first, said.second))
    }

    @Test
    fun un_motorola_y_un_pixel_ven_lo_de_siempre() {
        for (name in listOf("motorola", "google")) {
            val brand = Brand.pick(all, name, name)
            assertEquals(emptyList<String>(), brand.debugging)
            assertNull("ni se le dice que cierra las aplicaciones", brand.stay)
            assertNull(brand.windows)
            assertNull(brand.update)
        }
    }

    /** Los bloquea Android en cualquier marca, también en las que no tienen guía. */
    @Test
    fun a_todos_se_les_dan_los_pasos_para_desbloquear_un_permiso() {
        val general = all.getValue(Brand.OTHER).restricted
        assertEquals("intentarlo, permitirlo y volver a intentarlo", 3, general.size)
        assertTrue(general[1], general[1].contains("toca ⋮"))
        for (name in all.keys - "xiaomi") assertEquals(name, general, Brand.pick(all, name, "").restricted)
        val xiaomi = Brand.pick(all, "Xiaomi", "POCO").restricted
        assertEquals("cambia dónde está, no lo que se hace", listOf(3, general[2]), listOf(xiaomi.size, xiaomi[2]))
        assertTrue(xiaomi[1], xiaomi[1].contains("baja hasta el final"))
        assertNotEquals(general[1], xiaomi[1])
        assertTrue("en muchos celulares no está en la primera lista", general[0].contains("«Aplicaciones instaladas» o «descargadas»"))
        assertTrue(xiaomi[0], xiaomi[0].contains("«Aplicaciones descargadas»"))
        assertTrue("en un Samsung puede no estar en ese menú", general[1].contains("o baja hasta el final"))
        for (step in listOf(general[1], xiaomi[1])) {
            assertTrue(step, step.contains("«Permitir configuración restringida»"))
            // Android solo enseña esa opción después de haberlo intentado.
            assertTrue(step, step.contains("intenta activarlo primero"))
        }
    }

    @Test
    fun a_quien_tiene_guia_no_le_falta_nada_de_lo_que_ensena_la_app() {
        for ((name, brand) in all - "motorola" - "google") {
            assertTrue(name, brand.debugging.size in 2..3)
            assertNotNull(name, brand.stay)
        }
        assertEquals(listOf("xiaomi"), all.filterValues { it.windows != null }.keys.toList())
        assertTrue(all.getValue("samsung").update!!.contains("toca Actualizar"))
    }

    /** Lo mismo en los dos idiomas: las mismas marcas, las mismas pantallas y tantos pasos en uno como en otro. */
    @Test
    fun en_ingles_dice_lo_mismo() {
        fun shape(brands: Map<String, Brand>) = brands.mapValues { (_, it) ->
            listOf(it.makers, it.debugging.size, it.restricted.size, it.stay?.doors, it.windows?.doors, it.update != null)
        }
        assertEquals(shape(all), shape(english))
        val general = Brand.pick(english, "samsung", "").restricted
        val xiaomi = Brand.pick(english, "Xiaomi", "").restricted
        for (step in listOf(general[1], xiaomi[1])) assertTrue(step, step.contains("“Allow restricted settings”"))
        // El lector de pantalla dice «los tres puntos» en lugar de ese signo.
        assertTrue(general[1], general[1].contains("tap ⋮"))
        assertTrue(english.getValue("samsung").update!!.contains("tap Update"))
    }

    @Test
    fun cada_pantalla_dice_como_abrirse() {
        val doors = all.values.flatMap { it.stay?.doors.orEmpty() + it.windows?.doors.orEmpty() }
        assertEquals(9, doors.size)
        for (door in doors) assertTrue("$door", door.action != null || door.pkg != null && door.activity != null)
    }
}
