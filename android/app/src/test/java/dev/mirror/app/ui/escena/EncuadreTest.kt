package dev.mirror.app.ui.escena

import dev.mirror.app.core.Link
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EncuadreTest {
    /** El cable en todas sus formas, ya quieto. */
    private val cables = listOf(VERTICAL, HORIZONTAL).associateWith { sitio ->
        Link.entries.flatMap { enlace -> listOf(Cara.DESPIERTO, Cara.DORMIDO).map { Motor(sitio, Wish(it, Cara.DESPIERTO, enlace, false)) { 0.5f } } }
    }

    /** Hasta dónde llega, con su grosor, en el peor de los estados. */
    private val fondo = cables.mapValues { (_, motores) -> motores.maxOf { it.knotY.max() + it.thick.at } }

    @Test
    fun las_figuras_y_su_cable_caben_en_cualquier_tamano() {
        for (ancho in 120..2600 step 80) for (alto in 90..2400 step 70) {
            val e = encuadrar(ancho.toFloat(), alto.toFloat())
            val donde = "$ancho x $alto"
            val sitio = e.sitio
            // La parte visible de cada cuerpo; el lienzo de la pieza lleva margen.
            val izquierda = minOf(sitio.pcX - 1.8f, sitio.celularX - 0.83f)
            val derecha = maxOf(sitio.pcX + 1.8f, sitio.celularX + 0.93f)
            assertTrue(donde, e.x + izquierda * e.u >= 0 && e.x + derecha * e.u <= ancho)
            assertTrue(donde, e.y + (sitio.pcY - 1.3f) * e.u >= 0 && e.y + fondo.getValue(sitio) * e.u <= alto)
        }
    }

    /** Se calcula en un mapa con su tamaño: lo que quedara fuera se vería cortado en línea recta. */
    @Test
    fun la_sombra_del_cable_no_se_corta() {
        for ((sitio, motores) in cables) for (motor in motores) {
            val alcance = alcanceDeSombra(motor.thick.at)
            val donde = "${motor.now}"
            assertTrue(donde, motor.knotX.min() - alcance >= -BORDE_CABLE && motor.knotX.max() + alcance <= sitio.ancho + BORDE_CABLE)
            assertTrue(donde, motor.knotY.min() - alcance >= -BORDE_CABLE && motor.knotY.max() + alcance <= sitio.alto + BORDE_CABLE)
        }
    }

    @Test
    fun una_sobre_otra_salvo_que_sobre_ancho() {
        assertEquals("inicio", VERTICAL, encuadrar(1080f, 1400f).sitio)
        assertEquals("inicio con mucho texto debajo", VERTICAL, encuadrar(411f, 200f).sitio)
        assertEquals("inicio tumbado", VERTICAL, encuadrar(1100f, 870f).sitio)
        assertEquals("tarjeta del corte", HORIZONTAL, encuadrar(250f, 100f).sitio)
        // En un celular de pie el PC manda: ocupa más de la mitad del ancho.
        assertTrue(3.6f * encuadrar(1080f, 1400f).u > 540)
    }
}
