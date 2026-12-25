// Generado desde design/tokens.json. No editar a mano.
package dev.mirror.app.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
data class Paleta(
    val mesa: Color,
    val mesa1: Color,
    val mesa2: Color,
    val mesa3: Color,
    val mesa4: Color,
    val hoja: Color,
    val velada: Color,
    val hundido: Color,
    val tinta: Color,
    val tintaSuave: Color,
    val linea: Color,
    val pc: Color,
    val celular: Color,
    val encendido: Color,
    val dormido: Color,
    val ausente: Color,
    val error: Color,
    val crema: Color,
    val sombra: Color,
    val fuerzaSombra: Float,
)

object Tokens {
    val claro = Paleta(
        mesa = Color(0xFFF4EBF3),
        mesa1 = Color(0xFFFFF6E6),
        mesa2 = Color(0xFFFBE9EC),
        mesa3 = Color(0xFFE9E1F6),
        mesa4 = Color(0xFFD5E3F8),
        hoja = Color(0xFFFCF8FB),
        velada = Color(0x8CFFFFFF),
        hundido = Color(0xFFE3DAEC),
        tinta = Color(0xFF33315A),
        tintaSuave = Color(0xFF5C597E),
        linea = Color(0xFFDCD2E6),
        pc = Color(0xFF7B9BEC),
        celular = Color(0xFFF8A272),
        encendido = Color(0xFF74CDB6),
        dormido = Color(0xFFAB9CE3),
        ausente = Color(0xFFC4C1D6),
        error = Color(0xFFF28C98),
        crema = Color(0xFFFBF5EA),
        sombra = Color(0xFF544A8C),
        fuerzaSombra = 0.3f,
    )
    val oscuro = Paleta(
        mesa = Color(0xFF2A2743),
        mesa1 = Color(0xFF37324E),
        mesa2 = Color(0xFF2D2A45),
        mesa3 = Color(0xFF252540),
        mesa4 = Color(0xFF20263F),
        hoja = Color(0xFF37334F),
        velada = Color(0x12FFFFFF),
        hundido = Color(0xFF1D1B2E),
        tinta = Color(0xFFF1EEFA),
        tintaSuave = Color(0xFFB3AFCE),
        linea = Color(0xFF48446A),
        pc = Color(0xFF7B9BEC),
        celular = Color(0xFFF8A272),
        encendido = Color(0xFF74CDB6),
        dormido = Color(0xFFAB9CE3),
        ausente = Color(0xFF8F8BAA),
        error = Color(0xFFF28C98),
        crema = Color(0xFFFBF5EA),
        sombra = Color(0xFF060412),
        fuerzaSombra = 0.58f,
    )
    val sobreColor = Color(0xFF2A2851)

    object Volumen {
        val ficha = 4.dp
        val boton = 7.dp
    }

    /** Proporciones respecto al volumen; ver `Modifier.arcilla`. */
    object Arcilla {
        const val RADIO = 3.7f
        const val DEGRADADO_ACLARAR = 0.085f
        const val DEGRADADO_OSCURECER = 0.05f
        const val FILO_X = 0f
        const val FILO_Y = 0.21f
        const val FILO_DESENFOQUE = 0.21f
        const val FILO_OPACIDAD = 0.55f
        const val BRILLO_X = 0.43f
        const val BRILLO_Y = 0.57f
        const val BRILLO_DESENFOQUE = 1f
        const val BRILLO_ACLARAR = 0.15f
        const val BRILLO_OPACIDAD = 0.75f
        const val HUECO_X = -0.43f
        const val HUECO_Y = -0.71f
        const val HUECO_DESENFOQUE = 1.29f
        const val HUECO_OSCURECER = 0.24f
        const val HUECO_OPACIDAD = 0.46f
        const val SOMBRA_X = 0.71f
        const val SOMBRA_Y = 1.43f
        const val SOMBRA_DESENFOQUE = 2.29f
        const val CONTACTO_X = 0.14f
        const val CONTACTO_Y = 0.29f
        const val CONTACTO_DESENFOQUE = 0.43f
    }

    object Radio {
        val hoja = 30.dp
        val fila = 22.dp
        val ficha = 16.dp
    }

    object Espacio {
        val e1 = 4.dp
        val e2 = 8.dp
        val e3 = 12.dp
        val e4 = 16.dp
        val e5 = 24.dp
        val e6 = 32.dp
        val e7 = 48.dp
    }

    object Texto {
        val tituloTamano = 30.sp
        val tituloAlto = 34.sp
        const val TITULO_PESO = 720
        val seccionTamano = 20.sp
        val seccionAlto = 26.sp
        const val SECCION_PESO = 680
        val botonTamano = 18.sp
        val botonAlto = 22.sp
        const val BOTON_PESO = 700
        val cuerpoTamano = 16.sp
        val cuerpoAlto = 24.sp
        const val CUERPO_PESO = 430
        val notaTamano = 14.sp
        val notaAlto = 20.sp
        const val NOTA_PESO = 450
    }

    object Movimiento {
        const val PULSAR_MS = 80
        const val SOLTAR_MS = 420
        const val APARECER_MS = 260
    }
}
