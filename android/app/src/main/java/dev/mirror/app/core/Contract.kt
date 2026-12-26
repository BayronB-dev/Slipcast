@file:OptIn(ExperimentalSerializationApi::class)

package dev.mirror.app.core

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNamingStrategy
import kotlinx.serialization.json.JsonObject

// Contrato JSON con el núcleo. La otra mitad está en crates/mirror-android/src/contract.rs.
// Ambas leen los mismos ejemplos (src/test/resources/contrato.json) en sus pruebas.

/** Los identificadores de equipo son textos de 26 letras; las MAC, listas de 6 números. */
typealias Mac = List<Int>

/**
 * Con qué etiqueta anota esta app en el registro de Android. El núcleo usa la misma, y el informe recoge solo lo que la
 * lleva.
 */
internal const val LOG_TAG = "Slipcast"

val MirrorJson = Json {
    classDiscriminator = "t"
    namingStrategy = JsonNamingStrategy.SnakeCase
    ignoreUnknownKeys = true
    encodeDefaults = true
    explicitNulls = false
}

@Serializable
data class CoreConfig(
    val name: String,
    val appVersion: String,
    val kind: DeviceKind,
    val port: Int,
    val lanOnly: Boolean = false,
)

// --- De la app al núcleo ---

@Serializable
sealed interface CoreCommand {
    /**
     * Buscar los PC cercanos con la pantalla de unir abierta. Contesta [CoreEvent.Near]. Enciende la radio
     * cada segundo: solo mientras se mira la lista.
     */
    @Serializable @SerialName("seek")
    data class Seek(val on: Boolean) : CoreCommand

    /** Unirse a uno de [CoreEvent.Near]. Contesta [CoreEvent.JoinDigits]. Cada intento sustituye al anterior. */
    @Serializable @SerialName("join_near")
    data class JoinNear(val addr: String) : CoreCommand

    /** Lo mismo con un código. [cable]: llegó por el receptor que Android reserva a adb. */
    @Serializable @SerialName("accept_invite")
    data class AcceptInvite(val text: String, val cable: Boolean) : CoreCommand

    @Serializable @SerialName("cancel_join")
    data object CancelJoin : CoreCommand

    @Serializable @SerialName("forget")
    data class Forget(val peer: String) : CoreCommand

    /** También sirve para cambiar lo que se quiere ver con la sesión ya abierta. */
    @Serializable @SerialName("connect")
    data class Connect(val peer: String, val want: SessionWant, val view: ViewRequest? = null) : CoreCommand

    @Serializable @SerialName("disconnect")
    data class Disconnect(val peer: String) : CoreCommand

    /** Pregunta si responde ahora mismo. Contesta [CoreEvent.Presence]. */
    @Serializable @SerialName("probe")
    data class Probe(val peer: String) : CoreCommand

    @Serializable @SerialName("network_changed")
    data object NetworkChanged : CoreCommand

    /** El celular despertó, o alguien encendió la pantalla: ver si la nube sigue ahí, sin abrir otra conexión. */
    @Serializable @SerialName("awoke")
    data object Awoke : CoreCommand

    @Serializable @SerialName("set_state")
    data class SetState(val state: HostState) : CoreCommand

    @Serializable @SerialName("set_lan_only")
    data class SetLanOnly(val value: Boolean) : CoreCommand

    /** Funciona sin sesión abierta. Contesta [CoreEvent.PowerDone]. */
    @Serializable @SerialName("power")
    data class Power(val peer: String, val action: PowerAction, val force: Boolean = false) : CoreCommand

    /** Lo mismo. Contesta [PowerResult.CANCELLED], o [PowerResult.FAILED] si ya se está apagando. */
    @Serializable @SerialName("cancel_power")
    data class CancelPower(val peer: String) : CoreCommand

    /** Pide a un ayudante que encienda el PC que lo presentó ([Peer.via]). Contesta [CoreEvent.WakeResult]. */
    @Serializable @SerialName("wake")
    data class Wake(val peer: String, val target: String, val macs: List<Mac>) : CoreCommand

    @Serializable @SerialName("wake_ack")
    data class WakeAck(val peer: String, val request: String, val sent: Boolean) : CoreCommand

    @Serializable @SerialName("farewell")
    data class Farewell(val reason: FarewellReason) : CoreCommand

    /**
     * Enseñar en el PC una notificación de este celular. Funciona sin sesión abierta. Con la misma [key] sustituye a la
     * anterior. Contesta [CoreEvent.AlertEnded].
     */
    @Serializable @SerialName("alert")
    data class Alert(
        val peer: String, val key: String, @SerialName("package") val pkg: String, val app: String, val title: String, val text: String,
    ) : CoreCommand

    /** Esa ya no está en el celular. Contesta lo mismo. */
    @Serializable @SerialName("alert_gone")
    data class AlertGone(val peer: String, val key: String) : CoreCommand

    // Con sesión abierta

    @Serializable @SerialName("start_view")
    data class StartView(val peer: String, val view: ViewRequest) : CoreCommand

    @Serializable @SerialName("stop_view")
    data class StopView(val peer: String, val stream: StreamKind) : CoreCommand

    @Serializable @SerialName("stream_ended")
    data class StreamEnded(val peer: String, val stream: StreamKind, val reason: StreamEndReason) : CoreCommand

    @Serializable @SerialName("clipboard")
    data class Clipboard(val peer: String, val text: String) : CoreCommand

    @Serializable @SerialName("type_text")
    data class TypeText(val peer: String, val text: String) : CoreCommand

    @Serializable @SerialName("set_audio")
    data class SetAudio(val peer: String, val enabled: Boolean) : CoreCommand

    /** Ctrl+Alt+Supr. */
    @Serializable @SerialName("secure_attention")
    data class SecureAttention(val peer: String) : CoreCommand

    @Serializable @SerialName("phone_state")
    data class SetPhoneState(val peer: String, val state: PhoneState) : CoreCommand

    /** Para la entrada frecuente usar los métodos directos de [MirrorCore]. */
    @Serializable @SerialName("input")
    data class Input(val peer: String, val events: List<RemoteInput>) : CoreCommand

    @Serializable @SerialName("bitrate_limits")
    data class BitrateLimits(val peer: String, val minBps: Int, val maxBps: Int) : CoreCommand

    @Serializable @SerialName("refuse_file")
    data class RefuseFile(val peer: String, val id: Long) : CoreCommand

    @Serializable @SerialName("cancel_file")
    data class CancelFile(val peer: String, val id: Long) : CoreCommand

    /** Pide al PC la app que lleva, porque es más nueva. Contesta [CoreEvent.AppOffer]. */
    @Serializable @SerialName("want_app")
    data class WantApp(val peer: String) : CoreCommand

    /** Si el sonido de este celular le llega al PC que lo ve. Contesta a [CoreEvent.SetAudio] y avisa de cada cambio. */
    @Serializable @SerialName("phone_sound")
    data class SetPhoneSound(val peer: String, val state: PhoneSound) : CoreCommand

    /** Texto para el portapapeles de ese PC, hasta [MAX_SHARED_TEXT]. Lo demás, igual que en [MirrorCore.sendFile]. */
    @Serializable @SerialName("send_text")
    data class SendText(val peer: String, val id: Long, val text: String) : CoreCommand

    /** Ya no se quiere enviar ese archivo o ese texto. */
    @Serializable @SerialName("cancel_send")
    data class CancelSend(val id: Long) : CoreCommand
}

/** En bytes, lo más largo que admite [CoreCommand.SendText]. Lo que pase de ahí va como archivo. */
internal const val MAX_SHARED_TEXT = 48 * 1024

// --- Del núcleo a la app ---

@Serializable
sealed interface CoreEvent {
    @Serializable @SerialName("listening")
    data class Listening(val port: Int) : CoreEvent

    @Serializable @SerialName("near")
    data class Near(val pcs: List<NearPc>) : CoreEvent

    /**
     * Enseñar estas cifras, que hay que escribir en el PC. Sale otra vez, con las mismas y un intento menos
     * en [left], si se escribieron mal.
     */
    @Serializable @SerialName("join_digits")
    data class JoinDigits(val digits: String, val left: Int) : CoreEvent

    /** Falta aceptar el aviso de Windows. */
    @Serializable @SerialName("join_confirm")
    data object JoinConfirm : CoreEvent

    @Serializable @SerialName("pairing_failed")
    data class PairingFailed(val reason: PairingError) : CoreEvent

    /**
     * [record] se guarda tal cual, cifrado, y se devuelve al crear el núcleo. También llega así el que
     * presenta un PC, con [Peer.via] y sin [newlyPaired]: hay que guardarlo aunque sea nuevo. [byCable]: se
     * acaba de unir con la invitación que él mismo entregó por adb.
     */
    @Serializable @SerialName("peer_updated")
    data class PeerUpdated(val peer: Peer, val record: JsonObject, val newlyPaired: Boolean, val byCable: Boolean) : CoreEvent

    /**
     * Borrar el registro con ese [Peer.id] y ese [Peer.via]: el otro equipo nos olvidó, o el PC que lo
     * presentó ya no lo conoce.
     */
    @Serializable @SerialName("peer_gone")
    data class PeerGone(val peer: String, val via: String? = null) : CoreEvent

    @Serializable @SerialName("connecting")
    data class Connecting(val peer: String, val want: SessionWant) : CoreEvent

    @Serializable @SerialName("connected")
    data class Connected(val peer: String, val path: PathInfo) : CoreEvent

    @Serializable @SerialName("path_changed")
    data class PathChanged(val peer: String, val path: PathInfo) : CoreEvent

    /** Sin datos: se está reconectando. La última imagen debe seguir en pantalla. */
    @Serializable @SerialName("interrupted")
    data class Interrupted(val peer: String) : CoreEvent

    @Serializable @SerialName("disconnected")
    data class Disconnected(val peer: String, val reason: DisconnectReason) : CoreEvent

    @Serializable @SerialName("presence")
    data class Presence(val peer: String, val reachable: Reachability, val state: HostState? = null) : CoreEvent

    /** Está ahí, pero su versión de Slipcast no se entiende con la de este equipo. */
    @Serializable @SerialName("outdated")
    data class OtherVersion(val peer: String, val which: Outdated) : CoreEvent

    /** El otro equipo avisó de por qué dejará de responder. Distingue apagado de sin conexión. */
    @Serializable @SerialName("farewell")
    data class Farewell(val peer: String, val reason: FarewellReason) : CoreEvent

    @Serializable @SerialName("cloud")
    data class Cloud(val online: Boolean, val members: List<CloudMember>) : CoreEvent

    /** El PC pide que este celular se conecte: contestar con [CoreCommand.Connect]. */
    @Serializable @SerialName("call")
    data class Call(val peer: String, val want: SessionWant) : CoreEvent

    @Serializable @SerialName("power_result")
    data class PowerDone(val peer: String, val result: PowerResult) : CoreEvent

    /** Este equipo es ayudante y le piden encender otro: contestar con [CoreCommand.WakeAck]. */
    @Serializable @SerialName("wake_request")
    data class WakeRequest(val peer: String, val request: String, val target: String, val macs: List<Mac>) : CoreEvent

    @Serializable @SerialName("wake_result")
    data class WakeResult(val peer: String, val sent: Boolean) : CoreEvent

    /** El PC recibió la notificación, o su retirada; o, sin [ok], no contestó. */
    @Serializable @SerialName("alert_ended")
    data class AlertEnded(val peer: String, val key: String, val ok: Boolean) : CoreEvent

    // Con sesión abierta

    @Serializable @SerialName("stream_info")
    data class StreamInfoChanged(val peer: String, val info: StreamInfo) : CoreEvent

    /** Ya hay imagen en la superficie. */
    @Serializable @SerialName("first_frame")
    data class FirstFrame(val peer: String) : CoreEvent

    @Serializable @SerialName("video_problem")
    data class VideoProblem(val peer: String, val text: String, val fatal: Boolean) : CoreEvent

    @Serializable @SerialName("stream_ended")
    data class StreamEnded(val peer: String, val stream: StreamKind, val reason: StreamEndReason) : CoreEvent

    /** El PC quiere ver este celular con estas condiciones. */
    @Serializable @SerialName("start_view")
    data class StartView(val peer: String, val view: ViewRequest) : CoreEvent

    @Serializable @SerialName("stop_view")
    data class StopView(val peer: String, val stream: StreamKind) : CoreEvent

    /** El PC que ve este celular quiere oírlo también, o ya no. */
    @Serializable @SerialName("set_audio")
    data class SetAudio(val peer: String, val enabled: Boolean) : CoreEvent

    @Serializable @SerialName("clipboard")
    data class Clipboard(val peer: String, val text: String) : CoreEvent

    @Serializable @SerialName("type_text")
    data class TypeText(val peer: String, val text: String) : CoreEvent

    @Serializable @SerialName("monitors")
    data class Monitors(val peer: String, val monitors: List<MonitorInfo>) : CoreEvent

    @Serializable @SerialName("desktop")
    data class Desktop(val peer: String, val state: DesktopState) : CoreEvent

    @Serializable @SerialName("power_countdown")
    data class PowerCountdown(val peer: String, val action: PowerAction, val seconds: Int) : CoreEvent

    @Serializable @SerialName("cancel_power")
    data class CancelPower(val peer: String) : CoreEvent

    /** Una vez por segundo. */
    @Serializable @SerialName("stats")
    data class Stats(val peer: String, val stats: LinkStats) : CoreEvent

    /** Contestar con [MirrorCore.acceptFile] o [CoreCommand.RefuseFile]. */
    @Serializable @SerialName("file_offer")
    data class FileOffer(val peer: String, val id: Long, val name: String, val size: Long) : CoreEvent

    @Serializable @SerialName("file_progress")
    data class FileProgress(val peer: String, val id: Long, val received: Long, val size: Long) : CoreEvent

    @Serializable @SerialName("file_ended")
    data class FileEnded(val peer: String, val id: Long, val ok: Boolean) : CoreEvent

    /** El codificador de este celular dejó de funcionar. */
    @Serializable @SerialName("capture_failed")
    data class CaptureFailed(val text: String) : CoreEvent

    /** El PC no puede mostrar su pantalla. Detrás llega [StreamEnded]. */
    @Serializable @SerialName("no_picture")
    data class NoPicture(val peer: String, val why: NoPictureReason) : CoreEvent

    /**
     * La app que se pidió con [CoreCommand.WantApp]. Desde aquí es un archivo como los demás: se contesta con
     * [MirrorCore.acceptFile] o [CoreCommand.RefuseFile], y siguen [FileProgress] y [FileEnded].
     */
    @Serializable @SerialName("app_offer")
    data class AppOffer(val peer: String, val id: Long, val version: String, val size: Long) : CoreEvent

    /** El punto de encuentro dice que ese PC olvidó a este celular. No borra nada: solo lo cuenta. */
    @Serializable @SerialName("forgotten")
    data class Forgotten(val peer: String) : CoreEvent

    /**
     * Lo que ese PC confirmó de un archivo que le envía este celular. El primero, con cero, dice que ya le toca; si se
     * corta la conexión, vuelve a empezar.
     */
    @Serializable @SerialName("send_progress")
    data class SendProgress(val peer: String, val id: Long, val sent: Long, val size: Long) : CoreEvent

    /** Cada envío termina una sola vez. */
    @Serializable @SerialName("send_ended")
    data class SendEnded(val peer: String, val id: Long, val how: SendEnd) : CoreEvent
}

/** Entrada remota. Las coordenadas van de 0 a 65535 sobre la imagen transmitida. */
@Serializable
sealed interface RemoteInput {
    @Serializable @SerialName("button")
    data class Button(val button: MouseButton, val down: Boolean, val x: Int, val y: Int) : RemoteInput

    /** En 1/120 de muesca; positivo hacia arriba y hacia la derecha. */
    @Serializable @SerialName("wheel")
    data class Wheel(val dx: Int, val dy: Int) : RemoteInput

    @Serializable @SerialName("key")
    data class Key(val code: Int, val down: Boolean) : RemoteInput

    @Serializable @SerialName("text")
    data class Text(val text: String) : RemoteInput

    @Serializable @SerialName("touch")
    data class Touch(val id: Int, val phase: TouchPhase, val x: Int, val y: Int) : RemoteInput

    @Serializable @SerialName("global")
    data class Global(val action: GlobalAction) : RemoteInput

    /** Suelta todo lo que siga pulsado. */
    @Serializable @SerialName("release_all")
    data object ReleaseAll : RemoteInput
}

// --- Tipos comunes ---

@Serializable
data class Peer(
    val id: String,
    val kind: DeviceKind,
    val name: String,
    val macs: List<Mac> = emptyList(),
    /**
     * El PC que lo presentó; null si lo emparejó el usuario. Un presentado solo sirve para encender ese
     * PC, y el mismo equipo llega una vez por cada PC que lo presenta.
     */
    val via: String? = null,
)

/** Un PC con la pantalla de unir abierta. */
@Serializable data class NearPc(val name: String, val addr: String)

@Serializable data class SessionWant(val viewPc: Boolean = false, val viewPhone: Boolean = false)

@Serializable
data class ViewRequest(
    val stream: StreamKind,
    /** Códecs que sabe decodificar quien mira, por orden de preferencia. */
    val codecs: List<Codec>,
    val maxWidth: Int,
    val maxHeight: Int,
    val maxFps: Int,
    val audio: Boolean,
    val quality: Quality,
    val monitor: Int = 0,
)

@Serializable
data class StreamInfo(
    val stream: StreamKind,
    val codec: Codec,
    val width: Int,
    val height: Int,
    val fps: Int,
    val sourceWidth: Int,
    val sourceHeight: Int,
    val monitor: Int,
)

@Serializable
data class MonitorInfo(
    val index: Int,
    val name: String,
    val width: Int,
    val height: Int,
    val refreshHz: Int,
    val primary: Boolean,
)

/** [secure]: aviso de administrador o inicio de sesión a la vista. */
@Serializable
data class DesktopState(val secure: Boolean = false, val locked: Boolean = false, val userSession: Boolean = true)

@Serializable
data class PhoneState(
    val screenOn: Boolean,
    val locked: Boolean,
    val canControl: Boolean,
    val canCapture: Boolean,
    val canType: Boolean,
    val battery: Int,
    val charging: Boolean,
)

@Serializable
data class HostState(
    val kind: DeviceKind,
    val name: String,
    val appVersion: String,
    val userSession: Boolean,
    val locked: Boolean,
    val busy: Boolean,
    val macs: List<Mac>,
    val wakeReady: Boolean,
    /** En el celular: accesibilidad y captura listas. */
    val remoteReady: Boolean,
    val codecs: List<Codec>,
)

@Serializable data class PathInfo(val kind: PathKind, val remote: String, val localIp: String? = null)

@Serializable
data class CloudMember(
    val id: String,
    val kind: DeviceKind,
    val online: Boolean,
    val lastSeenMs: Long,
    val farewell: FarewellReason? = null,
)

@Serializable
data class LinkStats(
    val rttUs: Int,
    val targetBps: Int,
    val receivedBps: Int,
    val lossPct: Float,
    val fps: Float,
    val decodeUs: Int,
    /** Desde la captura en el PC hasta que se entrega a la pantalla del celular. */
    val totalUs: Int,
)

@Serializable
enum class DeviceKind {
    @SerialName("pc") PC,
    @SerialName("phone") PHONE,
    /** Equipo encendido en casa que envía el paquete de encendido. */
    @SerialName("watcher") WATCHER,
}

@Serializable enum class StreamKind { @SerialName("pc_screen") PC_SCREEN, @SerialName("phone_screen") PHONE_SCREEN }

@Serializable enum class Codec { @SerialName("h264") H264, @SerialName("hevc") HEVC }

@Serializable enum class Quality { @SerialName("auto") AUTO, @SerialName("speed") SPEED, @SerialName("sharp") SHARP }

@Serializable
enum class StreamEndReason {
    @SerialName("requested") REQUESTED,
    @SerialName("stopped_locally") STOPPED_LOCALLY,
    @SerialName("permission_missing") PERMISSION_MISSING,
    @SerialName("failed") FAILED,
}

/** Qué pasa con el sonido de este celular cuando lo pide el PC que lo ve. */
@Serializable
enum class PhoneSound {
    /** Le llega, aunque ahora no suene nada. */
    @SerialName("on") ON,
    /** Dejó de pedirlo: vuelve a sonar aquí. */
    @SerialName("off") OFF,
    /** Falta que la persona lo permita. */
    @SerialName("no_permission") NO_PERMISSION,
    /** Android no lo da. */
    @SerialName("unavailable") UNAVAILABLE,

    /** La app que suena no deja tomar su sonido: mientras tanto se oye aquí. */
    @SerialName("withheld") WITHHELD,
}

/** Cómo terminó algo que se enviaba a un PC. */
@Serializable
enum class SendEnd {
    @SerialName("sent") SENT,
    /** Se canceló en este celular. */
    @SerialName("cancelled") CANCELLED,
    /** Lo detuvo el PC. */
    @SerialName("stopped") STOPPED,
    /** El PC no sabe recibir: lleva una versión anterior a la 0.5.0. */
    @SerialName("refused") REFUSED,
    @SerialName("no_space") NO_SPACE,
    /** Nadie ha iniciado sesión en Windows: no hay carpeta donde dejarlo. */
    @SerialName("nobody_there") NOBODY_THERE,
    /** Windows no dejó escribir en la carpeta. */
    @SerialName("cannot_write") CANNOT_WRITE,
    /** Demasiados a la vez. */
    @SerialName("too_many") TOO_MANY,
    /** El PC dejó de contestar, aunque la conexión sigue. */
    @SerialName("silent") SILENT,
    /** El archivo ya no se puede leer, o cambió mientras se enviaba. */
    @SerialName("unreadable") UNREADABLE,
    /** No hay conexión. */
    @SerialName("gone") GONE,
}

/** Por qué un PC no puede mostrar su pantalla. */
@Serializable
enum class NoPictureReason {
    /** No hay ninguna pantalla encendida. */
    @SerialName("no_screen") NO_SCREEN,
    @SerialName("no_encoder") NO_ENCODER,
    /** A su Windows le falta la pieza que codifica video. */
    @SerialName("missing_component") MISSING_COMPONENT,
    /** Su pantalla es de una tarjeta gráfica que no deja capturarla. */
    @SerialName("other_gpu") OTHER_GPU,
    @SerialName("broken") BROKEN,
}

@Serializable
enum class MouseButton {
    @SerialName("left") LEFT,
    @SerialName("right") RIGHT,
    @SerialName("middle") MIDDLE,
    @SerialName("back") BACK,
    @SerialName("forward") FORWARD,
}

@Serializable
enum class TouchPhase { @SerialName("down") DOWN, @SerialName("up") UP, @SerialName("cancel") CANCEL }

@Serializable
enum class GlobalAction {
    @SerialName("back") BACK,
    @SerialName("home") HOME,
    @SerialName("recents") RECENTS,
    @SerialName("notifications") NOTIFICATIONS,
    @SerialName("quick_settings") QUICK_SETTINGS,
    @SerialName("power_menu") POWER_MENU,
    @SerialName("lock_screen") LOCK_SCREEN,
    @SerialName("wake_screen") WAKE_SCREEN,
    @SerialName("volume_up") VOLUME_UP,
    @SerialName("volume_down") VOLUME_DOWN,
}

@Serializable
enum class PowerAction {
    @SerialName("shutdown") SHUTDOWN,
    @SerialName("restart") RESTART,
    @SerialName("suspend") SUSPEND,
    @SerialName("lock") LOCK,
}

@Serializable
enum class PowerResult {
    @SerialName("scheduled") SCHEDULED,
    @SerialName("done") DONE,
    @SerialName("unsupported") UNSUPPORTED,
    @SerialName("failed") FAILED,
    /** Ya no queda nada programado. */
    @SerialName("cancelled") CANCELLED,
}

@Serializable
enum class FarewellReason {
    @SerialName("shutdown") SHUTDOWN,
    @SerialName("restart") RESTART,
    @SerialName("suspend") SUSPEND,
    @SerialName("service_stop") SERVICE_STOP,
}

@Serializable
enum class PathKind { @SerialName("local") LOCAL, @SerialName("direct") DIRECT, @SerialName("relay") RELAY }

@Serializable
enum class Reachability { @SerialName("local") LOCAL, @SerialName("cloud") CLOUD, @SerialName("none") NONE }

/** De dos equipos cuyas versiones no se entienden, el que lleva la vieja. */
@Serializable
enum class Outdated { @SerialName("this") THIS, @SerialName("other") OTHER }

@Serializable
enum class DisconnectReason {
    /** Lo pidió este equipo. */
    @SerialName("local") LOCAL,
    @SerialName("remote") REMOTE,
    @SerialName("rejected") REJECTED,
    @SerialName("unreachable") UNREACHABLE,
    @SerialName("lost") LOST,
    @SerialName("forgotten") FORGOTTEN,
}

@Serializable
enum class PairingError {
    @SerialName("not_an_invite") NOT_AN_INVITE,
    @SerialName("corrupt") CORRUPT,
    @SerialName("expired") EXPIRED,
    @SerialName("too_many_attempts") TOO_MANY_ATTEMPTS,
    @SerialName("no_answer") NO_ANSWER,
    @SerialName("other_network") OTHER_NETWORK,
    /** En Windows se dijo que no. */
    @SerialName("declined") DECLINED,
    /** Las cifras se escribieron mal las tres veces. */
    @SerialName("wrong_digits") WRONG_DIGITS,
    /** El código es de otra versión de Slipcast. */
    @SerialName("outdated") OUTDATED,
}
