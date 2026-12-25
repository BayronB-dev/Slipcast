package dev.mirror.app.service

/**
 * Listas de componentes como las guarda Android en sus ajustes: separadas por dos puntos
 * y, en los teclados, con los idiomas detrás de un punto y coma.
 */
internal object ComponentList {
    fun contains(list: String?, id: String): Boolean = entries(list).any { full(it) == full(id) }

    fun add(list: String?, id: String): String =
        if (contains(list, id)) list.orEmpty() else (entries(list) + id).joinToString(":")

    fun remove(list: String?, id: String): String = entries(list).filter { full(it) != full(id) }.joinToString(":")

    private fun entries(list: String?) = list.orEmpty().split(':').filter { it.isNotBlank() }

    /** `paquete/.Clase` y `paquete/paquete.Clase` son lo mismo. */
    private fun full(entry: String): String {
        val name = entry.substringBefore(';')
        val pkg = name.substringBefore('/')
        val cls = name.substringAfter('/', "")
        return if (cls.startsWith('.')) "$pkg/$pkg$cls" else name
    }
}
