package dev.mirror.app.ui.escena

import dev.mirror.app.core.Link
import java.io.File
import java.lang.management.ManagementFactory
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.float
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Lo mismo que `desktop/src/lib/stage/engine.test.ts`: si el motor de una app cambia, el de la otra también. */
class MotorTest {
    private val away = Wish(Cara.AUSENTE, Cara.DESPIERTO, Link.NONE, locked = false)
    private val home = Wish(Cara.DESPIERTO, Cara.DESPIERTO, Link.HOME, locked = false)
    private val asleep = Wish(Cara.DORMIDO, Cara.DESPIERTO, Link.NONE, locked = false)

    private fun ready(wish: Wish, site: Sitio = VERTICAL, random: () -> Float = { 0.5f }) = Motor(site, wish, random)

    /** Como lo haría la pantalla, a 60 imágenes por segundo. */
    private fun Motor.run(seconds: Double) = repeat((seconds * 60).roundToInt()) { step(1f / 60) }

    // --- Los mismos números que la ventana del PC ---

    private fun JsonElement.word() = jsonPrimitive.content
    private fun JsonElement.face() = Cara.valueOf(word().uppercase())
    private fun JsonElement.wish(): Wish = jsonObject.run {
        val link = when (val name = getValue("link").word()) {
            "local" -> Link.HOME
            else -> Link.valueOf(name.uppercase())
        }
        Wish(getValue("pc").face(), getValue("phone").face(), link, getValue("locked").jsonPrimitive.boolean)
    }

    private fun near(what: String, expected: JsonElement, actual: Float, margin: Float = 0.03f) =
        assertEquals(what, expected.jsonPrimitive.float, actual, margin)

    private fun check(what: String, expected: JsonObject, figure: Figure, body: String) {
        assertEquals(what, expected.getValue("cara").face(), figure.face)
        assertEquals(what, body + expected.getValue("cuerpo").word().uppercase().replace('-', '_'), figure.body.name)
        near("$what, x", expected.getValue("x"), figure.x.at)
        near("$what, y", expected.getValue("y"), figure.y.at)
        near("$what, aplasta", expected.getValue("aplasta"), figure.squash.at)
        near("$what, giro", expected.getValue("giro"), figure.turn.at, 0.6f)
        near("$what, funde", expected.getValue("funde"), figure.fade)
    }

    private fun check(what: String, moment: JsonObject, motor: Motor) {
        check("$what, pc", moment.getValue("pc").jsonObject, motor.pc, "PC")
        check("$what, celular", moment.getValue("celular").jsonObject, motor.phone, "CELULAR")
        fun JsonElement.pair(name: String, x: Float, y: Float) {
            near("$what, $name x", jsonArray[0], x)
            near("$what, $name y", jsonArray[1], y)
        }
        moment.getValue("enchufe").pair("enchufe", motor.plugX.at, motor.plugY.at)
        moment.getValue("nudo").pair("nudo", motor.knotX[11], motor.knotY[11])
        assertEquals("$what, puesto", moment.getValue("puesto").jsonPrimitive.boolean, motor.plugged)
        near("$what, vida", moment.getValue("vida"), motor.life.at)
        near("$what, holgura", moment.getValue("holgura"), motor.slack.at)
        near("$what, grosor", moment.getValue("grosor"), motor.thick.at)
        val bulges = moment.getValue("bultos").jsonArray
        assertEquals("$what, bultos", bulges.size, motor.bulges.size)
        bulges.forEachIndexed { i, at -> near("$what, bulto", at, motor.bulges[i].at) }
        assertEquals("$what, cuentas", moment.getValue("cuentas").jsonPrimitive.float.toInt(), motor.beads.size)
        assertEquals("$what, zetas", moment.getValue("zetas").jsonPrimitive.float.toInt(), (0 until ZEDS).count { motor.zed(it) != null })
        val lock = moment.getValue("candado")
        assertEquals("$what, candado", lock !is JsonNull, motor.lock.shown)
        if (lock is JsonArray) {
            listOf(motor.lock.x, motor.lock.y, motor.lock.scale, motor.lock.bow).forEachIndexed { i, spring -> near("$what, candado $i", lock[i], spring.at) }
        }
    }

    @Test
    fun coincide_con_lo_que_comprueba_la_ventana_del_pc() {
        val stories = Json.parseToJsonElement(File("../../design/escena.pruebas.json").readText()).jsonObject
        assertTrue(stories.size >= 11)
        for ((name, story) in stories) {
            story as JsonObject
            val motor = ready(story.getValue("de").wish(), if (story.getValue("sitio").word() == "vertical") VERTICAL else HORIZONTAL)
            motor.wish(story.getValue("a").wish())
            var gone = 0.0
            for (moment in story.getValue("momentos").jsonArray) {
                val at = moment.jsonObject.getValue("t").jsonPrimitive.content.toDouble()
                motor.run(at - gone)
                gone = at
                check("$name a los $at s", moment.jsonObject, motor)
            }
        }
    }

    // --- Lo que solo se nota al usarlo ---

    @Test
    fun el_candado_sale_de_su_boton_y_vuelve_a_el() {
        val motor = ready(home)
        motor.lockHome = Spot(1f, 9f, 0.5f)
        motor.wish(home.copy(locked = true))
        assertEquals(listOf(true, 1f, 9f), listOf(motor.lock.shown, motor.lock.x.at, motor.lock.y.at))
        motor.run(2.0)
        assertEquals(motor.pc.homeX, motor.lock.x.at, 0.05f)
        assertEquals(Cara.BLOQUEADO, motor.pc.face)
        motor.wish(home)
        motor.run(0.9)
        assertEquals(9f, motor.lock.y.at, 0.3f)
        motor.run(0.5)
        assertEquals(listOf<Any>(false, Cara.DESPIERTO), listOf(motor.lock.shown, motor.pc.face))
    }

    @Test
    fun al_entrar_el_pc_va_adonde_lo_lleven_con_su_cable_y_al_salir_vuelve() {
        val motor = ready(home)
        for (i in 0..60) {
            val t = i / 60f
            motor.enter(2.12f + 1.2f * t, 1.42f + 4.6f * t, 1 + 1.2f * t, 1 - 0.2f * t)
            motor.step(1f / 60)
        }
        assertEquals("enchufado en su sitio, aunque haya crecido", 6.02f + Cable.PUERTO_Y * 2.2f * 0.8f, motor.plugY.at, 0.1f)
        assertTrue("el celular se aparta", motor.phone.y.at > motor.phone.homeY + 4)
        motor.leave()
        motor.run(3.0)
        same("vuelve", ready(home), motor)
    }

    /** Da la vuelta suelto: tampoco se enchufa antes de acabarla si el cable no estaba puesto. */
    @Test
    fun mientras_da_la_vuelta_no_se_enchufa() {
        for (link in Link.entries) {
            val motor = ready(home.copy(link = link))
            motor.wish(home.copy(pc = Cara.DESPERTANDO, link = Link.NONE))
            motor.run(1.4)
            assertFalse("desde $link", motor.plugged)
            motor.run(0.4)
            assertTrue("desde $link", motor.plugged)
        }
    }

    // --- El gasto ---

    /** Dos cuadros por parpadeo, cerrar los ojos y abrirlos: ni uno más porque la cuerda aún se esté posando. */
    @Test
    fun en_reposo_solo_se_dibujan_los_parpadeos() {
        for (site in listOf(VERTICAL, HORIZONTAL)) for (link in Link.entries - Link.SEARCHING) {
            val motor = ready(home.copy(link = if (link == Link.HOME) Link.SEARCHING else Link.HOME), site)
            motor.wish(home.copy(link = link))
            var clock = 0f
            var start = 0f
            var frames = 0
            while (clock < 70f) {
                // Como hace la pantalla: duerme en cuanto puede. Se cuenta desde que acaba la historia.
                val rest = motor.rest
                motor.skip(rest)
                if (start == 0f && rest > 0f && clock > 2.5f) {
                    start = clock
                    frames = 0
                }
                motor.step(1f / 120)
                clock += rest + 1f / 120
                frames++
            }
            // Con el azar a la mitad, un parpadeo cada 3,6 segundos.
            assertTrue("$link: $frames cuadros en ${clock - start} s", frames <= 2 * ceil((clock - start) / 3.6f))
        }
    }

    @Test
    fun sin_novedades_se_queda_quieta_y_solo_despierta_para_parpadear() {
        val motor = ready(away)
        motor.wish(home)
        motor.run(7.0)
        assertTrue(motor.rest > 0f && motor.rest < 5f)
        motor.skip(motor.rest)
        motor.step(1f / 60)
        assertEquals(0.12f, motor.pc.blink)
        motor.calm = true
        assertEquals("con los ojos abiertos", 1f, motor.pc.blink)
        assertEquals(Float.POSITIVE_INFINITY, motor.rest)
        motor.calm = false
        assertTrue(motor.rest < 5f)
    }

    @Test
    fun buscar_se_mueve_sin_parar_salvo_que_nadie_mire() {
        val motor = ready(away)
        motor.wish(away.copy(link = Link.SEARCHING))
        motor.run(20.0)
        assertEquals(0f, motor.rest)
        motor.calm = true
        motor.run(6.0)
        assertEquals(Float.POSITIVE_INFINITY, motor.rest)
    }

    /** A 120 por segundo, basta un microsegundo de menos para que un cuadro no avance y el siguiente avance doble. */
    @Test
    fun cada_cuadro_avanza_lo_mismo_aunque_no_lleguen_exactos() {
        val motor = ready(home)
        motor.send(time = 10f)
        var before = motor.bulges[0].age
        for (i in 0 until 600) {
            motor.step(1f / 120 + if (i % 2 == 0) 0.0002f else -0.0002f)
            assertEquals("cuadro $i", 1f / 120, motor.bulges[0].age - before, 0.0001f)
            before = motor.bulges[0].age
        }
    }

    /** Corre a 120 pasos por segundo: la basura que dejara se notaría en cada cuadro. */
    @Test
    fun avanzar_no_crea_objetos() {
        val motor = ready(away)
        motor.wish(home)
        motor.wish(home.copy(link = Link.SEARCHING, locked = true))
        motor.wish(home.copy(pc = Cara.DORMIDO, link = Link.SEARCHING))
        motor.run(2.0)
        val threads = ManagementFactory.getThreadMXBean() as com.sun.management.ThreadMXBean
        fun spent(): Long {
            val before = threads.currentThreadAllocatedBytes
            // Los parpadeos crean sus planes: aquí no llega a haber ninguno.
            repeat(60) {
                motor.step(1f / 120)
                motor.rest
            }
            return threads.currentThreadAllocatedBytes - before
        }
        spent()
        assertTrue("${spent()} bytes en 60 pasos", (0 until 3).minOf { spent() } < 200)
    }

    // --- Al unirse: esto solo lo tiene el celular ---

    @Test
    fun el_enchufe_espera_junto_al_pc_y_entra_en_cuanto_se_acepta() {
        for (site in listOf(VERTICAL, HORIZONTAL)) {
            val waiting = Wish(Cara.DESPIERTO, Cara.DESPIERTO, Link.NONE, locked = false, waiting = true)
            val motor = ready(waiting.copy(waiting = false), site)
            fun gap() = hypot(motor.plugX.at - site.pcX - Cable.PUERTO_X * site.lado, motor.plugY.at - site.pcY - Cable.PUERTO_Y)
            val far = gap()
            motor.wish(waiting)
            motor.run(2.0)
            assertTrue("se acercó: de $far a ${gap()}", gap() < far / 2 && gap() > 0.4f)
            assertFalse("pero no entró", motor.plugged)
            assertEquals("y no pasa nada por él", 0f, motor.life.to, 0f)
            assertTrue("esperar no gasta: ${motor.rest}", motor.rest > 0f)
            assertEquals("igual si se empieza ya esperando", motor.plugX.at, ready(waiting, site).plugX.at, 0.02f)
            motor.wish(waiting.copy(link = Link.HOME, waiting = false))
            motor.run(1.0)
            assertTrue(motor.plugged)
            assertEquals(1f, motor.life.to, 0f)
        }
    }

    @Test
    fun al_encontrarse_se_alegran_y_al_soltar_algo_el_celular_abre_la_boca() {
        val motor = ready(home.copy(link = Link.SEARCHING))
        motor.greet()
        motor.run(0.5)
        assertEquals(Cara.FELIZ to Cara.FELIZ, motor.pc.face to motor.phone.face)
        motor.run(2.0)
        assertEquals("un momento", Cara.DESPIERTO to Cara.DESPIERTO, motor.pc.face to motor.phone.face)
        motor.gulp()
        assertEquals(Cara.ASOMBRADO, motor.phone.face)
        motor.run(0.3)
        assertEquals(Cara.DESPIERTO, motor.phone.face)
        // Uno que no está no se alegra de nada.
        val absent = ready(away)
        absent.greet()
        absent.run(0.5)
        assertEquals(Cara.AUSENTE, absent.pc.face)
    }

    // --- Se le interrumpa cuando se le interrumpa ---

    /** Lo que alguien vería cuando todo se ha calmado. */
    private fun same(what: String, expected: Motor, motor: Motor) {
        fun seen(m: Motor) = listOf(m.pc.face, m.pc.body, m.phone.face, m.phone.body, m.plugged, m.lock.shown)
        fun places(m: Motor) = listOf(
            m.pc.x, m.pc.y, m.pc.scale, m.pc.squash, m.pc.turn, m.phone.x, m.phone.y, m.phone.scale, m.plugX, m.plugY, m.life, m.slack, m.thick,
        ).map { it.at }
        assertEquals(what, seen(expected), seen(motor))
        places(expected).zip(places(motor)).forEachIndexed { i, (a, b) -> assertEquals("$what, sitio $i", a, b, 0.02f) }
    }

    @Test
    fun da_igual_por_donde_pase_ni_cuando_se_le_interrumpa_siempre_acaba_bien() {
        var seed = 7L
        val random = {
            seed = seed * 48271 % 2147483647
            seed / 2147483647f
        }
        fun <T> pick(all: List<T>) = all[(random() * all.size).toInt().coerceAtMost(all.lastIndex)]
        val faces = listOf(Cara.DESPIERTO, Cara.FELIZ, Cara.DORMIDO, Cara.DESPERTANDO, Cara.AUSENTE, Cara.PREOCUPADO)
        val phones = listOf(Cara.DESPIERTO, Cara.FELIZ, Cara.AUSENTE, Cara.PREOCUPADO)
        repeat(60) {
            val site = pick(listOf(VERTICAL, HORIZONTAL))
            val motor = ready(away, site, random)
            var wish = away
            repeat(9) {
                val face = pick(faces)
                val link = pick(Link.entries)
                wish = Wish(face, pick(phones), link, locked = random() < 0.3f && face != Cara.DORMIDO, waiting = link == Link.NONE && random() < 0.5f)
                if (random() < 0.3f) motor.lockHome = if (random() < 0.5f) null else Spot(1f, 8f, 0.4f)
                if (random() < 0.2f) motor.look(random() * 6, random() * 6)
                motor.wish(wish)
                if (random() < 0.2f) motor.greet()
                if (random() < 0.2f) motor.gulp()
                motor.run(random() * 1.6)
                for (i in motor.knotX.indices) assertTrue("$wish: el cable se escapa", abs(motor.knotX[i]) + abs(motor.knotY[i]) < 40)
            }
            motor.lookAhead()
            motor.calm = true
            motor.run(9.0)
            val settled = ready(wish, site)
            if (wish.link == Link.SEARCHING) {
                settled.calm = true
                settled.run(6.0)
            }
            same("$wish", settled, motor)
            assertEquals("$wish", Float.POSITIVE_INFINITY, motor.rest)
        }
    }
}
