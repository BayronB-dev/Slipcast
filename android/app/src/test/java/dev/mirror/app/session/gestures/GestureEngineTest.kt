package dev.mirror.app.session.gestures

import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.PointerMode
import dev.mirror.app.session.gestures.GestureAction.Buzz
import dev.mirror.app.session.gestures.GestureAction.Click
import dev.mirror.app.session.gestures.GestureAction.DragEnd
import dev.mirror.app.session.gestures.GestureAction.DragStart
import dev.mirror.app.session.gestures.GestureAction.MoveBy
import dev.mirror.app.session.gestures.GestureAction.MoveTo
import dev.mirror.app.session.gestures.GestureAction.Scroll
import dev.mirror.app.session.gestures.GestureAction.ScrollEnd
import dev.mirror.app.session.gestures.GestureAction.ToggleKeyboard
import dev.mirror.app.session.gestures.GestureAction.Zoom
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GestureEngineTest {
    private class At(val x: Float, val y: Float)

    /** Una mano sobre el panel: lleva el reloj y avisa al motor como lo haría la vista. */
    private class Hand(mode: PointerMode = PointerMode.TRACKPAD) {
        val actions = mutableListOf<GestureAction>()
        val times = mutableListOf<Long>()
        var now = 10_000L
        val engine = GestureEngine {
            actions += it
            times += now
        }.apply { this.mode = mode }
        private val fingers = LinkedHashMap<Int, At>()

        /** Deja pasar el tiempo como la aplicación: con avisos y, si hay inercia, cuadro a cuadro. */
        fun pass(ms: Long) {
            val end = now + ms
            while (true) {
                val next = if (engine.coasting) minOf(now + 8, engine.wakeAt) else engine.wakeAt
                if (next > end) break
                now = maxOf(next, now)
                engine.advance(now)
            }
            now = end
        }

        fun down(id: Int, x: Float, y: Float) {
            fingers[id] = At(x, y)
            engine.down(id, x, y, now)
        }

        fun up(id: Int) {
            fingers.remove(id)
            engine.up(id, now)
        }

        /** Mueve varios dedos a la vez, en línea recta, con una muestra cada 8 ms. */
        fun move(ms: Long, vararg to: Pair<Int, At>, ease: (Float) -> Float = { it }) {
            val from = to.map { (id, _) -> fingers.getValue(id) }
            val steps = maxOf(1, ms / 8)
            for (i in 1..steps) {
                pass(ms * i / steps - ms * (i - 1) / steps)
                val part = ease(i.toFloat() / steps)
                to.forEachIndexed { n, (id, target) ->
                    val x = from[n].x + (target.x - from[n].x) * part
                    val y = from[n].y + (target.y - from[n].y) * part
                    fingers[id] = At(x, y)
                    engine.place(id, x, y)
                }
                engine.moved(now)
            }
        }

        fun tap(x: Float = 100f, y: Float = 100f, hold: Long = 60) {
            down(0, x, y)
            pass(hold)
            up(0)
        }

        fun taps(count: Int, gap: Long = 12, hold: Long = 60) {
            repeat(count) {
                down(it, 100f + 60 * it, 200f)
                pass(gap)
            }
            pass(hold)
            repeat(count) {
                up(it)
                pass(gap)
            }
        }

        fun moved(): At {
            val moves = actions.filterIsInstance<MoveBy>()
            return At(moves.sumOf { it.dx.toDouble() }.toFloat(), moves.sumOf { it.dy.toDouble() }.toFloat())
        }

        fun scrolled(): At {
            val moves = actions.filterIsInstance<Scroll>()
            return At(moves.sumOf { it.dx.toDouble() }.toFloat(), moves.sumOf { it.dy.toDouble() }.toFloat())
        }

        /** Todo menos las cantidades, sin repetir seguidos: la forma del gesto. */
        fun shape(): List<String> {
            val names = actions.map { if (it is Click) "Click ${it.button}" else it::class.simpleName!! }
            return names.filterIndexed { i, name -> i == 0 || names[i - 1] != name }
        }
    }

    private infix fun Float.at(y: Float) = At(this, y)

    /** Velocidad de un movimiento real de la mano: arranca y frena con suavidad. */
    private val natural = { t: Float -> t * t * t * (10 - 15 * t + 6 * t * t) }

    private val left = Click(MouseButton.LEFT)
    private val right = Click(MouseButton.RIGHT)

    // --- Panel táctil: toques ---

    @Test
    fun un_toque_es_un_clic_en_cuanto_se_levanta() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.pass(80)
        assertEquals(emptyList<GestureAction>(), hand.actions)
        hand.up(0)
        assertEquals(listOf<GestureAction>(left), hand.actions)
    }

    @Test
    fun un_toque_que_rueda_no_pierde_el_clic_ni_mueve_el_cursor() {
        for ((ms, distance) in listOf(40L to 9f, 90L to 9f, 160L to 7f, 240L to 4f, 450L to 3.5f)) {
            val hand = Hand()
            hand.down(0, 50f, 50f)
            hand.move(ms, 0 to ((50f + distance) at 50f))
            hand.up(0)
            assertEquals("$ms ms, $distance dp", listOf<GestureAction>(left), hand.actions)
        }
    }

    @Test
    fun mover_un_poco_el_cursor_no_hace_clic() {
        for ((ms, distance) in listOf(60L to 14f, 200L to 8f, 400L to 6f, 900L to 6f)) {
            val hand = Hand()
            hand.down(0, 50f, 50f)
            hand.move(ms, 0 to ((50f + distance) at 50f))
            hand.up(0)
            assertEquals("$ms ms, $distance dp", listOf("MoveBy"), hand.shape())
        }
    }

    @Test
    fun el_segundo_toque_no_espera() {
        val hand = Hand()
        hand.tap()
        val first = hand.now
        hand.pass(90)
        hand.tap(104f, 97f)
        assertEquals(listOf<GestureAction>(left, left), hand.actions)
        assertEquals(listOf(first, hand.now), hand.times)
    }

    @Test
    fun un_segundo_toque_lento_sigue_siendo_un_clic() {
        val hand = Hand()
        hand.tap()
        hand.pass(120)
        hand.tap(hold = 380)
        assertEquals(listOf<GestureAction>(left, left), hand.actions)
    }

    @Test
    fun dos_dedos_hacen_clic_derecho_aunque_no_lleguen_a_la_vez() {
        for (gap in listOf(0L, 15L, 50L)) {
            val hand = Hand()
            hand.taps(2, gap)
            assertEquals("separados $gap ms", listOf(Buzz, right), hand.actions)
        }
    }

    @Test
    fun tres_dedos_abren_el_teclado() {
        val hand = Hand()
        hand.taps(3, 20)
        assertEquals(listOf<GestureAction>(ToggleKeyboard), hand.actions)
    }

    @Test
    fun cuatro_dedos_o_un_apoyo_largo_no_hacen_nada() {
        for (count in 2..4) {
            val hand = Hand()
            hand.taps(count, hold = if (count == 4) 60 else 700)
            assertEquals(emptyList<GestureAction>(), hand.actions)
        }
    }

    // --- Panel táctil: cursor ---

    @Test
    fun despacio_el_cursor_va_mas_lento_que_el_dedo() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.move(1500, 0 to (90f at 50f))
        val moved = hand.moved()
        assertTrue("avanzó ${moved.x}", moved.x in 18f..30f)
        assertEquals(0f, moved.y, 0.01f)
    }

    @Test
    fun de_un_gesto_rapido_se_cruza_la_pantalla() {
        // La imagen de un PC de 1080p en horizontal mide 731 dp de ancho en el moto g60.
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.move(260, 0 to (300f at 50f), ease = natural)
        assertTrue("avanzó ${hand.moved().x}", hand.moved().x > 731f)
    }

    @Test
    fun la_aceleracion_crece_sin_escalones() {
        var before = PointerAcceleration.curve(0f)
        for (speed in 5..5000 step 5) {
            val gain = PointerAcceleration.curve(speed.toFloat())
            assertTrue("a $speed dp/s", gain >= before && gain - before < 0.03f)
            before = gain
        }
        assertTrue(before < 4.3f)
    }

    @Test
    fun el_ajuste_de_velocidad_multiplica() {
        fun travel(speed: Float) = Hand().run {
            engine.speed = speed
            down(0, 50f, 50f)
            move(300, 0 to (150f at 90f))
            moved()
        }
        assertEquals(travel(1f).x * 2, travel(2f).x, 0.05f)
        assertEquals(travel(1f).y * 2, travel(2f).y, 0.05f)
    }

    @Test
    fun el_cursor_arranca_sin_salto() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.move(400, 0 to (150f at 50f))
        val moves = hand.actions.filterIsInstance<MoveBy>()
        // Ninguna muestra adelanta más de lo que recorrió el dedo en ella por la ganancia.
        val steps = moves.zipWithNext { a, b -> b.dx - a.dx }
        assertTrue(moves.first().dx < 2f)
        assertTrue(steps.all { abs(it) < 0.8f })
    }

    // --- Panel táctil: arrastrar ---

    @Test
    fun la_pulsacion_larga_vibra_y_luego_arrastra() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.pass(510)
        assertEquals(listOf<GestureAction>(Buzz), hand.actions)
        hand.move(200, 0 to (90f at 50f))
        hand.up(0)
        assertEquals(listOf("Buzz", "DragStart", "MoveBy", "DragEnd"), hand.shape())
    }

    @Test
    fun rodar_al_apoyarse_no_impide_la_pulsacion_larga() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.move(140, 0 to (53f at 52f))
        hand.pass(400)
        assertEquals(listOf<GestureAction>(Buzz), hand.actions)
    }

    @Test
    fun afinar_muy_despacio_no_se_convierte_en_arrastre() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.move(2000, 0 to (62f at 50f))
        hand.up(0)
        assertEquals(listOf("MoveBy"), hand.shape())
        assertTrue(hand.moved().x > 4f)
    }

    @Test
    fun un_dedo_que_solo_descansa_no_pulsa_nada() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.pass(1500)
        hand.up(0)
        assertEquals(listOf<GestureAction>(Buzz), hand.actions)
    }

    @Test
    fun toque_y_toque_sostenido_arrastra() {
        val hand = Hand()
        hand.tap()
        hand.pass(100)
        hand.down(0, 102f, 101f)
        hand.move(200, 0 to (160f at 101f))
        hand.up(0)
        assertEquals(listOf("Click LEFT", "Buzz", "DragStart", "MoveBy", "DragEnd"), hand.shape())
    }

    @Test
    fun toque_y_apoyo_quieto_mantiene_pulsado() {
        val hand = Hand()
        hand.tap()
        hand.pass(100)
        hand.down(0, 102f, 101f)
        hand.pass(900)
        assertEquals(listOf(left, Buzz, DragStart), hand.actions)
        hand.up(0)
        assertEquals(DragEnd, hand.actions.last())
    }

    @Test
    fun moverse_un_rato_despues_de_un_clic_no_arrastra() {
        for ((pause, x) in listOf(350L to 100f, 100L to 200f)) {
            val hand = Hand()
            hand.tap()
            hand.pass(pause)
            hand.down(0, x, 100f)
            hand.move(200, 0 to ((x + 60) at 100f))
            hand.up(0)
            assertEquals(listOf("Click LEFT", "MoveBy"), hand.shape())
        }
    }

    @Test
    fun otro_dedo_releva_al_que_arrastra_sin_soltar_ni_saltar() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.pass(520)
        hand.move(200, 0 to (120f at 50f))
        hand.down(1, 300f, 300f)
        hand.move(80, 0 to (120f at 50f), 1 to (300f at 300f))
        val before = hand.moved()
        hand.up(0)
        assertFalse(DragEnd in hand.actions)
        hand.move(8, 1 to (301f at 300f))
        assertTrue("saltó ${hand.moved().x - before.x}", hand.moved().x - before.x < 2f)
        hand.move(200, 1 to (380f at 300f))
        assertTrue(hand.moved().x > before.x + 30)
        hand.up(1)
        assertEquals(1, hand.actions.count { it == DragStart })
        assertEquals(DragEnd, hand.actions.last())
    }

    // --- Panel táctil: dos dedos ---

    private fun Hand.twoDown(gap: Float = 60f) {
        down(0, 100f, 300f)
        pass(10)
        down(1, 100f + gap, 300f)
    }

    @Test
    fun dos_dedos_desplazan_y_no_mueven_el_cursor() {
        val hand = Hand()
        hand.twoDown()
        hand.move(300, 0 to (102f at 200f), 1 to (163f at 201f))
        hand.pass(60)
        hand.up(0)
        hand.up(1)
        assertEquals(listOf("Scroll", "ScrollEnd"), hand.shape())
        // Pierde solo lo que tardó en decidirse, y no se va de lado.
        assertEquals(-93f, hand.scrolled().y, 4f)
        assertEquals(0f, hand.scrolled().x, 0f)
    }

    @Test
    fun el_desplazamiento_sigue_por_inercia_y_se_frena() {
        val hand = Hand()
        hand.twoDown()
        hand.move(120, 0 to (100f at 180f), 1 to (160f at 180f))
        hand.up(0)
        hand.pass(20)
        hand.up(1)
        val byHand = hand.scrolled().y
        assertTrue(hand.engine.coasting)
        hand.pass(3000)
        assertFalse(hand.engine.coasting)
        val coasted = hand.scrolled().y - byHand
        // A 1000 dp/s y con 325 ms de freno son unos 325 dp.
        assertTrue("la inercia recorrió $coasted", coasted in -360f..-270f)
        assertEquals(ScrollEnd, hand.actions.last())
        assertEquals(1, hand.actions.count { it == ScrollEnd })
        val speeds = hand.actions.filterIsInstance<Scroll>().takeLast(40).map { abs(it.dy) }
        assertTrue(speeds.zipWithNext().all { (a, b) -> b <= a + 0.001f })
    }

    @Test
    fun un_cuadro_con_la_hora_algo_atrasada_no_altera_la_inercia() {
        fun coast(times: List<Long>) = Coasting().run {
            start(1000f to 0f, 100)
            times.map { step(it).first }
        }
        val uneven = coast(listOf(95, 108, 104, 116, 124))
        assertTrue("nunca retrocede", uneven.all { it >= 0f })
        assertEquals(coast(listOf(108, 116, 124)).sum(), uneven.sum(), 0.001f)
    }

    @Test
    fun frenar_antes_de_levantar_no_deja_inercia() {
        val hand = Hand()
        hand.twoDown()
        hand.move(120, 0 to (100f at 180f), 1 to (160f at 180f))
        hand.pass(90)
        hand.up(0)
        hand.up(1)
        assertFalse(hand.engine.coasting)
        assertEquals(ScrollEnd, hand.actions.last())
    }

    @Test
    fun el_toque_que_frena_la_inercia_no_hace_clic_y_el_siguiente_si() {
        val hand = Hand()
        hand.twoDown()
        hand.move(120, 0 to (100f at 180f), 1 to (160f at 180f))
        hand.up(0)
        hand.up(1)
        hand.pass(100)
        hand.tap()
        assertEquals(ScrollEnd, hand.actions.last())
        assertFalse(hand.engine.coasting)
        hand.pass(200)
        hand.tap()
        assertEquals(left, hand.actions.last())
    }

    @Test
    fun el_dedo_que_queda_tras_desplazar_no_mueve_el_cursor_por_accidente() {
        // Un tirón al levantar la mano, y un dedo que se queda apoyado y resbala despacio.
        for ((ms, distance) in listOf(60L to 25f, 400L to 9f)) {
            val hand = Hand()
            hand.twoDown()
            hand.move(200, 0 to (100f at 200f), 1 to (160f at 200f))
            hand.up(0)
            hand.move(ms, 1 to (160f at (200f - distance)))
            hand.up(1)
            assertFalse("$distance dp en $ms ms", hand.actions.any { it is MoveBy })
        }
    }

    @Test
    fun el_dedo_que_queda_puede_seguir_llevando_el_cursor_sin_salto() {
        val hand = Hand()
        hand.twoDown()
        hand.move(200, 0 to (100f at 200f), 1 to (160f at 200f))
        hand.up(0)
        hand.move(400, 1 to (260f at 200f))
        val moves = hand.actions.filterIsInstance<MoveBy>()
        assertTrue(moves.isNotEmpty())
        assertTrue(moves.first().dx < 3f)
        assertEquals(ScrollEnd, hand.actions[hand.actions.indexOf(moves.first()) - 1])
    }

    @Test
    fun apoyar_otro_dedo_mientras_se_mueve_el_cursor_no_da_un_salto() {
        val hand = Hand()
        hand.down(0, 100f, 100f)
        hand.move(200, 0 to (180f at 100f))
        val before = hand.moved()
        hand.down(1, 400f, 400f)
        hand.move(40, 0 to (181f at 101f), 1 to (400f at 401f))
        hand.up(1)
        hand.move(40, 0 to (184f at 101f))
        hand.up(0)
        assertEquals(before.x, hand.moved().x, 0f)
        assertEquals(before.y, hand.moved().y, 0f)
        assertFalse(right in hand.actions)
    }

    @Test
    fun el_pellizco_amplia_alrededor_de_los_dedos() {
        val hand = Hand()
        hand.twoDown(60f)
        hand.move(300, 0 to (40f at 300f), 1 to (220f at 300f))
        hand.up(0)
        hand.up(1)
        assertEquals(listOf("Zoom"), hand.shape())
        val zooms = hand.actions.filterIsInstance<Zoom>()
        val total = zooms.fold(1f) { all, it -> all * it.factor }
        // De unos 84 dp (60 más los 24 de la decisión) a 180.
        assertEquals(180f / 87f, total, 0.15f)
        assertTrue(zooms.all { abs(it.x - 130f) < 0.5f && it.y == 300f && it.factor < 1.1f })
    }

    @Test
    fun un_pellizco_con_un_dedo_fijo_tambien_vale() {
        val hand = Hand()
        hand.twoDown(80f)
        hand.move(300, 0 to (100f at 300f), 1 to (320f at 300f))
        assertEquals(listOf("Zoom"), hand.shape())
    }

    @Test
    fun desplazar_en_diagonal_no_se_confunde_con_un_pellizco() {
        val hand = Hand()
        hand.twoDown()
        hand.move(300, 0 to (170f at 220f), 1 to (238f at 214f))
        assertEquals(listOf("Scroll"), hand.shape())
        assertTrue(hand.scrolled().x > 50f && hand.scrolled().y < -50f)
    }

    // --- Toque directo ---

    @Test
    fun directo_un_toque_pulsa_donde_se_toca() {
        val hand = Hand(PointerMode.DIRECT)
        hand.down(0, 50f, 70f)
        hand.move(80, 0 to (54f at 73f))
        hand.up(0)
        assertEquals(listOf(MoveTo(50f, 70f), left), hand.actions)
    }

    @Test
    fun directo_dos_toques_caen_en_el_mismo_punto() {
        val hand = Hand(PointerMode.DIRECT)
        hand.tap(50f, 70f)
        hand.pass(100)
        hand.tap(61f, 60f)
        assertEquals(listOf(MoveTo(50f, 70f), left, MoveTo(50f, 70f), left), hand.actions)
        hand.actions.clear()
        hand.pass(100)
        hand.tap(90f, 70f)
        assertEquals("otro objetivo", listOf(MoveTo(90f, 70f), left), hand.actions)
    }

    @Test
    fun directo_un_dedo_desplaza_lo_que_toca_y_sigue_por_inercia() {
        val hand = Hand(PointerMode.DIRECT)
        hand.down(0, 50f, 300f)
        hand.move(120, 0 to (50f at 180f))
        hand.up(0)
        assertTrue(hand.engine.coasting)
        hand.pass(3000)
        assertEquals(listOf("MoveTo", "Scroll", "ScrollEnd"), hand.shape())
        assertEquals(MoveTo(50f, 300f), hand.actions.first())
        assertTrue(hand.scrolled().y < -300f)
    }

    @Test
    fun directo_la_pulsacion_larga_es_clic_derecho_al_soltar() {
        val hand = Hand(PointerMode.DIRECT)
        hand.tap(50f, 70f, hold = 600)
        assertEquals(listOf(Buzz, MoveTo(50f, 70f), right), hand.actions)
    }

    @Test
    fun directo_la_pulsacion_larga_con_movimiento_arrastra_desde_el_punto_tocado() {
        val hand = Hand(PointerMode.DIRECT)
        hand.down(0, 50f, 70f)
        hand.pass(520)
        hand.move(200, 0 to (150f at 70f))
        hand.up(0)
        assertEquals(listOf(Buzz, MoveTo(50f, 70f), DragStart), hand.actions.take(3))
        assertEquals(listOf("Buzz", "MoveTo", "DragStart", "MoveTo", "DragEnd"), hand.shape())
        val last = hand.actions.filterIsInstance<MoveTo>().last()
        assertEquals(146f, last.x, 0.5f)
    }

    @Test
    fun directo_dos_dedos_mueven_y_amplian_la_vista() {
        val hand = Hand(PointerMode.DIRECT)
        hand.twoDown()
        hand.move(200, 0 to (140f at 250f), 1 to (200f at 250f))
        hand.up(0)
        hand.move(80, 1 to (300f at 300f))
        hand.up(1)
        assertEquals(listOf("Zoom"), hand.shape())
        val zooms = hand.actions.filterIsInstance<Zoom>()
        assertEquals(40f, zooms.sumOf { it.dx.toDouble() }.toFloat(), 9f)
        assertEquals(-50f, zooms.sumOf { it.dy.toDouble() }.toFloat(), 9f)
    }

    @Test
    fun directo_toque_de_dos_dedos_es_clic_derecho_donde_apunto_el_primero() {
        val hand = Hand(PointerMode.DIRECT)
        hand.taps(2)
        assertEquals(listOf(Buzz, MoveTo(100f, 200f), right), hand.actions)
    }

    // --- Situaciones difíciles ---

    @Test
    fun si_android_cancela_el_gesto_se_suelta_el_boton() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.pass(520)
        hand.move(100, 0 to (90f at 50f))
        hand.engine.cancel()
        assertEquals(DragEnd, hand.actions.last())
        // El dedo sigue apoyado: hasta que se levante no significa nada.
        hand.actions.clear()
        hand.move(100, 0 to (190f at 50f))
        hand.up(0)
        assertEquals(emptyList<GestureAction>(), hand.actions)
    }

    @Test
    fun cambiar_de_modo_suelta_lo_que_hubiera() {
        val hand = Hand()
        hand.down(0, 50f, 50f)
        hand.pass(520)
        hand.move(100, 0 to (90f at 50f))
        hand.engine.mode = PointerMode.DIRECT
        assertEquals(DragEnd, hand.actions.last())
    }

    @Test
    fun atender_tarde_los_toques_no_cambia_lo_que_significan() {
        // El aviso de la pulsación larga nunca llega: los toques se procesan juntos después.
        val actions = mutableListOf<GestureAction>()
        val engine = GestureEngine { actions += it }
        engine.down(0, 50f, 50f, 1_000)
        engine.place(0, 51f, 50f)
        engine.moved(1_300)
        engine.place(0, 90f, 50f)
        engine.moved(1_700)
        engine.up(0, 1_710)
        assertEquals(listOf("Buzz", "DragStart", "MoveBy", "DragEnd"), actions.map { it::class.simpleName })
    }

    @Test
    fun ninguna_secuencia_deja_el_boton_pulsado_ni_hace_saltar_el_cursor() {
        for (seed in 1..400) {
            val random = Random(seed)
            val hand = Hand(if (seed % 2 == 0) PointerMode.TRACKPAD else PointerMode.DIRECT)
            val at = HashMap<Int, At>()
            repeat(120) {
                val fresh = (0..4).filter { it !in at }
                when (random.nextInt(10)) {
                    in 0..1 -> if (fresh.isNotEmpty()) {
                        val id = fresh.random(random)
                        at[id] = At(random.nextInt(400).toFloat(), random.nextInt(800).toFloat())
                        hand.down(id, at.getValue(id).x, at.getValue(id).y)
                    }
                    in 2..3 -> at.keys.randomOrNull(random)?.let {
                        at -= it
                        hand.up(it)
                    }
                    4 -> hand.pass(random.nextLong(700))
                    5 -> if (random.nextInt(8) == 0) {
                        hand.engine.cancel()
                        at.clear()
                    }
                    else -> if (at.isNotEmpty()) {
                        val before = hand.actions.size
                        val reach = random.nextInt(1, 60).toFloat()
                        val targets = at.map { (id, p) ->
                            val to = At(p.x + reach * random.nextFloat(), p.y - reach * random.nextFloat())
                            at[id] = to
                            id to to
                        }
                        hand.move(random.nextLong(8, 120), *targets.toTypedArray())
                        val moves = hand.actions.drop(before).filterIsInstance<MoveBy>()
                        val total = moves.sumOf { hypot(it.dx, it.dy).toDouble() }
                        assertTrue("semilla $seed: $total", total <= reach * 1.5 * 4.3)
                    }
                }
                val held = hand.actions.count { it == DragStart } - hand.actions.count { it == DragEnd }
                assertTrue("semilla $seed", held == 0 || held == 1 && at.isNotEmpty())
            }
            at.keys.toList().forEach(hand::up)
            hand.pass(4000)
            val held = hand.actions.count { it == DragStart } - hand.actions.count { it == DragEnd }
            assertEquals("semilla $seed", 0, held)
            assertFalse(hand.engine.coasting)
            assertEquals(GestureEngine.NEVER, hand.engine.wakeAt)
            // Cada desplazamiento se cierra una vez.
            val scrolls = hand.shape().filter { it.startsWith("Scroll") }
            assertTrue("semilla $seed", scrolls.isEmpty() || scrolls.last() == "ScrollEnd")
        }
    }
}
