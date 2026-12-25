package dev.mirror.app

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.NetworkCapabilities.TRANSPORT_CELLULAR
import android.os.Looper
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.NearPc
import dev.mirror.app.core.Pairing
import dev.mirror.app.core.PairingError
import dev.mirror.app.ui.pairingErrorText
import java.net.NetworkInterface
import java.time.Duration
import kotlin.random.Random
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities

/**
 * Unirse cuando algo se tuerce a mitad: se gira el celular, se va a otra app, se cae el Wi-Fi, el PC desaparece o el
 * código no sirve. Lo que se comprueba es lo que lee la persona: qué pasó, qué puede hacer, y que nada sea de antes.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = MirrorApp::class, sdk = [31], qualifiers = "es-w411dp-h937dp-420dpi")
class HistoriasCompletasDeLosTropiezos : HistoriasConPantalla() {
    @After
    fun backOnline() = wifi(true)

    /** Sin Wi-Fi: para la app, las tarjetas de red de este equipo pasan a ser todas de datos móviles. */
    private fun wifi(on: Boolean) {
        val shadow = shadowOf(app.getSystemService(ConnectivityManager::class.java))
        shadow.clearAllNetworks()
        if (!on) NetworkInterface.getNetworkInterfaces().toList().forEachIndexed { i, card ->
            val network = ShadowNetwork.newInstance(100 + i)
            shadow.addNetwork(network, null)
            shadow.setNetworkCapabilities(network, ShadowNetworkCapabilities.newInstance().also { shadowOf(it).addTransportType(TRANSPORT_CELLULAR) })
            shadow.setLinkProperties(network, LinkProperties().apply { interfaceName = card.name })
        }
    }

    private fun away() {
        main!!.pause().stop()
        pass(300)
    }

    private fun back() {
        main!!.restart().start().resume()
        show()
    }

    private fun says(number: String) = number.toList().joinToString(", ")

    /** Con la pantalla de unir a la vista en los dos, y el PC en la lista. Al aviso de Windows aún no contesta nadie. */
    private fun ready(): Computer {
        startService()
        return Computer(PC).apply {
            order("windows calla")
            invite()
            open()
            appears(near(PC))
        }
    }

    private fun Computer.askNumber(): String {
        after("PairingAsk") { press("Unir con $PC") }
        see("Escribe este número en $PC")
        return number()
    }

    // --- Girar ---

    @Test
    fun girar_en_cualquier_momento_no_pierde_nada() {
        val computer = ready()
        turn(LANDSCAPE)
        until("que siga buscando") { graph.repository.nearby.value != null }
        appears(computer.near(PC))
        val number = computer.askNumber()
        computer.order("cifras ${mistaken(number)}")
        see("No coincidió. Escríbelo otra vez.\nTe quedan 2 intentos.")
        turn(PORTRAIT)
        assertEquals("sigue siendo el mismo intento", Pairing.Digits(PC, number, 2), graph.repository.pairing.value)
        for (label in listOf("Escribe este número en $PC", says(number), "No coincidió. Escríbelo otra vez.\nTe quedan 2 intentos.", "Cancelar")) see(label)
        assertEquals("al PC no se le molesta otra vez", 2, computer.count("PairingAsk"))
        computer.order("cifras $number")
        see("Falta aceptar en el PC")
        turn(LANDSCAPE)
        see("Falta aceptar en el PC")
        see("Cancelar")
        computer.order("windows si")
        see("Unidos")
        turn(PORTRAIT)
        see("Entrar")
        gone("Unidos")
        assertEquals("una sola vez", 1, graph.peers.value.size)
    }

    /** Lo que se estaba leyendo sigue ahí. */
    @Test
    fun al_girar_no_se_borra_por_que_fallo() {
        val computer = ready()
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        computer.order("windows no")
        see(DECLINED)
        turn(LANDSCAPE)
        see(DECLINED)
    }

    // --- Irse a otra app ---

    @Test
    fun la_union_sigue_con_la_app_detras_y_al_volver_se_ve_como_acabo() {
        val computer = ready()
        val number = computer.askNumber()
        away()
        until("que deje de buscar") { graph.repository.nearby.value == null }
        // El PC no lo da por ido aunque pase más tiempo del que aguanta a quien calla.
        pass(11_000)
        computer.order("cifras $number")
        until("que falte aceptar") { graph.repository.pairing.value == Pairing.Confirm }
        back()
        see("Falta aceptar en el PC")
        away()
        computer.order("windows si")
        until("unidos") { graph.repository.pairing.value is Pairing.Joined }
        back()
        see("Unidos")
        see("Entrar")
    }

    @Test
    fun si_falla_con_la_app_detras_al_volver_se_lee_por_que_y_despues_ya_no() {
        val computer = ready()
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        away()
        computer.order("windows no")
        until("el no") { graph.repository.pairing.value is Pairing.Failed }
        back()
        see(DECLINED)
        show(1_000)
        assertNotNull("da tiempo a leerlo", find(DECLINED))
        away()
        back()
        see(SEARCHING)
        assertNull("ya se leyó antes de salir", find(DECLINED))
    }

    /** Android puede cerrar la pantalla y dejar el servicio en marcha días enteros. */
    @Test
    fun al_abrir_la_app_de_nuevo_no_queda_nada_de_la_otra_vez() {
        val computer = ready()
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        computer.order("windows no")
        see(DECLINED)
        leave()
        open()
        see(SEARCHING)
        assertNull("eso fue la otra vez", find(DECLINED))
        // Y si acabó bien sin nadie delante, el inicio ya lo dice todo.
        computer.order("windows calla")
        appears(computer.near(PC))
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        leave()
        computer.order("windows si")
        until("unidos") { graph.repository.pairing.value is Pairing.Joined }
        open()
        show(200)
        assertNotNull("${texts()}", find("Entrar"))
    }

    // --- Sin Wi-Fi ---

    @Test
    fun sin_wifi_lo_dice_y_empieza_solo_en_cuanto_lo_hay() {
        startService()
        wifi(false)
        val computer = Computer(PC)
        val code = computer.invite()
        open()
        see(NO_WIFI)
        assertNull("sin red no hay nada que leer", find("Escanear el código"))
        // Se pide el Wi-Fi sin salir de la app.
        press("Conectar al Wi-Fi")
        assertEquals("android.settings.panel.action.WIFI", shadowOf(main!!.get()).nextStartedActivity?.action)
        wifi(true)
        see("Escanear el código")
        assertNull(find(NO_WIFI))
        // En la cámara, igual; y el mismo código vale después.
        press("Escanear el código")
        wifi(false)
        see(NO_WIFI)
        graph.repository.pair(code)
        show(400)
        assertNotNull("sigue en la cámara", find("Cámara para leer el código del PC") ?: find("Permitir la cámara"))
        wifi(true)
        gone(NO_WIFI)
        graph.repository.pair(code)
        see("Unidos")
    }

    @Test
    fun el_wifi_se_cae_a_mitad_y_al_volver_se_empieza_de_nuevo() {
        val computer = ready()
        computer.askNumber()
        wifi(false)
        computer.order("corte si")
        see(NO_WIFI, limitMs = 15_000)
        assertNull("ese número ya no vale", find("Escribe este número en $PC"))
        computer.order("corte no")
        wifi(true)
        see(SEARCHING)
        assertNull("la culpa era del Wi-Fi, y ya se arregló: ${texts()}", find(NO_ANSWER))
        // Y otra vez, ahora hasta el final.
        appears(computer.near(PC))
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        computer.order("windows si")
        see("Unidos")
    }

    /** Un corte de unos segundos no se nota. */
    @Test
    fun un_corte_corto_no_interrumpe_la_union() {
        val computer = ready()
        val number = computer.askNumber()
        computer.order("corte si")
        pass(5_000)
        computer.order("corte no")
        pass(1_500)
        see(says(number))
        computer.order("cifras $number")
        see("Falta aceptar en el PC")
        computer.order("windows si")
        see("Unidos")
    }

    // --- De una pantalla a otra ---

    /** Al dejar de buscar, la que se va no se pone a buscar otra vez a la vista de todos. */
    @Test
    fun la_pantalla_que_se_va_sigue_como_estaba() {
        val computer = ready()
        fun leaves(left: String, never: String) {
            see(left)
            tap("Usar el cable USB")
            repeat(20) {
                show(40)
                assertNull("cuadro $it: ${texts()}", find(never))
            }
            see("Unir con el cable USB")
            press("Volver")
        }
        leaves("Unir con $PC", SEARCHING)
        // Lo que falló tampoco se borra hasta que ya no se ve.
        appears(computer.near(PC))
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        computer.order("windows no")
        leaves(DECLINED, "$PC está en tu red.")
        see(SEARCHING)
        assertNull("y al volver ya no está", find(DECLINED))
    }

    // --- El PC se va, o hay dos ---

    @Test
    fun si_el_pc_se_va_se_dice_y_se_puede_seguir() {
        val computer = ready()
        computer.askNumber()
        computer.close()
        see(NO_ANSWER, limitMs = 15_000)
        for (label in listOf("Escanear el código", "Usar el cable USB")) assertNotNull(label, find(label))
        // Deja de verse, y vuelve con la pantalla de unir abierta otra vez.
        appears()
        gone("Unir con $PC")
        val again = Computer(PC)
        again.order("windows calla")
        again.invite()
        appears(again.near(PC))
        again.order("cifras ${again.askNumber()}")
        see("Falta aceptar en el PC")
        // Y se va cuando solo faltaba el sí.
        again.close()
        see(NO_ANSWER, limitMs = 15_000)
        appears()
        gone("Unir con $PC")
        assertNotNull(find("Escanear el código"))
    }

    /** Quien cierra la pantalla del PC a mitad se arrepintió, y el celular lo sabe enseguida. */
    @Test
    fun si_en_el_pc_se_empieza_otra_vez_se_dice_que_no_se_llego_a_aceptar() {
        val computer = ready()
        computer.order("cifras ${computer.askNumber()}")
        see("Falta aceptar en el PC")
        computer.invite()
        see("No se llegó a aceptar en el PC. Inténtalo otra vez y pulsa Sí cuando Windows pregunte.")
    }

    @Test
    fun con_dos_pc_se_une_el_que_se_toca() {
        startService()
        val (home, office) = Computer("PC de la sala") to Computer("Oficina")
        home.invite()
        office.order("windows calla")
        office.invite()
        open()
        val (first, second) = home.near("PC de la sala") to office.near("Oficina")
        appears(first)
        see("Unir con PC de la sala")
        appears(first, second)
        see("Hay varios PC en tu red. Toca el tuyo.")
        assertNotNull("el botón grande sigue siendo el código", find("Escanear el código"))
        office.after("PairingAsk") { press("Unir con Oficina") }
        see("Escribe este número en Oficina")
        assertEquals("al otro no se le dice nada", 0, home.count("PairingAsk"))
        office.order("cifras ${number()}")
        see("Falta aceptar en el PC")
        office.order("windows si")
        see("Unidos")
        see("Oficina")
        see("Entrar")
        assertEquals(listOf("Oficina"), graph.peers.value.map { it.name })
        assertEquals(0, home.count("PeerUpdated"))
    }

    // --- Códigos que no sirven ---

    /** Con la cámara delante del código, que es como llegan. Unos fallan al instante; otros, a los segundos. */
    @Test
    fun cada_codigo_que_no_sirve_dice_por_que() {
        startService()
        val computer = Computer(PC)
        open()
        val cable = computer.invite(cable = true)
        val closed = computer.invite()
        val code = computer.invite()
        for ((text, why) in listOf(
            "SLIPCAST3:ABC" to "Ese PC tiene otra versión de Slipcast. Pon la última en los dos equipos y escanea el código nuevo.",
            cable to "Ese código no es de Slipcast. Escanea el que aparece en el PC.",
            code.dropLast(3) to "El código no se leyó completo. Acerca el celular a la pantalla.",
            elsewhere(code) to "El PC está en otra red. Conecta este celular a la misma y vuelve a intentarlo.",
            closed to NO_ANSWER,
        )) {
            press("Escanear el código")
            see(CAMERA)
            graph.repository.pair(text)
            see(why, limitMs = 15_000)
            gone(CAMERA)
            assertNotNull("se puede repetir", find("Escanear el código"))
        }
        press("Escanear el código")
        see(CAMERA)
        graph.repository.pair(code)
        see("Unidos")
    }

    /** El mismo código, con las direcciones de otra casa. */
    private fun elsewhere(code: String): String {
        val letters = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:"
        val old = code.removePrefix("SLIPCAST1:").chunked(3).flatMap { group ->
            val value = group.reversed().fold(0) { all, letter -> all * 45 + letters.indexOf(letter) }
            if (group.length == 3) listOf(value shr 8, value and 255) else listOf(value)
        }
        // marcas(1) | secreto(16) | huella(12) | direcciones | puerto(2)
        val new = listOf(old[0] and 0b1100 or 1) + old.subList(1, 29) + listOf(203, 0, 113, 7) + old.takeLast(2)
        return "SLIPCAST1:" + new.chunked(2).joinToString("") { group ->
            var value = group.fold(0) { all, byte -> all shl 8 or byte }
            (0..group.size).map { letters[value % 45].also { value /= 45 } }.joinToString("")
        }
    }

    // --- El número y el sí ---

    @Test
    fun tres_numeros_que_no_son_acaban_y_el_siguiente_es_otro() {
        val computer = ready()
        val number = computer.askNumber()
        for (left in listOf("Te quedan 2 intentos.", "Te queda 1 intento.")) {
            computer.order("cifras ${mistaken(number)}")
            see("No coincidió. Escríbelo otra vez.\n$left")
            assertNotNull("con el mismo número", find(says(number)))
        }
        computer.order("cifras ${mistaken(number)}")
        see("El número no coincidió ninguna de las tres veces. Inténtalo otra vez: saldrá uno nuevo.")
        gone(says(number))
        val next = computer.askNumber()
        assertTrue("$number y $next", next != number)
        assertNull("los tres intentos, enteros", texts().find { "No coincidió" in it })
        computer.order("cifras $next")
        see("Falta aceptar en el PC")
        computer.order("windows si")
        see("Unidos")
    }

    // --- Todo a la vez ---

    /**
     * Toques, vueltas atrás, giros, idas y venidas, cortes y lo que el PC conteste, al azar y en cualquier momento.
     * Lo que se lee tiene que ser siempre lo de ahora, y siempre tiene que haber algo que hacer.
     */
    @Test
    fun pase_lo_que_pase_se_ve_lo_de_ahora_y_hay_salida() {
        startService()
        open()
        see(SEARCHING)
        val repository = graph.repository
        val random = Random(SEED)
        var size = PORTRAIT
        var online = true
        val steps = mutableListOf<String>()
        val seen = mutableSetOf<String>()
        fun near(count: Int) = "cerca $count".also {
            repository.on(CoreEvent.Near(List(count) { NearPc(listOf(PC, "Oficina")[it], "127.0.0.1:${9 + it}") }))
        }
        while (steps.size < STEPS || !seen.containsAll(STATES)) {
            assertTrue("no pasa por todo, solo por $seen", steps.size < STEPS * 6)
            val now = repository.pairing.value
            steps += when (random.nextInt(16)) {
                0, 1, 2 -> buttons().random(random).also(::tap)
                3, 4, 5, 6 -> buttons().find { it.startsWith("Unir con") }?.also(::tap) ?: near(1)
                7 -> near(random.nextInt(3))
                8, 9 -> "falta aceptar".also { repository.on(CoreEvent.JoinConfirm) }
                10 -> "no era".also { if (now is Pairing.Digits) repository.on(CoreEvent.JoinDigits(now.digits, 2)) }
                11 -> PairingError.entries.random(random).let { why -> "falla $why".also { repository.on(CoreEvent.PairingFailed(why)) } }
                12 -> "atrás".also { if (now.ongoing || find("Volver") != null) swipeBack() }
                13 -> "girar".also {
                    size = if (size == LANDSCAPE) PORTRAIT else LANDSCAPE
                    turn(size)
                }
                14 -> "otra app".also {
                    away()
                    if (random.nextBoolean()) repository.on(CoreEvent.PairingFailed(PairingError.DECLINED))
                    back()
                }
                else -> if (find(CAMERA) != null) "código dañado".also { repository.pair(DAMAGED_CODE) } else "wifi ${!online}".also {
                    online = !online
                    wifi(online)
                    // Las redes se miran cada dos segundos.
                    pass(2_300)
                }
            }
            settle()
            // El núcleo puede contestar algo justo ahora: entonces se mira otra vez.
            if (wrong() != null) settle()
            assertNull("en ${texts()} tras $steps", wrong())
            seen += repository.pairing.value.javaClass.simpleName
            if (find(NO_WIFI) != null) seen += "sin red"
        }
    }

    /** Deja que la pantalla termine lo que esté contando. Con su reloj, que aquí corre más que el del núcleo. */
    private fun settle() = repeat(6) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(80))
        show(40)
    }

    /** Qué se lee que no es de ahora, o qué falta. Null: todo está como debe. */
    private fun wrong(): String? {
        val repository = graph.repository
        val pairing = repository.pairing.value
        val shown = texts()
        val failures = PairingError.entries.map { app.getString(pairingErrorText(it)) }
        val now = when (pairing) {
            is Pairing.Digits -> listOf("Escribe este número en ${pairing.pc}", says(pairing.digits), "Cancelar")
            Pairing.Confirm -> listOf("Falta aceptar en el PC", "Cancelar")
            Pairing.Joining -> listOf("Une tu PC con tu celular", "Cancelar")
            is Pairing.Failed -> listOf(app.getString(pairingErrorText(pairing.reason)))
            else -> emptyList()
        }
        // El número también se lee dentro de una frase, para quien no ve la pantalla.
        val old = shown.filter { it in failures || it == "Falta aceptar en el PC" || it == "Cancelar" || "Escribe este número" in it && pairing !is Pairing.Digits } - now.toSet()
        val searching = pairing.ongoing || listOf("Une tu PC con tu celular", CAMERA).any { it in shown }
        val offline = searching && !pairing.ongoing && repository.nearby.value?.network == false
        return when {
            !shown.containsAll(now) -> "$pairing, y falta ${now - shown.toSet()}"
            old.isNotEmpty() -> "$pairing, y sigue $old"
            buttons().isEmpty() -> "no hay nada que tocar"
            searching != (repository.nearby.value != null) -> "busca: ${repository.nearby.value}"
            offline != (NO_WIFI in shown) -> "sin red: $offline"
            else -> null
        }
    }

    private companion object {
        const val SEED = 20261223
        const val STEPS = 80
        val STATES = listOf("Idle", "Digits", "Confirm", "Failed", "sin red")
        const val PC = "Despacho-PC"
        const val SEARCHING = "En el PC, abre Slipcast y elige «Añadir dispositivo» o «Ya tiene Slipcast»."
        const val DAMAGED_CODE = "SLIPCAST1:ABC"
        const val CAMERA = "Abre Slipcast en el PC, elige «Añadir dispositivo» o «Ya tiene Slipcast» y escanea el código."
        const val NO_WIFI = "Conecta este celular al Wi-Fi de tu casa."
        const val DECLINED = "No se aceptó en el PC. Inténtalo otra vez y pulsa Sí cuando Windows pregunte."
        const val NO_ANSWER = "El PC no respondió. Comprueba que siga enseñando el código y que los dos estén en la misma red."
    }
}
