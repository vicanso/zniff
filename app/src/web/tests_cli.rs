use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::super::cli::{RelayListen, cli_settings, start_relay};
use super::super::static_assets::{
    choose_web_root, choose_web_root_with_fallback, static_cache_control, static_mime,
};
use super::super::{RELAY_DEFAULT_PORT, WebPrefs, WebServer};
use super::{args, body_of, exchange, reserve_port};
use crate::ca::Ca;
use crate::proxy::new_desktop_hub;

#[test]
fn web_settings_keep_capture_closed_until_a_later_start() {
    let settings = cli_settings(&args(&["--web"]), 8877).unwrap();
    assert_eq!(settings.web_port, 8080);
    assert_eq!(settings.web_bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(settings.capture_port, 8877);
    assert_eq!(settings.capture_bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
    let docker = cli_settings(
        &args(&[
            "--web",
            "--web-bind",
            "0.0.0.0",
            "--bind",
            "0.0.0.0",
            "--port",
            "8877",
        ]),
        9,
    )
    .unwrap();
    assert_eq!(docker.web_bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert_eq!(docker.capture_bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert_eq!(docker.capture_port, 8877);
    assert!(cli_settings(&args(&["--web", "--port", "0"]), 8877).is_err());
    assert!(cli_settings(&args(&["--web", "--web-port", "0"]), 8877).is_err());
}

#[test]
fn web_relay_flags_pick_modes_and_refuse_clashing_ports() {
    let plain = cli_settings(&args(&["--web"]), 8877).unwrap();
    assert!(plain.relay.is_none());
    assert!(!plain.no_capture);
    assert_eq!(plain.web_auth, None);

    let both = cli_settings(
        &args(&["--web", "--relay", "--token", "t1", "--web-auth=op:pw"]),
        8877,
    )
    .unwrap();
    let relay = both.relay.as_ref().unwrap();
    assert_eq!(relay.port, RELAY_DEFAULT_PORT);
    assert_eq!(relay.bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert_eq!(relay.token.as_deref(), Some("t1"));
    assert_eq!(relay.view_auth, None);
    assert_eq!(both.web_auth.as_deref(), Some("op:pw"));
    assert!(!both.no_capture);

    let only = cli_settings(
        &args(&[
            "--web",
            "--relay",
            "--no-capture",
            "--relay-port",
            "9100",
            "--relay-bind=127.0.0.1",
            "--view-auth",
            "v:pw",
        ]),
        8877,
    )
    .unwrap();
    assert!(only.no_capture);
    let relay = only.relay.as_ref().unwrap();
    assert_eq!(
        relay.addr(),
        "127.0.0.1:9100".parse::<SocketAddr>().unwrap()
    );
    assert_eq!(relay.view_auth.as_deref(), Some("v:pw"));

    let refused_flags = [
        &["--web", "--no-capture"][..],
        &["--web", "--relay-port", "9100"][..],
        &["--web", "--view-auth", "v:pw"][..],
        &["--web", "--web-port", "8877"][..],
        &["--web", "--relay", "--relay-port", "8080"][..],
        &["--web", "--relay", "--relay-port", "8877"][..],
        &["--web", "--relay", "--relay-port", "0"][..],
        &["--web", "--web-auth"][..],
    ];
    for flags in refused_flags {
        assert!(cli_settings(&args(flags), 8877).is_err(), "{flags:?}");
    }
}

#[test]
fn web_relay_listener_needs_a_token_and_honours_view_auth() {
    let mut loaded = crate::config::Config::default();
    let listen = |token: Option<&str>, view: Option<&str>| RelayListen {
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        token: token.map(str::to_string),
        view_auth: view.map(str::to_string),
        prefix: None,
    };
    assert_eq!(start_relay(&listen(None, None), &loaded).err(), Some(2));
    assert_eq!(
        start_relay(&listen(Some("a b"), None), &loaded).err(),
        Some(2)
    );
    assert_eq!(
        start_relay(&listen(Some("t"), Some("nocolon")), &loaded).err(),
        Some(2)
    );
    loaded.relay_token = "from-config".into();
    assert!(start_relay(&listen(None, Some("v:pw")), &loaded).is_ok());
}

#[tokio::test]
async fn web_relay_mode_serves_shares_behind_view_auth() {
    let loaded = crate::config::Config::default();
    let relay = start_relay(
        &RelayListen {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            token: Some("up".into()),
            view_auth: Some("v:pw".into()),
            prefix: None,
        },
        &loaded,
    )
    .unwrap();
    let addr = relay.addr();
    let id = "0000000a-1111-4111-8111-111111111111";
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 600;
    let document = format!(
        r#"{{"expires":{expires},"filter":"","omitted":0,"rev":1,"incremental":false,"ids":[1],"flows":[{{"id":1,"host":"web-relay.example","request_body_spilled":false,"response_body_spilled":false}}]}}"#
    );
    let (status, _) = exchange(
        addr,
        &format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer up\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        ),
    )
    .await;
    assert_eq!(status, 204);
    let (status, open) = exchange(
        addr,
        &format!("GET /s/{id}/flows.json HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 401);
    assert!(open.contains("WWW-Authenticate: Basic"), "{open}");
    let basic = crate::session::base64_encode(b"v:pw");
    let (status, body) = exchange(
        addr,
        &format!(
            "GET /s/{id}/flows.json HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {basic}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains("web-relay.example"), "{body}");
}

#[tokio::test]
async fn console_auth_and_no_capture_guard_the_web_port() {
    let dir = std::env::temp_dir().join(format!("zniff-web-console-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let prefs = WebPrefs {
        web_auth: "op:s3cr3t".into(),
        no_capture: true,
        ..WebPrefs::default()
    };
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
        None,
        prefs,
    )
    .unwrap();
    let web = server.addr();
    let (status, reply) = exchange(
        web,
        "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(body_of(&reply), "ok");
    let (status, reply) = exchange(
        web,
        "HEAD /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{reply}");
    assert!(body_of(&reply).is_empty(), "{reply}");
    let good = format!("Basic {}", crate::session::base64_encode(b"op:s3cr3t"));
    let wrong = format!("Basic {}", crate::session::base64_encode(b"op:nope"));
    for path in ["/", "/api/state", "/api/flows", "/index.wasm"] {
        for auth in ["", wrong.as_str(), "Bearer op:s3cr3t"] {
            let header = if auth.is_empty() {
                String::new()
            } else {
                format!("Authorization: {auth}\r\n")
            };
            let started = std::time::Instant::now();
            let (status, reply) = exchange(
                web,
                &format!("GET {path} HTTP/1.1\r\nHost: x\r\n{header}Connection: close\r\n\r\n"),
            )
            .await;
            assert_eq!(status, 401, "{path} {auth:?}");
            assert!(
                reply.contains("WWW-Authenticate: Basic realm=\"zniff web\""),
                "{reply}"
            );
            assert!(started.elapsed() >= Duration::from_millis(250));
        }
    }
    let body = r#"{"on":true}"#;
    let unauth = format!(
        "POST /api/capture HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    assert_eq!(exchange(web, &unauth).await.0, 401);

    let (status, page) = exchange(
        web,
        &format!("GET / HTTP/1.1\r\nHost: x\r\nAuthorization: {good}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200, "{page}");
    let start = format!(
        "POST /api/capture HTTP/1.1\r\nHost: x\r\nAuthorization: {good}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (status, reply) = exchange(web, &start).await;
    assert_eq!(status, 403, "{reply}");
    assert!(body_of(&reply).contains("--no-capture"), "{reply}");
    assert!(body_of(&reply).contains("\"capturing\":false"), "{reply}");
    assert!(
        std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, capture_port)).is_err(),
        "capture port must stay closed"
    );
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn choose_web_root_uses_env_then_repo_then_app_dir() {
    let root = std::env::temp_dir().join(format!("zniff-web-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let env_dir = root.join("env");
    let repo = root.join("repo");
    let app = root.join("appdir");
    let sys_dir = root.join("sys");
    let empty = root.join("empty");
    std::fs::create_dir_all(&env_dir).unwrap();
    std::fs::create_dir_all(repo.join("app/.nsh/web")).unwrap();
    std::fs::create_dir_all(app.join(".nsh/web")).unwrap();
    std::fs::create_dir_all(&sys_dir).unwrap();
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(env_dir.join("index.html"), b"e").unwrap();
    std::fs::write(repo.join("app/.nsh/web/index.html"), b"r").unwrap();
    std::fs::write(app.join(".nsh/web/index.html"), b"a").unwrap();
    std::fs::write(sys_dir.join("index.html"), b"s").unwrap();
    assert_eq!(
        choose_web_root(Some(&env_dir), Some(&repo)).unwrap(),
        env_dir
    );
    assert_eq!(
        choose_web_root(Some(&empty), Some(&repo)).unwrap(),
        repo.join("app/.nsh/web")
    );
    assert_eq!(
        choose_web_root(None, Some(&app)).unwrap(),
        app.join(".nsh/web")
    );
    assert!(choose_web_root(None, Some(&root)).is_none());
    assert_eq!(
        choose_web_root_with_fallback(None, Some(&empty), Some(&sys_dir)).unwrap(),
        sys_dir
    );
    assert_eq!(
        choose_web_root_with_fallback(Some(&empty), Some(&repo), Some(&sys_dir)).unwrap(),
        repo.join("app/.nsh/web")
    );
    assert_eq!(
        choose_web_root_with_fallback(Some(&env_dir), Some(&repo), Some(&sys_dir)).unwrap(),
        env_dir
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn packaged_root_replaces_the_small_console() {
    let dir = std::env::temp_dir().join(format!("zniff-web-shared-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), b"<!doctype html>shared-ui").unwrap();
    std::fs::write(dir.join("app.wasm"), b"raw-wasm").unwrap();
    std::fs::write(dir.join("app.wasm.br"), b"br-wasm").unwrap();
    std::fs::write(dir.join("app.wasm.gz"), b"gz-wasm").unwrap();
    let ca_dir = dir.join("ca");
    std::fs::create_dir_all(&ca_dir).unwrap();
    let ca = Arc::new(Ca::open(&ca_dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let server = WebServer::start_with(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        Some(dir.clone()),
    )
    .unwrap();
    let (status, page) = exchange(
        server.addr(),
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(page.contains("shared-ui"), "{page}");
    assert!(!page.contains("开始"), "{page}");

    let (status, br_reply) = exchange(
        server.addr(),
        "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: gzip, br\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        br_reply.contains("Content-Type: application/wasm\r\n"),
        "{br_reply}"
    );
    assert!(br_reply.contains("Content-Encoding: br\r\n"), "{br_reply}");
    assert!(br_reply.contains("Vary: Accept-Encoding\r\n"), "{br_reply}");
    assert_eq!(body_of(&br_reply), "br-wasm");

    let (status, gz_reply) = exchange(
        server.addr(),
        "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: gzip, br;q=0\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        gz_reply.contains("Content-Type: application/wasm\r\n"),
        "{gz_reply}"
    );
    assert!(
        gz_reply.contains("Content-Encoding: gzip\r\n"),
        "{gz_reply}"
    );
    assert!(gz_reply.contains("Vary: Accept-Encoding\r\n"), "{gz_reply}");
    assert_eq!(body_of(&gz_reply), "gz-wasm");

    let (status, raw_reply) = exchange(
        server.addr(),
        "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        raw_reply.contains("Content-Type: application/wasm\r\n"),
        "{raw_reply}"
    );
    assert!(!raw_reply.contains("Content-Encoding:"), "{raw_reply}");
    assert!(
        raw_reply.contains("Vary: Accept-Encoding\r\n"),
        "{raw_reply}"
    );
    assert_eq!(body_of(&raw_reply), "raw-wasm");

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_settings_parses_web_and_relay_prefixes() {
    let parsed = cli_settings(
        &[
            "--web".into(),
            "--web-prefix".into(),
            "zniff/".into(),
            "--relay".into(),
            "--token".into(),
            "t".into(),
            "--relay-prefix=/ops/relay/".into(),
        ],
        8877,
    )
    .unwrap();
    assert_eq!(parsed.web_prefix.as_deref(), Some("/zniff"));
    assert_eq!(
        parsed.relay.as_ref().and_then(|r| r.prefix.as_deref()),
        Some("/ops/relay")
    );

    assert!(
        cli_settings(
            &["--web".into(), "--web-prefix".into(), "/api".into()],
            8877
        )
        .is_err()
    );
    assert!(
        cli_settings(
            &["--web".into(), "--relay-prefix".into(), "/r".into()],
            8877
        )
        .is_err()
    );
}

#[tokio::test]
async fn web_prefix_routes_redirect_assets_api_and_health() {
    let dir = std::env::temp_dir().join(format!("zniff-web-prefix-{}", std::process::id()));
    let web_root = dir.join("www");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&web_root).unwrap();
    std::fs::write(web_root.join("index.html"), b"<html>zniff-wasm</html>").unwrap();
    std::fs::write(web_root.join("nsh.test.wasm"), b"wasmbytes").unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let prefs = WebPrefs {
        web_auth: "ops:secret".into(),
        web_prefix: "/zniff".into(),
        ..WebPrefs::default()
    };
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
        Some(web_root),
        prefs,
    )
    .unwrap();
    let web = server.addr();

    for path in ["/health", "/zniff/health"] {
        let (status, resp) = exchange(
            web,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200, "{path}: {resp}");
        assert_eq!(body_of(&resp), "ok", "{path}");
    }

    let (status, redir) = exchange(
        web,
        "GET /zniff HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 302, "{redir}");
    assert!(redir.contains("Location: /zniff/\r\n"), "{redir}");

    let (status, redir_q) = exchange(
        web,
        "GET /zniff?x=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 302, "{redir_q}");
    assert!(redir_q.contains("Location: /zniff/?x=1\r\n"), "{redir_q}");

    let (status, unauth) = exchange(
        web,
        "GET /zniff/ HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 401, "{unauth}");

    let auth = crate::session::base64_encode(b"ops:secret");
    let (status, index_resp) = exchange(
        web,
        &format!(
            "GET /zniff/ HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body_of(&index_resp), "<html>zniff-wasm</html>");

    let (status, wasm_resp) = exchange(
        web,
        &format!(
            "GET /zniff/nsh.test.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        wasm_resp.contains("Content-Type: application/wasm"),
        "{wasm_resp}"
    );
    assert_eq!(body_of(&wasm_resp), "wasmbytes");

    let (status, state_resp) = exchange(
        web,
        &format!(
            "GET /zniff/api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(body_of(&state_resp)).unwrap();
    assert_eq!(state["capturing"], false);

    for outside in ["/", "/api/state", "/zniff-other/"] {
        let (status, resp) = exchange(
            web,
            &format!(
                "GET {outside} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 404, "{outside}: {resp}");
    }

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_supports_keep_alive_and_immutable_static_cache_headers() {
    let dir = std::env::temp_dir().join(format!("zniff-web-p0-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let web_root = dir.join("web");
    let chunk_dir = web_root.join("browser.bddb1349e4");
    std::fs::create_dir_all(&chunk_dir).unwrap();
    std::fs::write(web_root.join("index.html"), "<html>ok</html>").unwrap();
    std::fs::write(web_root.join("nsh.a5967f7600.wasm"), b"\x00asm").unwrap();
    std::fs::write(chunk_dir.join("chunk.js"), b"export const x = 1;").unwrap();

    let ca_dir = dir.join("ca");
    std::fs::create_dir_all(&ca_dir).unwrap();
    let ca = Arc::new(Ca::open(&ca_dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let server = WebServer::start_with(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        Some(web_root),
    )
    .unwrap();
    let addr = server.addr();

    let mut sock = TcpStream::connect(addr).await.unwrap();
    sock.write_all(
        b"GET /nsh.a5967f7600.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n\
          GET /browser.bddb1349e4/chunk.js HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n\
          GET /index.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await
    .unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), sock.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&raw);
    let responses: Vec<&str> = text.split("HTTP/1.1 ").skip(1).collect();
    assert_eq!(responses.len(), 3, "expected 3 keep-alive replies: {text}");
    assert!(
        responses[0].contains("Connection: keep-alive\r\n")
            && responses[0].contains("Cache-Control: public, max-age=31536000, immutable\r\n"),
        "wasm reply: {}",
        responses[0]
    );
    assert!(
        responses[1].contains("Connection: keep-alive\r\n")
            && responses[1].contains("Cache-Control: public, max-age=31536000, immutable\r\n"),
        "chunk reply: {}",
        responses[1]
    );
    assert!(
        responses[2].contains("Connection: close\r\n")
            && responses[2].contains("Cache-Control: no-store\r\n"),
        "index reply: {}",
        responses[2]
    );

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn static_cache_and_mime_cover_hashed_fonts_and_icons() {
    assert_eq!(
        static_cache_control("fonts/JetBrainsMonoNL-Regular.a1b2c3d4e5.ttf"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        static_cache_control("fonts/JetBrainsMonoNL-Regular.a1b2c3d4e5.ttf.br"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        static_cache_control("icons/192.a1b2c3d4e5.png"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(static_cache_control("manifest.webmanifest"), "no-store");
    assert_eq!(static_cache_control("index.html"), "no-store");

    assert_eq!(
        static_mime(Path::new("fonts/JetBrainsMonoNL-Regular.a1b2c3d4e5.ttf")),
        "font/ttf"
    );
    assert_eq!(static_mime(Path::new("font.woff2")), "font/woff2");
    assert_eq!(static_mime(Path::new("favicon.ico")), "image/x-icon");
    assert_eq!(
        static_mime(Path::new("icons/192.a1b2c3d4e5.png")),
        "image/png"
    );
}

#[cfg(unix)]
#[test]
fn postprocess_web_injects_boot_progress_and_is_idempotent() {
    let dir = std::env::temp_dir().join(format!("zniff-postprocess-web-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("icons")).unwrap();
    std::fs::write(dir.join("nsh.cccccccccc.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
    std::fs::write(dir.join("icons/180.dddddddddd.png"), b"png").unwrap();
    std::fs::write(
        dir.join("nsh-page.aaaaaaaaaa.css"),
        b"html, body { margin: 0; }\n.spinner { width: 22px; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("nsh-start.bbbbbbbbbb.js"),
        concat!(
            "const app = {};\n",
            "let player;\n",
            "try {\n",
            "  const { createPlayer } = await import(url(app.runtime));\n",
            "  player = await createPlayer(null, {\n",
            "    wasm: take(app.wasm),\n",
            "  });\n",
            "} catch (err) {}\n",
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("index.html"),
        concat!(
            "<!doctype html><html><head>",
            "<meta name=\"theme-color\" content=\"#ffffff\" media=\"(prefers-color-scheme: light)\">",
            "<meta name=\"theme-color\" content=\"#000000\" media=\"(prefers-color-scheme: dark)\">",
            "<link rel=\"stylesheet\" href=\"nsh-page.aaaaaaaaaa.css\">",
            "</head><body>",
            "<div id=\"status\" role=\"status\" aria-live=\"polite\"><div class=\"spinner\" aria-label=\"Loading\"></div></div>",
            "<script type=\"application/json\" id=\"nsh-app\">{\"id\":\"dev.zniff.app\",\"wasm\":\"nsh.cccccccccc.wasm\",\"runtime\":\"./nsh.0000000000.js\"}</script>",
            "<script type=\"module\" src=\"nsh-start.bbbbbbbbbb.js\"></script>",
            "</body></html>\n",
        ),
    )
    .unwrap();

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let script = repo_root.join("scripts/postprocess-web.sh");
    let fonts = repo_root.join("app/assets/fonts");
    let run = || {
        std::process::Command::new("sh")
            .args([&script, &dir, &fonts])
            .output()
            .unwrap()
    };
    let first = run();
    assert!(
        first.status.success(),
        "first postprocess run failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let find_one = |prefix: &str, ext: &str| {
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .find(|name| name.starts_with(prefix) && name.ends_with(ext))
            .unwrap_or_else(|| panic!("missing {prefix}*{ext}"))
    };
    let wasm_name = find_one("nsh.", ".wasm");
    let css_name = find_one("nsh-page.", ".css");
    let js_name = find_one("nsh-start.", ".js");
    assert_ne!(css_name, "nsh-page.aaaaaaaaaa.css");
    assert_ne!(js_name, "nsh-start.bbbbbbbbbb.js");

    let wasm_len = std::fs::metadata(dir.join(&wasm_name)).unwrap().len();
    let html_1 = std::fs::read(dir.join("index.html")).unwrap();
    let css_1 = std::fs::read(dir.join(&css_name)).unwrap();
    let js_1 = std::fs::read(dir.join(&js_name)).unwrap();
    let html_text = std::str::from_utf8(&html_1).unwrap();
    assert!(html_text.contains(&format!("\"wasmBytes\":{wasm_len},")));
    assert!(html_text.contains("class=\"zniff-boot\""));
    assert!(html_text.contains("role=\"progressbar\""));
    assert!(html_text.contains(&css_name) && html_text.contains(&js_name));
    assert!(dir.join("index.html.gz").is_file());

    let second = run();
    assert!(
        second.status.success(),
        "second postprocess run failed: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(std::fs::read(dir.join("index.html")).unwrap(), html_1);
    assert_eq!(std::fs::read(dir.join(&css_name)).unwrap(), css_1);
    assert_eq!(std::fs::read(dir.join(&js_name)).unwrap(), js_1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_cli_accepts_ssl_keylog_flag() {
    let args = vec![
        "--web".into(),
        "--ssl-keylog".into(),
        "/tmp/zniff-web.keys".into(),
        "--port".into(),
        "9001".into(),
    ];
    let parsed = super::super::cli::cli_settings(&args, 8877).unwrap();
    assert_eq!(parsed.capture_port, 9001);

    let eq_args = vec![
        "--web".into(),
        "--ssl-keylog=/tmp/zniff-web.keys".into(),
        "--port=9002".into(),
    ];
    let eq_parsed = super::super::cli::cli_settings(&eq_args, 8877).unwrap();
    assert_eq!(eq_parsed.capture_port, 9002);
}
