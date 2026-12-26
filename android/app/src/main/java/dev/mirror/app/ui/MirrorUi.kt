package dev.mirror.app.ui

import android.app.Activity
import android.app.ActivityOptions
import android.app.KeyguardManager
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.PredictiveBackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedContentScope
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.rememberTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.runtime.toMutableStateList
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.IntSize
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import dev.mirror.app.BuildConfig
import dev.mirror.app.Features
import dev.mirror.app.Graph
import dev.mirror.app.MainActivity
import dev.mirror.app.R
import dev.mirror.app.core.EnterOffer
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.Now
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PeerBook
import dev.mirror.app.core.Repository
import dev.mirror.app.core.Update
import dev.mirror.app.service.AppInstaller
import dev.mirror.app.service.Brand
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Permission
import dev.mirror.app.service.Permissions
import dev.mirror.app.service.Report
import dev.mirror.app.service.phoneName
import dev.mirror.app.session.SessionActivity
import dev.mirror.app.ui.componentes.Dialogo
import dev.mirror.app.ui.helper.FormerHelperScreen
import dev.mirror.app.ui.helper.HelperActions
import dev.mirror.app.ui.helper.HelperRisk
import dev.mirror.app.ui.helper.HelperScreen
import dev.mirror.app.ui.home.HomeActions
import dev.mirror.app.ui.home.HomeScreen
import dev.mirror.app.ui.pair.CableScreen
import dev.mirror.app.ui.pair.FLIGHT_MS
import dev.mirror.app.ui.pair.JoinActions
import dev.mirror.app.ui.pair.JoinScreen
import dev.mirror.app.ui.pair.ScanActions
import dev.mirror.app.ui.pair.ScanScreen
import dev.mirror.app.ui.settings.AlertAppsScreen
import dev.mirror.app.ui.settings.Licenses
import dev.mirror.app.ui.settings.LicensesScreen
import dev.mirror.app.ui.settings.PermissionsPlace
import dev.mirror.app.ui.settings.SettingsActions
import dev.mirror.app.ui.settings.SettingsScreen
import dev.mirror.app.ui.settings.missingHere
import dev.mirror.app.ui.settings.rememberChosenLanguage
import dev.mirror.app.ui.settings.rememberQuickSpots
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import dev.mirror.app.ui.theme.pared
import java.time.LocalDateTime
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Las pantallas, de la primera a las que salen de ella. [ROOT] es el inicio, o lo que toque en un ayudante. Sin
 * ningún PC, la primera es [JOIN].
 */
internal enum class Place { ROOT, SETTINGS, PERMISSIONS, LICENSES, JOIN, SCAN, CABLE, ALERT_APPS }

/** Lo que la persona quiere encender y hay que explicarle, o pedirle permiso, antes. */
private enum class Wish {
    /** Manejar este celular desde el PC. */
    CONTROL,
    /** Ver sus notificaciones en el PC. */
    ALERTS,
    /** Lo mismo, ya explicado: ningún PC puede ver todavía este celular. */
    ALERTS_ACCESS,
}

/** Toda la interfaz. [graph] es null el instante que tarda en cargarse. [entering]: puede estar a punto de irse a la sesión. */
@Composable
fun MirrorUi(graph: Graph?, entering: Boolean = false) {
    Box(Modifier.fillMaxSize().pared()) {
        if (graph != null) Places(graph, entering)
    }
}

@Composable
private fun Places(graph: Graph, entering: Boolean) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    val owner = LocalLifecycleOwner.current
    val repository = graph.repository
    // Lo que terminó antes de abrir la app es de otra vez. Al girar, en cambio, se estaba leyendo.
    rememberSaveable { true.also { repository.pairingSeen() } }
    val pc by repository.pc.collectAsStateWithLifecycle()
    val pairing by repository.pairing.collectAsStateWithLifecycle()
    val nearby by repository.nearby.collectAsStateWithLifecycle()
    val settings by graph.settings.collectAsStateWithLifecycle()
    val peers by graph.peers.collectAsStateWithLifecycle()
    val allowed by graph.allowed.collectAsStateWithLifecycle()
    val trouble by graph.trouble.collectAsStateWithLifecycle()
    val granted by Permissions.state.collectAsStateWithLifecycle()
    val prepared by MirrorService.prepared.collectAsStateWithLifecycle()
    val asking by MirrorService.unanswered.collectAsStateWithLifecycle()
    // Con el idioma, que puede cambiar con esta pantalla delante, cambia lo que dice.
    val brand = remember(LocalConfiguration.current.locales) { Brand.of(context) }
    val stopped by graph.closures.due.collectAsStateWithLifecycle()
    // Solo se cuenta si algún PC lo busca y hay algo que hacer.
    val closed = stopped && allowed.isNotEmpty() && brand.stay != null
    // Aceptada a mano, la captura vale hasta que se reinicie el celular: hasta entonces no falta nada.
    val permissions = granted.copy(
        capture = granted.capture || prepared, lasting = granted.capture || !prepared, stay = !closed, alertsWanted = settings.alerts && allowed.isNotEmpty(),
    )
    val relevant = Permissions.relevant(permissions, brand)
    val places = rememberSaveable(saver = PLACES) { mutableListOf(Place.ROOT).toMutableStateList() }
    val scene = remember { mutableStateOf(IntSize.Zero) }
    var wish by rememberSaveable { mutableStateOf<Wish?>(null) }
    // El permiso por el que se va a Permisos, o el que se está dando allí.
    var focus by rememberSaveable { mutableStateOf<Permission?>(null) }
    val canScan = remember { context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) }

    // Recién unido, la primera sigue siendo la de unir hasta que se haya visto.
    val joinFirst = graph.helper == null && !graph.television && (pc == null || pairing is Pairing.Joined)
    val first by rememberUpdatedState(if (joinFirst) Place.JOIN else Place.ROOT)
    fun path() = listOf(first) + places.drop(1)

    fun go(place: Place) {
        repository.forgetFailure()
        val path = path()
        when (place) {
            path.last() -> Unit
            path.first() -> places.removeRange(1, places.size)
            else -> places += place
        }
    }
    fun back() {
        repository.forgetFailure()
        if (places.size > 1) places.removeAt(places.lastIndex)
    }
    fun permit(first: Permission? = null) {
        focus = first
        go(Place.PERMISSIONS)
    }

    /** Las notificaciones solo van a los PC que pueden ver este celular. La primera vez se explica qué pasa con ellas. */
    fun turnOnAlerts() {
        val open = graph.allowed.value.isNotEmpty()
        when {
            !graph.alertsTold -> wish = Wish.ALERTS
            !open && pc != null -> wish = Wish.ALERTS_ACCESS
            open -> {
                graph.updateSettings { it.copy(alerts = true) }
                if (!Permissions.refresh(context).alerts) permit(Permission.ALERTS)
            }
        }
    }

    // Android tarda en poner en marcha la accesibilidad de un proceso nuevo: no se avisa antes de tiempo.
    val cannotControl by produceState(false, allowed.isEmpty(), permissions.accessibility, permissions.shielded) {
        value = false
        // Con la Protección avanzada no se puede, y lo decidió la persona: se explica en Permisos, sin insistir aquí.
        if (allowed.isNotEmpty() && !permissions.accessibility && !permissions.shielded) {
            if (Permissions.accessibilityRequested(context)) delay(ACCESSIBILITY_MS)
            value = true
        }
    }
    LaunchedEffect(owner) { owner.repeatOnLifecycle(Lifecycle.State.STARTED) { repository.watch() } }
    // Aquí y no en cada pantalla: al pasar de una a otra no debe olvidar los PC que ya encontró.
    val looking = path().last().let { it == Place.JOIN || it == Place.SCAN }
    LaunchedEffect(owner, looking) {
        if (looking) owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            try {
                // Mirar las redes lleva unos milisegundos, y mientras se busca hay figuras moviéndose.
                withContext(Dispatchers.Default) { repository.seek() }
            } finally {
                // Al irse a otra app, por qué falló ya se leyó. Si falla mientras tanto, se contará al volver.
                if (activity?.isChangingConfigurations != true) repository.forgetFailure()
            }
        }
    }
    // Sin red no hay más que decir, y cuando la haya se empieza de nuevo.
    LaunchedEffect(nearby?.network, pairing) { if (nearby?.network == false) repository.forgetFailure() }
    val update by graph.updater.state.collectAsStateWithLifecycle()
    LifecycleResumeEffect(Unit) {
        Permissions.refresh(context)
        graph.updater.resumed()
        onPauseOrDispose {}
    }
    // Una sola vez, aunque el celular gire con ella delante: si la cierra sin contestar, el aviso tiene un botón para abrirla.
    var asked by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(update) {
        val question = update as? Update.Confirm
        if (question != null && !asked) activity?.ask(question)
        asked = question != null
    }
    val updating = remember(graph) {
        UpdateActions(
            start = graph.updater::start,
            cancel = graph.updater::cancel,
            later = graph.updater::later,
            permit = {
                graph.updater.permitting()
                activity?.open(AppInstaller.permission(context))
            },
            confirm = { (graph.updater.state.value as? Update.Confirm)?.let { activity?.ask(it) } },
        )
    }
    FollowUnion(pairing, path(), places, repository::pairingSeen)
    BackAndForth(path(), ::back) { place ->
        val leaving = place != path().last()
        when (place) {
            Place.ROOT -> {
                val view = pc
                val role = graph.helper
                when {
                    role != null -> {
                        val need by role.need.collectAsStateWithLifecycle()
                        var risk by remember { mutableStateOf<HelperRisk?>(null) }
                        LifecycleResumeEffect(permissions.battery) {
                            risk = context.helperRisk(permissions.battery)
                            onPauseOrDispose {}
                        }
                        HelperScreen(
                            view, need, if (trouble == PeerBook.Trouble.UNSAVED) HelperRisk.UNSAVED else risk, graph.television, canScan,
                            HelperActions(
                                scan = {
                                    // Debajo queda la que cuenta cómo va la unión.
                                    go(Place.JOIN)
                                    places += Place.SCAN
                                },
                                wake = repository::wake,
                                fix = { activity?.fix(it) },
                                leave = { graph.changeRole(helper = false) { context.reopen() } },
                            ),
                            now = Now::current,
                        )
                    }
                    graph.television -> FormerHelperScreen(onReturn = { graph.changeRole(helper = true) { context.reopen() } })
                    // Mientras se va, tras olvidar el último PC, no queda nada que enseñar.
                    view != null -> HomeScreen(
                        view,
                        remember(graph) {
                            HomeActions(
                                enter = {
                                    repository.pc.value?.let { activity?.enter(it.peer.id) }
                                    graph.enterOffer.entered()
                                },
                                wake = repository::wake,
                                atHome = repository::atHome,
                                retry = repository::retry,
                                connectPhone = { activity?.open(Settings.Panel.ACTION_INTERNET_CONNECTIVITY) },
                                power = repository::power,
                                cancelPower = repository::cancelPower,
                                disconnect = {
                                    // Si el PC está mirando, antes de cortar se le cuenta por qué.
                                    if (repository.pc.value?.watching == true) MirrorService.cut(context) else repository.disconnect()
                                },
                                settings = { go(Place.SETTINGS) },
                                permissions = { permit() },
                                answerOffer = graph.enterOffer::answer,
                                answerControl = { yes -> if (yes) wish = Wish.CONTROL else graph.controlOffer.answered() },
                                join = { go(Place.JOIN) },
                            )
                        },
                        lanOnly = settings.lanOnly, unsaved = trouble == PeerBook.Trouble.UNSAVED,
                        cannotControl = cannotControl, cannotShow = allowed.isNotEmpty() && !permissions.windows, closed = closed,
                        newVersion = update?.takeIf { it != Update.Offered(later = true) }?.let { now -> { UpdateNotice(now, updating, it, brand.update) } },
                        offerControl = graph.controlOffer.due.collectAsStateWithLifecycle().value == view.peer.id,
                        offerEnter = offerEnter(graph.enterOffer), now = Now::current,
                    )
                }
            }
            Place.JOIN -> JoinScreen(
                asLeft(pairing, leaving), asLeft(nearby, leaving),
                JoinActions(
                    join = repository::join,
                    scan = { go(Place.SCAN) },
                    cable = { go(Place.CABLE) },
                    connect = { activity?.open(Settings.Panel.ACTION_WIFI) },
                    cancel = repository::cancelPairing,
                ),
                // Se decide al llegar: recién unido pasa a ser la primera, y la cabecera no debe cambiar mientras se va.
                onBack = if (remember { path().first() != Place.JOIN }) ::back else null,
                canScan = canScan, lost = trouble == PeerBook.Trouble.LOST, arrival = transition, scene = scene,
            )
            Place.SCAN -> ScanScreen(
                asLeft(nearby, leaving),
                ScanActions(
                    invite = repository::pair,
                    join = repository::join,
                    choose = ::back,
                    cable = { places[places.lastIndex] = Place.CABLE },
                    back = ::back,
                ),
                transition, scene,
            )
            Place.CABLE -> CableScreen(
                ::back, if (canScan) ({ places[places.lastIndex] = Place.SCAN }) else null,
                guide = brand.debugging, onSettings = { activity?.let(Permissions::openDebugging) },
            )
            Place.SETTINGS -> {
                val quick = rememberQuickSpots()
                val language = rememberChosenLanguage()
                val alerts = graph.alerts?.view?.collectAsStateWithLifecycle()?.value
                val licenses = remember { Licenses.exist(context) }
                var reported by rememberSaveable { mutableStateOf<Boolean?>(null) }
                val saving = rememberCoroutineScope()
                val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { place ->
                    if (place != null) saving.launch {
                        val report = Report(context, repository.pc.value, graph.peers.value, graph.settings.value.deviceName)
                        reported = withContext(Dispatchers.IO) { report.saveTo(place) }
                    }
                }
                SettingsScreen(
                    settings, peers, allowed, pc?.peer?.id, pc?.helpers.orEmpty(), remember { phoneName(context) },
                    missing = missingHere(permissions, relevant) { Permissions.canFixHere(permissions, it) }.size,
                    version = BuildConfig.VERSION_NAME, lasting = permissions.lasting,
                    alerts = alerts?.takeIf { pc != null }, alertsAllowed = permissions.alerts, tile = quick.tile, widget = quick.widget,
                    newVersion = update?.let { now -> { UpdateNotice(now, updating, advice = brand.update, inSettings = true) } }, reported = reported,
                    language = language.now,
                    actions = remember(graph, quick, language) {
                        SettingsActions(
                            back = ::back,
                            update = graph::updateSettings,
                            allow = graph::allow,
                            placeTile = quick::placeTile,
                            placeWidget = quick::placeWidget,
                            permissions = { permit() },
                            alerts = { on -> if (on) turnOnAlerts() else graph.updateSettings { it.copy(alerts = false) } },
                            alertsPermission = { permit(Permission.ALERTS) },
                            alertApps = { go(Place.ALERT_APPS) },
                            pair = { go(Place.JOIN) },
                            select = repository::select,
                            forget = repository::forget,
                            becomeHelper = if (Features.HELPERS) ({ graph.changeRole(helper = true) { context.reopen() } }) else null,
                            saveReport = {
                                try {
                                    save.launch(Report.fileName(context, LocalDateTime.now()))
                                } catch (_: ActivityNotFoundException) {
                                    reported = false
                                }
                            },
                            licenses = if (licenses) ({ go(Place.LICENSES) }) else null,
                            speak = language::choose,
                        )
                    },
                )
            }
            Place.PERMISSIONS -> PermissionsPlace(permissions, brand, graph.closures, ::back, focus, { focus = it }, ::turnOnAlerts)
            Place.ALERT_APPS -> graph.alerts?.let { alerts ->
                val shown by alerts.view.collectAsStateWithLifecycle()
                AlertAppsScreen(
                    shown.apps, shown.muted, { app, yes -> graph.updateSettings { it.copy(mutedApps = if (yes) it.mutedApps - app else it.mutedApps + app) } }, ::back,
                )
            }
            Place.LICENSES -> {
                val text by produceState(emptyList<String>()) { value = withContext(Dispatchers.IO) { Licenses.read(context) } }
                LicensesScreen(text, ::back)
            }
        }
    }
    val asker = peers.find { it.id in asking && it.via == null }
    val chosen = pc?.peer
    if (asker != null) key(asker.id) { AskAccess(asker.name, { graph.allow(asker.id, true) }, { MirrorService.refuse(context, asker.id) }) }
    else when (wish.takeIf { chosen != null }) {
        null -> Unit
        // Unirse no da permiso, y quererlo tampoco: se da aquí, con las mismas palabras que cuando lo pide el PC.
        Wish.CONTROL -> AskAccess(
            chosen!!.name,
            onAllow = {
                wish = null
                graph.allow(chosen.id, true)
                if (missingHere(permissions, relevant) { Permissions.canFixHere(permissions, it) }.isNotEmpty()) permit()
            },
            onRefuse = {
                wish = null
                graph.controlOffer.answered()
            },
        )
        Wish.ALERTS -> ExplainAlerts { yes ->
            wish = null
            if (yes) {
                graph.alertsTold = true
                turnOnAlerts()
            }
        }
        Wish.ALERTS_ACCESS -> key(Wish.ALERTS_ACCESS) {
            AskAccess(
                chosen!!.name,
                onAllow = {
                    wish = null
                    graph.allow(chosen.id, true)
                    turnOnAlerts()
                },
                onRefuse = { wish = null },
            )
        }
    }

    // En el inicio, y si algún PC puede ver este celular: a los demás no les sirve. A quien ya se lo negó a Android, tampoco.
    val unheard by graph.soundOffer.due.collectAsStateWithLifecycle()
    val atHome = path().last() == Place.ROOT && pc != null && graph.helper == null && !entering
    OfferSound(
        unheard && !permissions.sound && allowed.isNotEmpty() && atHome && asker == null && wish == null && update !is Update.Confirm &&
            !Permissions.soundAsked(context),
    ) { yes ->
        graph.soundOffer.answered()
        if (yes) activity?.let { Permissions.fix(it, Permission.SOUND) }
    }
}

/** Lo que hay que saber antes de que Android pregunte si Slipcast puede «grabar audio». Sale con la app delante y ya quieta. */
@Composable
internal fun OfferSound(due: Boolean, onAnswer: (Boolean) -> Unit) {
    val owner = LocalLifecycleOwner.current
    // Otra pregunta encima, sea de Slipcast o de Android, le quita el foco a esta ventana.
    val focused = LocalWindowInfo.current.isWindowFocused
    var shown by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(owner, due, focused) {
        if (!due) shown = false
        else if (!shown && focused) owner.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            delay(SETTLED_MS)
            shown = true
        }
    }
    if (!due || !shown) return
    val deliberate = rememberDeliberate()
    Dialogo(
        stringResource(R.string.oferta_sonido), stringResource(R.string.oferta_sonido_detalle), stringResource(R.string.oferta_sonido_si),
        alAceptar = deliberate { onAnswer(true) }, alCerrar = deliberate { onAnswer(false) }, color = Mirror.colores.celular,
        icono = R.drawable.arcilla_sonido, negar = stringResource(R.string.nueva_ahora_no),
    )
}

/** El PC que quiere ver este celular, si tiene que decidirlo el usuario: la misma pregunta que en el aviso. */
@Composable
private fun AskAccess(name: String, onAllow: () -> Unit, onRefuse: () -> Unit) {
    val deliberate = rememberDeliberate()
    Dialogo(
        stringResource(R.string.permiso_pc_ver, name), stringResource(R.string.permiso_pc_ver_detalle), stringResource(R.string.permiso_pc_si),
        alAceptar = deliberate(onAllow), alCerrar = deliberate(onRefuse), color = Mirror.colores.celular, icono = R.drawable.arcilla_permisos,
        negar = stringResource(R.string.permiso_pc_no),
    )
}

/** Lo que hay que saber antes de que lo que dicen las notificaciones salga de este celular. */
@Composable
internal fun ExplainAlerts(onAnswer: (Boolean) -> Unit) {
    val deliberate = rememberDeliberate()
    Dialogo(
        stringResource(R.string.notificaciones_pregunta), stringResource(R.string.notificaciones_aviso), stringResource(R.string.oferta_sonido_si),
        alAceptar = deliberate { onAnswer(true) }, alCerrar = deliberate { onAnswer(false) }, color = Mirror.colores.celular,
        icono = R.drawable.arcilla_campana, negar = stringResource(R.string.nueva_ahora_no),
    )
}

/** Un diálogo puede salir justo bajo el dedo de quien iba a tocar otra cosa: un toque tan rápido no contesta nada. */
@Composable
private fun rememberDeliberate(): (() -> Unit) -> () -> Unit {
    var read by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(REFLEX_MS)
        read = true
    }
    return { answer -> { if (read) answer() } }
}

/** Si ofrecer «Entrar al abrir». Toca al pulsar «Entrar», y se enseña al volver: mientras se entra nada debe moverse. */
@Composable
private fun offerEnter(offer: EnterOffer): Boolean {
    val due by offer.due.collectAsStateWithLifecycle()
    var back by remember { mutableStateOf(false) }
    LifecycleResumeEffect(offer) {
        back = offer.due.value
        onPauseOrDispose {}
    }
    return due && back
}

/** Lo que falló en otro intento ya no viene al caso. */
private fun Repository.forgetFailure() {
    if (pairing.value is Pairing.Failed || pairing.value == Pairing.NoNetwork) pairingSeen()
}

/** Una pantalla que ya se va sigue como estaba: lo que cambie entonces es cosa de la que llega. */
@Composable
internal fun <T> asLeft(now: T, leaving: Boolean): T {
    val last = remember { mutableListOf(now) }
    if (!leaving) last[0] = now
    return last[0]
}

/**
 * Una unión se ve siempre en su pantalla, venga de la cámara, de la lista o del PC por el cable. También por qué
 * no pudo ser: hay códigos que fallan antes de que dé tiempo a ver que empezó. Al terminar bien se deja ver un
 * momento, y se acaba en el inicio.
 */
@Composable
internal fun FollowUnion(pairing: Pairing, path: List<Place>, places: SnapshotStateList<Place>, onSeen: () -> Unit) {
    val telling = pairing.ongoing || pairing is Pairing.Joined || pairing is Pairing.Failed
    LaunchedEffect(telling) {
        if (!telling || path.last() == Place.JOIN) return@LaunchedEffect
        val behind = path.lastIndexOf(Place.JOIN)
        if (behind < 0) places += Place.JOIN else places.removeRange(behind + 1, places.size)
    }
    LaunchedEffect(pairing) {
        if (pairing !is Pairing.Joined) return@LaunchedEffect
        delay(JOINED_MS)
        places.removeRange(1, places.size)
        onSeen()
    }
}

/**
 * Cambia de pantalla y sigue el dedo en el gesto de Atrás, en los Android que lo permiten. La pared no se
 * mueve, y la pantalla que llega se puede tocar desde el primer cuadro.
 */
@Composable
internal fun BackAndForth(path: List<Place>, onBack: () -> Unit, content: @Composable AnimatedContentScope.(Place) -> Unit) {
    val current = path.last()
    val scope = rememberCoroutineScope()
    val keeper = rememberSaveableStateHolder()
    val state = remember { SeekableTransitionState(current) }
    LaunchedEffect(current) { state.animateTo(current) }
    PredictiveBackHandler(enabled = path.size > 1) { progress ->
        try {
            progress.collect { state.seekTo(it.progress, path[path.lastIndex - 1]) }
            onBack()
        } catch (cancelled: CancellationException) {
            scope.launch { state.animateTo(current) }
            throw cancelled
        }
    }
    rememberTransition(state, "pantalla").AnimatedContent(
        transitionSpec = {
            val whole = Tokens.Movimiento.APARECER_MS
            when (initialState to targetState) {
                // Es la misma escena, en el mismo sitio. Lo que sigue a la vista no debe clarear a mitad del cambio: lo viejo
                // espera a que lo nuevo lo tape.
                Place.JOIN to Place.ROOT, Place.ROOT to Place.JOIN -> fadeIn(tween(whole / 2)) togetherWith fadeOut(tween(whole / 4, whole / 4))
                // El celular de la escena se acerca hasta ser el visor, y al volver se aleja: se mueve él, no la pantalla.
                // La escena no asoma hasta que el visor casi llegó a su sitio, o se verían dos celulares.
                Place.JOIN to Place.SCAN -> fadeIn(tween(whole / 4)) togetherWith fadeOut(tween(whole / 2))
                Place.SCAN to Place.JOIN -> fadeIn(tween(whole / 4, FLIGHT_MS * 3 / 5)) togetherWith fadeOut(tween(whole / 5, FLIGHT_MS - whole / 5))
                else -> {
                    val side = if (targetState == path.first() || targetState < initialState) -1 else 1
                    // Las dos van sobre la misma pared: primero se despeja una y luego se lee la otra.
                    (fadeIn(tween(whole * 3 / 4, whole / 4)) + slideInHorizontally(tween(whole, easing = SETTLE)) { side * it / 12 }) togetherWith
                        (fadeOut(tween(whole / 2)) + slideOutHorizontally(tween(whole, easing = SETTLE)) { -side * it / 12 })
                }
            }
        },
    ) { place -> keeper.SaveableStateProvider(place) { content(place) } }
}

/** La curva «aparecer» de design/tokens.json: llega deprisa y se posa. */
private val SETTLE = CubicBezierEasing(0.2f, 0.9f, 0.3f, 1f)

private const val JOINED_MS = 1500L
private const val ACCESSIBILITY_MS = 6000L
private const val REFLEX_MS = 500L

/** Lo que tarda en asentarse el inicio, al abrir la app o al volver a él. */
private const val SETTLED_MS = 800L

private val PLACES = listSaver<SnapshotStateList<Place>, String>(
    save = { list -> list.map { it.name } },
    // Tras actualizar la app, Android puede devolver lo que guardó la versión anterior, con otras pantallas.
    restore = { list -> (listOf(Place.ROOT) + list.drop(1).mapNotNull { name -> Place.entries.find { it.name == name } }).toMutableStateList() },
)

/** Sin animación del sistema: la sesión empieza con esta misma escena, en el mismo sitio. */
private fun Activity.enter(peer: String) = startActivity(
    Intent(this, SessionActivity::class.java).putExtra(SessionActivity.EXTRA_PEER, peer),
    ActivityOptions.makeCustomAnimation(this, 0, 0).toBundle(),
)

private fun Activity.open(place: String, about: Uri? = null) = open(Intent(place, about))

private fun Activity.open(place: Intent) = try {
    startActivity(place)
} catch (_: ActivityNotFoundException) {
    startActivity(Intent(Settings.ACTION_SETTINGS))
}

/** Lo que Android quiere preguntar antes de instalar. Puede haber caducado: entonces no hay nada que enseñar. */
private fun Activity.ask(question: Update.Confirm) {
    runCatching { startActivity(question.ask) }.onFailure { Log.w(LOG_TAG, "Android ya no pregunta por la versión nueva", it) }
}

/** Lo más grave primero. */
private fun Context.helperRisk(battery: Boolean): HelperRisk? {
    val power = getSystemService(PowerManager::class.java)
    val exempt = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && power.isExemptFromLowPowerStandby
    return when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && power.isLowPowerStandbyEnabled && !exempt -> HelperRisk.STANDBY
        !battery -> HelperRisk.BATTERY
        getSystemService(KeyguardManager::class.java).isDeviceSecure -> HelperRisk.LOCKED
        !packageManager.isAutoRevokeWhitelisted -> HelperRisk.UNUSED
        else -> null
    }
}

private fun Activity.fix(risk: HelperRisk) = when (risk) {
    HelperRisk.UNSAVED -> Unit
    HelperRisk.BATTERY -> Permissions.fix(this, Permission.BATTERY)
    HelperRisk.LOCKED -> open(Settings.ACTION_SECURITY_SETTINGS)
    HelperRisk.STANDBY -> open(Settings.ACTION_SETTINGS)
    HelperRisk.UNUSED -> open(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null))
}

/** Cierra la app del todo y la vuelve a abrir. */
private fun Context.reopen() {
    startActivity(Intent.makeRestartActivityTask(ComponentName(this, MainActivity::class.java)))
    Runtime.getRuntime().exit(0)
}
