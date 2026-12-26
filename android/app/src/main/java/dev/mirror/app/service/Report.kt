package dev.mirror.app.service

import android.app.ActivityManager
import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.util.Log
import dev.mirror.app.BuildConfig
import dev.mirror.app.Language
import dev.mirror.app.R
import dev.mirror.app.core.DecoderInfo
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.MirrorJson
import dev.mirror.app.core.NativeCore
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.inLanguage
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.serializer

/** Con esto cabe en un mensaje. */
private const val MAX_LINES = 400
private const val MAX_LINE = 500

/**
 * El informe que la persona guarda para contar un problema: cómo es este celular, cómo ve al PC y lo último que anotó
 * Slipcast. Es un texto que se puede leer antes de enviarlo, y nadie lo recibe solo. Va siempre en español, como lo que anota
 * la app.
 *
 * [name]: el nombre que se le puso a este celular; vacío si ninguno. [log]: lo último que anotó la app.
 */
internal class Report(
    private val context: Context,
    private val pc: PcView?,
    private val peers: List<Peer>,
    private val name: String,
    private val log: () -> List<String> = ::ownLog,
) {
    /** Lo guarda donde eligió la persona. Falso si no se pudo; entonces no deja un archivo vacío. */
    fun saveTo(place: Uri): Boolean = runCatching {
        // Sin limpiar no debe salir.
        val clean = checkNotNull(NativeCore.clean(text(), names()))
        checkNotNull(context.contentResolver.openOutputStream(place, "wt")).use { it.write(clean.toByteArray()) }
    }.onFailure {
        Log.w(LOG_TAG, "no se pudo guardar el informe: ${it.javaClass.simpleName}")
        runCatching { DocumentsContract.deleteDocument(context.contentResolver, place) }
    }.isSuccess

    /** Tal como sale de cada sitio: todavía puede llevar nombres y direcciones. */
    fun text(): String = listOf(
        "Informe de Slipcast" to { stamp(System.currentTimeMillis()) },
        "Este celular" to ::phone,
        "Tu PC" to ::computer,
        "Las últimas veces que se cerró Slipcast" to ::closings,
        "Lo último que anotó Slipcast" to { log().joinToString("\n") { it.take(MAX_LINE) } },
    ).joinToString("\n\n", postfix = "\n") { (title, body) -> "$title\n" + read(body).ifEmpty { "nada" } }

    /** Que no se pueda leer una cosa no debe dejar sin las demás. */
    private fun read(what: () -> String): String = runCatching(what).getOrElse { "no se pudo leer, ${it.javaClass.simpleName}" }

    /** Cada nombre que se conoce y con qué cambiarlo, como lo espera [NativeCore.clean]. */
    fun names(): String {
        val seen = HashMap<DeviceKind, Int>()
        val others = peers.map { peer ->
            val number = seen.merge(peer.kind, 1, Int::plus)
            val kind = when (peer.kind) {
                DeviceKind.PC -> "PC"
                DeviceKind.PHONE -> "Celular"
                DeviceKind.WATCHER -> "Ayudante"
            }
            listOf(peer.name, "$kind $number")
        }
        // El modelo no señala a nadie, y hace falta: muchos celulares se llaman como él.
        val own = listOf(name, phoneName(context)).filter { it.isNotBlank() && it != Build.MODEL }.map { listOf(it, "Este celular") }
        return MirrorJson.encodeToString(ListSerializer(ListSerializer(String.serializer())), others + own)
    }

    private fun phone(): String = listOf(
        "Modelo" to { "${Build.MANUFACTURER} ${Build.MODEL}" },
        "Android" to { "${Build.VERSION.RELEASE}, API ${Build.VERSION.SDK_INT}, parche de ${Build.VERSION.SECURITY_PATCH}" },
        "Slipcast" to { BuildConfig.VERSION_NAME },
        "La instaló" to { context.packageManager.getInstallSourceInfo(context.packageName).run { "$installingPackageName, a petición de $initiatingPackageName" } },
        "Permisos" to {
            val state = Permissions.refresh(context)
            // El resto del informe está en español, lo lea quien lo lea: es para quien arregla la app.
            val spanish = context.inLanguage(Language.SPANISH)
            Permissions.relevant(state, Brand.of(context)).joinToString { "${spanish.getString(it.title)}: ${if (state[it]) "sí" else "no"}" }
        },
        "Decodificadores" to { DecoderInfo.available().joinToString { "${it.name} (${it.codec}${if (it.hardware) "" else ", sin chip"})" } },
        "Red" to ::network,
    ).joinToString("\n") { (name, value) -> "$name: ${read(value)}" }

    /** Qué clase de red es, nunca cómo se llama. */
    private fun network(): String {
        val connectivity = context.getSystemService(ConnectivityManager::class.java)
        val abilities = connectivity.getNetworkCapabilities(connectivity.activeNetwork) ?: return "ninguna"
        return listOf(
            NetworkCapabilities.TRANSPORT_WIFI to "Wi-Fi", NetworkCapabilities.TRANSPORT_CELLULAR to "datos móviles",
            NetworkCapabilities.TRANSPORT_ETHERNET to "cable", NetworkCapabilities.TRANSPORT_VPN to "VPN",
        ).filter { abilities.hasTransport(it.first) }.joinToString(" y ") { it.second }.ifEmpty { "otra" }
    }

    private fun computer(): String =
        if (pc == null) "ninguno unido" else "Slipcast: ${pc.version ?: "aún no ha dicho cuál"}\nEstado: ${pc.status}\nConexión: ${pc.link}"

    private fun closings(): String =
        context.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, 5).joinToString("\n") {
            "${stamp(it.timestamp)}, motivo ${it.reason}, importancia ${it.importance}${it.description?.let { why -> ": $why" }.orEmpty()}"
        }

    companion object {
        /** Con puntos en la hora: los dos puntos no valen en el nombre de un archivo. */
        fun fileName(context: Context, now: LocalDateTime): String =
            context.getString(R.string.informe_archivo, DateTimeFormatter.ofPattern("yyyy-MM-dd HH.mm").format(now))

        private fun stamp(at: Long) = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm").format(Instant.ofEpochMilli(at).atZone(ZoneId.systemDefault()))
    }
}

/**
 * Lo que anotó Slipcast, también antes de cerrarse. Android le enseña a cada app solo lo suyo, y sin pedir permiso. Lo que
 * anotan ahí dentro las piezas de Android sobra: llenarían el informe, y no se sabe qué cuentan.
 */
private fun ownLog(): List<String> =
    ProcessBuilder("logcat", "-d", "$LOG_TAG:V", "AndroidRuntime:E", "libc:F", "*:S").redirectErrorStream(true).start()
        .inputStream.bufferedReader().use { it.readLines() }.takeLast(MAX_LINES)
