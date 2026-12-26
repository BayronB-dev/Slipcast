package dev.mirror.app.share

import android.Manifest.permission.POST_NOTIFICATIONS
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.ClipData
import android.content.ComponentName
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_DENIED
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.content.pm.ProviderInfo
import android.content.res.AssetFileDescriptor
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.os.ParcelFileDescriptor.AutoCloseInputStream
import android.provider.OpenableColumns
import android.provider.Settings
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityManager
import android.webkit.MimeTypeMap
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import dev.mirror.app.MainActivity
import dev.mirror.app.core.CannotLoad
import dev.mirror.app.core.Cargo
import dev.mirror.app.core.Codec
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.Delivery
import dev.mirror.app.core.DeviceKind
import dev.mirror.app.core.DisconnectReason
import dev.mirror.app.core.HostState
import dev.mirror.app.core.MAX_SHARED_TEXT
import dev.mirror.app.core.Peer
import dev.mirror.app.core.Reachability
import dev.mirror.app.core.SendEnd
import dev.mirror.app.core.SendProblem
import dev.mirror.app.core.SendStep
import dev.mirror.app.core.SessionWant
import dev.mirror.app.service.FakeDisplayInfo
import dev.mirror.app.service.MirrorService
import dev.mirror.app.service.Notices
import dev.mirror.app.service.ServiceApp
import dev.mirror.app.service.ServiceBench
import java.io.File
import java.io.FileNotFoundException
import java.time.Duration
import java.time.LocalDateTime
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer

/** Compartir desde otra app, de principio a fin: lo que se acepta de ella, la hoja y los avisos. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31, 36], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class CompartirEnVivo : ServiceBench() {
    @get:Rule val folder = TemporaryFolder()
    private val scope = CoroutineScope(Dispatchers.Main)
    private var open: ActivityController<ShareActivity>? = null
    private val sheet get() = checkNotNull(open).get()

    @Before
    fun otherApp() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(8))
        OtherApp.files.clear()
        Robolectric.buildContentProvider(OtherApp::class.java).create("otra.app")
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("jpg", "image/jpeg")
        // Lo que hace la app al nacer.
        SendNotices(Notices(app), parts.sender, scope)
    }

    @After
    fun closeSheet() {
        open?.run { if (!get().isDestroyed) pause().stop().destroy() }
        scope.cancel()
        pass(200)
    }

    /** [whole]: es un archivo suelto, y no algo que haya que copiar antes. */
    private fun photo(id: String, content: String = "contenido de $id", name: String? = "$id.jpg", whole: Boolean = true): Uri {
        OtherApp.files[id] = OtherApp.Entry(folder.newFile().apply { writeText(if (whole) content else OtherApp.WRAPPING + content) }, name, whole)
        return Uri.parse("content://otra.app/$id")
    }

    private fun one(uri: Uri): Intent = Intent(Intent.ACTION_SEND).setType("*/*").putExtra(Intent.EXTRA_STREAM, uri)
    private fun many(vararg uris: Uri): Intent =
        Intent(Intent.ACTION_SEND_MULTIPLE).setType("*/*").putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris.toList()))
    private fun words(text: String): Intent = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)

    private fun Cargo.contents(): List<String> = runBlocking {
        open()
        files.indices.map { index ->
            load(index).use { loaded ->
                loaded.handTo(core, "pc", index.toLong(), files[index])
                val shared = core.shared.getValue(index.toLong())
                assertEquals(shared.size, loaded.size)
                AutoCloseInputStream(shared.file).use { it.readBytes().decodeToString() }
            }
        }
    }

    // --- Lo que se acepta de otra app ---

    @Test
    fun los_archivos_llevan_el_nombre_que_les_da_su_app() {
        val cargo = cargoOf(app, many(photo("a", name = "Foto año.jpg"), photo("b", name = "../../b.pdf"), photo("c", name = null), photo("d", name = "sin nombre")))!!
        assertEquals(listOf("Foto año.jpg", "b.pdf", "c.jpg", "sin nombre.jpg"), cargo.files)
        assertNull(cargo.text)
        assertEquals(listOf("a", "b", "c", "d").map { "contenido de $it" }, cargo.contents())
    }

    /** Con lo que hay tras un punto cualquiera, Windows no sabría con qué abrirlo. */
    @Test
    fun un_punto_en_el_nombre_no_es_una_extension() {
        val names = listOf("Acta 26.12.2026", "Sr. Pérez", "Contrato v1.2 final", "Informe.", "año.niño", "copia.TAR.GZ", "canción.mp3", "modelo.blend", "copia.7z")
        val cargo = cargoOf(app, many(*names.mapIndexed { n, name -> photo("$n", name = name) }.toTypedArray()))!!
        val said = listOf("Acta 26.12.2026.jpg", "Sr. Pérez.jpg", "Contrato v1.2 final.jpg", "Informe.jpg", "año.niño.jpg", "copia.TAR.GZ", "canción.mp3", "modelo.blend", "copia.7z")
        assertEquals(said, cargo.files)
        // De unos bytes cualesquiera no se sabe nada: «.bin» no ayudaría a nadie.
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("bin", "application/octet-stream")
        val bytes = photo("datos", name = "datos 1.2").also { OtherApp.files.getValue("datos").type = "application/octet-stream" }
        assertEquals(listOf("datos 1.2"), cargoOf(app, one(bytes))!!.files)
    }

    /** Un documento de Google no es ningún archivo: su app lo entrega convertido en otra cosa, si se le dice en cuál. */
    @Test
    fun lo_que_solo_existe_en_la_nube_llega_convertido_y_con_su_extension() {
        for ((extension, type) in listOf("pdf" to "application/pdf", "txt" to "text/plain")) shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping(extension, type)
        fun document(id: String, name: String, vararg types: String) = photo(id, name = name).also {
            OtherApp.files.getValue(id).run {
                type = "application/vnd.google-apps.document"
                converts = types.toList()
            }
        }
        val cargo = cargoOf(app, many(document("a", "Acta", "text/plain", "application/pdf"), document("b", "notas.txt", "text/plain"), document("c", "plan.v2", "application/pdf")))!!
        val contents = cargo.contents()
        assertEquals(listOf("a como application/pdf", "b como text/plain", "c como application/pdf"), contents)
        assertEquals(listOf("Acta.pdf", "notas.txt", "plan.v2.pdf"), core.shared.values.map { it.name })
        val nothing = cargoOf(app, one(document("d", "Dibujo")))!!
        runBlocking { nothing.open() }
        assertEquals(SendProblem.UNREADABLE, assertCannot { nothing.load(0) })
    }

    @Test
    fun el_mismo_archivo_dos_veces_es_uno_y_vale_lo_que_venga_como_copiado() {
        val a = photo("a")
        assertEquals(listOf("a.jpg"), cargoOf(app, many(a, a))!!.files)
        val clip = Intent(Intent.ACTION_SEND).apply { clipData = ClipData.newRawUri(null, a) }
        assertEquals(listOf("a.jpg"), cargoOf(app, clip)!!.files)
    }

    /** Así comparte Chrome una página: la foto es solo para enseñarla al elegir la app. */
    @Test
    fun de_un_enlace_con_miniatura_se_envia_el_enlace() {
        val page = words("https://ejemplo.com/a").apply { clipData = ClipData.newRawUri(null, photo("miniatura")) }
        assertEquals("https://ejemplo.com/a", cargoOf(app, page)!!.text)
        // Con un archivo de verdad, el texto es el pie de foto.
        assertEquals(listOf("a.jpg"), cargoOf(app, one(photo("a")).putExtra(Intent.EXTRA_TEXT, "Mira"))!!.files)
    }

    /** Con una ruta o con algo suyo, otra app le haría enviar lo que solo puede leer Slipcast. */
    @Test
    fun no_acepta_rutas_ni_direcciones_de_la_propia_slipcast() {
        val secret = File(app.filesDir, "identidad").apply { writeText("secreto") }
        val own = "${app.packageName}.propio"
        Robolectric.buildContentProvider(OtherApp::class.java).create(own)
        shadowOf(app.packageManager).addOrUpdateProvider(
            ProviderInfo().apply {
                authority = own
                packageName = app.packageName
                name = "dev.mirror.app.Propio"
                applicationInfo = app.applicationInfo
            },
        )
        val bad = listOf(Uri.fromFile(secret), Uri.parse(secret.path), Uri.parse("content://$own/a"), Uri.parse("content://0@$own/a"), Uri.parse("content:///a"))
        for (uri in bad) assertNull("$uri", cargoOf(app, one(uri)))
        val mixed = cargoOf(app, many(bad[0], photo("a")))!!
        assertEquals("se cuenta, para que nadie crea que llegó", 2, mixed.files.size)
        runBlocking { mixed.open() }
        assertEquals(SendProblem.UNREADABLE, assertCannot { mixed.load(0) })
        assertEquals("contenido de a".length.toLong(), runBlocking { mixed.load(1) }.use { it.size })
    }

    private fun assertCannot(load: suspend () -> Any): SendProblem? = runBlocking {
        try {
            load()
            null
        } catch (e: CannotLoad) {
            e.why
        }
    }

    @Test
    fun lo_que_no_trae_nada_no_se_envia() {
        assertNull(cargoOf(app, words("  \n")))
        assertNull(cargoOf(app, Intent(Intent.ACTION_SEND)))
        assertNull(cargoOf(app, Intent(Intent.ACTION_VIEW, photo("a"))))
        assertNull("lo que la otra app metió no existe aquí", cargoOf(app, Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, "no es una dirección")))
    }

    /** Lo que llega poco a poco, como lo que está en la nube, va por el mismo camino. */
    @Test
    fun lo_que_no_es_un_archivo_suelto_se_copia_antes_y_la_copia_se_borra() {
        val content = "lo que vaya llegando ".repeat(20_000)
        val cargo = cargoOf(app, one(photo("nube", content, whole = false)))!!
        runBlocking { cargo.open() }
        val loaded = runBlocking { cargo.load(0) }
        assertEquals(content.length.toLong(), loaded.size)
        fun copies() = File(app.cacheDir, "envios").list().orEmpty().toList()
        assertEquals(1, copies().size)
        loaded.handTo(core, "pc", 1, "nube.jpg")
        assertEquals(content, AutoCloseInputStream(core.shared.getValue(1).file).use { it.readBytes().decodeToString() })
        loaded.close()
        assertEquals(emptyList<String>(), copies())
    }

    @Test
    fun sin_sitio_para_la_copia_se_dice() {
        val uri = photo("nube", "x".repeat(9_000_000), whole = false)
        // Se acaba mientras se copia, y no por culpa de este archivo.
        var asked = 0
        val cargo = SharedFiles(app, listOf(Source(uri, "a")), folder.newFolder()) { if (asked++ == 0) 200_000_000 else 50_000_000 }
        runBlocking { cargo.open() }
        assertEquals(SendProblem.NO_SPACE_HERE, assertCannot { cargo.load(0) })
        assertEquals(emptyList<String>(), folder.root.walk().filter { it.name.startsWith("envio") }.map { it.name }.toList())
    }

    @Test
    fun los_que_no_se_pueden_abrir_no_estorban_a_los_demas() {
        val gone = photo("a").also { OtherApp.files.getValue("a").file.delete() }
        val cargo = cargoOf(app, many(gone, photo("b")))!!
        runBlocking { cargo.open() }
        assertEquals(SendProblem.UNREADABLE, assertCannot { cargo.load(0) })
        assertNull(assertCannot { cargo.load(1).close() })
        assertEquals("y una vez cerrado, tampoco", SendProblem.UNREADABLE, assertCannot { cargo.run { close(); load(1) } })
    }

    @Test
    fun un_texto_largo_va_como_archivo() {
        val short = cargoOf(app, words("¿Vienes? 🙂"))!!
        assertEquals("¿Vienes? 🙂" to emptyList<String>(), short.text to short.files)
        assertEquals("a".repeat(MAX_SHARED_TEXT), cargoOf(app, words("a".repeat(MAX_SHARED_TEXT)))!!.text)
        assertEquals("media letra no rompe el envío", "a?", cargoOf(app, words("a\uD83D"))!!.text)
        // Cuentan los bytes, no las letras.
        val long = "ñ".repeat(MAX_SHARED_TEXT / 2 + 1)
        val cargo = cargoOf(app, words(long), LocalDateTime.of(2026, 12, 26, 5, 55))!!
        assertEquals(null to listOf("Texto 2026-12-26 05.55.txt"), cargo.text to cargo.files)
        assertEquals(listOf(long), cargo.contents())
        val several = Intent(Intent.ACTION_SEND_MULTIPLE).putCharSequenceArrayListExtra(Intent.EXTRA_TEXT, arrayListOf("uno", "dos"))
        assertEquals("uno\ndos", cargoOf(app, several)!!.text)
    }

    @Test
    fun los_nombres_largos_y_los_textos_se_leen_en_la_hoja() {
        assertEquals("WhatsApp Image 2026…55.12.jpeg", shortName("WhatsApp Image 2026-12-26 at 05.55.12.jpeg"))
        assertEquals("foto.jpg", shortName("foto.jpg"))
        fun said(text: String) = whatOf(emptyList(), text).run { read(app) to more!!.read(app) }
        assertEquals("ejemplo.com" to "Enlace", said(" https://www.ejemplo.com/una/ruta?larga=1 "))
        assertEquals("Mira esto: https://ejemplo.com/a" to "Texto", said("Mira esto:\nhttps://ejemplo.com/a"))
        val (excerpt, _) = said("una palabra y otra ".repeat(5_000))
        assertTrue(excerpt, excerpt.length <= 81 && excerpt.endsWith("…"))
    }

    // --- La hoja ---

    private fun share(intent: Intent) {
        open = Robolectric.buildActivity(ShareActivity::class.java, intent.setComponent(ComponentName(app, ShareActivity::class.java)))
        open!!.create().start().resume().visible()
        pass(400)
    }

    private fun views(from: View = sheet.window.decorView): Sequence<View> = sequence {
        yield(from)
        if (from is ViewGroup) for (i in 0 until from.childCount) yieldAll(views(from.getChildAt(i)))
    }

    private fun nodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return views().filterIsInstance<RootForTest>().flatMap { all(it.semanticsOwner.rootSemanticsNode) }.toList()
    }

    private val SemanticsNode.words get() = config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty()
    private fun shown(): List<String> = nodes().flatMap { it.words }
    private fun says(text: String) = until("que diga «$text», y dice ${shown()}") { text in shown() }
    private fun press(label: String) {
        until("el botón «$label»") { nodes().any { label in it.words && it.config.getOrNull(SemanticsActions.OnClick) != null } }
        nodes().first { label in it.words && it.config.getOrNull(SemanticsActions.OnClick) != null }.config[SemanticsActions.OnClick].action!!()
        pass(100)
    }

    private fun closed() = until("que se cierre") { sheet.isFinishing }
    private fun connect() = arrive(CoreEvent.Connecting("pc", SessionWant()), CoreEvent.Connected("pc", home), CoreEvent.Presence("pc", Reachability.LOCAL, HOST))
    private fun mine() = notifications().filter { it.extras.getCharSequence(Notification.EXTRA_TITLE)?.contains("PC de la sala") == true && "Disponible" !in it.title }

    @Test
    fun con_un_solo_pc_sale_directo_y_se_ve_llegar() {
        share(many(photo("a", "aaaa"), photo("b", "bbbb")))
        says("Enviando a PC de la sala")
        assertEquals(listOf(CoreCommand.Connect("pc", SessionWant()), CoreCommand.Probe("pc")), core.sent.filter { it is CoreCommand.Connect || it is CoreCommand.Probe })
        assertTrue("2 archivos" in shown() && "Conectando" in shown())
        assertTrue("un lector de pantalla no encuentra botones sin nombre", nodes().filter { it.config.getOrNull(SemanticsActions.OnClick) != null }.all { it.words.isNotEmpty() })
        connect()
        until("los dos archivos") { core.shared.size == 2 }
        arrive(CoreEvent.SendProgress("pc", 1, 0, 4), CoreEvent.SendProgress("pc", 1, 2, 4))
        says("25\u00A0%")
        assertTrue("${shown()}", "a.jpg" in shown() && "1 de 2" in shown())
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.SENT), CoreEvent.SendProgress("pc", 2, 0, 4))
        says("b.jpg")
        assertTrue("con la hoja delante no hace falta un aviso", mine().isEmpty())
        arrive(CoreEvent.SendEnded("pc", 2, SendEnd.SENT))
        says("Enviado a PC de la sala")
        assertTrue("Están en Descargas, carpeta Slipcast." in shown())
        // Nadie tiene que cerrarla, y no queda nada por ahí.
        skip(4)
        closed()
        assertTrue(parts.sender.state.value.isEmpty() && mine().isEmpty())
    }

    /** Quien la oye necesita su tiempo, y su botón de cerrar. */
    @Test
    fun con_un_lector_de_pantalla_no_se_cierra_sola() {
        shadowOf(app.getSystemService(AccessibilityManager::class.java)).setTouchExplorationEnabled(true)
        share(words("hola"))
        connect()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.SENT))
        says("Copiado en PC de la sala")
        skip(30)
        assertFalse(sheet.isFinishing)
        press("Listo")
        closed()
    }

    @Test
    fun atras_la_cierra_y_sigue_enviandose() {
        share(one(photo("a", "aaaa")))
        connect()
        sheet.onBackPressedDispatcher.onBackPressed()
        closed()
        assertFalse(parts.sender.state.value.values.single().step.over)
        assertNull(core.last<CoreCommand.CancelSend>())
    }

    @Test
    fun se_puede_ocultar_y_sigue_en_un_aviso_hasta_que_llega() {
        startService()
        share(one(photo("a", "aaaa")))
        connect()
        arrive(CoreEvent.SendProgress("pc", 1, 2, 4))
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()
        until("el aviso") { mine().size == 1 }
        val notice = mine().single()
        assertEquals("Enviando a PC de la sala" to "a.jpg", notice.title to notice.text)
        assertEquals(50, notice.extras.getInt(Notification.EXTRA_PROGRESS))
        assertTrue(notice.flags and Notification.FLAG_ONGOING_EVENT != 0)

        // Al tocarlo vuelve la hoja, y el aviso sobra.
        share(shadowOf(notice.contentIntent).savedIntent)
        says("a.jpg")
        until("que se retire") { mine().isEmpty() }
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.SENT))
        until("el final") { mine().singleOrNull()?.title == "Enviado a PC de la sala" }
        assertEquals("Está en Descargas, carpeta Slipcast.", mine().single().text)
        until("que no quede nada") { parts.sender.state.value.isEmpty() }
        pass(1_500)
        assertEquals("ese aviso se queda", 1, mine().size)
    }

    @Test
    fun cancelar_desde_el_aviso_lo_detiene() {
        startService()
        share(one(photo("a", "aaaa")))
        connect()
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()
        until("el aviso") { mine().size == 1 }
        val action = mine().single().actions.single()
        assertEquals("Cancelar", action.title)
        service.get().onStartCommand(shadowOf(action.actionIntent).savedIntent, 0, 3)
        until("que se retire") { mine().isEmpty() }
        assertEquals(CoreCommand.CancelSend(1), core.last<CoreCommand.CancelSend>())
        assertTrue(parts.sender.state.value.isEmpty())
    }

    @Test
    fun cancelar_en_la_hoja_la_cierra() {
        share(one(photo("a")))
        connect()
        press("Cancelar")
        closed()
        assertEquals(CoreCommand.CancelSend(1), core.last<CoreCommand.CancelSend>())
        pass(1_000)
        assertTrue(mine().isEmpty())
    }

    @Test
    fun si_no_llega_se_explica_y_se_puede_repetir() {
        share(one(photo("a", "aaaa")))
        arrive(CoreEvent.Connecting("pc", SessionWant()), CoreEvent.Disconnected("pc", DisconnectReason.UNREACHABLE))
        says("No se pudo enviar a PC de la sala")
        assertTrue("PC de la sala no responde. Comprueba que esté encendido y conectado." in shown())
        press("Reintentar")
        says("Enviando a PC de la sala")
        connect()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.NOBODY_THERE))
        says("Nadie ha iniciado sesión en Windows. Entra con tu cuenta en PC de la sala y vuelve a intentarlo.")
        press("Cerrar")
        closed()
        assertTrue("leído y cerrado, no queda nada", parts.sender.state.value.isEmpty())
    }

    /** El mismo motivo del PC no es lo mismo para un archivo que para el portapapeles. */
    @Test
    fun de_un_texto_que_no_se_pudo_copiar_no_se_habla_de_carpetas() {
        share(words("hola"))
        connect()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.CANNOT_WRITE))
        says("Windows no dejó copiarlo. Espera un momento y vuelve a intentarlo.")
        press("Reintentar")
        until("que lo repita") { core.last<CoreCommand.SendText>()?.id == 2L }
        arrive(CoreEvent.SendEnded("pc", 2, SendEnd.SENT))
        says("Pégalo donde quieras.")
    }

    /** Falló con la hoja cerrada: el aviso lleva a donde se puede repetir, y apartarlo es olvidarlo. */
    @Test
    fun lo_que_falla_sin_nadie_delante_se_queda_en_el_aviso() {
        startService()
        share(one(photo("a", "aaaa")))
        connect()
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.NO_SPACE))
        until("el aviso") { mine().singleOrNull()?.title == "No se pudo enviar a PC de la sala" }
        val notice = mine().single()
        assertEquals("No queda espacio en PC de la sala. Libera un poco y vuelve a intentarlo.", notice.text)
        assertTrue("se puede apartar", notice.flags and Notification.FLAG_ONGOING_EVENT == 0)
        share(shadowOf(notice.contentIntent).savedIntent)
        press("Reintentar")
        until("que lo repita") { 2L in core.shared }
        press("Ocultar")
        open!!.pause().stop().destroy()
        arrive(CoreEvent.SendEnded("pc", 2, SendEnd.NO_SPACE))
        until("otra vez el aviso") { mine().singleOrNull()?.deleteIntent != null }
        service.get().onStartCommand(shadowOf(mine().single().deleteIntent).savedIntent, 0, 3)
        assertTrue(parts.sender.state.value.isEmpty())
    }

    @Test
    fun con_varios_pc_se_pregunta_y_el_ultimo_va_el_primero() {
        val office = Peer("despacho", DeviceKind.PC, "Despacho-PC")
        val tv = Peer("tele", DeviceKind.WATCHER, "Televisor", via = "pc")
        parts.peers.value += listOf(office, tv)
        share(words("https://ejemplo.com/a"))
        says("¿A qué PC?")
        assertTrue("${shown()}", "ejemplo.com" in shown() && "Televisor" !in shown())
        assertFalse("aún no se usó ninguno", "El último que usaste" in shown())
        assertNull("nada sale hasta que se elige", core.last<CoreCommand.Connect>())
        press("Despacho-PC")
        says("Enviando a Despacho-PC")
        assertEquals("despacho", core.last<CoreCommand.Connect>()!!.peer)
        arrive(CoreEvent.Connected("despacho", home), CoreEvent.Presence("despacho", Reachability.LOCAL, HOST), CoreEvent.SendEnded("despacho", 1, SendEnd.SENT))
        says("Copiado en Despacho-PC")
        press("Listo")
        closed()
        open!!.pause().stop().destroy()

        share(words("otra cosa"))
        says("¿A qué PC?")
        val names = shown().filter { it == "Despacho-PC" || it == "PC de la sala" }
        assertEquals(listOf("Despacho-PC", "PC de la sala"), names)
        assertTrue("El último que usaste" in shown())
        press("Cancelar")
        closed()
        assertTrue(parts.sender.state.value.isEmpty())
    }

    @Test
    fun sin_ningun_pc_lo_dice_y_abre_slipcast() {
        parts.peers.value = emptyList()
        share(one(photo("a")))
        says("Todavía no has unido ningún PC")
        press("Abrir Slipcast")
        until("que se abra") { shadowOf(app).peekNextStartedActivity()?.component?.className == MainActivity::class.java.name }
        closed()
    }

    @Test
    fun lo_que_no_se_puede_enviar_se_dice() {
        share(one(Uri.parse("file:///data/user/0/com.getslipcast.app/files/identidad")))
        says("Esto no se puede enviar")
        press("Entendido")
        closed()
        assertNull(core.last<CoreCommand.Connect>())
    }

    /** Algo que la otra app tarda en entregar: hasta que se complete lo que devuelve, no termina de abrirse. */
    private fun slowly(vararg uris: Uri): Pair<Int, CompletableDeferred<Unit>> {
        val gate = CompletableDeferred<Unit>()
        val real = cargoOf(app, many(*uris))!!
        val cargo = object : Cargo by real {
            override suspend fun open() {
                gate.await()
                real.open()
            }
        }
        return parts.sender.send(parts.peers.value.single(), cargo) to gate
    }

    /** Una ventana invisible encima de la otra app se quedaría con los toques, y Android la daría por colgada al pulsar Atrás. */
    @Test
    fun ocultarla_mientras_se_abren_los_archivos_la_cierra_de_verdad() {
        startService()
        val uri = photo("a", "aaaa")
        val (id, gate) = slowly(uri)
        share(ShareActivity.follow(app, id))
        says("Preparando")
        assertEquals("para leerlo sin la hoja", setOf(uri), app.lent)
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()
        until("el aviso") { mine().singleOrNull()?.title == "Enviando a PC de la sala" }
        gate.complete(Unit)
        connect()
        until("que se envíe") { core.shared.size == 1 }
        assertEquals("con el archivo abierto ya no hace falta", emptySet<Uri>(), app.lent)
        assertNotNull(parts.sender.state.value[id])
    }

    @Test
    fun si_la_otra_app_no_deja_prestarlo_la_hoja_espera_a_tenerlo() {
        app.lends = false
        val (id, gate) = slowly(photo("a", "aaaa"))
        share(ShareActivity.follow(app, id))
        says("Esperando a que la otra app entregue el archivo.")
        assertTrue("${shown()}", "Cancelar" in shown() && "Ocultar" !in shown())
        sheet.onBackPressedDispatcher.onBackPressed()
        pass(600)
        assertFalse("se llevaría el permiso", sheet.isFinishing)
        gate.complete(Unit)
        press("Ocultar")
        closed()
        assertNotNull("y sigue enviándose", parts.sender.state.value[id])
    }

    @Test
    fun si_no_se_elige_ningun_pc_no_se_queda_con_el_permiso() {
        parts.peers.value += Peer("despacho", DeviceKind.PC, "Despacho-PC")
        val uris = arrayOf(photo("a"), photo("b"))
        share(many(*uris))
        says("¿A qué PC?")
        assertEquals(uris.toSet(), app.lent)
        press("Cancelar")
        // Un toque de última hora, mientras se va, no lo envía.
        press("Despacho-PC")
        closed()
        open!!.pause().stop().destroy()
        assertEquals(emptySet<Uri>(), app.lent)
        assertTrue(parts.sender.state.value.isEmpty())
    }

    // --- Sin permiso para enviar avisos ---

    private fun allowNotices(yes: Boolean) = shadowOf(app.getSystemService(NotificationManager::class.java)).setNotificationsEnabled(yes)
    private fun asked() = shadowOf(sheet).lastRequestedPermission?.requestedPermissions?.toList().orEmpty()

    /** La persona contesta a la pregunta de Android. */
    private fun answer(yes: Boolean) {
        allowNotices(yes)
        shadowOf(app.packageManager).setShouldShowRequestPermissionRationale(POST_NOTIFICATIONS, !yes)
        sheet.onRequestPermissionsResult(1, arrayOf(POST_NOTIFICATIONS), intArrayOf(if (yes) PERMISSION_GRANTED else PERMISSION_DENIED))
        pass(100)
    }

    /** Quien solo comparte no pasa por Permisos, y es el único sitio donde se pedían. */
    @Test @Config(sdk = [36])
    fun el_permiso_de_avisos_se_pide_una_vez_y_cuando_ya_se_esta_enviando() {
        allowNotices(false)
        share(one(photo("a", "aaaa")))
        says("Conectando")
        assertEquals("todavía no hay nada en marcha", emptyList<String>(), asked())
        connect()
        arrive(CoreEvent.SendProgress("pc", 1, 1, 4))
        assertEquals(listOf(POST_NOTIFICATIONS), asked())
        answer(yes = true)
        arrive(CoreEvent.SendProgress("pc", 1, 2, 4))
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()

        // Aunque después los apague en Android: ya se le preguntó.
        allowNotices(false)
        share(one(photo("b", "bbbb")))
        connect()
        arrive(CoreEvent.SendProgress("pc", 2, 1, 4))
        says("25\u00A0%")
        assertEquals(emptyList<String>(), asked())
    }

    @Test @Config(sdk = [36])
    fun al_ocultarla_antes_se_pregunta_entonces_y_se_oculta_al_contestar() {
        allowNotices(false)
        share(one(photo("a", "aaaa")))
        press("Ocultar")
        assertEquals(listOf(POST_NOTIFICATIONS), asked())
        pass(600)
        assertFalse("falta contestar", sheet.isFinishing)
        answer(yes = true)
        closed()
    }

    /** Si la persona los tiene apagados en Android, contesta solo y sin enseñar nada: llevarla a los ajustes la sacaría de lo que hace. */
    @Test @Config(sdk = [36])
    fun si_android_no_llega_a_preguntar_la_hoja_se_queda() {
        allowNotices(false)
        share(one(photo("a", "aaaa")))
        press("Ocultar")
        sheet.onRequestPermissionsResult(1, arrayOf(POST_NOTIFICATIONS), intArrayOf(PERMISSION_DENIED))
        says("Slipcast no puede avisarte cuando termine: deja esto abierto hasta entonces.")
        assertFalse(sheet.isFinishing)
        assertFalse(generateSequence { shadowOf(app).nextStartedActivity }.any { it.action == Settings.ACTION_APPLICATION_DETAILS_SETTINGS })
    }

    /** Se pueden apagar solo los de archivos, y entonces no hay nada que preguntar. */
    @Test
    fun con_solo_los_avisos_de_archivos_apagados_tampoco_se_puede_ocultar() {
        val channel = NotificationChannel("archivos", "Archivos", NotificationManager.IMPORTANCE_NONE)
        app.getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        share(one(photo("a", "aaaa")))
        connect()
        arrive(CoreEvent.SendProgress("pc", 1, 1, 4))
        says("Slipcast no puede avisarte cuando termine: deja esto abierto hasta entonces.")
        assertEquals(emptyList<String>(), asked())
    }

    /** Sin avisos, la hoja es lo único que puede contar cómo termina. */
    @Test
    fun sin_avisos_no_se_puede_ocultar_hasta_que_termine() {
        allowNotices(false)
        share(one(photo("a", "aaaa")))
        connect()
        arrive(CoreEvent.SendProgress("pc", 1, 1, 4))
        // En Android 12 no hay nada que preguntar: la persona los apagó.
        if (asked().isNotEmpty()) answer(yes = false)
        says("Slipcast no puede avisarte cuando termine: deja esto abierto hasta entonces.")
        assertTrue("${shown()}", "Cancelar" in shown() && "Ocultar" !in shown())
        sheet.onBackPressedDispatcher.onBackPressed()
        pass(600)
        assertFalse(sheet.isFinishing)
        // Se apaga la pantalla, y falla mientras tanto: al volver se lee en la hoja.
        open!!.pause().stop()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.NO_SPACE))
        pass(1_000)
        open!!.start().resume()
        says("No queda espacio en PC de la sala. Libera un poco y vuelve a intentarlo.")
        assertFalse("y se puede repetir", sheet.isFinishing || parts.sender.state.value.isEmpty())
        press("Cerrar")
        closed()
    }

    /** Nadie va a poder repetirlo: que no se queden abiertos los archivos ni ocupada su copia hasta que Slipcast se reinicie. */
    @Test
    fun lo_que_falla_sin_hoja_ni_avisos_se_suelta() {
        share(one(photo("nube", "x".repeat(50_000), whole = false)))
        connect()
        fun copies() = File(app.cacheDir, "envios").list().orEmpty().size
        until("la copia") { copies() == 1 }
        press("Ocultar")
        closed()
        open!!.pause().stop().destroy()
        allowNotices(false)
        // El núcleo suelta su parte antes de contarlo.
        core.shared.getValue(1).file.close()
        arrive(CoreEvent.SendEnded("pc", 1, SendEnd.NO_SPACE))
        until("que se suelte") { parts.sender.state.value.isEmpty() }
        assertEquals(0, copies())
    }

    @Test
    fun la_de_un_envio_que_ya_no_existe_se_cierra_sola() {
        share(ShareActivity.follow(app, 12345))
        closed()
    }

    /** Android cerró Slipcast a mitad: ese aviso ya no avanzaría, y si solo desapareciera parecería que llegó. */
    @Test
    fun al_volver_a_arrancar_se_dice_que_un_envio_se_quedo_a_medias() {
        val notices = Notices(app)
        val going = Delivery(77, "pc", "PC de la sala", listOf("a.jpg"), null, SendStep.Connecting)
        notices.sending(going)
        notices.sending(going.copy(id = 78, step = SendStep.Failed(SendProblem.CUT, 0, again = true)))
        assertEquals(2, mine().size)
        SendNotices(notices, parts.sender, scope)
        val cut = "Slipcast se cerró a mitad. Vuelve a compartirlo."
        val known = "Se cerró la conexión con PC de la sala. Vuelve a intentarlo."
        assertEquals("lo que ya se sabe se queda", setOf(cut, known), mine().map { it.text }.toSet())
        assertEquals(setOf("No se pudo enviar a PC de la sala"), mine().map { it.title }.toSet())
        val told = mine().single { it.text == cut }
        assertTrue("se puede apartar", told.flags and Notification.FLAG_ONGOING_EVENT == 0 && told.flags and Notification.FLAG_AUTO_CANCEL != 0)
        assertEquals("ya no hay hoja que abrir", MainActivity::class.java.name, shadowOf(told.contentIntent).savedIntent.component!!.className)
    }

    @Test
    fun arranca_el_servicio_que_mantiene_la_conexion() {
        share(one(photo("a")))
        assertEquals(MirrorService::class.java.name, shadowOf(app).nextStartedService.component!!.className)
    }

    /** Otra app, con lo que comparte. */
    class OtherApp : ContentProvider() {
        /** [converts]: no es un archivo, pero su app lo puede convertir a esto. */
        class Entry(val file: File, val name: String?, val whole: Boolean, var type: String = "image/jpeg", var converts: List<String>? = null)

        override fun onCreate() = true
        private fun entry(uri: Uri) = files[uri.lastPathSegment] ?: throw FileNotFoundException()

        override fun query(uri: Uri, columns: Array<out String>?, where: String?, args: Array<out String>?, order: String?): Cursor =
            MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf(entry(uri).name)) }

        override fun getType(uri: Uri) = files[uri.lastPathSegment]?.type ?: "image/jpeg"
        override fun getStreamTypes(uri: Uri, filter: String) = entry(uri).run { converts ?: listOf(type) }.toTypedArray()

        /** Como los proveedores de documentos: «lo que sea» es pedirlo sin convertir. */
        override fun openTypedAssetFile(uri: Uri, filter: String, options: Bundle?): AssetFileDescriptor {
            if (filter == "*/*" || filter == entry(uri).type) return openAssetFile(uri, "r")
            if (filter !in entry(uri).converts.orEmpty()) throw FileNotFoundException("a eso no se puede convertir")
            val made = File.createTempFile("convertido", null, entry(uri).file.parentFile).apply { writeText("${uri.lastPathSegment} como $filter") }
            return AssetFileDescriptor(ParcelFileDescriptor.open(made, ParcelFileDescriptor.MODE_READ_ONLY), 0, AssetFileDescriptor.UNKNOWN_LENGTH)
        }

        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
            return ParcelFileDescriptor.open(entry(uri).file, ParcelFileDescriptor.MODE_READ_ONLY)
        }

        /** Las tuberías de aquí son archivos. Lo que está dentro de otro archivo también hay que copiarlo antes. */
        override fun openAssetFile(uri: Uri, mode: String): AssetFileDescriptor {
            if (entry(uri).converts != null) throw UnsupportedOperationException("no es un archivo")
            val file = openFile(uri, mode)
            val inside = if (entry(uri).whole) 0 else WRAPPING.length.toLong()
            return AssetFileDescriptor(file, inside, if (inside == 0L) AssetFileDescriptor.UNKNOWN_LENGTH else file.statSize - inside)
        }

        override fun insert(uri: Uri, values: ContentValues?) = null
        override fun update(uri: Uri, values: ContentValues?, where: String?, args: Array<out String>?) = 0
        override fun delete(uri: Uri, where: String?, args: Array<out String>?) = 0

        companion object {
            const val WRAPPING = "envoltorio"
            val files = HashMap<String, Entry>()
        }
    }

    private companion object {
        val HOST = HostState(DeviceKind.PC, "PC de la sala", "0.5.0", true, false, false, emptyList(), true, true, listOf(Codec.H264))
    }
}
