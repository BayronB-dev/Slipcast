package dev.mirror.app.control

import android.annotation.SuppressLint
import android.content.ClipboardManager
import android.content.Context
import android.inputmethodservice.InputMethodService
import android.view.LayoutInflater
import android.view.View
import android.view.WindowInsets
import android.view.inputmethod.EditorInfo
import android.widget.TextView
import dev.mirror.app.Language
import dev.mirror.app.R
import dev.mirror.app.service.Permissions
import dev.mirror.app.spoken

/**
 * Teclado propio para escribir desde el PC en Android 11 y 12, donde la accesibilidad no puede.
 * [RemoteKeyboard] lo pone al empezar a manejar el celular y devuelve después el del usuario.
 * En pantalla es solo una franja con la forma de volver al teclado normal.
 */
class RemoteIme : InputMethodService() {
    /** Lo que necesita saber [RemoteKeyboard], que vive en el otro servicio. */
    internal interface Client {
        /** Hay un campo listo para escribir. */
        fun ready()

        /** Se pulsó «Usar mi teclado», o el teclado apareció sin que el PC lo pidiera. */
        fun leave()

        /** Cambió el portapapeles. Solo el teclado en uso puede leerlo sin estar en pantalla. */
        fun copied(text: String)
    }

    /** El idioma de la franja, que se conserva de una vez para otra. */
    private var spoken: Language? = null
    private val clipboard by lazy { getSystemService(ClipboardManager::class.java) }
    private val copied = ClipboardManager.OnPrimaryClipChangedListener {
        val text = runCatching { clipboard.primaryClip?.getItemAt(0)?.text?.toString() }.getOrNull()
        if (!text.isNullOrEmpty()) client?.copied(text)
    }

    override fun onCreate() {
        super.onCreate()
        instance = this
        clipboard.addPrimaryClipChangedListener(copied)
    }

    override fun onDestroy() {
        clipboard.removePrimaryClipChangedListener(copied)
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onStartInput(attribute: EditorInfo?, restarting: Boolean) {
        super.onStartInput(attribute, restarting)
        client?.ready()
    }

    override fun onStartInputView(editorInfo: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(editorInfo, restarting)
        if (spoken != Language.chosen(this)) setInputView(onCreateInputView())
        // Quedó puesto de una sesión anterior: nadie más que el PC puede escribir con él.
        if (client == null || !inUse) leave()
    }

    @SuppressLint("InflateParams") // Android coloca la franja después: aquí no hay dónde medirla.
    override fun onCreateInputView(): View {
        val strip = LayoutInflater.from(this).inflate(R.layout.teclado_del_pc, null)
        val words = spoken()
        spoken = Language.chosen(this)
        strip.findViewById<TextView>(R.id.teclado_en_uso).text = words.getString(R.string.teclado_en_uso)
        strip.findViewById<TextView>(R.id.teclado_salir).run {
            text = words.getString(R.string.teclado_salir)
            setOnClickListener { leave() }
        }
        val base = strip.paddingBottom
        strip.setOnApplyWindowInsetsListener { view, insets ->
            val bars = insets.getInsets(WindowInsets.Type.navigationBars())
            view.setPadding(view.paddingLeft, view.paddingTop, view.paddingRight, base + bars.bottom)
            insets
        }
        return strip
    }

    /** Con un teclado físico conectado Android lo ocultaría, y con él la salida. */
    override fun onEvaluateInputViewShown(): Boolean {
        super.onEvaluateInputViewShown()
        return true
    }

    override fun onEvaluateFullscreenMode(): Boolean = false

    private fun leave() {
        val owner = client
        if (owner != null) owner.leave() else switchToPreviousInputMethod()
    }

    internal fun editor(): Editor? = currentInputConnection?.let { KeyboardEditor(it, currentInputEditorInfo) }

    companion object {
        /** Solo desde el hilo principal. */
        internal var instance: RemoteIme? = null
            private set
        internal var client: Client? = null

        /** El PC está manejando el celular y este teclado es el que toca. */
        internal var inUse = false

        fun id(context: Context): String = Permissions.shortId(context, RemoteIme::class.java)
    }
}
