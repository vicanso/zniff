use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_core::ring_log::{
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink, RingResponseHead,
};
use zniff_core::session::{FlowDraft, Protocol};
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::host_bridge::{HostCommand, HostEvent};
use crate::mobile_prefs::load_mobile_prefs;
use crate::session_store::MobileSessionStore;
use crate::state_flow_actions::append_mute_host_filter;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

fn write_timed_ring_flow(
    sink: &RingLogSink,
    host: &str,
    path: &str,
    started: SystemTime,
    elapsed_ms: Option<u64>,
) -> u64 {
    let url = format!("https://{host}{path}");
    let id = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Http2,
                    method: "GET".to_string(),
                    host: host.to_string(),
                    path: path.to_string(),
                    url,
                    request_headers: Vec::new(),
                },
                None,
                started,
            ),
        )
        .expect("create timed flow");
    if let Some(ms) = elapsed_ms {
        let finished = started + Duration::from_millis(ms);
        sink.append_flow_updated(
            id,
            &RingFlowUpdate {
                response: Some(RingResponseHead {
                    status: 200,
                    response_at: finished,
                    headers: vec![("content-type".into(), "application/json".into())],
                    protocol: Some(Protocol::Http2),
                }),
                finished_at: Some(finished),
                ..Default::default()
            },
        )
        .expect("finish timed flow");
    }
    id
}

#[test]
fn started_hms_formatting_and_tabular_nums_on_flow_rows() {
    let dir = UiTempDir::new("flow-hms-tabular");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    let base = UNIX_EPOCH + Duration::from_secs(1_700_000_123);
    let started_a = base;
    let started_b = base + Duration::from_secs(75);
    let hms_a = present::format_clock(started_a)[..8].to_string();
    let hms_b = present::format_clock(started_b)[..8].to_string();

    write_timed_ring_flow(&sink, "api.vicanso.dev", "/v1/orders", started_a, Some(42));
    write_timed_ring_flow(&sink, "stream.vicanso.dev", "/v1/events", started_b, None);

    let app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    let expected_a = format!("{hms_a} · 42ms · 0 B");
    let expected_b = format!("{hms_b} · 0 B");
    assert!(
        app.tree.has_text(&expected_a),
        "expected `{expected_a}` in {:?}",
        app.tree.live_texts()
    );
    assert!(
        app.tree.has_text(&expected_b),
        "expected `{expected_b}` in {:?}",
        app.tree.live_texts()
    );
    assert!(app.tree.has_tabular_nums_for_text_containing(&expected_a));
    assert!(app.tree.has_tabular_nums_for_text_containing(&expected_b));

    let store = MobileSessionStore::open(dir.0.join("ring"));
    let rows = store.matching_rows("");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].started_hms, hms_a);
    assert_eq!(rows[1].started_hms, hms_b);
    assert!(!rows[0].is_marker);
}

#[test]
fn session_markers_survive_poll_exclude_from_total_clear_cleanly_and_never_navigate() {
    let dir = UiTempDir::new("session-markers");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/init",
        200,
        b"",
        br#"{"ok":1}"#,
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    assert_eq!(app.snap().flows_len, 1);

    let add_btn_size = app
        .tree
        .effective_size_for_test_id("capture-add-marker")
        .expect("capture-add-marker effective size");
    assert!(
        add_btn_size.height.0 >= TOUCH_TARGET_MIN_PT,
        "marker button height {} < {TOUCH_TARGET_MIN_PT}",
        add_btn_size.height.0
    );

    // 1) Strip button inserts default marker without changing total_flows.
    assert!(app.tree.press_test_id(&mut app.core, "capture-add-marker"));
    assert_eq!(app.snap().flows_len, 2);
    assert!(app.tree.has_text_containing("── Marker · "));
    assert!(
        app.tree
            .has_tabular_nums_for_text_containing("── Marker · ")
    );
    app.run_on_state(|st| assert_eq!(st.total_flows.get_untracked(), 1));

    // 2) capture-more menu item inserts a second marker; custom label marker inserts divider too.
    assert!(
        app.tree
            .choose_menu_button_item(&mut app.core, "capture-more", "Insert Marker")
    );
    assert_eq!(app.snap().flows_len, 3);
    let marker_id = std::rc::Rc::new(std::cell::Cell::new(0_u64));
    let marker_id_set = std::rc::Rc::clone(&marker_id);
    app.run_on_state(move |st| {
        let id = st.insert_session_marker(Some("Auth checkpoint"));
        marker_id_set.set(id);
        assert!(id >= (1_u64 << 62));
        assert_eq!(st.total_flows.get_untracked(), 1);
    });
    assert!(app.tree.has_text_containing("── Auth checkpoint · "));

    // 3) New ring traffic arrives -> markers survive poll() while total_flows tracks real flows only.
    write_sample_ring_flow(&sink, "auth.vicanso.dev", "/v1/login", 200, b"", b"ok");
    app.run_on_state(|st| st.apply_host_event(HostEvent::RingUpdated { epoch: 1, rev: 12 }));
    assert_eq!(app.snap().flows_len, 5);
    app.run_on_state(|st| assert_eq!(st.total_flows.get_untracked(), 2));

    // 4) Tapping divider row text or invoking select_flow(marker_id) NEVER navigates to FlowDetail.
    let marker_text = app
        .tree
        .live_texts()
        .into_iter()
        .find(|t| t.contains("── Auth checkpoint · "))
        .expect("rendered auth marker text");
    assert!(app.tree.press_text(&mut app.core, &marker_text));
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(app.snap().selected_id, None);

    let mid = marker_id.get();
    app.run_on_state(move |st| st.select_flow(mid, true));
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(app.snap().selected_id, None);

    // 5) Clearing session removes both flows and markers cleanly.
    app.run_on_state(|st| st.trigger_clear_session());
    assert_eq!(app.snap().flows_len, 0);
    app.run_on_state(|st| assert_eq!(st.total_flows.get_untracked(), 0));

    // Direct store verification: synthetic IDs, mark: filter, poll persistence, clear.
    let mut store = MobileSessionStore::open(dir.0.join("ring"));
    let m_direct = store.insert_marker("Checkout stage".to_string());
    assert!(m_direct >= (1_u64 << 62));
    assert_eq!(store.total_flow_count(), 2);
    assert_eq!(store.matching_rows("mark:checkout").len(), 1);
    store.poll();
    assert_eq!(store.matching_rows("mark:checkout").len(), 1);
    store.clear();
    assert!(store.matching_rows("").is_empty());
}

#[test]
fn row_actions_pin_only_mute_and_tls_scope_preserve_selection() {
    let dir = UiTempDir::new("row-actions-pin-filter-tls");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    let id_a = write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/orders",
        200,
        br#"{"id":1}"#,
        br#"{"ok":true}"#,
    );
    let id_b = write_sample_ring_flow(
        &sink,
        "auth.vicanso.dev",
        "/v1/token",
        502,
        b"grant=refresh",
        b"bad gateway",
    );

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    let more_b_size = app
        .tree
        .effective_size_for_test_id_near_text("auth.vicanso.dev", "flow-row-more")
        .expect("trailing actions icon hitbox");
    assert!(more_b_size.width.0 >= TOUCH_TARGET_MIN_PT);
    assert!(more_b_size.height.0 >= TOUCH_TARGET_MIN_PT);

    // Select Flow A in detail pane so we can verify Flow B row actions preserve selection.
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().selected_id, Some(id_a));

    // 1) Pin / Unpin on Flow B keeps detail selection on Flow A.
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Pin"));
    assert_eq!(app.snap().selected_id, Some(id_a));
    app.run_on_state(move |st| assert!(st.store.borrow().flow_meta_detail(id_b).unwrap().pinned));
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Unpin"));
    app.run_on_state(move |st| assert!(!st.store.borrow().flow_meta_detail(id_b).unwrap().pinned));

    // 2) Only <host> -> 3) Mute <host> transition removes conflicting positive host token.
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "api.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Only api.vicanso.dev"));
    assert_eq!(app.snap().flows_len, 1);
    assert!(app.tree.has_text("api.vicanso.dev"));
    assert!(!app.tree.has_text("auth.vicanso.dev"));
    app.run_on_state(|st| {
        assert_eq!(st.filter.get_untracked(), "host:api.vicanso.dev");
        assert_eq!(st.filter_draft.get_untracked(), "host:api.vicanso.dev");
    });
    assert_eq!(
        load_mobile_prefs(&dir.0.join("ca")).filter,
        "host:api.vicanso.dev"
    );

    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "api.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Mute api.vicanso.dev"));
    assert_eq!(app.snap().flows_len, 1);
    assert!(!app.tree.has_text("api.vicanso.dev"));
    assert!(app.tree.has_text("auth.vicanso.dev"));
    app.run_on_state(|st| {
        assert_eq!(st.filter.get_untracked(), "-host:api.vicanso.dev");
        assert_eq!(st.filter_draft.get_untracked(), "-host:api.vicanso.dev");
    });
    assert_eq!(
        append_mute_host_filter("-host:api.vicanso.dev", "API.VICANSO.DEV"),
        "-host:api.vicanso.dev"
    );
    app.run_on_state(|st| st.clear_filter_and_close_sheet());
    assert_eq!(app.snap().flows_len, 2);

    // 4) TLS scope item switches cleanly between Bypass TLS and Decrypt HTTPS based on bypass_mode_only.
    let _ = app.mock.take_commands();
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.has_text("Bypass TLS for auth.vicanso.dev"));
    assert!(!app.tree.has_text("Decrypt HTTPS for auth.vicanso.dev"));
    assert!(
        app.tree
            .press_text(&mut app.core, "Bypass TLS for auth.vicanso.dev")
    );
    assert_eq!(app.snap().bypass_hosts_text, "auth.vicanso.dev");
    assert!(app.mock.take_commands().iter().any(|c| matches!(
        c,
        HostCommand::VpnReloadRules(p) if p.bypass_text.contains("auth.vicanso.dev")
    )));

    app.run_on_state(|st| {
        st.bypass_hosts_text.set(String::new());
        st.bypass_mode_only.set(true);
    });
    let _ = app.mock.take_commands();
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.has_text("Decrypt HTTPS for auth.vicanso.dev"));
    assert!(
        app.tree
            .press_text(&mut app.core, "Decrypt HTTPS for auth.vicanso.dev")
    );
    assert!(app.mock.take_commands().iter().any(|c| matches!(
        c,
        HostCommand::VpnReloadRules(p) if p.bypass_text == "only: auth.vicanso.dev"
    )));
}

#[test]
fn row_actions_copy_replay_and_phone_tap_isolation_with_zh_labels() {
    let dir = UiTempDir::new("row-actions-copy-replay");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/orders", 200, b"", b"ok");
    write_sample_ring_flow(
        &sink,
        "auth.vicanso.dev",
        "/v1/token",
        502,
        b"grant=refresh",
        b"bad gateway",
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Tapping flow summary navigates to FlowDetail; popping returns to Capture list.
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().routes_len, 2);
    app.run_on_state(|st| {
        assert!(st.handle_back_action());
        st.selected_flow_id.set(None);
    });
    assert_eq!(app.snap().routes_len, 1);

    // 5) Copy URL & 6) Copy cURL via trailing button do NOT push FlowDetail.
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Copy URL"));
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(
        app.tree.last_clipboard(),
        Some("https://auth.vicanso.dev/v1/token")
    );

    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Copy cURL"));
    let curl = app.tree.last_clipboard().expect("copied curl");
    assert!(curl.contains("curl"));
    assert!(curl.contains("https://auth.vicanso.dev/v1/token"));

    // 7) Edit & Resend opens replay modal on Phone root without pushing FlowDetail.
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Edit & Resend"));
    assert!(app.snap().replay_open);
    assert_eq!(app.snap().routes_len, 1);
    app.run_on_state(|st| {
        assert_eq!(
            st.replay_draft.with_untracked(|d| d.url.clone()),
            "https://auth.vicanso.dev/v1/token"
        );
        assert!(st.handle_back_action());
    });
    assert!(!app.snap().replay_open);

    // Bilingual Zh labels check.
    app.run_on_state(|st| {
        st.bypass_mode_only.set(true);
        st.set_language(Lang::Zh);
    });
    assert!(app.tree.has_text("插入标记"));
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "auth.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.has_text("只看该域名（auth.vicanso.dev）"));
    assert!(app.tree.has_text("屏蔽该域名（auth.vicanso.dev）"));
    assert!(app.tree.has_text("解密该域名（auth.vicanso.dev）"));
    assert!(app.tree.has_text("复制 URL"));
    assert!(app.tree.has_text("复制 cURL"));
    assert!(app.tree.has_text("编辑并重放"));
}
