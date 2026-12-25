package dev.mirror.app

import android.app.ActivityOptions
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.setValue
import androidx.lifecycle.lifecycleScope
import dev.mirror.app.quick.Quick
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Permissions
import dev.mirror.app.ui.MirrorUi
import dev.mirror.app.ui.theme.MirrorTema
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

class MainActivity : ComponentActivity() {
    /** La entrada automática en marcha. */
    private var entering: Job? by mutableStateOf(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // Abierta desde su icono con otra pantalla suya ya debajo (pasa si la abrió el PC por el
        // cable): basta con lo que había, que puede ser una sesión.
        val fromIcon = intent.action == Intent.ACTION_MAIN &&
            (intent.hasCategory(Intent.CATEGORY_LAUNCHER) || intent.hasCategory(Intent.CATEGORY_LEANBACK_LAUNCHER))
        if (!isTaskRoot && fromIcon) return finish()
        val app = application as MirrorApp
        setContent {
            // Normalmente ya está listo; si no, se ve el fondo en vez de congelar la pantalla.
            val graph by produceState(app.graphIfReady) { value = withContext(Dispatchers.Default) { app.graph } }
            MirrorTema { MirrorUi(graph, entering = entering != null) }
        }
        // Al girar, o si Android la vuelve a crear, nadie la acaba de abrir.
        if (savedInstanceState != null) return
        lifecycleScope.launch { withContext(Dispatchers.Default) { app.graph }.opened() }
        enterOnOpen(intent)
    }

    /** Se tocó otra vez su icono. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        enterOnOpen(intent)
    }

    override fun onStart() {
        super.onStart()
        // Android puede haber impedido arrancarlo si el proceso nació en segundo plano.
        MirrorService.start(this)
    }

    /** Quien toca algo ya eligió otra cosa. */
    override fun onUserInteraction() {
        super.onUserInteraction()
        entering?.cancel()
    }

    override fun onStop() {
        entering?.cancel()
        super.onStop()
    }

    /**
     * «Entrar al abrir». Si el PC no contesta enseguida se queda en el inicio, que dice por qué y deja
     * despertarlo. Solo si la abre el usuario: también la abre el PC, por el cable, para prepararla.
     */
    private fun enterOnOpen(intent: Intent) {
        entering?.cancel()
        if (intent.action != Intent.ACTION_MAIN || intent.getBooleanExtra(EXTRA_STAY, false)) return
        val opened = SystemClock.elapsedRealtime()
        val app = application as MirrorApp
        val job = lifecycleScope.launch {
            val graph = withContext(Dispatchers.Default) { app.graph }
            if (!graph.settings.value.enterOnOpen || graph.helper != null) return@launch
            val pc = withTimeoutOrNull(ENTER_LIMIT_MS) { graph.repository.awake(since = opened) } ?: return@launch
            // Sin animación del sistema: la sesión empieza con la escena que ya se ve.
            startActivity(Quick.enter(this@MainActivity, pc), ActivityOptions.makeCustomAnimation(this@MainActivity, 0, 0).toBundle())
        }
        entering = job
        job.invokeOnCompletion { if (entering === job) entering = null }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        Permissions.answered(this)
    }

    companion object {
        /** Se abre para mirar: que se quede en el inicio. */
        internal const val EXTRA_STAY = "quedarse"
        private const val ENTER_LIMIT_MS = 5_000L
    }
}
