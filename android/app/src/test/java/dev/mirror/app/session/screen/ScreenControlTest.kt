package dev.mirror.app.session.screen

import dev.mirror.app.core.MouseButton
import dev.mirror.app.core.PointerMode
import dev.mirror.app.core.Codec
import dev.mirror.app.core.StreamInfo
import dev.mirror.app.core.StreamKind
import dev.mirror.app.session.FakeCore
import dev.mirror.app.session.FakeCore.Button
import dev.mirror.app.session.FakeCore.Pointer
import dev.mirror.app.session.FakeCore.Wheel
import dev.mirror.app.session.Keys
import dev.mirror.app.session.ModifierKey
import dev.mirror.app.session.PcInput
import dev.mirror.app.session.gestures.GestureAction
import dev.mirror.app.session.gestures.GestureEngine
import kotlin.math.abs
import kotlin.math.roundToInt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Del dedo al PC, con las medidas del moto g60 en horizontal y un PC de 1920x1080. */
class ScreenControlTest {
    private val density = 2.625f
    private val core = FakeCore()
    private var keyboard = 0
    private var buzzes = 0
    private var clicks = 0
    private val input = PcInput(core, { "pc" }, { core.now }, {}).apply { open = true }
    private val screen = ScreenControl(input, density, { core.now }, object : ScreenControl.Effects {
        override fun buzz() { buzzes++ }
        override fun toggleKeyboard() { keyboard++ }
        override fun clicked() { clicks++ }
    }).apply {
        setArea(100f, 0f, 2460f, 1080f)
        setStream(StreamInfo(StreamKind.PC_SCREEN, Codec.HEVC, 1920, 1080, 60, 1920, 1080, 0))
        cursorReported(32768, 32768, true, 1, 0)
    }
    private val engine = GestureEngine { screen.perform(it) }

    private var x = 0f
    private var y = 0f

    private fun mode(mode: PointerMode) {
        engine.mode = mode
        screen.mode = mode
    }

    private fun down(px: Float, py: Float) {
        x = px
        y = py
        engine.down(0, x / density, y / density, core.now)
        screen.flush()
    }

    private fun move(px: Float, py: Float, ms: Long) {
        val steps = (ms / 8).toInt().coerceAtLeast(1)
        val dx = (px - x) / steps
        val dy = (py - y) / steps
        repeat(steps) {
            core.now += ms / steps
            x += dx
            y += dy
            engine.place(0, x / density, y / density)
            engine.moved(core.now)
            screen.flush()
        }
    }

    private fun up() {
        engine.up(0, core.now)
        screen.flush()
    }

    private fun pass(ms: Long) {
        core.now += ms
        engine.advance(core.now)
        screen.flush()
    }

    private fun tap(px: Float = 1200f, py: Float = 500f) {
        down(px, py)
        core.now += 70
        up()
    }

    /** Las reglas de Windows: segundo clic a tiempo y a 2 píxeles como mucho del primero. */
    private fun doubleClicks(limitMs: Long = 500): Int {
        var count = 0
        var last: Pair<Long, Button>? = null
        core.sent.forEachIndexed { i, it ->
            if (it !is Button || !it.down || it.button != MouseButton.LEFT) return@forEachIndexed
            val before = last
            fun pixel(wire: Int, size: Int) = (wire / 65535f * (size - 1)).roundToInt()
            if (before != null && core.times[i] - before.first <= limitMs &&
                abs(pixel(it.x, 1920) - pixel(before.second.x, 1920)) <= 2 &&
                abs(pixel(it.y, 1080) - pixel(before.second.y, 1080)) <= 2
            ) {
                count++
                last = null
            } else {
                last = core.times[i] to it
            }
        }
        return count
    }

    private val lastPointer get() = core.sent.filterIsInstance<Pointer>().last()

    @Test
    fun el_dedo_mueve_el_cursor_y_solo_viaja_la_ultima_posicion() {
        down(1200f, 500f)
        move(1500f, 500f, 200)
        up()
        val pointers = core.sent.filterIsInstance<Pointer>()
        assertEquals("nada más que posiciones", core.sent.size, pointers.size)
        assertTrue(pointers.last().x > 40_000)
        assertEquals(pointers.size, pointers.distinct().size)
        assertEquals((screen.cursor.u * 65535).roundToInt(), pointers.last().x)
    }

    @Test
    fun un_toque_pulsa_donde_esta_el_cursor() {
        tap(300f, 900f)
        assertEquals(
            listOf(
                Pointer(32768, 32768),
                Button(MouseButton.LEFT, true, 32768, 32768),
                Button(MouseButton.LEFT, false, 32768, 32768),
            ),
            core.sent,
        )
        assertEquals(1, clicks)
    }

    @Test
    fun dos_toques_son_un_doble_clic_para_windows() {
        tap()
        pass(110)
        tap(1210f, 495f)
        assertEquals(1, doubleClicks())
    }

    @Test
    fun arrastrar_con_doble_toque_no_es_un_doble_clic_y_empieza_en_su_sitio() {
        for (y0 in listOf(0, 32768, 65535)) {
            core.sent.clear()
            core.times.clear()
            core.now += 5_000
            screen.cursorReported(20_000, y0, true, 1, core.sent.size)
            pass(2_000)
            screen.cursorReported(20_000, y0, true, 1, 0)
            tap()
            pass(100)
            down(1205f, 505f)
            move(1500f, 505f, 200)
            up()
            assertEquals("en $y0", 0, doubleClicks(900))
            val presses = core.sent.filterIsInstance<Button>()
            assertEquals(4, presses.size)
            assertEquals("en vertical, para no estropear una selección", presses[0].x, presses[2].x)
            assertTrue(presses[2].y in 0..65535 && abs(presses[2].y - presses[0].y) in 200..400)
            val after = core.sent[core.sent.indexOf(presses[2]) + 1]
            assertEquals("vuelve a su sitio", Pointer(presses[0].x, presses[0].y), after)
            assertTrue(presses[3].x > presses[0].x + 3_000)
        }
    }

    @Test
    fun arrastrar_con_pulsacion_larga_pulsa_en_el_punto_exacto() {
        down(1200f, 500f)
        pass(505)
        assertEquals(1, buzzes)
        move(1500f, 500f, 200)
        up()
        val presses = core.sent.filterIsInstance<Button>()
        assertEquals(32768, presses[0].x)
        assertEquals(32768, presses[0].y)
        assertEquals("suelta donde terminó", lastPointer.x, presses[1].x)
    }

    @Test
    fun el_desplazamiento_sigue_al_dedo_en_los_dos_sentidos() {
        fun scroll(natural: Boolean): Wheel {
            core.sent.clear()
            screen.naturalScroll = natural
            engine.down(0, 300f, 300f, core.now)
            engine.down(1, 360f, 300f, core.now)
            for (i in 1..30) {
                core.now += 8
                engine.place(0, 300f, 300f - i * 4)
                engine.place(1, 360f, 300f - i * 4)
                engine.moved(core.now)
            }
            core.now += 100
            engine.up(0, core.now)
            engine.up(1, core.now)
            val wheels = core.sent.filterIsInstance<Wheel>()
            return Wheel(wheels.sumOf { it.dx }, wheels.sumOf { it.dy })
        }
        // Dedos hacia arriba: se ve más abajo. 112 dp son 294 píxeles del PC.
        val natural = scroll(true)
        assertEquals(0, natural.dx)
        assertEquals(-294 * 1.5f, natural.dy.toFloat(), 20f)
        assertEquals(-natural.dy, scroll(false).dy)
    }

    @Test
    fun el_contenido_sigue_al_dedo_a_cualquier_tamano() {
        fun wheel(): Float {
            core.sent.clear()
            repeat(10) { screen.perform(GestureAction.Scroll(0f, 10f)) }
            screen.perform(GestureAction.ScrollEnd)
            return core.sent.filterIsInstance<Wheel>().sumOf { it.dy }.toFloat()
        }
        val whole = wheel()
        assertEquals(100 * density * 1.5f, whole, 2f)
        screen.perform(GestureAction.Zoom(3f, 400f, 200f, 0f, 0f))
        assertEquals("ampliada, lo mismo que se ve es menos en el PC", whole / 3, wheel(), 2f)
        screen.perform(GestureAction.Zoom(0.1f, 400f, 200f, 0f, 0f))
        screen.setArea(0f, 100f, 1080f, 2460f)
        assertEquals("de pie, la imagen es más pequeña", whole / 0.5625f, wheel(), 3f)
    }

    @Test
    fun un_dedo_casi_quieto_no_repite_la_misma_posicion() {
        screen.viewport.zoomBy(5f, 1280f, 540f, 0f, 0f)
        repeat(200) {
            screen.perform(GestureAction.MoveBy(0.002f, 0f))
            screen.flush()
        }
        val sent = core.sent.filterIsInstance<Pointer>()
        assertTrue("${sent.size} avisos", sent.size in 3..30)
        assertEquals(sent.size, sent.distinct().size)
    }

    @Test
    fun la_posicion_sale_antes_que_la_rueda_aunque_lleguen_juntas() {
        mode(PointerMode.DIRECT)
        screen.perform(GestureAction.MoveTo(300f, 200f))
        screen.perform(GestureAction.Scroll(0f, 20f))
        assertTrue(core.sent[0] is Pointer && core.sent[1] is Wheel)
    }

    @Test
    fun ampliada_el_cursor_es_mas_fino() {
        fun travel(): Float {
            val before = screen.cursor.u
            down(1200f, 500f)
            move(1300f, 500f, 400)
            up()
            return screen.cursor.u - before
        }
        val whole = travel()
        screen.viewport.zoomBy(4f, 1280f, 540f, 0f, 0f)
        screen.perform(GestureAction.Zoom(1f, 0f, 0f, 0f, 0f))
        assertEquals(whole / 4, travel(), whole / 40)
    }

    @Test
    fun al_ampliar_el_cursor_se_queda_en_lo_que_se_ve() {
        screen.cursorReported(65_000, 65_000, true, 1, 0)
        screen.perform(GestureAction.Zoom(5f, 150f, 50f, 0f, 0f))
        screen.flush()
        val px = screen.viewport.left + screen.cursor.u * screen.viewport.width
        val py = screen.viewport.top + screen.cursor.v * screen.viewport.height
        assertTrue(px in 100f..2460f && py in 0f..1080f)
        assertEquals("el PC también lo sabe", (screen.cursor.u * 65535).roundToInt(), lastPointer.x)
    }

    @Test
    fun ctrl_de_un_toque_vale_para_todo_un_desplazamiento() {
        input.latch(ModifierKey.CTRL)
        engine.down(0, 300f, 300f, core.now)
        engine.down(1, 360f, 300f, core.now)
        for (i in 1..10) {
            core.now += 8
            engine.place(0, 300f, 300f - i * 6)
            engine.place(1, 360f, 300f - i * 6)
            engine.moved(core.now)
        }
        engine.up(0, core.now)
        engine.up(1, core.now)
        while (engine.coasting) pass(8)
        val typed = core.typed()
        val code = "%X".format(Keys.CTRL)
        assertEquals("+$code", typed.first())
        assertEquals("-$code", typed.last())
        assertEquals(1, typed.count { it == "-$code" })
        assertTrue(typed.count { it == "rueda" } > 20)
    }

    // --- Toque directo ---

    @Test
    fun directo_se_pulsa_lo_que_se_toca() {
        mode(PointerMode.DIRECT)
        tap(320f + 480f, 270f)
        val press = core.sent.filterIsInstance<Button>().first()
        assertEquals(65535 / 4f, press.x.toFloat(), 40f)
        assertEquals(65535 / 4f, press.y.toFloat(), 40f)
        assertEquals(Pointer(press.x, press.y), core.sent.first())
    }

    @Test
    fun directo_fuera_de_la_imagen_no_se_pulsa_pero_el_borde_perdona() {
        mode(PointerMode.DIRECT)
        tap(120f, 500f)
        assertEquals(emptyList<FakeCore.Sent>(), core.sent)
        tap(320f - 30f, 500f)
        assertEquals(0, core.sent.filterIsInstance<Button>().first().x)
    }

    @Test
    fun directo_tocar_cerca_del_borde_no_mueve_la_vista() {
        mode(PointerMode.DIRECT)
        screen.viewport.zoomBy(3f, 1280f, 540f, 0f, 0f)
        val left = screen.viewport.left
        tap(2440f, 1060f)
        pass(100)
        tap(2440f, 1060f)
        assertEquals(left, screen.viewport.left, 0f)
        assertEquals(1, doubleClicks())
    }

    @Test
    fun directo_dos_toques_algo_separados_siguen_siendo_doble_clic() {
        mode(PointerMode.DIRECT)
        tap(1000f, 500f)
        pass(100)
        tap(1030f, 480f)
        assertEquals(1, doubleClicks())
    }

    @Test
    fun directo_desplaza_la_ventana_que_se_toca() {
        mode(PointerMode.DIRECT)
        down(320f + 960f, 800f)
        move(320f + 960f, 500f, 120)
        val first = core.sent.first()
        assertTrue("antes de girar la rueda hay que llegar", first is Pointer)
        assertEquals(32768f, (first as Pointer).x.toFloat(), 40f)
        assertTrue(core.sent.any { it is Wheel && it.dy < 0 })
    }

    // --- Ratón físico ---

    @Test
    fun un_raton_conectado_senala_pulsa_y_gira_la_rueda() {
        screen.hover(320f + 960f, 540f)
        screen.flush()
        screen.mouseButton(MouseButton.RIGHT, true)
        screen.mouseButton(MouseButton.RIGHT, false)
        screen.mouseWheel(0f, -1f)
        assertEquals(listOf("+RIGHT", "-RIGHT", "rueda"), core.typed())
        assertEquals(Wheel(0, -120), core.sent.last())
        assertEquals(32768f, lastPointer.x.toFloat(), 40f)
    }

    // --- Cortes ---

    @Test
    fun tras_un_corte_a_mitad_de_un_arrastre_no_se_envia_nada_raro() {
        down(1200f, 500f)
        pass(505)
        move(1300f, 500f, 100)
        input.open = false
        engine.cancel()
        screen.rest()
        core.sent.clear()
        move(1500f, 500f, 100)
        up()
        assertEquals(emptyList<FakeCore.Sent>(), core.sent)
        input.open = true
        tap()
        assertEquals(listOf("+LEFT", "-LEFT"), core.typed())
    }

    @Test
    fun el_pc_solo_corrige_el_cursor_cuando_ya_vio_lo_ultimo() {
        down(1200f, 500f)
        move(1500f, 500f, 200)
        val sent = core.sent.filterIsInstance<Pointer>().size
        val here = screen.cursor.u
        screen.cursorReported(33_000, 32_768, true, 1, sent - 3)
        assertEquals(here, screen.cursor.u, 0f)
        screen.cursorReported(33_000, 32_768, true, 1, sent)
        assertEquals(33_000 / 65535f, screen.cursor.u, 0f)
        assertEquals("se ve donde estaba", here, screen.cursor.drawU, 0.0001f)
        up()
        assertFalse(input.modifiers.value.isNotEmpty())
    }
}
