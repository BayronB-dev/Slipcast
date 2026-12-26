package dev.mirror.app.session

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.media.AudioManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.wifi.WifiManager
import android.os.Bundle
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager.LayoutParams
import android.widget.FrameLayout
import androidx.activity.addCallback
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.ComposeView
import androidx.core.content.edit
import androidx.lifecycle.lifecycleScope
import dev.mirror.app.R
import dev.mirror.app.SpokenActivity
import dev.mirror.app.core.AppGraph
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.PowerAction
import dev.mirror.app.core.PowerResult
import dev.mirror.app.core.ViewRequest
import dev.mirror.app.graph
import dev.mirror.app.session.screen.Entrance
import dev.mirror.app.session.screen.SessionView
import dev.mirror.app.session.ui.LocalEntrance
import dev.mirror.app.session.ui.SessionActions
import dev.mirror.app.session.ui.SessionBar
import dev.mirror.app.session.ui.SessionOverlay
import dev.mirror.app.session.ui.SessionUi
import dev.mirror.app.session.ui.Shortcut
import dev.mirror.app.session.ui.TabPlace
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Ver y manejar el PC. */
open class SessionActivity : SpokenActivity(), SessionActions {
    companion object {
        /** Identificador del PC que se quiere ver. */
        const val EXTRA_PEER = "peer"

        /** Cuánto espera la conexión a que se vuelva a la app. */
        private const val AWAY_MS = 60_000L

        /** Un texto corto se escribe; uno largo tarda menos por el portapapeles. */
        private const val TYPED_PASTE = 200
        private const val MAX_PASTE = 250_000

        /** Quien ya abrió el menú no necesita que se le diga dónde está. */
        private const val MENU_KNOWN = "menu_conocido"

        /** Lo que tarda un texto en llegar al portapapeles del PC, además de la red. */
        private const val PASTE_MS = 250L
    }

    /** Las pruebas ponen aquí un núcleo de mentira. */
    protected open val graph: AppGraph by lazy { (this as Context).graph }
    protected open val background: CoroutineDispatcher = Dispatchers.Default
    private val core by lazy { graph.core }
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java) }
    private lateinit var link: SessionLink
    private lateinit var screen: SessionView
    private lateinit var ui: SessionUi
    private val volume by lazy { PhoneVolume(this) { ui.volume = it } }
    private var monitor = 0
    private var decoders = emptyList<DecoderLimits>()
    private var away: Job? = null

    /**
     * Entre [onStart] y [onStop]. El ciclo de vida de AndroidX lo sabe un poco después: preguntarle
     * desde lo que se lanza en [onStart] daba «no» si la respuesta era inmediata, y no se conectaba.
     */
    private var inView = false

    /** Ya se despidió del PC. */
    private var gone = false

    // --- Ciclo de vida ---

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val peer = intent.getStringExtra(EXTRA_PEER) ?: return finish()
        link = SessionLink(core, peer, { graph.isWatching(peer) }, { graph.isCarrying(peer) }, ::request)
        screen = SessionView(this, core) { peer }
        val name = graph.peers.value.find { it.id == peer }?.name.orEmpty()
        ui = SessionUi(link.state, graph.settings, screen.input.modifiers, name, savedTab())
        nameScreen()
        screen.onToggleKeyboard = ::toggleKeyboard
        screen.keyboard.onPaste = ::pasteFromPhone
        setUpWindow()

        // Sin saltar de hilo ni esperar: hay que estar escuchando antes de pedir nada.
        lifecycleScope.launch(Dispatchers.Main.immediate, CoroutineStart.UNDISPATCHED) { core.events.collect(::on) }
        lifecycleScope.launch { link.state.collect(::show) }
        lifecycleScope.launch {
            graph.settings.collect {
                screen.apply(it)
                link.refresh()
            }
        }
        onBackPressedDispatcher.addCallback(this) { back() }
    }

    override fun onStart() {
        super.onStart()
        if (!::link.isInitialized) return
        inView = true
        away?.cancel()
        gone = false
        core.cursorListener = screen.cursorListener
        volume.watch()
        wifi.forEach { it.acquire() }
        connectivity.registerDefaultNetworkCallback(networkBack)
        lifecycleScope.launch {
            decoders = withContext(background) { runCatching { Decoders.limits }.getOrDefault(emptyList()) }
            // Pudo irse a segundo plano mientras tanto.
            if (inView) link.resume()
        }
    }

    override fun onStop() {
        super.onStop()
        inView = false
        if (!::link.isInitialized) return
        connectivity.unregisterNetworkCallback(networkBack)
        volume.unwatch()
        wifi.forEach { it.release() }
        // Si ya se abrió otra sesión, escucha ella.
        if (core.cursorListener === screen.cursorListener) core.cursorListener = null
        if (gone) return
        closeKeyboard()
        ui.menu = false
        screen.releaseAll()
        link.pause()
        away = lifecycleScope.launch {
            delay(AWAY_MS)
            sayGoodbye()
        }
    }

    /** El idioma puede cambiar con la sesión abierta, y no es motivo para empezarla otra vez: los demás textos se leen al dibujar. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (::screen.isInitialized) nameScreen()
    }

    private fun nameScreen() {
        screen.contentDescription = getString(R.string.sesion_pantalla)
    }

    override fun onDestroy() {
        // Al recrearse por un cambio de configuración la sesión continúa en la nueva.
        if (::link.isInitialized && !isChangingConfigurations) sayGoodbye()
        super.onDestroy()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        val peer = intent.getStringExtra(EXTRA_PEER) ?: return
        setIntent(intent)
        when {
            !::link.isInitialized -> recreate()
            peer != link.peer -> {
                sayGoodbye()
                recreate()
            }
            // Pidió entrar: no hace falta que vuelva a decirlo aquí.
            link.state.value.phase == Phase.ENDED -> link.show()
        }
    }

    private fun sayGoodbye() {
        if (gone) return
        gone = true
        screen.releaseAll()
        link.leave()
        screen.restart()
    }

    private fun back() {
        val state = link.state.value
        when {
            ui.menu -> ui.menu = false
            ui.bar -> closeKeyboard()
            // El gesto de volver se hace sin querer: durante la sesión abre el menú, donde está salir.
            state.live -> openMenu()
            else -> leave()
        }
    }

    // --- Ventana ---

    @Suppress("DEPRECATION")
    private val wifi by lazy {
        val manager = applicationContext.getSystemService(WifiManager::class.java)
        // El segundo cubre los celulares que no tienen el modo de baja latencia.
        listOf(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, WifiManager.WIFI_MODE_FULL_HIGH_PERF)
            .map { mode -> manager.createWifiLock(mode, "slipcast:sesion").apply { setReferenceCounted(false) } }
    }

    @Suppress("DEPRECATION") // Lo que las sustituye no existe en Android 11 y 12.
    private fun setUpWindow() {
        volumeControlStream = AudioManager.STREAM_MUSIC
        window.setDecorFitsSystemWindows(false)
        // La ventana no cambia de tamaño: solo así Android cuenta cuánto ocupa el teclado.
        window.setSoftInputMode(LayoutParams.SOFT_INPUT_ADJUST_RESIZE or LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN)
        window.attributes = window.attributes.apply { preferredDisplayModeId = fastestMode() }

        val bar = ComposeView(this).apply { setContent { SessionBar(ui, this@SessionActivity) } }
        val controls = ComposeView(this).apply {
            setContent { CompositionLocalProvider(LocalEntrance provides screen.entrance) { SessionOverlay(ui, this@SessionActivity) } }
        }
        val root = FrameLayout(this)
        root.addView(screen, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        root.addView(Controls(bar), FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
        root.addView(Controls(controls), FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        root.setOnApplyWindowInsetsListener { _, insets ->
            val notch = insets.getInsets(WindowInsets.Type.displayCutout())
            screen.setSafeArea(notch.left, notch.top, notch.right, notch.bottom)
            keyboardSeen(insets.isVisible(WindowInsets.Type.ime()))
            insets
        }
        setContentView(root)
        hideBars()
        screen.requestFocus()
    }

    private inner class Controls(content: ComposeView) : FrameLayout(this@SessionActivity) {
        init {
            addView(content)
            // Los botones no se quedan con el foco: el teclado se cerraría al tocarlos.
            descendantFocusability = FOCUS_BLOCK_DESCENDANTS
        }

        /** Con la imagen a la vista, los botones de la escena que se desvanece no se quedan con ningún toque nuevo. */
        override fun dispatchTouchEvent(event: MotionEvent): Boolean {
            val fading = watchingSince?.let { SystemClock.uptimeMillis() - it < Entrance.ENTER_MS } == true
            return !(fading && event.actionMasked == MotionEvent.ACTION_DOWN) && super.dispatchTouchEvent(event)
        }
    }

    private fun hideBars() = window.insetsController?.run {
        systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        hide(WindowInsets.Type.systemBars())
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && ::screen.isInitialized) hideBars()
    }

    /** El modo de más cuadros por segundo sin cambiar de resolución: el cursor se mueve con él. */
    private fun fastestMode(): Int {
        val now = display?.mode ?: return 0
        val same = display?.supportedModes.orEmpty()
            .filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }
        return same.maxByOrNull { it.refreshRate }?.modeId ?: 0
    }

    // --- La sesión ---

    private fun request(maxFps: Int): ViewRequest {
        val mode = display?.mode
        val hz = display?.supportedModes?.maxOfOrNull { it.refreshRate } ?: 60f
        val size = Screen(mode?.physicalWidth ?: 0, mode?.physicalHeight ?: 0, hz)
        return viewRequest(decoders, size, graph.settings.value, monitor, maxFps)
    }

    private fun on(event: CoreEvent) {
        link.on(event)
        if (event.peer != link.peer) return
        when (event) {
            is CoreEvent.PowerDone ->
                if (event.result == PowerResult.UNSUPPORTED || event.result == PowerResult.FAILED) ui.hint = R.string.aviso_no_se_pudo
            is CoreEvent.StreamInfoChanged -> link.state.value.stream?.let(screen::setStream)
            else -> Unit
        }
    }

    private fun show(state: SessionState) {
        if (state.ending == Ending.CLOSED) return leave()
        screen.active = state.live
        watchingSince = if (state.phase == Phase.LIVE) watchingSince ?: SystemClock.uptimeMillis() else null
        screen.picture = state.phase == Phase.LIVE || state.phase == Phase.INTERRUPTED && state.picture
        // Autocorregir una contraseña la estropea.
        screen.keyboard.secret = state.desktop.secure || state.desktop.locked || !state.desktop.userSession
        if (!state.live) ui.menu = false
        if (state.phase == Phase.LIVE && !hinted) {
            hinted = true
            // Cuando la imagen ya llegó a su sitio: antes, el aviso se vería a medias.
            if (!getPreferences(MODE_PRIVATE).getBoolean(MENU_KNOWN, false)) {
                screen.postDelayed({ if (!ui.menu) ui.hint = R.string.aviso_pestana }, Entrance.ENTER_MS.toLong())
            }
        }
        // En un corte breve el teclado se queda donde estaba.
        if (state.phase == Phase.SEARCHING || state.phase == Phase.ENDED) closeKeyboard()
        // En la vista y no en la ventana: cambiar la ventana, aunque sea a lo mismo, la recoloca.
        screen.keepScreenOn = state.phase != Phase.ENDED
    }

    /** Desde cuándo se ve el PC sin nada delante; null si no se ve. */
    private var watchingSince: Long? = null

    /** Volvió internet después de darse por vencido. */
    private val networkBack = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = runOnUiThread {
            if (inView && link.state.value.phase == Phase.ENDED) link.resume()
        }
    }

    // --- Teclado ---

    private var keyboardVisible = false
    private val keyboardGone = Runnable { if (!keyboardVisible && screen.keyboard.open) closeKeyboard() }

    /** Si el usuario esconde el teclado con el gesto de volver, la barra se va con él. */
    private fun keyboardSeen(visible: Boolean) {
        if (visible == keyboardVisible) return
        keyboardVisible = visible
        screen.removeCallbacks(keyboardGone)
        // Al girar, Android lo esconde y lo muestra otra vez.
        if (!visible && screen.keyboard.open) screen.postDelayed(keyboardGone, 300)
    }

    private fun closeKeyboard() {
        screen.keyboard.hide()
        ui.bar = false
        // Sin la barra nada muestra que siguen fijados: un toque más los suelta.
        screen.input.modifiers.value.filterValues { it == Latch.LOCKED }.keys.forEach(screen.input::latch)
    }

    override fun toggleKeyboard() {
        if (ui.bar) return closeKeyboard()
        ui.bar = true
        screen.keyboard.show()
    }

    override fun toggleSoftKeyboard() = if (screen.keyboard.open) screen.keyboard.hide() else screen.keyboard.show()

    override fun keyDown(code: Int) {
        screen.input.keyDown(code)
        screen.keyboard.forget()
    }

    override fun keyUp(code: Int) = screen.input.keyUp(code)

    override fun latch(modifier: ModifierKey) {
        screen.input.latch(modifier)
        if (screen.input.modifiers.value[modifier] == Latch.LOCKED) screen.buzz()
    }

    override fun covered(from: Int?) = screen.setCovered(from)

    // --- Menú y atajos ---

    /** Ya se recordó en esta sesión dónde está el menú. */
    private var hinted = false

    override fun openMenu() {
        ui.menu = true
        ui.hint = null
        getPreferences(MODE_PRIVATE).edit { putBoolean(MENU_KNOWN, true) }
    }

    override fun run(shortcut: Shortcut) {
        when (shortcut) {
            Shortcut.PASTE_FROM_PHONE -> return pasteFromPhone()
            Shortcut.SECURITY -> core.send(CoreCommand.SecureAttention(link.peer))
            else -> screen.input.chord(*shortcut.keys)
        }
        screen.keyboard.forget()
    }

    /** Solo cuando se pide: desde Android 12, leer el portapapeles muestra un aviso. */
    private fun pasteFromPhone() {
        val clip = getSystemService(ClipboardManager::class.java).primaryClip
        val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString().orEmpty()
        when {
            text.isEmpty() -> ui.hint = R.string.aviso_nada_copiado
            text.length > MAX_PASTE -> ui.hint = R.string.aviso_texto_largo
            // Escribirlo no toca el portapapeles del PC; con saltos de línea podría enviar mensajes a medias.
            text.length <= TYPED_PASTE && text.none { it == '\n' || it == '\t' } -> screen.input.type(text)
            else -> {
                core.send(CoreCommand.Clipboard(link.peer, text))
                val network = (link.state.value.stats?.rttUs ?: 0) / 1000L
                screen.postDelayed({ screen.input.chord(Keys.CTRL, Keys.V) }, PASTE_MS + 2 * network)
            }
        }
        screen.keyboard.forget()
    }

    override fun change(change: (AppSettings) -> AppSettings) = graph.updateSettings(change)
    override fun volume(up: Boolean) = volume.step(up)

    override fun pickMonitor(index: Int) {
        monitor = index
        link.refresh()
    }

    /**
     * Lo deja del otro lado hasta salir de la sesión, diga lo que diga el sensor: acostado en la
     * cama, el sensor se equivoca.
     */
    override fun turn() {
        val upright = resources.configuration.orientation == Configuration.ORIENTATION_PORTRAIT
        requestedOrientation =
            if (upright) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
    }

    override fun lockPc() = core.send(CoreCommand.Power(link.peer, PowerAction.LOCK))
    override fun cancelPower() = core.send(CoreCommand.CancelPower(link.peer))
    override fun retry() = link.show()

    override fun leave() {
        sayGoodbye()
        finish()
        // La escena del inicio sigue desde aquí: nada que deslizar.
        @Suppress("DEPRECATION") // Lo que la sustituye no existe hasta Android 14.
        overridePendingTransition(0, 0)
    }

    // --- Pestaña ---

    private fun savedTab(): TabPlace = getPreferences(MODE_PRIVATE).run {
        val usual = TabPlace()
        TabPlace(
            getBoolean("pestana_izquierda", usual.left),
            getFloat("pestana_de_pie", usual.upright),
            getFloat("pestana_tumbado", usual.sideways),
        )
    }

    override fun moveTab(place: TabPlace) {
        ui.tab = place
        getPreferences(MODE_PRIVATE).edit {
            putBoolean("pestana_izquierda", place.left)
            putFloat("pestana_de_pie", place.upright)
            putFloat("pestana_tumbado", place.sideways)
        }
    }
}
