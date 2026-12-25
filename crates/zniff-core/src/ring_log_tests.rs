//! Comprehensive tests for `ring_log`, `ProxyLimits`, `RuntimeProfile`, and `Hub::with_limits_and_sink`.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::ca::Ca;
use crate::proxy::{
    FlowSink, Hub, MOBILE_MAX_BUFFERED_REQUEST_BODY, MOBILE_MEMORY_PRESSURE_THRESHOLD_BYTES,
    MOBILE_POOL_CAP, ProxyLimits, RingLogFlowSink, RuntimeProfile, SessionFlowSink,
    TUNNEL_NOTICE_MEMORY_PRESSURE, listen, spawn_test_serve,
};
use crate::ring_log::{
    DEFAULT_INLINE_BODY_THRESHOLD, DEFAULT_MAX_TOTAL_SIZE, DEFAULT_SEGMENT_SIZE, FRAME_HEADER_LEN,
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogReader, RingLogSink, RingResponseHead,
    SEGMENT_HEADER_LEN,
};
use crate::session::{ConnInfo, Direction, FlowDraft, Protocol, RuleHit, Session};

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "zniff-ring-test-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_corrupt_frame(payload_len: u32, checksum: u32, tail: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; FRAME_HEADER_LEN + tail.len()];
    buf[0..4].copy_from_slice(b"ZREC");
    buf[4] = 1;
    buf[5] = 2;
    buf[8..16].copy_from_slice(&1_u64.to_le_bytes());
    buf[16..24].copy_from_slice(&99_u64.to_le_bytes());
    buf[24..28].copy_from_slice(&payload_len.to_le_bytes());
    buf[28..32].copy_from_slice(&checksum.to_le_bytes());
    buf[FRAME_HEADER_LEN..].copy_from_slice(tail);
    buf
}

fn sample_draft(host: &str, path: &str) -> FlowDraft {
    FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".to_string(),
        host: host.to_string(),
        path: path.to_string(),
        url: format!("https://{host}{path}"),
        request_headers: vec![
            ("Host".to_string(), host.to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ],
    }
}

#[test]
fn ring_log_full_flow_lifecycle_and_large_body_hydration() {
    let dir = temp_dir("lifecycle");
    let mut cfg = RingLogConfig::new(dir.join("capture-ring"));
    cfg.inline_body_threshold = 1024;
    cfg.max_body_bytes = 64 * 1024;

    let sink = RingLogSink::open(cfg.clone()).unwrap();
    assert_eq!(sink.epoch(), 1);

    let flow_id = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                sample_draft("api.vicanso.dev", "/v1/orders"),
                Some("127.0.0.1 (curl)"),
                crate::clock::now(),
            ),
        )
        .unwrap();

    sink.append_flow_updated(
        flow_id,
        &RingFlowUpdate {
            conn_info: Some(ConnInfo {
                dns_ms: Some(4),
                tcp_ms: Some(12),
                tls_ms: Some(25),
                reused: false,
                server_addr: "127.0.0.1:443".to_string(),
                tls_version: "TLS 1.3".to_string(),
                client_cert: "/tmp/client.pem".to_string(),
                dialed_before_start: true,
            }),
            rule_hits_set: Some((
                "header".to_string(),
                vec![RuleHit {
                    group_name: Some("mobile".to_string()),
                    line_no: 3,
                    verb: "header".to_string(),
                }],
            )),
            comment_append: Some("first-note".to_string()),
            ..Default::default()
        },
    )
    .unwrap();

    let small_req = b"{\"hello\":\"vicanso.dev\"}";
    let cap = cfg.max_body_bytes;
    sink.append_body_chunk(
        flow_id,
        Direction::Request,
        small_req.len() as u64,
        small_req,
        cap,
        true,
    )
    .unwrap();
    sink.append_flow_updated(
        flow_id,
        &RingFlowUpdate {
            response: Some(RingResponseHead {
                status: 200,
                response_at: crate::clock::now(),
                headers: vec![("Content-Type".into(), "application/octet-stream".into())],
                protocol: Some(Protocol::Http2),
            }),
            message: Some((Direction::Response, "TEXT".into(), "sse-frame-1".into())),
            pinned: Some(true),
            finished_at: Some(crate::clock::now()),
            ..Default::default()
        },
    )
    .unwrap();
    let large_res: Vec<u8> = (0..4096_usize).map(|i| (i % 251) as u8).collect();
    sink.append_body_chunk(
        flow_id,
        Direction::Response,
        large_res.len() as u64,
        &large_res,
        cap,
        true,
    )
    .unwrap();

    let mut reader = RingLogReader::open(cfg.clone()).unwrap();
    let poll = reader.poll().unwrap();
    assert_eq!(poll.epoch, 1);
    assert!(!poll.epoch_reset);
    assert_eq!(poll.updated_flow_ids, vec![flow_id]);
    assert_eq!(reader.len(), 1);

    let flow = reader.get(flow_id).unwrap();
    assert_eq!(flow.host, "api.vicanso.dev");
    assert_eq!(flow.protocol, Protocol::Http2);
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.client_ip, "127.0.0.1 (curl)");
    assert_eq!(flow.conn_info.dns_ms, Some(4));
    assert_eq!(flow.conn_info.tls_version, "TLS 1.3");
    assert_eq!(flow.rule_hits.len(), 2);
    assert_eq!(flow.comment, "first-note");
    assert!(flow.pinned);
    assert_eq!(flow.messages.len(), 1);
    assert_eq!(flow.request_body, small_req);
    assert!(!flow.request_spilled);
    assert!(flow.response_spilled);
    assert!(flow.response_body.is_empty());

    let hydrated = reader.hydrated(flow_id).unwrap();
    assert_eq!(hydrated.response_body, large_res);
    assert_eq!(
        reader.read_body(flow_id, Direction::Response).unwrap(),
        large_res
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ring_log_rotation_wrap_around_eviction_and_expired_slice_detection() {
    let dir = temp_dir("evict");
    let cfg = RingLogConfig {
        dir: dir.join("ring"),
        segment_size: 768,
        max_total_size: 2048,
        inline_body_threshold: 128,
        max_body_bytes: 16 * 1024,
    };
    let sink = RingLogSink::open(cfg.clone()).unwrap();
    let mut reader = RingLogReader::open(cfg.clone()).unwrap();

    let mut flow_ids = Vec::new();
    for idx in 0..12_u64 {
        let id = sink
            .append_flow_created(
                None,
                &RingFlowCreated::from_draft(
                    sample_draft("stream.vicanso.dev", &format!("/chunk/{idx}")),
                    None,
                    crate::clock::now(),
                ),
            )
            .unwrap();
        let body = vec![b'A' + (idx as u8 % 26); 400];
        sink.append_body_chunk(
            id,
            Direction::Response,
            400,
            &body,
            cfg.max_body_bytes,
            true,
        )
        .unwrap();
        sink.append_flow_updated(
            id,
            &RingFlowUpdate {
                finished_at: Some(crate::clock::now()),
                ..Default::default()
            },
        )
        .unwrap();
        flow_ids.push(id);
        if idx == 1 {
            reader.poll().unwrap();
        }
    }

    let seg_ids = sink.segment_ids();
    assert!(seg_ids.len() >= 2);
    assert!(
        seg_ids[0] > 1,
        "oldest segments must be evicted, kept {seg_ids:?}"
    );
    assert!(sink.total_bytes() <= cfg.max_total_size);

    // Non-unlinked segment files exist on disk for surviving segments.
    let on_disk_count = std::fs::read_dir(&cfg.dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ring"))
        .count();
    assert_eq!(on_disk_count, seg_ids.len());

    // Existing reader skips evicted segments cleanly and flags expired body from flow 1.
    reader.poll().unwrap();
    let first_hydrated = reader.hydrated(flow_ids[0]).unwrap();
    assert_eq!(first_hydrated.response_expired, Some(400));

    // Fresh reader recovers surviving flows whose FlowCreated survived eviction.
    let mut fresh_reader = RingLogReader::open(cfg.clone()).unwrap();
    fresh_reader.poll().unwrap();
    let latest_id = *flow_ids.last().unwrap();
    let latest_hydrated = fresh_reader.hydrated(latest_id).unwrap();
    assert_eq!(latest_hydrated.response_body.len(), 400);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ring_log_cross_restart_tail_recovery_and_epoch_clear() {
    let dir = temp_dir("restart-clear");
    let cfg = RingLogConfig {
        dir: dir.join("ring"),
        segment_size: 1024,
        max_total_size: 64 * 1024,
        inline_body_threshold: 4096,
        max_body_bytes: 64 * 1024,
    };

    let sink = RingLogSink::open(cfg.clone()).unwrap();
    let mut first_ids = Vec::new();
    for idx in 0..3 {
        let id = sink
            .append_flow_created(
                None,
                &RingFlowCreated::from_draft(
                    sample_draft("api.vicanso.dev", &format!("/before/{idx}")),
                    None,
                    crate::clock::now(),
                ),
            )
            .unwrap();
        first_ids.push(id);
    }
    sink.flush().unwrap();

    let mut reader = RingLogReader::open(cfg.clone()).unwrap();
    reader.poll().unwrap();
    assert_eq!(reader.flow_ids(), first_ids);
    let saved_cursor = reader.cursor();
    drop(sink);

    // Simulate writer restart on un-cleared segments.
    let sink_restarted = RingLogSink::open(cfg.clone()).unwrap();
    assert_eq!(sink_restarted.epoch(), 1);
    let id4 = sink_restarted
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                sample_draft("api.vicanso.dev", "/after/restart"),
                None,
                crate::clock::now(),
            ),
        )
        .unwrap();
    assert!(
        id4 > *first_ids.last().unwrap(),
        "IDs must not collide after restart"
    );

    let poll_delta = reader.poll().unwrap();
    assert_eq!(poll_delta.updated_flow_ids, vec![id4]);
    assert_eq!(reader.len(), 4);

    // A restarted reader with a saved cursor also resumes from that exact offset.
    let mut cursor_reader = RingLogReader::with_cursor(cfg.clone(), saved_cursor);
    let resumed = cursor_reader.poll().unwrap();
    assert_eq!(resumed.updated_flow_ids, vec![id4]);

    // Epoch clear advances epoch, removes old segments, and resets active reader cleanly.
    let new_epoch = sink_restarted.clear().unwrap();
    assert_eq!(new_epoch, 2);
    assert_eq!(sink_restarted.segment_ids().len(), 1);

    let clear_poll = reader.poll().unwrap();
    assert!(clear_poll.epoch_reset);
    assert_eq!(clear_poll.epoch, 2);
    assert_eq!(reader.epoch(), 2);
    assert!(reader.is_empty());

    // Restarting writer immediately after clear (zero flows written) preserves epoch 2.
    drop(sink_restarted);
    let sink_after_clear_restart = RingLogSink::open(cfg.clone()).unwrap();
    assert_eq!(sink_after_clear_restart.epoch(), 2);

    let id5 = sink_after_clear_restart
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                sample_draft("test.vicanso.dev", "/epoch2"),
                None,
                crate::clock::now(),
            ),
        )
        .unwrap();
    let post_clear = reader.poll().unwrap();
    assert!(!post_clear.epoch_reset);
    assert_eq!(post_clear.updated_flow_ids, vec![id5]);
    assert_eq!(reader.len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ring_log_corrupted_tail_and_partial_frame_resilience() {
    let dir = temp_dir("corrupt");
    let cfg = RingLogConfig {
        dir: dir.join("ring"),
        segment_size: 8192,
        max_total_size: 64 * 1024,
        inline_body_threshold: 4096,
        max_body_bytes: 64 * 1024,
    };
    let sink = RingLogSink::open(cfg.clone()).unwrap();
    let id1 = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                sample_draft("api.vicanso.dev", "/valid-1"),
                None,
                crate::clock::now(),
            ),
        )
        .unwrap();
    let id2 = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                sample_draft("api.vicanso.dev", "/valid-2"),
                None,
                crate::clock::now(),
            ),
        )
        .unwrap();
    sink.flush().unwrap();
    let seg_path = std::fs::read_dir(&cfg.dir)
        .unwrap()
        .flatten()
        .find(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ring"))
        .unwrap()
        .path();
    let valid_len = std::fs::metadata(&seg_path).unwrap().len();
    drop(sink);

    // Case 1: Append partial frame header (< 32 bytes).
    {
        let mut f = OpenOptions::new().append(true).open(&seg_path).unwrap();
        f.write_all(b"ZREC\x01\x01\x00\x00").unwrap();
    }
    let mut reader = RingLogReader::open(cfg.clone()).unwrap();
    reader.poll().unwrap();
    assert_eq!(reader.flow_ids(), vec![id1, id2]);
    assert_eq!(reader.cursor().byte_offset, valid_len);

    // Case 2: Valid header claiming 200-byte payload, only 20 bytes present (truncated payload).
    OpenOptions::new()
        .write(true)
        .open(&seg_path)
        .unwrap()
        .set_len(valid_len)
        .unwrap();
    OpenOptions::new()
        .append(true)
        .open(&seg_path)
        .unwrap()
        .write_all(&fake_corrupt_frame(200, 0, &[0xAA; 20]))
        .unwrap();
    let mut reader2 = RingLogReader::open(cfg.clone()).unwrap();
    reader2.poll().unwrap();
    assert_eq!(reader2.flow_ids(), vec![id1, id2]);
    assert_eq!(reader2.cursor().byte_offset, valid_len);

    // Case 3: Full-length frame with corrupted payload checksum -> ignored cleanly.
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&seg_path)
        .unwrap();
    f.set_len(valid_len).unwrap();
    f.seek(SeekFrom::Start(valid_len)).unwrap();
    f.write_all(&fake_corrupt_frame(32, 0xDEAD_BEEF, &[0; 32]))
        .unwrap();
    drop(f);
    reader.poll().unwrap();
    assert_eq!(reader.cursor().byte_offset, valid_len);

    // Case 4: Reopening RingLogSink truncates corrupted tail and appends clean record id3.
    let sink_recovered = RingLogSink::open(cfg.clone()).unwrap();
    assert_eq!(std::fs::metadata(&seg_path).unwrap().len(), valid_len);
    let id3 = sink_recovered
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                sample_draft("api.vicanso.dev", "/recovered-3"),
                None,
                crate::clock::now(),
            ),
        )
        .unwrap();
    assert!(id3 > id2);
    let mut check_buf = Vec::new();
    OpenOptions::new()
        .read(true)
        .open(&seg_path)
        .unwrap()
        .read_to_end(&mut check_buf)
        .unwrap();
    assert!(check_buf.len() as u64 > SEGMENT_HEADER_LEN);

    reader.poll().unwrap();
    assert_eq!(reader.flow_ids(), vec![id1, id2, id3]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn proxy_limits_desktop_and_mobile_defaults_and_ring_config_defaults() {
    let desktop = ProxyLimits::for_profile(RuntimeProfile::Desktop);
    assert_eq!(desktop.profile, RuntimeProfile::Desktop);
    assert_eq!(desktop.session_cap, 256 * 1024 * 1024);
    assert_eq!(desktop.max_buffered_request_body, 64 * 1024 * 1024);
    assert_eq!(desktop.h2_pool_cap, 128);
    assert_eq!(desktop.http1_pool_cap, 128);
    assert_eq!(desktop.body_cap, crate::session::BODY_CAP);
    assert_eq!(desktop.memory_pressure_threshold_bytes, None);

    let mobile = ProxyLimits::for_profile(RuntimeProfile::MobileExtension);
    assert_eq!(mobile.profile, RuntimeProfile::MobileExtension);
    assert_eq!(mobile.session_cap, 0);
    assert_eq!(
        mobile.max_buffered_request_body,
        MOBILE_MAX_BUFFERED_REQUEST_BODY
    );
    assert_eq!(mobile.h2_pool_cap, MOBILE_POOL_CAP);
    assert_eq!(mobile.http1_pool_cap, MOBILE_POOL_CAP);
    assert_eq!(mobile.body_cap, crate::session::BODY_CAP);
    assert_eq!(
        mobile.memory_pressure_threshold_bytes,
        Some(MOBILE_MEMORY_PRESSURE_THRESHOLD_BYTES)
    );

    let ring_cfg = RingLogConfig::new("/tmp/zniff-default-ring");
    assert_eq!(ring_cfg.segment_size, DEFAULT_SEGMENT_SIZE);
    assert_eq!(ring_cfg.max_total_size, DEFAULT_MAX_TOTAL_SIZE);
    assert_eq!(
        ring_cfg.inline_body_threshold,
        DEFAULT_INLINE_BODY_THRESHOLD
    );
}

#[test]
fn session_flow_sink_implements_flow_sink_for_desktop_session() {
    let session = Arc::new(std::sync::Mutex::new(Session::default()));
    let sink: Arc<dyn FlowSink> = Arc::new(SessionFlowSink::new(
        Arc::clone(&session),
        crate::session::BODY_CAP,
    ));
    let id = sink.open(
        sample_draft("api.vicanso.dev", "/desktop"),
        Some("127.0.0.1 (Safari)"),
    );
    sink.set_response(
        id,
        201,
        vec![("Content-Type".to_string(), "text/plain".to_string())],
        None,
    );
    sink.record_chunk(id, Direction::Response, 7, b"created", None);
    sink.mark_finished(id);

    let guard = session.lock().unwrap();
    let flow = guard.get(id).unwrap();
    assert_eq!(flow.status, Some(201));
    assert_eq!(flow.client_ip, "127.0.0.1 (Safari)");
    assert_eq!(flow.response_body, b"created");
    assert!(flow.finished_at.is_some());
}

#[tokio::test]
async fn hub_with_limits_and_sink_emits_http_flows_into_ring_log_with_zero_session_retention() {
    let dir = temp_dir("hub-ring-e2e");
    let ca = Arc::new(Ca::open(&dir.join("ca")).unwrap());
    let ring_cfg = RingLogConfig {
        dir: dir.join("capture-ring"),
        segment_size: 64 * 1024,
        max_total_size: 512 * 1024,
        inline_body_threshold: 512,
        max_body_bytes: 256 * 1024,
    };
    let ring = Arc::new(RingLogSink::open(ring_cfg.clone()).unwrap());
    let sink: Arc<dyn FlowSink> = Arc::new(RingLogFlowSink::new(Arc::clone(&ring)));

    let hub =
        Arc::new(Hub::with_limits_and_sink(ca, ProxyLimits::mobile_extension(), sink).unwrap());
    assert_eq!(hub.limits().session_cap, 0);

    // Local origin returning a 2 KiB response (> 512-byte inline threshold).
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    let big_resp = "M".repeat(2048);
    let resp_copy = big_resp.clone();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sock.read(&mut buf).await.unwrap();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{resp_copy}",
            resp_copy.len()
        );
        sock.write_all(reply.as_bytes()).await.unwrap();
    });

    hub.set_rules(&format!(
        "map-remote api.vicanso.dev http://127.0.0.1:{origin_port}\n\
         header api.vicanso.dev res set X-Zniff-Mobile ok"
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    spawn_test_serve(proxy, Arc::clone(&hub));

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req_body = r#"{"domain":"api.vicanso.dev"}"#;
    let raw_req = format!(
        "POST http://api.vicanso.dev/v1/sync HTTP/1.1\r\n\
         Host: api.vicanso.dev\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{req_body}",
        req_body.len()
    );
    client.write_all(raw_req.as_bytes()).await.unwrap();
    let mut raw_resp = Vec::new();
    client.read_to_end(&mut raw_resp).await.unwrap();
    let resp_text = String::from_utf8_lossy(&raw_resp);
    assert!(resp_text.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_text}");
    assert!(resp_text.contains("X-Zniff-Mobile: ok\r\n"), "{resp_text}");

    // MobileExtension keeps zero flows in desktop in-memory Session.
    assert_eq!(hub.with_session(|s| s.len()), 0);

    let mut reader = RingLogReader::open(ring_cfg).unwrap();
    reader.poll().unwrap();
    assert_eq!(reader.len(), 1);
    let flow_id = reader.flow_ids()[0];
    let hydrated = reader.hydrated(flow_id).unwrap();
    assert_eq!(hydrated.status, Some(200));
    assert_eq!(hydrated.request_body, req_body.as_bytes());
    assert_eq!(hydrated.response_body, big_resp.as_bytes());
    assert!(!hydrated.rule_hits.is_empty());
    assert!(hydrated.finished_at.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

struct ChunkedUnknownLenBody {
    chunks: std::collections::VecDeque<bytes::Bytes>,
}

impl http_body::Body for ChunkedUnknownLenBody {
    type Data = bytes::Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Ready(
            self.chunks
                .pop_front()
                .map(|b| Ok(http_body::Frame::data(b))),
        )
    }
}

async fn spawn_h2_dummy_origin(
    origin_ca: &rcgen::Certificate,
    origin_leaf: &rcgen::Certificate,
    leaf_key: &rcgen::KeyPair,
) -> std::net::SocketAddr {
    let mut cfg = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_leaf.der().clone(), origin_ca.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    cfg.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((sock, _)) = listener.accept().await
            && let Ok(tls) = acceptor.accept(sock).await
        {
            let svc =
                hyper::service::service_fn(|_req: http::Request<hyper::body::Incoming>| async {
                    Ok::<_, std::convert::Infallible>(http::Response::new(
                        http_body_util::Full::new(bytes::Bytes::from_static(b"unmapped")),
                    ))
                });
            let _ = hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
                .serve_connection(hyper_util::rt::TokioIo::new(tls), svc)
                .await;
        }
    });
    addr
}

#[tokio::test]
async fn mobile_limits_stream_large_mapped_remote_without_content_length() {
    let dir = temp_dir("mobile-stream");
    let ca = Arc::new(Ca::open(&dir.join("ca")).unwrap());
    let ring = Arc::new(RingLogSink::open(RingLogConfig::new(dir.join("ring"))).unwrap());
    let sink: Arc<dyn FlowSink> = Arc::new(RingLogFlowSink::new(Arc::clone(&ring)));

    let mut limits = ProxyLimits::mobile_extension();
    limits.max_buffered_request_body = 4096;
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let h2_dummy_addr = spawn_h2_dummy_origin(&origin_ca, &origin_leaf, &leaf_key).await;

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    let received_bytes = Arc::new(AtomicUsize::new(0));
    let rec_bg = Arc::clone(&received_bytes);
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        while let Ok(n) = sock.read(&mut tmp).await {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(5).any(|w| w == b"0\r\n\r\n") {
                break;
            }
        }
        rec_bg.store(buf.len(), Ordering::Relaxed);
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nstream-ok",
        )
        .await
        .unwrap();
    });

    let mut hub_mut = Hub::with_limits_and_sink(Arc::clone(&ca), limits, sink).unwrap();
    hub_mut.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub_mut);
    hub.set_rules(&format!(
        "resolve stream.vicanso.dev 127.0.0.1\nmap-remote stream.vicanso.dev http://127.0.0.1:{origin_port}"
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    spawn_test_serve(proxy, Arc::clone(&hub));

    let mut connect_tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_req = format!(
        "CONNECT 127.0.0.1:{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
        h2_dummy_addr.port(),
        h2_dummy_addr.port()
    );
    connect_tcp.write_all(connect_req.as_bytes()).await.unwrap();
    let mut head_buf = [0u8; 64];
    let n = connect_tcp.read(&mut head_buf).await.unwrap();
    assert!(String::from_utf8_lossy(&head_buf[..n]).contains("200 Connection Established"));

    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"h2".to_vec()];
    let sni = rustls::pki_types::ServerName::try_from("stream.vicanso.dev".to_string()).unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(client_cfg))
        .connect(sni, connect_tcp)
        .await
        .unwrap();
    let (mut h2_sender, h2_conn) =
        hyper::client::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
            .handshake::<_, ChunkedUnknownLenBody>(hyper_util::rt::TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = h2_conn.await;
    });

    let body = ChunkedUnknownLenBody {
        chunks: std::collections::VecDeque::from([
            bytes::Bytes::from(vec![b'S'; 8192]),
            bytes::Bytes::from(vec![b'T'; 8192]),
        ]),
    };
    let h2_req = http::Request::builder()
        .method(http::Method::POST)
        .uri("/upload")
        .header("host", "stream.vicanso.dev")
        .body(body)
        .unwrap();
    let resp = tokio::time::timeout(Duration::from_secs(5), h2_sender.send_request(h2_req))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resp.status(), 200);
    let resp_body = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&resp_body[..], b"stream-ok");
    assert!(received_bytes.load(Ordering::Relaxed) >= 16 * 1024);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn memory_pressure_passthrough_skips_mitm_and_preserves_ring_notice() {
    let dir = temp_dir("mobile-pressure");
    let ca = Arc::new(Ca::open(&dir.join("ca")).unwrap());
    let ring_cfg = RingLogConfig::new(dir.join("ring"));
    let ring = Arc::new(RingLogSink::open(ring_cfg.clone()).unwrap());
    let sink: Arc<dyn FlowSink> = Arc::new(RingLogFlowSink::new(ring));

    let mut limits = ProxyLimits::mobile_extension();
    limits.memory_pressure_threshold_bytes = Some(1024);
    let hub = Arc::new(Hub::with_limits_and_sink(ca, limits, sink).unwrap());

    let rss_bytes = Arc::new(AtomicUsize::new(512));
    let rss_probe = Arc::clone(&rss_bytes);
    hub.set_memory_pressure_probe(Some(Arc::new(move || {
        Some(rss_probe.load(Ordering::Relaxed))
    })));
    assert!(!hub.is_memory_pressure_active());

    rss_bytes.store(2048, Ordering::Relaxed);
    assert!(hub.is_memory_pressure_active());

    let hello = build_sni_client_hello("api.vicanso.dev");
    let expected_hello_len = hello.len();
    let raw_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let raw_port = raw_origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut sock, _) = raw_origin.accept().await.unwrap();
        let mut head = vec![0u8; expected_hello_len];
        sock.read_exact(&mut head).await.unwrap();
        assert!(
            head[0] == 0x16,
            "origin must receive raw ClientHello on passthrough"
        );
        sock.write_all(b"RAW_ORIGIN_PASSTHROUGH").await.unwrap();
        sock.shutdown().await.unwrap();
        // Drain client EOF before dropping `sock` so Winsock sends FIN instead of RST.
        let mut drain = [0u8; 16];
        let _ = sock.read(&mut drain).await;
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    spawn_test_serve(proxy, Arc::clone(&hub));

    let mut conn = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_req =
        format!("CONNECT 127.0.0.1:{raw_port} HTTP/1.1\r\nHost: api.vicanso.dev\r\n\r\n");
    conn.write_all(connect_req.as_bytes()).await.unwrap();
    let mut connect_resp = [0u8; 64];
    let n = conn.read(&mut connect_resp).await.unwrap();
    assert!(String::from_utf8_lossy(&connect_resp[..n]).contains("200 Connection Established"));

    conn.write_all(&hello).await.unwrap();
    conn.shutdown().await.unwrap();
    let mut passthrough_reply = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(3),
        conn.read_to_end(&mut passthrough_reply),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(passthrough_reply, b"RAW_ORIGIN_PASSTHROUGH");

    let mut reader = RingLogReader::open(ring_cfg).unwrap();
    reader.poll().unwrap();
    assert_eq!(reader.len(), 1);
    let flow = reader.get(reader.flow_ids()[0]).unwrap();
    assert_eq!(flow.error.as_deref(), Some(TUNNEL_NOTICE_MEMORY_PRESSURE));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn hub_mobile_extension_respects_reduced_http1_pool_cap() {
    let dir = temp_dir("pool-cap");
    let ca = Arc::new(Ca::open(&dir.join("ca")).unwrap());
    let ring = Arc::new(RingLogSink::open(RingLogConfig::new(dir.join("ring"))).unwrap());
    let sink: Arc<dyn FlowSink> = Arc::new(RingLogFlowSink::new(ring));
    let hub =
        Arc::new(Hub::with_limits_and_sink(ca, ProxyLimits::mobile_extension(), sink).unwrap());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accept_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while held.len() <= MOBILE_POOL_CAP + 4 {
            let Ok((s, _)) = listener.accept().await else {
                break;
            };
            held.push(s);
        }
        held
    });

    for idx in 0..(MOBILE_POOL_CAP + 3) {
        let s = TcpStream::connect(addr).await.unwrap();
        hub.park_idle_for_test((format!("h{idx}.vicanso.dev"), 80), s)
            .await;
    }
    assert_eq!(hub.pool_len_for_test().await, MOBILE_POOL_CAP);

    accept_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ring_log_reader_prunes_rotated_and_excess_flows_keeping_pinned() {
    let dir = temp_dir("reader-prune");
    let cfg = RingLogConfig {
        dir: dir.join("ring"),
        segment_size: 768,
        max_total_size: 2048,
        inline_body_threshold: 128,
        max_body_bytes: 16 * 1024,
    };
    let sink = RingLogSink::open(cfg.clone()).unwrap();
    let mut reader = RingLogReader::open(cfg.clone()).unwrap().with_max_flows(4);

    let mut flow_ids = Vec::new();
    for idx in 0..10_u64 {
        let id = sink
            .append_flow_created(
                None,
                &RingFlowCreated::from_draft(
                    sample_draft("prune.vicanso.dev", &format!("/item/{idx}")),
                    None,
                    crate::clock::now(),
                ),
            )
            .unwrap();
        let body = vec![b'P'; 300];
        sink.append_body_chunk(
            id,
            Direction::Response,
            300,
            &body,
            cfg.max_body_bytes,
            true,
        )
        .unwrap();
        sink.append_flow_updated(
            id,
            &RingFlowUpdate {
                pinned: (idx == 0).then_some(true),
                finished_at: Some(crate::clock::now()),
                ..Default::default()
            },
        )
        .unwrap();
        flow_ids.push(id);
        let p = reader.poll().unwrap();
        assert!(p.updated_flow_ids.contains(&id));
        // Idle fast-path poll on unchanged tail segment produces 0 updates.
        let idle = reader.poll().unwrap();
        assert_eq!(idle.frames_applied, 0);
        assert!(idle.updated_flow_ids.is_empty());
    }

    assert_eq!(reader.len(), 4);
    assert!(
        reader.get(flow_ids[0]).is_some(),
        "pinned flow must survive unpinned budget pruning"
    );
    let pruned = reader.take_pruned_ids();
    assert_eq!(pruned.len(), 6);
    assert!(!pruned.contains(&flow_ids[0]));

    let _ = std::fs::remove_dir_all(&dir);
}

fn test_origin_cert() -> (rcgen::Certificate, rcgen::Certificate, rcgen::KeyPair) {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["stream.vicanso.dev".to_string()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    (ca_cert, leaf_cert, leaf_key)
}

fn build_sni_client_hello(host: &str) -> Vec<u8> {
    let name_bytes = host.as_bytes();
    let sni_entry_len = 3 + name_bytes.len();
    let sni_ext_len = 2 + sni_entry_len;
    let ext_total_len = 4 + sni_ext_len;
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2 legacy version
    body.extend_from_slice(&[0x11; 32]); // random
    body.push(0); // session id len
    body.extend_from_slice(&2_u16.to_be_bytes());
    body.extend_from_slice(&[0x13, 0x01]); // TLS_AES_128_GCM_SHA256
    body.extend_from_slice(&[1, 0]); // compression null
    body.extend_from_slice(&(ext_total_len as u16).to_be_bytes());
    body.extend_from_slice(&0_u16.to_be_bytes()); // server_name ext
    body.extend_from_slice(&(sni_ext_len as u16).to_be_bytes());
    body.extend_from_slice(&(sni_entry_len as u16).to_be_bytes());
    body.push(0); // host_name
    body.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
    body.extend_from_slice(name_bytes);

    let mut hs = Vec::new();
    hs.push(0x01); // ClientHello
    let len_bytes = (body.len() as u32).to_be_bytes();
    hs.extend_from_slice(&len_bytes[1..4]);
    hs.extend_from_slice(&body);

    let mut rec = Vec::new();
    rec.push(0x16); // Handshake
    rec.extend_from_slice(&[0x03, 0x01]);
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend_from_slice(&hs);
    rec
}

struct PartialVectoredWriter {
    buf: Vec<u8>,
    max_per_write: usize,
    eintr_countdown: usize,
}

impl Write for PartialVectoredWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let take = buf.len().min(self.max_per_write);
        self.buf.extend_from_slice(&buf[..take]);
        Ok(take)
    }

    fn write_vectored(&mut self, bufs: &[std::io::IoSlice<'_>]) -> std::io::Result<usize> {
        if self.eintr_countdown > 0 {
            self.eintr_countdown -= 1;
            if self.eintr_countdown == 1 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "simulated eintr",
                ));
            }
        }
        let mut remaining = self.max_per_write;
        let mut written = 0;
        for slice in bufs {
            if remaining == 0 {
                break;
            }
            let take = slice.len().min(remaining);
            self.buf.extend_from_slice(&slice[..take]);
            remaining -= take;
            written += take;
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn write_all_slices_handles_partial_vectored_writes_and_eintr() {
    let hdr = [0xAAu8; 48];
    let payload: Vec<u8> = (0..=255).cycle().take(777).collect();
    let mut writer = PartialVectoredWriter {
        buf: Vec::new(),
        max_per_write: 13,
        eintr_countdown: 3,
    };
    crate::ring_log::write_all_slices_for_test(&mut writer, &[&hdr, &payload]).unwrap();
    let mut expected = Vec::with_capacity(hdr.len() + payload.len());
    expected.extend_from_slice(&hdr);
    expected.extend_from_slice(&payload);
    assert_eq!(writer.buf, expected);
}

#[test]
fn vectored_body_chunk_roundtrips_multi_chunk_and_bounds_active_flows() {
    let dir = temp_dir("vectored-bounded");
    let cfg = RingLogConfig {
        dir: dir.clone(),
        segment_size: 4096,
        max_total_size: 64 * 1024,
        inline_body_threshold: 4096,
        max_body_bytes: 32 * 1024,
    };
    let sink = RingLogSink::open(cfg.clone()).unwrap();
    let mut reader = RingLogReader::open(cfg).unwrap();

    // Append >1024 abandoned flows (never finished) and verify writer map stays bounded <= 1024.
    let created_tmpl = RingFlowCreated::from_draft(
        sample_draft("api.vicanso.dev", "/stream"),
        Some("10.0.0.2 (ios)"),
        crate::clock::now(),
    );
    let mut last_id = 0;
    for _ in 0..1120 {
        last_id = sink.append_flow_created(None, &created_tmpl).unwrap();
    }
    assert!(
        sink.active_flow_count_for_test() <= 1024,
        "abandoned active_flows count {} exceeded cap",
        sink.active_flow_count_for_test()
    );

    // Write a multi-chunk response body spanning multiple frames without payload staging copy.
    let payload: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
    sink.append_body_chunk(
        last_id,
        Direction::Response,
        payload.len() as u64,
        &payload,
        32 * 1024,
        true,
    )
    .unwrap();
    sink.flush().unwrap();

    let polled = reader.poll().unwrap();
    assert!(polled.updated_flow_ids.contains(&last_id));
    assert_eq!(
        reader.read_body(last_id, Direction::Response).unwrap(),
        payload
    );

    let _ = std::fs::remove_dir_all(&dir);
}
