package dev.mirror.app

import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.view.View.MeasureSpec.EXACTLY
import android.view.View.MeasureSpec.makeMeasureSpec
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.AndroidUiDispatcher
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Pairing
import kotlin.coroutines.ContinuationInterceptor
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.util.ReflectionHelpers

/** Lo que comparten las historias que se ven: abrir la app, leer lo que hay en pantalla y tocarlo. */
abstract class HistoriasConPantalla : Historias() {
    protected val app get() = RuntimeEnvironment.getApplication() as MirrorApp
    override val graph get() = app.graph
    protected var main: ActivityController<MainActivity>? = null
    private val anywhere = Canvas(Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888))
    protected var touches = 0

    protected fun open(how: Intent = ICON) {
        main = Robolectric.buildActivity(MainActivity::class.java, how).create().start().resume().visible()
    }

    protected fun leave() {
        main?.pause()?.stop()?.destroy()
        main = null
    }

    @Before
    fun prepareScreen() {
        shadowOf(app.packageManager).setSystemFeature(PackageManager.FEATURE_CAMERA_ANY, true)
        // Compose reparte su trabajo con una sola pieza para todo el proceso. Si otra prueba terminó con un cuadro
        // pedido, que ya no llegará, ella no pediría otro y nada se movería.
        val dispatcher = AndroidUiDispatcher.Main[ContinuationInterceptor]
        for (pending in listOf("scheduledTrampolineDispatch", "scheduledFrameDispatch")) ReflectionHelpers.setField(dispatcher, pending, false)
    }

    @After
    fun closeApp() = leave()

    /** Pasa el tiempo y deja que la ventana se coloque y se dibuje, que aquí no ocurre solo. */
    protected fun show(ms: Long = 400) = repeat((ms / 40).toInt()) {
        pass(20)
        val window = main!!.get().window.decorView
        // Recién abierta, Android todavía no la ha puesto en pantalla.
        if (!window.isAttachedToWindow) return@repeat
        window.measure(makeMeasureSpec(window.width, EXACTLY), makeMeasureSpec(window.height, EXACTLY))
        window.layout(0, 0, window.width, window.height)
        window.draw(anywhere)
    }

    private fun roots(from: View): List<RootForTest> =
        listOfNotNull(from as? RootForTest) + if (from is ViewGroup) (0 until from.childCount).flatMap { roots(from.getChildAt(it)) } else emptyList()

    private fun SemanticsNode.words() = config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty() +
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    /** Todo lo que se lee o se toca. Un diálogo es otra ventana, encima de las demás. */
    private fun nodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return WindowInspector.getGlobalWindowViews().asReversed().flatMap(::roots).flatMap { all(it.semanticsOwner.rootSemanticsNode) }
    }

    /** Lo que se lee en pantalla, con lo que hay que pulsar para tocarlo. */
    protected fun find(label: String): SemanticsNode? = nodes().find { label in it.words() }

    protected fun texts(): List<String> = nodes().flatMap { it.words() }

    /** Lo que se puede pulsar, por su nombre. */
    protected fun buttons(): List<String> =
        nodes().filter { SemanticsActions.OnClick in it.config }.map { node -> (listOf(node) + node.children).flatMap { it.words() }.last() }

    protected fun see(label: String, limitMs: Long = 10_000) {
        val end = System.nanoTime() + limitMs * 1_000_000
        while (find(label) == null) {
            if (System.nanoTime() > end) fail("no se ve «$label», sino ${texts()}")
            show(80)
        }
    }

    protected fun gone(label: String) {
        val end = System.nanoTime() + 10_000_000_000
        while (find(label) != null) {
            if (System.nanoTime() > end) fail("sigue viéndose «$label»")
            show(80)
        }
    }

    protected fun press(label: String) {
        tap(label)
        show()
    }

    /** Lo toca, sin esperar a lo que pase después. */
    protected fun tap(label: String) {
        see(label)
        val click = generateSequence(find(label)) { it.parent }.firstNotNullOf { it.config.getOrNull(SemanticsActions.OnClick)?.action }
        assertTrue("«$label» no responde", click())
        touches++
    }

    /** Android cierra la pantalla y la vuelve a crear con lo que guardó. [size]: ancho, alto y orientación. */
    protected fun turn(size: String) {
        RuntimeEnvironment.setQualifiers("+$size")
        main!!.configurationChange().visible()
        show()
    }

    protected fun swipeBack() {
        main!!.get().onBackPressedDispatcher.onBackPressed()
        show()
    }

    // --- Unir ---

    /** En la búsqueda de verdad el PC contesta a toda la red. Aquí los dos están en este equipo, y se lo cuenta la prueba. */
    protected fun appears(vararg pcs: NearPc) {
        until("que busque") { graph.repository.nearby.value?.network == true }
        // Al empezar a buscar, el núcleo contesta que aún no hay ninguno. Con el equipo ocupado puede llegar después.
        until("que siga ahí") {
            graph.repository.on(CoreEvent.Near(pcs.toList()))
            pass(300)
            graph.repository.nearby.value?.pcs == pcs.toList()
        }
    }

    /** El número que enseña el celular. */
    protected fun number(): String {
        until("las cifras, y va por ${graph.repository.pairing.value}") { graph.repository.pairing.value is Pairing.Digits }
        return (graph.repository.pairing.value as Pairing.Digits).digits
    }

    /** Uno que no es ese. */
    protected fun mistaken(number: String) = number.dropLast(1) + (number.last().digitToInt() + 1) % 10

    protected companion object {
        const val PORTRAIT = "w411dp-h937dp-port"
        const val LANDSCAPE = "w937dp-h411dp-land"
        val ICON: Intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
    }
}
