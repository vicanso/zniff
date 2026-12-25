mod common;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use zniff_core::ring_log::{RingLogConfig, RingLogReader};
use zniff_tun::{CaptureMode, TunConfig, TunEngine};

use common::{VirtualTunClient, temp_dir};

#[tokio::test]
async fn fakedns_plain_http_mitm_and_hot_reload_emit_to_ring_log() {
    let dir = temp_dir("fakedns-http-mitm");
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        for idx in 0..2 {
            let Ok((mut sock, _)) = origin.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut req_buf = [0u8; 4096];
                let _ = sock.read(&mut req_buf).await.unwrap();
                let body = format!("hello-tun-{idx}");
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            });
        }
    });

    let ring_dir = dir.join("ring");
    let mut cfg = TunConfig::new(dir.join("ca"), &ring_dir);
    cfg.mode = CaptureMode::LocalMitm;
    cfg.client_label = "iPhone 16".to_string();
    cfg.ring_segment_size = 64 * 1024;
    cfg.ring_max_total_size = 512 * 1024;
    cfg.ring_inline_threshold = 4096;
    cfg.rules_text = format!(
        "resolve api.vicanso.dev 127.0.0.1:{origin_port}\n\
         header api.vicanso.dev res set X-Zniff-Tun initial"
    );

    let engine = Arc::new(TunEngine::new(cfg.clone()).unwrap());
    engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();

    let mut client = VirtualTunClient::new();
    let dns_server = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 53);
    let fake_ip = client
        .dns_query_a(&engine, "api.vicanso.dev", dns_server)
        .await;
    assert_eq!(fake_ip, Ipv4Addr::new(198, 18, 0, 2));

    // Send plain HTTP *without* a Host header so hostname preservation depends on FakeDNS mapping!
    let raw_req = b"GET /v1/ping HTTP/1.1\r\nConnection: close\r\n\r\n";
    let resp_bytes = client
        .tcp_exchange(&engine, SocketAddr::new(IpAddr::V4(fake_ip), 80), raw_req)
        .await;
    let resp_text = String::from_utf8_lossy(&resp_bytes);
    assert!(resp_text.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_text}");
    assert!(
        resp_text.contains("X-Zniff-Tun: initial\r\n"),
        "{resp_text}"
    );
    assert!(resp_text.contains("hello-tun-0"), "{resp_text}");

    // Hot-reload rules over control plane and verify the next flow uses updated header.
    engine
        .reload_rules(&format!(
            "resolve api.vicanso.dev 127.0.0.1:{origin_port}\n\
             header api.vicanso.dev res set X-Zniff-Tun reloaded"
        ))
        .unwrap();
    let resp_bytes_2 = client
        .tcp_exchange(&engine, SocketAddr::new(IpAddr::V4(fake_ip), 80), raw_req)
        .await;
    let resp_text_2 = String::from_utf8_lossy(&resp_bytes_2);
    assert!(
        resp_text_2.contains("X-Zniff-Tun: reloaded\r\n"),
        "{resp_text_2}"
    );

    // Wait briefly for RingLogSink flush on finish and verify via RingLogReader.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let ring_cfg = RingLogConfig {
        dir: ring_dir.clone(),
        segment_size: cfg.ring_segment_size,
        max_total_size: cfg.ring_max_total_size,
        inline_body_threshold: cfg.ring_inline_threshold,
        max_body_bytes: zniff_core::session::BODY_CAP,
    };
    let mut reader = RingLogReader::open(ring_cfg).unwrap();
    reader.poll().unwrap();
    assert_eq!(reader.len(), 2);
    let flow = reader.hydrated(reader.flow_ids()[0]).unwrap();
    assert_eq!(flow.host, "api.vicanso.dev");
    assert_eq!(flow.status, Some(200));
    assert!(flow.client_ip.contains("iPhone 16"));
    assert_eq!(flow.response_body, b"hello-tun-0");
    assert!(!flow.rule_hits.is_empty());

    let prev_epoch = engine.stats().ring_epoch;
    engine.clear_ring().unwrap();
    assert!(engine.stats().ring_epoch > prev_epoch);

    engine.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn tls_mitm_and_zniff_local_probe_over_smoltcp_tun() {
    let dir = temp_dir("tls-probe-and-mitm");
    let (origin_ca_der, origin_acceptor) = make_tls_origin_acceptor("secure.vicanso.dev");
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((sock, _)) = origin.accept().await
            && let Ok(mut tls_sock) = origin_acceptor.accept(sock).await
        {
            let mut buf = [0u8; 4096];
            let _ = tls_sock.read(&mut buf).await.unwrap();
            let body = r#"{"domain":"secure.vicanso.dev","via":"tun"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tls_sock.write_all(resp.as_bytes()).await.unwrap();
            let _ = tls_sock.shutdown().await;
        }
    });

    let ring_dir = dir.join("ring");
    let mut cfg = TunConfig::new(dir.join("ca"), &ring_dir);
    cfg.extra_root_certs_der.push(origin_ca_der);
    cfg.rules_text = format!(
        "resolve secure.vicanso.dev 127.0.0.1:{origin_port}\n\
         header secure.vicanso.dev res set X-Tls-Mitm ok"
    );
    let engine = Arc::new(TunEngine::new(cfg.clone()).unwrap());
    engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();
    let ca_der = engine.ca().cert_der();

    let mut client = VirtualTunClient::new();
    let dns_server = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 53);

    // 1. https://zniff.local/probe must resolve via FakeDNS and terminate TLS probe locally.
    let probe_ip = client.dns_query_a(&engine, "zniff.local", dns_server).await;
    assert_eq!(probe_ip, Ipv4Addr::new(198, 18, 0, 1));
    let probe_resp = client
        .tls_exchange(
            &engine,
            SocketAddr::new(IpAddr::V4(probe_ip), 443),
            "zniff.local",
            ca_der.as_ref(),
            b"GET /probe HTTP/1.1\r\nHost: zniff.local\r\nConnection: close\r\n\r\n",
        )
        .await;
    let probe_text = String::from_utf8_lossy(&probe_resp);
    assert!(
        probe_text.starts_with("HTTP/1.1 200 OK\r\n"),
        "{probe_text}"
    );
    assert!(probe_text.contains(r#""tls":"trusted""#), "{probe_text}");

    // 2. Full TLS-in-TLS MITM for secure.vicanso.dev over FakeDNS + smoltcp + RingLogReader.
    let secure_ip = client
        .dns_query_a(&engine, "secure.vicanso.dev", dns_server)
        .await;
    let mitm_resp = client
        .tls_exchange(
            &engine,
            SocketAddr::new(IpAddr::V4(secure_ip), 443),
            "secure.vicanso.dev",
            ca_der.as_ref(),
            b"GET /v1/profile HTTP/1.1\r\nHost: secure.vicanso.dev\r\nConnection: close\r\n\r\n",
        )
        .await;
    let mitm_text = String::from_utf8_lossy(&mitm_resp);
    assert!(mitm_text.starts_with("HTTP/1.1 200 OK\r\n"), "{mitm_text}");
    assert!(
        mitm_text
            .to_ascii_lowercase()
            .contains("x-tls-mitm: ok\r\n"),
        "{mitm_text}"
    );
    assert!(
        mitm_text.contains(r#"{"domain":"secure.vicanso.dev","via":"tun"}"#),
        "{mitm_text}"
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut reader = RingLogReader::open(RingLogConfig::new(ring_dir)).unwrap();
    reader.poll().unwrap();
    assert!(
        reader
            .flows()
            .iter()
            .any(|f| { f.host == "secure.vicanso.dev" && f.status == Some(200) })
    );

    engine.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn allow_hosts_and_bypass_rules_enforced_over_tun() {
    let dir = temp_dir("allow-bypass");
    let raw_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let raw_port = raw_origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = raw_origin.accept().await {
            let mut buf = [0u8; 256];
            let n = sock.read(&mut buf).await.unwrap();
            assert!(
                n > 0 && buf[0] == 0x16,
                "bypass must forward raw ClientHello"
            );
            sock.write_all(b"BYPASS_OK").await.unwrap();
        }
    });

    let mut cfg = TunConfig::new(dir.join("ca"), dir.join("ring"));
    cfg.allow_hosts_strict = true;
    cfg.allow_hosts_text = "*.vicanso.dev -blocked.vicanso.dev".to_string();
    cfg.bypass_text = "bypass.vicanso.dev".to_string();
    cfg.rules_text = format!("resolve bypass.vicanso.dev 127.0.0.1:{raw_port}");

    let engine = Arc::new(TunEngine::new(cfg).unwrap());
    engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();

    let mut client = VirtualTunClient::new();
    let dns_server = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 53);

    // 1. Denied host must be rejected and counted in allow_denied_summary.
    let blocked_ip = client
        .dns_query_a(&engine, "blocked.vicanso.dev", dns_server)
        .await;
    let blocked_resp = client
        .tcp_exchange(
            &engine,
            SocketAddr::new(IpAddr::V4(blocked_ip), 80),
            b"GET /secret HTTP/1.1\r\nHost: blocked.vicanso.dev\r\nConnection: close\r\n\r\n",
        )
        .await;
    assert!(String::from_utf8_lossy(&blocked_resp).contains("403 Forbidden"));
    assert_eq!(engine.hub().allow_denied_summary().total, 1);

    // 2. Bypassed TLS host must receive raw ClientHello on upstream without MITM.
    let bypass_ip = client
        .dns_query_a(&engine, "bypass.vicanso.dev", dns_server)
        .await;
    let hello = craft_sni_hello("bypass.vicanso.dev");
    let raw_reply = client
        .tcp_exchange(&engine, SocketAddr::new(IpAddr::V4(bypass_ip), 443), &hello)
        .await;
    assert_eq!(raw_reply, b"BYPASS_OK");

    engine.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

fn craft_sni_hello(host: &str) -> Vec<u8> {
    let name = host.as_bytes();
    let sni_entry_len = 3 + name.len();
    let sni_ext_len = 2 + sni_entry_len;
    let ext_total = 4 + sni_ext_len;
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]);
    body.extend_from_slice(&[0x22; 32]);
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

fn make_tls_origin_acceptor(domain: &str) -> (Vec<u8>, TlsAcceptor) {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);

    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params = rcgen::CertificateParams::new(vec![domain.to_string()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).unwrap();

    let server_cfg = zniff_core::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf_cert.der().clone(), ca_cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    (
        ca_cert.der().to_vec(),
        TlsAcceptor::from(Arc::new(server_cfg)),
    )
}
