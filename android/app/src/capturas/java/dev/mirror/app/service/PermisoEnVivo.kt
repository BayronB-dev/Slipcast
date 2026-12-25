package dev.mirror.app.service

import android.app.Notification
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.os.Environment
import dev.mirror.app.control.ControlBench
import dev.mirror.app.control.ProjectionActivity
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.Peer
import dev.mirror.app.core.RemoteInput
import dev.mirror.app.core.SessionWant
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.TouchPhase
import dev.mirror.app.core.ViewRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowStatFs

/** Un PC unido sin permiso no ve, no maneja y no deja nada en este celular hasta que se le permite. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class PermisoEnVivo : ControlBench() {
    private val seePc = CoreCommand.Connect(
        "pc", SessionWant(viewPc = true), ViewRequest(StreamKind.PC_SCREEN, view.codecs, 1920, 1080, 60, true, view.quality),
    )
    private val clipboard get() = app.getSystemService(ClipboardManager::class.java)
    private val copied get() = clipboard.primaryClip?.getItemAt(0)?.text?.toString()

    @Before
    fun withoutPermission() {
        parts.allow("pc", false)
        FakeMedia.reset()
        ShadowStatFs.registerStats(Environment.getExternalStorageDirectory(), 10_000_000, 5_000_000, 5_000_000)
        Robolectric.buildContentProvider(FakeMedia::class.java).create("media")
    }

    private fun questions() = notifications().filter { it.actions?.map { action -> action.title } == listOf("Permitir", "No") }
    private fun question(): Notification = questions().single()

    /** Toca un botón del aviso, y hace lo que haría Android con él. */
    private fun press(notice: Notification, label: String) {
        val action = shadowOf(notice.actions.single { it.title == label }.actionIntent)
        if (action.isActivity) Robolectric.buildActivity(AllowActivity::class.java, action.savedIntent).setup()
        else service.get().onStartCommand(action.savedIntent, 0, 9)
        pass(200)
    }

    private fun refusals() = core.sent.filterIsInstance<CoreCommand.StreamEnded>().map { it.reason }

    /** Todo lo que puede intentar un PC con una conexión abierta, y que nada de eso haga efecto. */
    private fun nothingWorks() {
        val accessibility = enableAccessibility()
        val before = keyboard()
        arrive(CoreEvent.StartView("pc", view), CoreEvent.StartView("pc", view.copy(maxFps = 30)))
        input(RemoteInput.Touch(0, TouchPhase.DOWN, 9, 9), RemoteInput.Touch(0, TouchPhase.UP, 9, 9), RemoteInput.Text("hola"))
        core.remoteInputListener!!.onTouchMove(intArrayOf(0, 5, 5))
        arrive(CoreEvent.TypeText("pc", "hola"), CoreEvent.FileOffer("pc", 7, "a.bin", 10))
        passForReal(300)
        assertEquals("ni se captura", emptyList<String>(), core.captures)
        assertNull("ni se le pregunta a Android", shadowOf(app).peekNextStartedActivity())
        assertNull(MirrorService.asking.value)
        assertNull(MirrorService.viewer.value)
        assertEquals("ni se toca", emptyList<Any>(), shadowOf(accessibility).gesturesDispatched)
        assertEquals("ni se escribe", "", field.text.toString())
        assertEquals(before, keyboard())
        assertTrue("ni entra ningún archivo", core.files.isEmpty() && FakeMedia.rows.isEmpty())
        assertEquals("todo es la misma pregunta", 1, questions().size)
    }

    @Test
    fun cuando_llama_no_hace_nada_hasta_que_se_le_permite() {
        startService()
        arrive(CoreEvent.Call("pc", SessionWant(viewPhone = true)))
        assertEquals("se le contesta: así el PC dice que falta aceptarlo aquí", "pc", core.last<CoreCommand.Connect>()!!.peer)
        arrive(CoreEvent.Connected("pc", home))
        val told = core.last<CoreCommand.SetPhoneState>()!!.state
        assertFalse(told.canCapture || told.canControl || told.canType)
        clipboard.setPrimaryClip(ClipData.newPlainText("", "mío"))
        nothingWorks()
        arrive(CoreEvent.Clipboard("pc", "del PC"))
        assertEquals("ni se cambia lo copiado", "mío", copied)
        assertEquals("el PC sigue esperando", emptyList<StreamEndReason>(), refusals())
        assertEquals(setOf("pc"), MirrorService.unanswered.value)
    }

    @Test
    fun en_una_sesion_que_empezo_este_celular_tampoco() {
        startService()
        core.send(seePc)
        arrive(CoreEvent.Connecting("pc", SessionWant(viewPc = true)), CoreEvent.Connected("pc", home))
        nothingWorks()
        // Lo que se copia en el PC mientras se maneja desde aquí sí llega: es parte de manejarlo.
        arrive(CoreEvent.Clipboard("pc", "del PC"))
        assertEquals("del PC", copied)
        core.send(CoreCommand.StopView("pc", StreamKind.PC_SCREEN))
        arrive(CoreEvent.Clipboard("pc", "otra cosa"))
        assertEquals("ya no se está manejando", "del PC", copied)
    }

    @Test
    fun al_permitirlo_entra_a_esa_misma_llamada() {
        startService()
        arrive(CoreEvent.Call("pc", SessionWant(viewPhone = true)), CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
        assertEquals("PC de la sala quiere ver y manejar este celular", question().title)
        // Tocar el aviso abre la app, pero no como su icono: con «entrar al abrir» taparía la pregunta.
        assertNull(shadowOf(question().contentIntent).savedIntent.action)
        press(question(), "Permitir")
        assertEquals(setOf("pc"), parts.allowed.value)
        assertEquals(emptyList<Notification>(), questions())
        assertEquals(emptySet<String>(), MirrorService.unanswered.value)
        // Android pregunta por la captura enseguida, sin que el PC tenga que repetir nada.
        answerProjection(granted = true)
        until("que el PC lo vea") { MirrorService.viewer.value == "pc" }
        assertEquals(1, core.captures.size)
        assertEquals("nadie le dijo que no", emptyList<StreamEndReason>(), refusals())
        enableAccessibility()
        pass(200)
        assertTrue(core.last<CoreCommand.SetPhoneState>()!!.state.canControl)
        tap()
        assertTrue("y lo maneja", shadowOf(dev.mirror.app.control.InputService.current.value).gesturesDispatched.isNotEmpty())
    }

    @Test
    fun decir_que_no_se_le_cuenta_al_pc_y_puede_volver_a_pedirlo() {
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view), CoreEvent.FileOffer("pc", 7, "a.bin", 10))
        press(question(), "No")
        assertEquals(listOf(StreamEndReason.PERMISSION_MISSING), refusals())
        assertEquals(CoreCommand.RefuseFile("pc", 7), core.last<CoreCommand.RefuseFile>())
        assertEquals(emptySet<String>(), parts.allowed.value)
        assertEquals(emptyList<Notification>(), questions())
        arrive(CoreEvent.StartView("pc", view))
        assertEquals("vuelve a sonar", 0, question().flags and Notification.FLAG_ONLY_ALERT_ONCE)
        assertEquals("apartar el aviso es decir que no", question().actions[1].actionIntent, question().deleteIntent)
        // Desde la app se contesta igual.
        MirrorService.refuse(app, "pc")
        service.get().onStartCommand(shadowOf(app).nextStartedService, 0, 9)
        pass(100)
        assertEquals(2, refusals().size)
        assertEquals(emptyList<Notification>(), questions())
        assertEquals(emptyList<String>(), core.captures)
    }

    @Test
    fun si_el_pc_se_canso_de_esperar_la_proxima_vez_entra_sin_preguntar() {
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
        arrive(CoreEvent.StopView("pc", StreamKind.PHONE_SCREEN), CoreEvent.Disconnected("pc", DisconnectReason.REMOTE))
        val left = question()
        press(left, "Permitir")
        passForReal(200)
        assertEquals("ya no hay nadie esperando", emptyList<String>(), core.captures)
        assertNull(shadowOf(app).peekNextStartedActivity())
        assertTrue(refusals().isEmpty() && questions().isEmpty())
        watch()
        assertEquals(1, core.captures.size)
        assertEquals(emptyList<Notification>(), questions())
    }

    @Test
    fun un_archivo_espera_a_que_se_permita_y_entonces_llega() {
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.FileOffer("pc", 7, "foto.jpg", 1000), CoreEvent.FileOffer("pc", 8, "otra.jpg", 1000))
        assertEquals("PC de la sala quiere enviar un archivo a este celular", question().title)
        // El PC espera dos minutos a que alguien lo acepte: mientras tanto no se le cuelga.
        repeat(5) { skip(20) }
        assertNull(core.last<CoreCommand.Disconnect>())
        // El PC se arrepiente del primero.
        arrive(CoreEvent.FileEnded("pc", 7, false))
        assertTrue(core.files.isEmpty())
        press(question(), "Permitir")
        until("aceptar el segundo") { 8L in core.files }
        assertEquals(setOf(8L), core.files.keys)
        assertNull(core.last<CoreCommand.RefuseFile>())
    }

    @Test
    fun quitar_el_permiso_corta_en_el_acto() {
        parts.allow("pc", true)
        startService()
        val accessibility = enableAccessibility()
        watch()
        arrive(CoreEvent.FileOffer("pc", 7, "a.bin", 1000))
        until("aceptar el archivo") { 7L in core.files }
        val gestures = shadowOf(accessibility).gesturesDispatched
        tap()
        val before = gestures.size
        assertTrue(before > 0)
        parts.allow("pc", false)
        tap()
        assertEquals("ni un toque más", before, gestures.size)
        until("que deje de verlo") { MirrorService.viewer.value == null }
        assertEquals(StreamEndReason.STOPPED_LOCALLY, refusals().last())
        assertEquals(CoreCommand.CancelFile("pc", 7), core.last<CoreCommand.CancelFile>())
        assertFalse(core.last<CoreCommand.SetPhoneState>()!!.state.canCapture)
        arrive(CoreEvent.StartView("pc", view))
        assertEquals("la próxima vez tiene que pedirlo", 1, questions().size)
    }

    @Test
    fun el_permiso_es_de_cada_pc() {
        parts.peers.value += Peer("oficina", DeviceKind.PC, "PC de la oficina")
        parts.allow("oficina", true)
        startService()
        watch("oficina")
        arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
        assertEquals("oficina", MirrorService.viewer.value)
        assertEquals("PC de la sala quiere ver y manejar este celular", question().title)
        // Mientras lo maneja uno, el otro ni escribe ni se entera de lo que se copia.
        enableAccessibility()
        pass(200)
        tap()
        input(RemoteInput.Text("hola"))
        arrive(CoreEvent.TypeText("pc", " y adiós"))
        pass(200)
        assertEquals("hola", field.text.toString())
        keys(CTRL, A)
        keys(CTRL, C)
        pass(100)
        assertEquals(CoreCommand.Clipboard("oficina", "hola"), core.last<CoreCommand.Clipboard>())
        // Olvidado, no queda nada que preguntar.
        parts.peers.value = parts.peers.value.filter { it.id != "pc" }
        pass(100)
        assertEquals(emptyList<Notification>(), questions())
        assertEquals("oficina", MirrorService.viewer.value)
    }

    /** Quien llama no decide lo que hace este celular: si dijera que lo está viendo, le daría el portapapeles. */
    @Test
    fun una_llamada_no_hace_que_este_celular_mire_al_pc() {
        startService()
        arrive(CoreEvent.Call("pc", SessionWant(viewPc = true, viewPhone = true)))
        assertEquals(CoreCommand.Connect("pc", SessionWant(viewPhone = true)), core.last<CoreCommand.Connect>())
        assertNull(core.viewing.value)
    }

    /** Para abrir la actividad de «Permitir», Android obliga a desbloquear. Con showWhenLocked no lo haría. */
    @Test
    @Suppress("DEPRECATION")
    fun permitir_exige_desbloquear_y_ninguna_otra_app_puede_hacerlo() {
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
        assertTrue(shadowOf(question().actions[0].actionIntent).isActivity)
        val info = app.packageManager.getActivityInfo(Intent(app, AllowActivity::class.java).component!!, 0)
        assertFalse(info.exported)
        val showWhenLocked = 0x800000
        assertEquals(0, info.flags and showWhenLocked)
        // Sin decir a quién, no se le permite a nadie.
        Robolectric.buildActivity(AllowActivity::class.java, Intent()).setup()
        assertEquals(emptySet<String>(), parts.allowed.value)
    }

    @Test
    fun la_pregunta_de_android_sale_despues_y_si_se_rechaza_se_dice() {
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
        press(question(), "Permitir")
        until("la pregunta de Android") { shadowOf(app).peekNextStartedActivity() != null }
        assertEquals(ProjectionActivity::class.java.name, shadowOf(app).peekNextStartedActivity().component!!.className)
        answerProjection(granted = false)
        assertEquals(listOf(StreamEndReason.PERMISSION_MISSING), refusals())
        assertEquals("el permiso ya está dado", setOf("pc"), parts.allowed.value)
    }
}
