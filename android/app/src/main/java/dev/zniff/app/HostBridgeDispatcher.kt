package dev.zniff.app

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.provider.OpenableColumns
import android.util.Base64
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import com.longbridge.nsh.NshHostReply
import com.longbridge.nsh.NshView
import dev.zniff.tun.TunJsonPayloads
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors

/**
 * Dispatches all `zniff-mobile` [HostCommand] methods from `crates/zniff-mobile/src/host_bridge.rs`
 * and forwards native [HostEvent] notifications back into [NshView.send].
 */
class HostBridgeDispatcher(
    private val activity: ComponentActivity,
    private val nshView: NshView,
    private val caDir: File,
    private val ringDir: File,
) : ZniffVpnService.VpnEventListener {

    private val mdnsHelper = MdnsDiscoveryHelper(activity)
    private val caProbeExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "zniff-ca-probe").apply { isDaemon = true }
    }
    @Volatile
    private var released = false

    private var pendingVpnStart: PendingVpnStart? = null
    private var pendingCaReply: NshHostReply? = null
    private var pendingCaSha256: String? = null
    private var pendingP12Import: PendingP12Import? = null
    private var pendingQrReply: NshHostReply? = null
    private var latestMode: String = TunJsonPayloads.MODE_LOCAL_MITM

    private data class PendingVpnStart(
        val payload: Map<String, Any?>,
        val reply: NshHostReply,
    )

    private data class PendingP12Import(
        val password: String,
        val reply: NshHostReply,
    )

    private val vpnConsentLauncher: ActivityResultLauncher<Intent> =
        activity.registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val pending = pendingVpnStart ?: return@registerForActivityResult
            pendingVpnStart = null
            if (result.resultCode == Activity.RESULT_OK) {
                launchVpnStartService(pending.payload)
                pending.reply.resolve(mapOf("ok" to true, "active" to true))
            } else {
                val msg = activity.getString(R.string.vpn_permission_denied)
                sendEvent(
                    EVENT_VPN_STATE_CHANGED,
                    linkedMapOf(
                        "active" to false,
                        "mode" to latestMode,
                        "bytes_in" to 0L,
                        "bytes_out" to 0L,
                        "uptime_secs" to 0L,
                        "memory_pressure" to false,
                        "error" to msg,
                    ),
                )
                pending.reply.reject(msg)
            }
        }

    private val notificationPermissionLauncher: ActivityResultLauncher<String> =
        activity.registerForActivityResult(ActivityResultContracts.RequestPermission()) { _ ->
            // Notification permission is optional; VPN foreground service still runs cleanly.
        }

    private val cameraPermissionLauncher: ActivityResultLauncher<String> =
        activity.registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) {
                launchQrScanner()
            } else {
                val msg = activity.getString(R.string.camera_permission_denied)
                Toast.makeText(activity, msg, Toast.LENGTH_SHORT).show()
                pendingQrReply?.reject(msg)
                pendingQrReply = null
            }
        }

    private val caInstallLauncher: ActivityResultLauncher<Intent> =
        activity.registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
            val reply = pendingCaReply
            val sha = pendingCaSha256
            pendingCaReply = null
            pendingCaSha256 = null

            val probe = CaTrustHelper.probeAndroidCaStore(caDir, sha)
            sendEvent(
                EVENT_CA_TRUST_CHANGED,
                linkedMapOf("trusted" to probe.trusted, "detail" to probe.detail),
            )
            reply?.resolve(linkedMapOf("trusted" to probe.trusted, "detail" to probe.detail))
        }

    private val openP12Launcher: ActivityResultLauncher<Array<String>> =
        activity.registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            val pending = pendingP12Import
            pendingP12Import = null
            if (uri == null || pending == null) {
                pending?.reply?.reject("PKCS#12 selection cancelled")
                return@registerForActivityResult
            }
            runCatching {
                CaTrustHelper.importP12FromUri(activity, uri, pending.password, caDir)
            }.onSuccess { (b64, probe) ->
                sendEvent(
                    EVENT_CA_TRUST_CHANGED,
                    linkedMapOf("trusted" to probe.trusted, "detail" to probe.detail),
                )
                pending.reply.resolve(linkedMapOf("ok" to true, "p12_base64" to b64, "trusted" to probe.trusted))
            }.onFailure { err ->
                val msg = err.message ?: "PKCS#12 import failed"
                Toast.makeText(activity, msg, Toast.LENGTH_LONG).show()
                sendEvent(
                    EVENT_CA_TRUST_CHANGED,
                    linkedMapOf("trusted" to false, "detail" to msg),
                )
                pending.reply.reject(msg)
            }
        }

    private val qrScanLauncher: ActivityResultLauncher<ScanOptions> =
        activity.registerForActivityResult(ScanContract()) { result ->
            val reply = pendingQrReply
            pendingQrReply = null
            val scanned = result.contents?.trim()
            if (!scanned.isNullOrEmpty()) {
                sendEvent(EVENT_SYNC_QR_SCANNED, linkedMapOf("uri" to scanned))
                reply?.resolve(linkedMapOf("uri" to scanned))
            } else {
                reply?.reject("QR scan cancelled")
            }
        }

    /** Registers all 18 `HostCommand` handlers and subscribes to [ZniffVpnService] and [BillingBridge]. */
    fun register() {
        ZniffVpnService.addListener(this)

        nshView.handle(CMD_VPN_START) { data, reply -> handleVpnStart(asMap(data), reply) }
        nshView.handle(CMD_VPN_STOP) { _, reply -> handleVpnStop(reply) }
        nshView.handle(CMD_VPN_STATUS) { _, reply -> handleVpnStatus(reply) }
        nshView.handle(CMD_VPN_SET_MODE) { data, reply -> handleVpnSetMode(asMap(data), reply) }
        nshView.handle(CMD_VPN_RELOAD_RULES) { data, reply -> handleVpnReloadRules(asMap(data), reply) }
        nshView.handle(CMD_VPN_CLEAR_RING) { data, reply -> handleVpnClearRing(asMap(data), reply) }
        nshView.handle(CMD_VPN_LIST_APPS) { _, reply -> handleVpnListApps(reply) }
        nshView.handle(CMD_VPN_SET_ALLOWED_APPS) { data, reply ->
            handleVpnSetAllowedApps(asMap(data), reply)
        }

        nshView.handle(CMD_CA_INSTALL) { data, reply -> handleCaInstall(asMap(data), reply) }
        nshView.handle(CMD_CA_PROBE_PLATFORM) { data, reply ->
            handleCaProbePlatform(asMap(data), reply)
        }
        nshView.handle(CMD_CA_IMPORT_P12) { data, reply -> handleCaImportP12(asMap(data), reply) }
        nshView.handle(CMD_CA_EXPORT_P12) { data, reply -> handleCaExportP12(asMap(data), reply) }

        nshView.handle(CMD_SYNC_SCAN_QR) { _, reply -> handleSyncScanQr(reply) }
        nshView.handle(CMD_SYNC_MDNS_DISCOVER) { data, reply -> handleMdnsDiscover(asMap(data), reply) }

        nshView.handle(CMD_SHARE_EXPORT_HAR) { data, reply -> handleShareExportHar(asMap(data), reply) }

        nshView.handle(CMD_BILLING_STATUS) { _, reply -> handleBillingStatus(reply) }
        nshView.handle(CMD_BILLING_PURCHASE) { data, reply ->
            handleBillingPurchase(asMap(data), reply)
        }
        nshView.handle(CMD_BILLING_RESTORE) { _, reply -> handleBillingRestore(reply) }

        if (BuildConfig.COMMERCIAL_ENABLED) {
            BillingBridge.initialize(activity) { snap ->
                if (!released && !activity.isDestroyed) {
                    sendEvent(EVENT_BILLING_UPDATED, snap)
                }
            }
        }
    }

    fun emitQrUri(uri: String) {
        if (uri.isNotBlank()) {
            sendEvent(EVENT_SYNC_QR_SCANNED, linkedMapOf("uri" to uri.trim()))
        }
    }

    fun handleIncomingHarUri(uri: Uri) {
        if (released) return
        caProbeExecutor.execute {
            runCatching {
                readHarPayloadFromUri(uri)
            }.onSuccess { (filename, harJson) ->
                if (!released && !activity.isDestroyed) {
                    activity.runOnUiThread {
                        if (!released && !activity.isDestroyed) {
                            sendEvent(
                                EVENT_SHARE_HAR_IMPORTED,
                                linkedMapOf("filename" to filename, "har_json" to harJson),
                            )
                        }
                    }
                }
            }.onFailure { err ->
                Log.w(TAG, "Failed to read incoming HAR URI: ${err.message}")
            }
        }
    }

    private fun readHarPayloadFromUri(uri: Uri): Pair<String, String> {
        var displayName: String? = null
        var reportedSize: Long = -1L
        runCatching {
            activity.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0) {
                        displayName = cursor.getString(nameIdx)
                    }
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        reportedSize = cursor.getLong(sizeIdx)
                    }
                }
            }
        }
        if (reportedSize > MAX_IMPORTED_HAR_BYTES) {
            error("HAR file exceeds 16 MB limit ($reportedSize bytes)")
        }
        val filename = displayName?.takeIf { it.isNotBlank() }
            ?: uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
            ?: "capture.har"
        val stream = activity.contentResolver.openInputStream(uri)
            ?: error("Unable to open HAR input stream")
        val bytes = stream.use { input ->
            val buffer = ByteArray(8192)
            val out = ByteArrayOutputStream()
            var total = 0
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                total += read
                if (total > MAX_IMPORTED_HAR_BYTES) {
                    error("HAR stream exceeds 16 MB limit")
                }
                out.write(buffer, 0, read)
            }
            out.toByteArray()
        }
        return filename to String(bytes, Charsets.UTF_8)
    }

    fun refreshCaTrustOnResume() {
        if (released) return
        caProbeExecutor.execute {
            val probe = CaTrustHelper.probeAndroidCaStore(caDir)
            if (!probe.trusted || released || activity.isDestroyed) {
                return@execute
            }
            activity.runOnUiThread {
                if (!released && !activity.isDestroyed) {
                    sendEvent(
                        EVENT_CA_TRUST_CHANGED,
                        linkedMapOf("trusted" to true, "detail" to probe.detail),
                    )
                }
            }
        }
    }

    fun refreshBillingOnResume() {
        if (released || activity.isDestroyed) return
        BillingBridge.initialize(activity) { snap ->
            if (!released && !activity.isDestroyed) {
                sendEvent(EVENT_BILLING_UPDATED, snap)
            }
        }
    }

    fun release() {
        released = true
        ZniffVpnService.removeListener(this)
        BillingBridge.release()
        mdnsHelper.shutdown()
        caProbeExecutor.shutdownNow()
    }

    override fun onVpnStateChanged(state: ZniffVpnService.VpnRuntimeSnapshot) {
        latestMode = state.mode
        sendEvent(EVENT_VPN_STATE_CHANGED, state.toHostEventMap())
    }

    override fun onRingUpdated(epoch: Long, rev: Long) {
        sendEvent(EVENT_RING_UPDATED, linkedMapOf("epoch" to epoch, "rev" to rev))
    }

    override fun onBridgeDisconnected(reason: String) {
        sendEvent(EVENT_SYNC_BRIDGE_DISCONNECTED, linkedMapOf("reason" to reason))
    }

    private fun handleVpnStart(payload: Map<String, Any?>, reply: NshHostReply) {
        maybeRequestPostNotifications()
        val mode = payload.string("mode", TunJsonPayloads.MODE_LOCAL_MITM)
        latestMode = mode

        val prepareIntent = VpnService.prepare(activity)
        if (prepareIntent != null) {
            pendingVpnStart = PendingVpnStart(payload, reply)
            vpnConsentLauncher.launch(prepareIntent)
            return
        }
        launchVpnStartService(payload)
        reply.resolve(mapOf("ok" to true, "active" to true))
    }

    private fun launchVpnStartService(payload: Map<String, Any?>) {
        val mode = payload.string("mode", TunJsonPayloads.MODE_LOCAL_MITM)
        val payloadRingDir = payload.string("ring_dir").ifBlank { ringDir.absolutePath }
        val payloadCaDir = payload.string("ca_dir").ifBlank { caDir.absolutePath }
        val allowHosts = payload.string("allow_hosts")
        val rulesText = payload.string("rules_text")
        val bypassText = payload.string("bypass_text")
        val dnsMode = payload.string("dns_mode", TunJsonPayloads.DNS_FAKE_DNS)
        val dropQuic = (payload["drop_quic_on_fakedns"] as? Boolean) ?: true
        val bridgeMap = payload["bridge"] as? Map<*, *>
        val bridgeJson = bridgeMap?.let { JSONObject(it).toString() }

        val allowedApps = ArrayList(FlavorCapabilities.selectedAllowedPackages(activity))
        val disallowedApps = ArrayList(FlavorCapabilities.selectedDisallowedPackages(activity))

        val intent = Intent(activity, ZniffVpnService::class.java).apply {
            action = ZniffVpnService.ACTION_START
            putExtra(ZniffVpnService.EXTRA_MODE, mode)
            putExtra(ZniffVpnService.EXTRA_RING_DIR, payloadRingDir)
            putExtra(ZniffVpnService.EXTRA_CA_DIR, payloadCaDir)
            putExtra(ZniffVpnService.EXTRA_ALLOW_HOSTS, allowHosts)
            putExtra(ZniffVpnService.EXTRA_RULES_TEXT, rulesText)
            putExtra(ZniffVpnService.EXTRA_BYPASS_TEXT, bypassText)
            putExtra(ZniffVpnService.EXTRA_DNS_MODE, dnsMode)
            putExtra(ZniffVpnService.EXTRA_DROP_QUIC_ON_FAKEDNS, dropQuic)
            putExtra(ZniffVpnService.EXTRA_BRIDGE_JSON, bridgeJson)
            putStringArrayListExtra(ZniffVpnService.EXTRA_ALLOWED_PACKAGES, allowedApps)
            putStringArrayListExtra(ZniffVpnService.EXTRA_DISALLOWED_PACKAGES, disallowedApps)
        }
        ContextCompat.startForegroundService(activity, intent)
    }

    private fun handleVpnStop(reply: NshHostReply) {
        val intent = Intent(activity, ZniffVpnService::class.java).apply {
            action = ZniffVpnService.ACTION_STOP
        }
        activity.startService(intent)
        reply.resolve(mapOf("ok" to true, "active" to false))
    }

    private fun handleVpnStatus(reply: NshHostReply) {
        val status = ZniffVpnService.currentSnapshot().toHostEventMap()
        sendEvent(EVENT_VPN_STATE_CHANGED, status)
        reply.resolve(status)
    }

    private fun handleVpnSetMode(payload: Map<String, Any?>, reply: NshHostReply) {
        val mode = payload.string("mode", TunJsonPayloads.MODE_LOCAL_MITM)
        latestMode = mode
        val bridgeObj = (payload["bridge"] as? Map<*, *>)?.let { JSONObject(it) }
        val deviceLabel = Build.MODEL?.takeIf { it.isNotBlank() } ?: "Android"
        val modeJson = TunJsonPayloads.buildCaptureModeJson(mode, bridgeObj, deviceLabel).toString()

        val intent = Intent(activity, ZniffVpnService::class.java).apply {
            action = ZniffVpnService.ACTION_SET_MODE
            putExtra(ZniffVpnService.EXTRA_MODE, mode)
            putExtra(ZniffVpnService.EXTRA_MODE_JSON, modeJson)
        }
        activity.startService(intent)
        reply.resolve(mapOf("ok" to true, "mode" to mode))
    }

    private fun handleVpnReloadRules(payload: Map<String, Any?>, reply: NshHostReply) {
        val rulesText = payload.string("rules_text")
        val bypassText = payload.string("bypass_text")
        val groupsList = payload["groups"] as? List<*>
        val groupsJson = groupsList?.let { JSONArray(it as Collection<*>) }
        val reloadJson = TunJsonPayloads.buildRulesReloadJson(rulesText, groupsJson, bypassText).toString()

        val intent = Intent(activity, ZniffVpnService::class.java).apply {
            action = ZniffVpnService.ACTION_RELOAD_RULES
            putExtra(ZniffVpnService.EXTRA_RULES_JSON, reloadJson)
        }
        activity.startService(intent)
        reply.resolve(mapOf("ok" to true))
    }

    private fun handleVpnClearRing(payload: Map<String, Any?>, reply: NshHostReply) {
        val targetRing = payload.string("ring_dir").ifBlank { ringDir.absolutePath }
        val intent = Intent(activity, ZniffVpnService::class.java).apply {
            action = ZniffVpnService.ACTION_CLEAR_RING
            putExtra(ZniffVpnService.EXTRA_RING_DIR, targetRing)
        }
        activity.startService(intent)
        reply.resolve(mapOf("ok" to true))
    }

    private fun handleVpnListApps(reply: NshHostReply) {
        if (released || activity.isDestroyed) {
            reply.reject("Host bridge released")
            return
        }
        runCatching {
            caProbeExecutor.execute {
                if (released || activity.isDestroyed) {
                    activity.runOnUiThread { reply.reject("Host bridge released") }
                    return@execute
                }
                val outcome = runCatching {
                    val apps = FlavorCapabilities.listCapturableApps(activity).map { entry ->
                        linkedMapOf<String, Any?>(
                            "package_name" to entry.packageName,
                            "display_name" to entry.displayName,
                            "is_system" to entry.isSystemApp,
                        )
                    }
                    val selected = FlavorCapabilities.selectedAllowedPackages(activity)
                    linkedMapOf<String, Any?>(
                        "supported" to true,
                        "full_list" to FlavorCapabilities.SUPPORTS_FULL_APP_LIST,
                        "apps" to apps,
                        "selected_packages" to selected,
                    )
                }
                if (released || activity.isDestroyed) return@execute
                activity.runOnUiThread {
                    if (released || activity.isDestroyed) {
                        reply.reject("Host bridge released")
                        return@runOnUiThread
                    }
                    outcome.onSuccess { payload ->
                        reply.resolve(payload)
                    }.onFailure { err ->
                        reply.reject(err.message ?: "Failed to list capturable apps")
                    }
                }
            }
        }.onFailure {
            reply.reject("Host bridge released")
        }
    }

    private fun handleVpnSetAllowedApps(payload: Map<String, Any?>, reply: NshHostReply) {
        val rawList = payload["packages"] as? List<*>
        val pkgs = rawList
            ?.mapNotNull { (it as? String)?.trim()?.takeIf(String::isNotEmpty) }
            ?: emptyList()
        FlavorCapabilities.setSelectedAllowedPackages(activity, pkgs)
        val updated = FlavorCapabilities.selectedAllowedPackages(activity)
        reply.resolve(
            linkedMapOf(
                "ok" to true,
                "selected_packages" to updated,
                "needs_restart" to ZniffVpnService.currentSnapshot().active,
            ),
        )
    }

    private fun handleCaProbePlatform(payload: Map<String, Any?>, reply: NshHostReply) {
        if (released || activity.isDestroyed) {
            reply.reject("Host bridge released")
            return
        }
        val sha = payload.string("sha256_fingerprint").trim().ifEmpty { null }
        runCatching {
            caProbeExecutor.execute {
                if (released || activity.isDestroyed) {
                    activity.runOnUiThread { reply.reject("Host bridge released") }
                    return@execute
                }
                val outcome = runCatching {
                    val probe = CaTrustHelper.probeAndroidCaStore(caDir, sha)
                    val helperInfo = FlavorCapabilities.systemCaHelperInfo(activity)
                    probe to helperInfo
                }
                if (released || activity.isDestroyed) return@execute
                activity.runOnUiThread {
                    if (released || activity.isDestroyed) {
                        reply.reject("Host bridge released")
                        return@runOnUiThread
                    }
                    outcome.onSuccess { (probe, helperInfo) ->
                        sendEvent(
                            EVENT_CA_TRUST_CHANGED,
                            linkedMapOf("trusted" to probe.trusted, "detail" to probe.detail),
                        )
                        reply.resolve(
                            linkedMapOf<String, Any?>(
                                "handled" to true,
                                "trusted" to probe.trusted,
                                "scope" to probe.scope,
                                "detail" to probe.detail,
                                "allow_root_ca_helper" to FlavorCapabilities.SUPPORTS_ROOT_CA_HELPER,
                                "helper_info" to helperInfo,
                            ),
                        )
                    }.onFailure { err ->
                        reply.reject(err.message ?: "Failed to probe AndroidCAStore")
                    }
                }
            }
        }.onFailure {
            reply.reject("Host bridge released")
        }
    }

    private fun handleCaInstall(payload: Map<String, Any?>, reply: NshHostReply) {
        runCatching {
            val caName = payload.string("ca_name", activity.getString(R.string.ca_install_title))
            val certDerBase64 = payload.string("cert_der_base64")
            val pem = payload.string("pem")
            val sha = payload.string("sha256_fingerprint")
            val installIntent = CaTrustHelper.createKeyChainInstallIntent(caName, certDerBase64, pem)
            pendingCaReply = reply
            pendingCaSha256 = sha
            caInstallLauncher.launch(installIntent)
        }.onFailure { err ->
            pendingCaReply = null
            pendingCaSha256 = null
            val msg = err.message ?: "Unable to launch KeyChain certificate installer"
            sendEvent(
                EVENT_CA_TRUST_CHANGED,
                linkedMapOf("trusted" to false, "detail" to msg),
            )
            reply.reject(msg)
        }
    }

    private fun handleCaImportP12(payload: Map<String, Any?>, reply: NshHostReply) {
        val password = payload.string("password")
        val inlineB64 = payload["p12_base64"] as? String
        if (!inlineB64.isNullOrBlank()) {
            runCatching {
                val raw = Base64.decode(inlineB64.trim(), Base64.DEFAULT)
                CaTrustHelper.importP12Bytes(raw, password, caDir)
            }.onSuccess { b64 ->
                val probe = CaTrustHelper.probeAndroidCaStore(caDir)
                sendEvent(
                    EVENT_CA_TRUST_CHANGED,
                    linkedMapOf("trusted" to probe.trusted, "detail" to probe.detail),
                )
                reply.resolve(linkedMapOf("ok" to true, "p12_base64" to b64, "trusted" to probe.trusted))
            }.onFailure { err ->
                reply.reject(err.message ?: "PKCS#12 import failed")
            }
            return
        }

        if (password.isEmpty()) {
            val msg = "Enter the PKCS#12 password before picking a .p12 file"
            Toast.makeText(activity, msg, Toast.LENGTH_SHORT).show()
            reply.reject(msg)
            return
        }

        pendingP12Import = PendingP12Import(password, reply)
        openP12Launcher.launch(arrayOf("application/x-pkcs12", "application/pkcs12", "*/*"))
    }

    private fun handleCaExportP12(payload: Map<String, Any?>, reply: NshHostReply) {
        runCatching {
            val filename = payload.string("filename", "zniff-ca.p12")
            val b64 = payload.string("p12_base64")
            val bytes = Base64.decode(b64, Base64.DEFAULT)
            val file = CaTrustHelper.writeExportFile(activity, filename, bytes)
            shareFileViaIntent(
                file = file,
                mimeType = "application/x-pkcs12",
                chooserTitle = activity.getString(R.string.share_p12_chooser),
            )
            file
        }.onSuccess { file ->
            reply.resolve(linkedMapOf("ok" to true, "path" to file.absolutePath))
        }.onFailure { err ->
            reply.reject(err.message ?: "Failed to export .p12")
        }
    }

    private fun handleSyncScanQr(reply: NshHostReply) {
        pendingQrReply = reply
        val granted = ContextCompat.checkSelfPermission(activity, Manifest.permission.CAMERA) ==
            PackageManager.PERMISSION_GRANTED
        if (granted) {
            launchQrScanner()
        } else {
            cameraPermissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    private fun launchQrScanner() {
        val options = ScanOptions().apply {
            setDesiredBarcodeFormats(ScanOptions.QR_CODE)
            setPrompt(activity.getString(R.string.qr_scan_prompt))
            setBeepEnabled(false)
            setOrientationLocked(false)
        }
        runCatching {
            qrScanLauncher.launch(options)
        }.onFailure { err ->
            Log.w(TAG, "QR scanner launch failed", err)
            val msg = err.message ?: "QR scanner unavailable"
            pendingQrReply?.reject(msg)
            pendingQrReply = null
        }
    }

    private fun handleMdnsDiscover(payload: Map<String, Any?>, reply: NshHostReply) {
        val timeoutMs = (payload["timeout_ms"] as? Number)?.toLong() ?: 2500L
        mdnsHelper.discover(timeoutMs) { peers ->
            val eventPayload = linkedMapOf<String, Any?>("peers" to peers)
            sendEvent(EVENT_SYNC_MDNS_DISCOVERED, eventPayload)
            reply.resolve(eventPayload)
        }
    }

    private fun handleShareExportHar(payload: Map<String, Any?>, reply: NshHostReply) {
        runCatching {
            val filename = payload.string("filename", "zniff-mobile.har")
            val harJson = payload.string("har_json")
            val file = CaTrustHelper.writeExportFile(activity, filename, harJson.toByteArray(Charsets.UTF_8))
            shareFileViaIntent(
                file = file,
                mimeType = "application/json",
                chooserTitle = activity.getString(R.string.share_har_chooser),
            )
            file
        }.onSuccess { file ->
            reply.resolve(linkedMapOf("ok" to true, "path" to file.absolutePath))
        }.onFailure { err ->
            reply.reject(err.message ?: "Failed to export HAR")
        }
    }

    private fun handleBillingStatus(reply: NshHostReply) {
        reply.resolve(BillingBridge.statusSnapshot(activity))
    }

    private fun handleBillingPurchase(payload: Map<String, Any?>, reply: NshHostReply) {
        val productId = payload.string("product_id")
        if (productId.isBlank()) {
            reply.reject("Missing product_id")
            return
        }
        BillingBridge.launchPurchase(activity, productId) { res ->
            if (released || activity.isDestroyed) return@launchPurchase
            res.onSuccess { snap ->
                sendEvent(EVENT_BILLING_UPDATED, snap)
                reply.resolve(snap)
            }.onFailure { err ->
                reply.reject(err.message ?: "Google Play purchase failed")
            }
        }
    }

    private fun handleBillingRestore(reply: NshHostReply) {
        BillingBridge.restorePurchases(activity) { res ->
            if (released || activity.isDestroyed) return@restorePurchases
            res.onSuccess { snap ->
                sendEvent(EVENT_BILLING_UPDATED, snap)
                reply.resolve(snap)
            }.onFailure { err ->
                reply.reject(err.message ?: "Restore purchases failed")
            }
        }
    }

    private fun shareFileViaIntent(file: File, mimeType: String, chooserTitle: String) {
        val authority = "${activity.packageName}.fileprovider"
        val uri = FileProvider.getUriForFile(activity, authority, file)
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_SUBJECT, file.name)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        activity.startActivity(Intent.createChooser(sendIntent, chooserTitle))
    }

    private fun maybeRequestPostNotifications() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                activity,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }

    private fun sendEvent(name: String, payload: Map<String, Any?>) {
        nshView.send(name, payload)
    }

    private fun asMap(data: Any?): Map<String, Any?> {
        @Suppress("UNCHECKED_CAST")
        return (data as? Map<String, Any?>) ?: emptyMap()
    }

    private fun Map<String, Any?>.string(key: String, defaultValue: String = ""): String {
        val value = this[key] as? String
        return value ?: defaultValue
    }

    companion object {
        private const val TAG = "ZniffHostBridge"
        private const val MAX_IMPORTED_HAR_BYTES = 16 * 1024 * 1024

        // HostCommand methods (`crates/zniff-mobile/src/host_bridge.rs`)
        const val CMD_VPN_START = "vpn.start"
        const val CMD_VPN_STOP = "vpn.stop"
        const val CMD_VPN_STATUS = "vpn.status"
        const val CMD_VPN_SET_MODE = "vpn.set_mode"
        const val CMD_VPN_RELOAD_RULES = "vpn.reload_rules"
        const val CMD_VPN_CLEAR_RING = "vpn.clear_ring"
        const val CMD_VPN_LIST_APPS = "vpn.list_apps"
        const val CMD_VPN_SET_ALLOWED_APPS = "vpn.set_allowed_apps"
        const val CMD_CA_INSTALL = "ca.install"
        const val CMD_CA_PROBE_PLATFORM = "ca.probe_platform"
        const val CMD_CA_IMPORT_P12 = "ca.import_p12"
        const val CMD_CA_EXPORT_P12 = "ca.export_p12"
        const val CMD_SYNC_SCAN_QR = "sync.scan_qr"
        const val CMD_SYNC_MDNS_DISCOVER = "sync.mdns_discover"
        const val CMD_SHARE_EXPORT_HAR = "share.export_har"
        const val CMD_BILLING_STATUS = "billing.status"
        const val CMD_BILLING_PURCHASE = "billing.purchase"
        const val CMD_BILLING_RESTORE = "billing.restore"

        // HostEvent channels (`crates/zniff-mobile/src/host_bridge.rs`)
        const val EVENT_VPN_STATE_CHANGED = "vpn.state_changed"
        const val EVENT_RING_UPDATED = "ring.updated"
        const val EVENT_CA_TRUST_CHANGED = "ca.trust_changed"
        const val EVENT_SYNC_QR_SCANNED = "sync.qr_scanned"
        const val EVENT_SYNC_MDNS_DISCOVERED = "sync.mdns_discovered"
        const val EVENT_SYNC_BRIDGE_DISCONNECTED = "sync.bridge_disconnected"
        const val EVENT_SHARE_HAR_IMPORTED = "share.har_imported"
        const val EVENT_BILLING_UPDATED = "billing.updated"
    }
}
