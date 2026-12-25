package dev.mirror.app.quick

import android.os.Bundle
import androidx.activity.ComponentActivity
import dev.mirror.app.MainActivity
import dev.mirror.app.graph

/**
 * Lo que se toca al mantener pulsado el icono, y «Despertar» en el aviso y en el widget. No tiene interfaz:
 * lo pide y abre la pantalla que toca, donde se ve cómo va.
 */
class QuickActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val quick = graph.quick
        val pc = quick?.glance?.value
        when (intent.action) {
            WAKE -> quick?.wake()
            LOCK -> quick?.lock()
        }
        val next = if (intent.action == ENTER && pc != null) Quick.enter(this, pc.id) else Quick.home(this)
        // Quien acaba de bloquear el PC no quiere entrar en él, aunque tenga puesto «Entrar al abrir».
        startActivity(next.putExtra(MainActivity.EXTRA_STAY, intent.action == LOCK))
        finish()
    }

    internal companion object {
        // Los mismos de plantillas/quick_atajos.xml.
        const val ENTER = "dev.mirror.ENTRAR"
        const val WAKE = "dev.mirror.ENCENDER"
        const val LOCK = "dev.mirror.BLOQUEAR"
    }
}
