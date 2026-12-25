package dev.mirror.app.ui.escena

import android.content.res.Resources
import android.graphics.Canvas
import androidx.compose.foundation.layout.Spacer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.unit.IntSize
import androidx.core.graphics.withTranslation
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.mirror.app.core.Link
import dev.mirror.app.ui.theme.LocalMovimiento
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Paleta
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** Lo que una pantalla puede pedirle a la escena, además de decirle cómo están las cosas. */
@Stable
class EscenaEstado internal constructor() {
    /** Dónde está el icono del candado, en coordenadas de la raíz: de ahí sale al bloquear y ahí vuelve. */
    var sitioCandado: Rect? by mutableStateOf(null)

    /** El candado está fuera de su botón: allí se ve el hueco. */
    var candadoFuera: Boolean by mutableStateOf(false)
        internal set

    /** Algo que se pidió viaja del celular al PC por dentro del cable. */
    fun orden() {
        val motor = escenario?.motor ?: return
        if (!movimiento || !motor.plugged) return
        motor.send()
        despierta()
    }

    /** El centro de la pantalla del celular, en coordenadas de la raíz: de ahí sale lo que enseña. Null, aún sin sitio. */
    internal val celular: Offset?
        get() {
            val escenario = escenario?.takeIf { it.marco.u > 0f } ?: return null
            val marco = escenario.marco
            val sitio = escenario.motor.phone
            return Offset(marco.x + sitio.x.at * marco.u, marco.y + sitio.y.at * marco.u)
        }

    /** Algo sale de la boca del celular, o vuelve a entrar en ella. */
    internal fun traga() = mueve { gulp() }

    /** El PC que se buscaba acaba de aparecer. */
    internal fun saluda() = mueve { greet() }

    /** Las figuras miran a ese punto de la raíz; con null, al frente. */
    internal fun miraA(punto: Offset?) {
        if (punto == null) miraAlFrente() else mira(punto.x - origen.x, punto.y - origen.y)
    }

    // --- Lo demás es cosa de [Escena] ---

    private lateinit var deseo: Wish
    private var movimiento = true
    private lateinit var recursos: Resources
    private lateinit var colores: Paleta
    private var encuadre: Encuadre? = null
    private var origen = Offset.Zero
    private var escenario: Escenario? = null
    private var estante: Estante? = null
    private var pintor: Pintor? = null

    /** [movimiento] en falso: nada se cuenta, las cosas pasan a estar así. */
    internal fun pide(deseo: Wish, movimiento: Boolean, recursos: Resources, colores: Paleta) {
        val otroAspecto = pintor != null && (colores != this.colores || recursos !== this.recursos)
        this.recursos = recursos
        this.colores = colores
        if (otroAspecto) {
            pintor = null
            encuadre?.let(::prepara)
        }
        if (::deseo.isInitialized && deseo == this.deseo && movimiento == this.movimiento) return
        this.deseo = deseo
        this.movimiento = movimiento
        cuenta()
    }

    internal fun mide(ancho: Int, alto: Int) {
        if (ancho == 0 || alto == 0) return
        val nuevo = encuadrar(ancho.toFloat(), alto.toFloat())
        if (escenario == null || nuevo.sitio !== encuadre?.sitio) {
            deja()
            escenario = Escenario.abre(nuevo.sitio, deseo)
        }
        encuadre = nuevo
        toma()
        // Con piezas de sobra resolución no hace falta leer otras.
        if (pintor == null || estante!!.escasa(nuevo.u)) prepara(nuevo)
    }

    internal fun coloca(origen: Offset, raiz: IntSize) {
        this.origen = origen
        escenario?.takeIf { it.manda === this }?.run {
            // En otra ventana, o girada, lo de antes no estaba en ningún sitio del que se pueda venir.
            if (this.raiz != raiz) relevo = 0f
            this.raiz = raiz
        }
        acomoda()
        pantalla()
    }

    /** Vuelve a mandar: las figuras van de donde estén a como las quiere esta pantalla. */
    private fun toma() {
        if (escenario?.toma(this) == true) sigue()
    }

    internal fun sigue() {
        val escenario = escenario ?: return
        escenario.motor.leave()
        if (escenario.marco.u > 0f && movimiento) {
            antes.pon(escenario.marco.u, escenario.marco.x, escenario.marco.y)
            relevo = 1f
        }
        cuenta()
    }

    // --- El relevo: la escena va de donde se veía en la otra pantalla a su sitio en esta ---

    private val antes = Marco()
    private val sitio = Marco()

    /** De 1, donde la dejó la otra, a 0, en su sitio. */
    private var relevo = 0f

    private fun acomoda() {
        val e = encuadre ?: return
        sitio.pon(e.u, origen.x + e.x, origen.y + e.y)
        val escenario = escenario?.takeIf { it.manda === this } ?: return
        escenario.marco.entre(sitio, antes, relevo * relevo * (3 - 2 * relevo))
    }

    internal fun deja() {
        escenario?.deja(this)
        escenario = null
    }

    private fun cuenta() {
        val escenario = escenario ?: return
        if (escenario.manda !== this) return
        escenario.motor.lockHome = sitioCandado?.let(::enUnidades)
        escenario.motor.wish(deseo, instant = !movimiento)
        // Sin movimiento no hay cuadros que esperar: lo que falte se lee ahora.
        if (movimiento) pedidos.trySend(Unit) else estante?.run { guarda(lee(faltan(alaVista()))) }
        despierta()
        muestra()
    }

    private fun enUnidades(boton: Rect) =
        Spot((boton.center.x - sitio.x) / sitio.u, (boton.center.y - sitio.y) / sitio.u, boton.width / (Pieza.CANDADO_CUERPO.ancho * sitio.u))

    private fun muestra() {
        val escenario = escenario ?: return
        candadoFuera = escenario.motor.lock.shown && sitioCandado != null
        escenario.cuadro++
    }

    // --- De la mano del video ---

    /** Quien va con la pantalla del PC, y a veces la lleva: al entrar, el video de verdad. */
    internal interface Guia {
        /** Dónde está ahora la pantalla del PC, en píxeles de la raíz. */
        fun pantalla(sitio: Rect, radio: Float)

        /** Dónde tiene que estar en el cuadro de esta hora; null, que vaya a su aire. */
        fun lleva(ahora: Long): Rect?
    }

    internal var guia: Guia? = null
        set(value) {
            field = value
            pantalla()
        }

    private fun pantalla() {
        val guia = guia ?: return
        val escenario = escenario ?: return
        val m = escenario.marco
        val pc = escenario.motor.pc
        val (ancho, alto, dx, dy, radio) = MOLDE_PC.pantalla
        val k = pc.scale.at * m.u
        val kx = k * (2 - pc.squash.at)
        val ky = k * pc.squash.at
        val x = m.x + pc.x.at * m.u + dx * kx
        val y = m.y + pc.y.at * m.u + dy * ky
        guia.pantalla(Rect(x - ancho * kx / 2, y - alto * ky / 2, x + ancho * kx / 2, y + alto * ky / 2), radio * k)
    }

    /** El PC toma la forma de la imagen: su marco la rodea todo el camino, sea como sea el monitor. */
    private fun lleva(pantalla: Rect) {
        val escenario = escenario ?: return
        val m = escenario.marco
        val (ancho, alto, dx, dy) = MOLDE_PC.pantalla
        val kx = pantalla.width / ancho
        val ky = pantalla.height / alto
        val k = (kx + ky) / 2
        escenario.motor.enter((pantalla.center.x - m.x - dx * kx) / m.u, (pantalla.center.y - m.y - dy * ky) / m.u, k / m.u, ky / k)
    }

    /** Quien llevaba al PC lo soltó: las figuras vuelven a su sitio. */
    internal fun vuelve() {
        escenario?.takeIf { it.manda === this }?.motor?.leave()
        despierta()
    }

    internal fun mira(x: Float, y: Float) = encuadre?.let { e -> mueve { look((x - e.x) / e.u, (y - e.y) / e.u) } }
    internal fun miraAlFrente() = mueve { lookAhead() }

    private inline fun mueve(que: Motor.() -> Unit) {
        val motor = escenario?.motor ?: return
        if (!movimiento) return
        motor.que()
        despierta()
    }

    internal fun pinta(lienzo: Canvas) {
        val escenario = escenario ?: return
        val marco = escenario.marco
        escenario.cuadro
        lienzo.withTranslation(marco.x - origen.x, marco.y - origen.y) {
            scale(marco.u, marco.u)
            pintor?.pinta(lienzo, escenario.motor, techo = (origen.y - marco.y) / marco.u)
        }
    }

    // --- Las imágenes ---

    /** Lo que se ve ya se lee antes del primer cuadro: que la escena no aparezca un instante después que el resto. */
    private fun prepara(encuadre: Encuadre) {
        if (escenario == null) return
        val estante = Estante(recursos, encuadre.u)
        val oscuro = colores.fuerzaSombra > 0.4f
        this.estante = estante
        pintor = Pintor(estante, oscuro, colores.sombra.toArgb(), colores.fuerzaSombra)
        estante.guarda(estante.lee(estante.faltan(alaVista())))
        pedidos.trySend(Unit)
    }

    private fun alaVista(): Set<Int> {
        val motor = escenario!!.motor
        val pintor = pintor!!
        val enchufe = if (motor.side > 0) Sombra.ENCHUFE_IZQ else Sombra.ENCHUFE_DER
        return buildSet {
            for (pieza in Pieza.entries) if (pieza !in CUERPOS && pieza !in CANDADO) add(pieza.imagen)
            for (sombra in listOf(Sombra.PC, Sombra.CELULAR, enchufe)) add(pintor.imagen(sombra))
            addAll(cuerpos(motor))
            if (motor.lock.shown) addAll(candado(pintor))
        }
    }

    private fun candado(pintor: Pintor) = CANDADO.map { it.imagen } + pintor.imagen(Sombra.CANDADO)

    /** Los que se ven y los que van a hacer falta. */
    private fun cuerpos(motor: Motor) = buildSet {
        for (figura in listOf(motor.pc, motor.phone)) {
            add(figura.body.imagen)
            if (figura.fade < 1f) add(figura.before.imagen)
        }
        add(RASGOS.getValue(deseo.pc).cuerpoPc.imagen)
        add(RASGOS.getValue(deseo.phone).cuerpoCelular.imagen)
    }

    private val pedidos = Channel<Unit>(Channel.CONFLATED)

    /** Lee aparte lo que pronto hará falta, y suelta los cuerpos que ya no: son lo que más ocupa. */
    internal suspend fun surte() {
        for (pedido in pedidos) {
            val estante = estante ?: continue
            val motor = escenario?.motor ?: continue
            val cuerpos = cuerpos(motor)
            val faltan = estante.faltan(cuerpos + candado(pintor!!))
            if (faltan.isNotEmpty()) {
                val leidas = withContext(Dispatchers.Default) { estante.lee(faltan) }
                estante.guarda(leidas)
                muestra()
            }
            for (cuerpo in CUERPOS) if (cuerpo.imagen !in cuerpos) estante.suelta(cuerpo.imagen)
        }
    }

    // --- El tiempo ---

    private val aviso = Channel<Unit>(Channel.CONFLATED)

    /** Hora del último cuadro y de la última novedad; 0, que la ponga el siguiente. */
    private var ultimo = 0L
    private var novedad = 0L

    internal fun despierta() {
        novedad = 0
        escenario?.motor?.calm = false
        aviso.trySend(Unit)
    }

    /** Mueve la escena mientras haya algo que mover y, si no, duerme. Vive lo que la pantalla esté a la vista. */
    internal suspend fun corre() {
        toma()
        ultimo = 0
        while (true) {
            val motor = escenario?.takeIf { movimiento && it.manda === this }?.motor
            val descanso = if (motor != null && relevo > 0f) 0f else motor?.rest ?: Float.POSITIVE_INFINITY
            if (descanso > 0f) {
                val cumplido = if (descanso == Float.POSITIVE_INFINITY) aviso.receive().let { false }
                else withTimeoutOrNull((descanso * 1000).toLong()) { aviso.receive() } == null
                // Si lo despertó una novedad, su historia empieza ahora: lo dormido no cuenta.
                if (cumplido) motor?.skip(descanso)
                ultimo = 0
            }
            if (motor != null) withFrameNanos(::avanza)
        }
    }

    private fun avanza(ahora: Long) {
        val motor = escenario?.motor ?: return
        val pasado = if (ultimo == 0L) 1f / 120 else (ahora - ultimo) / 1e9f
        ultimo = ahora
        relevo = (relevo - pasado / RELEVO_S).coerceAtLeast(0f)
        acomoda()
        guia?.lleva(ahora)?.let(::lleva)
        val fundiendo = motor.fading
        motor.step(pasado)
        // El cuerpo que tapó el otro ya no hace falta.
        if (fundiendo && !motor.fading) pedidos.trySend(Unit)
        if (novedad == 0L) novedad = ahora
        if (ahora - novedad > RATO_NS) motor.calm = true
        pantalla()
        muestra()
    }

    private companion object {
        /** Sin novedades ni un dedo durante este tiempo, no hay quien mire. */
        const val RATO_NS = 60_000_000_000L
        const val RELEVO_S = 0.32f
        val CUERPOS = setOf(Pieza.PC, Pieza.PC_DORMIDO, Pieza.PC_AUSENTE, Pieza.CELULAR, Pieza.CELULAR_DORMIDO, Pieza.CELULAR_AUSENTE)
        val CANDADO = setOf(Pieza.CANDADO_ARCO, Pieza.CANDADO_CUERPO)
    }
}

@Composable
fun rememberEscenaEstado(): EscenaEstado = remember { EscenaEstado() }

/**
 * Las dos figuras y el cable que cuenta cómo está la conexión. Ocupa todo el espacio que se le dé: una
 * sobre otra si es alto, una junto a otra si es ancho. Las figuras son las mismas en toda la app: esta escena
 * sigue donde la dejó la pantalla anterior. No se lee: lo que cuenta lo dice el texto que la acompaña.
 * [espera]: el enchufe se queda junto al PC, a falta de que alguien acepte.
 */
@Composable
fun Escena(
    pc: Cara,
    celular: Cara,
    enlace: Link,
    modifier: Modifier = Modifier,
    bloqueado: Boolean = false,
    estado: EscenaEstado = rememberEscenaEstado(),
    espera: Boolean = false,
) {
    // Mientras despierta se le llama por el cable: está puesto aunque el PC aún no conteste.
    val deseo = Wish(pc, celular, if (pc == Cara.DESPERTANDO && enlace == Link.SEARCHING) Link.NONE else enlace, bloqueado, espera)
    val movimiento = LocalMovimiento.current
    val colores = Mirror.colores
    val recursos = LocalResources.current
    val vida = LocalLifecycleOwner.current
    SideEffect { estado.pide(deseo, movimiento, recursos, colores) }
    LaunchedEffect(estado) { estado.surte() }
    LaunchedEffect(estado, vida) { vida.repeatOnLifecycle(Lifecycle.State.STARTED) { estado.corre() } }
    DisposableEffect(estado) { onDispose { estado.deja() } }
    Spacer(
        modifier
            .onSizeChanged { estado.mide(it.width, it.height) }
            .onGloballyPositioned { estado.coloca(it.positionInRoot(), it.findRootCoordinates().size) }
            // Las figuras siguen al dedo sin quitarle los toques a nadie.
            .pointerInput(estado) {
                awaitPointerEventScope {
                    var mirando = false
                    while (true) {
                        val toque = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.pressed }
                        if (toque != null) estado.mira(toque.position.x, toque.position.y) else if (mirando) estado.miraAlFrente()
                        mirando = toque != null
                    }
                }
            }
            // En su propia capa: lo que se mueve aquí no obliga a repetir el resto de la pantalla.
            .graphicsLayer()
            .drawBehind { estado.pinta(drawContext.canvas.nativeCanvas) },
    )
}
