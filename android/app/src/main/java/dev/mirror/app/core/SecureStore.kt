package dev.mirror.app.core

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.security.KeyStore
import java.security.KeyStoreException
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonObject

/**
 * Un equipo emparejado. [record] es del núcleo: lleva la clave del par y se le devuelve tal cual.
 * [allowed]: ese PC puede ver y manejar este celular. Si no consta, no puede.
 */
@Serializable
data class SavedPeer(val peer: Peer, val record: JsonObject, val allowed: Boolean = false) {
    override fun toString() = "SavedPeer(${peer.name})"
}

/** Lo que no debe salir de este celular: su identidad y las claves de cada par. */
@Serializable
data class Vault(
    @Serializable(with = Base64Bytes::class) val seed: ByteArray,
    val peers: List<SavedPeer> = emptyList(),
) {
    override fun toString() = "Vault($peers)"
}

private object Base64Bytes : KSerializer<ByteArray> {
    override val descriptor = PrimitiveSerialDescriptor("bytes", PrimitiveKind.STRING)
    override fun serialize(encoder: Encoder, value: ByteArray) =
        encoder.encodeString(Base64.getEncoder().encodeToString(value))
    override fun deserialize(decoder: Decoder): ByteArray = Base64.getDecoder().decode(decoder.decodeString())
}

/** Cifra con una clave que ni esta app puede leer. Cualquier avería es una excepción. */
interface Seal {
    fun close(plain: ByteArray): ByteArray
    fun open(sealed: ByteArray): ByteArray
}

/** Guarda el [Vault] cifrado. No borra nunca lo que no pudo leer: el fallo puede ser pasajero. */
class SecureStore(private val file: File, private val seal: Seal, private val retryMs: Long = 150) {
    /** Había algo guardado y no se pudo leer. */
    var lost = false
        private set

    fun load(): Vault? {
        if (!file.exists()) return null
        repeat(ATTEMPTS) { attempt ->
            // El Keystore es otro proceso: justo tras encender el celular puede no contestar. Y sin su
            // identidad, un ayudante que se reinicia solo quedaría desconocido hasta que alguien lo note.
            if (attempt > 0) Thread.sleep(retryMs shl (attempt - 1))
            runCatching { MirrorJson.decodeFromString<Vault>(seal.open(file.readBytes()).decodeToString()) }
                .onSuccess { return it }
        }
        lost = true
        return null
    }

    fun save(vault: Vault): Boolean =
        runCatching { file.replaceWith(seal.close(MirrorJson.encodeToString(vault).toByteArray())) }
            .onSuccess { lost = false }
            .isSuccess

    private companion object {
        const val ATTEMPTS = 5
    }
}

/** AES-GCM con una clave del Keystore de Android. */
class KeystoreSeal(private val alias: String) : Seal {
    private val keystore by lazy { KeyStore.getInstance(PROVIDER).apply { load(null) } }

    override fun close(plain: ByteArray): ByteArray {
        val cipher = try {
            encryptor(key() ?: newKey())
        } catch (_: Exception) {
            // La clave existe pero ya no sirve. Lo que cifró se va a sustituir ahora mismo.
            keystore.deleteEntry(alias)
            encryptor(newKey())
        }
        return byteArrayOf(cipher.iv.size.toByte()) + cipher.iv + cipher.doFinal(plain)
    }

    override fun open(sealed: ByteArray): ByteArray {
        val iv = sealed[0].toInt()
        val cipher = Cipher.getInstance(ALGORITHM)
        cipher.init(Cipher.DECRYPT_MODE, key() ?: throw KeyStoreException("sin clave"), GCMParameterSpec(128, sealed, 1, iv))
        return cipher.doFinal(sealed, 1 + iv, sealed.size - 1 - iv)
    }

    private fun encryptor(key: SecretKey) =
        Cipher.getInstance(ALGORITHM).apply { init(Cipher.ENCRYPT_MODE, key) }

    private fun key(): SecretKey? = keystore.getKey(alias, null) as SecretKey?

    private fun newKey(): SecretKey =
        KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).run {
            init(
                KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generateKey()
        }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val ALGORITHM = "AES/GCM/NoPadding"
    }
}

/** Los equipos emparejados y la identidad con la que se emparejaron. */
class PeerBook(private val store: SecureStore, newSeed: () -> ByteArray, scope: CoroutineScope, disk: CoroutineDispatcher) {
    enum class Trouble {
        /** La identidad anterior no se pudo leer: hay que volver a emparejar. */
        LOST,
        /** Funciona, pero al cerrar la app se olvidará lo emparejado. */
        UNSAVED,
    }

    private val vault = MutableStateFlow(store.load() ?: Vault(newSeed()))
    private val list = MutableStateFlow(vault.value.peers.map { it.peer })
    private val trusted = MutableStateFlow(vault.value.trusted())
    private val problem = MutableStateFlow(if (store.lost) Trouble.LOST else null)

    val seed: ByteArray get() = vault.value.seed
    val records: List<JsonObject> get() = vault.value.peers.map { it.record }
    val peers: StateFlow<List<Peer>> = list.asStateFlow()

    /** Los PC que pueden ver y manejar este celular. A los demás hay que permitírselo. */
    val allowed: StateFlow<Set<String>> = trusted.asStateFlow()
    val trouble: StateFlow<Trouble?> = problem.asStateFlow()

    /** Lo que ya está en disco. Una identidad recién creada no hace falta guardarla hasta que se empareje con alguien. */
    private var kept = vault.value

    init {
        // Sin espacio, o con el Keystore ocupado, insiste: lo que no llegue al disco se pierde al cerrarse la app.
        scope.launch(disk) { vault.collectLatest { while (!saveNow()) delay(AGAIN_MS) } }
    }

    /**
     * El recién emparejado queda al final. A quien presenta un PC se le guarda aunque el usuario no lo
     * emparejara, pero una noticia atrasada no trae de vuelta a nadie: ni a un equipo olvidado ni a los
     * que presentó.
     *
     * Quien ya estaba conserva el permiso que tuviera; uno nuevo solo lo trae si se unió por cable.
     */
    fun remember(peer: Peer, record: JsonObject, newlyPaired: Boolean, byCable: Boolean) = change { peers ->
        val before = peers.find { it.peer.isSame(peer) }
        val saved = SavedPeer(peer, record, allowed = byCable || before?.allowed == true)
        when {
            newlyPaired -> peers.filter { it.peer.id != peer.id } + saved
            before != null -> peers.map { if (it === before) saved else it }
            peers.any { it.peer.via == null && it.peer.id == peer.via } -> peers + saved
            else -> peers
        }
    }

    fun allow(id: String, yes: Boolean) = change { peers ->
        peers.map { if (it.peer.id == id && it.peer.via == null) it.copy(allowed = yes) else it }
    }

    /** Con un PC se van también los que presentó. */
    fun forget(id: String, via: String? = null) = change { peers ->
        peers.filterNot { it.peer.id == id && it.peer.via == via || via == null && it.peer.via == id }
    }

    /** Dos PC pueden presentar al mismo ayudante, cada uno con su clave. */
    private fun Peer.isSame(other: Peer) = id == other.id && via == other.via

    private fun Vault.trusted(): Set<String> =
        peers.filter { it.allowed && it.peer.via == null && it.peer.kind == DeviceKind.PC }.map { it.peer.id }.toSet()

    /** Falso si no se pudo. Con su propio candado: guardar tarda, y mientras tanto pueden llegar más cambios. */
    fun saveNow(): Boolean = synchronized(store) {
        val now = vault.value
        when {
            now == kept -> if (problem.value == Trouble.UNSAVED) problem.value = null
            store.save(now) -> {
                kept = now
                problem.value = null
            }
            else -> problem.value = Trouble.UNSAVED
        }
        now == kept
    }

    @Synchronized
    private fun change(edit: (List<SavedPeer>) -> List<SavedPeer>) {
        vault.value = vault.value.let { it.copy(peers = edit(it.peers)) }
        trusted.value = vault.value.trusted()
        list.value = vault.value.peers.map { it.peer }
    }

    private companion object {
        const val AGAIN_MS = 30_000L
    }
}
