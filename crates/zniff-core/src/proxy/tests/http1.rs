use super::*;

#[tokio::test]
async fn plain_http_is_recorded_and_forwarded() {
    let dir = std::env::temp_dir().join(format!("snoop-proxy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sock.read(&mut buf).await.unwrap();
        let body = b"hello-snoop";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(body).await.unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/hi HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("hello-snoop"), "{text}");
    let flow = hub.with_session(|session| session.get(1).cloned());
    let flow = flow.expect("flow");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.response_body, b"hello-snoop");
    assert_eq!(flow.protocol, Protocol::Http11);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn replace_rewrites_a_plain_response_body() {
    let dir = std::env::temp_dir().join(format!("snoop-replace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules("replace 127.0.0.1 res hello -> hi there");
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sock.read(&mut buf).await.unwrap();
        let body = b"say hello";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(body).await.unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/hi HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("say hi there"), "{text}");
    assert!(!text.contains("say hello"), "{text}");
    let flow = hub.with_session(|session| session.get(1).cloned()).unwrap();
    assert_eq!(flow.response_body, b"say hi there");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plaintext_keep_alive_reuses_the_origin_socket() {
    let dir = std::env::temp_dir().join(format!("zniff-pool-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let accepts_bg = accepts.clone();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        accepts_bg.fetch_add(1, Ordering::SeqCst);
        for mark in [b"one", b"two"] {
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            while !buf.ends_with(b"\r\n\r\n") {
                let n = timeout(Duration::from_secs(5), sock.read(&mut byte))
                    .await
                    .unwrap()
                    .unwrap();
                assert_ne!(n, 0);
                buf.push(byte[0]);
            }
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", mark.len());
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.write_all(mark).await.unwrap();
        }
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = proxy.accept().await else {
                break;
            };
            let hub = hub_serve.clone();
            tokio::spawn(async move {
                let _ = handle_conn(socket, hub).await;
            });
        }
    });
    for mark in ["one", "two"] {
        let mut client = TcpStream::connect(proxy_addr).await.unwrap();
        let req = format!("GET http://{origin_addr}/x HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n");
        client.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&resp);
        assert!(text.contains(mark), "{text}");
    }
    assert_eq!(accepts.load(Ordering::SeqCst), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recording_body_finishes_on_end_of_stream_without_a_none_poll() {
    let dir = std::env::temp_dir().join(format!("zniff-body-end-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let id = open_recorded(&hub);
    hub.with_session(|session| session.set_response(id, 200, Vec::new(), None));
    {
        let mut body = RecordingBody::new(
            ChunkThenEnd {
                pending: std::collections::VecDeque::from([Bytes::from_static(b"hi")]),
            },
            hub.clone(),
            id,
            Direction::Response,
            None,
        );
        poll_once(&mut body);
        let flow = hub
            .with_session(|session| session.get(id).cloned())
            .unwrap();
        assert_eq!(flow.response_body, b"hi");
        assert!(
            flow.finished_at.is_some(),
            "last frame must finish the flow"
        );
    }

    let empty = open_recorded(&hub);
    hub.with_session(|session| session.set_response(empty, 304, Vec::new(), None));
    {
        let body = RecordingBody::new(AlreadyEnded, hub.clone(), empty, Direction::Response, None);
        drop(body);
    }
    let flow = hub
        .with_session(|session| session.get(empty).cloned())
        .unwrap();
    assert!(flow.response_body.is_empty());
    assert!(
        flow.finished_at.is_some(),
        "dropping an already-ended body must finish the flow"
    );

    let request = open_recorded(&hub);
    {
        let body = RecordingBody::new(AlreadyEnded, hub.clone(), request, Direction::Request, None);
        drop(body);
    }
    let flow = hub
        .with_session(|session| session.get(request).cloned())
        .unwrap();
    assert!(
        flow.finished_at.is_none(),
        "the request side copy must not mark the flow finished"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_head_204_hint_origin() -> (std::net::SocketAddr, Arc<AtomicU64>) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let accepts = Arc::new(AtomicU64::new(0));
    let accepts_bg = accepts.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let conn_num = accepts_bg.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::spawn(async move {
                loop {
                    let Ok((head_bytes, _)) = read_header_block(&mut sock).await else {
                        break;
                    };
                    let Ok(head) = parse_head(&head_bytes) else {
                        break;
                    };
                    if head.start.starts_with("HEAD /doc ") {
                        sock.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 9999\r\nKeep-Alive: timeout=5\r\n\r\n",
                        )
                        .await
                        .unwrap();
                    } else if head.start.starts_with("GET /empty ") {
                        sock.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                            .await
                            .unwrap();
                    } else if head.start.starts_with("GET /hint ") {
                        sock.write_all(
                            b"HTTP/1.1 103 Early Hints\r\nLink: </s.css>; rel=preload\r\n\r\n\
                              HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nhinted",
                        )
                        .await
                        .unwrap();
                        break;
                    } else {
                        let body = format!("conn-{conn_num}");
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        sock.write_all(reply.as_bytes()).await.unwrap();
                    }
                }
            });
        }
    });
    (origin_addr, accepts)
}

#[tokio::test]
async fn head_and_204_without_content_length_do_not_hang_keep_alive_and_replay_skips_103() {
    let dir = std::env::temp_dir().join(format!("zniff-no-body-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let (origin_addr, accepts) = spawn_head_204_hint_origin().await;

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut s1 = TcpStream::connect(proxy_addr).await.unwrap();
    s1.write_all(
        format!("HEAD http://{origin_addr}/doc HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let (h1, r1) = timeout(Duration::from_secs(2), read_header_block(&mut s1))
        .await
        .expect("HEAD must not hang")
        .unwrap();
    assert!(String::from_utf8_lossy(&h1).starts_with("HTTP/1.1 200 OK"));
    assert!(r1.is_empty());

    let mut s2 = TcpStream::connect(proxy_addr).await.unwrap();
    s2.write_all(
        format!("GET http://{origin_addr}/empty HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n")
            .as_bytes(),
    )
    .await
    .unwrap();
    let (h2, r2) = timeout(Duration::from_secs(2), read_header_block(&mut s2))
        .await
        .expect("204 without Content-Length must not hang")
        .unwrap();
    assert!(String::from_utf8_lossy(&h2).starts_with("HTTP/1.1 204"));
    assert!(r2.is_empty());

    let pool_deadline = Instant::now() + Duration::from_secs(2);
    while hub.pool.lock().await.is_empty() && Instant::now() < pool_deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        !hub.pool.lock().await.is_empty(),
        "204 response should have parked origin socket in HTTP/1.1 pool"
    );
    let mut s3 = TcpStream::connect(proxy_addr).await.unwrap();
    s3.write_all(
        format!(
            "GET http://{origin_addr}/after HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let (_, mut r3) = timeout(Duration::from_secs(2), read_header_block(&mut s3))
        .await
        .unwrap()
        .unwrap();
    while r3.len() < 6 {
        let mut tmp = [0u8; 16];
        let n = s3.read(&mut tmp).await.unwrap();
        if n == 0 {
            break;
        }
        r3.extend_from_slice(&tmp[..n]);
    }
    assert_eq!(&r3[..], b"conn-1");
    assert_eq!(accepts.load(Ordering::SeqCst), 1);

    let replay_id = timeout(
        Duration::from_secs(2),
        replay_once(
            hub.clone(),
            None,
            ReplayOverride {
                method: Some("GET".into()),
                url: Some(format!("http://{origin_addr}/hint")),
                headers: Some(Vec::new()),
                body: Some(Vec::new()),
            },
        ),
    )
    .await
    .expect("replay must not hang")
    .unwrap();
    let replayed = hub.with_session(|s| s.get(replay_id).cloned()).unwrap();
    assert_eq!(replayed.status, Some(200));
    assert_eq!(replayed.response_body, b"hinted");

    let _ = std::fs::remove_dir_all(&dir);
}

type CapturedChunkedReq = (Vec<(String, String)>, Vec<u8>);

async fn read_prefixed_http_body(sock: &mut TcpStream, head: &Head, rest: Vec<u8>) -> Vec<u8> {
    let mut reader = Prefixed {
        prefix: rest,
        pos: 0,
        inner: sock,
    };
    if let Some(len) = content_length(&head.headers) {
        read_exact(&mut reader, len).await.unwrap()
    } else if is_chunked(&head.headers) {
        let mut out = Vec::new();
        loop {
            let line = read_line(&mut reader).await.unwrap();
            let n = usize::from_str_radix(
                String::from_utf8_lossy(&line)
                    .trim()
                    .split(';')
                    .next()
                    .unwrap(),
                16,
            )
            .unwrap();
            if n == 0 {
                let _ = read_line(&mut reader).await.unwrap();
                break;
            }
            out.extend(read_exact(&mut reader, n).await.unwrap());
            let _ = read_exact(&mut reader, 2).await.unwrap();
        }
        out
    } else {
        Vec::new()
    }
}

async fn spawn_chunked_rules_origin() -> (std::net::SocketAddr, Arc<Mutex<Vec<CapturedChunkedReq>>>)
{
    use std::io::Write as _;

    let seen_reqs: Arc<Mutex<Vec<CapturedChunkedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = seen_reqs.clone();
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let seen_bg = seen_bg.clone();
            tokio::spawn(async move {
                let Ok((head_bytes, rest)) = read_header_block(&mut sock).await else {
                    return;
                };
                let head = parse_head(&head_bytes).unwrap();
                let body = read_prefixed_http_body(&mut sock, &head, rest).await;
                seen_bg.lock().unwrap().push((head.headers.clone(), body));

                if head.start.contains("/big") {
                    sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
                    let chunk_payload = vec![b'z'; 64 * 1024];
                    let header_line = format!("{:x}\r\n", chunk_payload.len());
                    for _ in 0..17 {
                        sock.write_all(header_line.as_bytes()).await.unwrap();
                        sock.write_all(&chunk_payload).await.unwrap();
                        sock.write_all(b"\r\n").await.unwrap();
                    }
                    sock.write_all(b"0\r\n\r\n").await.unwrap();
                } else {
                    let mut gz =
                        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                    gz.write_all(br#"{"status":"draft","ok":false}"#).unwrap();
                    let gz_bytes = gz.finish().unwrap();
                    let (part1, part2) = gz_bytes.split_at(gz_bytes.len() / 2);
                    sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
                    for part in [part1, part2] {
                        sock.write_all(format!("{:x}\r\n", part.len()).as_bytes())
                            .await
                            .unwrap();
                        sock.write_all(part).await.unwrap();
                        sock.write_all(b"\r\n").await.unwrap();
                    }
                    sock.write_all(b"0\r\n\r\n").await.unwrap();
                }
            });
        }
    });
    (origin_addr, seen_reqs)
}

#[tokio::test]
async fn chunked_plain_http_op_replace_json_and_overflow_passthrough_roundtrip() {
    let dir = std::env::temp_dir().join(format!("zniff-chunked-rules-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let (origin_addr, seen_reqs) = spawn_chunked_rules_origin().await;

    hub.set_rules(
        "json 127.0.0.1/graphql req set /variables/qty 99 op=MutateCart\n\
         replace 127.0.0.1/graphql req old-sku -> new-sku\n\
         replace 127.0.0.1/graphql res draft -> published\n\
         json 127.0.0.1/graphql res set /ok true\n\
         json 127.0.0.1/big req set /touch 1\n\
         json 127.0.0.1/big res set /touch 1\n",
    );

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let gql_part1 = br#"{"operationName":"MutateCart","variables":{"sku":"old-sku","qty":1},"#;
    let gql_part2 = br#""query":"mutation MutateCart { updateCart }"}"#;
    let mut client1 = TcpStream::connect(proxy_addr).await.unwrap();
    client1
        .write_all(
            format!(
                "POST http://{origin_addr}/graphql HTTP/1.1\r\nHost: {origin_addr}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    for part in [gql_part1.as_slice(), gql_part2.as_slice()] {
        client1
            .write_all(format!("{:x}\r\n", part.len()).as_bytes())
            .await
            .unwrap();
        client1.write_all(part).await.unwrap();
        client1.write_all(b"\r\n").await.unwrap();
    }
    client1.write_all(b"0\r\n\r\n").await.unwrap();

    let mut raw_resp1 = Vec::new();
    client1.read_to_end(&mut raw_resp1).await.unwrap();
    let split1 = raw_resp1.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let resp_head1 = parse_head(&raw_resp1[..split1]).unwrap();
    assert!(header_value(&resp_head1.headers, "transfer-encoding").is_none());
    assert!(header_value(&resp_head1.headers, "content-encoding").is_none());
    let resp_json1: serde_json::Value = serde_json::from_slice(&raw_resp1[split1..]).unwrap();
    assert_eq!(resp_json1["status"], "published");
    assert_eq!(resp_json1["ok"], true);
    assert_eq!(
        content_length(&resp_head1.headers),
        Some(raw_resp1[split1..].len())
    );

    let (seen_headers1, seen_body1) = seen_reqs.lock().unwrap()[0].clone();
    assert!(header_value(&seen_headers1, "transfer-encoding").is_none());
    assert_eq!(content_length(&seen_headers1), Some(seen_body1.len()));
    let seen_json1: serde_json::Value = serde_json::from_slice(&seen_body1).unwrap();
    assert_eq!(seen_json1["variables"]["sku"], "new-sku");
    assert_eq!(seen_json1["variables"]["qty"], 99);

    let mut client2 = TcpStream::connect(proxy_addr).await.unwrap();
    client2
        .write_all(
            format!(
                "POST http://{origin_addr}/big HTTP/1.1\r\nHost: {origin_addr}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let req_chunk = vec![b'x'; 64 * 1024];
    let req_hdr = format!("{:x}\r\n", req_chunk.len());
    for _ in 0..17 {
        client2.write_all(req_hdr.as_bytes()).await.unwrap();
        client2.write_all(&req_chunk).await.unwrap();
        client2.write_all(b"\r\n").await.unwrap();
    }
    client2.write_all(b"0\r\n\r\n").await.unwrap();

    let mut raw_resp2 = Vec::new();
    client2.read_to_end(&mut raw_resp2).await.unwrap();
    assert!(raw_resp2.len() > 17 * 64 * 1024);

    let (_, seen_body2) = seen_reqs.lock().unwrap()[1].clone();
    assert_eq!(seen_body2.len(), 17 * 64 * 1024);

    let big_flow = hub.with_session(|s| s.get(2).cloned()).unwrap();
    assert!(
        big_flow.comment.contains("[rule skipped: body > 1MB]"),
        "expected >1MB skip note, got: {}",
        big_flow.comment
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pool_evicts_single_entry_at_cap_and_capped_collect_enforces_limit() {
    let dir = std::env::temp_dir().join(format!("zniff-proxy-p0-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accept_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while held.len() <= HTTP1_POOL_CAP {
            let Ok((s, _)) = listener.accept().await else {
                break;
            };
            held.push(s);
        }
        held
    });

    for idx in 0..HTTP1_POOL_CAP {
        let s = TcpStream::connect(addr).await.unwrap();
        hub.park_idle((format!("h{idx}.pool.test"), 80), s).await;
    }
    assert_eq!(hub.pool.lock().await.len(), HTTP1_POOL_CAP);

    let extra = TcpStream::connect(addr).await.unwrap();
    hub.park_idle(("overflow.pool.test".into(), 80), extra)
        .await;
    let pool_guard = hub.pool.lock().await;
    assert_eq!(
        pool_guard.len(),
        HTTP1_POOL_CAP,
        "pool must evict one entry instead of clearing all entries"
    );
    assert!(pool_guard.contains_key(&("overflow.pool.test".into(), 80)));
    drop(pool_guard);
    accept_task.abort();

    let small = collect_frames_capped(Full::new(Bytes::from(vec![b'a'; 64])), 64)
        .await
        .unwrap();
    assert_eq!(small.len(), 64);
    assert!(
        collect_frames_capped(Full::new(Bytes::from(vec![b'a'; 65])), 64)
            .await
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_connection_refused_marks_flow_failed() {
    let dir = std::env::temp_dir().join(format!("zniff-plain-refused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = Arc::clone(&hub);
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{closed_addr}/health HTTP/1.1\r\nHost: {closed_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(3), client.read_to_end(&mut resp)).await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let done = hub.with_session(|s| {
            s.get(1)
                .is_some_and(|f| f.error.is_some() && f.finished_at.is_some())
        });
        if done || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let flow = hub
        .with_session(|s| s.get(1).cloned())
        .expect("flow recorded");
    assert_eq!(flow.status, None);
    assert!(flow.finished_at.is_some());
    let err = flow.error.as_deref().unwrap_or("");
    assert!(err.contains("连接源站"), "unexpected error: {err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn response_header_timeout_enforces_configured_limit_and_allows_unlimited() {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut sock, _)) = origin.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let _ = read_header_block(&mut sock).await;
                tokio::time::sleep(Duration::from_millis(1300)).await;
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nslow-ok",
                    )
                    .await;
            });
        }
    });

    let dir =
        std::env::temp_dir().join(format!("zniff-resp-header-timeout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // 1. With response_header_secs = 1, a 1.3s stalled upstream times out.
    hub.set_timeouts(crate::config::ProxyTimeouts {
        response_header_secs: 1,
        ..Default::default()
    });
    let req = format!(
        "GET http://{origin_addr}/slow-fail HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let _ = send_proxy_http_raw(proxy_addr, req.as_bytes()).await;
    let first = wait_first_finished_flow(&hub).await;
    assert!(
        first.error.is_some(),
        "expected timeout error when response_header_secs=1, got {first:?}"
    );

    // 2. With response_header_secs = 0 (unlimited), the same 1.3s upstream succeeds.
    hub.set_timeouts(crate::config::ProxyTimeouts {
        response_header_secs: 0,
        ..Default::default()
    });
    let req2 = format!(
        "GET http://{origin_addr}/slow-ok HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let raw = send_proxy_http_raw(proxy_addr, req2.as_bytes()).await;
    assert!(raw.contains("slow-ok"), "{raw}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn http1_chunked_response_captures_and_forwards_multiple_trailers() {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            tokio::spawn(async move {
                let _ = read_header_block(&mut sock).await;
                let reply = b"HTTP/1.1 200 OK\r\n\
Content-Type: text/plain\r\n\
Transfer-Encoding: chunked\r\n\
Trailer: X-Checksum, X-Next-Token\r\n\
Connection: close\r\n\r\n\
5\r\nhello\r\n\
0\r\n\
X-Checksum: sha256-vicanso\r\n\
X-Next-Token: page-2\r\n\r\n";
                let _ = sock.write_all(reply).await;
            });
        }
    });

    let dir = std::env::temp_dir().join(format!("zniff-h1-trailers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // 1. Streaming chunked response without buffering rules.
    let req1 = format!(
        "GET http://{origin_addr}/stream HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let raw1 = send_proxy_http_raw(proxy_addr, req1.as_bytes()).await;
    assert!(raw1.contains("X-Checksum: sha256-vicanso"), "{raw1}");
    assert!(raw1.contains("X-Next-Token: page-2"), "{raw1}");

    // 2. Buffered chunked response via rewrite rule still preserves both trailers.
    hub.set_rules("replace 127.0.0.1/buffered res hello -> world");
    let req2 = format!(
        "GET http://{origin_addr}/buffered HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let raw2 = send_proxy_http_raw(proxy_addr, req2.as_bytes()).await;
    assert!(raw2.contains("world"), "{raw2}");
    assert!(raw2.contains("X-Checksum: sha256-vicanso"), "{raw2}");
    assert!(raw2.contains("X-Next-Token: page-2"), "{raw2}");

    let flows = hub.with_session(|s| s.flows());
    assert_eq!(flows.len(), 2);
    for flow in flows {
        assert_eq!(
            flow.response_trailers(),
            &[
                ("X-Checksum".to_string(), "sha256-vicanso".to_string()),
                ("X-Next-Token".to_string(), "page-2".to_string()),
            ]
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn configurable_body_cap_truncates_at_1mb_default_and_rewrites_2mb_at_4mb() {
    let dir = std::env::temp_dir().join(format!("zniff-body-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());

    // MobileExtension limit must stay strictly pinned at 1 MB even if set_max_body_mb(4) is called.
    let mobile_hub = Hub::with_limits_and_sink(
        Arc::clone(&ca),
        ProxyLimits::mobile_extension(),
        Arc::new(crate::proxy::SessionFlowSink::new(
            Arc::new(Mutex::new(crate::session::Session::default())),
            crate::session::BODY_CAP,
        )),
    )
    .unwrap();
    assert_eq!(mobile_hub.set_max_body_mb(4), 1);
    assert_eq!(mobile_hub.limits().body_cap, crate::session::BODY_CAP);

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen_reqs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_reqs_bg = Arc::clone(&seen_reqs);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let seen_reqs_bg = Arc::clone(&seen_reqs_bg);
            tokio::spawn(async move {
                let raw = read_h1_message(&mut sock).await;
                let text = String::from_utf8_lossy(&raw).into_owned();
                let body_start = text.find("\r\n\r\n").map_or(text.len(), |p| p + 4);
                let resp_json = &text[body_start..];
                seen_reqs_bg.lock().unwrap().push(resp_json.to_string());
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_json.len(),
                    resp_json
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });

    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules(&format!(
        "resolve api.vicanso.dev {origin_addr}\n\
         json api.vicanso.dev/big req set /req_tag \"v2\"\n\
         json api.vicanso.dev/big res set /status \"rewritten\""
    ));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let payload = format!(
        r#"{{"status":"orig","blob":"{}"}}"#,
        "v".repeat(2 * 1024 * 1024 + 4096)
    );
    let req = format!(
        "POST http://api.vicanso.dev/big HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );

    // 1. Default 1 MB: forwarding succeeds, record is truncated at 1 MB, and JSON rewrite skips.
    let raw1 = send_proxy_http_raw(proxy_addr, req.as_bytes()).await;
    let body1 = &raw1[raw1.find("\r\n\r\n").unwrap() + 4..];
    assert_eq!(body1.len(), payload.len());
    assert!(body1.starts_with(r#"{"status":"orig""#));
    let f1 = hub.with_session(|s| s.hydrated(1)).unwrap();
    assert_eq!(f1.request_body.len(), crate::session::BODY_CAP);
    assert_eq!(f1.response_body.len(), crate::session::BODY_CAP);
    assert!(f1.request_truncated && f1.response_truncated);
    assert!(
        f1.comment.contains("[rule skipped: body > 1MB]"),
        "{}",
        f1.comment
    );

    // 2. Increase cap to 4 MB: full >2 MB payload is captured AND JSON-rewritten.
    assert_eq!(hub.set_max_body_mb(4), 4);
    assert_eq!(hub.body_cap(), 4 * 1024 * 1024);
    assert_eq!(hub.request_buffer_cap(), 4 * 1024 * 1024);
    let raw2 = send_proxy_http_raw(proxy_addr, req.as_bytes()).await;
    let body2 = &raw2[raw2.find("\r\n\r\n").unwrap() + 4..];
    assert!(body2.len() > 2 * 1024 * 1024);
    assert!(body2.contains(r#""status":"rewritten""#), "{:.120}", body2);
    assert!(body2.contains(r#""req_tag":"v2""#), "{:.120}", body2);
    let f2 = hub.with_session(|s| s.hydrated(2)).unwrap();
    assert!(!f2.request_truncated && !f2.response_truncated);
    assert_eq!(f2.response_body.len(), body2.len());
    assert_eq!(
        crate::i18n::localize_error(crate::i18n::Lang::En, "响应断点跳过，body 超过 4 MB"),
        "Response break skipped, body is over 4 MB"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
