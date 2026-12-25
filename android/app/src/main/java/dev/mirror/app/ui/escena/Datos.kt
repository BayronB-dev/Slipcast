// Generado desde design/escena.json. No editar a mano.
package dev.mirror.app.ui.escena

import androidx.annotation.DrawableRes
import androidx.compose.ui.graphics.Color
import dev.mirror.app.R

/** Una imagen suelta de arcilla: cuánto mide su lienzo y dónde queda respecto al centro de la pieza. */
internal enum class Pieza(@param:DrawableRes val imagen: Int, val ancho: Float, val alto: Float, val dx: Float, val dy: Float) {
    PC(R.drawable.pieza_pc, 3.9f, 3.7f, 0f, 0.4f),
    PC_DORMIDO(R.drawable.pieza_pc_dormido, 3.9f, 3.7f, 0f, 0.4f),
    PC_AUSENTE(R.drawable.pieza_pc_ausente, 3.9f, 3.7f, 0f, 0.4f),
    CELULAR(R.drawable.pieza_celular, 2.1f, 3.4f, 0f, 0.12f),
    CELULAR_DORMIDO(R.drawable.pieza_celular_dormido, 2.1f, 3.4f, 0f, 0.12f),
    CELULAR_AUSENTE(R.drawable.pieza_celular_ausente, 2.1f, 3.4f, 0f, 0.12f),
    OJO(R.drawable.pieza_ojo, 0.5f, 0.6f, 0f, 0f),
    OJO_FELIZ(R.drawable.pieza_ojo_feliz, 0.6f, 0.5f, 0f, 0f),
    OJO_CERRADO(R.drawable.pieza_ojo_cerrado, 0.6f, 0.5f, 0f, 0f),
    CEJA_IZQ(R.drawable.pieza_ceja_izq, 0.5f, 0.34f, 0f, 0f),
    CEJA_DER(R.drawable.pieza_ceja_der, 0.5f, 0.34f, 0f, 0f),
    BOCA_SONRISA(R.drawable.pieza_boca_sonrisa, 0.6f, 0.5f, 0f, 0f),
    BOCA_ABIERTA(R.drawable.pieza_boca_abierta, 0.6f, 0.5f, 0f, 0f),
    BOCA_O(R.drawable.pieza_boca_o, 0.6f, 0.5f, 0f, 0f),
    BOCA_TRISTE(R.drawable.pieza_boca_triste, 0.6f, 0.5f, 0f, 0f),
    BOCA_RECTA(R.drawable.pieza_boca_recta, 0.6f, 0.5f, 0f, 0f),
    BOCA_BOSTEZO(R.drawable.pieza_boca_bostezo, 0.6f, 0.5f, 0f, 0f),
    MEJILLA(R.drawable.pieza_mejilla, 0.44f, 0.34f, 0f, 0f),
    LUZ(R.drawable.pieza_luz, 0.26f, 0.26f, 0f, 0f),
    LUZ_APAGADA(R.drawable.pieza_luz_apagada, 0.26f, 0.26f, 0f, 0f),
    LUZ_AMBAR(R.drawable.pieza_luz_ambar, 0.26f, 0.26f, 0f, 0f),
    LUZ_CORAL(R.drawable.pieza_luz_coral, 0.26f, 0.26f, 0f, 0f),
    ENCHUFE_IZQ(R.drawable.pieza_enchufe_izq, 0.9f, 0.6f, -0.06f, 0f),
    ENCHUFE_DER(R.drawable.pieza_enchufe_der, 0.9f, 0.6f, 0.06f, 0f),
    CANDADO_ARCO(R.drawable.pieza_candado_arco, 1.9f, 1.9f, 0f, 0f),
    CANDADO_CUERPO(R.drawable.pieza_candado_cuerpo, 1.9f, 1.9f, 0f, 0f),
    ZETA(R.drawable.pieza_zeta, 0.8f, 0.8f, 0f, 0f),
}

/** Cómo está cada figura. Lo que se ve en cada caso: ver [Rasgos]. */
enum class Cara { DESPIERTO, FELIZ, DORMIDO, DESPERTANDO, AUSENTE, PREOCUPADO, ASOMBRADO, BOSTEZA, BLOQUEADO }

internal class Rasgos(val cuerpoPc: Pieza, val cuerpoCelular: Pieza, val izquierdo: Pieza, val derecho: Pieza, val boca: Pieza, val luz: Pieza, val cejas: Boolean, val mira: Float)

internal val RASGOS = mapOf(
    Cara.DESPIERTO to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO, Pieza.OJO, Pieza.BOCA_SONRISA, Pieza.LUZ, false, 0f),
    Cara.FELIZ to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO_FELIZ, Pieza.OJO_FELIZ, Pieza.BOCA_ABIERTA, Pieza.LUZ, false, 0f),
    Cara.DORMIDO to Rasgos(Pieza.PC_DORMIDO, Pieza.CELULAR_DORMIDO, Pieza.OJO_CERRADO, Pieza.OJO_CERRADO, Pieza.BOCA_O, Pieza.LUZ_APAGADA, false, 0f),
    Cara.DESPERTANDO to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO, Pieza.OJO_CERRADO, Pieza.BOCA_BOSTEZO, Pieza.LUZ_AMBAR, false, 0f),
    Cara.AUSENTE to Rasgos(Pieza.PC_AUSENTE, Pieza.CELULAR_AUSENTE, Pieza.OJO, Pieza.OJO, Pieza.BOCA_RECTA, Pieza.LUZ_APAGADA, false, 0.1f),
    Cara.PREOCUPADO to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO, Pieza.OJO, Pieza.BOCA_TRISTE, Pieza.LUZ_CORAL, true, 0f),
    Cara.ASOMBRADO to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO, Pieza.OJO, Pieza.BOCA_O, Pieza.LUZ_AMBAR, false, 0f),
    Cara.BOSTEZA to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO_CERRADO, Pieza.OJO_CERRADO, Pieza.BOCA_BOSTEZO, Pieza.LUZ_AMBAR, false, 0f),
    Cara.BLOQUEADO to Rasgos(Pieza.PC, Pieza.CELULAR, Pieza.OJO_CERRADO, Pieza.OJO_CERRADO, Pieza.BOCA_SONRISA, Pieza.LUZ, false, 0f),
)

/** Dónde va cada cosa sobre una figura, desde su centro. [pantalla]: ancho, alto, centro y radio de sus esquinas. */
internal class Molde(val rasgos: Float, val ojoX: Float, val ojoY: Float, val ceja: Float, val boca: Float, val mejilla: Float, val luz: FloatArray?, val pantalla: FloatArray, val cable: Float)

internal val MOLDE_PC = Molde(1f, 0.525f, -0.298f, -0.646f, 0.043f, 0.852f, floatArrayOf(1.32f, 0.98f), floatArrayOf(3f, 1.78f, 0f, -0.17f, 0.3f), 0f)
internal val MOLDE_CELULAR = Molde(0.704f, 0.25f, -0.21f, -0.455f, 0.03f, 0.42f, null, floatArrayOf(1.28f, 2.42f, 0f, 0f, 0.28f), 1.45f)

internal class Holgura(val local: Float, val directo: Float, val rele: Float, val flojo: Float)

/** Cómo se colocan las dos figuras. [lado]: por qué lado del PC entra el cable, 1 a la derecha y -1 a la izquierda. */
internal class Sitio(val ancho: Float, val alto: Float, val pcX: Float, val pcY: Float, val celularX: Float, val celularY: Float, val lado: Int, val holgura: Holgura)

internal val VERTICAL = Sitio(6.65f, 5.35f, 2.12f, 1.42f, 5.53f, 2.92f, 1, Holgura(1.62f, 1.78f, 1.95f, 2f))
internal val HORIZONTAL = Sitio(11.4f, 4.35f, 8.35f, 1.42f, 2.75f, 1.66f, -1, Holgura(1.1f, 1.16f, 1.22f, 1.25f))

internal object Cable {
    const val NUDOS = 22
    const val MINIMO = 1.7f
    const val GRAVEDAD = 24f
    const val FRENO = 0.965f
    const val VUELTAS = 14
    const val BULTO_ALTO = 0.85f
    const val BULTO_ANCHO = 0.035f
    const val PUERTO_X = 1.2f
    const val PUERTO_Y = 1.86f
    val radio = Holgura(0.118f, 0.1f, 0.078f, 0.1f)
    /** Claro, base y hondo. */
    val vivo = listOf(Color(0xFFBAF0E0), Color(0xFF70CBB2), Color(0xFF42A08A))
    val quieto = listOf(Color(0xFFE8E4F6), Color(0xFFBEB8D6), Color(0xFF948CB4))
}

internal val CUENTAS = listOf(Color(0xFF74CDB6), Color(0xFFF9D58C), Color(0xFFF28C98), Color(0xFFFBF5EA), Color(0xFFA9C0F6))

/** Dureza y freno de cada muelle. */
internal object Tension {
    val X = 130f to 15f
    val Y = 170f to 13f
    val ESCALA = 120f to 17f
    val APLASTA = 420f to 16f
    val GIRO = 150f to 13f
    val MIRADA = 120f to 16f
    val ENCHUFE = 150f to 15f
    val ENCHUFAR = 420f to 26f
    val HOLGURA = 60f to 13f
    val VIDA = 60f to 14f
    val CANDADO_X = 150f to 17f
    val CANDADO_Y = 150f to 15f
    val CANDADO_ESCALA = 170f to 14f
    val CANDADO_ARCO = 260f to 13f
    val CANDADO_GIRO = 160f to 11f
}
