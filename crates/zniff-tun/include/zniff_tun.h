#ifndef ZNIFF_TUN_H
#define ZNIFF_TUN_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Opaque handle owning a zniff-tun userspace TCP/IP + MITM/bridge engine. */
typedef struct ZniffTunHandle ZniffTunHandle;

/** Synchronous outbound L3 IP packet callback invoked when packets exit TUN. */
typedef void (*ZniffTunPacketCallback)(void *ctx, const uint8_t *data, size_t len);

/** Return codes for C-ABI functions. */
enum ZniffTunStatus {
    ZNIFF_TUN_EMPTY = 1,
    ZNIFF_TUN_OK = 0,
    ZNIFF_TUN_ERR_NULL = -1,
    ZNIFF_TUN_ERR_UTF8 = -2,
    ZNIFF_TUN_ERR_BUFFER_TOO_SMALL = -3,
    ZNIFF_TUN_ERR_INVALID = -4,
    ZNIFF_TUN_ERR_RUNTIME = -5,
    ZNIFF_TUN_ERR_PANIC = -6
};

/** Runtime counters & memory-pressure snapshot returned by zniff_tun_stats. */
typedef struct ZniffTunStats {
    uint64_t packets_in;
    uint64_t packets_out;
    uint64_t bytes_in;
    uint64_t bytes_out;
    uint64_t tcp_active;
    uint64_t tcp_total;
    uint64_t udp_active;
    uint64_t udp_total;
    uint64_t dns_queries;
    uint64_t fakedns_hits;
    uint64_t mitm_flows;
    uint64_t bridge_flows;
    uint64_t pressure_passthroughs;
    uint64_t dropped_packets;
    uint8_t memory_pressure_active;
    uint8_t _reserved[7];
    uint64_t last_rss_bytes;
    uint64_t last_available_bytes;
    uint64_t ring_epoch;
    uint64_t ring_total_bytes;
} ZniffTunStats;

/**
 * Creates a new engine from a JSON TunConfig string (`ca_dir`, `ring_dir`, `mode`, etc.).
 * Returns NULL on failure; call `zniff_tun_last_error` to inspect the error message.
 */
ZniffTunHandle *zniff_tun_create(const char *config_json);

/**
 * Copies the last thread-local FFI error message into `out_buf` (NUL-terminated).
 * Returns the byte length written (excluding NUL), or negative status on error.
 */
int32_t zniff_tun_last_error(char *out_buf, size_t out_cap);

/**
 * Registers or clears (`cb == NULL`) the outbound IP packet callback.
 * Must not be used concurrently with `zniff_tun_destroy`.
 */
int32_t zniff_tun_set_packet_callback(
    ZniffTunHandle *handle,
    ZniffTunPacketCallback cb,
    void *ctx
);

/** Starts the lightweight internal Tokio runtime and smoltcp packet loop. */
int32_t zniff_tun_start(ZniffTunHandle *handle);

/**
 * Starts the engine and attaches a Unix TUN file descriptor (`Android VpnService` / `utun`).
 * If `take_ownership` is true, `handle` takes ownership and closes `tun_fd` on stop/destroy.
 */
int32_t zniff_tun_start_fd(
    ZniffTunHandle *handle,
    int32_t tun_fd,
    bool take_ownership,
    bool has_pi_header
);

/** Stops the packet loop and joins owned worker threads without destroying the handle. */
int32_t zniff_tun_stop(ZniffTunHandle *handle);

/** Pushes one raw L3 IPv4/IPv6 packet from the platform TUN interface into the engine. */
int32_t zniff_tun_push_packet(ZniffTunHandle *handle, const uint8_t *data, size_t len);

/**
 * Pops one outbound L3 IPv4/IPv6 packet when no callback is registered.
 * Returns ZNIFF_TUN_OK (0) on copy, ZNIFF_TUN_EMPTY (1) if queue is empty,
 * or ZNIFF_TUN_ERR_BUFFER_TOO_SMALL (-3) with `*out_len` set to required size.
 */
int32_t zniff_tun_pop_packet(
    ZniffTunHandle *handle,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_len
);

/**
 * Hot-reloads declarative rules (`rules_text`, `rule_groups`, `bypass_text`, `allow_hosts_text`).
 * Accepts either a JSON RulesReloadPayload object (`{...}`) or plain-text rules DSL.
 */
int32_t zniff_tun_reload_rules(ZniffTunHandle *handle, const char *rules_payload);

/**
 * Switches routing mode at runtime (`{"mode":"local_mitm"}` or
 * `{"mode":"desktop_bridge","endpoint":"...","token":"...","device_label":"..."}`).
 */
int32_t zniff_tun_set_mode(ZniffTunHandle *handle, const char *mode_json);

/** Clears the shared capture ring log (advances epoch and removes older segments). */
int32_t zniff_tun_clear_ring(ZniffTunHandle *handle);

/**
 * Reports extension memory headroom (`UINT64_MAX` if unknown) and resident RSS (`0` if unknown).
 * Returns `1` when memory-pressure passthrough degradation is active, `0` when normal, `< 0` on error.
 */
int32_t zniff_tun_report_memory(
    ZniffTunHandle *handle,
    uint64_t available_bytes,
    uint64_t rss_bytes
);

/** Populates `out_stats` with current packet, flow, memory, and ring counters. */
int32_t zniff_tun_stats(ZniffTunHandle *handle, ZniffTunStats *out_stats);

/** Stops the engine (if running) and frees `handle`. Safe to pass NULL. */
void zniff_tun_destroy(ZniffTunHandle *handle);

#ifdef __cplusplus
}
#endif

#endif /* ZNIFF_TUN_H */
