package dev.mirror.app.control

import dev.mirror.app.control.AndroidGestureModel.Action
import dev.mirror.app.control.AndroidGestureModel.Event
import kotlin.math.abs
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** El motor contra un Android simulado, con la espera de cada respuesta incluida. */
class GestureEngineTest {
    private val width = 1080
    private val height = 2460
    private val density = 2.75f
    private val slop = 22

    private inner class Phone(private val replyMs: Long = 2, sampleMs: Long = 8) {
        val engine = GestureEngine(GestureEngine.Screen(width, height, density, slop))
        val android = AndroidGestureModel(sampleMs)
        var now = 1_000L
        private var reply: Pair<Long, Boolean>? = null
        val events get() = android.events
        val actions get() = events.map { it.action }

        /** Avanza milisegundo a milisegundo, como el hilo de entrada con su temporizador. */
        fun pass(ms: Long) = repeat(ms.toInt()) { step(); now++ }

        fun step() {
            if (android.busy && android.deliver(now)) reply = now + replyMs to true
            reply?.let { (at, ok) ->
                if (now >= at) {
                    reply = null
                    engine.finished(ok, now)
                }
            }
            // Se pregunta siempre: es el motor quien debe callar hasta tener la respuesta.
            val strokes = engine.next(now) ?: return
            check(reply == null) { "no esperó la respuesta" }
            if (!android.dispatch(strokes, now)) reply = now + replyMs to false
            else if (android.deliver(now)) reply = now + replyMs to true
        }

        fun localTouch() {
            if (android.localTouch(now)) reply = now + replyMs to false
        }

        /** Sin nadie tocando, Android no debe haber rechazado nada. */
        fun checkClean() = assertEquals(emptyList<String>(), android.rejections)
    }

    private fun Phone.click(x: Int, y: Int, holdMs: Long = 80) {
        engine.down(0, x, y)
        pass(holdMs)
        engine.up(0, x, y)
        pass(20)
    }

    private fun Event.position(finger: Int = 0) = at.getValue(finger)

    @Test
    fun un_clic_llega_entero_y_en_su_sitio() = with(Phone()) {
        engine.down(0, 300, 700)
        pass(90)
        engine.up(0, 300, 700)
        pass(10)
        assertEquals(listOf(Action.DOWN, Action.UP), actions)
        assertTrue(events.all { it.position() == 300 to 700 })
        assertEquals(1_000L, events[0].time)
        assertTrue("${events[1].time}", events[1].time - 1_090 <= 1)
        checkClean()
    }

    @Test
    fun el_arrastre_va_pegado_al_raton() = with(Phone()) {
        engine.down(0, 100, 100)
        pass(5)
        var x = 100
        repeat(300) {
            x += 3
            engine.move(0, x, 100 + it)
            pass(1)
            val shown = events.last().position().first
            assertTrue("va ${x - shown} px por detrás", x - shown <= 3 * 5)
        }
        engine.up(0, x, 399)
        pass(5)
        assertEquals(x to 399, events.last().position())
        assertEquals(Action.UP, actions.last())
        assertTrue("pocos movimientos: ${events.size}", events.size > 60)
        checkClean()
    }

    @Test
    fun el_raton_quieto_no_envia_nada() = with(Phone()) {
        engine.down(0, 100, 100)
        pass(5)
        repeat(100) { engine.move(0, 100, 100); pass(3) }
        assertEquals(listOf(Action.DOWN), actions)
        checkClean()
    }

    @Test
    fun un_clic_que_llega_de_golpe_dura_lo_suficiente() = with(Phone()) {
        engine.down(0, 50, 60)
        engine.up(0, 50, 60)
        pass(60)
        assertEquals(listOf(Action.DOWN, Action.UP), actions)
        assertTrue(events[1].time - events[0].time in 16..40)
        checkClean()
    }

    @Test
    fun el_doble_clic_que_llega_de_golpe_sigue_siendo_doble() = with(Phone()) {
        repeat(2) { engine.down(0, 50, 60); engine.up(0, 50, 60) }
        pass(200)
        assertEquals(listOf(Action.DOWN, Action.UP, Action.DOWN, Action.UP), actions)
        // Android no acepta como doble toque uno que llega antes de 40 ms ni después de 300.
        assertTrue(events[2].time - events[1].time in 40..100)
        checkClean()
    }

    @Test
    fun soltar_en_otro_punto_mueve_antes_de_soltar() = with(Phone()) {
        engine.down(0, 100, 100)
        pass(20)
        engine.up(0, 180, 260)
        pass(5)
        assertEquals(listOf(Action.DOWN, Action.MOVE, Action.UP), actions)
        assertEquals(180 to 260, events.last().position())
        checkClean()
    }

    @Test
    fun pellizco_con_los_dos_dedos_en_cada_segmento() = with(Phone()) {
        engine.down(0, 500, 1000)
        engine.down(1, 580, 1400)
        pass(10)
        repeat(50) {
            engine.move(0, 500 - it, 1000 - 4 * it)
            engine.move(1, 580 + it, 1400 + 4 * it)
            pass(8)
        }
        engine.up(0, 451, 804)
        engine.up(1, 629, 1596)
        pass(10)
        assertEquals(listOf(Action.DOWN, Action.POINTER_DOWN), actions.take(2))
        assertEquals(listOf(Action.POINTER_UP, Action.UP), actions.takeLast(2))
        val lastMove = events.last { it.action == Action.MOVE }
        assertEquals(451 to 804, lastMove.position(0))
        assertEquals(629 to 1596, lastMove.position(1))
        checkClean()
    }

    @Test
    fun un_dedo_nuevo_se_suma_a_un_arrastre() = with(Phone()) {
        engine.down(0, 500, 1000)
        pass(30)
        engine.move(0, 520, 1000)
        engine.down(1, 100, 100)
        engine.move(1, 130, 100)
        pass(10)
        assertEquals(listOf(Action.DOWN, Action.MOVE, Action.POINTER_DOWN, Action.MOVE), actions)
        assertEquals(100 to 100, events[2].position(1))
        assertEquals(130 to 100, events[3].position(1))
        checkClean()
    }

    @Test
    fun levantar_un_dedo_y_apoyar_otro_conserva_el_orden() = with(Phone()) {
        engine.down(0, 10, 10); engine.down(1, 20, 20)
        pass(30)
        engine.up(0, 10, 10); engine.down(2, 30, 30); engine.up(1, 20, 20)
        pass(60)
        engine.up(2, 30, 30)
        pass(30)
        assertEquals(
            listOf(Action.DOWN to 0, Action.POINTER_DOWN to 1, Action.POINTER_UP to 0, Action.POINTER_DOWN to 2,
                Action.POINTER_UP to 1, Action.UP to 2),
            events.map { it.action to it.finger },
        )
        checkClean()
    }

    @Test
    fun una_pulsacion_repetida_no_deja_el_dedo_pegado() = with(Phone()) {
        engine.down(0, 10, 10)
        pass(30)
        engine.down(0, 400, 400)
        pass(80)
        engine.up(0, 400, 400)
        pass(30)
        assertEquals(listOf(Action.DOWN, Action.UP, Action.DOWN, Action.UP), actions)
        assertEquals(400 to 400, events.last().position())
        checkClean()
    }

    @Test
    fun soltar_o_mover_lo_que_no_esta_pulsado_no_hace_nada() = with(Phone()) {
        engine.up(0, 10, 10)
        engine.move(0, 20, 20)
        engine.move(3, 30, 30)
        pass(30)
        assertEquals(emptyList<Event>(), events)
    }

    @Test
    fun si_alguien_toca_la_pantalla_el_siguiente_clic_funciona() = with(Phone()) {
        engine.down(0, 100, 100)
        pass(20)
        engine.move(0, 200, 200)
        pass(1)
        localTouch()
        repeat(20) { engine.move(0, 200 + it, 200); pass(4) }
        engine.up(0, 220, 200)
        pass(20)
        assertEquals(Action.CANCEL, actions.last())
        val before = events.size
        click(640, 480)
        assertEquals(listOf(Action.DOWN, Action.UP), actions.drop(before))
        assertEquals(640 to 480, events.last().position())
    }

    @Test
    fun si_alguien_toca_mientras_no_hay_nada_en_vuelo_tambien_se_recupera() = with(Phone()) {
        engine.down(0, 100, 100)
        pass(50)
        // Aquí Android cancela sin avisar: solo se sabe al enviar el siguiente segmento.
        localTouch()
        engine.up(0, 100, 100)
        pass(30)
        val before = events.size
        click(640, 480)
        assertEquals(listOf(Action.DOWN, Action.UP), actions.drop(before))
    }

    @Test
    fun si_android_rechaza_el_primer_toque_se_reintenta() = with(Phone()) {
        android.failFresh = 1
        click(300, 300)
        pass(150)
        assertEquals(listOf(Action.DOWN, Action.UP), actions)
    }

    @Test
    fun si_android_rechaza_siempre_no_se_insiste_sin_fin() = with(Phone()) {
        android.failFresh = 1_000
        click(300, 300)
        pass(3_000)
        assertEquals(emptyList<Event>(), events)
        assertTrue("intentos: ${1_000 - android.failFresh}", 1_000 - android.failFresh <= 4)
        android.failFresh = 0
        click(300, 300)
        assertEquals(listOf(Action.DOWN, Action.UP), actions)
    }

    @Test
    fun soltar_todo_cancela_sin_pulsar_nada() = with(Phone()) {
        engine.down(0, 100, 100)
        engine.down(1, 200, 100)
        pass(20)
        engine.cancelAll()
        pass(10)
        assertEquals(listOf(Action.DOWN, Action.POINTER_DOWN, Action.CANCEL), actions)
        engine.move(0, 150, 150)
        engine.up(0, 150, 150)
        pass(30)
        assertEquals(3, events.size)
        click(10, 10)
        assertEquals(listOf(Action.DOWN, Action.UP), actions.drop(3))
    }

    @Test
    fun soltar_todo_olvida_lo_que_no_llego_a_pulsarse() = with(Phone()) {
        engine.down(0, 100, 100)
        engine.cancelAll()
        pass(50)
        assertEquals(emptyList<Event>(), events)
        engine.up(0, 100, 100)
        pass(50)
        assertEquals(emptyList<Event>(), events)
    }

    @Test
    fun soltar_todo_anula_tambien_el_reintento() = with(Phone()) {
        android.failFresh = 1
        engine.down(0, 100, 100)
        pass(1)
        engine.cancelAll()
        pass(300)
        assertEquals(emptyList<Event>(), events)
    }

    @Test
    fun mas_dedos_de_los_que_admite_android_no_rompen_nada() = with(Phone()) {
        repeat(14) { engine.down(it, 10 * it, 10) }
        pass(30)
        repeat(14) { engine.up(it, 10 * it, 10) }
        pass(60)
        assertEquals(10, events.count { it.action == Action.DOWN || it.action == Action.POINTER_DOWN })
        assertEquals(Action.UP, actions.last())
        checkClean()
    }

    @Test
    fun se_sabe_cuando_la_app_ya_reacciono_al_ultimo_toque() = with(Phone()) {
        assertEquals(now, engine.settledAt(now))
        engine.down(0, 10, 10)
        assertEquals(null, engine.settledAt(now))
        pass(50)
        assertEquals("con el dedo apoyado se puede escribir", now, engine.settledAt(now))
        engine.up(0, 10, 10)
        pass(10)
        val ready = checkNotNull(engine.settledAt(now))
        assertEquals(events.last().time + 100, ready)
        pass(200)
        assertEquals(now, engine.settledAt(now))
    }

    /** Velocidad al soltar como la calcula Android 11 y 12: solo mira los movimientos, no cuándo se suelta. */
    private fun releaseSpeed(events: List<Event>, finger: Int): Float {
        val samples = ArrayList<Pair<Long, Pair<Int, Int>>>()
        for (e in events) when (e.action) {
            Action.DOWN -> { samples.clear(); samples += e.time to e.position(finger) }
            Action.MOVE -> {
                if (samples.isNotEmpty() && e.time - samples.last().first >= 40) samples.clear()
                samples += e.time to e.position(finger)
            }
            else -> Unit
        }
        val recent = samples.filter { samples.last().first - it.first <= 100 }
        val (t0, p0) = recent.first()
        val (t1, p1) = recent.last()
        if (t1 == t0) return 0f
        return (abs(p1.first - p0.first) + abs(p1.second - p0.second)).toFloat() / (t1 - t0)
    }

    @Test
    fun detenerse_antes_de_soltar_no_lanza_la_lista() = with(Phone()) {
        engine.down(0, 500, 1500)
        pass(10)
        repeat(20) { engine.move(0, 500, 1500 - 30 * it); pass(8) }
        pass(300)
        engine.up(0, 500, 930)
        pass(10)
        assertTrue("${releaseSpeed(events, 0)} px/ms", releaseSpeed(events, 0) < 0.1f)
        checkClean()
    }

    @Test
    fun soltar_en_movimiento_conserva_el_impulso() = with(Phone()) {
        engine.down(0, 500, 1500)
        pass(10)
        repeat(20) { engine.move(0, 500, 1500 - 30 * it); pass(8) }
        engine.up(0, 500, 930)
        pass(10)
        assertTrue("${releaseSpeed(events, 0)} px/ms", releaseSpeed(events, 0) > 2f)
        checkClean()
    }

    @Test
    fun un_clic_no_se_mueve_ni_un_pixel() = with(Phone()) {
        click(300, 300, holdMs = 900)
        assertEquals(listOf(Action.DOWN, Action.UP), actions)
        checkClean()
    }

    // --- Rueda ---

    private val notch = GestureEngine.NOTCH_DP * density

    /** Desplazamientos completos: dónde empieza, dónde acaba. */
    private fun swipes(events: List<Event>): List<Pair<Pair<Int, Int>, Pair<Int, Int>>> {
        val downs = events.filter { it.action == Action.DOWN }
        val ups = events.filter { it.action == Action.UP }
        assertEquals(downs.size, ups.size)
        return downs.zip(ups) { d, u -> d.at.values.single() to u.at.values.single() }
    }

    @Test
    fun una_muesca_es_un_deslizamiento_corto_donde_esta_el_raton() = with(Phone()) {
        engine.move(0, 400, 1200)
        engine.scroll(0f, -1f)
        pass(200)
        val (from, to) = swipes(events).single()
        assertEquals(400 to 1200, from)
        // Rueda hacia abajo: el dedo sube. Lo que Android descuenta al arrancar va aparte.
        assertEquals((1200 - notch - slop).toDouble(), to.second.toDouble(), 2.0)
        assertTrue(abs(to.first - 400) <= 1)
        assertTrue("no debe lanzar", releaseSpeed(events, GestureEngine.WHEEL) < 0.1f)
        checkClean()
    }

    @Test
    fun la_rueda_responde_enseguida() = with(Phone()) {
        engine.move(0, 400, 1200)
        engine.scroll(0f, 1f)
        pass(15)
        val moves = events.filter { it.action == Action.MOVE }
        assertTrue("al menos un movimiento en 15 ms", moves.isNotEmpty())
        assertTrue(moves.first().at.values.single().second > 1200)
    }

    @Test
    fun las_muescas_seguidas_suman_todo_el_recorrido() = with(Phone()) {
        engine.move(0, 400, 1200)
        repeat(12) { engine.scroll(0f, -1f); pass(35) }
        pass(1_500)
        val total = swipes(events).sumOf { (from, to) -> from.second - to.second - slop }
        assertEquals((12 * notch).toDouble(), total.toDouble(), 12.0)
        checkClean()
    }

    @Test
    fun el_panel_tactil_del_pc_suma_fracciones() = with(Phone()) {
        engine.move(0, 400, 1200)
        repeat(60) { engine.scroll(0f, 1f / 40); pass(16) }
        pass(300)
        val total = swipes(events).sumOf { (from, to) -> to.second - from.second - slop }
        assertEquals((1.5f * notch).toDouble(), total.toDouble(), 6.0)
        checkClean()
    }

    @Test
    fun la_rueda_no_sale_de_la_zona_segura_ni_recarga_la_pagina() = with(Phone()) {
        val random = Random(7)
        repeat(300) {
            engine.move(0, random.nextInt(width), random.nextInt(height))
            engine.scroll(if (random.nextInt(4) == 0) 1f - 2f * random.nextInt(2) else 0f, 3f - 6f * random.nextFloat())
            pass(random.nextLong(120))
        }
        pass(4_000)
        val edge = (40 * density).toInt()
        for ((from, to) in swipes(events)) for ((x, y) in listOf(from, to)) {
            assertTrue("$x,$y toca un borde del sistema", x in edge..width - edge && y in edge..height - edge)
        }
        for ((from, to) in swipes(events)) {
            assertTrue("baja demasiado: recargaría la página", to.second - from.second <= 121 * density)
        }
        checkClean()
    }

    @Test
    fun el_clic_tras_la_rueda_no_se_pierde() = with(Phone()) {
        engine.move(0, 400, 1200)
        engine.scroll(0f, -1f)
        pass(12)
        engine.down(0, 410, 1210)
        pass(90)
        engine.up(0, 410, 1210)
        pass(100)
        assertEquals(410 to 1210, events.last().position())
        val swipe = events.takeWhile { it.action != Action.UP } + events.first { it.action == Action.UP }
        assertTrue("la lista seguiría corriendo y se tragaría el clic", releaseSpeed(swipe, GestureEngine.WHEEL) < 0.1f)
        checkClean()
    }

    @Test
    fun un_clic_justo_al_empezar_la_rueda_no_pulsa_dos_veces() = with(Phone()) {
        engine.move(0, 400, 1200)
        engine.scroll(0f, -1f)
        pass(1)
        engine.down(0, 900, 300)
        pass(60)
        engine.up(0, 900, 300)
        pass(60)
        assertEquals(listOf(Action.DOWN, Action.CANCEL, Action.DOWN, Action.UP), actions)
        assertEquals(900 to 300, events.last().position())
    }

    @Test
    fun si_no_hay_sitio_para_deslizar_no_se_pulsa_nada() {
        // En la segunda cabe algo, pero menos de lo que Android considera un desplazamiento.
        for (side in listOf(270, 318)) with(Phone()) {
            engine.resize(GestureEngine.Screen(side, side, density, slop))
            engine.scroll(0f, 5f)
            pass(500)
            assertTrue("$actions", Action.UP !in actions && events.size <= 2 && !android.touching)
        }
    }

    @Test
    fun la_rueda_con_un_dedo_apoyado_se_ignora() = with(Phone()) {
        engine.down(0, 400, 1200)
        pass(20)
        engine.scroll(0f, 1f)
        pass(100)
        engine.up(0, 400, 1200)
        pass(200)
        assertEquals(listOf(Action.DOWN, Action.UP), actions)
    }

    @Test
    fun al_girar_se_cancela_y_se_usa_el_tamano_nuevo() = with(Phone()) {
        engine.down(0, 100, 2000)
        pass(20)
        engine.resize(GestureEngine.Screen(height, width, density, slop))
        pass(20)
        assertEquals(Action.CANCEL, actions.last())
        engine.move(0, 2000, 500)
        engine.scroll(0f, 1f)
        pass(200)
        assertEquals(2000 to 500, swipes(events.drop(2)).single().first)
    }

    // --- Al azar ---

    @Test
    fun nada_se_pierde_ni_se_rechaza_con_entrada_al_azar() {
        repeat(400) { seed ->
            val random = Random(seed)
            with(Phone(replyMs = random.nextLong(0, 12), sampleMs = listOf(8L, 11L, 16L).random(random))) {
                val pressed = HashMap<Int, Pair<Int, Int>>()
                val downs = ArrayList<Pair<Int, Pair<Int, Int>>>()
                val ups = ArrayList<Pair<Int, Pair<Int, Int>>>()
                var inGesture = 0
                repeat(120) {
                    val id = random.nextInt(4)
                    val at = random.nextInt(width) to random.nextInt(height)
                    when {
                        id in pressed && random.nextInt(3) > 0 -> { engine.move(id, at.first, at.second); pressed[id] = at }
                        id in pressed -> { engine.up(id, at.first, at.second); pressed -= id; ups += id to at }
                        random.nextInt(3) == 0 -> {
                            engine.down(id, at.first, at.second)
                            if (pressed.isEmpty()) inGesture = 0
                            // Android no distingue más de diez dedos en un mismo gesto.
                            if (++inGesture <= 10) { pressed[id] = at; downs += id to at }
                        }
                        else -> engine.move(id, at.first, at.second)
                    }
                    pass(random.nextLong(25))
                }
                for ((id, at) in pressed.toMap()) { engine.up(id, at.first, at.second); ups += id to at }
                pass(5_000)
                assertEquals("semilla $seed", emptyList<String>(), android.rejections)
                assertTrue("semilla $seed: quedó algo pulsado", !android.touching)
                val seenDowns = events.filter { it.action == Action.DOWN || it.action == Action.POINTER_DOWN }
                    .map { it.finger to it.position(it.finger) }
                val seenUps = events.filter { it.action == Action.UP || it.action == Action.POINTER_UP }
                    .map { it.finger to it.position(it.finger) }
                assertEquals("semilla $seed", downs, seenDowns)
                // Los que se sueltan en el mismo segmento salen en el orden en que se apoyaron.
                for (id in 0..3) {
                    val expected = ups.filter { it.first == id }.map { it.second }
                    val seen = seenUps.filter { it.first == id }.map { it.second }
                    assertEquals("semilla $seed", expected.map { it.second }, seen.map { it.second })
                    assertTrue("semilla $seed", expected.zip(seen).all { (a, b) -> abs(a.first - b.first) <= 1 })
                }
            }
        }
    }

    @Test
    fun con_toques_ajenos_al_azar_siempre_se_recupera() {
        repeat(300) { seed ->
            val random = Random(seed + 10_000)
            with(Phone(replyMs = random.nextLong(0, 8))) {
                repeat(80) {
                    val id = random.nextInt(3)
                    val x = random.nextInt(width)
                    val y = random.nextInt(height)
                    when (random.nextInt(9)) {
                        0, 1 -> engine.down(id, x, y)
                        2, 3 -> engine.up(id, x, y)
                        4 -> localTouch()
                        5 -> engine.scroll(0f, random.nextFloat() * 4 - 2)
                        6 -> if (random.nextInt(6) == 0) engine.cancelAll()
                        else -> engine.move(id, x, y)
                    }
                    pass(random.nextLong(20))
                }
                engine.cancelAll()
                pass(3_000)
                assertTrue("semilla $seed: quedó algo pulsado", !android.touching)
                val before = events.size
                click(640, 480)
                pass(100)
                assertEquals("semilla $seed", listOf(Action.DOWN, Action.UP), actions.drop(before))
            }
        }
    }
}
