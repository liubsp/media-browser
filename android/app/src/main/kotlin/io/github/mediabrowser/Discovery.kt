package io.github.mediabrowser

import android.content.Context
import android.net.ConnectivityManager
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import java.net.Inet4Address

private const val SERVICE_TYPE = "_media-browser._tcp"
private const val RESOLVE_ATTEMPTS = 3

/**
 * Looks for libraries announced on the home network (mDNS). `changed` gets every library known so far, name to
 * address, on the main thread, each time one appears or goes.
 */
class Discovery(context: Context, private val changed: (Map<String, String>) -> Unit) {
    private val services = context.getSystemService(NsdManager::class.java)
    private val lock = context.applicationContext.getSystemService(WifiManager::class.java)
        ?.createMulticastLock("discovery")?.apply { setReferenceCounted(false) }
    private val main = Handler(Looper.getMainLooper())
    private val found = sortedMapOf<String, String>()
    private val waiting = ArrayDeque<Pair<NsdServiceInfo, Int>>()
    private var resolving = false
    private var search: Search? = null

    fun start() {
        if (search != null) return
        lock?.acquire()
        search = Search().also { services.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, it) }
    }

    fun stop() {
        val running = search ?: return
        search = null
        running.end()
        lock?.release()
        waiting.clear()
        found.clear()
    }

    /** Android resolves one service at a time and sometimes fails at first. */
    private fun resolveNext(from: Search) {
        if (resolving || from !== search) return
        val (service, attempt) = waiting.removeFirstOrNull() ?: return
        resolving = true
        @Suppress("DEPRECATION") // Its replacement needs Android 14.
        services.resolveService(service, object : NsdManager.ResolveListener {
            override fun onServiceResolved(info: NsdServiceInfo) = done {
                val address = info.attributes["url"]?.let { homeAddress(it.decodeToString()) }
                if (address != null) {
                    found[service.serviceName] = address
                    changed(found.toMap())
                }
            }

            override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done {
                if (attempt < RESOLVE_ATTEMPTS) waiting.addLast(service to attempt + 1)
            }

            private fun done(then: () -> Unit) {
                main.post {
                    resolving = false
                    if (from === search) then()
                    search?.let(::resolveNext)
                }
            }
        })
    }

    private inner class Search : NsdManager.DiscoveryListener {
        private var started = false

        /** Ending a search that hasn't started yet is an error, so that waits until it has. */
        fun end() {
            if (started) services.stopServiceDiscovery(this)
        }

        override fun onDiscoveryStarted(type: String) {
            main.post {
                started = true
                if (search !== this) end()
            }
        }

        override fun onServiceFound(service: NsdServiceInfo) {
            main.post {
                if (search === this) {
                    waiting.addLast(service to 1)
                    resolveNext(this)
                }
            }
        }

        override fun onServiceLost(service: NsdServiceInfo) {
            main.post {
                if (search === this) {
                    waiting.removeAll { it.first.serviceName == service.serviceName }
                    if (found.remove(service.serviceName) != null) changed(found.toMap())
                }
            }
        }

        override fun onDiscoveryStopped(type: String) = Unit

        override fun onStartDiscoveryFailed(type: String, error: Int) = Unit

        override fun onStopDiscoveryFailed(type: String, error: Int) = Unit
    }
}

/** The part of this device's address that its home network shares, such as `192.168.1.`, to type less. */
fun networkPrefix(context: Context): String? {
    val connections = context.getSystemService(ConnectivityManager::class.java)
    val address = connections.getLinkProperties(connections.activeNetwork)?.linkAddresses
        ?.map { it.address }?.firstOrNull { it is Inet4Address && it.isSiteLocalAddress }
    return address?.hostAddress?.let { it.substringBeforeLast('.') + "." }
}
