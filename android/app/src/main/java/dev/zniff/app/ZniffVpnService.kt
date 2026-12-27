package dev.zniff.app

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Binder
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import dev.zniff.tun.TunJsonPayloads
import dev.zniff.tun.ZniffTunBridge
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Foreground Android [VpnService] hosting the `zniff-tun` userspace TCP/IP + MITM engine.
 *
 * Establishes a local TUN interface (`10.0.0.2/24` + `fd7a:115c:a1e0::2/64`), guards against
 * self-routing loops, detaches the TUN fd to [ZniffTunBridge.nativeStartFd], delegates persistent
 * notification updates to [VpnNotificationHelper], reports memory pressure, and streams live
 * status/ring updates.
 */
class ZniffVpnService : VpnService() {

    data class VpnRuntimeSnapshot(
        val active: Boolean = false,
        val mode: String = TunJsonPayloads.MODE_LOCAL_MITM,
        val bytesIn: Long = 0L,
        val bytesOut: Long = 0L,
        val uptimeSecs: Long = 0L,
        val flowsCount: Long = 0L,
        val memoryPressure: Boolean = false,
        val error: String? = null,
    ) {
        fun toHostEventMap(): Map<String, Any?> = linkedMapOf(
            "active" to active,
            "mode" to mode,
            "bytes_in" to bytesIn,
            "bytes_out" to bytesOut,
            "uptime_secs" to uptimeSecs,
            "memory_pressure" to memoryPressure,
            "error" to error,
        )
    }

    data class VpnStartRequest(
        val mode: String,
        val ringDir: String,
        val caDir: String,
        val allowHosts: String,
        val rulesText: String,
        val bypassText: String,
        val dnsMode: String,
        val dropQuicOnFakeDns: Boolean,
        val bridgeJson: String?,
        val allowedPackages: List<String>,
        val disallowedPackages: List<String>,
    ) {
        companion object {
            fun fromIntent(intent: Intent): VpnStartRequest = VpnStartRequest(
                mode = intent.getStringExtra(EXTRA_MODE) ?: TunJsonPayloads.MODE_LOCAL_MITM,
                ringDir = intent.getStringExtra(EXTRA_RING_DIR).orEmpty(),
                caDir = intent.getStringExtra(EXTRA_CA_DIR).orEmpty(),
                allowHosts = intent.getStringExtra(EXTRA_ALLOW_HOSTS).orEmpty(),
                rulesText = intent.getStringExtra(EXTRA_RULES_TEXT).orEmpty(),
                bypassText = intent.getStringExtra(EXTRA_BYPASS_TEXT).orEmpty(),
                dnsMode = intent.getStringExtra(EXTRA_DNS_MODE) ?: TunJsonPayloads.DNS_FAKE_DNS,
                dropQuicOnFakeDns = intent.getBooleanExtra(EXTRA_DROP_QUIC_ON_FAKEDNS, true),
                bridgeJson = intent.getStringExtra(EXTRA_BRIDGE_JSON),
                allowedPackages = intent.getStringArrayListExtra(EXTRA_ALLOWED_PACKAGES) ?: emptyList(),
                disallowedPackages = intent.getStringArrayListExtra(EXTRA_DISALLOWED_PACKAGES) ?: emptyList(),
            )
        }
    }

    interface VpnEventListener {
        fun onVpnStateChanged(state: VpnRuntimeSnapshot)
        fun onRingUpdated(epoch: Long, rev: Long)
        fun onBridgeDisconnected(reason: String)
    }

    inner class LocalBinder : Binder() {
        fun service(): ZniffVpnService = this@ZniffVpnService
    }

    private val binder = LocalBinder()
    private val engineExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "zniff-vpn-ctl").apply { isDaemon = true }
    }
    private val tickerExecutor: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "zniff-vpn-tick").apply { isDaemon = true }
    }

    private data class NotificationDigest(
        val active: Boolean,
        val mode: String,
        val memoryPressure: Boolean,
        val flowsCount: Long,
        val formattedBytesIn: String,
        val formattedBytesOut: String,
    )

    private data class EmittedStateKey(
        val active: Boolean,
        val mode: String,
        val memoryPressure: Boolean,
        val error: String?,
    )

    private val handleLock = Any()
    private val notificationLock = Any()
    private var tunHandle: Long = 0L
    private var tickerFuture: ScheduledFuture<*>? = null
    private var startedElapsedMs: Long = 0L
    private var lastRingEpoch: Long = 0L
    private var lastRingBytes: Long = -1L
    private var lastPollPacketsIn: Long = -1L
    private var lastPollPacketsOut: Long = -1L
    private var ticksSinceMemoryPoll: Int = 0
    private var lastNotificationAtMs: Long = 0L
    private var lastNotificationDigest: NotificationDigest? = null
    private var lastEmittedState: EmittedStateKey? = null
    private val ringRevCounter = AtomicLong(0L)
    private val activityManager: ActivityManager? by lazy {
        getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
    }
    private val powerManager: PowerManager? by lazy {
        getSystemService(Context.POWER_SERVICE) as? PowerManager
    }
    private val pageSizeBytes: Long by lazy {
        Os.sysconf(OsConstants._SC_PAGESIZE)
    }

    override fun onBind(intent: Intent?): IBinder {
        return if (intent?.action == SERVICE_INTERFACE) {
            super.onBind(intent) ?: binder
        } else {
            binder
        }
    }

    override fun onCreate() {
        super.onCreate()
        VpnNotificationHelper.ensureChannel(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START -> {
                val req = VpnStartRequest.fromIntent(intent)
                promoteForegroundNotification(req.mode)
                engineExecutor.execute { startCaptureInternal(req) }
            }
            ACTION_STOP -> {
                stopCaptureAsync(error = null, stopService = true)
            }
            ACTION_RELOAD_RULES -> {
                val payloadJson = intent.getStringExtra(EXTRA_RULES_JSON) ?: return START_NOT_STICKY
                engineExecutor.execute { reloadRulesInternal(payloadJson) }
            }
            ACTION_SET_MODE -> {
                val mode = intent.getStringExtra(EXTRA_MODE) ?: TunJsonPayloads.MODE_LOCAL_MITM
                val modeJson = intent.getStringExtra(EXTRA_MODE_JSON) ?: return START_NOT_STICKY
                engineExecutor.execute { setModeInternal(mode, modeJson) }
            }
            ACTION_CLEAR_RING -> {
                val ringDir = intent.getStringExtra(EXTRA_RING_DIR).orEmpty()
                engineExecutor.execute { clearRingInternal(ringDir) }
            }
            ACTION_QUERY_STATUS -> {
                emitState(snapshotRef.get())
            }
        }
        return START_NOT_STICKY
    }

    override fun onRevoke() {
        Log.i(TAG, "VPN revoked by Android system or another VPN app")
        stopCaptureAsync(error = "VPN revoked by system", stopService = true)
        super.onRevoke()
    }

    override fun onDestroy() {
        stopCaptureInternal(error = null)
        tickerExecutor.shutdownNow()
        engineExecutor.shutdownNow()
        super.onDestroy()
    }

    private fun startCaptureInternal(req: VpnStartRequest) {
        stopCaptureInternal(error = null)
        var handle = 0L
        var establishedPfd: ParcelFileDescriptor? = null
        try {
            File(req.caDir).mkdirs()
            File(req.ringDir).mkdirs()

            val deviceLabel = Build.MODEL?.takeIf { it.isNotBlank() } ?: "Android"
            val bridgeObj = req.bridgeJson?.takeIf { it.isNotBlank() }?.let(::JSONObject)
            val tunConfig = TunJsonPayloads.buildTunConfigJson(
                caDir = req.caDir,
                ringDir = req.ringDir,
                mode = req.mode,
                dnsMode = req.dnsMode,
                dropQuicOnFakeDns = req.dropQuicOnFakeDns,
                allowHosts = req.allowHosts,
                rulesText = req.rulesText,
                bypassText = req.bypassText,
                bridge = bridgeObj,
                deviceLabel = deviceLabel,
                mtu = DEFAULT_TUN_MTU,
            )

            establishedPfd = buildVpnInterface(req.allowedPackages, req.disallowedPackages)
                ?: throw IllegalStateException(
                    "VpnService.Builder.establish() returned null (VPN permission missing)",
                )

            handle = ZniffTunBridge.nativeCreate(tunConfig.toString())
            val detachedFd = establishedPfd.detachFd()
            // Ownership of detachedFd transferred to Rust; prevent double-close in catch.
            establishedPfd = null
            ZniffTunBridge.nativeStartFd(handle, detachedFd, true)

            synchronized(handleLock) {
                tunHandle = handle
                startedElapsedMs = SystemClock.elapsedRealtime()
                lastRingEpoch = 0L
                lastRingBytes = -1L
                lastPollPacketsIn = -1L
                lastPollPacketsOut = -1L
                ticksSinceMemoryPoll = 0
            }

            val initialState = VpnRuntimeSnapshot(
                active = true,
                mode = req.mode,
                bytesIn = 0L,
                bytesOut = 0L,
                uptimeSecs = 0L,
                flowsCount = 0L,
                memoryPressure = false,
                error = null,
            )
            updateSnapshotAndNotify(initialState)
            startTickerLocked()
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to start ZniffVpnService", t)
            runCatching { establishedPfd?.close() }
            if (handle != 0L) {
                runCatching { ZniffTunBridge.nativeDestroy(handle) }
            }
            val failed = VpnRuntimeSnapshot(
                active = false,
                mode = req.mode,
                error = t.message ?: t.javaClass.simpleName,
            )
            updateSnapshotAndNotify(failed)
            stopForegroundCompat()
            stopSelf()
        }
    }

    private fun buildVpnInterface(
        allowedPackages: List<String>,
        disallowedPackages: List<String>,
    ): ParcelFileDescriptor? {
        val builder = Builder()
            .setSession(getString(R.string.app_name))
            .setMtu(DEFAULT_TUN_MTU)
            .addAddress(TUN_IPV4_CLIENT, 24)
            .addRoute("0.0.0.0", 0)
            .addDnsServer(TUN_IPV4_DNS)
            .addAddress(TUN_IPV6_CLIENT, 64)
            .addRoute("::", 0)
            .addDnsServer(TUN_IPV6_DNS)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            builder.setMetered(false)
        }

        // Android VpnService.Builder forbids calling both addAllowedApplication and addDisallowedApplication.
        // In allowlist mode, excluding `packageName` prevents zniff self-routing; otherwise addDisallowedApplication(packageName)
        // is mandatory so upstream/sync/replay sockets never re-enter TUN.
        val filteredAllowed = allowedPackages
            .map { it.trim() }
            .filter { it.isNotEmpty() && it != packageName }
            .distinct()

        if (filteredAllowed.isNotEmpty()) {
            var applied = 0
            for (pkg in filteredAllowed) {
                try {
                    builder.addAllowedApplication(pkg)
                    applied++
                } catch (_: PackageManager.NameNotFoundException) {
                    Log.w(TAG, "Skipping unknown allowed package: $pkg")
                }
            }
            if (applied == 0) {
                builder.addDisallowedApplication(packageName)
            }
        } else {
            builder.addDisallowedApplication(packageName)
            val extraDisallowed = disallowedPackages
                .map { it.trim() }
                .filter { it.isNotEmpty() && it != packageName }
                .distinct()
            for (pkg in extraDisallowed) {
                try {
                    builder.addDisallowedApplication(pkg)
                } catch (_: PackageManager.NameNotFoundException) {
                    Log.w(TAG, "Skipping unknown disallowed package: $pkg")
                }
            }
        }
        return builder.establish()
    }

    private fun reloadRulesInternal(payloadJson: String) {
        val handle = synchronized(handleLock) { tunHandle }
        if (handle == 0L) return
        try {
            ZniffTunBridge.nativeReloadRules(handle, payloadJson)
        } catch (t: Throwable) {
            Log.e(TAG, "nativeReloadRules failed", t)
            emitState(snapshotRef.get().copy(error = t.message ?: "Rule reload failed"))
        }
    }

    private fun setModeInternal(mode: String, modeJson: String) {
        val handle = synchronized(handleLock) { tunHandle }
        if (handle == 0L) {
            val prev = snapshotRef.get()
            val next = prev.copy(mode = mode, error = null)
            snapshotRef.set(next)
            emitStateIfChanged(next)
            return
        }
        try {
            ZniffTunBridge.nativeSetMode(handle, modeJson)
            val next = snapshotRef.get().copy(mode = mode, error = null)
            updateSnapshotAndNotify(next)
        } catch (t: Throwable) {
            Log.e(TAG, "nativeSetMode failed", t)
            emitStateIfChanged(snapshotRef.get().copy(error = t.message ?: "Mode switch failed"))
        }
    }

    private fun clearRingInternal(ringDir: String) {
        val handle = synchronized(handleLock) { tunHandle }
        if (handle != 0L) {
            try {
                ZniffTunBridge.nativeClearRing(handle)
                val stats = ZniffTunBridge.parseStats(ZniffTunBridge.nativeStatsJson(handle))
                lastRingEpoch = stats.ringEpoch
                lastRingBytes = stats.ringTotalBytes
                val rev = ringRevCounter.incrementAndGet()
                emitRingUpdated(stats.ringEpoch, rev)
            } catch (t: Throwable) {
                Log.e(TAG, "nativeClearRing failed", t)
            }
            return
        }
        if (ringDir.isNotBlank()) {
            runCatching {
                File(ringDir).listFiles()
                    ?.filter { it.isFile && it.name.startsWith("seg-") && it.name.endsWith(".ring") }
                    ?.forEach { it.delete() }
            }
        }
        val rev = ringRevCounter.incrementAndGet()
        emitRingUpdated(lastRingEpoch + 1L, rev)
    }

    private fun stopCaptureAsync(error: String?, stopService: Boolean) {
        engineExecutor.execute {
            stopCaptureInternal(error)
            if (stopService) {
                stopForegroundCompat()
                stopSelf()
            }
        }
    }

    private fun stopCaptureInternal(error: String?) {
        val handle: Long
        synchronized(handleLock) {
            tickerFuture?.cancel(false)
            tickerFuture = null
            handle = tunHandle
            tunHandle = 0L
            startedElapsedMs = 0L
        }
        if (handle != 0L) {
            runCatching { ZniffTunBridge.nativeStop(handle) }
            runCatching { ZniffTunBridge.nativeDestroy(handle) }
        }
        val prev = snapshotRef.get()
        if (prev.active || error != null) {
            val stopped = prev.copy(active = false, error = error)
            snapshotRef.set(stopped)
            synchronized(notificationLock) {
                lastNotificationDigest = null
                lastNotificationAtMs = 0L
            }
            emitStateIfChanged(stopped)
            if (prev.mode == TunJsonPayloads.MODE_DESKTOP_BRIDGE && !error.isNullOrBlank()) {
                emitBridgeDisconnected(error)
            }
        }
    }

    private fun startTickerLocked() {
        synchronized(handleLock) {
            tickerFuture?.cancel(false)
            tickerFuture = tickerExecutor.scheduleWithFixedDelay(
                { pollStatsAndMemory() },
                TICK_INTERVAL_MS,
                TICK_INTERVAL_MS,
                TimeUnit.MILLISECONDS,
            )
        }
    }

    private fun pollStatsAndMemory() {
        val handle: Long
        val startedMs: Long
        synchronized(handleLock) {
            handle = tunHandle
            startedMs = startedElapsedMs
        }
        if (handle == 0L) return

        try {
            val stats = ZniffTunBridge.parseStats(ZniffTunBridge.nativeStatsJson(handle))
            val shouldMeasureMemory = synchronized(handleLock) {
                val trafficActive = lastPollPacketsIn < 0L ||
                    stats.packetsIn != lastPollPacketsIn ||
                    stats.packetsOut != lastPollPacketsOut
                lastPollPacketsIn = stats.packetsIn
                lastPollPacketsOut = stats.packetsOut
                if (trafficActive || ticksSinceMemoryPoll >= IDLE_MEMORY_POLL_TICKS) {
                    ticksSinceMemoryPoll = 0
                    true
                } else {
                    ticksSinceMemoryPoll++
                    false
                }
            }
            val underPressure = if (shouldMeasureMemory) {
                val (availBytes, rssBytes) = readProcessMemoryBytes()
                ZniffTunBridge.nativeReportMemory(handle, availBytes, rssBytes)
            } else {
                stats.memoryPressureActive
            }
            val uptimeSecs = if (startedMs > 0L) {
                ((SystemClock.elapsedRealtime() - startedMs) / 1000L).coerceAtLeast(0L)
            } else {
                0L
            }

            if (stats.ringEpoch != lastRingEpoch || stats.ringTotalBytes != lastRingBytes) {
                lastRingEpoch = stats.ringEpoch
                lastRingBytes = stats.ringTotalBytes
                val rev = ringRevCounter.incrementAndGet()
                emitRingUpdated(stats.ringEpoch, rev)
            }

            val next = snapshotRef.get().copy(
                active = true,
                bytesIn = stats.bytesIn,
                bytesOut = stats.bytesOut,
                uptimeSecs = uptimeSecs,
                flowsCount = stats.totalFlows,
                memoryPressure = underPressure || stats.memoryPressureActive,
                error = null,
            )
            updateSnapshotAndNotify(next)
        } catch (t: Throwable) {
            Log.w(TAG, "Stats/memory poll warning: ${t.message}")
        }
    }

    private fun readProcessMemoryBytes(): Pair<Long, Long> {
        val avail = runCatching {
            val am = activityManager
            if (am != null) {
                val info = ActivityManager.MemoryInfo()
                am.getMemoryInfo(info)
                info.availMem
            } else {
                -1L
            }
        }.getOrDefault(-1L)

        val rss = runCatching {
            val pages = parseStatmResidentPages(File("/proc/self/statm").readText())
            val pageSize = pageSizeBytes
            if (pages > 0L && pageSize > 0L) pages * pageSize else -1L
        }.getOrDefault(-1L)

        return avail to rss
    }

    private fun updateSnapshotAndNotify(state: VpnRuntimeSnapshot) {
        snapshotRef.set(state)
        if (state.active) {
            maybeUpdateNotification(state)
        } else {
            synchronized(notificationLock) {
                lastNotificationDigest = null
                lastNotificationAtMs = 0L
            }
        }
        emitStateIfChanged(state)
    }

    private fun maybeUpdateNotification(state: VpnRuntimeSnapshot) {
        if (powerManager?.isInteractive == false) {
            return
        }
        val digest = buildNotificationDigest(state)
        val nowMs = SystemClock.elapsedRealtime()
        val shouldNotify = synchronized(notificationLock) {
            val changed = digest != lastNotificationDigest
            val due = lastNotificationAtMs == 0L || (nowMs - lastNotificationAtMs) >= NOTIFICATION_THROTTLE_MS
            if (changed && due) {
                lastNotificationDigest = digest
                lastNotificationAtMs = nowMs
                true
            } else {
                false
            }
        }
        if (shouldNotify) {
            VpnNotificationHelper.update(this, state)
        }
    }

    private fun buildNotificationDigest(state: VpnRuntimeSnapshot): NotificationDigest = NotificationDigest(
        active = state.active,
        mode = state.mode,
        memoryPressure = state.memoryPressure,
        flowsCount = state.flowsCount,
        formattedBytesIn = VpnNotificationHelper.formatByteCount(state.bytesIn),
        formattedBytesOut = VpnNotificationHelper.formatByteCount(state.bytesOut),
    )

    private fun emitStateIfChanged(state: VpnRuntimeSnapshot) {
        val key = EmittedStateKey(state.active, state.mode, state.memoryPressure, state.error)
        val changed = synchronized(handleLock) {
            if (key != lastEmittedState) {
                lastEmittedState = key
                true
            } else {
                false
            }
        }
        if (changed) {
            emitState(state)
        }
    }

    private fun promoteForegroundNotification(mode: String) {
        val initial = snapshotRef.get().copy(active = true, mode = mode)
        val notification = VpnNotificationHelper.build(this, initial)
        synchronized(notificationLock) {
            lastNotificationDigest = buildNotificationDigest(initial)
            lastNotificationAtMs = SystemClock.elapsedRealtime()
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                VpnNotificationHelper.NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(VpnNotificationHelper.NOTIFICATION_ID, notification)
        }
    }

    private fun stopForegroundCompat() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    companion object {
        private const val TAG = "ZniffVpnService"
        private const val TICK_INTERVAL_MS = 500L
        private const val NOTIFICATION_THROTTLE_MS = 2000L
        private const val IDLE_MEMORY_POLL_TICKS = 6

        private fun parseStatmResidentPages(statmText: String): Long {
            val len = statmText.length
            var idx = 0
            while (idx < len && statmText[idx].isWhitespace()) idx++
            while (idx < len && !statmText[idx].isWhitespace()) idx++
            while (idx < len && statmText[idx].isWhitespace()) idx++
            if (idx >= len) return 0L
            var pages = 0L
            var sawDigit = false
            while (idx < len) {
                val ch = statmText[idx]
                if (ch !in '0'..'9') break
                sawDigit = true
                pages = pages * 10L + (ch - '0')
                idx++
            }
            return if (sawDigit) pages else 0L
        }

        const val DEFAULT_TUN_MTU = 1500
        const val TUN_IPV4_CLIENT = "10.0.0.2"
        const val TUN_IPV4_DNS = "10.0.0.1"
        const val TUN_IPV6_CLIENT = "fd7a:115c:a1e0::2"
        const val TUN_IPV6_DNS = "fd7a:115c:a1e0::1"

        const val ACTION_START = "dev.zniff.app.action.VPN_START"
        const val ACTION_STOP = "dev.zniff.app.action.VPN_STOP"
        const val ACTION_RELOAD_RULES = "dev.zniff.app.action.VPN_RELOAD_RULES"
        const val ACTION_SET_MODE = "dev.zniff.app.action.VPN_SET_MODE"
        const val ACTION_CLEAR_RING = "dev.zniff.app.action.VPN_CLEAR_RING"
        const val ACTION_QUERY_STATUS = "dev.zniff.app.action.VPN_QUERY_STATUS"

        const val EXTRA_MODE = "mode"
        const val EXTRA_RING_DIR = "ring_dir"
        const val EXTRA_CA_DIR = "ca_dir"
        const val EXTRA_ALLOW_HOSTS = "allow_hosts"
        const val EXTRA_RULES_TEXT = "rules_text"
        const val EXTRA_BYPASS_TEXT = "bypass_text"
        const val EXTRA_DNS_MODE = "dns_mode"
        const val EXTRA_DROP_QUIC_ON_FAKEDNS = "drop_quic_on_fakedns"
        const val EXTRA_BRIDGE_JSON = "bridge_json"
        const val EXTRA_RULES_JSON = "rules_json"
        const val EXTRA_MODE_JSON = "mode_json"
        const val EXTRA_ALLOWED_PACKAGES = "allowed_packages"
        const val EXTRA_DISALLOWED_PACKAGES = "disallowed_packages"

        private val snapshotRef = AtomicReference(VpnRuntimeSnapshot())
        private val listeners = CopyOnWriteArraySet<VpnEventListener>()

        fun currentSnapshot(): VpnRuntimeSnapshot = snapshotRef.get()

        fun addListener(listener: VpnEventListener) {
            listeners.add(listener)
        }

        fun removeListener(listener: VpnEventListener) {
            listeners.remove(listener)
        }

        private fun emitState(state: VpnRuntimeSnapshot) {
            for (listener in listeners) {
                listener.onVpnStateChanged(state)
            }
        }

        private fun emitRingUpdated(epoch: Long, rev: Long) {
            for (listener in listeners) {
                listener.onRingUpdated(epoch, rev)
            }
        }

        private fun emitBridgeDisconnected(reason: String) {
            for (listener in listeners) {
                listener.onBridgeDisconnected(reason)
            }
        }
    }
}
