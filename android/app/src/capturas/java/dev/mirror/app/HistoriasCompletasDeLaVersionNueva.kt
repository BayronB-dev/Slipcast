package dev.mirror.app

import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.Settings
import dev.mirror.app.core.Update
import dev.mirror.app.service.Report
import java.io.ByteArrayOutputStream
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowParcelFileDescriptor

/** El número con el que el núcleo escribe en un archivo de Android. En este equipo no los hay, y su núcleo no sabría usarlo. */
@Implements(ParcelFileDescriptor::class)
class NoDescriptor : ShadowParcelFileDescriptor() {
    @Implementation
    fun detachFd(): Int = -1
}

/**
 * Lo que el PC cuenta de sí mismo: que lleva una versión mayor o que no puede mostrar su pantalla. Y el informe para contar
 * un problema, con la limpieza de verdad. El núcleo de este equipo no sabe escribir en un archivo de Android: que la app
 * nueva llegue entera se prueba en `host/tests.rs`, y lo que viene después, en `UpdaterTest` e `InstalarEnVivo`.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = MirrorApp::class, sdk = [31], qualifiers = "es-w411dp-h937dp-420dpi", shadows = [NoDescriptor::class])
class HistoriasCompletasDeLaVersionNueva : HistoriasConPantalla() {
    private fun atHome(): Computer {
        startService()
        val computer = Computer("Despacho-PC")
        pair(computer)
        open()
        see("Despierto, en casa")
        return computer
    }

    @Test
    fun la_version_nueva_se_ofrece_y_solo_viaja_si_se_pide() {
        val computer = atHome()
        val app = File.createTempFile("mirror-nueva", ".apk").apply {
            deleteOnExit()
            writeBytes(ByteArray(1_800_000))
        }
        computer.order("app ${app.path}")
        assertNull("lleva una anterior", find(OFFER))
        computer.order("version 99.0.0")
        see(OFFER)
        show(1_000)
        assertEquals("nadie ha pedido nada", 0, computer.count("Bulk"))
        computer.after("Bulk", "WantApp") { press("Actualizar") }
        see("Trayendo la versión nueva desde tu PC")
        see("0 de 2 MB")
        press("Cancelar")
        until("que el PC deje de enviarla") { computer.count("Bulk", "Cancel") > 0 }
        see(OFFER)
        // «Ahora no» la quita del inicio, y en Ajustes sigue.
        press("Ahora no")
        gone(OFFER)
        press("Ajustes")
        see(OFFER)
        // El inicio, que se está yendo, ofrece otra cosa con esas mismas palabras.
        gone("Ahora no")
    }

    /** «Cortar» corta también lo que venía por esa conexión. El PC sigue ahí, y lo que se lee no puede decir otra cosa. */
    @Test
    fun si_se_corta_mientras_llega_se_dice_eso_y_se_puede_repetir() {
        val computer = atHome()
        val app = File.createTempFile("mirror-nueva", ".apk").apply {
            deleteOnExit()
            writeBytes(ByteArray(1_800_000))
        }
        computer.order("app ${app.path}")
        computer.order("version 99.0.0")
        see(OFFER)
        computer.after("Bulk", "WantApp") { press("Actualizar") }
        see("0 de 2 MB")
        press("Cortar")
        see("Se cortó la conexión con tu PC")
        see("La versión nueva no llegó. Toca Actualizar para traerla otra vez.")
        computer.after("Bulk", "WantApp") { press("Actualizar") }
        see("0 de 2 MB")
    }

    /** La pregunta de Android va delante de la app, y al girar la app se vuelve a crear. */
    @Test
    fun al_girar_no_se_abre_dos_veces_la_pregunta_de_android() {
        atHome()
        val question = Intent("android.content.pm.action.CONFIRM_INSTALL")
        fun opened() = generateSequence { shadowOf(app).nextStartedActivity }.count { it.action == question.action }
        graph.updater.answered(Update.Confirm(question))
        see("Slipcast se cerrará un momento para actualizarse.")
        show()
        assertEquals(1, opened())
        turn(LANDSCAPE)
        see("Slipcast se cerrará un momento para actualizarse.")
        assertEquals("una sola vez", 0, opened())
        press("Actualizar")
        assertEquals("salvo que se pida", 1, opened())
    }

    @Test
    fun si_el_pc_no_puede_mostrar_su_pantalla_se_dice_antes_de_entrar() {
        val computer = atHome()
        assertNull(find(CANNOT_SHOW))
        computer.order("codecs ninguno")
        see(CANNOT_SHOW)
        computer.order("codecs h264")
        gone(CANNOT_SHOW)
    }

    /** Cebos en todos los sitios de donde sale el informe. */
    @Test
    fun el_informe_no_deja_salir_nada_que_diga_de_quien_es() {
        atHome()
        Settings.Global.putString(app.contentResolver, Settings.Global.DEVICE_NAME, "moto de Ana")
        val baits = listOf(
            "Despacho-PC", "moto de Ana", "Celular de Ñandú", "192.168.1.37", "203.0.113.7", "2001:db8::1", "a4:5e:60:c2:11:0f", "ana@ejemplo.com",
            "https://encuentro.ejemplo.workers.dev/Zm9vYmFyYmF6cXV4", graph.core.deviceId, graph.peers.value.single().id,
            "iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w",
        )
        val report = Report(app, graph.repository.pc.value, graph.peers.value, "Celular de Ñandú") { baits.map { "conectado con «$it»: bien" } }
        assertTrue("sin limpiar están todos", baits.all { it in report.text() })
        val place = Uri.parse("content://documentos/1")
        val saved = ByteArrayOutputStream()
        shadowOf(app.contentResolver).registerOutputStream(place, saved)
        assertTrue(report.saveTo(place))
        val text = saved.toString(Charsets.UTF_8)
        for (bait in baits) assertFalse("sale «$bait»:\n$text", bait in text)
        assertEquals("y se sigue entendiendo", baits.size, text.lines().count { it.startsWith("conectado con «") && it.endsWith("»: bien") })
        assertTrue(text, "«PC 1»" in text && "«Este celular»" in text)
    }

    private companion object {
        const val OFFER = "Tu PC tiene una versión más nueva de Slipcast"
        const val CANNOT_SHOW = "Este PC no puede mostrar su pantalla aquí. Abre Slipcast en el PC para saber por qué."
    }
}
