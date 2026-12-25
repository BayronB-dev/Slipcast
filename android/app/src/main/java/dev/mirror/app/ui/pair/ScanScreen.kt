package dev.mirror.app.ui.pair

import android.Manifest.permission.CAMERA
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.animation.EnterExitState
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Transition
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.traversalIndex
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.mirror.app.R
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Nearby
import dev.mirror.app.ui.EDGE
import dev.mirror.app.ui.LocalBeside
import dev.mirror.app.ui.SceneAndFacts
import dev.mirror.app.ui.Screen
import dev.mirror.app.ui.componentes.Accion
import dev.mirror.app.ui.componentes.Aviso
import dev.mirror.app.ui.componentes.BotonPrincipal
import dev.mirror.app.ui.componentes.IconoArcilla
import dev.mirror.app.ui.componentes.anchoDeAviso
import dev.mirror.app.ui.theme.Mirror
import dev.mirror.app.ui.theme.Tokens
import kotlinx.coroutines.delay

/** Qué se puede hacer con la cámara. */
enum class CameraAccess { READY, ASK, BLOCKED, BROKEN }

/** Lo que sale de la cámara. */
class ScanActions(
    val invite: (String) -> Unit = {},
    /** Unirse a un PC que ya se ve en la red. */
    val join: (NearPc) -> Unit = {},
    /** Elegir uno entre los que se ven. */
    val choose: () -> Unit = {},
    val cable: () -> Unit = {},
    val back: () -> Unit = {},
)

/**
 * Lee el código del PC con la cámara. Al leerlo termina su trabajo: cómo va la unión se ve en [JoinScreen].
 * [arrival]: cómo llega y se va esta pantalla. [scene]: lo que mide la escena de la que sale.
 */
@Composable
fun ScanScreen(nearby: Nearby?, actions: ScanActions, arrival: Transition<EnterExitState>, scene: State<IntSize>) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    var access by remember { mutableStateOf(if (context.cameraAllowed()) CameraAccess.READY else CameraAccess.ASK) }
    var asked by rememberSaveable { mutableStateOf(false) }
    var strange by remember { mutableIntStateOf(0) }
    val filter = remember { ScanFilter(SystemClock::elapsedRealtime) }

    val launcher = rememberLauncherForActivityResult(RequestPermission()) { granted ->
        access = when {
            granted -> CameraAccess.READY
            activity?.shouldShowRequestPermissionRationale(CAMERA) == true -> CameraAccess.ASK
            // Android ya no volverá a preguntar: solo queda ir a los ajustes.
            else -> CameraAccess.BLOCKED
        }
    }
    LaunchedEffect(Unit) {
        // Quien llega aquí acaba de pedir escanear: la pregunta de Android ya tiene contexto.
        if (access == CameraAccess.ASK && !asked) {
            asked = true
            launcher.launch(CAMERA)
        }
    }
    LifecycleResumeEffect(Unit) {
        if (access != CameraAccess.READY && context.cameraAllowed()) access = CameraAccess.READY
        onPauseOrDispose {}
    }
    LaunchedEffect(strange) {
        delay(4000)
        strange = 0
    }
    ScanContent(
        access, nearby, strange > 0,
        onAllow = {
            when (access) {
                CameraAccess.BLOCKED -> activity?.openAppSettings()
                CameraAccess.BROKEN -> access = CameraAccess.READY
                else -> launcher.launch(CAMERA)
            }
        },
        actions, arrival = arrival, scene = scene,
    ) { modifier ->
        QrCamera(
            onText = { text ->
                when (filter.read(text)) {
                    ScanFilter.Reading.INVITE -> actions.invite(text)
                    ScanFilter.Reading.STRANGE -> strange++
                    ScanFilter.Reading.REPEATED -> Unit
                }
            },
            onFailure = { access = CameraAccess.BROKEN },
            modifier,
        )
    }
}

/**
 * La cámara repite la misma lectura varias veces por segundo: decide cuáles cuentan. La misma vuelve a contar al
 * cabo de un rato, por si la primera vez faltaba el Wi-Fi.
 */
internal class ScanFilter(private val clock: () -> Long) {
    enum class Reading { INVITE, STRANGE, REPEATED }

    @Volatile private var last: String? = null
    @Volatile private var since = 0L

    fun read(text: String): Reading {
        if (!looksLikeInvite(text)) return Reading.STRANGE
        val now = clock()
        if (text == last && now - since < AGAIN_MS) return Reading.REPEATED
        last = text
        since = now
        return Reading.INVITE
    }

    companion object {
        const val AGAIN_MS = 6000L
    }
}

@Composable
internal fun ScanContent(
    access: CameraAccess,
    nearby: Nearby?,
    strange: Boolean,
    onAllow: () -> Unit,
    actions: ScanActions,
    modifier: Modifier = Modifier,
    arrival: Transition<EnterExitState>? = null,
    scene: State<IntSize> = remember { mutableStateOf(IntSize.Zero) },
    camera: @Composable (Modifier) -> Unit,
) {
    val distance = arrival?.distance()
    val away = { distance?.value ?: 0f }
    val problem = when {
        strange -> R.string.error_no_es_mirror
        // Con el código no bastaría: hay que estar en su misma red.
        nearby?.network == false -> R.string.unir_sin_red
        else -> null
    }
    // Encima y no debajo: si la cámara se moviera, habría que volver a apuntar.
    val note = @Composable { place: Modifier ->
        if (problem != null) Aviso(R.drawable.celular_preocupado, stringResource(problem), place, fondo = Mirror.colores.hoja)
    }
    var roomy by remember { mutableStateOf(true) }
    Screen(null, actions.back, modifier, bar = Modifier.gone(away)) {
        SceneAndFacts(
            // El visor va arriba, pero primero se lee qué hay que hacer.
            Modifier.semantics { isTraversalGroup = true }, smallestScene = 240.dp,
            scene = {
                Box(it) {
                    Viewfinder(Modifier.fillMaxSize(), away, scene::value) { width ->
                        if (access == CameraAccess.READY) {
                            val label = stringResource(R.string.emparejar_camara)
                            camera(Modifier.fillMaxSize().semantics { contentDescription = label })
                        } else {
                            IconoArcilla(R.drawable.arcilla_camara, lado = minOf(width * 0.6f, 128.dp))
                        }
                        val fits = width - (Tokens.Espacio.e3 + Tokens.Espacio.e4) * 2 >= anchoDeAviso()
                        SideEffect { roomy = fits }
                        if (fits) note(Modifier.align(Alignment.BottomCenter).padding(Tokens.Espacio.e3))
                    }
                    // Con letra grande no cabe en su pantalla sin partir las palabras: a todo lo ancho o, tumbado, en la otra mitad.
                    if (!roomy && !LocalBeside.current) note(Modifier.align(Alignment.BottomCenter).padding(horizontal = EDGE).gone(away))
                }
            },
        ) {
            Column(Modifier.gone(away)) {
                if (!roomy && LocalBeside.current) note(Modifier.padding(bottom = Tokens.Espacio.e3))
                Column(Modifier.semantics {
                    isTraversalGroup = true
                    traversalIndex = -1f
                }) {
                    Text(stringResource(R.string.emparejar_titulo), Modifier.semantics { heading() }, Mirror.colores.tinta, style = Mirror.titulo)
                    Text(stringResource(R.string.emparejar_texto), Modifier.padding(top = Tokens.Espacio.e1), Mirror.colores.tintaSuave, style = Mirror.cuerpo)
                }
                if (access != CameraAccess.READY) CameraMissing(access, onAllow)
                Column(Modifier.padding(top = Tokens.Espacio.e3)) { WithoutCamera(access, nearby?.pcs.orEmpty(), actions) }
            }
        }
    }
}

/**
 * Lo que se puede hacer sin leer el código. Mientras se apunta hay un solo renglón, y si aparece un PC en la red es
 * para él: con dos, el visor se encogería justo entonces.
 */
@Composable
private fun WithoutCamera(access: CameraAccess, pcs: List<NearPc>, actions: ScanActions) {
    // Las piezas no llenan su imagen: así su borde queda alineado con el título.
    val lead = Modifier.offset(x = -Tokens.Espacio.e4)
    val only = pcs.singleOrNull()
    if (only != null) Accion(stringResource(R.string.emparejar_sin_codigo, only.name), { actions.join(only) }, lead, pieza = R.drawable.arcilla_wifi)
    else if (pcs.isNotEmpty()) Accion(stringResource(R.string.emparejar_elegir), actions.choose, lead, pieza = R.drawable.arcilla_wifi)
    if (pcs.isEmpty() || access != CameraAccess.READY) Accion(stringResource(R.string.emparejar_cable), actions.cable, lead, pieza = R.drawable.arcilla_cable)
}

/**
 * De 0, la pantalla a la vista, a 1. El visor es el celular visto de cerca: con 1 está en su sitio de la
 * escena, de donde viene y adonde vuelve al leer el código.
 */
@Composable
private fun Transition<EnterExitState>.distance(): State<Float> =
    animateFloat({ tween(FLIGHT_MS, easing = FLIGHT) }, "distancia") { if (it == EnterExitState.Visible) 0f else 1f }

internal const val FLIGHT_MS = 340

/** Hace casi todo el camino en la primera mitad, y se posa. */
private val FLIGHT = CubicBezierEasing(0.3f, 0f, 0f, 1f)

/** Se desvanece en el primer tercio del camino: lo que venga después no se le encima. */
private fun Modifier.gone(away: () -> Float) = graphicsLayer { alpha = (1f - 3f * away()).coerceIn(0f, 1f) }

/** Por qué no se ve nada en el visor y cómo arreglarlo. */
@Composable
private fun CameraMissing(access: CameraAccess, onAllow: () -> Unit) {
    val (text, button) = when (access) {
        CameraAccess.BLOCKED -> R.string.camara_negada to R.string.camara_ajustes
        CameraAccess.BROKEN -> R.string.camara_fallo to R.string.camara_reintentar
        else -> R.string.camara_permiso to R.string.camara_permitir
    }
    Text(
        stringResource(text),
        Modifier.padding(top = Tokens.Espacio.e4).fillMaxWidth().background(Mirror.colores.velada, RoundedCornerShape(Tokens.Radio.fila))
            .padding(horizontal = Tokens.Espacio.e4, vertical = Tokens.Espacio.e3),
        Mirror.colores.tinta, style = Mirror.accion,
    )
    BotonPrincipal(stringResource(button), onAllow, Modifier.fillMaxWidth().padding(top = Tokens.Espacio.e4), Mirror.colores.celular)
}

private fun Context.cameraAllowed() = checkSelfPermission(CAMERA) == PERMISSION_GRANTED

private fun Activity.openAppSettings() =
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
