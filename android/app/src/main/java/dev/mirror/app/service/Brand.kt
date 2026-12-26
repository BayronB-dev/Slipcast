package dev.mirror.app.service

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import dev.mirror.app.R
import dev.mirror.app.spoken
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json

/**
 * Lo que cambia en cada marca. Los textos están en `marcas.json`, en `res/raw` los ingleses y en `res/raw-es` los españoles.
 * También los lee el PC: lo que solo le sirve a él, aquí se pasa por alto.
 */
@Serializable
data class Brand(
    @SerialName("fabricantes") val makers: List<String> = emptyList(),
    /** Pasos para activar la depuración. Sin ellos la marca no tiene guía, y se le dice lo de siempre. */
    @SerialName("depurar") val debugging: List<String> = emptyList(),
    /** Qué hacer si el celular cierra Slipcast. */
    @SerialName("seguir") val stay: Fix? = null,
    /** Qué hacer si no deja abrir una ventana sin que nadie lo toque. Solo lo hacen los que lo traen. */
    @SerialName("ventana") val windows: Fix? = null,
    /** Pasos para dar un permiso que Android bloquea a una app que no viene de una tienda: intentarlo, desbloquearlo y volver. */
    @SerialName("restringido") val restricted: List<String> = emptyList(),
    /** Qué hacer si no deja instalar la versión nueva. Null: actualizarla por cable. */
    @SerialName("actualizar") val update: String? = null,
) {
    @Serializable
    data class Fix(@SerialName("texto") val text: String, @SerialName("abrir") val doors: List<Door> = emptyList())

    /** Una pantalla del fabricante. Puede no existir en esta versión: se prueba y, si no, la siguiente. */
    @Serializable
    data class Door(
        @SerialName("accion") val action: String? = null,
        @SerialName("paquete") val pkg: String? = null,
        @SerialName("clase") val activity: String? = null,
        @SerialName("numeros") val numbers: Map<String, Int> = emptyMap(),
        /** En qué dato espera el nombre de la app. */
        @SerialName("app") val app: String? = null,
    ) {
        fun intent(context: Context): Intent = Intent(action).apply {
            if (pkg != null && activity != null) component = ComponentName(pkg, activity) else setPackage(pkg)
            numbers.forEach { (name, value) -> putExtra(name, value) }
            app?.let { putExtra(it, context.packageName) }
        }
    }

    companion object {
        /** La de los celulares que no se reconocen. */
        internal const val OTHER = "otra"
        private val format = Json { ignoreUnknownKeys = true }

        /** La de este celular, con el idioma en que se leyó. */
        @Volatile private var mine: Pair<String, Brand>? = null

        /** La de este celular. La primera vez lee el archivo de su idioma, y quien llegue mientras tanto espera. */
        fun of(context: Context): Brand {
            val words = context.spoken()
            val language = words.getString(R.string.idioma_de_los_textos)
            fun known() = mine?.takeIf { it.first == language }?.second
            return known() ?: synchronized(this) {
                known() ?: pick(
                    read(words.resources.openRawResource(R.raw.marcas).bufferedReader().use { it.readText() }),
                    Build.MANUFACTURER, Build.BRAND,
                ).also { mine = language to it }
            }
        }

        internal fun read(text: String): Map<String, Brand> = format.decodeFromString(MapSerializer(String.serializer(), Brand.serializer()), text)

        /** Primero el fabricante: hay marcas, como Redmi o iQOO, que solo salen en el segundo dato. */
        internal fun name(all: Map<String, Brand>, manufacturer: String, brand: String): String =
            listOf(manufacturer, brand).firstNotNullOfOrNull { said ->
                all.entries.find { (_, it) -> it.makers.any { maker -> said.contains(maker, ignoreCase = true) } }?.key
            } ?: OTHER

        internal fun pick(all: Map<String, Brand>, manufacturer: String, brand: String): Brand {
            val own = all.getValue(name(all, manufacturer, brand))
            // Ese bloqueo es de Android y no de la marca: si ella no lo cuenta a su manera, vale lo general.
            return own.copy(restricted = own.restricted.ifEmpty { all.getValue(OTHER).restricted })
        }
    }
}
