package dev.mirror.app.service

import android.os.Build
import android.provider.Settings
import dev.mirror.app.BuildConfig
import dev.mirror.app.Language
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.Link
import dev.mirror.app.core.MirrorJson
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Peer
import dev.mirror.app.inLanguage
import java.io.IOException
import java.time.LocalDateTime
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.serializer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * El informe que se guarda para contar un problema. Que salga limpio se prueba en las historias, con el núcleo de verdad. El
 * celular está en inglés, y él sale entero en español: a medias no lo entendería nadie.
 */
@RunWith(RobolectricTestRunner::class)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "en")
class InformeEnVivo {
    private val app get() = RuntimeEnvironment.getApplication() as ServiceApp
    private val pc = Peer("a", DeviceKind.PC, "PC de Ana")
    private val view = PcView(pc, PcStatus.On(near = true), Link.HOME, version = "0.5.0")

    private fun report(pc: PcView? = view, peers: List<Peer> = listOf(this.pc), name: String = "", log: () -> List<String> = { listOf("anotó esto") }) =
        Report(app, pc, peers, name, log)

    @Test
    fun cuenta_lo_que_hace_falta_para_entender_un_problema() {
        shadowOf(app.packageManager).setInstallSourceInfo(app.packageName, "com.android.shell", "com.android.shell")
        val text = report().text()
        for (part in listOf(
            "Informe de Slipcast\n20", "Este celular\nModelo: ${Build.MANUFACTURER} ${Build.MODEL}\nAndroid: 12, API 31", "Slipcast: ${BuildConfig.VERSION_NAME}\n",
            "La instaló: com.android.shell", "Permisos: Manejarlo desde el PC: no", "\nRed: ", "Tu PC\nSlipcast: 0.5.0\n", "Conexión: HOME",
            "Las últimas veces que se cerró Slipcast\nnada", "Lo último que anotó Slipcast\nanotó esto\n",
        )) assertTrue("falta «$part» en:\n$text", part in text)
        assertTrue("ninguno unido" in report(pc = null).text())
    }

    @Test
    fun si_falta_una_parte_salen_las_demas() {
        val text = report { throw IOException("/data/data/com.getslipcast.app") }.text()
        assertTrue(text, "Lo último que anotó Slipcast\nno se pudo leer, IOException" in text && "Slipcast: 0.5.0" in text)
        // Aquí Android no sabe quién la instaló.
        assertTrue(text, "La instaló: no se pudo leer, NameNotFoundException\nPermisos: " in text)
        val long = report { List(400) { "x".repeat(20_000) } }.text()
        assertTrue("cabe en un mensaje: ${long.length}", long.length < 256 * 1024)
    }

    @Test
    fun conoce_cada_nombre_que_no_debe_salir() {
        val peers = listOf(pc, pc.copy(id = "b", name = "Portátil"), Peer("w", DeviceKind.WATCHER, "Televisor", via = "a"), Peer("c", DeviceKind.PHONE, "Otro"))
        fun names(name: String) = MirrorJson.decodeFromString(ListSerializer(ListSerializer(String.serializer())), report(peers = peers, name = name).names())
        val others = listOf(listOf("PC de Ana", "PC 1"), listOf("Portátil", "PC 2"), listOf("Televisor", "Ayudante 1"), listOf("Otro", "Celular 1"))
        assertEquals("sin nombre propio es el modelo, y ese hace falta", others, names(""))
        Settings.Global.putString(app.contentResolver, Settings.Global.DEVICE_NAME, "moto de Ana")
        assertEquals(others + listOf(listOf("Ana", "Este celular"), listOf("moto de Ana", "Este celular")), names("Ana"))
    }

    /** El nombre sí lo lee quien lo guarda. */
    @Test
    fun el_archivo_dice_de_cuando_es() {
        val moment = LocalDateTime.of(2026, 12, 3, 5, 7, 40)
        assertEquals("Slipcast report 2026-12-03 05.07.txt", Report.fileName(app, moment))
        assertEquals("Informe de Slipcast 2026-12-03 05.07.txt", Report.fileName(app.inLanguage(Language.SPANISH), moment))
        assertFalse(':' in Report.fileName(app, LocalDateTime.now()))
    }
}
