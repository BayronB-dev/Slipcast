package dev.mirror.app.service

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.annotation.StringRes
import dev.mirror.app.BuildConfig
import dev.mirror.app.R
import dev.mirror.app.control.InputService
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.LOG_TAG
import dev.mirror.app.core.PairingError
import dev.mirror.app.graph
import dev.mirror.app.spoken
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNamingStrategy

/** Lo que se contesta al PC por el cable. */
@Serializable
internal data class CableAnswer(
    val version: String,
    val paired: List<String>,
    val permissions: PermissionsState,
    val ok: Boolean,
    /** Por qué no se pudo, en el idioma de este celular. Lo enseña tal cual un PC anterior a la 0.5.0. */
    val error: String?,
    /** Este equipo es un ayudante, como un televisor. */
    val helper: Boolean = false,
    /** Android 17 no deja que nadie lo maneje: lo decidió la persona, y no le falta nada. */
    val advancedProtection: Boolean = false,
    /** La persona encendió «Notificaciones en el PC»: de paso, el PC le concede leerlas. */
    val wantsAlerts: Boolean = false,
    /** Lo mismo que [error] con un nombre fijo, el de [CableProblem]: con él, el PC lo dice en su propio idioma. */
    val code: String? = null,
) {
    fun toJson(): String = cableFormat.encodeToString(serializer(), this)
}

/** Por qué no se pudo lo que pidió el PC. [code] lo entiende `mirror-cable`, que comprueba que aquí siga igual. */
internal enum class CableProblem(val code: String, @StringRes val text: Int) {
    SLOW("slow", R.string.cable_lento),
    NO_SETTINGS("no_settings", R.string.cable_falta_ajustes),
    NO_ACCESSIBILITY("no_accessibility", R.string.cable_falta_accesibilidad),
    NO_KEYBOARD("no_keyboard", R.string.cable_falta_teclado),
    BAD_INVITE("bad_invite", R.string.cable_codigo_malo),
    EXPIRED("expired", R.string.cable_codigo_vencido),
    NO_ANSWER("no_answer", R.string.cable_sin_respuesta),
    ACCEPT("accept", R.string.cable_falta_aceptar),
    DECLINED("declined", R.string.cable_no_aceptado),
    OUTDATED("outdated", R.string.cable_actualizar),
}

/** Algo se rompió aquí. No tiene frase: el PC dice qué hacer, y a uno anterior le llega el nombre del fallo. */
private const val FAILED = "failed"

/** El PC espera todos los campos, también los nulos y los que valen lo de siempre. */
@OptIn(ExperimentalSerializationApi::class)
private val cableFormat = Json {
    namingStrategy = JsonNamingStrategy.SnakeCase
    encodeDefaults = true
}

/**
 * Lo que pide el PC por el cable, con `am broadcast`. El manifiesto exige el permiso DUMP a quien
 * llama: solo lo tienen adb y el sistema. La respuesta vuelve en los datos del resultado.
 */
class CableReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action
        if (action != STATUS && action != REPAIR && action != PAIR) return
        val app = context.applicationContext
        val invite = intent.getStringExtra("invite")
        // Hay que mirarlo ahora: después de goAsync ya no se sabe.
        val answered = isOrderedBroadcast
        val pending = goAsync()
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate).launch {
            val answer = try {
                withTimeoutOrNull(if (action == PAIR) PAIR_MS else LIMIT_MS) { attend(app, action, invite) }
                    ?: answer(app, CableProblem.SLOW)
            } catch (e: Exception) {
                Log.w(LOG_TAG, "falló una orden por cable", e)
                answer(app, null).copy(ok = false, error = e.javaClass.simpleName, code = FAILED)
            }
            if (answered) pending.setResult(Activity.RESULT_OK, answer.toJson(), null)
            pending.finish()
        }
    }

    private suspend fun attend(app: Context, action: String, invite: String?): CableAnswer {
        MirrorService.start(app)
        return when (action) {
            REPAIR -> repair(app)
            PAIR -> pair(app, invite)
            else -> {
                // Recién abierto el proceso, Android tarda un instante en volver a enlazar la accesibilidad.
                if (app.graph.helper == null && Permissions.accessibilityRequested(app)) {
                    withTimeoutOrNull(2_000) { InputService.current.first { it != null } }
                }
                answer(app, null)
            }
        }
    }

    private suspend fun repair(app: Context): CableAnswer {
        if (app.graph.helper != null) return answer(app, null)
        val now = Permissions.repair(app)
        val error = when {
            !now.secureSettings -> CableProblem.NO_SETTINGS
            !now.accessibility -> CableProblem.NO_ACCESSIBILITY
            !now.ime -> CableProblem.NO_KEYBOARD
            else -> null
        }
        return answer(app, error)
    }

    private suspend fun pair(app: Context, invite: String?): CableAnswer {
        if (invite.isNullOrBlank()) return answer(app, CableProblem.BAD_INVITE)
        val graph = app.graph
        val outcome = coroutineScope {
            // Se escucha antes de pedirlo: la respuesta puede llegar enseguida.
            val heard = async(start = CoroutineStart.UNDISPATCHED) {
                graph.core.events.first {
                    it is CoreEvent.PairingFailed || it is CoreEvent.JoinConfirm || it is CoreEvent.PeerUpdated && it.newlyPaired
                }
            }
            graph.joinByCable(invite)
            heard.await()
        }
        return when (outcome) {
            is CoreEvent.PeerUpdated -> answer(app, null, alsoPaired = outcome.peer.id)
            is CoreEvent.PairingFailed -> answer(app, explain(outcome.reason))
            // Eso puede tardar más de lo que Android deja esperar aquí. Todavía no están unidos, y si el PC ya
            // estaba en la lista no debe creer que sí: él sigue por su lado y pregunta después con ESTADO.
            else -> answer(app, CableProblem.ACCEPT)
        }
    }

    private fun explain(reason: PairingError) = when (reason) {
        PairingError.NOT_AN_INVITE, PairingError.CORRUPT -> CableProblem.BAD_INVITE
        PairingError.EXPIRED, PairingError.TOO_MANY_ATTEMPTS, PairingError.WRONG_DIGITS -> CableProblem.EXPIRED
        PairingError.NO_ANSWER, PairingError.OTHER_NETWORK -> CableProblem.NO_ANSWER
        PairingError.DECLINED -> CableProblem.DECLINED
        PairingError.OUTDATED -> CableProblem.OUTDATED
    }

    /** [alsoPaired]: la lista de equipos puede tardar un instante en incluir al recién llegado. */
    private fun answer(app: Context, problem: CableProblem?, alsoPaired: String? = null): CableAnswer {
        val helper = app.graph.helper != null
        val granted = Permissions.refresh(app)
        return CableAnswer(
            version = BuildConfig.VERSION_NAME,
            // A los que presenta un PC no los emparejó nadie.
            paired = (app.graph.peers.value.filter { it.via == null }.map { it.id } + listOfNotNull(alsoPaired)).distinct(),
            permissions = if (helper) granted.forHelper() else granted,
            ok = problem == null,
            error = problem?.let { app.spoken().getString(it.text) },
            helper = helper,
            advancedProtection = granted.shielded,
            wantsAlerts = app.graph.settings.value.alerts,
            code = problem?.code,
        )
    }

    private companion object {
        const val STATUS = "dev.mirror.ESTADO"
        const val REPAIR = "dev.mirror.REPARAR"
        const val PAIR = "dev.mirror.EMPAREJAR"

        /** El PC espera hasta 30 s, y Android da 60 a quien atiende un aviso en segundo plano. */
        const val LIMIT_MS = 7_000L

        /** El núcleo busca al PC durante 10 s y entonces dice qué falló: eso explica más que un plazo vencido. */
        const val PAIR_MS = 12_000L
    }
}
