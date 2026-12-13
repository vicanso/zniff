package dev.zniff.app

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.net.Inet4Address
import java.net.InetAddress
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Discovers paired/LAN `zniff` desktop instances via Android [NsdManager] on `_zniff._tcp.`.
 *
 * Matches `crates/zniff-mobile/src/host_bridge.rs::DiscoveredDesktop` (`id`, `name`, `host`,
 * `port`, `pair_uri`) and Desktop `app/src/mobile_mdns.rs` TXT entries (`id`, `name`, `port`, `v=1`).
 */
class MdnsDiscoveryHelper(context: Context) {
    private val nsdManager = context.applicationContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val mainHandler = Handler(Looper.getMainLooper())
    private val resolveExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "zniff-mdns-resolve").apply { isDaemon = true }
    }

    private val active = AtomicBoolean(false)
    private var activeListener: NsdManager.DiscoveryListener? = null
    private var pendingTimeout: Runnable? = null

    fun discover(
        timeoutMs: Long,
        onComplete: (List<Map<String, Any?>>) -> Unit,
    ) {
        val mgr = nsdManager
        if (mgr == null) {
            onComplete(emptyList())
            return
        }

        stop()

        val clampedMs = timeoutMs.coerceIn(500L, 10_000L)
        val peers = ConcurrentHashMap<String, Map<String, Any?>>()
        val finished = AtomicBoolean(false)

        fun finishDiscovery() {
            if (!finished.compareAndSet(false, true)) return
            stop()
            val sorted = peers.values.sortedBy { (it["name"] as? String).orEmpty() }
            mainHandler.post { onComplete(sorted) }
        }

        val discoveryListener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(regType: String) {
                Log.d(TAG, "mDNS discovery started for $regType")
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                if (!serviceInfo.serviceType.contains("_zniff")) return
                resolveService(mgr, serviceInfo) { resolved ->
                    val peer = toDiscoveredDesktop(resolved)
                    if (peer != null) {
                        val key = (peer["id"] as? String).orEmpty().ifEmpty {
                            "${peer["host"]}:${peer["port"]}"
                        }
                        peers[key] = peer
                    }
                }
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                // Keep snapshot consistent during short discovery window.
            }

            override fun onDiscoveryStopped(serviceType: String) {
                active.set(false)
            }

            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                Log.w(TAG, "mDNS start failed: code=$errorCode")
                active.set(false)
                finishDiscovery()
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {
                Log.w(TAG, "mDNS stop failed: code=$errorCode")
                active.set(false)
            }
        }

        activeListener = discoveryListener
        active.set(true)

        val timeoutTask = Runnable { finishDiscovery() }
        pendingTimeout = timeoutTask
        mainHandler.postDelayed(timeoutTask, clampedMs)

        try {
            mgr.discoverServices(NSD_SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, discoveryListener)
        } catch (t: Throwable) {
            Log.w(TAG, "discoverServices threw: ${t.message}")
            active.set(false)
            finishDiscovery()
        }
    }

    fun stop() {
        pendingTimeout?.let { mainHandler.removeCallbacks(it) }
        pendingTimeout = null
        val listener = activeListener
        activeListener = null
        if (listener != null && active.compareAndSet(true, false)) {
            runCatching { nsdManager?.stopServiceDiscovery(listener) }
        }
    }

    fun shutdown() {
        stop()
        resolveExecutor.shutdownNow()
    }

    @Suppress("DEPRECATION")
    private fun resolveService(
        mgr: NsdManager,
        serviceInfo: NsdServiceInfo,
        onResolved: (NsdServiceInfo) -> Unit,
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val cb = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {}
                override fun onServiceUpdated(updated: NsdServiceInfo) {
                    runCatching { mgr.unregisterServiceInfoCallback(this) }
                    onResolved(updated)
                }

                override fun onServiceLost() {}
                override fun onServiceInfoCallbackUnregistered() {}
            }
            runCatching {
                mgr.registerServiceInfoCallback(serviceInfo, resolveExecutor, cb)
            }
            return
        }

        runCatching {
            mgr.resolveService(
                serviceInfo,
                object : NsdManager.ResolveListener {
                    override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) {
                        Log.d(TAG, "mDNS resolve failed for ${info.serviceName}: $errorCode")
                    }

                    override fun onServiceResolved(resolved: NsdServiceInfo) {
                        onResolved(resolved)
                    }
                },
            )
        }
    }

    private fun toDiscoveredDesktop(info: NsdServiceInfo): Map<String, Any?>? {
        val hostAddr = selectBestAddress(info) ?: return null
        val attrs = readTxtAttributes(info)
        val txtPort = attrs["port"]?.toIntOrNull()
        val port = if (info.port > 0) info.port else (txtPort ?: 0)
        if (port <= 0) return null

        val id = attrs["id"]?.takeIf { it.isNotBlank() } ?: info.serviceName.orEmpty()
        val name = attrs["name"]?.takeIf { it.isNotBlank() } ?: info.serviceName.orEmpty()
        val pairUri = attrs["pair_uri"]?.takeIf { it.isNotBlank() }
            ?: attrs["uri"]?.takeIf { it.isNotBlank() }

        return linkedMapOf(
            "id" to id,
            "name" to name,
            "host" to hostAddr,
            "port" to port,
            "pair_uri" to pairUri,
        )
    }

    @Suppress("DEPRECATION")
    private fun selectBestAddress(info: NsdServiceInfo): String? {
        val addresses: List<InetAddress> = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            info.hostAddresses
        } else {
            listOfNotNull(info.host)
        }
        val preferred = addresses.firstOrNull { it is Inet4Address && !it.isLoopbackAddress }
            ?: addresses.firstOrNull { !it.isLoopbackAddress }
            ?: addresses.firstOrNull()
            ?: return null
        return preferred.hostAddress?.substringBefore('%')
    }

    private fun readTxtAttributes(info: NsdServiceInfo): Map<String, String> {
        val out = linkedMapOf<String, String>()
        info.attributes.forEach { (k, v) ->
            if (k != null && v != null) {
                out[k] = String(v, Charsets.UTF_8)
            }
        }
        return out
    }

    companion object {
        private const val TAG = "ZniffMdns"
        // Android NsdManager searches `_zniff._tcp.local.` when given `_zniff._tcp.`.
        const val NSD_SERVICE_TYPE = "_zniff._tcp."
    }
}
