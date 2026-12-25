package dev.mirror.app.ui.escena

import dev.mirror.app.core.Link
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import kotlin.math.sqrt
import kotlin.random.Random

/** Paso fijo: el resultado no depende de cuántas imágenes por segundo dé la pantalla. */
private const val TICK = 1.0 / 120
private const val STEP = TICK.toFloat()
private const val RADIANS = (PI / 180).toFloat()

/** Por debajo de esto, la cuerda está quieta. */
private const val ROPE_STILL = 0.0004f

/** [waiting]: sin conexión todavía, el enchufe espera junto al PC a que alguien acepte. En la ventana del PC no pasa. */
internal data class Wish(val pc: Cara, val phone: Cara, val link: Link, val locked: Boolean, val waiting: Boolean = false)

internal class Spot(val x: Float, val y: Float, val scale: Float)

internal class Spring(at: Float, tension: Pair<Float, Float>) {
    var at = at
        private set
    var to = at
    var speed = 0f
    private var stiffness = tension.first
    private var damping = tension.second

    val still get() = abs(to - at) < 0.0006f && abs(speed) < 0.006f

    fun step() {
        speed += ((to - at) * stiffness - speed * damping) * STEP
        at += speed * STEP
    }

    fun jump(at: Float) {
        this.at = at
        to = at
        speed = 0f
    }

    fun tense(tension: Pair<Float, Float>) {
        stiffness = tension.first
        damping = tension.second
    }
}

/** [homeX], [homeY]: su sitio en la escena. [bodyOf]: qué cuerpo le toca de los dos que hay en cada cara. */
internal class Figure(val homeX: Float, val homeY: Float, private val bodyOf: (Rasgos) -> Pieza) {
    val x = Spring(homeX, Tension.X)
    val y = Spring(homeY, Tension.Y)
    val scale = Spring(1f, Tension.ESCALA)

    /** Más de 1 estira; menos, aplasta. */
    val squash = Spring(1f, Tension.APLASTA)
    val turn = Spring(0f, Tension.GIRO)

    /** Hacia dónde mira, por el dedo. */
    val lookX = Spring(0f, Tension.MIRADA)
    val lookY = Spring(0f, Tension.MIRADA)
    val springs = arrayOf(x, y, scale, squash, turn, lookX, lookY)

    /** La que se ve ahora y aquella a la que vuelve tras un gesto. */
    var face = Cara.DESPIERTO
        private set
    var base = Cara.DESPIERTO

    /** El cuerpo cambia de color fundiéndose: [body] aparece sobre [before] según [fade]. */
    var body = bodyOf(RASGOS.getValue(face))
        private set
    var before = body
        private set
    var fade = 1f

    /** Altura de los ojos abiertos: baja un instante al parpadear. */
    var blink = 1f

    /** [dressed]: también cambia el color del cuerpo. */
    fun show(face: Cara, dressed: Boolean = true) {
        this.face = face
        val next = bodyOf(RASGOS.getValue(face))
        if (!dressed || next == body) return
        before = body
        body = next
        fade = 0f
    }

    fun hop(force: Float = 1f) {
        y.speed -= 8.4f * force
        squash.speed += 5f * force
    }

    fun settle(face: Cara) {
        base = face
        show(face)
        before = body
        fade = 1f
        blink = 1f
        for (spring in springs) spring.jump(0f)
        x.jump(homeX)
        y.jump(homeY)
        scale.jump(1f)
        squash.jump(1f)
    }
}

/** Un bulto que viaja por dentro del cable: 0 es el celular y 1 el PC. */
internal class Bulge(val from: Float, val to: Float, val time: Float) {
    var at = from
    var age = 0f
}

/** Las cuentas que saltan al encajar. [color]: cuál de [CUENTAS]. */
internal class Bead(var x: Float, var y: Float, val vx: Float, var vy: Float, val color: Int, val size: Float) {
    var age = 0f
}

internal class Zed {
    var x = 0f
    var y = 0f
    var scale = 0f
    var turn = 0f
    var alpha = 0f
}

internal const val BEAD_LIFE = 0.75f
internal const val ZEDS = 3
private const val ZED_TIME = 2.7f
private const val ZED_ROUNDS = 3

/**
 * Cómo se mueve la escena: las dos figuras, el cable que las une, el candado y lo que pasa entre ellos.
 *
 * Es el motor de la ventana del PC (`desktop/src/lib/stage/engine.ts`) con sus mismos nombres: lo que se
 * cambie en uno se cambia en el otro, y los dos pasan las pruebas de `design/escena.pruebas.json`.
 *
 * Se le dice cómo están las cosas con [wish] y él cuenta la historia que lleva de lo anterior a lo nuevo.
 * Todo son muelles: se puede cambiar de idea a mitad de cualquier movimiento sin saltos. Avanzar no crea
 * objetos: corre a 120 pasos por segundo en celulares modestos.
 */
internal class Motor(val site: Sitio, first: Wish, private val random: () -> Float = Random::nextFloat) {
    val pc = Figure(site.pcX, site.pcY) { it.cuerpoPc }
    val phone = Figure(site.celularX, site.celularY) { it.cuerpoCelular }
    val plugX = Spring(0f, Tension.ENCHUFE)
    val plugY = Spring(0f, Tension.ENCHUFE)

    /** Encajado: el enchufe va con el PC adonde vaya. */
    var plugged = false
        private set
    val slack = Spring(site.holgura.flojo, Tension.HOLGURA)
    val thick = Spring(Cable.radio.flojo, Tension.HOLGURA)

    /** 0, cable apagado; 1, por él pasa la conexión. */
    val life = Spring(0f, Tension.VIDA)
    val knotX = FloatArray(Cable.NUDOS)
    val knotY = FloatArray(Cable.NUDOS)
    private val lastX = FloatArray(Cable.NUDOS)
    private val lastY = FloatArray(Cable.NUDOS)
    val bulges = ArrayList<Bulge>()
    val beads = ArrayList<Bead>()

    class Lock {
        val x = Spring(0f, Tension.CANDADO_X)
        val y = Spring(0f, Tension.CANDADO_Y)
        val scale = Spring(0.7f, Tension.CANDADO_ESCALA)

        /** 1 abierto, 0 cerrado. */
        val bow = Spring(1f, Tension.CANDADO_ARCO)
        val turn = Spring(0f, Tension.CANDADO_GIRO)
        val springs = arrayOf(x, y, scale, bow, turn)
        var shown = false
    }

    val lock = Lock()

    /** De dónde sale el candado al bloquear, si hay un botón a la vista: allí deja su hueco y allí vuelve. */
    var lockHome: Spot? = null

    /** Lado del PC por el que entra el cable: 1 a la derecha, -1 a la izquierda. */
    val side = site.lado

    var now = first
        private set
    private val springs = arrayOf(*pc.springs, *phone.springs, plugX, plugY, slack, thick, life)

    // Con Float, a las pocas horas un paso ya no movería el reloj.
    private var clock = 0.0
    private var spare = 0f

    private enum class Who { PC, PHONE, CABLE, LOCK, BLINK, CALL }
    private class Plan(val at: Double, val who: Who, val run: () -> Unit)
    private val plans = ArrayList<Plan>()
    private var asleepAt = Double.NEGATIVE_INFINITY
    private var searchAt = 0.0
    private var quiet = false
    private var ropeSpeed = 0f
    private val zeds = Array(ZEDS) { Zed() }

    init {
        settle(first)
    }

    // --- Lo que se le pide ---

    /** [instant]: sin contar nada, como si siempre hubiera sido así. */
    fun wish(next: Wish, instant: Boolean = false) {
        val last = now
        if (instant) return settle(next)
        if (last == next) return
        now = next
        phoneChanges(last, next)
        val told = pcChanges(last, next)
        cableChanges(last, next, told)
        if (last.locked != next.locked) if (next.locked) lockUp() else unlock()
    }

    /** Algo viaja por el cable. Por defecto, del celular al PC. */
    fun send(from: Float = 0f, to: Float = 1f, time: Float = 0.55f) {
        bulges += Bulge(from, to, time)
    }

    /** Las figuras miran hacia ese punto. */
    fun look(x: Float, y: Float) {
        look(pc, x - pc.homeX, y - pc.homeY)
        look(phone, x - phone.homeX, y - phone.homeY)
    }

    fun lookAhead() {
        look(pc, 0f, 0f)
        look(phone, 0f, 0f)
    }

    private fun look(figure: Figure, dx: Float, dy: Float) {
        val far = length(dx, dy)
        val reach = min(1f, far / 2.6f) * 0.085f
        figure.lookX.to = dx / far * reach
        figure.lookY.to = dy / far * reach
    }

    // Lo que sigue, hasta [enter], es solo de la pantalla de unir del celular.

    /** Acaban de encontrarse: los dos se alegran un momento. */
    fun greet() {
        celebrate(Who.PHONE, phone, 0.0)
        celebrate(Who.PC, pc, 0.3)
    }

    /** El celular abre la boca: algo sale de él, o se lo traga. */
    fun gulp() {
        phone.hop(0.22f)
        drop(Who.PHONE)
        phone.show(Cara.ASOMBRADO, dressed = false)
        later(Who.PHONE, 0.22) { phone.show(phone.base) }
    }

    /**
     * El PC va adonde lo lleven, cuadro a cuadro, y el celular se aparta. Con [squash] toma además la forma de
     * la imagen. En la ventana lo llevan sus muelles; aquí va pegado al video, que tiene que llegar a su sitio
     * exacto y a su hora.
     */
    fun enter(x: Float, y: Float, scale: Float, squash: Float) {
        pc.x.jump(x)
        pc.y.jump(y)
        pc.scale.jump(scale)
        pc.squash.jump(squash)
        pc.turn.jump(0f)
        phone.y.to = phone.homeY + 5f
    }

    fun leave() {
        for (figure in arrayOf(pc, phone)) {
            figure.x.to = figure.homeX
            figure.y.to = figure.homeY
            figure.scale.to = 1f
            figure.squash.to = 1f
        }
    }

    /** Nadie mira o ya pasó un rato: lo que se mueve sin parar se detiene. */
    var calm: Boolean
        get() = quiet
        set(value) {
            if (quiet == value) return
            quiet = value
            if (value) {
                drop(Who.BLINK)
                drop(Who.CALL)
            } else keepAlive()
        }

    // --- El tiempo ---

    /** Al paso más cercano: el vaivén de unos microsegundos entre cuadros haría que unos avanzaran dos y otros ninguno. */
    fun step(seconds: Float) {
        spare = min(spare + seconds, 0.1f)
        while (spare > STEP / 2) {
            spare -= STEP
            tick()
        }
    }

    /** Segundos que se puede dormir sin perderse nada. 0: hay que seguir dibujando. */
    val rest: Float
        get() {
            if (moving) return 0f
            var next = Double.POSITIVE_INFINITY
            for (i in plans.indices) next = min(next, plans[i].at)
            return max(0.0, next - clock).toFloat()
        }

    private val moving: Boolean
        get() {
            for (spring in springs) if (!spring.still) return true
            if (lock.shown) for (spring in lock.springs) if (!spring.still) return true
            if (ropeSpeed > ROPE_STILL || bulges.isNotEmpty() || beads.isNotEmpty()) return true
            if (fading || now.link == Link.SEARCHING && !quiet) return true
            for (i in 0 until ZEDS) if (zed(i) != null) return true
            return false
        }

    /** Algún cuerpo está cambiando de color. */
    val fading get() = pc.fade < 1f || phone.fade < 1f

    /**
     * Lo que ve quien duerme el dibujo entre un parpadeo y el siguiente. La cuerda se dio por quieta cuando aún
     * le faltaba alguna décima de píxel: termina ahora, o cada parpadeo la pondría a dibujar otra vez.
     */
    fun skip(seconds: Float) {
        clock += seconds
        var left = 120
        while (left-- > 0 && ropeSpeed > ROPE_STILL / 20) swing()
    }

    /**
     * Las zetas de quien acaba de dormirse: tres rondas y silencio. [i] va de 0 a [ZEDS]; null si esa no
     * está a la vista. Vale hasta la siguiente llamada.
     */
    fun zed(i: Int): Zed? {
        val own = (clock - asleepAt).toFloat() - i * 0.9f
        if (quiet || own < 0f || own > ZED_TIME * ZED_ROUNDS) return null
        val t = own % ZED_TIME / ZED_TIME
        return zeds[i].apply {
            x = pc.x.at + 1.25f + 0.55f * t
            y = pc.y.at - 1.2f - 1.05f * t
            scale = (0.3f + 0.7f * t) * (0.62f + 0.16f * i)
            turn = -14f + 26f * t
            alpha = if (t < 0.3f) t / 0.3f else 1f - (t - 0.3f) / 0.7f
        }
    }

    // --- Lo que cuenta en cada cambio ---

    private fun phoneChanges(last: Wish, next: Wish) {
        phone.base = next.phone
        if (last.phone == next.phone) return
        drop(Who.PHONE)
        phone.show(next.phone)
        phone.hop(0.35f)
    }

    /** Devuelve si el cable ya tiene su propia historia. */
    private fun pcChanges(last: Wish, next: Wish): Boolean {
        val before = last.pc
        val face = next.pc
        pc.base = calmFace(next)
        if (before == face) return false
        drop(Who.PC)
        drop(Who.CALL)
        pc.squash.to = 1f
        if (pc.turn.to != 0f) pc.turn.jump((pc.turn.at % 360).let { if (it > 180) it - 360 else it })
        pc.turn.to = 0f
        asleepAt = Double.NEGATIVE_INFINITY
        if (face == Cara.DORMIDO) {
            pc.show(Cara.BOSTEZA, dressed = false)
            pc.squash.to = 1.04f
            later(Who.PC, 0.42) {
                pc.squash.to = 1f
                pc.show(Cara.DORMIDO)
                asleepAt = clock
            }
            return false
        }
        if (face == Cara.DESPERTANDO && before.awake) return spin(again = inserted(next))
        if (face == Cara.DESPERTANDO) {
            call()
            later(Who.PC, 0.9) {
                pc.turn.speed += 60f
                pc.squash.speed += 4f
                pc.show(Cara.DESPERTANDO)
            }
            return false
        }
        if (face.awake && (before == Cara.DORMIDO || before == Cara.DESPERTANDO)) {
            pc.turn.speed += 60f
            pc.squash.speed += 4f
            later(Who.PC, 0.26) {
                pc.show(if (pc.base == Cara.BLOQUEADO) Cara.BLOQUEADO else if (face == Cara.PREOCUPADO) face else Cara.FELIZ)
                pc.y.speed -= 6.8f
            }
            later(Who.PC, 1.2) { pc.show(pc.base) }
            return false
        }
        pc.show(pc.base)
        pc.hop(0.35f)
        return false
    }

    /** Se reinicia: suelta el cable, da una vuelta y, si sigue siendo el suyo, se vuelve a enchufar medio dormido. */
    private fun spin(again: Boolean): Boolean {
        pc.show(Cara.BOSTEZA, dressed = false)
        later(Who.PC, 0.24) {
            pc.y.speed -= 10f
            pc.squash.speed += 5f
            pc.turn.to = 360f
        }
        later(Who.PC, 1.45) {
            pc.turn.jump(0f)
            pc.show(pc.base)
        }
        if (!again) return false
        drop(Who.CABLE)
        plugged = false
        life.to = 0f
        plugX.speed += 6.8f * side
        aim(portX + 0.85f * side, portY + 0.2f)
        later(Who.CABLE, 1.45, ::push)
        return true
    }

    private fun cableChanges(last: Wish, next: Wish, told: Boolean) {
        val was = inserted(last)
        val inserted = inserted(next)
        slack.to = site.holgura.of(next.link)
        thick.to = Cable.radio.of(next.link)
        if (next.link == Link.SEARCHING && last.link != Link.SEARCHING) searchAt = clock
        if (told) return
        // Se soltó al dar la vuelta y aún no ha vuelto a entrar: que termine.
        if (inserted && was) return shine(next.link.linked)
        drop(Who.CABLE)
        if (inserted) return plugIn()
        life.to = 0f
        plugged = false
        if (next.link == Link.BROKEN) {
            fallOff()
            if (!was) return
            // Salta de golpe, y el PC lo nota.
            plugX.speed += 7f * side
            pc.squash.speed += 3f
            pc.turn.speed += 20f * side
        } else if (next.link != Link.SEARCHING) if (next.waiting) comeClose() else dangle()
    }

    private fun plugIn() {
        plugged = false
        phone.hop(0.8f)
        aim(portX + side, portY - 0.35f)
        later(Who.CABLE, 0.42, ::push)
    }

    /** Lo empuja hasta encajar. */
    private fun push() {
        tense(Tension.ENCHUFAR)
        aim(portX, portY)
        later(Who.CABLE, 0.2) {
            tense(Tension.ENCHUFE)
            plugged = true
            pc.x.speed -= 3.4f * side
            pc.squash.speed += 4f
            pc.turn.speed -= 34f * side
            shine(now.link.linked)
        }
    }

    /** Empieza a pasar la conexión: el cable toma color y los dos lo celebran. */
    private fun shine(on: Boolean) {
        val already = life.to == 1f
        life.to = if (on) 1f else 0f
        if (!on || already) return
        if (plugged) splash()
        send(1f, 0f, 0.7f)
        celebrate(Who.PC, pc, 0.0)
        celebrate(Who.PHONE, phone, 0.42)
    }

    private fun celebrate(who: Who, figure: Figure, wait: Double) {
        if (figure.base != Cara.DESPIERTO && figure.base != Cara.FELIZ) return
        drop(who)
        later(who, wait) {
            figure.show(Cara.FELIZ)
            if (who == Who.PHONE) figure.hop(0.6f)
        }
        later(who, 1.7) { figure.show(figure.base) }
    }

    /** El celular insiste mientras el PC despierta. */
    private fun call() {
        for (i in 0 until 3) later(Who.CALL, 0.3 * i) {
            phone.hop(0.5f)
            send()
        }
        keepCalling(30)
    }

    private fun keepCalling(left: Int) {
        if (left == 0 || quiet) return
        later(Who.CALL, 4.5) {
            phone.hop(0.4f)
            send()
            keepCalling(left - 1)
        }
    }

    private fun lockUp() {
        val home = lockHome
        drop(Who.LOCK)
        if (!lock.shown) {
            lock.x.jump(home?.x ?: pc.homeX)
            lock.y.jump(home?.y ?: (pc.homeY - 2.7f))
            lock.scale.jump(home?.scale ?: 0.75f)
            lock.turn.jump(0f)
            lock.bow.jump(0f)
            if (home != null) lock.y.speed = -14.5f
        }
        lock.shown = true
        lock.bow.to = 1f
        lock.turn.speed = -90f
        lock.x.to = pc.homeX
        lock.y.to = pc.homeY + 0.5f
        lock.scale.to = 0.98f
        if (pc.base == Cara.BLOQUEADO) pc.show(Cara.ASOMBRADO, dressed = false)
        later(Who.LOCK, 0.52) {
            lock.bow.to = 0f
            lock.bow.speed = -9f
            pc.squash.speed += 4.5f
            if (pc.base == Cara.BLOQUEADO) pc.show(Cara.BLOQUEADO)
        }
    }

    private fun unlock() {
        drop(Who.LOCK)
        if (!lock.shown) return
        lock.bow.to = 1f
        lock.bow.speed = 9f
        if (pc.base.awake) pc.show(Cara.FELIZ)
        later(Who.LOCK, 0.26) {
            val home = lockHome
            lock.x.to = home?.x ?: pc.homeX
            lock.y.to = home?.y ?: (pc.homeY - 2.7f)
            lock.scale.to = home?.scale ?: 0f
            lock.y.speed = -8f
        }
        later(Who.LOCK, 0.8) { lock.bow.to = 0f }
        later(Who.LOCK, 1.0) {
            lock.shown = false
            if (pc.base.awake) pc.show(pc.base)
        }
    }

    private fun splash() {
        for (i in CUENTAS.indices) {
            val angle = if (side == 1) -2.7f + i * 0.55f else -0.44f - i * 0.55f
            beads += Bead(portX, portY, cos(angle) * 3.1f, sin(angle) * 4.8f, i, 0.05f + i % 3 * 0.018f)
        }
    }

    // --- Por dentro ---

    /** Sin historia: todo en su sitio. */
    private fun settle(wish: Wish) {
        now = wish
        plans.clear()
        bulges.clear()
        beads.clear()
        asleepAt = Double.NEGATIVE_INFINITY
        pc.settle(calmFace(wish))
        phone.settle(wish.phone)
        slack.jump(site.holgura.of(wish.link))
        thick.jump(Cable.radio.of(wish.link))
        life.jump(if (wish.link.linked) 1f else 0f)
        plugged = inserted(wish)
        tense(Tension.ENCHUFE)
        when {
            plugged -> aim(portX, portY)
            wish.link == Link.BROKEN -> fallOff()
            wish.waiting -> comeClose()
            else -> dangle()
        }
        plugX.jump(plugX.to)
        plugY.jump(plugY.to)
        lock.shown = wish.locked
        lock.x.jump(pc.homeX)
        lock.y.jump(pc.homeY + 0.5f)
        lock.scale.jump(0.98f)
        lock.bow.jump(0f)
        lock.turn.jump(0f)
        searchAt = clock
        hang()
        keepAlive()
    }

    private fun tick() {
        clock += TICK
        runDue()
        if (now.link == Link.SEARCHING) reach()
        for (spring in springs) spring.step()
        if (lock.shown) for (spring in lock.springs) spring.step()
        pc.fade = min(1f, pc.fade + STEP / 0.5f)
        phone.fade = min(1f, phone.fade + STEP / 0.5f)
        if (plugged) followPort()
        advanceBulges()
        advanceBeads()
        swing()
    }

    private fun runDue() {
        var i = 0
        while (i < plans.size) {
            if (plans[i].at > clock) {
                i++
                continue
            }
            // Lo que se ejecuta puede añadir o quitar planes: se vuelve a mirar desde el principio.
            plans.removeAt(i).run()
            i = 0
        }
    }

    private fun advanceBulges() {
        for (i in bulges.indices.reversed()) {
            val bulge = bulges[i]
            bulge.age += STEP
            val t = min(1f, bulge.age / bulge.time)
            val eased = if (t < 0.5f) 2 * t * t else 1 - (2 - 2 * t) * (2 - 2 * t) / 2
            bulge.at = bulge.from + (bulge.to - bulge.from) * eased
            if (t >= 1f) bulges.removeAt(i)
        }
    }

    private fun advanceBeads() {
        for (i in beads.indices.reversed()) {
            val bead = beads[i]
            bead.age += STEP
            bead.vy += 14.5f * STEP
            bead.x += bead.vx * STEP
            bead.y += bead.vy * STEP
            if (bead.age >= BEAD_LIFE) beads.removeAt(i)
        }
    }

    /** El enchufe tantea hacia el PC, no llega y vuelve. */
    private fun reach() {
        val wave = sin(PI * (clock - searchAt) / 2.4).toFloat()
        val far = if (quiet) 0.55f else 0.12f + 0.68f * wave * wave
        aim(idleX + (portX + 0.9f * side - idleX) * far, idleY + (portY - 0.2f - idleY) * far)
    }

    /** La cuerda: cuelga por su peso y la sujetan el celular y el enchufe. */
    private fun swing(brake: Float = Cable.FRENO) {
        val last = Cable.NUDOS - 1
        val ax = phone.x.at
        val ay = phone.y.at + MOLDE_CELULAR.cable * phone.scale.at
        val bx = plugX.at + 0.2f * side
        val by = plugY.at
        val link = max(length(ax - bx, ay - by) * slack.at, Cable.MINIMO) / last
        for (i in 0..last) {
            val vx = (knotX[i] - lastX[i]) * brake
            val vy = (knotY[i] - lastY[i]) * brake
            lastX[i] = knotX[i]
            lastY[i] = knotY[i]
            knotX[i] += vx
            knotY[i] += vy + Cable.GRAVEDAD * STEP * STEP
        }
        for (round in 0 until Cable.VUELTAS) {
            hold(ax, ay, bx, by)
            // Sale recto del celular y del enchufe.
            knotX[1] += (ax - knotX[1]) * 0.5f
            knotY[last - 1] += (by - knotY[last - 1]) * 0.5f
            for (i in 0 until last) {
                val dx = knotX[i + 1] - knotX[i]
                val dy = knotY[i + 1] - knotY[i]
                val long = length(dx, dy)
                val pull = (long - link) / long / 2
                knotX[i] += dx * pull
                knotY[i] += dy * pull
                knotX[i + 1] -= dx * pull
                knotY[i + 1] -= dy * pull
            }
        }
        hold(ax, ay, bx, by)
        ropeSpeed = 0f
        for (i in 0..last) ropeSpeed = max(ropeSpeed, max(abs(knotX[i] - lastX[i]), abs(knotY[i] - lastY[i])))
    }

    private fun hold(ax: Float, ay: Float, bx: Float, by: Float) {
        knotX[0] = ax
        knotY[0] = ay
        knotX[Cable.NUDOS - 1] = bx
        knotY[Cable.NUDOS - 1] = by
    }

    /**
     * Coloca la cuerda ya colgada, sin que se vea caer. Empieza casi en su sitio y se posa con más freno: al
     * abrir la app esto cuesta, porque Android aún no ha compilado el código.
     */
    private fun hang() {
        val ax = phone.x.at
        val ay = phone.y.at + MOLDE_CELULAR.cable
        val bx = plugX.at + 0.2f * side
        val span = length(ax - bx, ay - plugY.at)
        val sag = span * sqrt(0.375f * (max(slack.at, Cable.MINIMO / span) - 1))
        for (i in knotX.indices) {
            val t = i / (Cable.NUDOS - 1f)
            knotX[i] = ax + (bx - ax) * t
            knotY[i] = ay + (plugY.at - ay) * t + sin(t * PI.toFloat()) * sag
        }
        rest(knotX, knotY)
        var left = 360
        do swing(brake = 0.9f) while (--left > 0 && ropeSpeed > 0.0002f)
        rest(knotX, knotY)
        ropeSpeed = 0f
    }

    private fun rest(x: FloatArray, y: FloatArray) {
        x.copyInto(lastX)
        y.copyInto(lastY)
    }

    /** Metido en el PC, el enchufe sigue su movimiento. */
    private fun followPort() {
        val turn = pc.turn.at * RADIANS
        val x = Cable.PUERTO_X * side * pc.scale.at * (2 - pc.squash.at)
        val y = Cable.PUERTO_Y * pc.scale.at * pc.squash.at
        plugX.jump(pc.x.at + x * cos(turn) - y * sin(turn))
        plugY.jump(pc.y.at + x * sin(turn) + y * cos(turn))
    }

    private val portX get() = pc.homeX + Cable.PUERTO_X * side
    private val portY get() = pc.homeY + Cable.PUERTO_Y
    private val idleX get() = phone.homeX - 1.35f * side
    private val idleY get() = phone.homeY + 1.75f

    private fun dangle() = aim(idleX, idleY)

    /** A un empujón de entrar. */
    private fun comeClose() = aim(portX + 0.62f * side, portY)

    /** Lejos del PC, pero sin meterse detrás del celular. */
    private fun fallOff() = aim(side * min(side * (portX + 1.25f * side), side * idleX), portY + 0.75f)

    private fun aim(x: Float, y: Float) {
        plugX.to = x
        plugY.to = y
    }

    private fun tense(tension: Pair<Float, Float>) {
        plugX.tense(tension)
        plugY.tense(tension)
    }

    private fun keepAlive() {
        if (quiet) return
        drop(Who.BLINK)
        blinkLater()
        if (now.pc == Cara.DESPERTANDO) keepCalling(30)
    }

    private fun blinkLater(): Unit = later(Who.BLINK, 2.2 + random() * 2.6) {
        if (random() < 0.75f) pc.blink = 0.12f
        if (random() < 0.75f) phone.blink = 0.12f
        later(Who.BLINK, 0.095) {
            pc.blink = 1f
            phone.blink = 1f
            blinkLater()
        }
    }

    private fun later(who: Who, seconds: Double, run: () -> Unit) {
        plans += Plan(clock + seconds, who, run)
    }

    private fun drop(who: Who) {
        plans.removeAll { it.who == who }
        if (who != Who.BLINK) return
        pc.blink = 1f
        phone.blink = 1f
    }
}

private val Link.linked get() = this == Link.HOME || this == Link.DIRECT || this == Link.RELAY
private val Cara.awake get() = this == Cara.DESPIERTO || this == Cara.FELIZ || this == Cara.PREOCUPADO

private fun Holgura.of(link: Link) = when (link) {
    Link.HOME -> local
    Link.DIRECT -> directo
    Link.RELAY -> rele
    Link.NONE, Link.SEARCHING, Link.BROKEN -> flojo
}

/** La cara del PC cuando no pasa nada: bajo el candado, los ojos cerrados. */
private fun calmFace(wish: Wish) = if (wish.locked && wish.pc.awake) Cara.BLOQUEADO else wish.pc

/** El cable está puesto cuando hay conexión y también mientras el PC duerme o despierta: por ahí se le llama. */
private fun inserted(wish: Wish) =
    wish.link.linked || wish.link == Link.NONE && (wish.pc == Cara.DORMIDO || wish.pc == Cara.DESPERTANDO)

/** Nunca cero, que se divide por ella. */
private fun length(x: Float, y: Float) = sqrt(x * x + y * y).let { if (it == 0f) 1f else it }
