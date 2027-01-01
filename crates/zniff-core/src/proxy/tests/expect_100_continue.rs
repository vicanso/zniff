use super::*;

#[tokio::test]
async fn test_read_header_block_prefixed() {
    let initial = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
    let mut empty_stream = tokio::io::empty();
    let (head, rest) = super::read_header_block_prefixed(&mut empty_stream, initial)
        .await
        .unwrap();
    assert_eq!(head, b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n");
    assert_eq!(rest, b"hello");

    // Partial in prefix, rest in stream
    let initial = b"HTTP/1.1 200 OK\r\n".to_vec();
    let stream_bytes = b"Content-Length: 0\r\n\r\n";
    let mut stream = stream_bytes.as_slice();
    let (head, rest) = super::read_header_block_prefixed(&mut stream, initial)
        .await
        .unwrap();
    assert_eq!(head, b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    assert_eq!(rest, b"");
}

async fn spawn_100_continue_upload_origin(req_body: &'static [u8]) -> std::net::SocketAddr {
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let mut total_read = 0;
        while !buf[..total_read].windows(4).any(|w| w == b"\r\n\r\n") {
            let n = sock.read(&mut buf[total_read..]).await.unwrap();
            if n == 0 {
                break;
            }
            total_read += n;
        }
        let head = String::from_utf8_lossy(&buf[..total_read]);
        assert!(
            head.to_ascii_lowercase().contains("expect: 100-continue"),
            "Origin must see Expect: 100-continue header"
        );
        let head_len = buf[..total_read]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| p + 4)
            .unwrap();
        assert_eq!(
            total_read, head_len,
            "Origin must not receive any body before sending 100 Continue"
        );

        sock.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .unwrap();

        let mut body_buf = Vec::new();
        while body_buf.len() < req_body.len() {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            body_buf.extend_from_slice(&buf[..n]);
        }
        assert_eq!(&body_buf[..req_body.len()], req_body);

        let body = b"{\"result\":\"ok\"}";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(body).await.unwrap();
        let mut drain = [0u8; 64];
        while let Ok(n) = sock.read(&mut drain).await {
            if n == 0 {
                break;
            }
        }
    });
    origin_addr
}

#[tokio::test]
async fn plain_http_expect_100_continue_records_final_response() {
    let dir = std::env::temp_dir().join(format!("zniff-100-continue-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let req_body = b"hello-upload-data-12345";
    let origin_addr = spawn_100_continue_upload_origin(req_body).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "POST http://{origin_addr}/upload HTTP/1.1\r\nHost: {origin_addr}\r\nExpect: 100-continue\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        req_body.len()
    );
    client.write_all(req.as_bytes()).await.unwrap();

    let mut interim_buf = Vec::new();
    let mut byte = [0u8; 1];
    while !interim_buf.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(3), client.read(&mut byte))
            .await
            .expect("Client timed out waiting for 100 Continue (proxy deadlock detected!)")
            .unwrap();
        assert_ne!(n, 0, "Proxy closed connection before sending 100 Continue");
        interim_buf.push(byte[0]);
        assert!(
            interim_buf.len() < 1024,
            "Interim response header too large"
        );
    }
    let interim_text = String::from_utf8_lossy(&interim_buf);
    assert!(
        interim_text.starts_with("HTTP/1.1 100"),
        "Expected 100 Continue, got: {interim_text}"
    );

    client.write_all(req_body).await.unwrap();

    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .expect("Client timed out waiting for final 200 OK")
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(
        text.contains("HTTP/1.1 200 OK"),
        "client must receive final 200 OK: {text}"
    );
    assert!(
        text.contains("{\"result\":\"ok\"}"),
        "client must receive body: {text}"
    );

    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.request_body, req_body);
    assert_eq!(flow.response_body, b"{\"result\":\"ok\"}");
    assert!(
        flow.elapsed_ms().is_some(),
        "flow must be marked finished with elapsed time"
    );
    let has_ct = flow
        .response_headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("application/json"));
    assert!(has_ct, "response headers must be recorded");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_expect_100_continue_early_rejection_413() {
    let dir = std::env::temp_dir().join(format!("zniff-100-continue-413-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let mut total_read = 0;
        while !buf[..total_read].windows(4).any(|w| w == b"\r\n\r\n") {
            let n = sock.read(&mut buf[total_read..]).await.unwrap();
            if n == 0 {
                break;
            }
            total_read += n;
        }
        let head = String::from_utf8_lossy(&buf[..total_read]);
        assert!(head.to_ascii_lowercase().contains("expect: 100-continue"));
        assert!(
            head.to_ascii_lowercase()
                .contains("content-length: 10485760")
        );

        // Origin rejects immediately with 413 Payload Too Large without sending 100 Continue
        let body = b"{\"error\":\"payload_too_large\"}";
        let resp = format!(
            "HTTP/1.1 413 Payload Too Large\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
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
    // Client declares a 10MB payload with Expect: 100-continue
    let req = format!(
        "POST http://{origin_addr}/upload HTTP/1.1\r\nHost: {origin_addr}\r\nExpect: 100-continue\r\nContent-Length: 10485760\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    // Under RFC 9110 §10.1.1, client does NOT send body bytes when awaiting 100-continue.
    // If zniff blocks waiting for 10MB body, client read_to_end will time out (deadlock!).
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(3), client.read_to_end(&mut resp))
            .await
            .expect("Client timed out waiting for 413 rejection (deadlock detected: proxy blocked waiting for body!)")
            .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(
        text.contains("HTTP/1.1 413"),
        "Client must receive 413 response: {text}"
    );
    assert!(
        text.contains("payload_too_large"),
        "Client must receive 413 body: {text}"
    );

    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.status, Some(413));
    assert!(
        flow.request_body.is_empty(),
        "No request body should be recorded since client never sent one"
    );
    assert_eq!(flow.response_body, b"{\"error\":\"payload_too_large\"}");
    assert!(
        flow.elapsed_ms().is_some(),
        "Flow must be marked finished with elapsed time"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_expect_100_continue_with_early_hints_103_then_continue() {
    let dir = std::env::temp_dir().join(format!("zniff-103-then-100-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let req_body = b"multi-interim-payload";
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let mut total_read = 0;
        while !buf[..total_read].windows(4).any(|w| w == b"\r\n\r\n") {
            let n = sock.read(&mut buf[total_read..]).await.unwrap();
            if n == 0 {
                break;
            }
            total_read += n;
        }
        // 1. Origin sends 103 Early Hints
        sock.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: </app.js>; rel=preload\r\n\r\n")
            .await
            .unwrap();
        // 2. Origin sends 100 Continue
        sock.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .unwrap();
        // 3. Origin reads body
        let mut body_buf = Vec::new();
        while body_buf.len() < req_body.len() {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            body_buf.extend_from_slice(&buf[..n]);
        }
        assert_eq!(&body_buf[..req_body.len()], req_body);
        // 4. Origin sends 200 OK
        let body = b"{\"done\":true}";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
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
        "POST http://{origin_addr}/multi HTTP/1.1\r\nHost: {origin_addr}\r\nExpect: 100-continue\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        req_body.len()
    );
    client.write_all(req.as_bytes()).await.unwrap();

    // Client reads 103 Early Hints first
    let mut byte = [0u8; 1];
    let mut interim_103 = Vec::new();
    while !interim_103.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(3), client.read(&mut byte))
            .await
            .expect("Client timed out waiting for 103 Early Hints")
            .unwrap();
        assert_ne!(
            n, 0,
            "Proxy closed connection before sending 103 Early Hints"
        );
        interim_103.push(byte[0]);
    }
    let text_103 = String::from_utf8_lossy(&interim_103);
    assert!(
        text_103.starts_with("HTTP/1.1 103 Early Hints"),
        "{text_103}"
    );

    // Client reads 100 Continue second
    let mut interim_100 = Vec::new();
    while !interim_100.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(3), client.read(&mut byte))
            .await
            .expect("Client timed out waiting for 100 Continue")
            .unwrap();
        assert_ne!(n, 0, "Proxy closed connection before sending 100 Continue");
        interim_100.push(byte[0]);
    }
    let text_100 = String::from_utf8_lossy(&interim_100);
    assert!(text_100.starts_with("HTTP/1.1 100 Continue"), "{text_100}");

    // Now client writes body
    client.write_all(req_body).await.unwrap();

    // Client reads final 200 OK
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .expect("Client timed out waiting for 200 OK")
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("HTTP/1.1 200 OK"), "{text}");
    assert!(text.contains("{\"done\":true}"), "{text}");

    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.request_body, req_body);
    assert_eq!(flow.response_body, b"{\"done\":true}");
    assert!(flow.elapsed_ms().is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_adversarial_100_continue_client_waits_for_continue() {
    let dir = std::env::temp_dir().join(format!("zniff-100-continue-adv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let mut total_read = 0;
        while !buf[..total_read].windows(4).any(|w| w == b"\r\n\r\n") {
            let n = sock.read(&mut buf[total_read..]).await.unwrap();
            if n == 0 {
                break;
            }
            total_read += n;
        }
        sock.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .unwrap();
        let mut body = [0u8; 5];
        sock.read_exact(&mut body).await.unwrap();
        assert_eq!(&body, b"hello");
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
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
        "POST http://{origin_addr}/adv HTTP/1.1\r\nHost: {origin_addr}\r\nExpect: 100-continue\r\nContent-Length: 5\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut interim_buf = [0u8; 1024];
    let res = timeout(Duration::from_millis(2000), client.read(&mut interim_buf)).await;
    assert!(
        res.is_ok(),
        "DEADLOCK: Client timed out waiting for 100 Continue!"
    );
    let n = res.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&interim_buf[..n]).contains("100 Continue"));
    client.write_all(b"hello").await.unwrap();
    let mut final_resp = Vec::new();
    client.read_to_end(&mut final_resp).await.unwrap();
    assert!(String::from_utf8_lossy(&final_resp).contains("200 OK"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_early_hints_103_records_final_response() {
    let dir = std::env::temp_dir().join(format!("zniff-103-hints-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sock.read(&mut buf).await.unwrap();
        // Origin sends 103 Early Hints
        sock.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: </style.css>; rel=preload\r\n\r\n")
            .await
            .unwrap();
        // Origin sends final 200 OK response
        let body = b"main page content";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n",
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
        "GET http://{origin_addr}/page HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(
        text.contains("103 Early Hints"),
        "client must receive 103 Early Hints"
    );
    assert!(text.contains("200 OK"), "client must receive 200 OK");
    assert!(
        text.contains("main page content"),
        "client must receive body"
    );

    let flow = hub.with_session(|session| session.get(1).cloned());
    let flow = flow.expect("flow");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.response_body, b"main page content");
    assert!(flow.elapsed_ms().is_some(), "flow must be marked finished");

    let _ = std::fs::remove_dir_all(&dir);
}
