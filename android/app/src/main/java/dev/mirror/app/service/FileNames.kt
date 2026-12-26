package dev.mirror.app.service

/** El nombre lo elige el otro equipo: aquí deja de ser una ruta y pasa a ser solo un nombre. */
internal object FileNames {
    /** [nameless]: cómo llamar al que no trae ninguno. */
    fun clean(name: String, nameless: String): String {
        val plain = name.substringAfterLast('/').substringAfterLast('\\')
            .map { if (it.isISOControl() || it in FORBIDDEN || it in REORDERING) '_' else it }
            .joinToString("")
            .trim()
            .trimStart('.')
            .trim()
        if (plain.isEmpty()) return nameless
        val dot = plain.lastIndexOf('.')
        val hasExtension = dot > 0 && plain.length - dot <= MAX_EXTENSION
        val extension = if (hasExtension) plain.substring(dot) else ""
        return shorten(plain.dropLast(extension.length), MAX_BYTES - extension.toByteArray().size) + extension
    }

    /** Sin el punto y en minúsculas; vacía si no tiene. */
    fun extension(name: String): String = name.substringAfterLast('.', "").lowercase()

    /** Acaba en algo que dice de qué clase es, y no en lo que siga a un punto cualquiera: «Acta 26.12.2026», «Sr. Pérez». */
    fun saysItsKind(name: String): Boolean =
        extension(name).let { end -> end.length <= 10 && end.all { it in 'a'..'z' || it in '0'..'9' } && end.any { it in 'a'..'z' } }

    private fun shorten(text: String, maxBytes: Int): String {
        var bytes = 0
        var end = 0
        while (end < text.length) {
            val code = text.codePointAt(end)
            bytes += when {
                code < 0x80 -> 1
                code < 0x800 -> 2
                code < 0x10000 -> 3
                else -> 4
            }
            if (bytes > maxBytes) break
            end += Character.charCount(code)
        }
        return text.substring(0, end)
    }

    private const val FORBIDDEN = "\"*:<>?|"

    /** Marcas que invierten el sentido del texto y permiten disfrazar una extensión. */
    private const val REORDERING = "\u200E\u200F\u202A\u202B\u202C\u202D\u202E\u2066\u2067\u2068\u2069"
    private const val MAX_BYTES = 200
    private const val MAX_EXTENSION = 20
}
