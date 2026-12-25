package dev.mirror.app.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class KeysTest {
    @Test
    fun el_bloque_principal_coincide_con_el_del_pc() {
        // KEY_A, KEY_SEMICOLON (la ñ en un teclado español), KEY_102ND (< y >) y F11.
        assertEquals(listOf(0x1E, 0x27, 0x56, 0x57), listOf(30, 39, 86, 87).map(Keys::fromLinux))
        assertEquals(Keys.functions, listOf(59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88).map(Keys::fromLinux))
    }

    @Test
    fun las_extendidas_llevan_su_prefijo() {
        // Flechas, AltGr, Intro numérico, Windows y Menú.
        val linux = listOf(103, 105, 106, 108, 100, 96, 125, 127)
        assertEquals(
            listOf(0xE048, 0xE04B, 0xE04D, 0xE050, 0xE038, 0xE01C, 0xE05B, 0xE05D),
            linux.map(Keys::fromLinux),
        )
    }

    @Test
    fun todo_lo_que_sale_lo_acepta_el_pc_y_nada_se_repite() {
        // Volumen y encendido se quedan en el celular; Pausa no tiene un código que el PC admita.
        for (own in listOf(0, 84, 113, 114, 115, 116, 119, 142)) assertNull("$own", Keys.fromLinux(own))
        val codes = (0..600).mapNotNull(Keys::fromLinux)
        assertTrue(codes.all { it and 0xFF in 0x01..0x7F && it shr 8 in listOf(0x00, 0xE0) })
        assertEquals(codes.size, codes.distinct().size)
        assertTrue(codes.size > 110)
    }
}
