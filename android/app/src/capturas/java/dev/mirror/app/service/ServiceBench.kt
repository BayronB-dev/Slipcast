package dev.mirror.app.service

import android.app.Activity
import android.app.Notification
import android.app.NotificationManager
import android.content.Intent
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Binder
import android.os.Bundle
import android.os.IInterface
import android.os.Looper
import dev.mirror.app.control.InputService
import dev.mirror.app.control.ProjectionActivity
import dev.mirror.app.control.RemoteIme
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.PathInfo
import dev.mirror.app.core.PathKind
import dev.mirror.app.core.Quality
import dev.mirror.app.core.StreamKind
import dev.mirror.app.core.ViewRequest
import java.lang.reflect.Proxy
import java.time.Duration
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ServiceController
import org.robolectric.shadows.MediaCodecInfoBuilder
import org.robolectric.shadows.ShadowMediaCodecList

/**
 * Un codificador como el del celular. La app consulta la lista una sola vez por proceso, y aquí
 * varias clases de prueba comparten el mismo: todas las que arrancan el servicio lo necesitan.
 */
internal fun addEncoder() {
    val format = MediaFormat.createVideoFormat("video/avc", 1080, 1920)
    val level = MediaCodecInfo.CodecProfileLevel().apply {
        profile = MediaCodecInfo.CodecProfileLevel.AVCProfileHigh
        level = MediaCodecInfo.CodecProfileLevel.AVCLevel51
    }
    val abilities = MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder().setMediaFormat(format).setIsEncoder(true)
        .setProfileLevels(arrayOf(level)).setColorFormats(intArrayOf(MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)).build()
    ShadowMediaCodecList.reset()
    ShadowMediaCodecList.addCodec(
        MediaCodecInfoBuilder.newBuilder().setName("c2.qti.avc.encoder").setIsEncoder(true).setIsHardwareAccelerated(true)
            .setCapabilities(abilities).build(),
    )
}

/** El servicio de verdad sobre un Android simulado, con el núcleo y la proyección de mentira. */
abstract class ServiceBench {
    protected val app get() = RuntimeEnvironment.getApplication() as ServiceApp
    protected val parts get() = app.graph
    protected val core get() = parts.core
    protected lateinit var service: ServiceController<MirrorService>
    protected val view = ViewRequest(StreamKind.PHONE_SCREEN, listOf(Codec.H264), 1080, 2460, 60, false, Quality.AUTO)
    protected val home = PathInfo(PathKind.LOCAL, "192.168.1.10:47820")

    @Before
    fun prepareAndroid() {
        // Cada prueba empieza como un proceso nuevo.
        running().value = null
        RemoteIme::class.java.getDeclaredField("instance").apply { isAccessible = true }.set(null, null)
        addEncoder()
    }

    @After
    fun stopService() {
        if (::service.isInitialized) service.destroy()
        pass(200)
    }

    @Suppress("UNCHECKED_CAST")
    private fun running() = InputService::class.java.getDeclaredField("running").apply { isAccessible = true }.get(null) as MutableStateFlow<InputService?>

    /** Hay hilos de verdad además del principal: se les da tiempo real mientras avanza el simulado. */
    protected open fun pass(ms: Long) = repeat((ms / 20).toInt().coerceAtLeast(1)) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(20))
        Thread.sleep(4)
    }

    /** Salta en el reloj de Android sin esperar de verdad. */
    protected fun skip(seconds: Long) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(seconds))
        pass(200)
    }

    /** Para lo que espera con el reloj de verdad, como la pregunta de Android. */
    protected fun passForReal(ms: Long) {
        val end = System.nanoTime() + ms * 1_000_000
        while (System.nanoTime() < end) pass(20)
    }

    protected fun until(what: String, done: () -> Boolean) {
        val end = System.nanoTime() + 8_000_000_000
        while (!done()) {
            if (System.nanoTime() > end) fail("no pasó a tiempo: $what")
            pass(20)
        }
    }

    protected fun startService() {
        service = Robolectric.buildService(MirrorService::class.java).create().startCommand(0, 1)
        pass(200)
    }

    protected fun arrive(vararg events: CoreEvent) {
        events.forEach { assertTrue(core.events.tryEmit(it)) }
        pass(100)
    }

    protected fun notifications(): List<Notification> =
        shadowOf(app.getSystemService(NotificationManager::class.java)).allNotifications

    protected val Notification.title get() = extras.getCharSequence(Notification.EXTRA_TITLE).toString()
    protected val Notification.text get() = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()

    // --- La proyección ---

    /** Lo que se le hizo a la proyección, en orden. */
    protected val projected = ArrayList<String>()
    private var projection: Any? = null
    protected var projectionCallback: Any? = null

    private val token = object : Binder() {
        override fun queryLocalInterface(descriptor: String) = projection as IInterface
    }

    /** Detrás de las clases auténticas de Android, el otro extremo es de mentira. */
    private fun consent(): Intent {
        val type = Class.forName("android.media.projection.IMediaProjection")
        projection = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(type)) { _, method, args ->
            when (method.name) {
                "applyVirtualDisplayFlags" -> args[0]
                "canProjectVideo", "canProjectAudio" -> true
                "canProjectSecureVideo" -> false
                "asBinder" -> token
                "getDisplayId" -> -1
                else -> {
                    projected += method.name
                    if (method.name == "start") projectionCallback = args[0]
                    if (method.returnType == Int::class.java) 0 else if (method.returnType == Boolean::class.java) true else null
                }
            }
        }
        return Intent().putExtras(Bundle().apply { putBinder("android.media.projection.extra.EXTRA_MEDIA_PROJECTION", token) })
    }

    /** Contesta a la pregunta de Android que acaba de abrirse. */
    protected fun answerProjection(granted: Boolean) {
        until("la pregunta") { shadowOf(app).peekNextStartedActivity() != null }
        val intent = shadowOf(app).nextStartedActivity
        assertEquals(ProjectionActivity::class.java.name, intent.component!!.className)
        val activity = Robolectric.buildActivity(ProjectionActivity::class.java, intent).create().start().resume().get()
        val question = shadowOf(activity).nextStartedActivityForResult.intent
        shadowOf(activity).receiveResult(question, if (granted) Activity.RESULT_OK else Activity.RESULT_CANCELED, if (granted) consent() else null)
        passForReal(300)
    }

    /** El PC se conecta y consigue ver el celular. */
    protected fun watch(peer: String = "pc") {
        arrive(CoreEvent.Connected(peer, home), CoreEvent.StartView(peer, view))
        answerProjection(granted = true)
        until("que el PC lo vea") { MirrorService.viewer.value == peer }
    }
}
