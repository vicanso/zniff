use std::time::{Duration, SystemTime};

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink, RingResponseHead,
};
use zniff_core::session::{Direction, FlowDraft, Protocol};

use crate::host_bridge::{DiscoveredDesktop, HostEvent};
use crate::state::{DetailSection, MobileTab};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

fn advance_toast_to_removal(app: &mut MountedMobile) {
    let base = nsh_core::time::now();
    // Starting (400ms) -> Present -> Ending (4200ms err / 2800ms info) -> Removed (200ms).
    for offset_ms in [500_u64, 5_000, 5_400] {
        app.run_on_state(move |st| st.advance_timers_at(base + Duration::from_millis(offset_ms)));
    }
}

fn write_sample_llm_flow(sink: &RingLogSink, host: &str) -> u64 {
    let id = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Http2,
                    method: "POST".to_string(),
                    host: host.to_string(),
                    path: "/v1/responses".to_string(),
                    url: format!("https://{host}/v1/responses"),
                    request_headers: vec![("content-type".into(), "application/json".into())],
                },
                None,
                SystemTime::now(),
            ),
        )
        .expect("create llm flow");
    let sse = b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"model\":\"o4-mini\"}}\n\nevent: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n";
    let _ = sink.append_flow_updated(
        id,
        &RingFlowUpdate {
            response: Some(RingResponseHead {
                status: 200,
                response_at: SystemTime::now(),
                headers: vec![("content-type".into(), "text/event-stream".into())],
                protocol: Some(Protocol::Http2),
            }),
            finished_at: Some(SystemTime::now()),
            ..Default::default()
        },
    );
    let _ = sink.append_body_chunk(id, Direction::Response, sse.len() as u64, sse, 65536, true);
    id
}

#[test]
fn dirty_flow_switch_resets_body_side_hides_inapplicable_tabs_and_phone_clears_row_highlight() {
    let dir = UiTempDir::new("polish-flow-switch");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    let id_a = write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/orders",
        200,
        br#"{"hello":"vicanso"}"#,
        br#"{"status":"ok"}"#,
    );
    let id_b = write_sample_ring_flow(&sink, "shop.vicanso.dev", "/", 200, b"", b"<html>hi</html>");
    let id_llm = write_sample_llm_flow(&sink, "llm.vicanso.dev");

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Dirty A -> B #3: tap Phone flow row -> push Detail -> pop back -> row is NOT highlighted.
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().routes_len, 2);
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert_eq!(app.snap().body_side, 0);

    write_sample_ring_flow(&sink, "cdn.vicanso.dev", "/app.js", 200, b"", b"ok");
    app.run_on_state(|st| st.apply_host_event(HostEvent::RingUpdated { epoch: 1, rev: 77 }));
    assert_eq!(app.snap().body_side, 0);

    app.run_on_state(|st| st.pop_detail_route());
    assert_eq!(app.snap().routes_len, 1);
    assert!(
        !app.tree.ancestor_has_selected("api.vicanso.dev"),
        "Phone mode must not keep persistent row selection tint after popping Detail"
    );

    // Dirty A -> B #2: view LLM section -> switch to non-LLM flow -> resets to Overview and hides Messages/LLM tabs.
    assert!(app.tree.press_text(&mut app.core, "llm.vicanso.dev"));
    assert_eq!(app.tree.count_text("LLM"), 2);
    assert!(app.tree.press_text(&mut app.core, "LLM"));
    assert_eq!(app.snap().detail_section, DetailSection::Llm);

    app.run_on_state(move |st| st.select_flow(id_b, true));
    assert_eq!(app.snap().selected_id, Some(id_b));
    assert_eq!(app.snap().detail_section, DetailSection::Overview);
    assert_eq!(app.snap().body_side, 1);
    assert!(!app.tree.has_text("Messages"));
    assert_eq!(app.tree.count_text("LLM"), 1);

    // Empty request body shows friendly card instead of a blank code editor.
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert!(app.tree.has_text("No request body"));

    // Rule badge click pops phone detail route and jumps to Rules tab.
    app.run_on_state(move |st| st.select_flow(id_a, true));
    assert_eq!(app.snap().routes_len, 2);
    assert!(app.tree.press_label(&mut app.core, "[mobile] header #1"));
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(app.snap().active_tab, MobileTab::Rules);

    // Switching to Tablet SplitView DOES keep row selection highlight.
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));
    app.core.set_environment(tablet_env(Size {
        width: px(1024.0),
        height: px(768.0),
    }));
    app.tree.pump(&mut app.core);
    app.run_on_state(move |st| st.select_flow(id_llm, false));
    assert!(app.tree.ancestor_has_selected("llm.vicanso.dev"));
}

#[test]
fn mdns_spinner_expires_clear_cancel_preserves_flows_and_filter_empty_recovers() {
    let dir = UiTempDir::new("polish-timers-filter");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/health",
        200,
        b"",
        br#"{"ok":true}"#,
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // FilterSuggestionsCatalog must reflect live ring hosts on startup.
    app.run_on_state(|st| {
        assert!(
            st.filter_catalog
                .with_untracked(|c| c.hosts.iter().any(|h| h == "api.vicanso.dev"))
        );
    });

    // Zero-result filter shows accurate filtered empty state and Clear Filter recovers rows.
    app.run_on_state(|st| {
        st.open_filter_sheet();
        st.filter_draft.set("host:missing.vicanso.dev".to_string());
        st.apply_filter_draft();
    });
    assert_eq!(app.snap().flows_len, 0);
    assert!(app.tree.has_text("No flows match current filter"));
    assert!(app.tree.press_text(&mut app.core, "Clear Filter"));
    assert_eq!(app.snap().flows_len, 1);
    assert!(app.tree.has_text("api.vicanso.dev"));

    // Settings Clear Session… -> Cancel on native alert_dialog preserves all flows cleanly.
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.tree.press_text(&mut app.core, "Clear Session…"));
    assert!(app.tree.has_dialog_titled("Clear this session?"));
    assert!(app.tree.press_dialog_button(&mut app.core, "Cancel"));
    assert_eq!(app.snap().flows_len, 1);

    // Dirty A -> B inside open RuleGroupSheet: Delete Group… -> Cancel keeps group -> Delete removes it.
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(app.tree.press_text(&mut app.core, "CORS Headers"));
    assert!(app.tree.has_text("Edit Group"));
    assert!(app.tree.press_text(&mut app.core, "Delete Group…"));
    assert!(app.tree.has_dialog_titled("Delete group \"CORS Headers\"?"));
    assert!(app.tree.press_dialog_button(&mut app.core, "Cancel"));
    assert!(app.tree.has_text("Edit Group"));
    assert!(app.tree.press_text(&mut app.core, "Delete Group…"));
    assert!(app.tree.has_dialog_titled("Delete group \"CORS Headers\"?"));
    assert!(app.tree.press_dialog_button(&mut app.core, "Delete"));
    assert!(!app.tree.has_text("CORS Headers"));

    // mDNS discovery spinner auto-expires deterministically when no peers arrive.
    app.run_on_state(|st| st.switch_tab(MobileTab::Sync));
    assert!(app.tree.press_text(&mut app.core, "Search Network"));
    assert!(app.snap().mdns_discovering);
    app.run_on_state(|st| {
        st.advance_timers_at(nsh_core::time::now() + Duration::from_secs(4));
    });
    assert!(!app.snap().mdns_discovering);

    // Toast displays inside root host AND inside Filter Sheet modal host, and auto-expires.
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));
    app.run_on_state(|st| st.notify("测试通知", "Test toast notice", false));
    assert!(app.tree.has_text("Test toast notice"));
    advance_toast_to_removal(&mut app);
    assert!(!app.tree.has_text("Test toast notice"));

    app.run_on_state(|st| {
        st.open_filter_sheet();
        st.export_har_via_host();
    });
    assert!(app.tree.has_text("Ready to export 1 flow (redacted)"));
    advance_toast_to_removal(&mut app);
    assert!(!app.tree.has_text("Ready to export 1 flow (redacted)"));
}

#[test]
fn bilingual_validation_fingerprint_copy_label_and_zh_sync_errors() {
    let dir = UiTempDir::new("polish-bilingual");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // EN mode: Fingerprint row tap updates accessible label to "✓ Copied" and emits English toast.
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(
        app.tree
            .press_label(&mut app.core, "Copy SHA-256 Fingerprint")
    );
    assert!(app.tree.has_text("Copied SHA-256 fingerprint"));
    assert!(app.tree.has_label("✓ Copied"));
    advance_toast_to_removal(&mut app);

    // EN mode: short .p12 password shows inline error & disables Export .p12; invalid Base64 shows English error toast.
    let _ = app.mock.take_commands();
    assert!(app.tree.press_text(&mut app.core, "Import / Export .p12"));
    app.run_on_state(|st| st.p12_password.set("123".to_string()));
    assert!(app.tree.has_text("Password must be at least 6 characters"));
    assert!(app.tree.press_text(&mut app.core, "Export .p12"));
    assert!(app.mock.take_commands().is_empty());
    app.run_on_state(|st| st.p12_paste_b64.set("@@@".to_string()));
    assert!(app.tree.press_text(&mut app.core, "Import"));
    assert!(app.tree.has_text("Invalid base64 .p12 data"));
    advance_toast_to_removal(&mut app);
    assert!(app.tree.press_text(&mut app.core, "Cancel"));

    // Switch to ZH: rule groups, active filter text, and invalid pair URI error localize cleanly.
    app.run_on_state(|st| st.langs.set(Some(Lang::Zh)));
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(app.tree.has_text("跨域响应头"));
    assert!(app.tree.has_text("禁用缓存"));

    app.run_on_state(|st| {
        st.switch_tab(MobileTab::Capture);
        st.filter_draft.set("status:5xx".to_string());
        st.apply_filter_draft();
    });
    assert!(app.tree.has_text("status:5xx"));

    app.run_on_state(|st| {
        st.switch_tab(MobileTab::Sync);
        st.pair_input.set("https://bad".to_string());
    });
    assert!(app.tree.press_text(&mut app.core, "连接"));
    assert!(app.tree.has_text("配对链接必须以 zniff://pair? 开头"));
}

#[test]
fn binary_hex_body_search_and_tunnel_replay_visibility() {
    let dir = UiTempDir::new("polish-binary-tunnel");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    let id_bin = write_sample_ring_flow(
        &sink,
        "bin.vicanso.dev",
        "/blob.bin",
        200,
        b"",
        &[0xff, 0x00, 0x41, 0x42],
    );
    let id_tunnel = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Tunnel,
                    method: "TCP".to_string(),
                    host: "tcp.vicanso.dev:9000".to_string(),
                    path: String::new(),
                    url: "tcp.vicanso.dev:9000".to_string(),
                    request_headers: vec![],
                },
                None,
                SystemTime::now(),
            ),
        )
        .expect("create tunnel flow");

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Binary response renders hex pane (not empty body) and obeys `body_search`.
    app.run_on_state(move |st| st.select_flow(id_bin, true));
    assert!(app.tree.has_text("Edit & Resend"));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    app.run_on_state(|st| {
        assert!(!st.detail_derived.body_empty.get_untracked());
        assert_eq!(
            st.detail_derived.body_hex.get_untracked(),
            vec![0xff, 0x00, 0x41, 0x42]
        );
    });
    assert!(!app.tree.has_text("No response body"));

    app.run_on_state(|st| st.body_search.set("ff 00".to_string()));
    assert!(!app.tree.has_text("No matching lines in body"));

    app.run_on_state(|st| st.body_search.set("zzzz".to_string()));
    assert!(app.tree.has_text("No matching lines in body"));
    assert!(app.tree.press_text(&mut app.core, "Clear search"));
    assert!(!app.tree.has_text("No matching lines in body"));

    // Non-HTTP tunnel flow hides the Edit & Resend CTA bar.
    app.run_on_state(move |st| st.select_flow(id_tunnel, true));
    assert!(!app.tree.has_text("Edit & Resend"));
}

#[test]
fn rules_native_input_keeps_constant_bounds_across_valid_and_invalid_states() {
    let dir = UiTempDir::new("polish-rules-input-bounds");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(app.tree.has_text("One rule per line"));
    let initial = app
        .tree
        .input_frame_for_label("Rules")
        .expect("rules editor must mount as a native Input");

    app.run_on_state(|st| st.rules_text.set("cors *.vicanso.dev".to_string()));
    assert!(app.tree.has_text("✓ 1 rule"));
    assert_eq!(app.tree.input_frame_for_label("Rules"), Some(initial));

    // Deleting the last token transitions valid -> invalid; input bounds must stay identical.
    app.run_on_state(|st| st.rules_text.set("cors ".to_string()));
    assert!(app.tree.has_text("Line 1 not recognized"));
    assert_eq!(app.tree.input_frame_for_label("Rules"), Some(initial));

    app.run_on_state(|st| st.rules_text.set(String::new()));
    assert!(app.tree.has_text("One rule per line"));
    assert_eq!(app.tree.input_frame_for_label("Rules"), Some(initial));
}

#[test]
fn search_network_pin_pair_sheet_state_transitions_a_to_b_and_esc_reset() {
    let dir = UiTempDir::new("polish-pin-pair-sheet");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    let peer_a = DiscoveredDesktop {
        id: "desk-a".into(),
        name: "MacBook Pro A".into(),
        host: "192.168.1.41".into(),
        port: 8877,
        pair_uri: None,
    };
    let peer_b = DiscoveredDesktop {
        id: "desk-b".into(),
        name: "Mac Studio B".into(),
        host: "192.168.1.99".into(),
        port: 8888,
        pair_uri: None,
    };
    let peers = vec![peer_a.clone(), peer_b.clone()];
    app.run_on_state(move |st| {
        st.switch_tab(MobileTab::Sync);
        st.apply_host_event(HostEvent::MdnsDiscovered { peers });
    });

    assert!(app.tree.has_text("MacBook Pro A"));
    assert!(app.tree.has_text("Mac Studio B"));
    assert!(app.tree.has_text("Pair"));
    assert!(!app.snap().pin_pair_open);

    // Open peer A via real row press and dirty draft + inline error state.
    assert!(app.tree.press_text(&mut app.core, "MacBook Pro A"));
    assert!(app.snap().pin_pair_open);
    assert!(app.tree.has_text("Enter 6-Digit PIN"));
    assert!(app.tree.has_text("192.168.1.41:8877"));

    app.run_on_state(|st| {
        st.set_pin_pair_draft("12a3");
        st.pin_pair_sheet
            .error
            .set(Some("Incorrect PIN".to_string()));
    });
    assert_eq!(app.snap().pin_pair_draft, "123");
    assert!(app.tree.has_text("Incorrect PIN"));

    // Same-peer A -> A' refresh must preserve typed PIN draft and sheet open state.
    let peer_a_refresh = peer_a.clone();
    let peers_refresh = vec![peer_a_refresh.clone(), peer_b.clone()];
    app.run_on_state(move |st| {
        st.apply_host_event(HostEvent::MdnsDiscovered {
            peers: peers_refresh,
        });
        st.open_pin_pair_sheet(peer_a_refresh);
    });
    assert!(app.snap().pin_pair_open);
    assert_eq!(app.snap().pin_pair_draft, "123");
    assert!(app.tree.has_text("Incorrect PIN"));

    // Switching A -> B resets dirty draft and stale error while showing B's details.
    let peer_b_switch = peer_b.clone();
    app.run_on_state(move |st| st.open_pin_pair_sheet(peer_b_switch));
    assert!(app.snap().pin_pair_open);
    assert_eq!(app.snap().pin_pair_draft, "");
    assert!(!app.tree.has_text("Incorrect PIN"));
    assert!(app.tree.has_text("192.168.1.99:8888"));

    // Cancel UI action closes sheet and wipes partial draft.
    app.run_on_state(|st| st.set_pin_pair_draft("45"));
    assert_eq!(app.snap().pin_pair_draft, "45");
    assert!(app.tree.press_text(&mut app.core, "Cancel"));
    assert!(!app.snap().pin_pair_open);
    assert_eq!(app.snap().pin_pair_draft, "");
    assert!(!app.tree.has_text("Enter 6-Digit PIN"));

    // Re-open B via real row press, dirty draft again, and dismiss via back/Esc transition.
    assert!(app.tree.press_text(&mut app.core, "Mac Studio B"));
    assert!(app.snap().pin_pair_open);
    app.run_on_state(|st| {
        st.set_pin_pair_draft("89");
        assert!(st.handle_back_action());
    });
    assert!(!app.snap().pin_pair_open);
    assert_eq!(app.snap().pin_pair_draft, "");
    assert!(!app.tree.has_text("Enter 6-Digit PIN"));
}
