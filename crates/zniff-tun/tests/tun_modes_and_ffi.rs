mod common;

use std::ffi::{CStr, CString, c_void};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixDatagram;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use zniff_core::proxy::TUNNEL_NOTICE_MEMORY_PRESSURE;
use zniff_core::ring_log::{RingLogConfig, RingLogReader};
use zniff_tun::ffi::{
    ZNIFF_TUN_EMPTY, ZNIFF_TUN_ERR_BUFFER_TOO_SMALL, ZNIFF_TUN_OK, zniff_tun_clear_ring,
    zniff_tun_create, zniff_tun_destroy, zniff_tun_last_error, zniff_tun_pop_packet,
    zniff_tun_push_packet, zniff_tun_reload_rules, zniff_tun_report_memory, zniff_tun_set_mode,
    zniff_tun_set_packet_callback, zniff_tun_start, zniff_tun_stats, zniff_tun_stop,
};
use zniff_tun::jni_bridge::JniHandleRegistry;
use zniff_tun::packet::{InboundPacket, build_udp_ip_packet, inspect_ip_packet};
use zniff_tun::{
    BridgeAuthMode, CaptureMode, DesktopBridgeConfig, DnsConfig, DnsMode, TunConfig, TunEngine,
    TunStats,
};

use common::{VirtualTunClient, build_dns_query_payload, temp_dir};

#[tokio::test]
async fn udp_passthrough_dns_snoop_and_quic_icmp_fallback() {
    let dir = temp_dir("udp-and-snoop");
    let udp_echo = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let echo_addr = udp_echo.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        if let Ok((n, peer)) = udp_echo.recv_from(&mut buf).await {
            let mut reply = b"ECHO:".to_vec();
            reply.extend_from_slice(&buf[..n]);
            let _ = udp_echo.send_to(&reply, peer).await;
        }
    });

    // Mock upstream DNS server returning A 127.0.0.1 for snoop.vicanso.dev
    let dns_upstream = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dns_upstream_addr = dns_upstream.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        if let Ok((n, peer)) = dns_upstream.recv_from(&mut buf).await {
            let reply = build_dns_a_response(&buf[..n], Ipv4Addr::new(127, 0, 0, 1));
            let _ = dns_upstream.send_to(&reply, peer).await;
        }
    });

    let mut cfg = TunConfig::new(dir.join("ca"), dir.join("ring"));
    cfg.dns = DnsConfig {
        mode: DnsMode::RelayAndSnoop,
        upstream_dns: dns_upstream_addr,
        ttl_secs: 5,
        max_entries: 128,
        drop_quic_on_fakedns: true,
    };

    let engine = Arc::new(TunEngine::new(cfg).unwrap());
    engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();

    // 1. RelayAndSnoop learns 127.0.0.1 -> snoop.vicanso.dev from upstream DNS reply.
    let mut client = VirtualTunClient::new();
    let dns_dst = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 53);
    let resolved_ip = client
        .dns_query_a(&engine, "snoop.vicanso.dev", dns_dst)
        .await;
    assert_eq!(resolved_ip, Ipv4Addr::new(127, 0, 0, 1));
    assert_eq!(
        engine.dns().lookup_ip(IpAddr::V4(resolved_ip)).as_deref(),
        Some("snoop.vicanso.dev")
    );

    // 2. General UDP passthrough echoes back through TUN.
    let src = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 51000);
    let udp_pkt = build_udp_ip_packet(src, echo_addr, b"ping-udp").unwrap();
    engine.push_packet(&udp_pkt).unwrap();
    let reply_pkt = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(pkt) = engine.pop_packet()
                && let Some(InboundPacket::Udp { payload, .. }) = inspect_ip_packet(&pkt)
            {
                return payload.to_vec();
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(reply_pkt, b"ECHO:ping-udp");

    // 3. Unknown FakeDNS QUIC UDP:443 returns ICMP Port Unreachable when drop_quic_on_fakedns = true.
    let quic_pkt = build_udp_ip_packet(
        src,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 99)), 443),
        b"quic-init",
    )
    .unwrap();
    engine.push_packet(&quic_pkt).unwrap();
    let icmp_pkt = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(pkt) = engine.pop_packet()
                && matches!(inspect_ip_packet(&pkt), Some(InboundPacket::OtherIp))
            {
                return pkt;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(icmp_pkt[9], 1); // IP protocol 1 = ICMPv4

    engine.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn desktop_bridge_routes_authenticated_connect_and_rejects_bad_token() {
    let dir = temp_dir("desktop-bridge");
    let bridge = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bridge_addr = bridge.local_addr().unwrap();

    tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut sock, _)) = bridge.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                if head.contains("Bearer good-device-token")
                    && head.contains("CONNECT bridge.vicanso.dev:443 HTTP/1.1")
                    && head.contains("X-Zniff-Device-Label: iPhone 16")
                {
                    sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .unwrap();
                    let mut body = [0u8; 256];
                    let m = sock.read(&mut body).await.unwrap();
                    let mut reply = b"BRIDGED:".to_vec();
                    reply.extend_from_slice(&body[..m]);
                    sock.write_all(&reply).await.unwrap();
                } else {
                    sock.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                        .await
                        .unwrap();
                }
            });
        }
    });

    let cfg = TunConfig::new(dir.join("ca"), dir.join("ring"));
    let engine = Arc::new(TunEngine::new(cfg).unwrap());
    engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();

    // Switch dynamically from LocalMitm to DesktopBridge.
    engine
        .set_mode(CaptureMode::DesktopBridge(DesktopBridgeConfig {
            endpoint: bridge_addr.to_string(),
            token: "good-device-token".to_string(),
            device_label: "iPhone 16".to_string(),
            auth_mode: BridgeAuthMode::Bearer,
        }))
        .unwrap();

    let mut client = VirtualTunClient::new();
    let dns_dst = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 53);
    let fake_ip = client
        .dns_query_a(&engine, "bridge.vicanso.dev", dns_dst)
        .await;

    let bridged = client
        .tcp_exchange(
            &engine,
            SocketAddr::new(IpAddr::V4(fake_ip), 443),
            b"hello-desktop-bridge",
        )
        .await;
    assert_eq!(bridged, b"BRIDGED:hello-desktop-bridge");
    assert_eq!(engine.stats().bridge_flows, 1);

    // Invalid token must fail cleanly without leaking data.
    engine
        .set_mode_json(&format!(
            r#"{{"mode":"desktop_bridge","endpoint":"{bridge_addr}","token":"bad-token","device_label":"iPhone 16"}}"#
        ))
        .unwrap();
    let rejected = client
        .tcp_exchange(
            &engine,
            SocketAddr::new(IpAddr::V4(fake_ip), 443),
            b"should-reject",
        )
        .await;
    assert!(
        rejected.is_empty(),
        "unexpected bridged reply: {rejected:?}"
    );

    engine.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn memory_pressure_degrades_new_flows_while_protecting_existing_streams() {
    let dir = temp_dir("mem-pressure");
    // Pre-existing flow goes through a raw TCP tunnel (`Idle` / `NotTls`) that stays open while pressure hits.
    let hold_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hold_port = hold_origin.local_addr().unwrap().port();
    let (hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let (mut sock, _) = hold_origin.accept().await.unwrap();
        let mut first = [0u8; 32];
        let n = sock.read(&mut first).await.unwrap();
        assert_eq!(&first[..n], b"HOLD_BEFORE");
        let _ = hold_rx.await;
        sock.write_all(b"HOLD_AFTER_SURVIVED").await.unwrap();
        sock.shutdown().await.unwrap();
    });

    // Post-pressure TLS flow must bypass MITM (origin receives raw 0x16 ClientHello).
    let hello = build_sni_client_hello("pressure.vicanso.dev");
    let expected_hello_len = hello.len();
    let tls_passthrough_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let passthrough_port = tls_passthrough_origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut sock, _) = tls_passthrough_origin.accept().await.unwrap();
        let mut head = vec![0u8; expected_hello_len];
        sock.read_exact(&mut head).await.unwrap();
        assert!(
            head[0] == 0x16,
            "expected raw ClientHello on pressure passthrough"
        );
        sock.write_all(b"PRESSURE_PASSTHROUGH_OK").await.unwrap();
        sock.shutdown().await.unwrap();
        let mut drain = [0u8; 16];
        let _ = tokio::time::timeout(Duration::from_millis(200), sock.read(&mut drain)).await;
    });

    let ring_dir = dir.join("ring");
    let mut cfg = TunConfig::new(dir.join("ca"), &ring_dir);
    cfg.rules_text = format!("resolve pressure.vicanso.dev 127.0.0.1:{passthrough_port}");
    let engine = Arc::new(TunEngine::new(cfg.clone()).unwrap());
    engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();

    // Start an existing plain-TCP flow BEFORE memory pressure is triggered.
    let engine_bg = Arc::clone(&engine);
    let existing_task = tokio::spawn(async move {
        let mut c = VirtualTunClient::new();
        c.tcp_exchange(
            &engine_bg,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), hold_port),
            b"HOLD_BEFORE",
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(40)).await;

    // Report < 15 MiB available AND >= 32 MiB RSS -> triggers memory pressure.
    assert!(!engine.report_memory_pressure(30 * 1024 * 1024, 16 * 1024 * 1024));
    assert!(engine.report_memory_pressure(10 * 1024 * 1024, 34 * 1024 * 1024));
    assert!(engine.hub().is_memory_pressure_active());

    // Hysteresis: intermediate values (18 MB avail, 26 MB RSS) keep pressure active.
    assert!(engine.report_memory_pressure(18 * 1024 * 1024, 26 * 1024 * 1024));

    // Existing stream finishes cleanly after pressure fired!
    let _ = hold_tx.send(());
    let held_reply = existing_task.await.unwrap();
    assert_eq!(held_reply, b"HOLD_AFTER_SURVIVED");

    // New TLS flow under memory pressure degrades to zero-buffer passthrough.
    let mut client2 = VirtualTunClient::new();
    let dns_dst = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 53);
    let p_ip = client2
        .dns_query_a(&engine, "pressure.vicanso.dev", dns_dst)
        .await;
    let reply = client2
        .tcp_exchange(&engine, SocketAddr::new(IpAddr::V4(p_ip), 443), &hello)
        .await;
    assert_eq!(reply, b"PRESSURE_PASSTHROUGH_OK");
    assert!(engine.stats().pressure_passthroughs >= 1);

    // Recovery below hysteresis floor (< 24 MB RSS, >= 20 MB available) clears pressure.
    assert!(!engine.report_memory_pressure(25 * 1024 * 1024, 20 * 1024 * 1024));
    assert!(!engine.hub().is_memory_pressure_active());

    tokio::time::sleep(Duration::from_millis(40)).await;
    let mut reader = RingLogReader::open(RingLogConfig::new(ring_dir)).unwrap();
    reader.poll().unwrap();
    assert!(reader.flows().iter().any(|f| {
        f.host == "pressure.vicanso.dev"
            && f.error.as_deref() == Some(TUNNEL_NOTICE_MEMORY_PRESSURE)
    }));

    engine.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_abi_handle_lifecycle_callback_pop_packet_and_jni_adapter() {
    let dir = temp_dir("ffi-and-jni");

    // 1. Invalid JSON error reporting via zniff_tun_last_error.
    let bad = CString::new("{not-json").unwrap();
    let null_handle = unsafe { zniff_tun_create(bad.as_ptr()) };
    assert!(null_handle.is_null());
    let mut err_buf = [0i8; 256];
    let err_len = unsafe { zniff_tun_last_error(err_buf.as_mut_ptr(), err_buf.len()) };
    assert!(err_len > 0);
    let err_msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }.to_string_lossy();
    assert!(err_msg.contains("invalid TunConfig JSON"), "{err_msg}");

    // 2. Valid C-ABI lifecycle.
    let cfg_json =
        serde_json::to_string(&TunConfig::new(dir.join("ca"), dir.join("ring"))).unwrap();
    let cfg_c = CString::new(cfg_json.clone()).unwrap();
    let handle = unsafe { zniff_tun_create(cfg_c.as_ptr()) };
    assert!(!handle.is_null());
    assert_eq!(unsafe { zniff_tun_start(handle) }, ZNIFF_TUN_OK);

    // Pop from empty queue returns ZNIFF_TUN_EMPTY.
    let mut out_buf = [0u8; 2048];
    let mut out_len = 999usize;
    assert_eq!(
        unsafe { zniff_tun_pop_packet(handle, out_buf.as_mut_ptr(), out_buf.len(), &mut out_len) },
        ZNIFF_TUN_EMPTY
    );
    assert_eq!(out_len, 0);

    // Push DNS query -> verify BUFFER_TOO_SMALL preserves packet -> then pop full packet.
    let dns_pkt = build_udp_ip_packet(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 45000),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 53),
        &build_dns_query_payload(0x1111, "ffi.vicanso.dev", 1),
    )
    .unwrap();
    assert_eq!(
        unsafe { zniff_tun_push_packet(handle, dns_pkt.as_ptr(), dns_pkt.len()) },
        ZNIFF_TUN_OK
    );

    let mut rc = ZNIFF_TUN_EMPTY;
    for _ in 0..100 {
        rc = unsafe { zniff_tun_pop_packet(handle, out_buf.as_mut_ptr(), 4, &mut out_len) };
        if rc != ZNIFF_TUN_EMPTY {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rc, ZNIFF_TUN_ERR_BUFFER_TOO_SMALL);
    assert!(out_len > 28);
    assert_eq!(
        unsafe { zniff_tun_pop_packet(handle, out_buf.as_mut_ptr(), out_buf.len(), &mut out_len) },
        ZNIFF_TUN_OK
    );

    // Callback mode receives outbound packets synchronously.
    let cb_count = Arc::new(AtomicUsize::new(0));
    let cb_ctx = Arc::into_raw(Arc::clone(&cb_count)) as *mut c_void;
    unsafe extern "C" fn on_pkt(ctx: *mut c_void, _data: *const u8, len: usize) {
        assert!(len > 28);
        let counter = unsafe { &*(ctx as *const AtomicUsize) };
        counter.fetch_add(1, Ordering::Relaxed);
    }
    assert_eq!(
        unsafe { zniff_tun_set_packet_callback(handle, Some(on_pkt), cb_ctx) },
        ZNIFF_TUN_OK
    );
    assert_eq!(
        unsafe { zniff_tun_push_packet(handle, dns_pkt.as_ptr(), dns_pkt.len()) },
        ZNIFF_TUN_OK
    );
    for _ in 0..100 {
        if cb_count.load(Ordering::Relaxed) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(cb_count.load(Ordering::Relaxed), 1);
    assert_eq!(
        unsafe { zniff_tun_set_packet_callback(handle, None, std::ptr::null_mut()) },
        ZNIFF_TUN_OK
    );
    unsafe { drop(Arc::from_raw(cb_ctx as *const AtomicUsize)) };

    // Control operations via C-ABI.
    let rules_c =
        CString::new(r#"{"rules_text":"header ffi.vicanso.dev res set X-Ok 1"}"#).unwrap();
    assert_eq!(
        unsafe { zniff_tun_reload_rules(handle, rules_c.as_ptr()) },
        ZNIFF_TUN_OK
    );
    let mode_c = CString::new(r#"{"mode":"local_mitm"}"#).unwrap();
    assert_eq!(
        unsafe { zniff_tun_set_mode(handle, mode_c.as_ptr()) },
        ZNIFF_TUN_OK
    );
    assert_eq!(
        unsafe { zniff_tun_report_memory(handle, 10 * 1024 * 1024, 34 * 1024 * 1024) },
        1
    );
    assert_eq!(unsafe { zniff_tun_clear_ring(handle) }, ZNIFF_TUN_OK);

    let mut stats = TunStats::default();
    assert_eq!(unsafe { zniff_tun_stats(handle, &mut stats) }, ZNIFF_TUN_OK);
    assert_eq!(stats.fakedns_hits, 2);
    assert_eq!(stats.memory_pressure_active, 1);

    assert_eq!(unsafe { zniff_tun_stop(handle) }, ZNIFF_TUN_OK);
    unsafe { zniff_tun_destroy(handle) };

    #[cfg(unix)]
    {
        // 3. Android JNI inner adapter lifecycle + Unix fd TUN socketpair smoke test.
        let jni = JniHandleRegistry::new();
        let jid = jni.create(&cfg_json).unwrap();
        let (sock_peer, sock_tun) = UnixDatagram::pair().unwrap();
        sock_peer
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        jni.start_fd(jid, sock_tun.as_raw_fd(), false).unwrap();
        sock_peer.send(&dns_pkt).unwrap();
        let mut reply_buf = [0u8; 2048];
        let n = sock_peer.recv(&mut reply_buf).unwrap();
        assert!(matches!(
            inspect_ip_packet(&reply_buf[..n]),
            Some(InboundPacket::Udp { .. })
        ));
        assert!(
            jni.report_memory(jid, 10 * 1024 * 1024, 33 * 1024 * 1024)
                .unwrap()
        );
        let stats_json = jni.stats_json(jid).unwrap();
        assert!(stats_json.contains("\"fakedns_hits\":1"), "{stats_json}");
        jni.destroy(jid).unwrap();
        assert!(jni.destroy(jid).is_err());
    }

    #[cfg(not(unix))]
    {
        // 3. Non-Unix JNI inner adapter lifecycle + push/pop packet smoke test.
        let jni = JniHandleRegistry::new();
        let jid = jni.create(&cfg_json).unwrap();
        jni.start(jid).unwrap();
        jni.push_packet(jid, &dns_pkt).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let reply = loop {
            if let Some(pkt) = jni.pop_packet(jid).unwrap() {
                break pkt;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for non-unix JNI DNS reply"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(matches!(
            inspect_ip_packet(&reply),
            Some(InboundPacket::Udp { .. })
        ));
        assert!(
            jni.report_memory(jid, 10 * 1024 * 1024, 33 * 1024 * 1024)
                .unwrap()
        );
        let stats_json = jni.stats_json(jid).unwrap();
        assert!(stats_json.contains("\"fakedns_hits\":1"), "{stats_json}");
        jni.destroy(jid).unwrap();
        assert!(jni.destroy(jid).is_err());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn build_dns_a_response(query: &[u8], ip: Ipv4Addr) -> Vec<u8> {
    let mut out = Vec::with_capacity(query.len() + 16);
    out.extend_from_slice(&query[0..2]);
    out.extend_from_slice(&0x8180u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&query[12..]);
    out.extend_from_slice(&[0xC0, 0x0C]);
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&30u32.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&ip.octets());
    out
}

fn build_sni_client_hello(host: &str) -> Vec<u8> {
    let name = host.as_bytes();
    let sni_entry_len = 3 + name.len();
    let sni_ext_len = 2 + sni_entry_len;
    let ext_total = 4 + sni_ext_len;
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]);
    body.extend_from_slice(&[0x11; 32]);
    body.push(0);
    body.extend_from_slice(&2u16.to_be_bytes());
    body.extend_from_slice(&[0x13, 0x01]);
    body.extend_from_slice(&[1, 0]);
    body.extend_from_slice(&(ext_total as u16).to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&(sni_ext_len as u16).to_be_bytes());
    body.extend_from_slice(&(sni_entry_len as u16).to_be_bytes());
    body.push(0);
    body.extend_from_slice(&(name.len() as u16).to_be_bytes());
    body.extend_from_slice(name);

    let mut hs = vec![0x01];
    let len_bytes = (body.len() as u32).to_be_bytes();
    hs.extend_from_slice(&len_bytes[1..4]);
    hs.extend_from_slice(&body);

    let mut rec = vec![0x16, 0x03, 0x01];
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend_from_slice(&hs);
    rec
}
