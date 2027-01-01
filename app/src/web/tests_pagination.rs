use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::{WebPrefs, WebServer};
use super::{body_of, exchange, post, reserve_port};
use crate::ca::Ca;
use crate::proxy::{Hub, new_desktop_hub};
use crate::session;

fn seed_vicanso_flows(hub: &Hub, count: u64) -> Vec<u64> {
    let mut cdn_ids = Vec::new();
    hub.with_session(|s| {
        for i in 1..=count {
            let is_cdn = i % 4 == 0;
            let host = if is_cdn {
                "cdn.vicanso.dev"
            } else {
                "api.vicanso.dev"
            };
            let id = s.open(session::FlowDraft {
                protocol: session::Protocol::Http11,
                method: "GET".into(),
                host: host.into(),
                path: format!("/v1/item/{i}"),
                url: format!("https://{host}/v1/item/{i}"),
                request_headers: Vec::new(),
            });
            s.set_response(id, 200, Vec::new(), None);
            s.mark_finished(id);
            if is_cdn {
                cdn_ids.push(id);
            }
        }
    });
    cdn_ids
}

async fn assert_filtered_cursor_pagination(addr: SocketAddr, cdn_ids: &[u64]) {
    let cdn_total = cdn_ids.len();
    assert_eq!(cdn_total, 537);
    let (st_f1, raw_f1) = exchange(
        addr,
        "GET /api/flows?filter=host%3Acdn.vicanso.dev&limit=300 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st_f1, 200);
    let fp1: Value = serde_json::from_str(body_of(&raw_f1)).unwrap();
    let ff1 = fp1["flows"].as_array().unwrap();
    assert_eq!(ff1.len(), 300);
    assert_eq!(fp1["total_matching"], cdn_total);
    assert_eq!(fp1["has_more_older"], true);
    let f1_oldest = fp1["oldest_id"].as_u64().unwrap();
    assert_eq!(f1_oldest, cdn_ids[cdn_total - 300]);

    let (st_f2, raw_f2) = exchange(
        addr,
        &format!(
            "GET /api/flows?filter=host%3Acdn.vicanso.dev&before_id={f1_oldest}&limit=5000 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st_f2, 200);
    let fp2: Value = serde_json::from_str(body_of(&raw_f2)).unwrap();
    let ff2 = fp2["flows"].as_array().unwrap();
    assert_eq!(ff2.len(), cdn_total - 300);
    assert_eq!(fp2["has_more_older"], false);
    assert!(ff2.iter().all(|f| f["id"].as_u64().unwrap() < f1_oldest));
    assert_eq!(fp2["oldest_id"], cdn_ids[0]);
}

#[tokio::test]
async fn web_flows_cursor_pagination_beyond_2000_limit_and_filter_composition() {
    let dir = std::env::temp_dir().join(format!("zniff-web-pag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let cdn_ids = seed_vicanso_flows(&hub, 2_150);

    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
    )
    .unwrap();
    let addr = server.addr();

    let (st1, raw1) = exchange(
        addr,
        "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st1, 200);
    let page1: Value = serde_json::from_str(body_of(&raw1)).unwrap();
    let flows1 = page1["flows"].as_array().unwrap();
    assert_eq!(flows1.len(), 2000);
    assert_eq!(flows1.first().unwrap()["id"], 151);
    assert_eq!(flows1.last().unwrap()["id"], 2150);
    assert_eq!(page1["total_matching"], 2150);
    assert_eq!(page1["has_more_older"], true);
    assert_eq!(page1["oldest_id"], 151);
    let epoch1 = page1["session_epoch"].as_u64().unwrap();

    let (st2, raw2) = exchange(
        addr,
        "GET /api/flows?before_id=151 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st2, 200);
    let page2: Value = serde_json::from_str(body_of(&raw2)).unwrap();
    let flows2 = page2["flows"].as_array().unwrap();
    assert_eq!(flows2.len(), 150);
    assert_eq!(flows2.first().unwrap()["id"], 1);
    assert_eq!(page2["has_more_older"], false);
    assert_eq!(page2["oldest_id"], 1);

    assert_filtered_cursor_pagination(addr, &cdn_ids).await;

    let (st_clr, _) = post(
        addr,
        "/api/hub",
        &json!({"op": "clear_undoable"}).to_string(),
    )
    .await;
    assert_eq!(st_clr, 200);
    let (st_after, raw_after) = exchange(
        addr,
        "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st_after, 200);
    let after: Value = serde_json::from_str(body_of(&raw_after)).unwrap();
    assert_eq!(after["flows"].as_array().unwrap().len(), 0);
    assert_eq!(after["total_matching"], 0);
    assert_eq!(after["has_more_older"], false);
    assert!(after["oldest_id"].is_null());
    assert!(after["session_epoch"].as_u64().unwrap() > epoch1);

    let (st_state, raw_state) = exchange(
        addr,
        "GET /api/state?lite=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st_state, 200);
    let state_json: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(state_json["session_epoch"], after["session_epoch"]);
    let _ = WebPrefs::default();

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
