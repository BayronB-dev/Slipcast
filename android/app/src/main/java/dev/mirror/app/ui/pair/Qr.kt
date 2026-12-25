package dev.mirror.app.ui.pair

import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

/**
 * Lo que enseña el PC, solo o detrás de un enlace; ver `mirror_proto::pairing`. Con otro número es de otra versión, y
 * también pasa: el núcleo contesta que hay que actualizar. En un enlace, los dos puntos pueden ir escritos como %3A.
 */
private val INVITE = Regex("(?:(?i:https://[^#]*#)SLIPCAST\\d+(?::|%3[Aa])|SLIPCAST\\d+:).*", RegexOption.DOT_MATCHES_ALL)

internal fun looksLikeInvite(text: String) = INVITE.matches(text.trim())

/**
 * Busca un código QR en el plano de luz de un cuadro de la cámara. [stride] es el largo real de
 * cada fila en [light], que suele traer relleno. [inverted]: claro sobre fondo oscuro.
 */
internal fun readQr(light: ByteArray, stride: Int, width: Int, height: Int, inverted: Boolean): String? {
    if (width > stride || light.size < stride * (height - 1) + width) return null
    val source = PlanarYUVLuminanceSource(light, stride, height, 0, 0, width, height, false)
    return try {
        QRCodeReader().decode(BinaryBitmap(HybridBinarizer(if (inverted) source.invert() else source)), HINTS).text
    } catch (_: ReaderException) {
        null
    }
}

private val HINTS = mapOf(DecodeHintType.TRY_HARDER to true)
