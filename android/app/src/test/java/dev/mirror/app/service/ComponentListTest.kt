package dev.mirror.app.service

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ComponentListTest {
    private val mine = "dev.mirror.app/.control.InputService"
    private val mineLong = "dev.mirror.app/dev.mirror.app.control.InputService"
    private val other = "com.google.android.marvin.talkback/.TalkBackService"

    @Test
    fun se_anade_sin_quitar_las_demas() {
        assertEquals("$other:$mine", ComponentList.add(other, mine))
        assertEquals(mine, ComponentList.add(null, mine))
        assertEquals(mine, ComponentList.add("", mine))
    }

    @Test
    fun no_se_repite_aunque_este_escrita_de_la_otra_forma() {
        assertEquals("$mineLong:$other", ComponentList.add("$mineLong:$other", mine))
        assertTrue(ComponentList.contains("$other:$mineLong", mine))
        assertFalse(ComponentList.contains("$other:dev.mirror.app/.control.InputServiceViejo", mine))
    }

    /** Como la escribe Android hoy: el identificador de Slipcast no es el paquete de sus clases, y no se abrevia. */
    @Test
    fun la_de_slipcast_va_siempre_entera() {
        val ours = "com.getslipcast.app/dev.mirror.app.control.InputService"
        assertEquals("$mine:$ours", ComponentList.add(mine, ours))
        assertFalse("la app de antes es otra", ComponentList.contains(mine, ours))
        assertEquals(mine, ComponentList.remove("$mine:$ours", ours))
    }

    @Test
    fun quitarla_deja_las_demas_como_estaban() {
        assertEquals(other, ComponentList.remove("$mineLong:$other", mine))
        assertEquals("", ComponentList.remove(mine, mine))
    }

    @Test
    fun los_teclados_conservan_sus_idiomas() {
        val keyboards = "com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME;-921088104;529847764"
        val ours = "dev.mirror.app/.control.RemoteIme"
        assertEquals("$keyboards:$ours", ComponentList.add(keyboards, ours))
        assertTrue(ComponentList.contains("$ours;12345:$keyboards", ours))
        assertEquals(keyboards, ComponentList.remove("$ours;12345:$keyboards", ours))
    }
}
