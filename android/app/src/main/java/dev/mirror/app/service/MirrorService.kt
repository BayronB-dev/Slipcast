package dev.mirror.app.service

import android.app.AppOpsManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleService
import androidx.lifecycle.lifecycleScope
import dev.mirror.app.Language
import dev.mirror.app.R
import dev.mirror.app.control.InputService
import dev.mirror.app.control.RemoteControl
import dev.mirror.app.control.RemoteKeyboard
import dev.mirror.app.control.ScreenCapture
import dev.mirror.app.control.ScreenWaker
import dev.mirror.app.control.SoundCapture
import dev.mirror.app.core.AppGraph
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.FarewellReason
import dev.mirror.app.core.HostState
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PhoneState
import dev.mirror.app.core.RemoteInput
import dev.mirror.app.core.SessionWant
import dev.mirror.app.core.StreamEndReason
import dev.mirror.app.core.StreamKind
import dev.mirror.app.graph
import dev.mirror.app.spoken
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Mantiene a este celular disponible para el PC y atiende lo que pide: verlo, manejarlo, escribir,
 * copiar, enviar archivos o encender otro equipo. Vive desde que arranca el celular.
 */
class MirrorService : LifecycleService(), ScreenCapture.Host, RemoteControl.Listener, PhoneStatus.Listener {
    private lateinit var app: AppGraph
    private lateinit var notices: Notices
    private lateinit var locks: Locks
    private lateinit var waker: ScreenWaker
    private lateinit var status: PhoneStatus
    private lateinit var capture: ScreenCapture
    private lateinit var sound: SoundCapture
    private lateinit var keyboard: RemoteKeyboard
    private lateinit var control: RemoteControl
    private lateinit var files: FileReceiver
    private lateinit var network: NetworkWatch
    private lateinit var doze: DozeWatch

    private val sessions = Sessions()

    /** Lo que pidieron los PC sin permiso, hasta que el usuario decida. */
    private val requests = MutableStateFlow(emptyList<Request>())
    private var toldPhone: PhoneState? = null
    private var toldHost: HostState? = null

    /** El PC ya tocó algo, no solo mira. */
    private var controlled = false

    /** Lo último que el PC puso en el portapapeles. */
    private var fromPc: String? = null

    @Volatile private var projecting = false

    private val opChanges = AppOpsManager.OnOpChangedListener { _, _ -> Permissions.refresh(this) }

    override fun onCreate() {
        super.onCreate()
        watcher.value = null
        notices = Notices(this)
        if (!goForeground()) return stopSelf()
        running = true

        app = graph
        locks = Locks(this)
        waker = ScreenWaker(this)
        status = PhoneStatus(this, waker, this)
        capture = ScreenCapture(this, app.core, this)
        // Mientras este celular ve un PC, no: callarlo callaría también el sonido de ese PC, y sin callarlo volvería con eco.
        val listener = combine(capture.flow.showing, app.core.viewing) { viewer, pc -> viewer.takeIf { pc == null } }
        sound = SoundCapture(this, app.core, capture::projection, listener, Permissions.state.map { it.sound })
        keyboard = RemoteKeyboard(this, ::copied)
        control = RemoteControl(this, keyboard, waker, this)
        files = FileReceiver(this, app.core, notices, lifecycleScope) { locks.set("archivos", it) }
        network = NetworkWatch(this) {
            app.core.send(CoreCommand.NetworkChanged)
            // Un ayudante sin Wi-Fi debe decir que no puede antes de que se lo pidan.
            onStatusChanged()
        }
        doze = DozeWatch(this) { app.core.send(CoreCommand.Awoke) }
        doze.schedule()

        // Por si la vez anterior quedó puesto el teclado propio.
        keyboard.end()
        if (!waker.locked) capture.prepare()
        app.core.remoteInputListener = control
        Permissions.refresh(this)
        Permissions.watch(this, opChanges)

        lifecycleScope.launch { app.core.events.collect(::handle) }
        lifecycleScope.launch { app.settings.collect { onStatusChanged() } }
        lifecycleScope.launch { app.peers.collect(::known) }
        lifecycleScope.launch { app.allowed.collect(::trusted) }
        app.quick?.let { quick -> lifecycleScope.launch { quick.glance.collect { refreshNotice() } } }
        app.helper?.let { role -> lifecycleScope.launch { role.need.collect { refreshNotice() } } }
        lifecycleScope.launch { capture.flow.viewer.collect(::watched) }
        lifecycleScope.launch { capture.flow.showing.collect(::seen) }
        lifecycleScope.launch { capture.prepared.collect { ready.value = it } }
        lifecycleScope.launch {
            merge(Permissions.state, InputService.current, capture.prepared).collect { onStatusChanged() }
        }
        lifecycleScope.launch {
            // Quien mira sin permiso deja de mirar, se lo quitaran antes o después de empezar.
            combine(capture.flow.viewer, app.allowed) { viewer, allowed -> viewer != null && viewer !in allowed }.collect { if (it) cut() }
        }
        lifecycleScope.launch { repairControl() }
        lifecycleScope.launch { closeUnused() }
        app.sender?.let { sender -> lifecycleScope.launch { sender.targets.collect { locks.set("envios", it.isNotEmpty()) } } }
        lifecycleScope.launch { files.senders.collect { arriving.value = it } }
        lifecycleScope.launch { Language.now.drop(1).collect { speakAgain() } }
    }

    /** Cambió el idioma: lo que sigue a la vista se dice otra vez en el nuevo. Lo que ya se contó se queda como estaba. */
    private fun speakAgain() {
        notices.nameChannels()
        refreshNotice()
        waiting.value.forEach { question(it, alert = false) }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        if (running) when (intent?.action) {
            ACTION_CUT -> cut()
            ACTION_REFUSE -> intent.identifier?.let { answered(it, yes = false) }
            ACTION_CHECK -> doze.check()
            ACTION_DROP -> intent.identifier?.toIntOrNull()?.let { app.sender?.forget(it) }
            ACTION_WAKE_UP -> {
                // Lo justo para que el núcleo compruebe su conexión antes de que el celular vuelva a dormir.
                locks.moment(10_000)
                doze.check()
                doze.schedule()
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        if (running) {
            running = false
            app.core.remoteInputListener = null
            Permissions.unwatch(this, opChanges)
            network.close()
            status.close()
            control.close()
            keyboard.close()
            sound.close()
            capture.close()
            waker.release()
            locks.close()
            watcher.value = null
            asker.value = null
            arriving.value = emptySet()
            waiting.value = emptySet()
            ready.value = false
        }
        super.onDestroy()
    }

    // --- Lo que llega del núcleo ---

    private fun handle(event: CoreEvent) {
        when (event) {
            is CoreEvent.Connecting -> {
                sessions.connecting(event.peer)
                holdSession()
            }
            is CoreEvent.Connected -> {
                sessions.connected(event.peer)
                holdSession()
                tell(event.peer, phoneState())
            }
            // Lo que quedó pulsado no debe seguir así hasta que vuelva la red.
            is CoreEvent.Interrupted -> if (event.peer == capture.flow.viewer.value) control.releaseAll()
            is CoreEvent.Disconnected -> gone(event.peer)
            is CoreEvent.PeerGone -> gone(event.peer)
            is CoreEvent.Call -> answer(event)
            is CoreEvent.StartView -> if (event.view.stream == StreamKind.PHONE_SCREEN) {
                if (event.view.audio) checkSound()
                sound.flow.viewed(event.peer, event.view.audio)
                show(event)
            }
            is CoreEvent.SetAudio -> {
                if (event.enabled) checkSound()
                sound.flow.ask(event.peer, event.enabled)
            }
            is CoreEvent.StopView -> if (event.stream == StreamKind.PHONE_SCREEN) {
                withdraw { it.peer == event.peer && it.event is CoreEvent.StartView }
                capture.flow.stop(event.peer)
            }
            is CoreEvent.CaptureFailed -> {
                Log.w(LOG_TAG, "el codificador falló: ${event.text}")
                capture.flow.failed()
            }
            // Por la misma vía que los toques, para respetar el orden.
            is CoreEvent.TypeText -> if (event.peer == watcher.value) control.onInput(listOf(RemoteInput.Text(event.text)))
            // Lo copiado en el PC es parte de manejarlo desde aquí; si no, solo entra con permiso.
            is CoreEvent.Clipboard -> if (allows(event.peer) || app.core.viewing.value == event.peer) paste(event.text)
            is CoreEvent.FileOffer -> if (allows(event.peer)) files.offered(event) else ask(Request(event.peer, event))
            is CoreEvent.FileProgress -> files.progress(event)
            is CoreEvent.FileEnded -> {
                withdraw { it.peer == event.peer && (it.event as? CoreEvent.FileOffer)?.id == event.id }
                files.ended(event.peer, event.id, event.ok)
            }
            is CoreEvent.WakeRequest -> wake(event)
            is CoreEvent.Cloud -> doze.heard()
            // Dormido, el celular dejaría de insistir y el PC lo daría por ido mientras el usuario escribe o acepta.
            is CoreEvent.JoinDigits, CoreEvent.JoinConfirm -> locks.moment(JOIN_MS)
            else -> Unit
        }
    }

    private fun answer(call: CoreEvent.Call) {
        // Con la pantalla apagada el celular volvería a dormirse antes de terminar de conectar.
        locks.moment(CONNECT_MS)
        // Si ya hay sesión o se está recuperando, el núcleo vuelve solo. Pedirla otra vez le haría
        // olvidar cómo estaba viendo el PC este celular. Y ver el PC no lo decide el PC.
        if (!sessions.has(call.peer)) app.core.send(CoreCommand.Connect(call.peer, SessionWant(viewPhone = call.want.viewPhone)))
    }

    private fun show(event: CoreEvent.StartView) {
        if (!allows(event.peer)) return ask(Request(event.peer, event))
        onWakeAsked()
        capture.flow.start(event.peer, event.view)
    }

    /** El permiso para oírlo pudo darse en los ajustes de Android, sin pasar por la app. */
    private fun checkSound() {
        if (!Permissions.state.value.sound) Permissions.refresh(this)
    }

    private fun missing(peer: String) =
        app.core.send(CoreCommand.StreamEnded(peer, StreamKind.PHONE_SCREEN, StreamEndReason.PERMISSION_MISSING))

    private fun gone(peer: String) {
        sessions.ended(peer)
        holdSession()
        withdraw { it.peer == peer }
        capture.flow.stop(peer)
        files.lost(peer)
    }

    // --- El permiso de cada PC ---

    private class Request(val peer: String, val event: CoreEvent)

    /** Verlo, manejarlo y enviarle archivos es un solo permiso. Unirse no lo da. */
    private fun allows(peer: String) = peer in app.allowed.value

    /**
     * Se le pregunta al usuario, y mientras tanto lo que pidió el PC espera. Él ya sabe que hay que aceptarlo
     * aquí: se lo dijo [forStranger] al conectar.
     */
    private fun ask(request: Request) {
        // Si la pregunta es de otra vez, conviene que vuelva a sonar.
        val fresh = requests.value.none { it.peer == request.peer }
        // De ver la pantalla solo vale lo último que pidió.
        if (request.event is CoreEvent.StartView) withdraw { it.peer == request.peer && it.event is CoreEvent.StartView }
        requests.update { it + request }
        waiting.update { it + request.peer }
        question(request.peer, alert = fresh)
    }

    private fun question(peer: String, alert: Boolean) =
        notices.askForAccess(peer, nameOf(peer), file = requests.value.lastOrNull { it.peer == peer }?.event is CoreEvent.FileOffer, alert)

    /** El PC ya no espera eso. La pregunta sigue en pie, por si lo vuelve a pedir. */
    private fun withdraw(which: (Request) -> Boolean) = requests.update { it.filterNot(which) }

    /** Con el sí, lo que siga esperando el PC pasa ahora mismo por donde habría pasado. */
    private fun answered(peer: String, yes: Boolean) {
        val mine = requests.value.filter { it.peer == peer }
        withdraw { it.peer == peer }
        waiting.update { it - peer }
        notices.accessAnswered(peer)
        for (request in mine) when {
            // Mientras se decidía, el PC pudo pedir el sonido: lo que dijo al principio ya no vale.
            yes && request.event is CoreEvent.StartView -> show(request.event)
            yes -> handle(request.event)
            request.event is CoreEvent.FileOffer -> app.core.send(CoreCommand.RefuseFile(peer, request.event.id))
            else -> missing(peer)
        }
    }

    private fun trusted(allowed: Set<String>) {
        control.enable(controllable())
        files.senders.value.filter { it !in allowed }.forEach(files::stop)
        // Los conectados se enteran de lo que pueden hacer ahora.
        sessions.live.value.forEach { tell(it, phoneState()) }
        waiting.value.intersect(allowed).forEach { answered(it, yes = true) }
    }

    /** Por un PC que ya no está unido no queda nada que preguntar. */
    private fun known(peers: List<Peer>) {
        (waiting.value - peers.map { it.id }.toSet()).forEach { answered(it, yes = false) }
        refreshNotice()
    }

    private fun tell(peer: String, phone: PhoneState) =
        app.core.send(CoreCommand.SetPhoneState(peer, if (allows(peer)) phone else phone.forStranger()))

    private fun holdSession() = locks.set("sesion", sessions.any)

    /**
     * El PC solo cierra las conexiones que él pidió, y este celular, las suyas al salir. La que
     * empezó uno y siguió usando el otro no la cerraría nadie. Con quien espera a que el usuario decida se
     * mantiene: cuánto espera es cosa suya.
     */
    private suspend fun closeUnused() {
        val senders = combine(files.senders, app.updater?.source ?: flowOf(null), app.sender?.targets ?: flowOf(emptySet())) { files, app, targets ->
            files + setOfNotNull(app) + targets
        }
        combine(sessions.live, app.core.viewing, capture.flow.viewer, senders, requests) { live, seen, viewer, sending, asking ->
            unused(live, seen, viewer, sending + asking.map { it.peer })
        }.distinctUntilChanged().collectLatest { idle ->
            if (idle.isEmpty()) return@collectLatest
            delay(UNUSED_MS)
            idle.forEach { app.core.send(CoreCommand.Disconnect(it)) }
        }
    }

    /** Este equipo se quedó en casa para encender otros, pero solo los que conoce. */
    private fun wake(request: CoreEvent.WakeRequest) {
        fun reply(sent: Boolean) = app.core.send(CoreCommand.WakeAck(request.peer, request.request, sent))
        val waker = app.helper?.waker
        val target = app.peers.value.find { it.id == request.target }
        if (waker == null || target == null) return reply(false)
        val macs = (target.macs + request.macs).distinct().take(MAX_MACS)
        locks.moment(CONNECT_MS)
        lifecycleScope.launch {
            // Con la pantalla apagada el Wi-Fi puede tardar un instante en volver.
            repeat(4) {
                if (waker.wake(macs, onSent = { reply(true) })) return@launch
                delay(500)
            }
            reply(false)
        }
    }

    // --- Verlo y manejarlo ---

    /** Alguien quiere ver el celular, o dejó de quererlo. */
    private fun watched(peer: String?) {
        asker.value = peer
        if (peer == null) return waker.release()
        waker.hold()
        if (!waker.screenOn) waker.insist()
    }

    /** Solo con alguien mirando: es quien deja de mirar quien suelta después la pantalla. */
    override fun onWakeAsked() {
        if (capture.flow.viewer.value == null) return
        waker.hold()
        if (watcher.value != null) waker.unlock()
    }

    override fun onControlled() {
        controlled = true
        refreshNotice()
    }

    /** Alguien ya lo ve: a partir de aquí se le deja tocar. */
    private fun seen(peer: String?) {
        watcher.value = peer
        controlled = false
        // Si cambia quien mira, lo que dejó pulsado el anterior no es suyo.
        control.releaseAll()
        control.enable(controllable())
        if (peer != null) {
            waker.unlock()
            if (InputService.current.value == null) lifecycleScope.launch { repairControl() }
        }
        refreshNotice()
        onStatusChanged()
    }

    /** Lo maneja quien lo está viendo, si tiene permiso. */
    private fun controllable() = watcher.value?.let(::allows) == true

    private fun cut() {
        val peer = capture.flow.viewer.value ?: return
        capture.flow.cut()
        // Por la misma conexión se está viendo el PC, o enviándole algo: esa parte sigue.
        if (app.core.viewing.value == peer || app.sender?.isSending(peer) == true) return
        lifecycleScope.launch {
            // Primero sale el motivo; si no, el PC creería que se cayó la conexión.
            delay(300)
            app.core.send(CoreCommand.Disconnect(peer))
        }
    }

    /** Algunos fabricantes apagan la accesibilidad por su cuenta; con el permiso del PC se vuelve a activar. */
    private suspend fun repairControl() {
        // A un ayudante no lo maneja nadie.
        if (app.helper != null) return
        delay(REPAIR_AFTER_MS)
        val lost = app.allowed.value.isNotEmpty() && InputService.current.value == null
        if (!lost || !Permissions.canWriteSettings(this)) return
        // Si seguía en la lista, no la apagó nadie: Android tardaba en ponerla en marcha.
        val removed = !Permissions.accessibilityRequested(this)
        if (Permissions.repair(this).accessibility && removed) app.closures?.repaired()
    }

    private fun paste(text: String) {
        if (!app.settings.value.shareClipboard) return
        val clip = ClipData.newPlainText(getString(R.string.app_name), text)
        // Android rechaza los textos que no caben en un mensaje entre procesos.
        runCatching { getSystemService(ClipboardManager::class.java).setPrimaryClip(clip) }
            .onSuccess { fromPc = text }
            .onFailure { Log.w(LOG_TAG, "no se pudo copiar: ${it.javaClass.simpleName}") }
    }

    private fun copied(text: String) {
        // Lo que acaba de poner el PC no se le devuelve.
        if (text == fromPc || !app.settings.value.shareClipboard) return
        fromPc = null
        watcher.value?.takeIf(::allows)?.let { app.core.send(CoreCommand.Clipboard(it, text)) }
    }

    // --- ScreenCapture.Host, desde el hilo de la captura ---

    override fun projecting(active: Boolean) {
        projecting = active
        if (running) goForeground()
    }

    override fun askOnScreen(show: Boolean) {
        val peer = capture.flow.viewer.value
        if (show && peer != null) notices.askForCapture(nameOf(peer)) else notices.captureAnswered()
    }

    override fun ended(peer: String, reason: StreamEndReason) =
        app.core.send(CoreCommand.StreamEnded(peer, StreamKind.PHONE_SCREEN, reason))

    // --- Estado ---

    override fun onStatusChanged() {
        val phone = phoneState()
        if (worthTelling(toldPhone, phone)) {
            toldPhone = phone
            sessions.live.value.forEach { tell(it, phone) }
        }
        val host = status.host(app.settings.value, phone, busy = watcher.value != null, app.helper)
        if (host != toldHost) {
            toldHost = host
            app.core.send(CoreCommand.SetState(host))
        }
        // Un ayudante enchufado puede permitirse no dormir, y así contesta siempre a la primera.
        locks.set("ayudante", app.helper != null && status.plugged)
    }

    override fun onScreenOn() = doze.screenOn()
    override fun onUnlocked() = capture.prepare()
    override fun onShutdown() = app.core.send(CoreCommand.Farewell(FarewellReason.SHUTDOWN))

    private fun phoneState() = status.phone(Permissions.state.value, capture.prepared.value)

    private fun nameOf(peer: String) =
        app.peers.value.find { it.id == peer }?.name?.ifBlank { null } ?: spoken().getString(R.string.aviso_tu_pc)

    private fun refreshNotice() {
        if (running) goForeground()
    }

    /** Falso si Android no deja mostrar el servicio, algo que solo pasa si lo revive en segundo plano. */
    private fun goForeground(): Boolean {
        val pcs = if (::app.isInitialized) app.peers.value.filter { it.kind == DeviceKind.PC } else emptyList()
        val role = if (::app.isInitialized) app.helper else null
        val viewer = watcher.value?.let(::nameOf)
        var types = ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        if (projecting) types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
        val notice = if (role != null) notices.helper(role.need.value, pcs.lastOrNull()?.let { nameOf(it.id) })
        else notices.status(pcs.isNotEmpty() || !::app.isInitialized, viewer, controlled, if (::app.isInitialized) app.quick?.glance?.value else null)
        return try {
            ServiceCompat.startForeground(this, Notices.STATUS_ID, notice, types)
            true
        } catch (e: RuntimeException) {
            Log.w(LOG_TAG, "Android no permitió el servicio en primer plano", e)
            false
        }
    }

    companion object {
        private const val CONNECT_MS = 30_000L

        /** Lo que Windows espera a que se acepte, con margen. */
        private const val JOIN_MS = 75_000L
        private const val REPAIR_AFTER_MS = 3_000L
        private const val MAX_MACS = 8

        /** Lo mismo que espera la pantalla de la sesión a que se vuelva a la app. */
        private const val UNUSED_MS = 60_000L
        internal const val ACTION_CUT = "dev.mirror.CORTAR"
        private const val ACTION_REFUSE = "dev.mirror.NEGAR"
        private const val ACTION_CHECK = "dev.mirror.COMPROBAR"
        private const val ACTION_DROP = "dev.mirror.DEJAR"
        internal const val ACTION_WAKE_UP = "dev.mirror.DESPERTAR"

        @Volatile private var running = false
        private val watcher = MutableStateFlow<String?>(null)

        /** El PC que está viendo este celular, o null. */
        val viewer: StateFlow<String?> = watcher.asStateFlow()

        private val asker = MutableStateFlow<String?>(null)

        /** El PC que quiere ver este celular, aunque todavía no haya imagen. */
        val asking: StateFlow<String?> = asker.asStateFlow()

        private val arriving = MutableStateFlow(emptySet<String>())

        /** Los PC de los que está llegando algún archivo: salir de la sesión con uno no debe cortarlo. */
        val receiving: StateFlow<Set<String>> = arriving.asStateFlow()

        private val waiting = MutableStateFlow(emptySet<String>())

        /**
         * Los PC sin permiso que quisieron ver este celular o enviarle algo, y a los que falta contestar: que sí,
         * con [AppGraph.allow]; que no, con [refuse].
         */
        val unanswered: StateFlow<Set<String>> = waiting.asStateFlow()

        private val ready = MutableStateFlow(false)

        /** Se puede ver este celular sin que Android pregunte, aunque el permiso sea solo hasta que se reinicie. */
        val prepared: StateFlow<Boolean> = ready.asStateFlow()

        /** Se puede llamar siempre; no hace nada si ya está en marcha. */
        fun start(context: Context) {
            if (running) return
            try {
                ContextCompat.startForegroundService(context, Intent(context, MirrorService::class.java))
            } catch (e: IllegalStateException) {
                // Desde Android 12 no se puede en segundo plano, salvo con la batería sin restricciones.
                Log.w(LOG_TAG, "ahora no se puede arrancar el servicio: ${e.message}")
            }
        }

        /** Lo mismo que «Cortar» en el aviso: el PC deja de ver y manejar este celular. */
        fun cut(context: Context) {
            if (running) context.startService(intent(context, ACTION_CUT))
        }

        /** Lo mismo que «No» en el aviso: ese PC sigue sin permiso, y puede volver a pedirlo. */
        fun refuse(context: Context, peer: String) {
            if (running) context.startService(refusal(context, peer))
        }

        /** Hay algo que enviar, y mientras el celular dormía la conexión con el punto de encuentro pudo morir. */
        fun check(context: Context) {
            if (running) context.startService(intent(context, ACTION_CHECK)) else start(context)
        }

        internal fun refusal(context: Context, peer: String): Intent = intent(context, ACTION_REFUSE).setIdentifier(peer)

        /** Lo mismo que «Cancelar» en el aviso de lo que se envía a un PC. */
        internal fun dropDelivery(context: Context, id: Int): Intent = intent(context, ACTION_DROP).setIdentifier(id.toString())

        internal fun intent(context: Context, action: String): Intent =
            Intent(context, MirrorService::class.java).setAction(action)
    }
}
