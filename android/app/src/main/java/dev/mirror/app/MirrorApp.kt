package dev.mirror.app

import android.app.Application
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import dev.mirror.app.core.Alerts
import dev.mirror.app.core.AppGraph
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.Closures
import dev.mirror.app.core.ControlOffer
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreConfig
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.CoreHost
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.EnterOffer
import dev.mirror.app.core.FileSender
import dev.mirror.app.core.HelperNeed
import dev.mirror.app.core.HelperRole
import dev.mirror.app.core.KeystoreSeal
import dev.mirror.app.core.MirrorCore
import dev.mirror.app.core.Networks
import dev.mirror.app.core.Notes
import dev.mirror.app.core.Now
import dev.mirror.app.core.Peer
import dev.mirror.app.core.PeerBook
import dev.mirror.app.core.QuickAccess
import dev.mirror.app.core.Repository
import dev.mirror.app.core.SecureStore
import dev.mirror.app.core.SoundOffer
import dev.mirror.app.core.Stored
import dev.mirror.app.core.Updater
import dev.mirror.app.core.WakeOnLan
import dev.mirror.app.core.helperNeeds
import dev.mirror.app.quick.QuickWidget
import dev.mirror.app.service.AlertListener
import dev.mirror.app.service.AlertLock
import dev.mirror.app.service.AppInstaller
import dev.mirror.app.service.Brand
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Notices
import dev.mirror.app.service.appOpened
import dev.mirror.app.service.appStarted
import dev.mirror.app.service.phoneName
import dev.mirror.app.share.SendNotices
import dev.mirror.app.share.dropCopies
import java.io.File
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/** Funciones terminadas que no se ofrecen. */
object Features {
    /**
     * Un equipo que se queda en casa y enciende el PC cuando se está fuera. Oculto por decisión del
     * usuario: en su casa no hay ninguno que esté siempre encendido.
     */
    const val HELPERS = false
}

/** Quien guarda las piezas de la app. Las pruebas ponen otras en su lugar. */
interface GraphOwner {
    val graph: AppGraph
}

/** Crea y comparte las piezas de la app. */
class MirrorApp : Application(), GraphOwner {
    private val creation = lazy { Graph(this) }

    /** Crearlo descifra la identidad y carga el núcleo: quien lo pida antes de tiempo, espera. */
    override val graph: Graph by creation
    val graphIfReady: Graph? get() = if (creation.isInitialized()) creation.value else null

    override fun onCreate() {
        super.onCreate()
        Language.review(this)
        thread(name = "mirror-inicio") {
            Language.inherit(this)
            graph
        }
        MirrorService.start(this)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        Language.review(this)
    }
}

val Context.graph: AppGraph get() = (applicationContext as GraphOwner).graph

/** Hay uno por proceso y vive tanto como él. [helpers]: ver [Features.HELPERS]. */
class Graph(private val app: Application, helpers: Boolean = Features.HELPERS) : AppGraph {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val disk = Dispatchers.IO.limitedParallelism(1)

    /** Un televisor solo sirve de ayudante: ni se lleva encima ni tiene con qué manejar el PC. */
    val television = helpers && app.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
    private val saved = Stored(
        File(app.filesDir, "ajustes.json"), AppSettings.serializer(), default = AppSettings(helper = television), scope, disk,
    )
    private val notes = Stored(File(app.filesDir, "notas.json"), Notes.serializer(), Notes(), scope, disk)
    private val book = PeerBook(SecureStore(File(app.filesDir, "identidad"), KeystoreSeal("mirror")), CoreHost::generateSeed, scope, disk)
    private val networks = Networks(app)

    override val settings: StateFlow<AppSettings> = saved.flow
    override val peers: StateFlow<List<Peer>> = book.peers
    override val allowed: StateFlow<Set<String>> = book.allowed
    override val core: MirrorCore

    override val helper: HelperRole?

    /** Hubo que empezar de cero, o lo emparejado no se está guardando. */
    val trouble: StateFlow<PeerBook.Trouble?> = book.trouble
    val repository: Repository
    val enterOffer = EnterOffer(notes, saved, scope)
    val soundOffer = SoundOffer(notes, scope)
    val controlOffer = ControlOffer(notes, allowed, scope)
    override val closures = Closures(notes, scope, System::currentTimeMillis)
    override val updater: Updater
    override val sender: FileSender
    override val alerts: Alerts?

    /** Ya se explicó qué pasa con las notificaciones que van al PC. */
    var alertsTold: Boolean
        get() = notes.value.alertsTold
        set(told) = notes.update { it.copy(alertsTold = told) }

    init {
        // Lo primero que la pide es el hilo que dibuja: que la encuentre leída.
        scope.launch { Brand.of(app) }
        scope.launch { closures.appStarted(app) }
        val config = CoreConfig(
            name = settings.value.deviceName.ifBlank { phoneName(app) },
            appVersion = BuildConfig.VERSION_NAME,
            kind = if (helpers && settings.value.helper) DeviceKind.WATCHER else DeviceKind.PHONE,
            port = PORT,
            lanOnly = settings.value.lanOnly,
        )
        core = CoreHost(config, book.seed, book.records)
        val waker = WakeOnLan(networks::local, Dispatchers.IO)
        repository = Repository(core, peers, book::forget, notes, MirrorService.viewer, waker, networks::neighbors, Now::current, scope)
        updater = Updater(
            core, repository.pc, BuildConfig.VERSION_NAME, notes, AppInstaller(app), File(app.filesDir, Updater.FOLDER), ::receive, scope, disk,
        )
        // Antes de que nadie comparta nada: ahora solo puede haber lo de otra vez.
        dropCopies(app)
        sender = FileSender(core, notes, scope, Dispatchers.Default.limitedParallelism(1), Dispatchers.IO.limitedParallelism(4))
        SendNotices(Notices(app), sender, scope)
        helper = if (config.kind != DeviceKind.WATCHER) null
        else HelperRole(waker, helperNeeds(repository.connection, peers).stateIn(scope, SharingStarted.Eagerly, HelperNeed.CONNECTING))

        alerts = if (helper != null) null
        else Alerts(core, app.packageName, settings, saved::update, allowed, notes, scope, SystemClock::elapsedRealtime, AlertLock(app))

        // Sin saltar de hilo: nadie se suscribe antes, así que no se pierde ningún evento.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            core.events.collect { event ->
                if (event is CoreEvent.PeerUpdated) {
                    book.remember(event.peer, event.record, event.newlyPaired, event.byCable)
                    if (event.newlyPaired) controlOffer.joined(event.peer, event.byCable)
                }
                repository.on(event)
                updater.on(event)
                alerts?.on(event)
                sender.on(event)
            }
        }
        // También sin saltar de hilo: «Despertar», en el icono o en el widget, puede ser lo primero que se pide, y sin
        // saber en qué redes está no haría nada.
        scope.launch(start = CoroutineStart.UNDISPATCHED) { networks.state.collect { repository.network(online = it.active != null, it.local) } }
        scope.launch { combine(repository.glance, Language.now) { glance, _ -> glance }.collect { QuickWidget.show(app, it) } }
        if (alerts != null) scope.launch { alerts.view.map { it.on }.distinctUntilChanged().collect { AlertListener.follow(app, it) } }
        scope.launch {
            var lanOnly = config.lanOnly
            settings.collect { now ->
                if (now.lanOnly != lanOnly) core.send(CoreCommand.SetLanOnly(now.lanOnly))
                lanOnly = now.lanOnly
            }
        }
    }

    /** La persona abrió la app. */
    fun opened() {
        // Ya está viendo la versión nueva.
        app.getSystemService(NotificationManager::class.java).cancel(Notices.UPDATED_ID)
        scope.launch { closures.appOpened(app) }
    }

    private fun receive(peer: String, id: Long, to: File) {
        val how = ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE
        core.acceptFile(peer, id, ParcelFileDescriptor.open(to, how))
    }

    override val quick: QuickAccess get() = repository
    override fun updateSettings(change: (AppSettings) -> AppSettings) = saved.update(change)
    override fun allow(peer: String, yes: Boolean) = book.allow(peer, yes)
    override fun joinByCable(invite: String) = repository.pair(invite, cable = true)
    override fun isWatching(peer: String) = MirrorService.asking.value == peer
    override fun isCarrying(peer: String) = super.isCarrying(peer) || peer in MirrorService.receiving.value

    /**
     * Prepara el cambio de papel, que vale al volver a abrir la app: el núcleo dice qué clase de equipo
     * es al nacer. Un ayudante que deja de serlo se despide del PC, que no le dejaría manejarlo solo
     * porque ahora diga que es un celular: hay que unirlos otra vez. [restart] vuelve a abrirla.
     */
    fun changeRole(helper: Boolean, restart: () -> Unit) {
        scope.launch {
            if (!helper) {
                val pcs = peers.value.filter { it.kind == DeviceKind.PC }
                pcs.forEach { core.send(CoreCommand.Forget(it.id)) }
                // El núcleo repite la despedida durante un segundo.
                if (pcs.isNotEmpty()) delay(GOODBYE_MS)
                pcs.forEach { book.forget(it.id) }
            }
            // Sin la nube, a un ayudante no se le podría pedir nada desde fuera.
            updateSettings { it.copy(helper = helper, lanOnly = it.lanOnly && !helper) }
            saved.saveNow()
            notes.saveNow()
            book.saveNow()
            restart()
        }
    }

    private companion object {
        /** El PC usa el 47820: así los dos pueden probarse en un mismo equipo. */
        const val PORT = 47821
        const val GOODBYE_MS = 1_200L
    }
}
