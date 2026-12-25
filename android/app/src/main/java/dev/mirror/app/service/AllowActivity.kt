package dev.mirror.app.service

import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import dev.mirror.app.graph

/**
 * Lo que se toca en «Permitir», cuando un PC quiere ver y manejar este celular. No tiene interfaz. Es una
 * actividad porque Android obliga a desbloquear el celular antes de abrirla, y porque después deja que salga
 * la pregunta para compartir la pantalla.
 */
class AllowActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        MirrorService.start(this)
        intent.identifier?.let { graph.allow(it, true) }
        finish()
    }

    companion object {
        fun intent(context: Context, peer: String): Intent = Intent(context, AllowActivity::class.java).setIdentifier(peer)
    }
}
