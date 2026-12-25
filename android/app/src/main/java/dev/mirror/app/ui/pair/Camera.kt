package dev.mirror.app.ui.pair

import android.util.Size
import androidx.camera.core.CameraSelector
import androidx.camera.core.CameraState
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.lifecycle.awaitInstance
import androidx.camera.view.PreviewView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Observer
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.concurrent.Executors
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.awaitCancellation

/** La cámara trasera, leyendo códigos. [onText] se llama desde otro hilo y varias veces por código. */
@Composable
internal fun QrCamera(onText: (String) -> Unit, onFailure: () -> Unit, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val text by rememberUpdatedState(onText)
    val failure by rememberUpdatedState(onFailure)
    val view = remember {
        PreviewView(context).apply {
            // Con la otra, la imagen no respeta las esquinas redondas ni las transiciones.
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
            scaleType = PreviewView.ScaleType.FILL_CENTER
        }
    }
    LaunchedEffect(owner) {
        val reading = Executors.newSingleThreadExecutor()
        try {
            val provider = ProcessCameraProvider.awaitInstance(context)
            val preview = Preview.Builder().build().apply { setSurfaceProvider(view.surfaceProvider) }
            val analysis = ImageAnalysis.Builder().setResolutionSelector(ENOUGH_DETAIL).build()
            analysis.setAnalyzer(reading, QrAnalyzer { text(it) })
            // Un equipo sin cámara trasera puede tener solo la de delante.
            val back = provider.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA)
            val selector = if (back) CameraSelector.DEFAULT_BACK_CAMERA else CameraSelector.DEFAULT_FRONT_CAMERA
            val state = provider.bindToLifecycle(owner, selector, preview, analysis).cameraInfo.cameraState
            val watcher = Observer<CameraState> { if (it.error?.type == CameraState.ErrorType.CRITICAL) failure() }
            try {
                state.observe(owner, watcher)
                awaitCancellation()
            } finally {
                state.removeObserver(watcher)
                provider.unbind(preview, analysis)
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            failure()
        } finally {
            reading.shutdown()
        }
    }
    AndroidView({ view }, modifier)
}

/**
 * Con este detalle el código se lee desde un metro, también con la ventana del PC al mínimo, y leer cada cuadro sigue
 * llevando pocas centésimas. Con más, tardaría más de lo que gana.
 */
private val ENOUGH_DETAIL = ResolutionSelector.Builder()
    .setResolutionStrategy(ResolutionStrategy(Size(1920, 1080), ResolutionStrategy.FALLBACK_RULE_CLOSEST_LOWER_THEN_HIGHER))
    .build()

private class QrAnalyzer(private val onText: (String) -> Unit) : ImageAnalysis.Analyzer {
    private var light = ByteArray(0)
    private var inverted = false

    override fun analyze(image: ImageProxy) = image.use {
        val plane = image.planes[0]
        val size = plane.buffer.remaining()
        if (light.size != size) light = ByteArray(size)
        plane.buffer.get(light)
        val text = readQr(light, plane.rowStride, image.width, image.height, inverted)
        // Se alternan los dos aspectos: probar ambos en cada cuadro duplicaría la espera.
        if (text != null) onText(text) else inverted = !inverted
    }
}
