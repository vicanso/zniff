use super::*;

#[test]
fn rule_switches_skip_matching_without_rewriting_the_text() {
    let dir = std::env::temp_dir().join(format!("zniff-mute-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Hub::new(ca).unwrap();
    hub.set_rules("delay example.com 1s\nbreak example.com");
    assert!(matches!(
        hub.plan("example.com", "/").action,
        Some(rules::Action::BreakRequest(_))
    ));
    hub.set_breaks_enabled(false);
    let kept = hub.plan("example.com", "/");
    assert!(kept.action.is_none());
    assert!(!kept.delay.is_zero());
    hub.set_rules_enabled(false);
    assert_eq!(hub.plan("example.com", "/"), rules::Effect::default());
    assert_eq!(hub.effective_rules_count(), 2);
    let id = hub.with_session(|session| {
        session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "example.com".into(),
            path: "/".into(),
            url: "http://example.com/".into(),
            request_headers: Vec::new(),
        })
    });
    hub.note_rules(id, "example.com", "/");
    assert!(hub.with_session(|session| session.get(id).unwrap().rule_hit.is_empty()));
    hub.set_rules_enabled(true);
    hub.note_rules(id, "example.com", "/");
    assert_eq!(
        hub.with_session(|session| session.get(id).unwrap().rule_hit.clone()),
        "delay"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn status_only_map_local_query_rewrite_and_composed_request_work() {
    let dir = std::env::temp_dir().join(format!("zniff-p1-proxy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules(
        "map-local 127.0.0.1/status-only status=204\n\
             query 127.0.0.1/items set env staging\n\
             query 127.0.0.1/items del drop\n",
    );

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });

    // 1. Status-only map-local returns 204 with empty body without dialing origin.
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
            .write_all(b"GET http://127.0.0.1:9/status-only HTTP/1.1\r\nHost: 127.0.0.1:9\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    let mut raw = Vec::new();
    client.read_to_end(&mut raw).await.unwrap();
    let head = String::from_utf8_lossy(&raw);
    assert!(head.starts_with("HTTP/1.1 204 "), "{head}");

    // 2. Standalone composed request + query rule rewrite against a real local origin.
    let origin = listen().await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = socket.read(&mut buf).await.unwrap();
        let req_text = String::from_utf8_lossy(&buf[..n]);
        assert!(
            req_text.starts_with("GET /items?keep=1&env=staging HTTP/1.1\r\n"),
            "{req_text}"
        );
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
    });

    let origin2 = listen().await.unwrap();
    let origin2_addr = origin2.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = origin2.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = socket.read(&mut buf).await.unwrap();
        socket
            .write_all(
                b"HTTP/1.1 201 Created\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone",
            )
            .await
            .unwrap();
    });

    let composed_id = replay_once(
        hub.clone(),
        None,
        ReplayOverride {
            method: Some("POST".into()),
            url: Some(format!("http://{origin2_addr}/scratch")),
            headers: Some(vec![("X-From".into(), "scratchpad".into())]),
            body: Some(b"hello".to_vec()),
        },
    )
    .await
    .unwrap();
    let composed_flow = hub
        .with_session(|session| session.get(composed_id).cloned())
        .unwrap();
    assert_eq!(composed_flow.status, Some(201));
    assert_eq!(composed_flow.response_body, b"done");

    let proxy3 = listen().await.unwrap();
    let proxy3_addr = proxy3.local_addr().unwrap();
    let hub_serve3 = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy3.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve3).await;
    });
    let mut client2 = TcpStream::connect(proxy3_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/items?keep=1&drop=2 HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    client2.write_all(req.as_bytes()).await.unwrap();
    let mut raw2 = Vec::new();
    client2.read_to_end(&mut raw2).await.unwrap();
    assert!(String::from_utf8_lossy(&raw2).ends_with("ok"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h2_applies_no_cache_and_block_rules() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-nocache-block-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(
        "no-cache 127.0.0.1/api\n\
             block 127.0.0.1/ads\n\
             block 127.0.0.1/ban status=451\n\
             block 127.0.0.1/drop drop\n",
    );
    let hub = Arc::new(hub);

    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, _accepts) = spawn_h2_origin(server).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sender = h2_client(&ca, proxy_addr, origin_addr).await;

    // 1. no-cache sets Cache-Control on request and response
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/items")
        .header("If-None-Match", "\"etag-1\"")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let res = sender.send_request(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache, no-store, must-revalidate")
    );
    let _ = res.into_body().collect().await.unwrap();

    // 2. block default 403
    let (status_403, body_403) = h2_send(&mut sender, "/ads/pixel").await;
    assert_eq!(status_403, StatusCode::FORBIDDEN);
    assert!(body_403.is_empty());

    // 3. block custom status 451
    let (status_451, body_451) = h2_send(&mut sender, "/ban/check").await;
    assert_eq!(status_451.as_u16(), 451);
    assert!(body_451.is_empty());

    // 4. block drop resets stream / closes connection and records error
    let drop_req = Request::builder()
        .method(Method::GET)
        .uri("/drop")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let drop_res = sender.send_request(drop_req).await;
    assert!(drop_res.is_err());

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 4);
    assert!(
        !flows[0]
            .request_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
    );
    assert!(flows[0].request_headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("cache-control") && v == "no-cache, no-store, must-revalidate"
    }));
    assert_eq!(flows[1].status, Some(403));
    assert_eq!(flows[2].status, Some(451));
    assert_eq!(flows[3].error.as_deref(), Some("规则阻断 (连接已断开)"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_json_mutation_signs_hmac_sha256_on_mutated_body() {
    let dir = std::env::temp_dir().join(format!("zniff-rule-vars-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let captured_req = Arc::new(std::sync::Mutex::new(String::new()));
    let captured_req_clone = Arc::clone(&captured_req);
    let origin_task = tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let raw = read_h1_message(&mut sock).await;
        *captured_req_clone.lock().unwrap() = String::from_utf8_lossy(&raw).into_owned();
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
    });

    hub.set_rules(&format!(
            "resolve api.vicanso.dev {origin_addr}\n\
             json api.vicanso.dev/v1 req set /amount 200\n\
             header api.vicanso.dev/v1 req set X-Signature {{{{hmac_sha256(\"dev-secret\", req.body)}}}}"
        ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let body = br#"{"amount":100}"#;
    let req = format!(
        "POST http://api.vicanso.dev/v1/pay HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    client.write_all(req.as_bytes()).await.unwrap();
    client.write_all(body).await.unwrap();
    let resp = read_h1_message(&mut client).await;
    assert!(String::from_utf8_lossy(&resp).contains("200 OK"));

    let seen = captured_req.lock().unwrap().clone();
    let (_, body_part) = seen.split_once("\r\n\r\n").expect("body separator");
    let parsed: serde_json::Value = serde_json::from_str(body_part).unwrap();
    assert_eq!(parsed["amount"], 200);

    let expected_mac = crate::rule_vars::hmac_sha256(b"dev-secret", body_part.as_bytes());
    let mut expected_hex = String::with_capacity(64);
    for b in expected_mac {
        use std::fmt::Write as _;
        let _ = write!(&mut expected_hex, "{b:02x}");
    }
    assert!(
        seen.to_ascii_lowercase()
            .contains(&format!("x-signature: {expected_hex}")),
        "missing updated HMAC signature in upstream request:\n{seen}"
    );

    origin_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn proxy_hooks_trait_intercepts_request_and_response() {
    use super::{
        ProxyHooks, RequestHookInput, RequestHookMutation, RequestHookOutcome, ResponseHookInput,
        ResponseHookMutation,
    };
    use std::any::Any;
    use std::future::Future;
    use std::pin::Pin;

    struct TestHooks;

    impl ProxyHooks for TestHooks {
        fn as_any(&self) -> &(dyn Any + Send + Sync) {
            self
        }

        fn has_request_interceptors(&self, host: &str, path: &str) -> bool {
            host == "api.vicanso.dev" && path.starts_with("/v1")
        }

        fn has_response_interceptors(&self, host: &str, path: &str) -> bool {
            host == "api.vicanso.dev" && path.starts_with("/v2")
        }

        fn run_request_hooks<'a>(
            &'a self,
            _hub: &'a Arc<Hub>,
            _input: RequestHookInput<'a>,
        ) -> Pin<Box<dyn Future<Output = Option<RequestHookOutcome>> + Send + 'a>> {
            Box::pin(async {
                Some(RequestHookOutcome::Mutate(RequestHookMutation {
                    method: None,
                    path: Some("/v2/hooked".to_string()),
                    headers: Some(vec![("X-Core-Hook".to_string(), "1".to_string())]),
                    body: Some(b"{\"hooked\":true}".to_vec()),
                }))
            })
        }

        fn run_response_hooks<'a>(
            &'a self,
            _hub: &'a Hub,
            _input: ResponseHookInput<'a>,
        ) -> Pin<Box<dyn Future<Output = Option<ResponseHookMutation>> + Send + 'a>> {
            Box::pin(async {
                Some(ResponseHookMutation {
                    status: Some(202),
                    headers: Some(vec![("X-Core-Res".to_string(), "ok".to_string())]),
                    body: Some(b"{\"resHooked\":true}".to_vec()),
                })
            })
        }
    }

    let dir = std::env::temp_dir().join(format!("zniff-core-hooks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_hooks(Arc::new(TestHooks));

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen_origin = Arc::new(std::sync::Mutex::new(String::new()));
    let seen_clone = Arc::clone(&seen_origin);
    let origin_task = tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let raw = read_h1_message(&mut sock).await;
        *seen_clone.lock().unwrap() = String::from_utf8_lossy(&raw).into_owned();
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
    });

    hub.set_rules(&format!("resolve api.vicanso.dev {origin_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"POST http://api.vicanso.dev/v1/raw HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Length: 3\r\nConnection: close\r\n\r\nraw")
        .await
        .unwrap();
    let resp = read_h1_message(&mut client).await;
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.starts_with("HTTP/1.1 202 "), "{resp_text}");
    assert!(resp_text.contains("{\"resHooked\":true}"), "{resp_text}");
    let upstream = seen_origin.lock().unwrap().clone();
    assert!(
        upstream.starts_with("POST /v2/hooked HTTP/1.1\r\n"),
        "{upstream}"
    );
    assert!(upstream.contains("{\"hooked\":true}"), "{upstream}");
    origin_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_rule_group_echo_origin() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = origin.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let raw = read_h1_message(&mut sock).await;
                let text = String::from_utf8_lossy(&raw).into_owned();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    text.len(),
                    text
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    (origin_addr, task)
}

async fn send_rule_group_get(proxy_addr: SocketAddr, path: &str) -> String {
    let req = format!(
        "GET http://api.vicanso.dev{path} HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n"
    );
    send_proxy_http_raw(proxy_addr, req.as_bytes()).await
}

#[tokio::test]
async fn rule_groups_stack_toggle_and_respect_workspace_precedence() {
    use crate::config::RuleGroup;

    let dir = std::env::temp_dir().join(format!("zniff-rule-groups-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let group_file = dir.join("group-ping.txt");
    let ws_file = dir.join("ws-ping.txt");
    std::fs::write(&group_file, "group-ping").unwrap();
    std::fs::write(&ws_file, "ws-wins").unwrap();
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let (origin_addr, origin_task) = spawn_rule_group_echo_origin().await;

    let make_groups = |b_enabled: bool| {
        vec![
            RuleGroup {
                name: "GroupA".into(),
                enabled: true,
                rules: format!(
                    "resolve api.vicanso.dev {origin_addr}\nheader api.vicanso.dev req set X-Group-A on-a"
                ),
            },
            RuleGroup {
                name: "GroupB".into(),
                enabled: b_enabled,
                rules: format!(
                    "header api.vicanso.dev res set X-Group-B on-b\nmap-local api.vicanso.dev/ping {} status=201",
                    group_file.display()
                ),
            },
        ]
    };

    hub.set_rule_groups(&make_groups(true));
    assert_eq!(hub.effective_rules_count(), 4);

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let r1 = send_rule_group_get(proxy_addr, "/echo").await;
    assert!(r1.contains("HTTP/1.1 200 OK"), "{r1}");
    assert!(r1.to_ascii_lowercase().contains("x-group-a: on-a"), "{r1}");
    assert!(r1.to_ascii_lowercase().contains("x-group-b: on-b"), "{r1}");

    hub.set_rule_groups(&make_groups(false));
    assert_eq!(hub.effective_rules_count(), 2);
    let r2 = send_rule_group_get(proxy_addr, "/echo").await;
    assert!(r2.to_ascii_lowercase().contains("x-group-a: on-a"), "{r2}");
    assert!(!r2.to_ascii_lowercase().contains("x-group-b"), "{r2}");

    hub.set_rule_groups(&make_groups(true));
    let r_group = send_rule_group_get(proxy_addr, "/ping").await;
    assert!(r_group.starts_with("HTTP/1.1 201 "), "{r_group}");
    assert!(r_group.contains("group-ping"), "{r_group}");

    hub.set_rules(&format!(
        "map-local api.vicanso.dev/ping {} status=209",
        ws_file.display()
    ));
    let r3 = send_rule_group_get(proxy_addr, "/ping").await;
    assert!(r3.starts_with("HTTP/1.1 209 "), "{r3}");
    assert!(r3.contains("ws-wins"), "{r3}");

    origin_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_body_match_rpc_origin() -> (SocketAddr, Arc<std::sync::Mutex<Vec<Vec<u8>>>>) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let received_bodies = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let received_bg = Arc::clone(&received_bodies);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let received = Arc::clone(&received_bg);
            tokio::spawn(async move {
                let (head_bytes, rest) = read_header_block(&mut sock).await.unwrap();
                let head = parse_head(&head_bytes).unwrap();
                let mut reader = Prefixed {
                    prefix: rest,
                    pos: 0,
                    inner: &mut sock,
                };
                let body = if let Some(len) = content_length(&head.headers) {
                    read_exact(&mut reader, len).await.unwrap()
                } else {
                    Vec::new()
                };
                received.lock().unwrap().push(body);
                reader
                    .inner
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                    )
                    .await
                    .unwrap();
            });
        }
    });
    (origin_addr, received_bodies)
}

#[tokio::test]
async fn plain_http_post_body_and_gzip_chunked_match_delay_and_map_local() {
    let (origin_addr, received_bodies) = spawn_body_match_rpc_origin().await;

    let dir = std::env::temp_dir().join(format!("zniff-body-match-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules(&format!(
        "resolve api.vicanso.dev 127.0.0.1:{}\n\
         delay api.vicanso.dev/rpc 220ms body=slowAction\n\
         map-local api.vicanso.dev/rpc status=429 body=mockLimit\n",
        origin_addr.port()
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // 1. Plain JSON without matching body -> fast 200 OK, no rule hit.
    let fast_body = br#"{"cmd":"fastPing"}"#;
    let fast_req = format!(
        "POST http://api.vicanso.dev/rpc HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        fast_body.len(),
        std::str::from_utf8(fast_body).unwrap()
    );
    let t0 = std::time::Instant::now();
    let fast_resp = send_proxy_http_raw(proxy_addr, fast_req.as_bytes()).await;
    let fast_elapsed = t0.elapsed();
    assert!(fast_resp.starts_with("HTTP/1.1 200"), "{fast_resp}");
    assert!(
        fast_elapsed < Duration::from_millis(180),
        "unmatched body should not delay: {fast_elapsed:?}"
    );

    // 2. Gzip-compressed body containing `slowAction` -> decompresses to match `delay` (>= 200ms).
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, br#"{"cmd":"slowAction"}"#).unwrap();
    let gz_body = gz.finish().unwrap();
    let mut slow_req = format!(
        "POST http://api.vicanso.dev/rpc HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        gz_body.len()
    )
    .into_bytes();
    slow_req.extend_from_slice(&gz_body);
    let t1 = std::time::Instant::now();
    let slow_resp = send_proxy_http_raw(proxy_addr, &slow_req).await;
    let slow_elapsed = t1.elapsed();
    assert!(slow_resp.starts_with("HTTP/1.1 200"), "{slow_resp}");
    assert!(
        slow_elapsed >= Duration::from_millis(200),
        "gzipped slowAction should trigger 220ms delay, got {slow_elapsed:?}"
    );

    // 3. Chunked body containing `mockLimit` -> short-circuited 429 without hitting origin.
    let part1 = br#"{"cmd":"#;
    let part2 = br#""mockLimit"}"#;
    let chunked_req = format!(
        "POST http://api.vicanso.dev/rpc HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        part1.len(),
        std::str::from_utf8(part1).unwrap(),
        part2.len(),
        std::str::from_utf8(part2).unwrap(),
    );
    let mock_resp = send_proxy_http_raw(proxy_addr, chunked_req.as_bytes()).await;
    assert!(mock_resp.starts_with("HTTP/1.1 429"), "{mock_resp}");

    // Wait for all 3 flows to finish and verify origin saw only the first 2.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let done =
            hub.with_session(|s| s.flows().iter().filter(|f| f.finished_at.is_some()).count());
        if done == 3 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "flows did not finish"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert_eq!(received_bodies.lock().unwrap().len(), 2);
    let flows = hub.with_session(|s| s.iter().cloned().collect::<Vec<_>>());
    assert_eq!(flows[0].rule_hit, "resolve");
    assert_eq!(flows[1].rule_hit, "resolve delay");
    assert_eq!(flows[2].rule_hit, "resolve map-local");
    assert_eq!(flows[2].status, Some(429));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_mitm_delay_res_waits_after_origin_response_for_matching_body() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-delay-res-mitm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["api.vicanso.dev"]);
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let mut server_config = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_leaf.der().clone(), origin_ca.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    server_config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();

    let (origin_rx_tx, origin_rx_rx) = tokio::sync::oneshot::channel::<std::time::Instant>();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut req_head = Vec::new();
        let mut byte = [0u8; 1];
        while !req_head.ends_with(b"\r\n\r\n") {
            let n = tls.read(&mut byte).await.unwrap();
            assert_ne!(n, 0);
            req_head.push(byte[0]);
        }
        let head = parse_head(&req_head).unwrap();
        let len = content_length(&head.headers).unwrap_or(0);
        if len > 0 {
            let mut body_buf = vec![0u8; len];
            tls.read_exact(&mut body_buf).await.unwrap();
        }
        let _ = origin_rx_tx.send(std::time::Instant::now());
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npaid")
            .await
            .unwrap();
    });

    hub.set_rules(&format!(
        "resolve api.vicanso.dev 127.0.0.1:{}\n\
         delay api.vicanso.dev/pay res 240ms body=confirmPay\n",
        origin_addr.port()
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    tcp.write_all(b"CONNECT api.vicanso.dev:443 HTTP/1.1\r\nHost: api.vicanso.dev:443\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut tcp).await;

    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let mut tls = timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_cfg))
            .connect(ServerName::try_from("api.vicanso.dev").unwrap(), tcp),
    )
    .await
    .unwrap()
    .unwrap();

    let payload = br#"{"action":"confirmPay"}"#;
    let req = format!(
        "POST /pay HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        std::str::from_utf8(payload).unwrap()
    );
    let client_sent_at = std::time::Instant::now();
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), tls.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let client_done_at = std::time::Instant::now();
    let origin_received_at = origin_rx_rx.await.unwrap();

    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.contains("paid"), "{resp_text}");
    let to_origin = origin_received_at.saturating_duration_since(client_sent_at);
    let total = client_done_at.saturating_duration_since(client_sent_at);
    assert!(
        to_origin < Duration::from_millis(160),
        "delay ... res must forward request promptly to origin, took {to_origin:?}"
    );
    assert!(
        total >= Duration::from_millis(210),
        "delay ... res must delay response to client by >= 210ms, took {total:?}"
    );

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.rule_hit, "resolve delay");

    let _ = std::fs::remove_dir_all(&dir);
}
