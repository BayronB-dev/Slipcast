package dev.mirror.app

import android.app.Activity
import android.app.LocaleManager
import android.app.Notification
import android.app.NotificationManager
import android.appwidget.AppWidgetManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.LocaleList
import android.provider.Settings
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.TextView
import androidx.compose.material3.Text
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import dev.mirror.app.control.RemoteIme
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.Glance
import dev.mirror.app.core.Link
import dev.mirror.app.core.Mood
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PcView
import dev.mirror.app.core.Tap
import dev.mirror.app.quick.QuickTile
import dev.mirror.app.quick.QuickWidget
import dev.mirror.app.service.Brand
import dev.mirror.app.service.CableReceiver
import dev.mirror.app.service.FakeDisplayInfo
import dev.mirror.app.service.ServiceApp
import dev.mirror.app.service.ServiceBench
import dev.mirror.app.share.ShareActivity
import dev.mirror.app.ui.settings.ChosenLanguage
import dev.mirror.app.ui.settings.rememberChosenLanguage
import dev.mirror.app.ui.statusText
import java.time.LocalDateTime
import java.time.ZoneId
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Elegir el idioma y que todo lo siga. En Android 12 lo lleva Slipcast; en el 16, el sistema, que aquí es de mentira: guarda lo que
 * se le pide, y la prueba hace el resto de su trabajo, que es cambiar los textos y avisar.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31, 36], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class IdiomaEnVivo : ServiceBench() {
    private lateinit var asking: ActivityController<out Activity>
    private val bySystem = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU

    /** Ajustes es una de estas: aquí basta con que haya una pantalla desde la que elegir. */
    @Before
    fun openSomething() {
        Language.review(app)
        asking = sheet()
    }

    @After
    fun closeSomething() {
        if (!asking.get().isDestroyed) asking.pause().stop().destroy()
    }

    private fun sheet() = Robolectric.buildActivity(ShareActivity::class.java, Intent(app, ShareActivity::class.java).setAction(Intent.ACTION_SEND))
        .create().start().resume().visible().also { pass(200) }

    private fun choose(language: Language?) {
        Language.choose(asking.get(), language)
        if (bySystem) systemSpeaks(language?.tag ?: "es")
        pass(200)
    }

    /** Cambia lo que lee la app, como al cambiar el idioma del celular o el suyo en los ajustes de Android. */
    private fun systemSpeaks(tag: String) {
        RuntimeEnvironment.setQualifiers("+$tag")
        app.onConfigurationChanged(app.resources.configuration)
        asking.configurationChange(app.resources.configuration)
    }

    private fun words(controller: ActivityController<out Activity> = asking): List<String> {
        fun views(from: View): List<View> = listOf(from) + if (from is ViewGroup) (0 until from.childCount).flatMap { views(from.getChildAt(it)) } else emptyList()
        fun texts(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty() + node.children.flatMap(::texts)
        return views(controller.get().window.decorView).filterIsInstance<RootForTest>().flatMap { texts(it.semanticsOwner.rootSemanticsNode) }
    }

    // --- Lo que se ve ---

    @Test
    fun la_pantalla_abierta_cambia_y_se_puede_volver_al_del_celular() {
        assertNull(Language.chosen(app))
        assertTrue("${words()}", "Esto no se puede enviar" in words())
        val before = asking.get()
        choose(Language.ENGLISH)
        until("el inglés, y dice ${words()}") { "This can't be sent" in words() }
        assertEquals(Language.ENGLISH, Language.chosen(app))
        assertEquals(Language.ENGLISH, Language.now.value)
        // Donde lo cambia el sistema, la pantalla es la misma: nadie pierde por dónde iba.
        if (bySystem) assertSame(before, asking.get()) else assertNotSame(before, asking.get())
        choose(Language.SPANISH)
        until("el español") { "Esto no se puede enviar" in words() }
        choose(null)
        assertNull(Language.chosen(app))
        until("el del celular") { "Esto no se puede enviar" in words() }
    }

    /** La ficha de Ajustes dice lo elegido, también cuando con ello no cambia nada de lo que se lee. */
    @Test
    @Config(sdk = [36])
    fun la_ficha_corre_hasta_el_que_se_elige() {
        lateinit var language: ChosenLanguage
        asking.get().addContentView(ComposeView(asking.get()).apply { setContent { language = rememberChosenLanguage() } }, ViewGroup.LayoutParams(1, 1))
        pass(100)
        fun choose(which: Language?, phone: String? = null) {
            language.choose(which)
            phone?.let(::systemSpeaks)
            pass(100)
        }
        choose(Language.ENGLISH, phone = "en")
        assertEquals(Language.ENGLISH, language.now)
        // El celular también está en inglés: Android no tiene nada que cambiar, ni que avisar.
        choose(null)
        assertNull(language.now)
        choose(Language.SPANISH, phone = "es")
        assertEquals(Language.SPANISH, language.now)
        // Se quitó en los ajustes de Android.
        asking.pause()
        app.getSystemService(LocaleManager::class.java).applicationLocales = LocaleList.getEmptyLocaleList()
        asking.resume()
        pass(100)
        assertNull(language.now)
    }

    /** Solo se cambia el idioma: con la noche o la letra del celular se seguiría viendo todo al revés. */
    @Test
    fun el_elegido_no_pisa_nada_mas() {
        RuntimeEnvironment.setQualifiers("+land-night")
        RuntimeEnvironment.setFontScale(1.5f)
        for (context in listOf(app.inLanguage(Language.ENGLISH), app.apply { choose(Language.ENGLISH) }.spoken())) {
            val now = context.resources.configuration
            assertEquals("en", now.locales[0].language)
            assertEquals(1.5f, now.fontScale)
            assertEquals(app.resources.configuration.uiMode to app.resources.configuration.orientation, now.uiMode to now.orientation)
            assertEquals(app.resources.displayMetrics.densityDpi, context.resources.displayMetrics.densityDpi)
        }
    }

    /** Se eligió otro con la hoja, o la sesión, detrás. Desde Android 13 la cambia el sistema. */
    @Test
    @Config(sdk = [31])
    fun la_que_estaba_detras_vuelve_ya_en_el_nuevo() {
        val behind = sheet().pause().stop()
        choose(Language.ENGLISH)
        val before = behind.get()
        behind.restart().start().resume()
        until("el inglés, y dice ${words(behind)}") { "This can't be sent" in words(behind) }
        assertNotSame(before, behind.get())
        // Y ya no vuelve a nacer más.
        val now = behind.get()
        behind.pause().stop().restart().start().resume()
        pass(200)
        assertSame(now, behind.get())
        behind.pause().stop().destroy()
    }

    // --- El idioma del celular ---

    private fun read() = app.spoken().getString(R.string.entrar)

    @Test
    fun cualquier_espanol_lee_el_espanol_y_los_demas_el_ingles() {
        for ((phone, word) in listOf("es-rMX" to "Entrar", "es-rES" to "Entrar", "en-rGB" to "Enter", "fr-rFR" to "Enter", "pt-rBR" to "Enter", "ja" to "Enter")) {
            systemSpeaks(phone)
            assertEquals(phone, word, read())
        }
        // Eligió español en un celular que no lo está.
        choose(Language.SPANISH)
        assertEquals("Entrar", read())
        assertEquals(Language.SPANISH, Language.now.value)
    }

    /** La fecha se escribe en el idioma de los textos, no en el del celular. */
    @Test
    fun las_horas_y_los_dias_no_mezclan_idiomas() {
        val now = LocalDateTime.parse("2026-12-26T18:30").atZone(ZoneId.systemDefault()).toInstant().toEpochMilli()
        fun off(days: Long): String {
            val view = PcView(parts.peers.value.single(), PcStatus.Off(now - days * 86_400_000 - 3_600_000), Link.NONE)
            val place = ComposeView(asking.get()).apply { setContent { Text(statusText(view, lanOnly = false, now)) } }
            asking.get().addContentView(place, ViewGroup.LayoutParams(400, 400))
            pass(100)
            return words().last().replace('\u202f', ' ').replace('\u00a0', ' ').also { (place.parent as ViewGroup).removeView(place) }
        }
        for ((phone, today, before) in listOf(
            Triple("es-rCO", "Apagado desde las 5:30 p. m.", "Apagado desde el 20 de diciembre"),
            Triple("en-rUS", "Off since 5:30 PM", "Off since December 20"),
            Triple("fr-rFR", "Off since 5:30 PM", "Off since December 20"),
        )) {
            systemSpeaks(phone)
            // En francés el reloj es de 24 horas.
            Settings.System.putString(app.contentResolver, Settings.System.TIME_12_24, "12")
            assertEquals(phone, today, off(days = 0))
            assertEquals(phone, before, off(days = 6))
        }
    }

    // --- Lo que está fuera de las pantallas ---

    private val status get() = shadowOf(service.get()).lastForegroundNotification
    private fun channels() = app.getSystemService(NotificationManager::class.java).notificationChannels.associate { it.id to it.name.toString() }

    @Test
    fun con_el_servicio_en_marcha_cambian_el_aviso_y_los_canales() {
        startService()
        parts.quick.glance.value = Glance("pc", "PC de la sala", Mood.OFF, Tap.WAKE)
        pass(100)
        assertEquals(listOf("Disponible para tu PC", "PC de la sala · Apagado", "Despertar"), listOf(status.title, status.text, status.actions.single().title.toString()))
        assertEquals("Conexión con el PC", channels()["estado"])
        choose(Language.ENGLISH)
        assertEquals(listOf("Available to your PC", "PC de la sala · Off", "Wake"), listOf(status.title, status.text, status.actions.single().title.toString()))
        assertEquals(
            mapOf("estado" to "Connection to the PC", "solicitudes" to "Requests to view this phone", "archivos" to "Files", "versiones" to "New versions"), channels(),
        )
        choose(null)
        assertEquals("Disponible para tu PC", status.title)
        assertEquals("Archivos", channels()["archivos"])
    }

    /** Se queda hasta que se conteste: puede pasar horas a la vista. Ya sonó una vez. */
    @Test
    fun lo_que_se_esta_preguntando_se_pregunta_en_el_nuevo_sin_volver_a_sonar() {
        parts.allowed.value = emptySet()
        startService()
        arrive(CoreEvent.Connected("pc", home), CoreEvent.FileOffer("pc", 7, "foto.jpg", 10))
        until("la pregunta") { notifications().any { it.title == "PC de la sala quiere enviar un archivo a este celular" } }
        choose(Language.ENGLISH)
        until("la misma en inglés") { notifications().any { it.title == "PC de la sala wants to send a file to this phone" } }
        val question = notifications().single { "PC de la sala" in it.title }
        assertEquals(listOf("Allow", "Don't allow"), question.actions.map { it.title.toString() })
        assertTrue("no suena otra vez", question.flags and Notification.FLAG_ONLY_ALERT_ONCE != 0)
    }

    @Test
    fun el_boton_de_los_ajustes_rapidos_y_el_widget_hablan_el_elegido() {
        val glance = Glance("pc", "PC de la sala", Mood.SUSPENDED, Tap.WAKE).also { parts.quick.glance.value = it }
        choose(Language.ENGLISH)
        val tile = Robolectric.buildService(QuickTile::class.java).create().get().apply { onStartListening() }
        pass(40)
        assertEquals("Asleep" to "Asleep", tile.qsTile.subtitle to tile.qsTile.stateDescription)
        val widgets = shadowOf(AppWidgetManager.getInstance(app))
        val id = widgets.createWidget(QuickWidget::class.java, R.layout.quick_widget)
        fun said() = widgets.getViewFor(id).run {
            findViewById<TextView>(R.id.quick_estado).text.toString() to findViewById<View>(android.R.id.background).contentDescription.toString()
        }
        assertEquals("Asleep" to "PC de la sala. Asleep", said())
        choose(Language.SPANISH)
        QuickWidget.show(app, glance)
        assertEquals("Suspendido" to "PC de la sala. Suspendido", said())
    }

    /** Es cosa de Android 11 y 12: después no hace falta. */
    @Test
    @Config(sdk = [31])
    fun la_franja_del_teclado_cambia_aunque_ya_estuviera_puesta() {
        val ime = Robolectric.buildService(RemoteIme::class.java).create().get()
        ime.setInputView(ime.onCreateInputView())
        fun said(): List<String> {
            // Sin sesión, lo siguiente que hace es devolver el teclado de la persona, y aquí no hay ninguno.
            runCatching { ime.onStartInputView(EditorInfo(), false) }
            return listOf(R.id.teclado_en_uso, R.id.teclado_salir).map { ime.window.window!!.decorView.findViewById<TextView>(it).text.toString() }
        }
        assertEquals(listOf("Escribes desde el PC", "Usar mi teclado"), said())
        choose(Language.ENGLISH)
        assertEquals(listOf("You're typing from the PC", "Use my keyboard"), said())
    }

    /** Un PC anterior a la 0.5.0 enseña la frase tal cual; los demás dicen la suya, y no la miran. */
    @Test
    fun por_el_cable_se_contesta_en_el_elegido_y_el_codigo_no_cambia() {
        fun ask(): Pair<String, String> {
            val receiver = CableReceiver()
            val order = Intent("dev.mirror.EMPAREJAR")
            var answer: String? = null
            app.registerReceiver(receiver, IntentFilter(order.action), Context.RECEIVER_EXPORTED)
            app.sendOrderedBroadcast(order, null, object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    answer = resultData
                }
            }, null, 0, null, null)
            until("la respuesta") { answer != null }
            app.unregisterReceiver(receiver)
            return Json.parseToJsonElement(answer!!).jsonObject.run { getValue("error").jsonPrimitive.content to getValue("code").jsonPrimitive.content }
        }
        assertEquals("El código para unir el PC no es válido." to "bad_invite", ask())
        choose(Language.ENGLISH)
        assertEquals("The code to pair the PC isn't valid." to "bad_invite", ask())
    }

    /** Se guarda ya leída: sin mirar el idioma, seguiría con la primera hasta cerrar la app. */
    @Test
    fun los_consejos_de_cada_marca_cambian_tambien() {
        assertTrue(Brand.of(app).restricted[1].contains("«Permitir configuración restringida»"))
        choose(Language.ENGLISH)
        assertTrue(Brand.of(app).restricted[1].contains("“Allow restricted settings”"))
        choose(Language.SPANISH)
        assertTrue(Brand.of(app).restricted[1].contains("«Permitir configuración restringida»"))
    }

    // --- De Android 12 al 13 ---

    /** Lo eligió con Android 12, y el celular se actualizó. */
    @Test
    @Config(sdk = [36])
    fun lo_que_se_eligio_antes_de_actualizar_android_sigue_valiendo() {
        val locales = app.getSystemService(LocaleManager::class.java)
        val kept = app.getSharedPreferences("idioma", Context.MODE_PRIVATE)
        kept.edit().putString("elegido", "en").commit()
        Language.inherit(app)
        assertEquals(Language.ENGLISH, Language.chosen(app))
        assertTrue("ya no hace falta aquí", kept.all.isEmpty())
        // Después manda lo que diga Android, también si se quita.
        locales.applicationLocales = LocaleList.getEmptyLocaleList()
        Language.inherit(app)
        assertNull(Language.chosen(app))
        // Lo elegido en los ajustes de Android es más nuevo que lo guardado.
        kept.edit().putString("elegido", "en").commit()
        locales.applicationLocales = LocaleList.forLanguageTags("es")
        Language.inherit(app)
        assertEquals(Language.SPANISH, Language.chosen(app))
    }
}
