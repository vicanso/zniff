use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::super::cli::{cli_settings, resolve_view_auth};
use super::super::server::Relay;
use super::super::{MAX_TTL, ShareRoute, ShareRouteError, normalize_base, share_route};
use super::{flows_json, future_expires, raw_exchange, sample_id};

#[test]
fn normalize_base_and_prefix_flags() {
    assert!(normalize_base("https://relay.example").is_some_and(|base| {
        base.tls && base.port == 443 && base.origin == "https://relay.example:443"
    }));
    let base = normalize_base("HTTP://10.1.2.3:9090/").unwrap();
    assert!(!base.tls);
    assert_eq!(base.origin, "http://10.1.2.3:9090");
    assert_eq!(
        normalize_base("http://[::1]:9").unwrap().share_url("abc"),
        "http://[::1]:9/s/abc"
    );
    let prefixed = normalize_base("https://relay.example/zniff-relay/").unwrap();
    assert_eq!(prefixed.origin, "https://relay.example:443");
    assert_eq!(prefixed.prefix, "/zniff-relay");
    assert_eq!(
        prefixed.share_url("abc"),
        "https://relay.example:443/zniff-relay/s/abc"
    );
    assert!(normalize_base("10.1.2.3:9").is_none());
    assert!(normalize_base("http://10.1.2.3:9/s/x").is_none());
    assert!(normalize_base("http://10.1.2.3:9/s").is_none());
    assert!(normalize_base("http://10.1.2.3:9/health").is_none());
    assert!(normalize_base("http://user:secret@10.1.2.3:9").is_none());

    let with_prefix = cli_settings(
        &[
            "--relay".into(),
            "--token".into(),
            "tok".into(),
            "--prefix".into(),
            "zniff-relay/".into(),
        ],
        8877,
        "",
    )
    .unwrap();
    assert_eq!(with_prefix.prefix.as_deref(), Some("/zniff-relay"));
    let with_relay_prefix = cli_settings(
        &[
            "--relay".into(),
            "--token".into(),
            "tok".into(),
            "--relay-prefix=/ops/relay".into(),
        ],
        8877,
        "",
    )
    .unwrap();
    assert_eq!(with_relay_prefix.prefix.as_deref(), Some("/ops/relay"));
    assert!(
        cli_settings(
            &[
                "--relay".into(),
                "--token".into(),
                "tok".into(),
                "--prefix".into(),
                "/s".into(),
            ],
            8877,
            "",
        )
        .is_err()
    );
}

#[test]
fn share_route_cli_defaults_and_ttl() {
    assert!(matches!(
        share_route("", "", "http://127.0.0.1:1", true),
        Ok(ShareRoute::Local {
            local_only: true,
            ..
        })
    ));
    assert_eq!(
        share_route("http://10.0.0.1:9", "", "http://127.0.0.1:1", false).unwrap_err(),
        ShareRouteError::EmptyToken
    );
    assert_eq!(
        share_route("not a url", "secret", "http://127.0.0.1:1", false).unwrap_err(),
        ShareRouteError::BadUrl
    );
    match share_route("http://10.0.0.1:9", "secret", "http://127.0.0.1:1", true).unwrap() {
        ShareRoute::Relay(base) => assert_eq!(base.share_url("id"), "http://10.0.0.1:9/s/id"),
        ShareRoute::Local { .. } => panic!("relay"),
    }

    let missing = cli_settings(&["--relay".into()], 8877, "").unwrap_err();
    assert!(missing.contains("--token"));
    let spaced = cli_settings(&["--relay".into()], 8877, "has space").unwrap_err();
    assert!(spaced.contains("--token"));
    let settings = cli_settings(
        &[
            "--relay".into(),
            "--token".into(),
            "s3cret".into(),
            "--bind".into(),
            "127.0.0.1".into(),
            "--port".into(),
            "9".into(),
        ],
        8877,
        "ignored",
    )
    .unwrap();
    assert_eq!(settings.port, 9);
    assert!(settings.bind.is_loopback());
    assert_eq!(settings.token, "s3cret");
    assert_eq!(settings.addr(), "127.0.0.1:9".parse().unwrap());
    let from_config = cli_settings(&["--relay".into()], 8878, "from-config").unwrap();
    assert_eq!(from_config.port, 8878);
    assert_eq!(from_config.token, "from-config");
    assert!(from_config.bind.is_unspecified());
    assert!(cli_settings(&["--relay".into(), "--port".into(), "0".into()], 1, "t").is_err());

    let now = SystemTime::now();
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert!(super::super::server::slot_deadline(0, now).is_none());
    assert!(super::super::server::slot_deadline(now_secs.saturating_sub(5), now).is_none());
    let capped = super::super::server::slot_deadline(now_secs + 10 * 365 * 24 * 3600, now).unwrap();
    let left = capped.duration_since(now).unwrap();
    assert!(left <= MAX_TTL);
    assert!(left + Duration::from_secs(2) >= MAX_TTL);
}

#[test]
fn spilled_ids_follow_the_flags() {
    let json = r#"{"flows":[
        {"id":3,"request_body_spilled":true,"response_body_spilled":false},
        {"id":4,"request_body_spilled":false,"response_body_spilled":true},
        {"id":5,"request_body_spilled":false,"response_body_spilled":false}
    ]}"#;
    assert_eq!(crate::proxy::spilled_flow_ids(json), vec![3, 4]);
}

#[test]
fn view_auth_flag_env_and_config_resolve_in_order() {
    let settings = cli_settings(
        &["--relay".into(), "--view-auth".into(), "ann:pw".into()],
        8877,
        "t",
    )
    .unwrap();
    assert_eq!(settings.view_auth.as_deref(), Some("ann:pw"));
    let inline = cli_settings(&["--relay".into(), "--view-auth=bo:pw".into()], 8877, "t").unwrap();
    assert_eq!(inline.view_auth.as_deref(), Some("bo:pw"));
    assert!(cli_settings(&["--relay".into(), "--view-auth".into()], 8877, "t").is_err());
    assert_eq!(
        cli_settings(&["--relay".into()], 8877, "t")
            .unwrap()
            .view_auth,
        None
    );

    assert_eq!(
        resolve_view_auth(Some("cli:1"), Some("env:2"), "cfg:3").unwrap(),
        "cli:1"
    );
    assert_eq!(
        resolve_view_auth(None, Some(" env:2 "), "cfg:3").unwrap(),
        "env:2"
    );
    assert_eq!(
        resolve_view_auth(Some(""), Some(""), "cfg:3").unwrap(),
        "cfg:3"
    );
    assert_eq!(resolve_view_auth(None, None, "").unwrap(), "");
    assert_eq!(resolve_view_auth(None, None, "u:").unwrap(), "u:");
    assert_eq!(
        resolve_view_auth(None, None, "u:p:with colon").unwrap(),
        "u:p:with colon"
    );
    assert!(resolve_view_auth(Some("nocolon"), None, "").is_err());
    assert!(resolve_view_auth(Some(":pw"), None, "").is_err());
    assert!(resolve_view_auth(Some("u:p\nx"), None, "").is_err());
}

#[tokio::test]
async fn view_auth_guards_pages_but_not_uploads() {
    let relay =
        Relay::start_with_view_auth("127.0.0.1:0".parse().unwrap(), "up-token", "ann:s3cr3t")
            .unwrap();
    let addr = relay.addr();
    let id = sample_id(7);
    let document = flows_json("guarded.example", future_expires(600), false);
    let put = |auth: &str| {
        format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        )
    };
    let good = format!("Basic {}", crate::session::base64_encode(b"ann:s3cr3t"));
    let wrong = format!("Basic {}", crate::session::base64_encode(b"ann:nope"));

    let (status, _, body) = raw_exchange(
        addr,
        &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body, b"ok");
    let (status, _, body) = raw_exchange(
        addr,
        &format!("HEAD /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.is_empty());

    let (status, _, _) = raw_exchange(addr, &put(&good)).await;
    assert_eq!(status, 401, "viewer credential must not upload");
    let (status, _, _) = raw_exchange(addr, &put("Bearer up-token")).await;
    assert_eq!(status, 204);
    let flow_body = r#"{"id":1}"#;
    let body_put = format!(
        "PUT /s/{id}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer up-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{flow_body}",
        flow_body.len()
    );
    assert_eq!(raw_exchange(addr, &body_put).await.0, 204);

    let paths = [
        format!("/s/{id}"),
        format!("/s/{id}/flows.json"),
        format!("/s/{id}/flows/1.json"),
        format!("/s/{}", sample_id(8)),
    ];
    for path in &paths {
        for auth in ["", &wrong, "Bearer up-token"] {
            let header = if auth.is_empty() {
                String::new()
            } else {
                format!("Authorization: {auth}\r\n")
            };
            let started = std::time::Instant::now();
            let (status, head, _) = raw_exchange(
                addr,
                &format!(
                    "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{header}Connection: close\r\n\r\n"
                ),
            )
            .await;
            assert_eq!(status, 401, "{path} with {auth:?}");
            assert!(
                head.contains("WWW-Authenticate: Basic realm=\"zniff relay\""),
                "{head}"
            );
            assert!(started.elapsed() >= Duration::from_millis(250));
        }
    }

    let get = |path: &str| {
        format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {good}\r\nConnection: close\r\n\r\n"
        )
    };
    let (status, head, body) = raw_exchange(addr, &get(&paths[0])).await;
    assert_eq!(status, 200);
    assert!(!head.contains("WWW-Authenticate"), "{head}");
    assert!(String::from_utf8_lossy(&body).contains(&format!("/s/{id}/flows.json")));
    let (status, _, body) = raw_exchange(addr, &get(&paths[1])).await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("guarded.example"));
    assert_eq!(raw_exchange(addr, &get(&paths[2])).await.0, 200);
    assert_eq!(raw_exchange(addr, &get(&paths[3])).await.0, 404);

    let delete = format!(
        "DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {good}\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(raw_exchange(addr, &delete).await.0, 401);
}
