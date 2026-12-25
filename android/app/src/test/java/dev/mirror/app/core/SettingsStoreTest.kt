package dev.mirror.app.core

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class SettingsStoreTest {
    @get:Rule val folder = TemporaryFolder()
    private val file get() = File(folder.root, "ajustes.json")

    private fun TestScope.store(default: AppSettings = AppSettings()) =
        Stored(file, AppSettings.serializer(), default, backgroundScope, StandardTestDispatcher(testScheduler))

    @Test
    fun lo_que_cambia_sobrevive() = runTest {
        val store = store()
        assertEquals(AppSettings(), store.value)
        store.update { it.copy(audio = false) }
        store.update { it.copy(pointerSpeed = 1.5f) }
        assertEquals("se nota al momento", AppSettings(audio = false, pointerSpeed = 1.5f), store.flow.value)
        runCurrent()
        assertEquals(store.value, store().value)
    }

    @Test
    fun un_cambio_antes_de_arrancar_el_guardado_no_se_pierde() = runTest {
        // El guardado corre en otro hilo: puede empezar después del primer cambio.
        store().update { it.copy(helper = true) }
        runCurrent()
        assertEquals(AppSettings(helper = true), store().value)
    }

    @Test
    fun se_puede_guardar_sin_esperar() = runTest {
        val store = store()
        store.update { it.copy(helper = true) }
        store.saveNow()
        assertEquals(AppSettings(helper = true), store().value)
    }

    @Test
    fun sin_cambios_no_se_escribe() = runTest {
        store().update { it.copy(audio = true) }
        runCurrent()
        assertFalse(file.exists())
    }

    @Test
    fun un_archivo_estropeado_vale_lo_de_siempre() = runTest {
        for (text in listOf("", "{", "null", """{"audio": "quizá"}""", "\u0000\u0000")) {
            file.writeText(text)
            assertEquals(AppSettings(helper = true), store(AppSettings(helper = true)).value)
        }
    }
}
