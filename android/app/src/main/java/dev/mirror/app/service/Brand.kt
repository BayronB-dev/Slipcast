package dev.mirror.app.service

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import dev.mirror.app.R
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json

/**
 * Lo que cambia en cada marca. Los textos están en `res/raw/marcas.json`, que también lee el PC: lo que solo le
 * sirve a él, aquí se pasa por alto.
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
    /** Cómo desbloquear el interruptor de accesibilidad de una app que no viene de una tienda. */
    @SerialName("restringido") val restricted: String? = null,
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

        @Volatile private var mine: Brand? = null

        /** La de este celular. La primera vez lee el archivo, y quien llegue mientras tanto espera. */
        fun of(context: Context): Brand = mine ?: synchronized(this) {
            mine ?: pick(
                read(context.resources.openRawResource(R.raw.marcas).bufferedReader().use { it.readText() }),
                Build.MANUFACTURER, Build.BRAND,
            ).also { mine = it }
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
            return own.copy(restricted = own.restricted ?: all.getValue(OTHER).restricted)
        }
    }
}
