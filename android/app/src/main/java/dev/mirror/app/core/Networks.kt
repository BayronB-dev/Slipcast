package dev.mirror.app.core

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities.TRANSPORT_CELLULAR
import android.net.NetworkCapabilities.TRANSPORT_ETHERNET
import android.net.NetworkCapabilities.TRANSPORT_VPN
import android.net.NetworkCapabilities.TRANSPORT_WIFI
import android.net.NetworkRequest
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** Las redes de este equipo. */
class Networks(context: Context) {
    /**
     * [active]: la que Android usa por defecto; null si no hay ninguna. [local]: las de Wi-Fi y cable,
     * también sin internet, por su [LocalNetwork.id].
     */
    data class State(val active: Network?, val local: List<String>)

    private val manager = context.getSystemService(ConnectivityManager::class.java)

    /** Se vigila desde que alguien la pide y mientras viva el proceso. */
    val state: StateFlow<State> by lazy {
        val current = MutableStateFlow(State(manager.activeNetwork, local().map { it.id }))
        manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = current.update { it.copy(active = network) }
            override fun onLost(network: Network) = current.update { if (it.active == network) it.copy(active = null) else it }
        })
        val near = LinkedHashMap<Network, String>()
        val nearby = NetworkRequest.Builder().addTransportType(TRANSPORT_WIFI).addTransportType(TRANSPORT_ETHERNET).build()
        manager.registerNetworkCallback(nearby, object : ConnectivityManager.NetworkCallback() {
            override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
                near[network] = properties.id()
                current.update { it.copy(local = near.values.toList()) }
            }
            override fun onLost(network: Network) {
                near -= network
                current.update { it.copy(local = near.values.toList()) }
            }
        })
        current.asStateFlow()
    }

    /** Wi-Fi y cable, donde se puede difundir. */
    @Suppress("DEPRECATION") // Lo que la sustituye son avisos; aquí basta la foto del momento.
    fun local(): List<LocalNetwork> = manager.allNetworks.mapNotNull { network ->
        val abilities = manager.getNetworkCapabilities(network)
        val near = abilities != null && !abilities.hasTransport(TRANSPORT_VPN) &&
            (abilities.hasTransport(TRANSPORT_WIFI) || abilities.hasTransport(TRANSPORT_ETHERNET))
        if (!near) return@mapNotNull null
        val properties = manager.getLinkProperties(network)
        val broadcasts = properties?.linkAddresses.orEmpty().mapNotNull {
            (it.address as? Inet4Address)?.let { address -> broadcastOf(address, it.prefixLength) }
        }
        LocalNetwork(broadcasts, properties?.id().orEmpty(), network::bindSocket)
    }

    /**
     * Este celular está en alguna red donde puede haber un PC al lado. Además del Wi-Fi y el cable, la que él
     * mismo comparte: Android no la cuenta entre las suyas, y por eso se miran sus tarjetas de red.
     */
    @Suppress("DEPRECATION")
    fun neighbors(): Boolean {
        val far = manager.allNetworks.filter { network ->
            val abilities = manager.getNetworkCapabilities(network)
            abilities != null && (abilities.hasTransport(TRANSPORT_CELLULAR) || abilities.hasTransport(TRANSPORT_VPN))
        }.mapNotNull { manager.getLinkProperties(it)?.interfaceName }
        val cards = runCatching { NetworkInterface.getNetworkInterfaces()?.toList() }.getOrNull().orEmpty()
        return hasNeighbors(cards.filter(::isInUse).map { it.name }, far)
    }

    /** Con dirección IPv4, que es la que llevan los códigos. */
    private fun isInUse(card: NetworkInterface) =
        runCatching { card.isUp && !card.isLoopback }.getOrDefault(false) && card.inetAddresses.toList().any { it is Inet4Address }

    private fun LinkProperties.id(): String {
        val own = linkAddresses.firstOrNull { it.address is Inet4Address } ?: return ""
        val router = routes.firstOrNull { it.isDefaultRoute && it.gateway is Inet4Address }?.gateway
        return networkId(own.address as Inet4Address, own.prefixLength, router)
    }
}

/**
 * Si alguna de esas tarjetas de red no lleva lejos. [far]: las de los datos móviles y las VPN. En una red
 * móvil sin IPv4, Android les pone otra encima que se llama igual con `v4-` delante.
 */
internal fun hasNeighbors(cards: List<String>, far: List<String>): Boolean = cards.any { it.removePrefix("v4-") !in far }

/**
 * Con qué se reconoce una red sin pedir el permiso de ubicación: su rango de direcciones y su router.
 * Otra casa puede tener los mismos, así que sirve para descartar, no para asegurar.
 */
internal fun networkId(own: Inet4Address, prefix: Int, router: InetAddress?): String {
    val base = own.address
    for (bit in prefix.coerceIn(0, 32) until 32) base[bit / 8] = (base[bit / 8].toInt() and (0x80 shr bit % 8).inv()).toByte()
    return "${InetAddress.getByAddress(base).hostAddress}/$prefix ${router?.hostAddress.orEmpty()}".trim()
}
