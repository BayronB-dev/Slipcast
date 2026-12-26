package dev.mirror.app.service

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Test

class CableAnswerTest {
    private val permissions = PermissionsState(
        capture = true, secureSettings = true, accessibility = false, ime = true, battery = false, notifications = true,
    )

    /** El formato que espera el PC, tal como está escrito en el plan. */
    @Test
    fun la_respuesta_tiene_el_formato_acordado() {
        val expected = """{"version":"0.1.0","paired":["abc"],"permissions":{"capture":true,"secure_settings":true,
            "accessibility":false,"ime":true,"battery":false,"notifications":true,"windows":true},"ok":true,"error":null,"helper":false,
            "advanced_protection":false,"wants_alerts":false,"code":null}"""
        val answer = CableAnswer("0.1.0", listOf("abc"), permissions, ok = true, error = null).toJson()
        assertEquals(Json.parseToJsonElement(expected), Json.parseToJsonElement(answer))
        assertEquals("en una sola línea: el PC la recorta de la salida de adb", 1, answer.lines().size)
    }

    /** Lo que la app sabe de los cierres es para ella: ni siquiera viaja por el cable. Tampoco los permisos opcionales. */
    @Test
    fun que_el_celular_la_cierre_no_se_le_cuenta_al_pc() {
        fun json(state: PermissionsState) = CableAnswer("0.1.0", emptyList(), state, ok = true, error = null).toJson()
        assertEquals(json(permissions), json(permissions.copy(stay = false, sound = true, alerts = true, alertsWanted = true, lasting = false)))
    }

    /** El PC espera a que esté todo y avisa de lo que falte: a un televisor no hay que pedirle que se deje manejar. */
    @Test
    fun a_un_ayudante_solo_le_falta_lo_que_necesita() {
        assertEquals(listOf(Permission.NOTIFICATIONS, Permission.BATTERY), PermissionsState().forHelper().missing)
    }

    @Test
    fun los_errores_viajan_enteros() {
        val answer = CableAnswer("0.1.0", emptyList(), permissions, ok = false, error = "El código «venció».", code = "expired").toJson()
        val read = Json.parseToJsonElement(answer).jsonObject
        assertEquals("\"El código «venció».\"", read["error"].toString())
        assertEquals("\"expired\"", read["code"].toString())
    }
}
