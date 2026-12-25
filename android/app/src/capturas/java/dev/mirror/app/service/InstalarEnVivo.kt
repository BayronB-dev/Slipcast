package dev.mirror.app.service

import android.content.Intent
import android.content.IntentSender
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.os.Build
import android.os.Looper
import android.os.Process
import android.os.UserManager
import dev.mirror.app.core.Link
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Update
import dev.mirror.app.core.UpdateProblem
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.OutputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowPackageInstaller.ShadowSession

/** Guarda lo que se le escribe y por dónde espera Slipcast la respuesta: el de Robolectric lo tira, y contesta sin decir qué pasó. */
@Implements(PackageInstaller.Session::class)
class KeepingSession : ShadowSession() {
    @Implementation
    override fun openWrite(name: String, offset: Long, length: Long): OutputStream = ByteArrayOutputStream().also { written = it }

    @Implementation
    override fun commit(statusReceiver: IntentSender) {
        waiting += statusReceiver
    }

    companion object {
        var written = ByteArrayOutputStream()
        val waiting = mutableListOf<IntentSender>()
    }
}

/** Entregar la versión nueva a Android y entender lo que contesta. El instalador es el suyo, pero aquí no instala nada. */
@RunWith(RobolectricTestRunner::class)
@Config(application = ServiceApp::class, sdk = [31, 36], shadows = [KeepingSession::class])
class InstalarEnVivo {
    @get:Rule val folder = TemporaryFolder()
    private val app get() = RuntimeEnvironment.getApplication() as ServiceApp
    private val installer get() = app.packageManager.packageInstaller
    private val mirror by lazy { AppInstaller(app) }

    /** Lo que lleva dentro un archivo, según Android. */
    private fun apk(version: Long, pkg: String = app.packageName): File = folder.newFile().also { file ->
        file.writeBytes(ByteArray(200_000) { (it % 251).toByte() })
        @Suppress("DEPRECATION")
        shadowOf(app.packageManager).setPackageArchiveInfo(file.path, PackageInfo().apply { packageName = pkg; versionCode = version.toInt() })
    }

    @Before
    fun setUp() {
        KeepingSession.waiting.clear()
        app.graph.pc.value = PcView(app.graph.peers.value.single(), PcStatus.On(near = true), Link.DIRECT)
    }

    /** Lo que hace Android con quien espera la respuesta. */
    private fun answer(where: IntentSender, status: Int) =
        where.sendIntent(app, 0, Intent().putExtra(PackageInstaller.EXTRA_STATUS, status), null, null)

    private fun until(state: Update) {
        val end = System.nanoTime() + 5_000_000_000
        while (app.graph.updater.state.value != state) {
            assertTrue("sigue en ${app.graph.updater.state.value}", System.nanoTime() < end)
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(10)
        }
    }

    @Test
    fun solo_acepta_una_version_mayor_de_slipcast() {
        val own = app.packageManager.getPackageInfo(app.packageName, 0).longVersionCode
        assertTrue(mirror.accepts(apk(own + 1)))
        assertFalse("la misma", mirror.accepts(apk(own)))
        assertFalse("otra app", mirror.accepts(apk(own + 1, "com.otra")))
        assertFalse("ni siquiera es una app", mirror.accepts(folder.newFile()))
    }

    @Test
    fun la_entrega_entera_y_escucha_lo_que_contesta() {
        val file = apk(9)
        mirror.install(file)
        val session = installer.mySessions.single()
        assertEquals(app.packageName, session.appPackageName)
        if (Build.VERSION.SDK_INT >= 33) {
            assertEquals("con otro origen, Android 13 y 14 bloquearían la accesibilidad", PackageInstaller.PACKAGE_SOURCE_OTHER, session.packageSource)
        }
        assertArrayEquals(file.readBytes(), KeepingSession.written.toByteArray())
        assertNull(app.graph.updater.state.value)
        answer(KeepingSession.waiting.single(), PackageInstaller.STATUS_FAILURE_STORAGE)
        until(Update.Failed(UpdateProblem.NO_SPACE))
    }

    /** Si contestara por la de antes, parecería que falló la de ahora. */
    @Test
    fun un_intento_anterior_no_contesta_por_el_nuevo() {
        repeat(2) { mirror.install(apk(9)) }
        assertEquals("la anterior no ocupa sitio", 1, installer.mySessions.size)
        val (old, new) = KeepingSession.waiting
        // Es lo que contesta Android al abandonarla.
        assertThrows(IntentSender.SendIntentException::class.java) { answer(old, PackageInstaller.STATUS_FAILURE_ABORTED) }
        answer(new, PackageInstaller.STATUS_FAILURE_BLOCKED)
        until(Update.Failed(UpdateProblem.BLOCKED))
    }

    @Test
    fun entiende_cada_respuesta_de_android() {
        fun answer(status: Int, extra: Intent.() -> Unit = {}) = answerOf(Intent().putExtra(PackageInstaller.EXTRA_STATUS, status).apply(extra))
        assertNull("ya está puesta", answer(PackageInstaller.STATUS_SUCCESS))
        val question = Intent("android.content.pm.action.CONFIRM_INSTALL")
        assertEquals(Update.Confirm(question), answer(PackageInstaller.STATUS_PENDING_USER_ACTION) { putExtra(Intent.EXTRA_INTENT, question) })
        for ((status, why) in mapOf(
            PackageInstaller.STATUS_FAILURE_ABORTED to UpdateProblem.REFUSED,
            PackageInstaller.STATUS_FAILURE_BLOCKED to UpdateProblem.BLOCKED,
            PackageInstaller.STATUS_FAILURE_STORAGE to UpdateProblem.NO_SPACE,
            PackageInstaller.STATUS_FAILURE_CONFLICT to UpdateProblem.UNKNOWN,
            PackageInstaller.STATUS_FAILURE_INVALID to UpdateProblem.UNKNOWN,
            PackageInstaller.STATUS_FAILURE to UpdateProblem.UNKNOWN,
            // Quiere preguntar algo, y no dice qué.
            PackageInstaller.STATUS_PENDING_USER_ACTION to UpdateProblem.UNKNOWN,
        )) assertEquals("$status", Update.Failed(why), answer(status))
        assertEquals(
            "nadie dijo que no: Android exige que quien la hace esté registrado", Update.Failed(UpdateProblem.UNKNOWN),
            answer(PackageInstaller.STATUS_FAILURE_ABORTED) { putExtra("android.content.pm.extra.DEVELOPER_VERIFICATION_FAILURE_REASON", 1) },
        )
    }

    @Test
    fun sabe_si_puede_antes_de_empezar() {
        assertFalse(mirror.blocked)
        assertFalse(mirror.allowed)
        shadowOf(app.packageManager).setCanRequestPackageInstalls(true)
        assertTrue(mirror.allowed)
        val permission = AppInstaller.permission(app)
        assertEquals("package:${app.packageName}", permission.dataString)
        for (rule in listOf(UserManager.DISALLOW_INSTALL_APPS, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES_GLOBALLY)) {
            val users = shadowOf(app.getSystemService(UserManager::class.java))
            users.setUserRestriction(Process.myUserHandle(), rule, true)
            assertTrue(rule, mirror.blocked)
            users.setUserRestriction(Process.myUserHandle(), rule, false)
        }
    }
}
