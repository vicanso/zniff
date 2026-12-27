package dev.zniff.tun

import org.json.JSONArray
import org.json.JSONObject

/**
 * JNI bridge to the Rust `zniff-tun` engine (`crates/zniff-tun/src/jni_bridge.rs`).
 *
 * Every `@JvmStatic external fun` signature below matches the `Java_dev_zniff_tun_ZniffTunBridge_*`
 * symbols exported by `libzniff_tun.so` 1:1.
 */
object ZniffTunBridge {
    init {
        System.loadLibrary("zniff_tun")
    }

    @JvmStatic
    external fun nativeCreate(configJson: String): Long

    @JvmStatic
    external fun nativeStart(handle: Long)

    @JvmStatic
    external fun nativeStartFd(handle: Long, tunFd: Int, takeOwnership: Boolean)

    @JvmStatic
    external fun nativeStop(handle: Long)

    @JvmStatic
    external fun nativePushPacket(handle: Long, packet: ByteArray)

    @JvmStatic
    external fun nativePopPacket(handle: Long): ByteArray?

    @JvmStatic
    external fun nativeReloadRules(handle: Long, payload: String)

    @JvmStatic
    external fun nativeSetMode(handle: Long, modeJson: String)

    @JvmStatic
    external fun nativeClearRing(handle: Long)

    @JvmStatic
    external fun nativeReportMemory(handle: Long, availableBytes: Long, rssBytes: Long): Boolean

    @JvmStatic
    external fun nativeStatsJson(handle: Long): String

    @JvmStatic
    external fun nativeDestroy(handle: Long)

    /** Parses the JSON object returned by [nativeStatsJson]. */
    fun parseStats(json: String): TunStatsSnapshot {
        val obj = JSONObject(json)
        return TunStatsSnapshot(
            packetsIn = obj.optLong("packets_in", 0L),
            packetsOut = obj.optLong("packets_out", 0L),
            bytesIn = obj.optLong("bytes_in", 0L),
            bytesOut = obj.optLong("bytes_out", 0L),
            tcpActive = obj.optLong("tcp_active", 0L),
            tcpTotal = obj.optLong("tcp_total", 0L),
            udpActive = obj.optLong("udp_active", 0L),
            udpTotal = obj.optLong("udp_total", 0L),
            dnsQueries = obj.optLong("dns_queries", 0L),
            fakednsHits = obj.optLong("fakedns_hits", 0L),
            mitmFlows = obj.optLong("mitm_flows", 0L),
            bridgeFlows = obj.optLong("bridge_flows", 0L),
            pressurePassthroughs = obj.optLong("pressure_passthroughs", 0L),
            droppedPackets = obj.optLong("dropped_packets", 0L),
            memoryPressureActive = obj.optInt("memory_pressure_active", 0) != 0,
            lastRssBytes = obj.optLong("last_rss_bytes", 0L),
            lastAvailableBytes = obj.optLong("last_available_bytes", 0L),
            ringEpoch = obj.optLong("ring_epoch", 0L),
            ringTotalBytes = obj.optLong("ring_total_bytes", 0L),
        )
    }
}

/** Snapshot of `zniff_tun::config::TunStats` returned by [ZniffTunBridge.nativeStatsJson]. */
data class TunStatsSnapshot(
    val packetsIn: Long = 0L,
    val packetsOut: Long = 0L,
    val bytesIn: Long = 0L,
    val bytesOut: Long = 0L,
    val tcpActive: Long = 0L,
    val tcpTotal: Long = 0L,
    val udpActive: Long = 0L,
    val udpTotal: Long = 0L,
    val dnsQueries: Long = 0L,
    val fakednsHits: Long = 0L,
    val mitmFlows: Long = 0L,
    val bridgeFlows: Long = 0L,
    val pressurePassthroughs: Long = 0L,
    val droppedPackets: Long = 0L,
    val memoryPressureActive: Boolean = false,
    val lastRssBytes: Long = 0L,
    val lastAvailableBytes: Long = 0L,
    val ringEpoch: Long = 0L,
    val ringTotalBytes: Long = 0L,
) {
    val totalFlows: Long
        get() = mitmFlows + bridgeFlows
}

/** Translates `zniff-mobile` host bridge payloads into `zniff-tun` JSON schemas. */
object TunJsonPayloads {
    const val MODE_LOCAL_MITM = "local_mitm"
    const val MODE_DESKTOP_BRIDGE = "desktop_bridge"
    const val DNS_FAKE_DNS = "fake_dns"
    const val DNS_RELAY_AND_SNOOP = "relay_and_snoop"

    fun buildCaptureModeJson(
        mode: String,
        bridge: JSONObject?,
        deviceLabel: String,
    ): JSONObject {
        if (mode == MODE_DESKTOP_BRIDGE && bridge != null) {
            return JSONObject().apply {
                put("mode", MODE_DESKTOP_BRIDGE)
                put("endpoint", bridge.optString("endpoint_url", ""))
                put("token", bridge.optString("device_token", ""))
                put("device_label", deviceLabel)
                put("auth_mode", "bearer")
            }
        }
        return JSONObject().apply {
            put("mode", MODE_LOCAL_MITM)
        }
    }

    fun buildTunConfigJson(
        caDir: String,
        ringDir: String,
        mode: String,
        dnsMode: String,
        dropQuicOnFakeDns: Boolean = true,
        allowHosts: String,
        rulesText: String,
        bypassText: String = "",
        bridge: JSONObject?,
        deviceLabel: String,
        mtu: Int = 1500,
    ): JSONObject {
        val normalizedDns = when (dnsMode) {
            DNS_RELAY_AND_SNOOP, "passthrough" -> dnsMode
            else -> DNS_FAKE_DNS
        }
        return JSONObject().apply {
            put("ca_dir", caDir)
            put("ring_dir", ringDir)
            put("mode", buildCaptureModeJson(mode, bridge, deviceLabel))
            put("client_label", deviceLabel)
            put("mtu", mtu)
            put("rules_text", rulesText)
            put("rules_enabled", true)
            put("bypass_text", bypassText)
            put("allow_hosts_text", allowHosts)
            put(
                "dns",
                JSONObject().apply {
                    put("mode", normalizedDns)
                    put("drop_quic_on_fakedns", dropQuicOnFakeDns)
                },
            )
        }
    }

    fun buildRulesReloadJson(
        rulesText: String,
        groups: JSONArray?,
        bypassText: String = "",
    ): JSONObject {
        val normalizedGroups = JSONArray()
        if (groups != null) {
            for (i in 0 until groups.length()) {
                val item = groups.optJSONObject(i) ?: continue
                normalizedGroups.put(
                    JSONObject().apply {
                        put("name", item.optString("name", ""))
                        put("enabled", item.optBoolean("enabled", true))
                        put("rules", item.optString("rules", ""))
                    },
                )
            }
        }
        return JSONObject().apply {
            put("rules_text", rulesText)
            put("rule_groups", normalizedGroups)
            put("bypass_text", bypassText)
        }
    }
}
