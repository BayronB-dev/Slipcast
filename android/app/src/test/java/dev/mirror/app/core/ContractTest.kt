package dev.mirror.app.core

import kotlinx.serialization.KSerializer
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Test

/** Los mismos ejemplos que comprueba `crates/mirror-android/src/contract.rs`. */
class ContractTest {
    private val examples: JsonObject =
        MirrorJson.parseToJsonElement(checkNotNull(javaClass.getResource("/contrato.json")).readText()).jsonObject

    /** Leer y volver a escribir debe dejar cada ejemplo igual. */
    private fun <T> check(section: String, serializer: KSerializer<T>): Set<String> {
        val items = examples.getValue(section).jsonArray
        for (item in items) {
            val value = MirrorJson.decodeFromJsonElement(serializer, item)
            assertEquals(sorted(item), sorted(MirrorJson.encodeToJsonElement(serializer, value)))
        }
        return items.mapNotNull { it.jsonObject["t"]?.jsonPrimitive?.content }.toSet()
    }

    private fun sorted(element: JsonElement): JsonElement = when (element) {
        is JsonObject -> JsonObject(element.toSortedMap().mapValues { sorted(it.value) })
        is JsonArray -> JsonArray(element.map(::sorted))
        else -> element
    }

    @Test
    fun los_ejemplos_coinciden_y_cubren_todo() {
        assertEquals(CoreCommand::class.sealedSubclasses.size, check("commands", CoreCommand.serializer()).size)
        assertEquals(CoreEvent::class.sealedSubclasses.size, check("events", CoreEvent.serializer()).size)
        assertEquals(RemoteInput::class.sealedSubclasses.size, check("inputs", RemoteInput.serializer()).size)
        check("config", CoreConfig.serializer())
        check("decoders", DecoderInfo.serializer())
    }

    /** Si dejaran de coincidir, al informe le faltaría lo que anotó el núcleo. */
    @Test
    fun la_etiqueta_del_registro_es_la_misma_en_los_dos_lados() {
        assertEquals(LOG_TAG, examples.getValue("log_tag").jsonPrimitive.content)
    }

    /** Uno que un lado conozca y el otro no se vería como un aviso que no llega. */
    @Test
    fun cada_motivo_tiene_su_ejemplo() {
        val events = MirrorJson.decodeFromJsonElement(ListSerializer(CoreEvent.serializer()), examples.getValue("events"))
        assertEquals(PairingError.entries.toSet(), events.filterIsInstance<CoreEvent.PairingFailed>().map { it.reason }.toSet())
        assertEquals(NoPictureReason.entries.toSet(), events.filterIsInstance<CoreEvent.NoPicture>().map { it.why }.toSet())
        assertEquals(SendEnd.entries.toSet(), events.filterIsInstance<CoreEvent.SendEnded>().map { it.how }.toSet())
    }

    /** Uno más largo no cabría en un mensaje, y el PC nunca contestaría. */
    @Test
    fun los_dos_lados_cortan_el_texto_por_el_mismo_sitio() {
        assertEquals(MAX_SHARED_TEXT, examples.getValue("max_shared_text").jsonPrimitive.content.toInt())
    }

    @Test
    fun los_ajustes_guardados_por_otra_version_se_leen() {
        val settings = MirrorJson.decodeFromString(AppSettings.serializer(), """{"audio":false,"algo_nuevo":1}""")
        assertEquals(AppSettings(audio = false), settings)
    }
}
