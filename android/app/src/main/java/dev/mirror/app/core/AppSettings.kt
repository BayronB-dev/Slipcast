package dev.mirror.app.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
enum class PointerMode {
    /** El dedo mueve el cursor como en un portátil. */
    @SerialName("trackpad") TRACKPAD,
    /** Se toca directamente donde se quiere pulsar. */
    @SerialName("direct") DIRECT,
}

/** Preferencias de este celular. Los valores por defecto deben servir sin tocar nada. */
@Serializable
data class AppSettings(
    /** Vacío: el modelo del celular. */
    val deviceName: String = "",
    val lanOnly: Boolean = false,

    // Ver y manejar el PC
    val quality: Quality = Quality.AUTO,
    val audio: Boolean = true,
    val pointerMode: PointerMode = PointerMode.TRACKPAD,
    val pointerSpeed: Float = 1f,
    val naturalScroll: Boolean = true,
    val haptics: Boolean = true,
    val shareClipboard: Boolean = true,
    val showStats: Boolean = false,
    /** Al abrir la app, entrar al PC sin tocar nada más si está despierto. */
    val enterOnOpen: Boolean = false,

    // Las notificaciones de este celular en el PC
    val alerts: Boolean = false,
    /** Las apps que la persona quitó, por su identificador. Las demás avisan todas. */
    val mutedApps: Set<String> = emptySet(),

    /** Este equipo se queda en casa para encender el PC desde fuera. */
    val helper: Boolean = false,
)
