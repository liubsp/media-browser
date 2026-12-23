package io.github.mediabrowser

import android.content.Context
import android.net.ConnectivityManager
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.net.Inet4Address

private const val SERVICE_TYPE = "_media-browser._tcp"
private const val RESOLVE_ATTEMPTS = 3
private const val RESOLVE_LIMIT_MS = 5_000L
private const val RESTART_MS = 5_000L

/**
 * Looks for libraries announced on the home network (mDNS). `changed` gets every library known so far, name to
 * address, on the main thread, each time one appears or goes.
 */
class Discovery(private val context: Context, private val changed: (Map<String, String>) -> Unit) {
    private val lock = context.applicationContext.getSystemService(WifiManager::class.java)
        ?.createMulticastLock("discovery")?.apply { setReferenceCounted(false) }
    private val main = Handler(Looper.getMainLooper())
    private val found = sortedMapOf<String, String>()
    private val waiting = ArrayDeque<Pair<NsdServiceInfo, Int>>()
    private val restart = Runnable { start() }
    private var search: Search? = null
    private var resolving: Resolve? = null
    private var resolver: NsdManager? = null

    fun start() {
        if (search != null) return
        lock?.acquire()
        search = Search(context.getSystemService(NsdManager::class.java)).also { it.begin() }
    }

    fun stop() {
        main.removeCallbacks(restart)
        search?.end()
        search = null
        lock?.release()
        resolving?.abandon()
        waiting.clear()
        found.clear()
    }

    /** A connection of its own to Android's service; a context shares one among all who ask it. */
    private fun connect(): NsdManager =
        context.createPackageContext(context.packageName, 0).getSystemService(NsdManager::class.java)

    /** One at a time, as Android wants it. */
    private fun resolveNext() {
        if (resolving != null) return
        val (service, attempt) = waiting.removeFirstOrNull() ?: return
        val services = resolver ?: connect().also { resolver = it }
        resolving = Resolve(services, service, attempt).also { it.begin() }
    }

    /** Asks for one library's address. Android gives no answer at all for one that is gone but still announced. */
    private inner class Resolve(
        private val services: NsdManager,
        private val service: NsdServiceInfo,
        private val attempt: Int,
    ) : NsdManager.ResolveListener {
        private val limit = Runnable {
            abandon()
            again()
        }

        @Suppress("DEPRECATION") // Its replacement needs Android 14.
        fun begin() {
            services.resolveService(service, this)
            main.postDelayed(limit, RESOLVE_LIMIT_MS)
        }

        /** Until Android 13 an unanswered request can't be ended and blocks its connection, so that is given up too. */
        fun abandon() {
            main.removeCallbacks(limit)
            resolving = null
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                resolver = null
                return
            }
            try {
                services.stopServiceResolution(this)
            } catch (_: IllegalArgumentException) {
                // It has just ended by itself.
            }
        }

        override fun onServiceResolved(info: NsdServiceInfo) = done {
            val address = info.attributes["url"]?.let { homeAddress(it.decodeToString()) }
            if (address != null) {
                found[service.serviceName] = address
                changed(found.toMap())
            }
            resolveNext()
        }

        override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done(::again)

        private fun done(then: () -> Unit) {
            main.post {
                if (resolving !== this) return@post
                main.removeCallbacks(limit)
                resolving = null
                then()
            }
        }

        private fun again() {
            if (attempt < RESOLVE_ATTEMPTS) waiting.addLast(service to attempt + 1)
            resolveNext()
        }
    }

    private inner class Search(private val services: NsdManager) : NsdManager.DiscoveryListener {
        private var started = false

        fun begin() = services.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, this)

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

        override fun onServiceFound(service: NsdServiceInfo) = whileCurrent {
            waiting.addLast(service to 1)
            resolveNext()
        }

        override fun onServiceLost(service: NsdServiceInfo) = whileCurrent {
            waiting.removeAll { it.first.serviceName == service.serviceName }
            if (found.remove(service.serviceName) != null) changed(found.toMap())
        }

        override fun onStartDiscoveryFailed(type: String, error: Int) = whileCurrent {
            search = null
            main.postDelayed(restart, RESTART_MS)
        }

        override fun onDiscoveryStopped(type: String) = Unit

        override fun onStopDiscoveryFailed(type: String, error: Int) = Unit

        private fun whileCurrent(action: () -> Unit) {
            main.post { if (search === this) action() }
        }
    }
}

/** The part of this device's address that its home network shares, such as `192.168.1.`, to type less. */
fun networkPrefix(context: Context): String? {
    val connections = context.getSystemService(ConnectivityManager::class.java)
    val address = connections.getLinkProperties(connections.activeNetwork)?.linkAddresses
        ?.map { it.address }?.firstOrNull { it is Inet4Address && it.isSiteLocalAddress }
    return address?.hostAddress?.let { it.substringBeforeLast('.') + "." }
}
