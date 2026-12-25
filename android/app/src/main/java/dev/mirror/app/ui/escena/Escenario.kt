package dev.mirror.app.ui.escena

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.unit.IntSize
import kotlin.math.min

/** Cómo cabe un [Sitio] en un área: [u] píxeles por unidad, desde ([x], [y]). */
internal class Encuadre(val sitio: Sitio, val u: Float, val x: Float, val y: Float)

internal class Marco {
    var u = 0f
    var x = 0f
    var y = 0f

    /** Entre [a] y [b]; con [parte] en 0, el primero. */
    fun entre(a: Marco, b: Marco, parte: Float) = pon(a.u + (b.u - a.u) * parte, a.x + (b.x - a.x) * parte, a.y + (b.y - a.y) * parte)

    fun pon(u: Float, x: Float, y: Float) {
        this.u = u
        this.x = x
        this.y = y
    }
}

/**
 * Una figura sobre otra o, si el área es muy ancha, una junto a otra. El cable, flojo, cuelga más abajo de lo
 * que mide el sitio, y arriba hace falta algo de aire para los saltos.
 */
internal fun encuadrar(ancho: Float, alto: Float): Encuadre {
    val sitio = if (ancho > alto * 2.45f) HORIZONTAL else VERTICAL
    val u = min(ancho / sitio.ancho, alto / (AIRE + sitio.alto + CUELGA))
    return Encuadre(sitio, u, (ancho - sitio.ancho * u) / 2, min((alto - sitio.alto * u) / 2, alto - (sitio.alto + CUELGA) * u))
}

private const val AIRE = 0.2f
private const val CUELGA = 0.45f

/**
 * Las figuras son las mismas en toda la app: la escena de una pantalla sigue donde la dejó la anterior,
 * aunque sea de otra actividad. Manda la última que salió a la vista; si otra se ve aún, enseña lo mismo.
 * Todo en el hilo de la interfaz.
 */
internal class Escenario private constructor(private val sitio: Sitio, primero: Wish) {
    val motor = Motor(sitio, primero)

    /** Cambia con cada cuadro: leerlo al dibujar basta para volver a dibujarse. */
    var cuadro by mutableIntStateOf(0)

    /** Dónde se está viendo, en píxeles de la raíz, y lo que mide esa raíz. Lo pone la que manda. */
    val marco = Marco()
    var raiz = IntSize.Zero
    private val escenas = ArrayList<EscenaEstado>()

    val manda: EscenaEstado get() = escenas.last()

    /** Devuelve si no mandaba ya. */
    fun toma(escena: EscenaEstado): Boolean {
        if (escenas.lastOrNull() === escena) return false
        escenas.remove(escena)
        escenas += escena
        return true
    }

    /** Si mandaba, vuelve a mandar la que estuviera antes. */
    fun deja(escena: EscenaEstado) {
        val mandaba = manda === escena
        escenas.remove(escena)
        if (escenas.isEmpty()) vacioDesde = SystemClock.uptimeMillis() else if (mandaba) manda.sigue()
    }

    /** Entre que se va una pantalla y llega la que la sustituye puede no haber ninguna. */
    private var vacioDesde = 0L
    private val vigente get() = escenas.isNotEmpty() || SystemClock.uptimeMillis() - vacioDesde in 0..RELEVO_MS

    companion object {
        private const val RELEVO_MS = 500
        private val abiertos = ArrayList<Escenario>(2)

        /** El que haya, con las figuras como estén; si no hay ninguno, uno nuevo que empieza por [primero]. */
        fun abre(sitio: Sitio, primero: Wish): Escenario {
            abiertos.removeAll { !it.vigente }
            return abiertos.find { it.sitio === sitio } ?: Escenario(sitio, primero).also(abiertos::add)
        }

        /** Lo último que se contó en la pantalla que hay, o en la que acaba de irse. */
        val contado: Wish? get() = abiertos.lastOrNull { it.vigente }?.motor?.now
    }
}
