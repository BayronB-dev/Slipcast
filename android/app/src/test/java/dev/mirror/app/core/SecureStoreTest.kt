package dev.mirror.app.core

import java.io.File
import java.security.GeneralSecurityException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class SecureStoreTest {
    @get:Rule val folder = TemporaryFolder()
    private lateinit var file: File

    @Before fun prepare() {
        file = File(folder.root, "identidad")
    }

    /** Como el Keystore, pero con la clave en memoria y averías a voluntad. */
    private class TestSeal(var failures: Int = 0) : Seal {
        private val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()

        override fun close(plain: ByteArray): ByteArray {
            fail()
            val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key) }
            return cipher.iv + cipher.doFinal(plain)
        }

        override fun open(sealed: ByteArray): ByteArray {
            fail()
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 0, 12))
            return cipher.doFinal(sealed, 12, sealed.size - 12)
        }

        private fun fail() {
            if (failures > 0) {
                failures--
                throw GeneralSecurityException("avería")
            }
        }
    }

    private fun store(seal: Seal) = SecureStore(file, seal, retryMs = 0)

    private val pc = SavedPeer(
        Peer("aaaaaaaaaaaaaaaaaaaaaaaaaa", DeviceKind.PC, "PC de la sala", listOf(listOf(1, 2, 3, 4, 5, 255))),
        JsonObject(mapOf("pair_key" to JsonPrimitive("muy secreta"))),
        allowed = true,
    )
    private val vault = Vault(ByteArray(32) { it.toByte() }, listOf(pc))

    private fun assertSame(expected: Vault, actual: Vault?) {
        assertArrayEquals(expected.seed, actual?.seed)
        assertEquals(expected.peers, actual?.peers)
    }

    @Test
    fun ida_y_vuelta() {
        val seal = TestSeal()
        assertTrue(store(seal).save(vault))
        val again = store(seal)
        assertSame(vault, again.load())
        assertFalse(again.lost)
    }

    @Test
    fun la_primera_vez_no_hay_nada_ni_se_perdio_nada() {
        val store = store(TestSeal())
        assertNull(store.load())
        assertFalse(store.lost)
    }

    @Test
    fun nada_queda_a_la_vista() {
        store(TestSeal()).save(vault)
        val bytes = file.readBytes().toString(Charsets.ISO_8859_1)
        for (secret in listOf("muy secreta", "PC de la sala", "pair_key", "peers", vault.seed.toString(Charsets.ISO_8859_1))) {
            assertFalse(secret, bytes.contains(secret))
        }
    }

    @Test
    fun una_averia_pasajera_no_obliga_a_emparejar() {
        val seal = TestSeal()
        store(seal).save(vault)
        seal.failures = 4
        val store = store(seal)
        assertSame(vault, store.load())
        assertFalse(store.lost)
    }

    @Test
    fun si_la_clave_desaparece_se_sabe_y_no_se_borra_nada() {
        store(TestSeal()).save(vault)
        val before = file.readBytes()
        val store = store(TestSeal())
        assertNull(store.load())
        assertTrue(store.lost)
        assertArrayEquals("quizá la próxima vez sí se pueda leer", before, file.readBytes())
        // Al volver a emparejar, lo nuevo sustituye a lo perdido.
        assertTrue(store.save(vault))
        assertFalse(store.lost)
    }

    @Test
    fun un_archivo_estropeado_no_rompe_nada() {
        val seal = TestSeal()
        store(seal).save(vault)
        val good = file.readBytes()
        for (length in good.indices step 7) {
            file.writeBytes(good.copyOf(length))
            val store = store(seal)
            assertNull(store.load())
            assertTrue(store.lost)
        }
        // Bien cifrado, pero con otra cosa dentro.
        file.writeBytes(seal.close("no es json".toByteArray()))
        assertNull(store(seal).load())
    }

    @Test
    fun si_no_se_puede_guardar_queda_lo_anterior() {
        val seal = TestSeal()
        val store = store(seal)
        store.save(vault)
        seal.failures = 9
        assertFalse(store.save(vault.copy(peers = emptyList())))
        seal.failures = 0
        assertSame(vault, store(seal).load())
    }

    @Test
    fun una_escritura_a_medias_no_estorba() {
        val seal = TestSeal()
        val store = store(seal)
        store.save(vault)
        File(folder.root, "identidad.nuevo").writeBytes(ByteArray(10))
        assertSame(vault, store(seal).load())
        val other = vault.copy(peers = emptyList())
        assertTrue(store.save(other))
        assertSame(other, store(seal).load())
        assertEquals(listOf("identidad"), folder.root.list()!!.toList())
    }

    // --- Libreta de equipos ---

    private fun TestScope.book(seal: Seal, seed: ByteArray = ByteArray(32) { 7 }) =
        PeerBook(store(seal), { seed }, backgroundScope, StandardTestDispatcher(testScheduler))

    /** Se unió con el código o de cerca. */
    private fun PeerBook.join(peer: Peer, record: JsonObject, byCable: Boolean = false) =
        remember(peer, record, newlyPaired = true, byCable = byCable)

    /** El núcleo cuenta algo nuevo de un equipo que ya se conoce, o lo presenta un PC. */
    private fun PeerBook.update(peer: Peer, record: JsonObject) =
        remember(peer, record, newlyPaired = false, byCable = false)

    @Test
    fun lo_emparejado_sigue_ahi_al_volver_a_abrir() = runTest {
        val seal = TestSeal()
        val book = book(seal, vault.seed)
        assertEquals(emptyList<Peer>(), book.peers.value)
        runCurrent()
        assertFalse("sin equipos no se guarda nada", file.exists())
        book.join(pc.peer, pc.record)
        assertEquals("se nota al momento", listOf(pc.peer), book.peers.value)
        runCurrent()

        val again = book(seal)
        assertArrayEquals(vault.seed, again.seed)
        assertEquals(listOf(pc.peer), again.peers.value)
        assertEquals(listOf(pc.record), again.records)
        again.forget(pc.peer.id)
        runCurrent()
        val last = book(seal)
        assertEquals(emptyList<Peer>(), last.peers.value)
        assertArrayEquals("la identidad no cambia por olvidar a alguien", vault.seed, last.seed)
    }

    @Test
    fun olvidar_a_quien_se_acaba_de_emparejar_tambien_se_guarda() = runTest {
        val seal = TestSeal()
        val book = book(seal, vault.seed)
        book.join(pc.peer, pc.record)
        runCurrent()
        // Queda igual que al abrir la app, pero el archivo ya tenía al equipo.
        book.forget(pc.peer.id)
        runCurrent()
        assertEquals("no debe volver al reiniciar", emptyList<Peer>(), book(seal).peers.value)
    }

    @Test
    fun una_noticia_atrasada_no_trae_de_vuelta_a_un_equipo_olvidado() = runTest {
        val book = book(TestSeal())
        book.join(pc.peer, pc.record)
        book.forget(pc.peer.id)
        book.update(pc.peer, pc.record)
        assertEquals(emptyList<Peer>(), book.peers.value)
        assertEquals(emptyList<JsonObject>(), book.records)
    }

    @Test
    fun actualizar_un_equipo_no_lo_duplica_ni_lo_mueve() = runTest {
        val book = book(TestSeal())
        val other = pc.peer.copy(id = "b".repeat(26), name = "Portátil")
        book.join(pc.peer, pc.record)
        book.join(other, pc.record)
        book.update(pc.peer.copy(name = "PC nuevo"), pc.record)
        assertEquals(listOf("PC nuevo", "Portátil"), book.peers.value.map { it.name })
        book.join(pc.peer, pc.record)
        assertEquals("el recién emparejado va al final", listOf("Portátil", "PC de la sala"), book.peers.value.map { it.name })
    }

    // --- Quién puede ver y manejar este celular ---

    /** Unirse solo da permiso en un sentido. El cable se conecta para dar los dos. */
    @Test
    fun un_pc_nuevo_no_puede_manejar_este_celular_salvo_que_se_uniera_por_cable() = runTest {
        val seal = TestSeal()
        val book = book(seal, vault.seed)
        val laptop = pc.peer.copy(id = "l".repeat(26), name = "Portátil")
        book.join(pc.peer, pc.record)
        assertEquals(emptySet<String>(), book.allowed.value)
        book.join(laptop, pc.record, byCable = true)
        assertEquals("se nota al momento", setOf(laptop.id), book.allowed.value)
        runCurrent()
        assertEquals("y se recuerda", setOf(laptop.id), book(seal).allowed.value)
    }

    @Test
    fun el_permiso_se_da_y_se_quita_y_se_recuerda() = runTest {
        val seal = TestSeal()
        val book = book(seal, vault.seed)
        book.join(pc.peer, pc.record)
        book.allow(pc.peer.id, true)
        assertEquals(setOf(pc.peer.id), book.allowed.value)
        runCurrent()
        val again = book(seal)
        assertEquals(setOf(pc.peer.id), again.allowed.value)
        again.allow(pc.peer.id, false)
        assertEquals(emptySet<String>(), again.allowed.value)
        runCurrent()
        assertEquals("quitarlo no se olvida al reiniciar", emptySet<String>(), book(seal).allowed.value)
        assertEquals("sigue unido", listOf(pc.peer), book(seal).peers.value)
        again.allow("nadie", true)
        assertEquals("a quien no está unido no se le da nada", emptySet<String>(), again.allowed.value)
    }

    @Test
    fun volver_a_unirse_conserva_el_permiso_que_tenia() = runTest {
        val book = book(TestSeal())
        book.join(pc.peer, pc.record)
        book.join(pc.peer, key("otra"))
        assertEquals("no lo tenía", emptySet<String>(), book.allowed.value)
        book.allow(pc.peer.id, true)
        book.join(pc.peer, key("otra más"))
        book.update(pc.peer.copy(name = "PC nuevo"), key("otra más"))
        assertEquals("lo tenía", setOf(pc.peer.id), book.allowed.value)
        book.allow(pc.peer.id, false)
        book.join(pc.peer, key("por cable"), byCable = true)
        assertEquals("el cable siempre lo da", setOf(pc.peer.id), book.allowed.value)
        // Olvidado, vuelve a ser un desconocido.
        book.forget(pc.peer.id)
        assertEquals(emptySet<String>(), book.allowed.value)
        book.join(pc.peer, pc.record)
        assertEquals(emptySet<String>(), book.allowed.value)
    }

    /** Una app de otra versión puede no haberlo anotado. */
    @Test
    fun si_no_consta_que_pueda_no_puede() = runTest {
        val seal = TestSeal()
        val seed = java.util.Base64.getEncoder().encodeToString(vault.seed)
        val peer = """{"id":"${pc.peer.id}","kind":"pc","name":"PC de la sala"}"""
        file.writeBytes(seal.close("""{"seed":"$seed","peers":[{"peer":$peer,"record":{"pair_key":"muy secreta"}}]}""".toByteArray()))
        val book = book(seal)
        assertEquals("sigue unido", listOf(pc.peer.id), book.peers.value.map { it.id })
        assertEquals(emptySet<String>(), book.allowed.value)
    }

    private val helper = Peer("h".repeat(26), DeviceKind.WATCHER, "Televisor", via = pc.peer.id)
    private fun key(text: String) = JsonObject(mapOf("pair_key" to JsonPrimitive(text)))

    /** El usuario no lo emparejó, así que llega sin esa marca, pero sin guardarlo no habría quien encienda el PC. */
    @Test
    fun a_quien_presenta_un_pc_se_le_guarda_aunque_sea_nuevo() = runTest {
        val seal = TestSeal()
        val book = book(seal, vault.seed)
        book.join(pc.peer, pc.record)
        book.update(helper, key("una"))
        book.update(helper.copy(name = "Televisor de la sala"), key("otra"))
        runCurrent()
        val again = book(seal)
        assertEquals(listOf(pc.peer, helper.copy(name = "Televisor de la sala")), again.peers.value)
        assertEquals("el núcleo los necesita todos al nacer", listOf(pc.record, key("otra")), again.records)
    }

    @Test
    fun los_presentados_se_van_con_su_pc() = runTest {
        val book = book(TestSeal())
        book.join(pc.peer, pc.record)
        book.update(helper, key("una"))
        book.forget(pc.peer.id)
        assertEquals(emptyList<Peer>(), book.peers.value)
        book.update(helper, key("una"))
        assertEquals("una noticia atrasada no los trae de vuelta", emptyList<Peer>(), book.peers.value)
    }

    @Test
    fun el_mismo_ayudante_presentado_por_dos_pc_son_dos_registros() = runTest {
        val laptop = pc.peer.copy(id = "l".repeat(26), name = "Portátil")
        val book = book(TestSeal())
        book.join(pc.peer, pc.record)
        book.join(laptop, key("portátil"))
        book.update(helper, key("del PC"))
        book.update(helper.copy(via = laptop.id), key("del portátil"))
        book.update(helper, key("del PC, nueva"))
        assertEquals(listOf(pc.record, key("portátil"), key("del PC, nueva"), key("del portátil")), book.records)
        book.forget(helper.id, via = pc.peer.id)
        assertEquals(listOf(pc.record, key("portátil"), key("del portátil")), book.records)
        book.join(pc.peer, key("otra vez"))
        assertEquals("volver a emparejar un PC no toca lo que presentó el otro", listOf(key("portátil"), key("del portátil"), key("otra vez")), book.records)
    }

    @Test
    fun se_puede_guardar_sin_esperar() = runTest {
        val seal = TestSeal()
        val book = book(seal, vault.seed)
        book.join(pc.peer, pc.record)
        book.saveNow()
        assertEquals(listOf(pc.peer), book(seal).peers.value)
        book.forget(pc.peer.id)
        book.saveNow()
        assertEquals(emptyList<Peer>(), book(seal).peers.value)
    }

    @Test
    fun avisa_si_se_perdio_la_identidad_hasta_volver_a_emparejar() = runTest {
        store(TestSeal()).save(vault)
        val before = file.readBytes()
        val book = book(TestSeal())
        runCurrent()
        assertEquals(PeerBook.Trouble.LOST, book.trouble.value)
        assertEquals(emptyList<Peer>(), book.peers.value)
        assertArrayEquals(before, file.readBytes())
        book.join(pc.peer, pc.record)
        runCurrent()
        assertNull(book.trouble.value)
    }

    @Test
    fun avisa_si_no_se_pudo_guardar() = runTest {
        val seal = TestSeal(failures = 1)
        val book = book(seal)
        book.join(pc.peer, pc.record)
        runCurrent()
        assertEquals(PeerBook.Trouble.UNSAVED, book.trouble.value)
        assertEquals("mientras tanto funciona", listOf(pc.peer), book.peers.value)
        book.update(pc.peer.copy(name = "PC"), pc.record)
        runCurrent()
        assertNull(book.trouble.value)
        // Si lo que no se pudo guardar se deshace, lo que hay en disco vuelve a valer.
        seal.failures = 1
        book.update(pc.peer, pc.record)
        runCurrent()
        assertEquals(PeerBook.Trouble.UNSAVED, book.trouble.value)
        book.update(pc.peer.copy(name = "PC"), pc.record)
        runCurrent()
        assertNull(book.trouble.value)
    }

    /** Faltaba espacio, y la persona ya hizo sitio: no puede perder la unión por cerrar la app después. */
    @Test
    fun lo_que_no_se_pudo_guardar_se_guarda_en_cuanto_se_puede() = runTest {
        val seal = TestSeal(failures = 3)
        val book = book(seal)
        book.join(pc.peer, pc.record)
        runCurrent()
        assertEquals(PeerBook.Trouble.UNSAVED, book.trouble.value)
        advanceTimeBy(120_000)
        assertNull(book.trouble.value)
        assertEquals(listOf(pc.peer), book(seal).peers.value)
    }

    @Test
    fun la_semilla_no_aparece_al_imprimir() {
        val seed = vault.seed.joinToString()
        assertFalse(vault.toString().contains(seed) || vault.toString().contains("muy secreta"))
        assertFalse(pc.toString().contains("muy secreta"))
    }
}
