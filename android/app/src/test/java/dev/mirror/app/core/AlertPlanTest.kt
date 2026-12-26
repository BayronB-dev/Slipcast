package dev.mirror.app.core

import dev.mirror.app.core.AlertPlan.Step
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Qué notificaciones van al PC, cuáles no y a qué ritmo. */
class AlertPlanTest {
    private var now = 1_000_000L
    private val plan = AlertPlan("com.getslipcast.app")

    private fun notice(key: String = "a", text: String = "Hola", app: String = "com.ejemplo") = PhoneNotice(key, app, "Ejemplo", "Ana", text)

    private fun post(notice: PhoneNotice, muted: Set<String> = emptySet()) = plan.posted(notice, muted, now)

    /** Lo que sale ahora mismo, sin que pase el tiempo: qué dice cada una, o «fuera» y su clave. */
    private fun sent(): List<String> = generateSequence { plan.next(now).takeUnless { it is Step.Rest || it is Step.Wait } }.map(::told).toList()

    private fun told(step: Step) = when (step) {
        is Step.Show -> step.notice.text
        is Step.Remove -> "fuera ${step.key}"
        else -> error("nada que contar")
    }

    private fun gone(key: String = "a") = "fuera ${alertKey(key)}"

    // --- Cuáles ---

    @Test
    fun una_normal_va_al_pc_una_vez() {
        post(notice())
        assertEquals(listOf("Hola"), sent())
        assertTrue(plan.rests)
        // Muchas apps la vuelven a poner igual.
        post(notice())
        assertEquals(emptyList<String>(), sent())
        post(notice(text = "¿Vienes?"))
        assertEquals("cambió: es noticia", listOf("¿Vienes?"), sent())
    }

    @Test
    fun las_que_no_son_para_el_pc_no_salen_del_celular() {
        for ((why, notice) in listOf(
            "la propia" to notice(app = "com.getslipcast.app"),
            "continua o de un servicio" to notice().copy(ongoing = true),
            "resumen de su grupo" to notice().copy(summary = true),
            "solo local" to notice().copy(localOnly = true),
            "un avance o la música" to notice().copy(moving = true),
            "silenciosa" to notice().copy(silent = true),
            "la calla No molestar" to notice().copy(hushed = true),
            "secreta" to notice().copy(secret = true),
            "vacía" to notice().copy(title = " ", text = ""),
        )) {
            post(notice)
            assertEquals(why, emptyList<String>(), sent())
        }
        post(notice(), muted = setOf("com.ejemplo"))
        assertEquals("la persona quitó esa app", emptyList<String>(), sent())
        post(notice(), muted = setOf("com.otra"))
        assertEquals(listOf("Hola"), sent())
    }

    /** Suele ser continua y de un servicio, y es la que más interesa. Contestada, sigue con la misma clave. */
    @Test
    fun una_llamada_entrante_si_y_se_retira_al_contestarla() {
        val call = notice(text = "Llamada entrante").copy(ongoing = true, ringing = true)
        post(call)
        assertEquals(listOf("Llamada entrante"), sent())
        post(call.copy(text = "00:01", ringing = false))
        assertEquals(listOf(gone()), sent())
        post(call.copy(text = "00:02", ringing = false))
        assertEquals(emptyList<String>(), sent())
    }

    @Test
    fun las_que_ya_estaban_al_conectarse_no_son_noticia() {
        plan.connected(listOf(notice("a"), notice("b")))
        assertEquals(emptyList<String>(), sent())
        post(notice("a"))
        assertEquals("ni aunque su app la repita", emptyList<String>(), sent())
        post(notice("b", "Otra cosa"))
        assertEquals(listOf("Otra cosa"), sent())
        // Pudo llegar al PC antes de que Slipcast se reiniciara.
        plan.removed("a")
        assertEquals(listOf(gone("a")), sent())
    }

    /** Android suelta al oyente y lo vuelve a poner cuando quiere. */
    @Test
    fun lo_que_se_quito_sin_nadie_oyendo_se_retira_al_volver() {
        post(notice("a"))
        post(notice("b"))
        assertEquals(2, sent().size)
        plan.connected(listOf(notice("b")))
        assertEquals(listOf(gone("a")), sent())
    }

    /** Si en el celular el cambio no suena ni se asoma, en el PC tampoco. */
    @Test
    fun la_que_pide_avisar_una_sola_vez_no_insiste_mientras_sigue_a_la_vista() {
        val quiet = notice().copy(once = true)
        post(quiet)
        assertEquals(listOf("Hola"), sent())
        post(quiet.copy(text = "Quedan 4 minutos"))
        assertEquals(emptyList<String>(), sent())
        plan.removed("a")
        sent()
        post(quiet.copy(text = "Otra vez"))
        assertEquals("ya no estaba: vuelve a ser noticia", listOf("Otra vez"), sent())
    }

    // --- Quitarlas ---

    @Test
    fun al_quitarla_del_celular_se_retira_del_pc_una_vez() {
        post(notice())
        sent()
        plan.removed("a")
        plan.removed("a")
        plan.removed("nunca se envió")
        assertEquals(listOf(gone()), sent())
        assertTrue(plan.rests)
    }

    @Test
    fun la_que_se_quita_antes_de_salir_ni_sale_ni_se_retira() {
        post(notice())
        plan.removed("a")
        assertEquals(emptyList<String>(), sent())
    }

    /** Hay apps que, para cambiarla, la quitan y la ponen. */
    @Test
    fun quitarla_y_ponerla_enseguida_no_la_hace_parpadear() {
        post(notice())
        sent()
        plan.removed("a")
        post(notice())
        assertEquals("el PC ya la tiene", emptyList<String>(), sent())
        plan.removed("a")
        post(notice(text = "Nueva"))
        assertEquals(listOf("Nueva"), sent())
    }

    @Test
    fun al_quitar_una_app_se_retiran_las_que_envio_y_no_las_demas() {
        // Android conecta al oyente antes de contarle nada.
        plan.connected(emptyList())
        post(notice("a", app = "com.una"))
        post(notice("b", app = "com.otra"))
        sent()
        plan.connected(listOf(notice("a", app = "com.una"), notice("b", app = "com.otra"), notice("c", app = "com.una")))
        post(notice("d", app = "com.una"))
        plan.drop { it == "com.una" }
        assertEquals("ni la que esperaba, ni la que nunca se envió", listOf(gone("a")), sent())
    }

    /** Slipcast ya no sabe qué envió antes de reiniciarse, y en el PC siguen a la vista. */
    @Test
    fun las_que_ya_estaban_al_arrancar_tambien_se_retiran() {
        plan.connected(listOf(notice("a"), notice("b", app = "com.otra")))
        plan.drop { it == "com.ejemplo" }
        assertEquals(listOf(gone("a")), sent())
        // Android suelta al oyente y lo vuelve a poner: la que aparece entretanto no la envió nadie.
        plan.connected(listOf(notice("b", app = "com.otra"), notice("c")))
        plan.drop { true }
        assertEquals(listOf(gone("b")), sent())
    }

    // --- Quiénes las ven ---

    private fun removed(): List<Pair<String?, String>> =
        generateSequence { plan.next(now).takeUnless { it is Step.Rest || it is Step.Wait } }.map { (it as Step.Remove).run { pc to key } }.toList()

    @Test
    fun al_pc_que_deja_de_verlas_se_le_retiran_todas_y_a_los_demas_ninguna() {
        plan.allow(setOf("casa", "oficina"))
        post(notice("a"))
        post(notice("b"))
        sent()
        // Esta se quitó del celular y todavía no se le ha dicho a nadie.
        plan.removed("b")
        plan.allow(setOf("casa"))
        assertEquals(listOf("oficina" to alertKey("a"), "oficina" to alertKey("b"), null to alertKey("b")), removed())
        assertTrue(plan.rests)
    }

    @Test
    fun sin_ningun_pc_no_queda_nada_por_hacer_mas_que_despedirse() {
        plan.connected(emptyList())
        plan.allow(setOf("casa"))
        post(notice("a"))
        sent()
        post(notice("b"))
        plan.allow(emptySet())
        plan.drop { true }
        assertEquals("cada una una vez, y la que esperaba ya no sale", listOf<Pair<String?, String>>("casa" to alertKey("a")), removed())
        // Al permitir otro, no las tiene: ni se le ponen ni se le quitan.
        plan.allow(setOf("oficina"))
        plan.connected(listOf(notice("a")))
        plan.drop { true }
        assertEquals(emptyList<Pair<String?, String>>(), removed())
    }

    /** Con muchas salen poco a poco, y a mitad se le puede volver a dar el permiso. */
    @Test
    fun si_se_le_vuelve_a_permitir_la_despedida_no_le_quita_una_nueva() {
        plan.allow(setOf("casa", "oficina"))
        repeat(10) { post(notice("$it")) }
        sent()
        plan.allow(setOf("casa"))
        plan.allow(setOf("casa", "oficina"))
        now += 3_600_000
        post(notice("3", "Otra cosa"))
        assertEquals("Otra cosa", (plan.next(now) as Step.Show).notice.text)
        assertEquals((0..9).filter { it != 3 }.map { "oficina" to alertKey("$it") }, removed())
    }

    // --- El ritmo ---

    @Test
    fun salen_diez_seguidas_y_despues_una_por_segundo() {
        repeat(13) { post(notice("$it", "n.º $it")) }
        assertEquals((0..9).map { "n.º $it" }, sent())
        assertEquals(1_000L, (plan.next(now) as Step.Wait).ms)
        now += 1_000
        assertEquals(listOf("n.º 10"), sent())
        now += 400
        assertEquals("falta el resto del segundo", 600L, (plan.next(now) as Step.Wait).ms)
        now += 1_600
        assertEquals(listOf("n.º 11", "n.º 12"), sent())
        // Tras un rato en calma, otra ráfaga entera, y no más.
        now += 3_600_000
        repeat(15) { post(notice("otra $it", "$it")) }
        assertEquals(10, sent().size)
    }

    @Test
    fun de_cada_una_solo_sale_la_ultima_y_en_su_sitio() {
        repeat(10) { post(notice("$it")) }
        sent()
        post(notice("a", "primera versión"))
        post(notice("b", "la segunda"))
        post(notice("a", "última versión"))
        now += 2_000
        assertEquals("cambiar no la manda al final de la fila", listOf("última versión", "la segunda"), sent())
    }

    @Test
    fun retirar_espera_a_que_salgan_las_nuevas() {
        post(notice("vieja"))
        repeat(9) { post(notice("$it")) }
        sent()
        plan.removed("vieja")
        post(notice("nueva", "Nueva"))
        now += 1_000
        assertEquals(listOf("Nueva"), sent())
        now += 1_000
        assertEquals(listOf(gone("vieja")), sent())
    }

    @Test
    fun lo_que_lleva_mas_de_dos_minutos_ya_no_es_un_aviso() {
        post(notice("a", "Vieja"))
        now += AlertPlan.STALE_MS
        assertEquals("justo a tiempo", listOf("Vieja"), sent())
        post(notice("b", "Más vieja"))
        now += AlertPlan.STALE_MS + 1
        assertEquals(emptyList<String>(), sent())
        assertTrue(plan.rests)
    }

    // --- Lo que viaja ---

    /** El PC las distingue por este número: si cambiara al reiniciar Slipcast, no se podrían retirar. */
    @Test
    fun el_numero_es_siempre_el_mismo_y_cabe_en_64_bits() {
        assertEquals("3910817244625402172", alertKey("0|com.whatsapp|1|null|10123"))
        assertNotEquals(alertKey("a"), alertKey("b"))
    }

    @Test
    fun lo_que_dice_no_sale_al_imprimirla() {
        assertFalse(notice(text = "1234").copy(title = "Banco").toString().let { "1234" in it || "Banco" in it })
    }
}
