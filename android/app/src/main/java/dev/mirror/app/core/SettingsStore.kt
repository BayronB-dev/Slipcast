package dev.mirror.app.core

import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.KSerializer

/**
 * Un valor que sobrevive al cierre de la app. Se lee al crearlo; los cambios se notan al
 * momento y se guardan en segundo plano. Si el archivo falta o está dañado, vale [default].
 */
class Stored<T>(
    private val file: File,
    private val serializer: KSerializer<T>,
    default: T,
    scope: CoroutineScope,
    disk: CoroutineDispatcher,
) {
    private var saved: T = runCatching { MirrorJson.decodeFromString(serializer, file.readText()) }.getOrDefault(default)
    private val current = MutableStateFlow(saved)

    val flow: StateFlow<T> = current.asStateFlow()
    val value: T get() = current.value

    init {
        scope.launch(disk) { current.collect { saveNow() } }
    }

    fun update(change: (T) -> T) = current.update(change)

    @Synchronized
    fun saveNow() {
        val value = current.value
        if (value == saved) return
        // Sin espacio en disco se sigue con lo que hay en memoria.
        runCatching { file.replaceWith(MirrorJson.encodeToString(serializer, value).toByteArray()) }
            .onSuccess { saved = value }
    }
}

/** Queda lo nuevo entero o lo anterior intacto, aunque el celular se apague a mitad. */
internal fun File.replaceWith(bytes: ByteArray) {
    val fresh = File(parentFile, "$name.nuevo")
    FileOutputStream(fresh).use {
        it.write(bytes)
        it.fd.sync()
    }
    Files.move(fresh.toPath(), toPath(), REPLACE_EXISTING, ATOMIC_MOVE)
}
