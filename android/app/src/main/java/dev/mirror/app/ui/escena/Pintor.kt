package dev.mirror.app.ui.escena

import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.util.SparseArray
import androidx.annotation.DrawableRes
import androidx.compose.ui.graphics.toArgb
import androidx.core.graphics.createBitmap
import androidx.core.graphics.withTranslation
import dev.mirror.app.R
import java.lang.ref.WeakReference
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.stream.Collectors
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.sqrt

/** Las sombras van aparte, a media resolución y con [MARGEN] unidades de más por cada lado para que no se corten. */
internal enum class Sombra(val de: Pieza, @param:DrawableRes val clara: Int, @param:DrawableRes val oscura: Int) {
    PC(Pieza.PC, R.drawable.pieza_sombra_pc_clara, R.drawable.pieza_sombra_pc_oscura),
    CELULAR(Pieza.CELULAR, R.drawable.pieza_sombra_celular_clara, R.drawable.pieza_sombra_celular_oscura),
    ENCHUFE_IZQ(Pieza.ENCHUFE_IZQ, R.drawable.pieza_sombra_enchufe_izq_clara, R.drawable.pieza_sombra_enchufe_izq_oscura),
    ENCHUFE_DER(Pieza.ENCHUFE_DER, R.drawable.pieza_sombra_enchufe_der_clara, R.drawable.pieza_sombra_enchufe_der_oscura),
    CANDADO(Pieza.CANDADO_CUERPO, R.drawable.pieza_sombra_candado_clara, R.drawable.pieza_sombra_candado_oscura),
}

private const val MARGEN = 0.6f

/** Hacia dónde cae la sombra de una pieza, en unidades: ver `apoyada` en design/figuras/exportar.py. */
private const val CAE_X = 0.09f
private const val CAE_Y = 0.165f

/** Píxeles por unidad de las piezas guardadas. */
private const val RESOLUCION = 200f

/**
 * Las imágenes de la escena, al tamaño que hace falta para dibujarla a [u] píxeles por unidad. Las que ya
 * tenga otra escena no se leen dos veces, y al irse la última la memoria se libera sola.
 */
internal class Estante(private val recursos: Resources, u: Float) {
    private val reduccion = reduccionPara(u)
    private val imagenes = SparseArray<Bitmap>()

    /** A este tamaño se verían borrosas. */
    fun escasa(u: Float) = reduccionPara(u) < reduccion

    operator fun get(@DrawableRes imagen: Int): Bitmap? = imagenes[imagen]

    fun faltan(cuales: Collection<Int>): List<Int> = cuales.filter { imagenes[it] == null }

    /** Repartidas entre los procesadores: son unos milisegundos. En cualquier hilo. */
    fun lee(cuales: List<Int>): List<Pair<Int, Bitmap>> =
        cuales.parallelStream().map { it to compartida(it) }.collect(Collectors.toList())

    fun guarda(leidas: List<Pair<Int, Bitmap>>) {
        for ((imagen, bitmap) in leidas) imagenes[imagen] = bitmap
    }

    fun suelta(@DrawableRes imagen: Int) = imagenes.remove(imagen)

    private fun compartida(imagen: Int): Bitmap {
        val clave = imagen.toLong() * 16 + reduccion
        compartidas[clave]?.get()?.let { return it }
        val opciones = BitmapFactory.Options().apply {
            inScaled = false
            inSampleSize = reduccion
        }
        return BitmapFactory.decodeResource(recursos, imagen, opciones).also { compartidas[clave] = WeakReference(it) }
    }

    private companion object {
        val compartidas = ConcurrentHashMap<Long, WeakReference<Bitmap>>()

        fun reduccionPara(u: Float) = (RESOLUCION / u).toInt().coerceIn(1, 8).takeHighestOneBit()
    }
}

/**
 * Dibuja la escena tal como la tiene el motor, en unidades de figura: del tamaño se encarga el lienzo.
 * No crea objetos al dibujar.
 */
internal class Pintor(private val estante: Estante, private val oscuro: Boolean, private val sombra: Int, private val fuerza: Float) {
    private val pincel = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG or Paint.DITHER_FLAG).apply { strokeCap = Paint.Cap.ROUND }
    private val donde = RectF()
    private val tubo = Tubo()

    /** [techo]: la altura, en unidades, por encima de la que ya no se ve la escena. */
    fun pinta(lienzo: Canvas, motor: Motor, techo: Float) {
        cable(lienzo, motor)
        enchufe(lienzo, motor)
        figura(lienzo, motor.pc, MOLDE_PC, Sombra.PC)
        figura(lienzo, motor.phone, MOLDE_CELULAR, Sombra.CELULAR)
        cuentas(lienzo, motor)
        zetas(lienzo, motor, techo)
        if (motor.lock.shown) candado(lienzo, motor.lock)
    }

    fun imagen(cual: Sombra) = if (oscuro) cual.oscura else cual.clara

    // --- Piezas sueltas ---

    /** Centrada en ([x], [y]). [alto] la aplasta sin moverla del sitio. */
    private fun pieza(lienzo: Canvas, cual: Pieza, x: Float, y: Float, tamano: Float = 1f, alto: Float = 1f, opacidad: Float = 1f) {
        val bitmap = estante[cual.imagen] ?: return
        val ancho = cual.ancho * tamano / 2
        val mitad = cual.alto * tamano * alto / 2
        donde.set(x + cual.dx * tamano - ancho, y + cual.dy * tamano - mitad, x + cual.dx * tamano + ancho, y + cual.dy * tamano + mitad)
        pincel.alpha = (opacidad * 255).roundToInt()
        lienzo.drawBitmap(bitmap, null, donde, pincel)
    }

    private fun sombra(lienzo: Canvas, cual: Sombra) {
        val bitmap = estante[imagen(cual)] ?: return
        val pieza = cual.de
        val ancho = pieza.ancho / 2 + MARGEN
        val alto = pieza.alto / 2 + MARGEN
        donde.set(pieza.dx - ancho, pieza.dy - alto, pieza.dx + ancho, pieza.dy + alto)
        pincel.alpha = 255
        lienzo.drawBitmap(bitmap, null, donde, pincel)
    }

    /**
     * Una pieza que gira y se estira, con su sombra. La luz no gira con ella: la silueta de la sombra da la
     * vuelta, pero sigue cayendo hacia el mismo lado.
     */
    private inline fun colocada(
        lienzo: Canvas, x: Float, y: Float, giro: Float, ancho: Float, alto: Float, cual: Sombra, encima: () -> Unit,
    ) {
        val angulo = giro * GRADO
        lienzo.withTranslation(
            x + ancho * (CAE_X - CAE_X * cos(angulo) + CAE_Y * sin(angulo)),
            y + alto * (CAE_Y - CAE_X * sin(angulo) - CAE_Y * cos(angulo)),
        ) {
            rotate(giro)
            scale(ancho, alto)
            sombra(lienzo, cual)
        }
        lienzo.withTranslation(x, y) {
            rotate(giro)
            scale(ancho, alto)
            encima()
        }
    }

    // --- Las figuras ---

    private fun figura(lienzo: Canvas, figura: Figure, molde: Molde, sombra: Sombra) {
        val estira = figura.squash.at
        val escala = figura.scale.at
        colocada(lienzo, figura.x.at, figura.y.at, figura.turn.at, escala * (2 - estira), escala * estira, sombra) {
            // Si el cuerpo nuevo aún se está leyendo, sigue con el que tenía.
            if (figura.fade < 1f || estante[figura.body.imagen] == null) pieza(lienzo, figura.before, 0f, 0f)
            pieza(lienzo, figura.body, 0f, 0f, opacidad = figura.fade)
            val rasgos = RASGOS.getValue(figura.face)
            molde.luz?.let { pieza(lienzo, rasgos.luz, it[0], it[1]) }
            // Al entrar, la pantalla deja de ser una cara.
            val visible = (1 - (escala - 1.03f) * 9).coerceIn(0f, 1f)
            if (visible > 0f) cara(lienzo, figura, molde, rasgos, visible)
        }
    }

    private fun cara(lienzo: Canvas, figura: Figure, molde: Molde, rasgos: Rasgos, visible: Float) {
        val x = figura.lookX.at
        val y = figura.lookY.at
        val k = molde.rasgos
        for (lado in -1..1 step 2) {
            pieza(lienzo, Pieza.MEJILLA, x + lado * molde.mejilla, y + molde.boca, k, opacidad = visible)
            val ojo = if (lado < 0) rasgos.izquierdo else rasgos.derecho
            val abierto = if (ojo == Pieza.OJO) figura.blink else 1f
            pieza(lienzo, ojo, x + lado * molde.ojoX + rasgos.mira * k, y + molde.ojoY, k, abierto, visible)
            if (rasgos.cejas) pieza(lienzo, if (lado < 0) Pieza.CEJA_IZQ else Pieza.CEJA_DER, x + lado * molde.ojoX, y + molde.ceja, k, opacidad = visible)
        }
        pieza(lienzo, rasgos.boca, x, y + molde.boca, k, opacidad = visible)
    }

    private fun enchufe(lienzo: Canvas, motor: Motor) {
        // La punta mira al PC.
        val izquierda = motor.side > 0
        colocada(
            lienzo, motor.plugX.at, motor.plugY.at, 0f, 1f, 1f, if (izquierda) Sombra.ENCHUFE_IZQ else Sombra.ENCHUFE_DER,
        ) { pieza(lienzo, if (izquierda) Pieza.ENCHUFE_IZQ else Pieza.ENCHUFE_DER, 0f, 0f) }
    }

    private fun candado(lienzo: Canvas, candado: Motor.Lock) {
        val escala = candado.scale.at
        if (escala <= 0f) return
        colocada(lienzo, candado.x.at, candado.y.at, candado.turn.at, escala, escala, Sombra.CANDADO) {
            val abierto = candado.bow.at
            lienzo.withTranslation(0f, -0.2f * abierto) {
                rotate(9f * abierto)
                pieza(lienzo, Pieza.CANDADO_ARCO, 0f, 0f)
            }
            pieza(lienzo, Pieza.CANDADO_CUERPO, 0f, 0f)
        }
    }

    // --- Lo que dura un instante ---

    /** Suben hasta deshacerse. Donde no hay sitio encima se deshacen antes: si no, se las vería cortadas. */
    private fun zetas(lienzo: Canvas, motor: Motor, techo: Float) {
        for (i in 0 until ZEDS) {
            val zeta = motor.zed(i) ?: continue
            val queda = zeta.y - Pieza.ZETA.alto / 2 * zeta.scale - techo
            lienzo.withTranslation(zeta.x, zeta.y) {
                rotate(zeta.turn)
                pieza(lienzo, Pieza.ZETA, 0f, 0f, zeta.scale, opacidad = zeta.alpha * (queda / 0.3f).coerceIn(0f, 1f))
            }
        }
    }

    /** Bolitas de arcilla: el canto oscuro, la cara y el punto de luz. */
    private fun cuentas(lienzo: Canvas, motor: Motor) {
        for (i in motor.beads.indices) {
            val cuenta = motor.beads[i]
            val r = cuenta.size * max(0f, 1 - cuenta.age / BEAD_LIFE)
            val color = COLORES_CUENTAS[cuenta.color]
            circulo(lienzo, conOpacidad(sombra, fuerza), cuenta.x + 0.35f * r, cuenta.y + 0.7f * r, r)
            circulo(lienzo, mezcla(color, sombra, 0.32f), cuenta.x, cuenta.y, r)
            circulo(lienzo, color, cuenta.x - 0.10f * r, cuenta.y - 0.14f * r, 0.84f * r)
            circulo(lienzo, BRILLO, cuenta.x - 0.32f * r, cuenta.y - 0.38f * r, 0.26f * r)
        }
    }

    private fun circulo(lienzo: Canvas, color: Int, x: Float, y: Float, radio: Float) {
        pincel.color = color
        lienzo.drawCircle(x, y, radio, pincel)
    }

    // --- El cable ---

    /** Un tubo: el borde hondo, la cara y la luz, cada una más estrecha y más hacia arriba a la izquierda. */
    private fun cable(lienzo: Canvas, motor: Motor) {
        val radio = motor.thick.at
        val vida = motor.life.at.coerceIn(0f, 1f)
        val claro = mezcla(QUIETO[0], VIVO[0], vida)
        val base = mezcla(QUIETO[1], VIVO[1], vida)
        val hondo = mezcla(QUIETO[2], VIVO[2], vida)
        tubo.sigue(motor)
        pincel.color = conOpacidad(sombra, fuerza)
        tubo.sombra(lienzo, pincel, motor.site, radio)
        tubo.capa(lienzo, pincel, hondo, radio, 0f, 0f)
        tubo.capa(lienzo, pincel, mezcla(hondo, base, 0.6f), radio * 0.93f, -0.012f, -0.018f)
        tubo.capa(lienzo, pincel, base, radio * 0.80f, -0.024f, -0.034f)
        // La luz se desvanece hacia los lados: en pasos tan finos que no se cuentan.
        for (i in 1..LUCES) {
            val t = i / LUCES.toFloat()
            tubo.capa(lienzo, pincel, mezcla(base, claro, t * t * (3 - 2 * t)), radio * (0.56f - 0.38f * t), -0.030f - 0.017f * t, -0.041f - 0.022f * t)
        }
    }
}

/** Cuánto se difumina la sombra del cable y hasta dónde llega desde su centro. */
private const val DIFUSA = 0.1f
internal fun alcanceDeSombra(radio: Float) = radio + 2.4f * DIFUSA

/** Lo que el mapa de esa sombra se sale del sitio: flojo, el cable cuelga por debajo de él. Sin esto se vería cortada. */
internal const val BORDE_CABLE = 1f

/** El recorrido del cable, hecho de círculos muy juntos: así puede engordar por donde pasa un bulto. */
private class Tubo {
    private val puntos = FloatArray(2 * PUNTOS)

    /** Cuánto engorda en cada punto. */
    private val bulto = FloatArray(PUNTOS)
    private var abultado = false

    /** Una curva suave que pasa por los nudos de la cuerda. */
    fun sigue(motor: Motor) {
        val ultimo = Cable.NUDOS - 1
        for (i in 0 until ultimo) {
            val antes = max(0, i - 1)
            val despues = min(ultimo, i + 2)
            for (j in 0 until TRAMOS) {
                val s = j / TRAMOS.toFloat()
                val punto = 2 * (i * TRAMOS + j)
                puntos[punto] = curva(motor.knotX[antes], motor.knotX[i], motor.knotX[i + 1], motor.knotX[despues], s)
                puntos[punto + 1] = curva(motor.knotY[antes], motor.knotY[i], motor.knotY[i + 1], motor.knotY[despues], s)
            }
        }
        abultado = motor.bulges.isNotEmpty()
        for (i in 0 until PUNTOS) {
            var suma = 1f
            for (k in motor.bulges.indices) {
                val lejos = (i / PUNTOS.toFloat() - motor.bulges[k].at) / Cable.BULTO_ANCHO
                if (abs(lejos) < 3) suma += Cable.BULTO_ALTO * exp(-lejos * lejos)
            }
            bulto[i] = suma
        }
    }

    private fun curva(a: Float, b: Float, c: Float, d: Float, s: Float) =
        0.5f * (2 * b + (c - a) * s + (2 * a - 5 * b + 4 * c - d) * s * s + (3 * b - a - 3 * c + d) * s * s * s)

    fun capa(lienzo: Canvas, pincel: Paint, color: Int, radio: Float, dx: Float, dy: Float) {
        pincel.color = color
        pincel.strokeWidth = 2 * radio
        lienzo.translate(dx, dy)
        lienzo.drawPoints(puntos, pincel)
        if (abultado) for (i in 0 until PUNTOS) {
            if (bulto[i] > 1.01f) lienzo.drawCircle(puntos[2 * i], puntos[2 * i + 1], radio * bulto[i], pincel)
        }
        lienzo.translate(-dx, -dy)
    }

    // --- Su sombra ---

    /**
     * Difuminarla de verdad en cada cuadro costaría más que todo lo demás. Como es difusa, basta con
     * calcularla a poca resolución: cada punto del cable deja su mancha, y donde se juntan queda la más oscura.
     */
    private var mapa: Bitmap? = null
    private lateinit var manchas: ByteArray
    private lateinit var hoja: ByteBuffer
    private val perfil = ByteArray(NIVELES + 1)
    private var perfilDe = 0f
    private val donde = RectF()

    fun sombra(lienzo: Canvas, pincel: Paint, sitio: Sitio, radio: Float) {
        val mapa = mapa ?: createBitmap(
            // En múltiplos de 8 las filas no llevan relleno.
            ((sitio.ancho + 2 * BORDE_CABLE) * FINURA / 8).toInt() * 8, ((sitio.alto + 2 * BORDE_CABLE) * FINURA).toInt(), Bitmap.Config.ALPHA_8,
        ).also {
            mapa = it
            manchas = ByteArray(it.width * it.height)
            hoja = ByteBuffer.wrap(manchas)
        }
        val alcance = alcanceDeSombra(radio)
        if (abs(radio - perfilDe) > 0.001f) {
            perfilDe = radio
            for (i in 0..NIVELES) {
                val lejos = alcance * sqrt(i / NIVELES.toFloat())
                val sombra = hasta((lejos + radio) / DIFUSA) - hasta((lejos - radio) / DIFUSA)
                perfil[i] = (255 * sombra * min(1f, (NIVELES - i) / 6f)).toInt().toByte()
            }
        }
        manchas.fill(0)
        for (i in 0 until PUNTOS step 2) mancha(puntos[2 * i], puntos[2 * i + 1], alcance * bulto[i], mapa.width, mapa.height)
        hoja.rewind()
        mapa.copyPixelsFromBuffer(hoja)
        donde.set(0f, 0f, mapa.width / FINURA, mapa.height / FINURA)
        donde.offset(CAE_X - BORDE_CABLE, CAE_Y - BORDE_CABLE)
        lienzo.drawBitmap(mapa, null, donde, pincel)
    }

    private fun mancha(x: Float, y: Float, alcance: Float, ancho: Int, alto: Int) {
        // El centro de cada píxel queda a medio píxel de su esquina.
        val cx = (x + BORDE_CABLE) * FINURA - 0.5f
        val cy = (y + BORDE_CABLE) * FINURA - 0.5f
        val r = alcance * FINURA
        val nivel = NIVELES / (r * r)
        for (py in max(0, ceil(cy - r).toInt())..min(alto - 1, floor(cy + r).toInt())) {
            for (px in max(0, ceil(cx - r).toInt())..min(ancho - 1, floor(cx + r).toInt())) {
                val cerca = ((px - cx) * (px - cx) + (py - cy) * (py - cy)) * nivel
                if (cerca >= NIVELES) continue
                val valor = perfil[cerca.toInt()]
                val i = py * ancho + px
                if (valor.toInt() and 0xFF > manchas[i].toInt() and 0xFF) manchas[i] = valor
            }
        }
    }

    /** Qué parte de una sombra difuminada queda a este lado, en desviaciones. */
    private fun hasta(z: Float) = 1 / (1 + exp(-1.702f * z))

    private companion object {
        /** Puntos entre nudo y nudo. */
        const val TRAMOS = 7
        const val PUNTOS = (Cable.NUDOS - 1) * TRAMOS

        /** De la sombra: los píxeles por unidad con que se calcula. */
        const val FINURA = 18f
        const val NIVELES = 96
    }
}

/** Capas de la luz del cable. */
private const val LUCES = 6

private const val GRADO = (Math.PI / 180).toFloat()
private val VIVO = IntArray(3) { Cable.vivo[it].toArgb() }
private val QUIETO = IntArray(3) { Cable.quieto[it].toArgb() }
private val COLORES_CUENTAS = IntArray(CUENTAS.size) { CUENTAS[it].toArgb() }
private const val BRILLO = 0x99FFFFFF.toInt()

private fun conOpacidad(color: Int, opacidad: Float) = color and 0xFFFFFF or ((opacidad * 255).roundToInt() shl 24)

private fun mezcla(a: Int, b: Int, t: Float): Int {
    fun canal(bits: Int): Int {
        val desde = a shr bits and 0xFF
        return (desde + ((b shr bits and 0xFF) - desde) * t).roundToInt() shl bits
    }
    return 0xFF shl 24 or canal(16) or canal(8) or canal(0)
}
