package dev.mirror.app.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.media.session.MediaSession
import android.os.Process
import android.service.notification.NotificationListenerService.Ranking
import android.service.notification.NotificationListenerService.RankingMap
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import androidx.core.app.Person as ChatPerson
import dev.mirror.app.core.Alerts
import dev.mirror.app.core.AppSettings
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.Notes
import dev.mirror.app.core.PhoneNotice
import dev.mirror.app.core.Stored
import dev.mirror.app.core.alertKey
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNotificationListenerService
import org.robolectric.shadows.ShadowPowerManager
import org.robolectric.util.ReflectionHelpers
import org.robolectric.util.ReflectionHelpers.ClassParameter.from

/** Las notificaciones de verdad de Android, tal como las construyen las apps: qué se lee de ellas y qué llega al núcleo. */
@RunWith(RobolectricTestRunner::class)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "es", shadows = [FakeDisplayInfo::class])
class NotificacionesEnVivo : ServiceBench() {
    @get:Rule val folder = TemporaryFolder()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    private fun plain() = NotificationCompat.Builder(app, "canal").setSmallIcon(android.R.drawable.ic_dialog_info).setContentTitle("Ana").setContentText("Hola")

    private fun posted(notification: Notification, app: String = "com.ejemplo", id: Int = 1) =
        StatusBarNotification(app, app, id, null, 10_123, 1, 0, notification, Process.myUserHandle(), 5)

    private fun read(notification: Notification, ranking: Ranking? = null): PhoneNotice = notice(app, posted(notification), ranking)

    private fun ranking(key: String = "a", importance: Int = NotificationManager.IMPORTANCE_HIGH, passes: Boolean = true, channel: NotificationChannel? = null) =
        Ranking().apply {
            ReflectionHelpers.setField(this, "mKey", key)
            ReflectionHelpers.setField(this, "mImportance", importance)
            ReflectionHelpers.setField(this, "mMatchesInterruptionFilter", passes)
            ReflectionHelpers.setField(this, "mChannel", channel)
        }

    private fun ranked(vararg all: Ranking): RankingMap =
        ReflectionHelpers.callConstructor(RankingMap::class.java, from(Array<Ranking>::class.java, arrayOf(*all)))

    // --- Qué se lee ---

    @Test
    fun de_una_normal_se_lee_quien_la_puso_y_lo_que_dice() {
        val notification = plain().build()
        // Android apunta de qué app es cada una: no deja preguntar por las demás.
        notification.extras.putParcelable("android.appInfo", ApplicationInfo().apply {
            packageName = "com.ejemplo"
            nonLocalizedLabel = "Mensajes"
        })
        val notice = read(notification, ranking())
        assertEquals(PhoneNotice(posted(notification).key, "com.ejemplo", "Mensajes", "Ana", "Hola"), notice)
        assertEquals("sin saber cómo se llama, su identificador", "com.ejemplo", read(plain().build()).name)
    }

    @Test
    fun se_lee_lo_mas_completo_que_traiga() {
        assertEquals("El mensaje entero", read(plain().setStyle(NotificationCompat.BigTextStyle().bigText("El mensaje entero")).build()).text)
        val inbox = NotificationCompat.InboxStyle().addLine("Primero").addLine("Último")
        assertEquals("Último", read(plain().setContentText(null).setStyle(inbox).build()).text)
        val bare = read(plain().setContentTitle(null).build())
        assertEquals("sin título, lo que diga va en su sitio", "Hola" to "", bare.title to bare.text)
        assertEquals("un título en dos renglones", "Ana Pérez", read(plain().setContentTitle("Ana\nPérez").build()).title)
    }

    /** Con media letra de más el núcleo no entendería la orden, y la notificación se perdería. */
    @Test
    fun un_texto_larguisimo_o_roto_no_estorba() {
        val long = read(plain().setContentText("a" + "🙂".repeat(5_000)).build()).text
        assertTrue("${long.length}", long.length in 990..1_000 && long.none { it == '\uD83D' && !long.contains("🙂") })
        assertEquals(long, String(long.toByteArray()))
        val broken = read(plain().setContentText("Hola \uD83D").build()).text
        assertEquals(broken, String(broken.toByteArray()))
    }

    @Test
    fun se_reconoce_lo_que_no_es_para_el_pc() {
        assertTrue(read(plain().setOngoing(true).build()).ongoing)
        assertTrue(read(plain().setCategory(Notification.CATEGORY_SERVICE).build()).ongoing)
        assertTrue(read(plain().setGroup("g").setGroupSummary(true).build()).summary)
        assertTrue(read(plain().setLocalOnly(true).build()).localOnly)
        assertTrue(read(plain().setProgress(100, 40, false).build()).moving)
        assertTrue(read(plain().setProgress(0, 0, true).build()).moving)
        assertFalse("terminado, ya es noticia", read(plain().setProgress(0, 0, false).build()).moving)
        val music = Notification.Builder(app, "canal").setSmallIcon(android.R.drawable.ic_media_play)
            .setStyle(Notification.MediaStyle().setMediaSession(MediaSession(app, "música").sessionToken)).build()
        assertTrue(read(music).moving)
        assertTrue(read(plain().setVisibility(NotificationCompat.VISIBILITY_SECRET).build()).secret)
        val hidden = NotificationChannel("canal", "Canal", NotificationManager.IMPORTANCE_HIGH).apply { lockscreenVisibility = Notification.VISIBILITY_SECRET }
        assertTrue("lo eligió la persona en Android", read(plain().build(), ranking(channel = hidden)).secret)
        assertTrue(read(plain().setOnlyAlertOnce(true).build()).once)
    }

    /** Un chat, del mensaje más viejo al más nuevo. Sin decir quién, lo escribió la propia persona desde este celular. */
    private fun chat(vararg messages: Pair<String?, String>) = plain().setOnlyAlertOnce(true).setStyle(
        NotificationCompat.MessagingStyle(ChatPerson.Builder().setName("Yo").build()).also { style ->
            messages.forEachIndexed { n, (who, text) ->
                style.addMessage(text, n.toLong(), who?.let { ChatPerson.Builder().setName(it).build() })
            }
        },
    ).build()

    /** En los chats suena el resumen del grupo, y la de cada uno pide avisar una sola vez aunque traiga un mensaje nuevo. */
    @Test
    fun un_mensaje_nuevo_de_un_chat_es_noticia_aunque_su_app_pida_avisar_una_sola_vez() {
        assertFalse(read(chat("Ana" to "Hola")).once)
        assertFalse(read(chat("Ana" to "Hola", null to "¿Qué tal?", "Ana" to "Bien")).once)
        assertTrue("contestó desde la notificación: ya la leyó", read(chat("Ana" to "Hola", null to "¿Qué tal?")).once)
        assertTrue("sin ningún mensaje no es un chat", read(chat()).once)
    }

    @Test
    fun se_reconoce_la_que_llega_callada() {
        assertTrue(read(plain().build(), ranking(importance = NotificationManager.IMPORTANCE_LOW)).silent)
        assertFalse(read(plain().build(), ranking(importance = NotificationManager.IMPORTANCE_DEFAULT)).silent)
        assertTrue("la app la puso en silencio", read(plain().setSilent(true).build(), ranking()).silent)
        assertTrue("No molestar", read(plain().build(), ranking(passes = false)).hushed)
        assertFalse(read(plain().build(), ranking()).hushed)
        val unknown = read(plain().build())
        assertFalse("Android aún no dice nada de ella", unknown.silent || unknown.hushed)
    }

    @Test
    fun una_llamada_se_distingue_de_la_que_ya_se_contesto() {
        val open = PendingIntent.getActivity(app, 0, Intent(), PendingIntent.FLAG_IMMUTABLE)
        fun call(style: Notification.CallStyle) =
            Notification.Builder(app, "canal").setSmallIcon(android.R.drawable.ic_menu_call).setCategory(Notification.CATEGORY_CALL).setOngoing(true)
                .setFullScreenIntent(open, true).setStyle(style).build()
        val ana = Person.Builder().setName("Ana").build()
        val ringing = read(call(Notification.CallStyle.forIncomingCall(ana, open, open)))
        assertTrue(ringing.ringing && ringing.ongoing)
        assertFalse(read(call(Notification.CallStyle.forOngoingCall(ana, open))).ringing)
        // Las apps que no usan lo de Android 12.
        val older = plain().setCategory(Notification.CATEGORY_CALL).setOngoing(true)
        assertFalse(read(older.build()).ringing)
        assertTrue(read(older.setFullScreenIntent(open, true).build()).ringing)
    }

    // --- Del oyente al núcleo ---

    private lateinit var listener: AlertListener
    private val shadow get() = shadowOf(listener) as ShadowNotificationListenerService

    /** Android enlaza el oyente. [here]: las que ya estaban a la vista. */
    private fun connect(on: Boolean = true, vararg here: StatusBarNotification) {
        parts.settings.value = AppSettings(alerts = on)
        val notes = Stored(File(folder.root, "notas.json"), Notes.serializer(), Notes(versions = mapOf("pc" to "0.5.0")), scope, Dispatchers.Unconfined)
        parts.alerts = Alerts(core, app.packageName, parts.settings, parts::updateSettings, parts.allowed, notes, scope, System::currentTimeMillis, AlertLock(app))
        listener = Robolectric.buildService(AlertListener::class.java).create().get()
        here.forEach { shadow.addActiveNotification(it) }
        listener.onListenerConnected()
        pass(200)
    }

    private fun post(notification: StatusBarNotification, ranking: RankingMap = ranked(ranking(notification.key))) {
        listener.onNotificationPosted(notification, ranking)
        pass(150)
    }

    private fun shown() = core.sent.filterIsInstance<CoreCommand.Alert>().map { it.text }

    @Test
    fun lo_que_avisa_una_app_llega_al_pc_y_se_retira_al_quitarlo() {
        val old = posted(plain().setContentText("De antes").build(), id = 7)
        connect(here = arrayOf(old))
        val new = posted(plain().build())
        post(new)
        post(old)
        post(posted(plain().setContentText("De Slipcast").build(), app.packageName, 8))
        val quiet = posted(plain().setContentText("Callada").build(), id = 9)
        post(quiet, ranked(ranking(quiet.key, NotificationManager.IMPORTANCE_LOW)))
        assertEquals(listOf("Hola"), shown())
        listener.onNotificationRemoved(new, ranked())
        pass(150)
        assertEquals(CoreCommand.AlertGone("pc", alertKey(new.key)), core.last<CoreCommand.AlertGone>())
        assertEquals(0, shadow.unbindRequestCount)
    }

    @Test
    fun cada_mensaje_de_un_chat_llega_al_pc_y_al_leerlo_se_retira() {
        val old = posted(chat("Ana" to "De antes"))
        connect(here = arrayOf(old))
        post(posted(chat("Ana" to "De antes", "Ana" to "Hola")))
        until("el de un chat que ya estaba a la vista") { shown() == listOf("Hola") }
        post(posted(chat("Ana" to "De antes", "Ana" to "Hola", "Ana" to "¿Vienes?")))
        until("el siguiente") { shown() == listOf("Hola", "¿Vienes?") }
        // Muchas apps la vuelven a poner igual, y al contestar cambia sin que haya nada nuevo que leer.
        post(posted(chat("Ana" to "De antes", "Ana" to "Hola", "Ana" to "¿Vienes?")))
        post(posted(chat("Ana" to "Hola", "Ana" to "¿Vienes?", "Ana" to "Contesta", null to "Voy")))
        assertEquals(listOf("Hola", "¿Vienes?"), shown())
        assertEquals("todos sustituyen al mismo en el PC", 1, core.sent.filterIsInstance<CoreCommand.Alert>().map { it.key }.distinct().size)
        listener.onNotificationRemoved(old, ranked())
        until("que se retire") { core.last<CoreCommand.AlertGone>() == CoreCommand.AlertGone("pc", alertKey(old.key)) }
    }

    /** Android la enlaza al dar el permiso y en cada arranque, se quieran o no: así no despierta a Slipcast con cada una. */
    @Test
    fun sin_encenderlas_el_oyente_se_suelta_y_no_lee_nada() {
        connect(on = false)
        assertEquals(1, shadow.unbindRequestCount)
        post(posted(plain().build()))
        assertEquals(emptyList<String>(), shown())
        // Un ayudante no las manda.
        parts.alerts = null
        listener.onListenerConnected()
        assertEquals(2, shadow.unbindRequestCount)
    }

    @Test
    fun encenderlas_y_apagarlas_enlaza_y_suelta_el_oyente() {
        connect()
        val before = ShadowNotificationListenerService.getRebindRequestCount()
        AlertListener.follow(app, on = true)
        assertEquals(before + 1, ShadowNotificationListenerService.getRebindRequestCount())
        AlertListener.follow(app, on = false)
        assertEquals(1, shadow.unbindRequestCount)
        listener.onListenerDisconnected()
        AlertListener.follow(app, on = false)
        assertEquals("ya no hay a quién soltar", 1, shadow.unbindRequestCount)
    }

    /** Aparece con el celular dormido, y Android solo lo despierta un instante. */
    @Test
    fun el_celular_sigue_despierto_hasta_que_el_pc_la_confirma() {
        connect()
        fun held() = ShadowPowerManager.getLatestWakeLock()?.takeIf { it.isHeld }
        assertNull(held())
        val new = posted(plain().build())
        post(new)
        assertNotNull(held())
        parts.alerts!!.on(CoreEvent.AlertEnded("pc", alertKey(new.key), ok = true))
        until("que pueda dormir") { held() == null }
    }
}
