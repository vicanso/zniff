use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_core::session::{FlowDraft, Protocol, Session, base64_encode};

use crate::host_bridge::{DiscoveredDesktop, HostEvent};
use crate::session_store::{MobileFlowRow, MobileSessionStore};
use crate::state::DetailSection;
use crate::sync_client::{IncrementalFlowPusher, SyncFlowPushItem};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

struct PerfTempDir(std::path::PathBuf);

impl PerfTempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zniff-mobile-perf-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for PerfTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn spilled_bodies_avoid_session_duplication_and_hydrate_on_demand() {
    let dir = PerfTempDir::new("spilled-hydrate");
    let cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(cfg.clone()).expect("open ring");

    let large_req = vec![b'R'; 24 * 1024];
    let large_res = vec![b'S'; 32 * 1024];
    let id_large = write_sample_ring_flow(
        &sink,
        "big.vicanso.dev",
        "/v1/upload",
        200,
        &large_req,
        &large_res,
    );
    let id_small =
        write_sample_ring_flow(&sink, "small.vicanso.dev", "/v1/ping", 200, b"hi", b"pong");

    let store = MobileSessionStore::open(&cfg.dir);
    let rows = store.matching_rows("");
    assert_eq!(rows.len(), 2);
    let big_row = rows.iter().find(|r| r.id == id_large).expect("big row");
    assert_eq!(
        big_row.total_bytes,
        (large_req.len() + large_res.len()) as u64
    );

    // Unhydrated meta snapshot holds empty bodies for >16 KB spilled directions and creates no zniff-spill copies.
    let meta_large = store.flow_meta_detail(id_large).expect("meta large");
    assert!(meta_large.request_body.is_empty());
    assert!(meta_large.response_body.is_empty());
    assert!(meta_large.request_spill.is_none());
    assert!(meta_large.response_spill.is_none());
    assert_eq!(meta_large.request_bytes, large_req.len() as u64);
    assert_eq!(meta_large.response_bytes, large_res.len() as u64);

    // Sync items built from unhydrated flows retain deferred flags & exact byte lengths.
    assert_eq!(store.ring_spilled(id_large), (true, true));
    assert_eq!(store.ring_spilled(id_small), (false, false));

    let mut pusher = IncrementalFlowPusher::default();
    pusher.seed_baseline_iter(store.iter_ring_flows());
    let mut items = Vec::new();
    for (ring_id, flow, req_spilled, res_spilled) in store.iter_sync_flows() {
        assert!(!pusher.needs_auto_push(ring_id, flow.rev));
        assert!(pusher.needs_push(ring_id, flow.rev));
        items.push((
            ring_id,
            flow.rev,
            SyncFlowPushItem::from_flow_with_spilled(
                ring_id,
                flow,
                req_spilled,
                res_spilled,
                "Mobile",
            ),
        ));
    }
    let big_item = items
        .iter()
        .find(|(id, _, _)| *id == id_large)
        .map(|(_, _, item)| item)
        .expect("big sync item");
    assert!(big_item.request_body_deferred);
    assert!(big_item.response_body_deferred);
    assert!(big_item.request_body_b64.is_none());
    assert!(big_item.response_body_b64.is_none());
    assert_eq!(big_item.request_bytes, large_req.len() as u64);
    assert_eq!(big_item.response_bytes, large_res.len() as u64);

    let small_item = items
        .iter()
        .find(|(id, _, _)| *id == id_small)
        .map(|(_, _, item)| item)
        .expect("small sync item");
    assert!(!small_item.request_body_deferred);
    assert!(!small_item.response_body_deferred);
    assert_eq!(
        small_item.response_body_b64.as_deref(),
        Some(base64_encode(b"pong").as_str())
    );

    let sent_revs: Vec<(u64, u64)> = items.iter().map(|(id, rev, _)| (*id, *rev)).collect();
    pusher.mark_sent_revs(&sent_revs);
    assert!(
        store
            .iter_sync_flows()
            .all(|(id, flow, _, _)| !pusher.needs_push(id, flow.rev))
    );

    // On-demand hydration loads >16 KB bodies directly from RingLogReader for detail, cURL, and HAR.
    let hydrated = store.flow_detail(id_large).expect("hydrated large");
    assert_eq!(hydrated.request_body, large_req);
    assert_eq!(hydrated.response_body, large_res);

    let curl = store.curl_command(id_large).expect("curl");
    assert!(curl.contains("RRRRRRRR"));

    let har_json = store.export_har("host:big.vicanso.dev");
    assert!(har_json.contains("SSSSSSSS"));
}

#[test]
fn mobile_flow_row_detects_sse_content_type_case_insensitively() {
    let mut session = Session::default();
    let id_sse = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "llm.vicanso.dev".into(),
        path: "/v1/chat".into(),
        url: "https://llm.vicanso.dev/v1/chat".into(),
        request_headers: Vec::new(),
    });
    session.set_response(
        id_sse,
        200,
        vec![(
            "Content-Type".into(),
            "Text/Event-Stream; charset=utf-8".into(),
        )],
        Some(Protocol::Http2),
    );
    let row = MobileFlowRow::from_flow(session.get(id_sse).expect("sse flow"));
    assert!(row.has_llm);

    session.set_response(
        id_sse,
        200,
        vec![("content-type".into(), "application/json".into())],
        Some(Protocol::Http2),
    );
    let json_row = MobileFlowRow::from_flow(session.get(id_sse).expect("json flow"));
    assert!(!json_row.has_llm);
}

#[test]
fn lazy_facets_deferred_detail_body_and_zero_hz_idle_timers() {
    let dir = UiTempDir::new("perf-lazy-timers");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    let id_json = write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/items",
        200,
        br#"{"q":1}"#,
        br#"{"items":["alpha","beta"]}"#,
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Idle startup runs at 0 Hz (no active deadline or toast timers) and defers facets.
    app.run_on_state(|st| {
        assert!(!st.has_active_timers());
        assert!(st.facets.with_untracked(|f| f.domains.is_empty()));
    });

    // Background poll updates flows while keeping facets & filter_catalog lazy until sheet opens.
    write_sample_ring_flow(
        &sink,
        "lazy.vicanso.dev",
        "/v1/new",
        201,
        b"",
        br#"{"created":true}"#,
    );
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::RingUpdated { epoch: 1, rev: 10 });
        assert_eq!(st.flows.with_untracked(Vec::len), 2);
        assert!(
            !st.filter_catalog
                .with_untracked(|c| c.hosts.iter().any(|h| h == "lazy.vicanso.dev"))
        );
        assert!(st.facets.with_untracked(|f| f.domains.is_empty()));

        st.open_filter_sheet();
        assert!(
            st.filter_catalog
                .with_untracked(|c| c.hosts.iter().any(|h| h == "lazy.vicanso.dev"))
        );
        assert!(
            st.facets
                .with_untracked(|f| f.domains.iter().any(|d| d.label == "lazy.vicanso.dev"))
        );
    });
    assert!(app.tree.press_text(&mut app.core, "Apply"));
    assert!(!app.snap().filter_sheet_open);

    // Selecting a flow in Overview defers detail body formatting/JSON parsing until Body tab opens.
    app.run_on_state(move |st| {
        st.select_flow(id_json, true);
        assert_eq!(st.detail_section.get_untracked(), DetailSection::Overview);
        assert!(st.detail_derived.body_text.with_untracked(String::is_empty));
        assert!(st.detail_derived.body_json.with_untracked(Option::is_none));
    });
    assert!(app.tree.press_text(&mut app.core, "Body"));
    app.run_on_state(|st| {
        assert!(!st.detail_derived.body_text.with_untracked(String::is_empty));
        assert!(st.detail_derived.body_json.with_untracked(Option::is_some));
    });

    // Event-driven timers activate on demand and return to 0 Hz once completed/cancelled.
    app.run_on_state(|st| {
        st.request_mdns_discovery();
        assert!(st.has_active_timers());
        st.apply_host_event(HostEvent::MdnsDiscovered {
            peers: vec![DiscoveredDesktop {
                id: "d1".into(),
                name: "Mac".into(),
                host: "192.168.1.10".into(),
                port: 8877,
                pair_uri: None,
            }],
        });
        assert!(!st.has_active_timers());

        st.set_rules_draft_text("cors *.vicanso.dev".to_string());
        assert!(st.has_active_timers());
        st.flush_scheduled_prefs(nsh_core::time::now() + Duration::from_millis(600));
        assert!(!st.has_active_timers());

        st.notify("提示", "Toast notice", false);
        assert!(st.has_active_timers());
    });
    let base = nsh_core::time::now();
    for ms in [500_u64, 5_000, 5_400] {
        app.run_on_state(move |st| st.advance_timers_at(base + Duration::from_millis(ms)));
    }
    app.run_on_state(|st| assert!(!st.has_active_timers()));
}
