use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::{TempDirGuard, basic_auth, http_json_call, setup_hub_and_proxy};
use crate::ca::Ca;
use crate::desktop_hub::HubDesktopExt;
use crate::mobile_sync::{
    MobileSyncManager, PairExchangeResponse, PairingPayload, ca_fingerprint_colon,
    ca_fingerprint_hex,
};
use crate::relay::Relay;
use crate::web::WebServer;

#[test]
fn pairing_payload_uri_roundtrip_and_no_secret_leak() {
    let dir = TempDirGuard::new("pair-uri");
    let ca = Arc::new(Ca::open(&dir.0).unwrap());
    let sync = MobileSyncManager::new(ca.dir().to_path_buf());

    let payload = sync.begin_pairing(
        vec!["192.168.10.22".into(), "10.0.0.5".into()],
        8877,
        8080,
        &ca,
        Duration::from_secs(300),
    );
    let expected_fp = ca_fingerprint_hex(&ca);
    assert_eq!(expected_fp.len(), 64);
    assert_eq!(payload.ca_fingerprint, expected_fp);
    assert!(ca_fingerprint_colon(&ca).contains(':'));
    assert!(payload.pair_token.starts_with("znf_pair_"));

    let uri = payload.to_uri();
    assert!(uri.starts_with("zniff://pair?"));
    assert!(!uri.contains("BEGIN PRIVATE KEY"));
    assert!(!uri.contains("ca.key"));

    let parsed = PairingPayload::from_uri(&uri).expect("parse zniff://pair URI");
    assert_eq!(parsed, payload);

    let json_text = serde_json::to_string(&payload).unwrap();
    assert!(!json_text.contains("BEGIN PRIVATE KEY"));
    assert!(!json_text.contains("web_auth"));
    assert!(!json_text.contains("proxy_auth"));
    assert!(!json_text.contains("relay_token"));
}

async fn exchange_pair_token(
    proxy_addr: SocketAddr,
    pair_token: &str,
    name: &str,
    platform: &str,
) -> (u16, serde_json::Value) {
    let body = serde_json::to_vec(&json!({
        "pair_token": pair_token,
        "device_name": name,
        "platform": platform,
    }))
    .unwrap();
    http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await
}

#[tokio::test]
async fn pair_exchange_single_use_expiry_persistence_and_revocation() {
    let (dir, ca, hub, proxy_addr) = setup_hub_and_proxy("pair-ex").await;
    let sync = hub.mobile_sync();

    let (status, bad) = exchange_pair_token(proxy_addr, "znf_pair_wrong", "iPhone 16", "ios").await;
    assert_eq!(
        (status, bad["code"].as_str()),
        (401, Some("invalid")),
        "{bad}"
    );

    let expired = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_millis(1),
    );
    tokio::time::sleep(Duration::from_millis(15)).await;
    let (status, exp_res) =
        exchange_pair_token(proxy_addr, &expired.pair_token, "iPhone 16", "ios").await;
    assert_eq!(
        (status, exp_res["code"].as_str()),
        (401, Some("expired")),
        "{exp_res}"
    );

    let active = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(120),
    );
    let (status, ok_val) =
        exchange_pair_token(proxy_addr, &active.pair_token, "iPhone 16", "ios").await;
    assert_eq!(status, 200, "{ok_val}");
    let exchanged: PairExchangeResponse = serde_json::from_value(ok_val).unwrap();
    assert!(exchanged.ok && exchanged.device_token.starts_with("znf_dev_"));
    assert_eq!(exchanged.device_label, "iPhone 16 · 协同");
    assert_eq!(exchanged.ca_fingerprint, ca_fingerprint_hex(&ca));
    assert_eq!(sync.list_devices().len(), 1);
    assert!(sync.active_pairing().is_none());

    let (status, replay_val) =
        exchange_pair_token(proxy_addr, &active.pair_token, "iPhone 16", "ios").await;
    assert_eq!(
        (status, replay_val["code"].as_str()),
        (401, Some("used")),
        "{replay_val}"
    );

    let store_path = dir.0.join(if crate::config::is_dev_mode() {
        "mobile-sync.dev.json"
    } else {
        "mobile-sync.json"
    });
    assert!(
        !std::fs::read_to_string(&store_path)
            .unwrap()
            .contains(&exchanged.device_token)
    );
    let reloaded = MobileSyncManager::new(ca.dir().to_path_buf());
    assert_eq!(
        reloaded
            .authenticate_raw_token(&exchanged.device_token)
            .unwrap()
            .device_id,
        exchanged.device_id
    );

    let auth = format!("Bearer {}", exchanged.device_token);
    let hdrs = [("Authorization", auth.as_str())];
    assert_eq!(
        http_json_call(proxy_addr, "GET", "/sync/rules", &hdrs, &[])
            .await
            .0,
        200
    );
    assert!(sync.revoke_device(&exchanged.device_id));
    assert!(sync.list_devices().is_empty());
    assert_eq!(
        http_json_call(proxy_addr, "GET", "/sync/rules", &hdrs, &[])
            .await
            .0,
        401
    );
}

async fn assert_sync_auth_matrix(
    addrs: [SocketAddr; 3],
    share_id: &str,
    device_bearer: &str,
    wrong_auths: &[String],
) {
    let [web_addr, proxy_addr, relay_addr] = addrs;
    for path in ["/api/state", "/api/flows", "/api/pair"] {
        assert_eq!(
            http_json_call(
                web_addr,
                "GET",
                path,
                &[("Authorization", device_bearer)],
                &[]
            )
            .await
            .0,
            401,
            "device_token must be rejected on {path}"
        );
    }
    let relay_put_path = format!("/s/{share_id}/flows.json");
    for addr in [relay_addr, proxy_addr] {
        assert_eq!(
            http_json_call(
                addr,
                "PUT",
                &relay_put_path,
                &[("Authorization", device_bearer)],
                br#"{"flows":[]}"#,
            )
            .await
            .0,
            401
        );
    }
    for wrong_auth in wrong_auths {
        for addr in addrs {
            assert_eq!(
                http_json_call(
                    addr,
                    "GET",
                    "/sync/rules",
                    &[("Authorization", wrong_auth)],
                    &[]
                )
                .await
                .0,
                401
            );
        }
    }
    for addr in addrs {
        let (st, val) = http_json_call(
            addr,
            "GET",
            "/sync/rules",
            &[("Authorization", device_bearer)],
            &[],
        )
        .await;
        assert_eq!(st, 200, "device_token must work on {addr}: {val}");
    }
}

#[tokio::test]
async fn four_way_auth_isolation_between_web_proxy_relay_and_sync() {
    let (_dir, _ca, hub, proxy_addr) = setup_hub_and_proxy("auth-iso").await;
    hub.set_proxy_auth("proxyuser:proxypass");
    let relay_tok = "relay-only-secret";
    hub.set_relay_ingress(true, relay_tok);
    let (share_id, _) = hub.begin_share(Duration::from_secs(120), "");

    let view_auth = "viewer:viewpass";
    let relay = Relay::start_with_mobile_sync(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        relay_tok,
        view_auth,
        "",
        Arc::clone(&hub),
        hub.mobile_sync(),
    )
    .unwrap();
    let web_auth = "admin:adminpass";
    let web = WebServer::start_with_web_auth(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy_addr.port(),
        web_auth.to_string(),
    )
    .unwrap();
    let web_addr = web.addr();

    assert_eq!(
        http_json_call(web_addr, "GET", "/api/pair", &[], &[])
            .await
            .0,
        401
    );
    let web_basic = basic_auth(web_auth);
    let (status, pair_resp) = http_json_call(
        web_addr,
        "POST",
        "/api/pair",
        &[("Authorization", web_basic.as_str())],
        br#"{"ttl_secs":120}"#,
    )
    .await;
    assert_eq!(status, 200, "{pair_resp}");
    let pair_token = pair_resp["pairing"]["pair_token"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, ex_val) = exchange_pair_token(web_addr, &pair_token, "Pixel 9", "android").await;
    assert_eq!(status, 200, "{ex_val}");
    let device_bearer = format!("Bearer {}", ex_val["device_token"].as_str().unwrap());

    assert_sync_auth_matrix(
        [web_addr, proxy_addr, relay.addr()],
        &share_id,
        &device_bearer,
        &[
            web_basic,
            basic_auth("proxyuser:proxypass"),
            basic_auth(view_auth),
            format!("Bearer {relay_tok}"),
        ],
    )
    .await;
    drop(web);
    drop(relay);
}

#[tokio::test]
async fn web_hub_pairing_ops_and_state_runtime_visibility() {
    let (_dir, _ca, hub, proxy_addr) = setup_hub_and_proxy("web-hub-pair").await;
    let web = WebServer::start(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy_addr.port(),
    )
    .unwrap();
    let web_addr = web.addr();

    let (st, begin_val) = http_json_call(
        web_addr,
        "POST",
        "/api/hub",
        &[("Content-Type", "application/json")],
        br#"{"op":"begin_mobile_pairing","value":{"ttl_secs":180}}"#,
    )
    .await;
    assert_eq!(st, 200, "{begin_val}");
    let pair_token = begin_val["pairing"]["pair_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        begin_val["pair_uri"]
            .as_str()
            .unwrap()
            .starts_with("zniff://pair?")
    );
    assert_eq!(begin_val["paired_devices_count"], 0);

    let (st, ex_val) = http_json_call(
        web_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "pair_token": pair_token,
            "device_name": "Galaxy S25",
            "platform": "android",
        }))
        .unwrap()
        .as_slice(),
    )
    .await;
    assert_eq!(st, 200, "{ex_val}");
    let dev_id = ex_val["device_id"].as_str().unwrap().to_string();

    let (st, state_val) = http_json_call(web_addr, "GET", "/api/state", &[], &[]).await;
    assert_eq!(st, 200);
    assert_eq!(state_val["paired_devices_count"], 1);
    assert_eq!(
        state_val["paired_devices"][0]["device_label"],
        "Galaxy S25 · 协同"
    );

    let (st, rev_val) = http_json_call(
        web_addr,
        "POST",
        "/api/hub",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "op": "revoke_mobile_device",
            "value": { "device_id": dev_id },
        }))
        .unwrap()
        .as_slice(),
    )
    .await;
    assert_eq!(st, 200, "{rev_val}");
    assert_eq!(rev_val["paired_devices_count"], 0);
    drop(web);
}

#[tokio::test]
async fn pair_exchange_via_six_digit_pin_lockout_and_single_use() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("pair-pin").await;
    let sync = hub.mobile_sync();

    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(300),
    );
    assert_eq!(pair.pair_code.len(), 6);
    assert!(pair.pair_code.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(pair.formatted_pair_code().len(), 7);

    let bad_fmt_body = br#"{"pair_code":"12ab","device_name":"iPhone 16e","platform":"ios"}"#;
    let (st, bad_fmt) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        bad_fmt_body,
    )
    .await;
    assert_eq!(st, 400, "{bad_fmt}");
    assert_eq!(bad_fmt["code"], "bad_request");

    let wrong_pin = if pair.pair_code == "000000" {
        "999999"
    } else {
        "000000"
    };
    let wrong_payload = serde_json::to_vec(&json!({
        "pair_code": wrong_pin,
        "device_name": "iPhone 16e",
        "platform": "ios",
    }))
    .unwrap();
    for attempt in 1..=5 {
        let (st, err) = http_json_call(
            proxy_addr,
            "POST",
            "/api/pair/exchange",
            &[("Content-Type", "application/json")],
            &wrong_payload,
        )
        .await;
        assert_eq!(st, 401, "attempt {attempt}: {err}");
        assert_eq!(err["code"], "invalid");
    }
    assert!(
        sync.active_pairing().is_none(),
        "locked pairing should clear active_pairing"
    );

    let original_req = serde_json::to_vec(&json!({
        "pair_code": pair.pair_code,
        "device_name": "iPhone 16e",
        "platform": "ios",
    }))
    .unwrap();
    let (st, locked_err) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &original_req,
    )
    .await;
    assert_eq!(st, 401, "{locked_err}");
    assert_eq!(locked_err["code"], "invalid");

    let fresh = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(300),
    );
    let spaced_pin_req = serde_json::to_vec(&json!({
        "pair_code": fresh.formatted_pair_code(),
        "device_name": "iPhone 16e",
        "platform": "ios",
    }))
    .unwrap();
    let (st, ok) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &spaced_pin_req,
    )
    .await;
    assert_eq!(st, 200, "{ok}");
    assert_eq!(ok["ok"], true);
    assert!(
        ok["device_token"]
            .as_str()
            .is_some_and(|s| s.starts_with("znf_dev_"))
    );

    let (st, used_err) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &spaced_pin_req,
    )
    .await;
    assert_eq!(st, 401, "{used_err}");
    assert_eq!(used_err["code"], "used");
}
