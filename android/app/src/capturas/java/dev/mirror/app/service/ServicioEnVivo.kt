package dev.mirror.app.service

import android.Manifest.permission.RECORD_AUDIO
import android.Manifest.permission.WRITE_SECURE_SETTINGS
import android.app.Activity
import android.app.AlarmManager
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
import android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
import android.media.AudioManager
import android.os.Environment
import android.os.ParcelFileDescriptor.AutoCloseOutputStream
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings.Secure
import dev.mirror.app.MainActivity
import dev.mirror.app.control.InputService
import dev.mirror.app.control.RemoteIme
import dev.mirror.app.control.UnlockActivity
import dev.mirror.app.core.Cargo
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.Glance
import dev.mirror.app.core.HostState
import dev.mirror.app.core.Link
import dev.mirror.app.core.Mood
import dev.mirror.app.core.PairingError
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.PhoneSound
import dev.mirror.app.core.Quality
import dev.mirror.app.core.Reachability
import dev.mirror.app.core.SendEnd
import dev.mirror.app.core.SendStep
import dev.mirror.app.core.SessionWant
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.Tap
import dev.mirror.app.core.Update
import dev.mirror.app.core.Updater
import dev.mirror.app.core.ViewRequest
import dev.mirror.app.quick.QuickActivity
import dev.mirror.app.session.SessionActivity
import java.io.File
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowStatFs
import org.robolectric.shadows.ShadowSystemClock

/** Dejarse ver y estar disponible, de principio a fin. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class ServicioEnVivo : ServiceBench() {
    private val types get() = service.get().foregroundServiceType
    private val status get() = shadowOf(service.get()).lastForegroundNotification
    private val idle = FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
    private val capturing = FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
    private val seePc = CoreCommand.Connect(
        "pc", SessionWant(viewPc = true), ViewRequest(StreamKind.PC_SCREEN, listOf(Codec.H264), 1920, 1080, 60, true, Quality.AUTO),
    )

    private fun cut() {
        service.get().onStartCommand(Intent(app, MirrorService::class.java).setAction(MirrorService.ACTION_CUT), 0, 2)
        pass(600)
    }

    private fun screenHeld(): Boolean {
        val waker = MirrorService::class.java.getDeclaredField("waker").apply { isAccessible = true }.get(service.get())
        return (waker.javaClass.getDeclaredField("lock").apply { isAccessible = true }.get(waker) as PowerManager.WakeLock).isHeld
    }

    @Test
    fun arranca_y_cuenta_su_estado() {
        startService()
        assertEquals("Disponible para tu PC", status.title)
        assertEquals(idle, types)
        assertFalse(core.last<CoreCommand.SetState>()!!.state.busy)
        assertNotNull(core.remoteInputListener)
        assertEquals(1, shadowOf(app.getSystemService(AlarmManager::class.java)).scheduledAlarms.size)
        service.destroy()
        pass(200)
        assertNull(core.remoteInputListener)
        startService()
    }

    /** Desde el aviso de siempre se entra al PC, o se le despierta si duerme y se puede. */
    @Test
    fun el_aviso_deja_entrar_o_despertar_y_cambia_con_el_pc() {
        startService()
        assertNull("aún no se sabe nada", status.actions)
        fun see(mood: Mood, tap: Tap): Pair<String?, String?> {
            parts.quick.glance.value = Glance("pc", "PC de la sala", mood, tap)
            pass(40)
            return status.text to status.actions?.single()?.title?.toString()
        }
        assertEquals("PC de la sala · Despierto" to "Entrar", see(Mood.AWAKE, Tap.ENTER))
        val enter = shadowOf(status.actions.single().actionIntent).savedIntent
        assertEquals(SessionActivity::class.java.name, enter.component!!.className)
        assertEquals("pc", enter.getStringExtra(SessionActivity.EXTRA_PEER))
        assertEquals("PC de la sala · Apagado" to "Despertar", see(Mood.OFF, Tap.WAKE))
        val wake = shadowOf(status.actions.single().actionIntent).savedIntent
        assertEquals(QuickActivity::class.java.name to QuickActivity.WAKE, wake.component!!.className to wake.action)
        assertEquals("fuera de casa no se ofrece lo que no se puede", "PC de la sala · Apagado" to null, see(Mood.OFF, Tap.OPEN))
        assertEquals("lo que no se sabe no se dice", null to "Entrar", see(Mood.UNKNOWN, Tap.ENTER))
        assertEquals("Disponible para tu PC", status.title)
        // Con el PC mirando, lo que urge es poder cortarlo.
        watch()
        assertEquals("Cortar", status.actions.single().title)
        assertNull(status.text)
    }

    @Test
    fun arranca_solo_con_los_avisos_del_sistema() {
        BootReceiver().onReceive(app, Intent("otra.cosa"))
        assertNull(shadowOf(app).nextStartedService)
        for (action in listOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED)) {
            BootReceiver().onReceive(app, Intent(action))
            assertEquals(MirrorService::class.java.name, shadowOf(app).nextStartedService.component!!.className)
        }
    }

    @Test
    fun una_llamada_se_contesta_conectando_y_no_se_repite() {
        startService()
        val call = CoreEvent.Call("pc", SessionWant(viewPhone = true))
        arrive(call)
        assertEquals(CoreCommand.Connect("pc", SessionWant(viewPhone = true)), core.last<CoreCommand.Connect>())
        arrive(CoreEvent.Connecting("pc", SessionWant(viewPhone = true)), CoreEvent.Connected("pc", home))
        assertEquals("pc", core.last<CoreCommand.SetPhoneState>()!!.peer)
        // Volver a conectar haría olvidar al núcleo cómo se estaba viendo el celular.
        arrive(call, CoreEvent.Interrupted("pc"), call)
        assertEquals(1, core.count<CoreCommand.Connect>())
        arrive(CoreEvent.Disconnected("pc", DisconnectReason.LOST), call)
        assertEquals(2, core.count<CoreCommand.Connect>())
    }

    @Test
    fun sin_permiso_pregunta_y_si_se_rechaza_lo_dice() {
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
        // Android no dejó abrir la pregunta desde segundo plano: queda en un aviso.
        until("el aviso") { notifications().any { it.title == "PC de la sala quiere ver este celular" } }
        assertNotNull(notifications().first { "quiere ver" in it.title }.fullScreenIntent)
        answerProjection(granted = false)
        assertEquals(StreamEndReason.PERMISSION_MISSING, core.last<CoreCommand.StreamEnded>()?.reason)
        assertTrue(notifications().none { "quiere ver" in it.title })
        assertEquals(emptyList<String>(), core.captures)
    }

    @Test
    fun ver_dejar_de_ver_y_cortar_desde_el_aviso() {
        startService()
        watch()
        assertEquals(1, core.captures.size)
        assertEquals(capturing, types)
        assertTrue("ya no hace falta que el usuario acepte nada", MirrorService.prepared.value)
        assertEquals("PC de la sala está viendo este celular", status.title)
        assertEquals("Cortar", status.actions.single().title)
        assertTrue(core.last<CoreCommand.SetState>()!!.state.busy)
        arrive(CoreEvent.StopView("pc", StreamKind.PHONE_SCREEN))
        pass(300)
        assertEquals("para", core.captures.last())
        assertNull(MirrorService.viewer.value)
        assertEquals("la proyección se conserva un rato", capturing, types)
        // Vuelve a mirar sin que Android pregunte.
        shadowOf(app).clearNextStartedActivities()
        arrive(CoreEvent.StartView("pc", view))
        until("que vuelva a verlo") { MirrorService.viewer.value == "pc" }
        assertNull(shadowOf(app).nextStartedActivity)
        cut()
        assertEquals(StreamEndReason.STOPPED_LOCALLY, core.last<CoreCommand.StreamEnded>()?.reason)
        assertEquals(CoreCommand.Disconnect("pc"), core.last<CoreCommand.Disconnect>())
        assertFalse(core.last<CoreCommand.SetState>()!!.state.busy)
        service.destroy()
        pass(300)
        assertTrue("al cerrar se suelta", "stop" in projected)
        assertFalse(MirrorService.prepared.value)
        startService()
    }

    /** Los dos se ven a la vez por la misma conexión: cortar un sentido no toca el otro. */
    @Test
    fun cortar_no_cierra_la_sesion_en_la_que_se_ve_el_pc() {
        startService()
        // Conectó porque el PC llamó; después se abrió la sesión desde el celular.
        arrive(CoreEvent.Connecting("pc", SessionWant(viewPhone = true)))
        watch()
        core.send(seePc)
        cut()
        assertEquals(StreamEndReason.STOPPED_LOCALLY, core.last<CoreCommand.StreamEnded>()?.reason)
        assertNull(core.last<CoreCommand.Disconnect>())
    }

    @Test
    fun la_conexion_que_ya_no_usa_nadie_se_cierra_al_minuto() {
        startService()
        // La abrió el celular para ver al PC, y el PC aprovechó para ver el celular.
        arrive(CoreEvent.Connecting("pc", SessionWant(viewPc = true)))
        core.send(seePc)
        watch()
        assertTrue(MirrorService.asking.value == "pc")
        // El celular se va: la conexión se queda para el PC.
        core.send(CoreCommand.StopView("pc", StreamKind.PC_SCREEN))
        repeat(10) { skip(20) }
        assertNull(core.last<CoreCommand.Disconnect>())
        // El PC también deja de mirar, y él no cierra lo que no abrió.
        arrive(CoreEvent.StopView("pc", StreamKind.PHONE_SCREEN))
        skip(40)
        assertNull("por si vuelve", core.last<CoreCommand.Disconnect>())
        skip(30)
        assertEquals(CoreCommand.Disconnect("pc"), core.last<CoreCommand.Disconnect>())
    }

    /** Por una red lenta puede tardar más de un minuto, y por esa conexión no se ve nada. */
    @Test
    fun mientras_llega_la_version_nueva_no_se_cierra_la_conexion() {
        startService()
        parts.pc.value = PcView(parts.peers.value.single(), PcStatus.On(near = false), Link.DIRECT, version = "0.5.0")
        val updater = parts.updater
        updater.start()
        assertEquals(CoreCommand.Connect("pc", SessionWant()), core.last<CoreCommand.Connect>())
        arrive(CoreEvent.Connecting("pc", SessionWant()), CoreEvent.Connected("pc", home))
        updater.on(CoreEvent.Connected("pc", home))
        updater.on(CoreEvent.AppOffer("pc", 7, "0.5.0", 1000))
        repeat(5) {
            skip(20)
            updater.on(CoreEvent.FileProgress("pc", 7, 100L * it, 1000))
        }
        assertNull(core.last<CoreCommand.Disconnect>())
        updater.on(CoreEvent.FileEnded("pc", 7, true))
        assertEquals(Update.Installing, updater.state.value)
        skip(61)
        assertEquals("ya no hace falta", CoreCommand.Disconnect("pc"), core.last<CoreCommand.Disconnect>())
    }

    /** Lo que se comparte puede tardar más que eso, y salir por la conexión en la que el PC ve este celular. */
    @Test
    fun mientras_se_envia_algo_al_pc_nadie_corta_la_conexion() {
        startService()
        watch()
        val id = parts.sender.send(parts.peers.value.single(), Words)
        arrive(CoreEvent.Presence("pc", Reachability.LOCAL, HOST))
        assertEquals(CoreCommand.SendText("pc", 1, "hola"), core.last<CoreCommand.SendText>())
        assertTrue("con la pantalla apagada, el Wi-Fi se dormiría", held("envios"))
        cut()
        assertEquals("deja de verse", StreamEndReason.STOPPED_LOCALLY, core.last<CoreCommand.StreamEnded>()?.reason)
        repeat(5) { skip(20) }
        assertNull("pero sigue enviándose", core.last<CoreCommand.Disconnect>())
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.SENT))
        assertEquals(SendStep.Done, parts.sender.state.value.getValue(id).step)
        assertFalse(held("envios"))
        skip(61)
        assertEquals("ya no hace falta", CoreCommand.Disconnect("pc"), core.last<CoreCommand.Disconnect>())
    }

    private object Words : Cargo {
        override val files = emptyList<String>()
        override val text = "hola"
        override suspend fun load(index: Int) = error("no hay nada que abrir")
    }

    private fun held(reason: String): Boolean {
        val locks = MirrorService::class.java.getDeclaredField("locks").apply { isAccessible = true }.get(service.get())
        return reason in locks.javaClass.getDeclaredField("reasons").apply { isAccessible = true }.get(locks) as Set<*>
    }

    /** Salir de una sesión no debe dejarlo a medias. */
    @Test
    fun se_sabe_de_que_pc_esta_llegando_un_archivo() {
        FakeMedia.reset()
        ShadowStatFs.registerStats(Environment.getExternalStorageDirectory(), 10_000_000, 5_000_000, 5_000_000)
        Robolectric.buildContentProvider(FakeMedia::class.java).create("media")
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.FileOffer("pc", 7, "a.bin", 10))
        until("que esté llegando") { MirrorService.receiving.value == setOf("pc") }
        arrive(CoreEvent.FileEnded("pc", 7, true))
        until("que ya no") { MirrorService.receiving.value.isEmpty() }
    }

    // --- El sonido ---

    private val sounds get() = core.sent.toList().filterIsInstance<CoreCommand.SetPhoneSound>().map { it.state }

    /** Aquí no hay sonido que tomar: se ve lo que se contesta y que no se calla el celular por nada. */
    @Test
    fun el_sonido_se_pide_con_la_imagen_y_se_contesta_como_va() {
        startService()
        watch()
        assertEquals("a quien no lo pide no se le contesta", emptyList<PhoneSound>(), sounds)
        arrive(CoreEvent.SetAudio("pc", true))
        until("que falta el permiso") { sounds == listOf(PhoneSound.NO_PERMISSION) }
        shadowOf(app).grantPermissions(RECORD_AUDIO)
        // Al volver de la pregunta de Android, la app mira qué permisos tiene.
        Permissions.refresh(app)
        until("que lo intenta") { sounds == listOf(PhoneSound.NO_PERMISSION, PhoneSound.UNAVAILABLE) }
        assertNull(core.soundFor)
        assertFalse(app.getSystemService(AudioManager::class.java).isStreamMute(AudioManager.STREAM_MUSIC))
        arrive(CoreEvent.SetAudio("pc", false))
        until("que ya no") { sounds.last() == PhoneSound.OFF }
    }

    @Test
    fun si_murio_con_el_celular_callado_al_arrancar_le_devuelve_el_sonido() {
        val audio = app.getSystemService(AudioManager::class.java)
        audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_MUTE, 0)
        startService()
        assertTrue("lo calló la persona", audio.isStreamMute(AudioManager.STREAM_MUSIC))
        service.destroy()
        pass(200)
        app.getSharedPreferences("sonido", Context.MODE_PRIVATE).edit().putBoolean("callado", true).commit()
        startService()
        assertFalse(audio.isStreamMute(AudioManager.STREAM_MUSIC))
    }

    private fun turnScreenOn() {
        app.sendBroadcast(Intent(Intent.ACTION_SCREEN_ON))
        pass(60)
    }

    /** El punto de encuentro ya no cuenta nada mientras nada cambia, y el widget puede llevar horas diciendo lo mismo. */
    @Test
    fun al_encender_la_pantalla_se_comprueba_la_nube_si_hace_rato_que_calla() {
        startService()
        turnScreenOn()
        assertEquals("acaba de arrancar", 0, core.count<CoreCommand.Awoke>())
        skip(61)
        repeat(3) { turnScreenOn() }
        assertEquals("como mucho, una vez por minuto", 1, core.count<CoreCommand.Awoke>())
        skip(50)
        arrive(CoreEvent.Cloud(online = true, members = emptyList()))
        skip(50)
        turnScreenOn()
        assertEquals("hay noticias de hace menos de un minuto", 1, core.count<CoreCommand.Awoke>())
        skip(11)
        turnScreenOn()
        assertEquals(2, core.count<CoreCommand.Awoke>())
        assertEquals("comprobarla no es volver a entrar", 0, core.count<CoreCommand.NetworkChanged>())
    }

    /** La alarma suena cada cuarto de hora: despierto o enchufado, el núcleo ya se cuida solo. */
    @Test
    fun la_alarma_solo_avisa_al_nucleo_si_el_celular_durmio() {
        startService()
        fun alarm() {
            service.get().onStartCommand(Intent(app, MirrorService::class.java).setAction(MirrorService.ACTION_WAKE_UP), 0, 2)
            pass(40)
        }
        skip(900)
        alarm()
        assertEquals(0, core.count<CoreCommand.Awoke>())
        ShadowSystemClock.simulateDeepSleep(Duration.ofMinutes(15))
        alarm()
        assertEquals(1, core.count<CoreCommand.Awoke>())
        turnScreenOn()
        assertEquals("se le acaba de preguntar", 1, core.count<CoreCommand.Awoke>())
    }

    /** Android cierra Slipcast delante de quien lo actualizó. */
    @Test
    fun al_actualizarse_desde_aqui_deja_un_aviso_para_volver() {
        fun replaced() = BootReceiver().onReceive(app, Intent(Intent.ACTION_MY_PACKAGE_REPLACED))
        fun notice() = notifications().find { it.title == "Slipcast está al día" }
        replaced()
        assertNull("por el cable, el resultado lo cuenta el PC", notice())
        val folder = File(app.filesDir, Updater.FOLDER).apply { mkdirs() }
        Updater.whole(folder).writeText("la app")
        replaced()
        assertEquals("Toca para abrirlo.", notice()!!.text)
        assertEquals(MainActivity::class.java.name, shadowOf(notice()!!.contentIntent).savedIntent.component!!.className)
        assertFalse("no queda nada que instalar", folder.exists())
    }

    @Test
    fun la_pantalla_nunca_queda_retenida() {
        startService()
        assertFalse(screenHeld())
        // Sin códec común la petición muere tan rápido que quien vigila puede no llegar a verla.
        repeat(5) { core.events.tryEmit(CoreEvent.StartView("pc", view.copy(codecs = listOf(Codec.HEVC)))) }
        passForReal(300)
        assertEquals(StreamEndReason.FAILED, core.last<CoreCommand.StreamEnded>()?.reason)
        assertFalse(screenHeld())
        watch()
        assertTrue(screenHeld())
        arrive(CoreEvent.Disconnected("pc", DisconnectReason.LOST))
        until("que se suelte") { !screenHeld() }
    }

    @Test
    fun al_girar_cambia_la_forma_de_la_imagen() {
        startService()
        watch()
        RuntimeEnvironment.setQualifiers("es-w895dp-h393dp-land-440dpi")
        until("la imagen girada") { core.captures.size == 2 }
        val (width, height) = core.captures.last().substringAfter("pc ").substringBefore('@').split('x').map { it.toInt() }
        assertTrue(width > height)
    }

    @Test
    fun si_falla_el_codificador_insiste_y_al_final_lo_dice() {
        startService()
        watch()
        arrive(CoreEvent.CaptureFailed("prueba"))
        until("otro intento") { core.captures.count { it.startsWith("pc") } == 2 }
        core.captureRefreshListener!!.invoke()
        pass(100)
        repeat(3) {
            arrive(CoreEvent.CaptureFailed("prueba"))
            passForReal(1300)
        }
        assertEquals(StreamEndReason.FAILED, core.last<CoreCommand.StreamEnded>()?.reason)
    }

    @Test
    fun si_la_cortan_desde_el_sistema_no_queda_nada_a_medias() {
        startService()
        watch()
        projectionCallback!!.javaClass.methods.first { it.name == "onStop" }.invoke(projectionCallback)
        until("el motivo") { core.last<CoreCommand.StreamEnded>()?.reason == StreamEndReason.STOPPED_LOCALLY }
        passForReal(200)
        assertEquals("para", core.captures.last())
        assertEquals(idle, types)
        assertNull(MirrorService.viewer.value)
    }

    /** Hay fabricantes que apagan la accesibilidad por su cuenta. Si ningún PC puede manejarlo, nadie la echa en falta. */
    @Test
    fun la_accesibilidad_se_vuelve_a_activar_solo_si_un_pc_puede_manejarlo() {
        shadowOf(app).grantPermissions(WRITE_SECURE_SETTINGS)
        val ours = InputService.id(app)
        fun active() = Secure.getString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty()
        parts.allow("pc", false)
        startService()
        skip(10)
        assertEquals("", active())
        service.destroy()
        parts.allow("pc", true)
        startService()
        skip(10)
        until("que se active") { active() == ours }
    }

    @Test
    fun lo_copiado_se_comparte_solo_si_lo_dicen_los_ajustes() {
        startService()
        watch()
        val clipboard = app.getSystemService(ClipboardManager::class.java)
        arrive(CoreEvent.Clipboard("pc", "ñandú 🙂"))
        assertEquals("ñandú 🙂", clipboard.primaryClip!!.getItemAt(0).text.toString())
        parts.updateSettings { it.copy(shareClipboard = false) }
        arrive(CoreEvent.Clipboard("pc", "otro"))
        assertEquals("ñandú 🙂", clipboard.primaryClip!!.getItemAt(0).text.toString())
    }

    @Test
    fun quitar_el_bloqueo_no_deja_actividades_abiertas() {
        assertTrue("sin bloqueo se cierra sola", Robolectric.buildActivity(UnlockActivity::class.java).create().get().isFinishing)
        val keyguard = shadowOf(app.getSystemService(KeyguardManager::class.java))
        keyguard.setKeyguardLocked(true)
        val waiting = Robolectric.buildActivity(UnlockActivity::class.java).create().start().resume()
        assertFalse(waiting.get().isFinishing)
        waiting.pause().stop()
        assertTrue("si queda tapada, no reaparece después", waiting.get().isFinishing)
    }

    /** Lo que contesta la app a una orden del cable. [meanwhile]: lo que pasa después de pedirla. */
    private fun ask(action: String, invite: String? = null, meanwhile: () -> Unit = {}): String {
        var answer: String? = null
        val receiver = CableReceiver()
        app.registerReceiver(receiver, IntentFilter(action))
        app.sendOrderedBroadcast(Intent(action).apply { invite?.let { putExtra("invite", it) } }, null, object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                answer = resultData
            }
        }, null, Activity.RESULT_CANCELED, null, null)
        pass(40)
        meanwhile()
        repeat(700) { if (answer == null) pass(20) }
        app.unregisterReceiver(receiver)
        return checkNotNull(answer) { "sin respuesta a $action" }
    }

    @Test
    fun ordenes_por_cable() {
        assertTrue("\"ok\":true" in ask("dev.mirror.ESTADO"))
        assertTrue("falta el permiso", app.getString(dev.mirror.app.R.string.cable_falta_ajustes) in ask("dev.mirror.REPARAR"))
        shadowOf(app).grantPermissions(WRITE_SECURE_SETTINGS)
        Secure.putString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES, "com.otra/.Servicio")
        Secure.putString(app.contentResolver, Secure.ENABLED_INPUT_METHODS, "com.google.latin/.LatinIME;123")
        ask("dev.mirror.REPARAR")
        assertEquals(
            "com.otra/.Servicio:${InputService.id(app)}",
            Secure.getString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES),
        )
        assertEquals(
            "com.google.latin/.LatinIME;123:${RemoteIme.id(app)}",
            Secure.getString(app.contentResolver, Secure.ENABLED_INPUT_METHODS),
        )
        assertTrue("\"ok\":false" in ask("dev.mirror.EMPAREJAR"))
        assertTrue(app.getString(dev.mirror.app.R.string.cable_lento) in ask("dev.mirror.EMPAREJAR", "SLIPCAST1:abc"))
        assertEquals(CoreCommand.AcceptInvite("SLIPCAST1:abc", cable = true), core.last<CoreCommand.AcceptInvite>())
    }

    /** Aceptar en Windows puede tardar un minuto, y Android corta antes a quien atiende una orden del cable. */
    @Test
    fun por_cable_se_contesta_en_cuanto_solo_falta_aceptar_en_windows() {
        startService()
        assertFalse(cpuHeld())
        val before = SystemClock.uptimeMillis()
        val answer = ask("dev.mirror.EMPAREJAR", "SLIPCAST1:abc") { core.events.tryEmit(CoreEvent.JoinConfirm) }
        // El PC ya estaba en la lista: decir que sí le haría creer que la unión nueva terminó.
        assertTrue(answer, "\"paired\":[\"pc\"]" in answer && "\"ok\":false" in answer)
        assertTrue(answer, app.getString(dev.mirror.app.R.string.cable_falta_aceptar) in answer)
        assertTrue("no espera a que venza ningún plazo", SystemClock.uptimeMillis() - before < 3_000)
        assertTrue("dormido, el PC lo daría por ido", cpuHeld())
        skip(80)
        assertFalse(cpuHeld())
        val refused = ask("dev.mirror.EMPAREJAR", "SLIPCAST3:abc") { core.events.tryEmit(CoreEvent.PairingFailed(PairingError.OUTDATED)) }
        assertTrue(refused, app.getString(dev.mirror.app.R.string.cable_actualizar) in refused && "\"ok\":false" in refused)
    }

    private fun cpuHeld(): Boolean {
        val locks = MirrorService::class.java.getDeclaredField("locks").apply { isAccessible = true }.get(service.get())
        return (locks.javaClass.getDeclaredField("moment").apply { isAccessible = true }.get(locks) as PowerManager.WakeLock).isHeld
    }

    /** Android cerró la app a mitad de un archivo. Ese aviso no se puede apartar con el dedo, y ya no avanzaría. */
    @Test
    fun al_volver_a_arrancar_no_queda_el_aviso_de_un_archivo_a_medias() {
        val before = Notices(app)
        before.fileProgress(100, "pelicula.mkv", 43)
        before.fileFailed(101, "a.bin")
        assertEquals(setOf("Recibiendo pelicula.mkv", "No se pudo recibir a.bin"), notifications().map { it.title }.toSet())
        startService()
        val left = notifications().map { it.title }
        assertFalse("$left", "Recibiendo pelicula.mkv" in left)
        assertTrue("lo que ya se sabe se queda", "No se pudo recibir a.bin" in left)
    }

    @Test
    fun recibir_archivos() {
        FakeMedia.reset()
        ShadowStatFs.registerStats(Environment.getExternalStorageDirectory(), 10_000_000, 5_000_000, 5_000_000)
        Robolectric.buildContentProvider(FakeMedia::class.java).create("media")
        startService()
        arrive(CoreEvent.Connected("pc", home))
        arrive(CoreEvent.FileOffer("pc", 7, "../../foto año.JPG", 1000))
        until("aceptarlo") { 7L in core.files }
        val row = FakeMedia.rows.getValue(1)
        assertEquals("foto año.JPG", row.getAsString("_display_name"))
        assertEquals("Download/Slipcast", row.getAsString("relative_path"))
        assertEquals("oculto hasta que esté completo", 1, row.getAsInteger("is_pending"))
        AutoCloseOutputStream(core.files[7]!!).use { it.write(ByteArray(1000)) }
        arrive(CoreEvent.FileProgress("pc", 7, 500, 1000))
        // Mientras llega un archivo, la conexión hace falta aunque no se vea nada.
        repeat(5) { skip(20) }
        assertNull(core.last<CoreCommand.Disconnect>())
        arrive(CoreEvent.FileEnded("pc", 7, true))
        until("guardarlo") { row.getAsInteger("is_pending") == 0 }
        assertEquals(1000L, FakeMedia.file(1).length())
        until("el aviso") { notifications().any { it.title == "foto año.JPG" && it.text == "Guardado en Descargas, carpeta Slipcast" } }
        // Uno que falla, otro a medias cuando se va el PC, y otro que no se puede crear.
        arrive(CoreEvent.FileOffer("pc", 8, "a.bin", 10))
        until("aceptar el segundo") { 8L in core.files }
        arrive(CoreEvent.FileEnded("pc", 8, false))
        until("el fallo") { notifications().any { it.title == "No se pudo recibir a.bin" } }
        // Tras un corte, el PC lo ofrece otra vez: el aviso nuevo sustituye al del fallo.
        arrive(CoreEvent.FileOffer("pc", 11, "a.bin", 10))
        until("aceptarlo otra vez") { 11L in core.files }
        assertTrue(notifications().none { it.title.startsWith("No se pudo") })
        arrive(CoreEvent.FileEnded("pc", 11, true))
        arrive(CoreEvent.FileOffer("pc", 9, "b.bin", 10))
        until("aceptar el tercero") { 9L in core.files }
        arrive(CoreEvent.Disconnected("pc", DisconnectReason.LOST))
        until("borrar lo incompleto") { FakeMedia.rows.keys == setOf(1L, 3L) }
        FakeMedia.full = true
        arrive(CoreEvent.FileOffer("pc", 10, "c.bin", 10))
        until("rechazarlo") { core.last<CoreCommand.RefuseFile>() == CoreCommand.RefuseFile("pc", 10) }
        assertEquals(setOf(1L, 3L), FakeMedia.rows.keys)
    }

    private companion object {
        val HOST = HostState(DeviceKind.PC, "PC de la sala", "0.5.0", true, false, false, emptyList(), true, true, listOf(Codec.H264))
    }
}
