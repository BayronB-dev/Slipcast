package dev.mirror.app

import android.app.Notification
import android.content.Intent
import androidx.compose.ui.semantics.SemanticsProperties
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PcStatus
import dev.mirror.app.core.PhoneNotice
import dev.mirror.app.quick.QuickActivity
import dev.mirror.app.service.MirrorService
import dev.mirror.app.session.SessionActivity
import java.io.File
import java.nio.file.Files
import java.time.Duration
import kotlin.concurrent.thread
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer

/**
 * La app tal como la ve quien la usa: se abre, se lee lo que hay en pantalla y se toca. Detrás están el núcleo
 * nativo y un PC de prueba, como en [HistoriasCompletas].
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = MirrorApp::class, sdk = [31], qualifiers = "es-w411dp-h937dp-420dpi")
class HistoriasCompletasDeLasPantallas : HistoriasConPantalla() {
    /** Lo que se abrió desde la pantalla principal, esperando a que se coloque y pregunte. */
    private fun opened(limitMs: Long): Intent? {
        val end = System.nanoTime() + limitMs * 1_000_000
        while (System.nanoTime() < end) {
            shadowOf(main!!.get()).nextStartedActivity?.let { return it }
            show(80)
        }
        return null
    }

    private fun assertEnters(peer: String, session: Intent?) =
        assertEquals(SessionActivity::class.java.name to peer, session?.component?.className to session?.getStringExtra(SessionActivity.EXTRA_PEER))

    // --- La primera vez ---

    /** Desde abrir la app recién instalada hasta entrar al PC, con la pantalla de unir ya abierta en él. */
    @Test
    fun la_primera_vez_de_cerca_bastan_dos_toques() {
        startService()
        val computer = Computer("Despacho-PC")
        computer.order("windows calla")
        computer.invite()
        open()
        see("Une tu PC con tu celular")
        see("En el PC, abre Slipcast y elige «Unir sin cable» o «Añadir dispositivo».")
        appears(computer.near("Despacho-PC"))
        see("Despacho-PC está en tu red.")
        press("Unir con Despacho-PC")
        see("Escribe este número en Despacho-PC")
        val number = number()
        see(number.toList().joinToString(", "))
        // En el PC se escribe mal, y después bien.
        computer.order("cifras ${mistaken(number)}")
        see("No coincidió. Escríbelo otra vez.\nTe quedan 2 intentos.")
        computer.order("cifras $number")
        see("Falta aceptar en el PC")
        gone(number.toList().joinToString(", "))
        computer.order("windows si")
        see("Unidos")
        see("Despierto, en casa")
        press("Entrar")
        assertEnters(graph.peers.value.single().id, opened(500))
        assertEquals("toques en el celular", 2, touches)
        assertNull("en el inicio ya no se busca", graph.repository.nearby.value)
        show(800)
        assertNull("ese PC no puede manejar el celular: la accesibilidad no le hace falta", find(ACCESSIBILITY))
    }

    /** Lo que cambia es la cámara: el permiso de usarla lo pregunta Android, una sola vez. */
    @Test
    fun la_primera_vez_con_el_codigo_basta_con_leerlo_y_entrar() {
        startService()
        val computer = Computer("Despacho-PC")
        computer.order("windows calla")
        open()
        press("Escanear el código")
        see("Abre Slipcast en el PC, elige «Unir sin cable» o «Añadir dispositivo» y escanea el código.")
        // La cámara leyó esto.
        graph.repository.pair(computer.invite())
        see("Falta aceptar en el PC")
        gone("Abre Slipcast en el PC, elige «Unir sin cable» o «Añadir dispositivo» y escanea el código.")
        computer.order("windows si")
        see("Unidos")
        press("Entrar")
        assertEnters(graph.peers.value.single().id, opened(500))
        assertEquals("toques, sin contar el permiso de la cámara", 2, touches)
    }

    @Test
    fun la_app_de_la_bienvenida_al_olvido() {
        val computer = Computer()
        open(Intent())
        startService()
        see("Une tu PC con tu celular")
        press("Usar el cable USB")
        see("Unir con el cable USB")
        // Con la app abierta, el cable los une y se ve.
        byCable("dev.mirror.EMPAREJAR", computer.invite(cable = true))
        see("Unidos")
        gone("Unidos")
        see("Entrar")
        see("PC de la sala")
        see("Despierto, en casa")
        // Por cable van los dos permisos: ahora sí hace falta.
        see(ACCESSIBILITY)
        press("Entrar")
        assertEnters(graph.peers.value.single().id, opened(500))
        // Si el PC se despide, se sabe por qué calla.
        computer.order("apagarse")
        until("la despedida") { graph.repository.pc.value!!.status is PcStatus.Off }
        press("Ajustes")
        press("Olvidar PC de la sala")
        see("¿Olvidar PC de la sala?")
        press("Olvidar")
        until("olvidado") { graph.peers.value.isEmpty() }
        press("Volver")
        see("Une tu PC con tu celular")
        // Es la primera pantalla: no hay a dónde volver.
        gone("Volver")
        assertEquals(emptyList<String>(), peersAfterRestart())
    }

    // --- Arrepentirse y volver a probar ---

    @Test
    fun si_en_windows_se_dice_que_no_se_explica_y_se_puede_repetir() {
        startService()
        val computer = Computer()
        computer.order("windows no")
        computer.invite()
        open()
        until("que busque") { graph.repository.nearby.value != null }
        val near = computer.near("PC de la sala")
        fun join() {
            appears(near)
            press("Unir con PC de la sala")
            computer.order("cifras ${number()}")
        }
        join()
        see("No se aceptó en el PC. Inténtalo otra vez y pulsa Sí cuando Windows pregunte.")
        // Ir a otra pantalla es empezar de nuevo: lo que falló ya no viene al caso.
        press("Usar el cable USB")
        press("Volver")
        see("En el PC, abre Slipcast y elige «Unir sin cable» o «Añadir dispositivo».")
        assertNull(find("No se aceptó en el PC. Inténtalo otra vez y pulsa Sí cuando Windows pregunte."))
        computer.order("windows si")
        join()
        see("Unidos")
    }

    @Test
    fun cancelar_deja_la_pantalla_como_estaba_y_no_queda_nada_a_medias() {
        startService()
        val computer = Computer()
        computer.invite()
        open()
        appears(computer.near("PC de la sala"))
        press("Unir con PC de la sala")
        see("Escribe este número en PC de la sala")
        press("Cancelar")
        see("Unir con PC de la sala")
        assertEquals(Pairing.Idle, graph.repository.pairing.value)
        // El PC lo da por ido a los diez segundos, y vuelve a enseñar el código.
        val before = computer.count("Invite")
        until("que el PC lo note", 15_000) { computer.count("Invite") > before }
        assertEquals("nadie se unió", emptyList<String>(), graph.peers.value.map { it.id })
    }

    /** Quien llega segundo espera su turno, y se le dice a qué. El otro es el celular simulado. */
    @Test
    fun si_el_pc_atiende_antes_a_otro_celular_se_dice() {
        val sim = File(System.getenv("MIRROR_HOST").orEmpty()).resolveSibling("mirror-sim.exe")
        assumeTrue("falta mirror-sim", sim.exists())
        startService()
        val computer = Computer("Despacho-PC")
        computer.order("windows calla")
        val code = computer.invite()
        val folder = Files.createTempDirectory("mirror-otro").toFile()
        val other = ProcessBuilder(sim.path, "--datos", folder.path, "--unir", "--cerca", computer.near("").addr).redirectErrorStream(true).start()
        try {
            thread(isDaemon = true) { other.inputStream.readBytes() }
            until("que el PC pida el número del otro") { computer.count("PairingAsk") > 0 }
            open()
            press("Escanear el código")
            graph.repository.pair(code)
            see("Uniendo los dos equipos")
            // Si el PC callara, el núcleo ya se habría rendido.
            pass(11_000)
            assertEquals(Pairing.Joining, graph.repository.pairing.value)
            skip(5)
            see(BUSY)
            turn(LANDSCAPE)
            see(BUSY, limitMs = 3_000)
        } finally {
            other.destroy()
            other.waitFor()
            folder.deleteRecursively()
        }
        // El otro se fue: el PC lo nota a los diez segundos, y sigue con este.
        until("su turno", 20_000) { graph.repository.pairing.value == Pairing.Confirm }
        see("Falta aceptar en el PC")
        computer.order("windows si")
        see("Unidos")
    }

    /** Encender la radio cada segundo solo tiene sentido mientras se mira. */
    @Test
    fun busca_solo_con_la_pantalla_de_unir_o_la_camara_a_la_vista() {
        startService()
        fun looking() = graph.repository.nearby.value
        open()
        until("que busque") { looking()?.network == true }
        appears(NearPc("Despacho-PC", "192.168.1.10:47820"))
        press("Escanear el código")
        see("Unir con Despacho-PC sin código")
        press("Volver")
        see("Unir con Despacho-PC")
        press("Usar el cable USB")
        until("que pare") { looking() == null }
        press("Volver")
        until("que siga") { looking() != null }
        main!!.pause().stop()
        until("que pare con la app detrás") { looking() == null }
        main!!.restart().start().resume()
        until("que siga al volver") { looking() != null }
        leave()
        until("que pare al cerrarla") { looking() == null }
    }

    // --- Con otro PC ya unido ---

    @Test
    fun unir_otro_pc_desde_ajustes_acaba_en_el_inicio_con_el_nuevo() {
        startService()
        val home = Computer("PC de la sala")
        pair(home)
        val office = Computer("Oficina")
        office.invite()
        open()
        press("Ajustes")
        press("Unir otro PC")
        see("Une tu PC con tu celular")
        assertNotNull("se puede volver", find("Volver"))
        appears(office.near("Oficina"))
        press("Unir con Oficina")
        see("Escribe este número en Oficina")
        // Volver es arrepentirse de esta unión, con el gesto o con la flecha; hay que volver otra vez para salir.
        for (goBack in listOf(::swipeBack, { press("Volver") })) {
            goBack()
            assertEquals(Pairing.Idle, graph.repository.pairing.value)
            press("Unir con Oficina")
            see("Escribe este número en Oficina")
        }
        // Y si falla, al salir queda olvidado.
        press("Cancelar")
        press("Escanear el código")
        graph.repository.pair("SLIPCAST1:ABC")
        see("El código no se leyó completo. Acerca el celular a la pantalla.")
        press("Volver")
        assertEquals(Pairing.Idle, graph.repository.pairing.value)
        press("Unir otro PC")
        appears(office.near("Oficina"))
        press("Unir con Oficina")
        office.order("cifras ${number()}")
        see("Unidos")
        see("Entrar")
        see("Oficina")
        gone("Volver")
        assertEquals(2, graph.peers.value.size)
    }

    // --- Un PC sin permiso ---

    /** Por si Android no deja mostrar el aviso. */
    @Test
    fun la_pregunta_de_un_pc_sin_permiso_sale_en_cualquier_pantalla() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        assertEquals(emptySet<String>(), graph.allowed.value)
        open()
        press("Ajustes")
        computer.after("Connected") { computer.order("llamar") }
        computer.order("mirar")
        see("PC de la sala quiere ver y manejar este celular")
        shadowOf(app).clearStartedServices()
        press("No")
        assertNull("salió justo bajo el dedo: nadie lo leyó", shadowOf(app).peekNextStartedService())
        show(1_200)
        press("No")
        service().onStartCommand(shadowOf(app).nextStartedService, 0, 5)
        gone("PC de la sala quiere ver y manejar este celular")
        until("que el PC lo sepa") { computer.count("Ctl", "PermissionMissing") == 1 }
        assertEquals("«No» no se recuerda, pero tampoco da permiso", emptySet<String>(), graph.allowed.value)

        computer.order("mirar")
        see("PC de la sala quiere ver y manejar este celular")
        press("Permitir")
        assertEquals("tampoco vale para el sí", emptySet<String>(), graph.allowed.value)
        show(1_200)
        press("Permitir")
        gone("PC de la sala quiere ver y manejar este celular")
        assertEquals(setOf(peer), graph.allowed.value)
        assertEquals(emptySet<String>(), MirrorService.unanswered.value)
    }

    // --- Manejar también el celular, y ver sus notificaciones ---

    /** Unirse sin cable no da permiso ni lo pide a la fuerza: se ofrece, se consiente y se acaba donde se prepara. */
    @Test
    fun recien_unidos_se_ofrece_preparar_tambien_el_celular() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        open()
        see(CONTROL)
        press("Prepararlo")
        see("PC de la sala quiere ver y manejar este celular")
        assertEquals("todavía no", emptySet<String>(), graph.allowed.value)
        show(1_200)
        press("Permitir")
        assertEquals(setOf(peer), graph.allowed.value)
        see("Repararse solo")
        see("Activa Slipcast en Accesibilidad. Solo se usa para tocar y escribir cuando lo haces desde tu PC.")
        press("Volver")
        see("Entrar")
        gone(CONTROL)
        // Lo que le falte se sigue diciendo donde siempre.
        see(ACCESSIBILITY)
    }

    @Test
    fun a_quien_dice_que_no_quiere_manejarlo_no_se_le_vuelve_a_ofrecer() {
        startService()
        val computer = Computer()
        pair(computer)
        open()
        see(CONTROL)
        assertEquals("cerrar la app no es contestar", graph.peers.value.single().id, afterRestart().controlOffer.due.value)
        press("Ahora no")
        gone(CONTROL)
        assertEquals(emptySet<String>(), graph.allowed.value)
        assertNull("ni al volver a abrir la app", afterRestart().controlOffer.due.value)
    }

    /** Desde encenderlas en Ajustes hasta que el núcleo del PC recibe una. */
    @Test
    fun las_notificaciones_se_explican_se_permiten_y_llegan_al_pc() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        computer.order("version 0.5.0")
        open()
        press("Ajustes")
        press("Notificaciones en el PC")
        see("¿Ver en tu PC las notificaciones de este celular?")
        show(1_200)
        press("Continuar")
        // Solo van a quien puede ver este celular.
        see("PC de la sala quiere ver y manejar este celular")
        assertEquals(false, graph.settings.value.alerts)
        show(1_200)
        press("Permitir")
        assertEquals(setOf(peer) to true, graph.allowed.value to graph.settings.value.alerts)
        // Y falta que Android deje leerlas: es lo primero que se ve, aunque también falte lo demás.
        see("Para enseñar en tu PC las notificaciones de este celular.")

        val alerts = graph.alerts!!
        val hello = PhoneNotice("0|com.ejemplo|1|null|1", "com.ejemplo", "Mensajes", "Ana", "Hola")
        computer.after("Signal", "Alert") { alerts.posted { hello } }
        until("que el PC lo confirme") { events.any { it is CoreEvent.AlertEnded && it.ok } }
        computer.after("Signal", "AlertGone") { alerts.removed(hello.key) }
        assertEquals("nada de lo que dice sale en ningún registro", 0, computer.count("Signal", "Ana"))
        press("Volver")
        see("Qué apps avisan")
        press("Qué apps avisan")
        press("Mensajes")
        assertEquals(setOf("com.ejemplo"), graph.settings.value.mutedApps)
        press("Volver")
        see("Todas menos una")
        // Apagarlas no pregunta nada, y la segunda vez no se explican.
        press("Notificaciones en el PC")
        assertEquals(false, graph.settings.value.alerts)
        gone("Qué apps avisan")
        press("Notificaciones en el PC")
        assertEquals(true, graph.settings.value.alerts)
    }

    // --- Entrar al abrir ---

    @Test
    fun tras_entrar_tres_veces_se_ofrece_entrar_al_abrir_una_sola_vez() {
        startService()
        pair(Computer())
        open(Intent())
        repeat(3) {
            press("Entrar")
            assertNotNull(opened(500))
            assertNull("mientras se entra no debe moverse nada", find(OFFER))
            main!!.pause().stop().restart().start().resume()
            show(300)
        }
        see(OFFER)
        press("Activar")
        gone(OFFER)
        assertTrue(graph.settings.value.enterOnOpen)
    }

    /** Se queda en el inicio también después de que el PC conteste, que es cuando entraría. */
    private fun stays(why: String) {
        val heard = events.count { it is CoreEvent.Presence }
        graph.core.send(CoreCommand.Probe(graph.peers.value.single().id))
        until("que el PC conteste") { events.count { it is CoreEvent.Presence } > heard }
        assertNull(why, opened(500))
    }

    @Test
    fun entrar_al_abrir_solo_si_el_pc_contesta_y_solo_al_abrir() {
        startService()
        val computer = Computer()
        val peer = pair(computer)
        open()
        stays("de fábrica no entra sola")
        leave()

        graph.updateSettings { it.copy(enterOnOpen = true) }
        open(Intent())
        stays("la abrió el PC por el cable")
        leave()
        open(shadowOf(Robolectric.buildActivity(QuickActivity::class.java, Intent(QuickActivity.LOCK)).create().get()).nextStartedActivity)
        stays("se abrió para bloquear el PC, en el icono")
        leave()
        open()
        assertEnters(peer, checkNotNull(opened(4_000)) { "no entró" })
        // Al salir de la sesión se vuelve al inicio, y ahí se queda.
        main!!.pause().stop().restart().start().resume()
        stays("volver no es abrir")
        main!!.pause().stop().restart().start().newIntent(ICON).resume()
        assertEquals("tocar otra vez el icono, sí", peer, opened(4_000)?.getStringExtra(SessionActivity.EXTRA_PEER))
        main!!.pause().stop().restart().start().newIntent(ICON).resume()
        main!!.get().onUserInteraction()
        stays("quien toca algo ya eligió otra cosa")
        leave()

        computer.order("apagarse")
        until("la despedida") { graph.repository.pc.value!!.status is PcStatus.Off }
        computer.close()
        open()
        assertNull("con el PC apagado se queda en el inicio", opened(6_000))
    }

    /** Con la app abierta y el servicio en marcha. En Android 16, donde lo lleva el sistema, se prueba en IdiomaEnVivo. */
    @Test
    fun el_idioma_se_elige_en_ajustes_y_se_sigue_donde_se_estaba() {
        startService()
        pair(Computer())
        open(Intent())
        see("Entrar")
        press("Ajustes")
        see("Automático es el del celular.")
        // Aquí la pantalla vuelve a nacer, y para eso hace falta un cuadro enseguida. En Ajustes nada se mueve sin fin.
        ShadowChoreographer.setPaused(false)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(1))
        pass(100)
        tap("English")
        pass(200)
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        see("Automatic follows the phone.")
        assertEquals("la ficha corrió hasta él", true, find("English")!!.config[SemanticsProperties.Selected])
        val spanish = Regex("[áéíóúñ¿¡«»]|\\b(el|la|los|con|sin|que|para|por|tu|su|celular)\\b")
        assertEquals("sigue en Ajustes, y entero en inglés", emptyList<String>(), texts().filter { it != "Español" && spanish.containsMatchIn(it.replace("PC de la sala", "")) })
        assertEquals("Available to your PC", shadowOf(service()).lastForegroundNotification.extras.getString(Notification.EXTRA_TITLE))
        press("Back")
        see("Enter")
        see("Awake, at home")
    }

    private companion object {
        const val ACCESSIBILITY = "Para manejar este celular desde el PC, activa Slipcast en Accesibilidad."
        const val BUSY = "Tu PC está atendiendo a otro celular. Mira\u00A0su\u00A0pantalla."
        const val CONTROL = "¿Manejar también este celular desde PC de la sala?"
        const val OFFER = "Slipcast puede entrar a tu PC en cuanto lo abras. Se cambia en Ajustes."
    }
}
