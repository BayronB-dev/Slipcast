package dev.mirror.app.ui

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.common.BitMatrix
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import dev.mirror.app.ui.pair.looksLikeInvite
import dev.mirror.app.ui.pair.readQr
import kotlin.math.cos
import kotlin.math.sin
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class QrTest {
    /** Como los del PC con dos direcciones: 37 bytes en base45, en el modo alfanumérico y con corrección M. */
    private val invite = "SLIPCAST1:" + Random(7).let { r -> List(56) { "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:".random(r) } }.joinToString("")
    private val code = coded(invite, ErrorCorrectionLevel.M)

    /** El que enseña el PC desde la 0.4.4: el mismo, tras una dirección tan larga como la de verdad, con la corrección que le queda. */
    private val link = "https://descargas-de-slipcast.para-ejemplos.app/#" + invite.replace("%", "%25").replace(" ", "%20")
    private val linked = coded(link, ErrorCorrectionLevel.L)

    private fun coded(text: String, correction: ErrorCorrectionLevel) =
        QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.ERROR_CORRECTION to correction))

    /** Un cuadro de la cámara apuntando al monitor: girado, con ruido, luz desigual y relleno al final de cada fila. */
    private fun frame(
        width: Int = 1280, height: Int = 720, stride: Int = 1344, pixels: Float = 5.5f, degrees: Double = 0.0,
        inverted: Boolean = false, noise: Int = 12, seed: Int = 1, code: BitMatrix = this.code,
    ): ByteArray {
        val random = Random(seed)
        val out = ByteArray(stride * height)
        val (c, s) = cos(Math.toRadians(degrees)) to sin(Math.toRadians(degrees))
        for (y in 0 until height) for (x in 0 until stride) {
            if (x >= width) { out[y * stride + x] = random.nextInt().toByte(); continue }
            val dx = x - width / 2.0
            val dy = y - height / 2.0
            val u = ((dx * c + dy * s) / pixels + code.width / 2.0).toInt()
            val v = ((-dx * s + dy * c) / pixels + code.height / 2.0).toInt()
            val dark = u in 0 until code.width && v in 0 until code.height && code.get(u, v)
            val light = 150 + 60 * x / width + random.nextInt(-noise, noise + 1)
            val value = if (dark != inverted) light / 5 else light
            out[y * stride + x] = value.coerceIn(0, 255).toByte()
        }
        return out
    }

    private fun read(frame: ByteArray, inverted: Boolean = false) = readQr(frame, 1344, 1280, 720, inverted)

    @Test
    fun lee_una_invitacion_completa_del_monitor() {
        assertEquals(invite, read(frame()))
        assertEquals("ladeado", invite, read(frame(degrees = 12.0)))
        assertEquals("con el celular en horizontal", invite, read(frame(degrees = 90.0)))
        assertEquals("con ruido", invite, read(frame(noise = 22)))
    }

    @Test
    fun se_lee_desde_lejos() {
        assertEquals("cuadros por lado, sin contar el borde", 33, code.width - 2 * 4)
        assertEquals("a la mitad de tamaño en la foto", invite, read(frame(pixels = 2.8f)))
    }

    /** A 2,8 puntos por cuadro equivale más o menos a un metro de un monitor de 24 pulgadas, con la ventana del PC al mínimo. */
    @Test
    fun el_que_ademas_descarga_la_app_tambien_se_lee_desde_lejos() {
        assertEquals("cuadros por lado, sin contar el borde", 41, linked.width - 2 * 4)
        for (seed in 1..5) for (degrees in listOf(0.0, 12.0, 90.0)) for (pixels in listOf(5.5f, 4f, 2.8f)) {
            assertEquals("$pixels a $degrees", link, read(frame(pixels = pixels, degrees = degrees, seed = seed, code = linked)))
        }
        assertTrue(looksLikeInvite(link))
    }

    @Test
    fun lee_un_codigo_claro_sobre_fondo_oscuro() {
        assertEquals(invite, read(frame(inverted = true), inverted = true))
    }

    @Test
    fun sin_codigo_no_inventa_nada() {
        assertNull(read(ByteArray(1344 * 720) { 120 }))
        assertNull(read(ByteArray(1344 * 720).also { Random(3).nextBytes(it) }))
        assertNull("un cuadro cortado no rompe nada", readQr(ByteArray(10), 1344, 1280, 720, false))
    }

    /** Los mismos casos que en `mirror_proto::pairing`: lo que aquí no pase, el núcleo no llega a verlo. Con otro número son de otra versión. */
    @Test
    fun distingue_las_invitaciones_de_otros_codigos() {
        for (good in listOf(invite, "  $invite\n", "https://ejemplo.app/u#$invite", "HTTPS://EJEMPLO.APP/U?x=1#$invite", "SLIPCAST3:ABC", "https://ejemplo.app/u#SLIPCAST10:ABC", "https://ejemplo.app/u#SLIPCAST1%3AABC", "https://ejemplo.app/u#SLIPCAST1%3aABC")) {
            assertTrue(good, looksLikeInvite(good))
        }
        val strange = listOf(
            "", "https://ejemplo.com", "https://otra.app/#seccion", "WIFI:S:casa;;", "SLIPCAST", "SLIPCAST:ABC", "SLIPCAST3", "SLIPCASTX:ABC", "slipcast1:ABC", "SLIPCAST1%3AABC", "#SLIPCAST1:",
            "http://ejemplo.app/u#$invite", "https://ejemplo.app/$invite", "ver https://ejemplo.app/u#$invite",
        )
        for (other in strange) assertFalse(other, looksLikeInvite(other))
    }
}
