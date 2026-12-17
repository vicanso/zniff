use nsh_core::prelude::*;
use zniff_core::allow_hosts::AllowDeniedSummary;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::host_bridge::{HostCommand, HostEvent};
use crate::state::{DetailSection, MobileTab};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

#[test]
fn phone_portrait_vs_tablet_landscape_adaptive_layout_and_touch_targets() {
    let dir = UiTempDir::new("adaptive");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    assert!(!app.snap().split);
    assert!(app.tree.has_text("Start VPN"));
    assert!(!app.tree.has_text("Select a captured flow to inspect"));

    let btn_h = app
        .tree
        .frame_height_for_text_parent("Start VPN")
        .expect("Start VPN button frame");
    assert!(
        btn_h >= TOUCH_TARGET_MIN_PT,
        "expected >= 44pt touch target, got {btn_h}"
    );

    // Resize into Tablet Landscape (1024x768) -> mounts SplitView detail column alongside list.
    app.core.set_environment(tablet_env(Size {
        width: px(1024.0),
        height: px(768.0),
    }));
    app.tree.pump(&mut app.core);

    assert!(app.snap().split);
    assert!(app.tree.has_text("Start VPN"));
    assert!(app.tree.has_text("Select a captured flow to inspect"));
}

#[test]
fn dirty_state_a_to_b_transitions_filter_sheet_ring_tail_and_clear() {
    let dir = UiTempDir::new("transitions");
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
    let id_b = write_sample_ring_flow(
        &sink,
        "auth.vicanso.dev",
        "/v1/token",
        502,
        b"",
        b"bad gateway",
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    assert!(app.tree.has_text("api.vicanso.dev"));
    assert!(app.tree.has_text("auth.vicanso.dev"));

    // Open filter sheet via button press -> draft filters -> apply -> reset.
    assert!(
        app.tree
            .press_text(&mut app.core, "Filter flows… (host: / status: / body:)")
    );
    assert!(app.snap().filter_sheet_open);
    assert!(app.tree.has_text("Filter & Facets"));

    app.run_on_state(|st| st.filter_draft.set("status:5xx".to_string()));
    assert!(app.tree.press_text(&mut app.core, "Apply"));
    assert!(!app.snap().filter_sheet_open);
    assert!(!app.tree.has_text("api.vicanso.dev"));
    assert!(app.tree.has_text("auth.vicanso.dev"));

    // Reopen and reset restores all flows.
    app.run_on_state(|st| st.open_filter_sheet());
    assert!(app.tree.press_text(&mut app.core, "Reset"));
    assert!(app.tree.has_text("api.vicanso.dev"));

    // Select Flow A by clicking its card, switch to Body + enter search, open replay modal.
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().selected_id, Some(id_a));
    assert_eq!(app.snap().routes_len, 2);

    assert!(app.tree.press_text(&mut app.core, "Body"));
    app.run_on_state(move |st| {
        st.body_search.set("vicanso".to_string());
        st.open_replay_for_flow(id_a);
    });
    assert_eq!(app.snap().detail_section, DetailSection::Body);
    assert!(app.snap().replay_open);

    // A -> B transition to Flow B resets ephemeral detail section, body search, and replay modal.
    app.run_on_state(move |st| st.select_flow(id_b, true));
    assert_eq!(app.snap().selected_id, Some(id_b));
    assert_eq!(app.snap().detail_section, DetailSection::Overview);
    assert!(app.snap().body_search.is_empty());
    assert!(!app.snap().replay_open);

    // A -> A' incremental ring update preserves active detail section!
    app.run_on_state(|st| st.detail_section.set(DetailSection::Headers));
    write_sample_ring_flow(&sink, "cdn.vicanso.dev", "/asset.png", 200, b"", b"png");
    app.run_on_state(|st| st.apply_host_event(HostEvent::RingUpdated { epoch: 1, rev: 99 }));
    assert_eq!(app.snap().detail_section, DetailSection::Headers);
    assert_eq!(app.snap().flows_len, 3);

    // Back action dismisses Replay modal first, then pops FlowDetail route cleanly.
    app.run_on_state(move |st| st.open_replay_for_flow(id_b));
    assert!(app.snap().replay_open);
    app.run_on_state(|st| {
        assert!(st.handle_back_action());
    });
    assert!(!app.snap().replay_open);
    assert_eq!(app.snap().routes_len, 2);
    app.run_on_state(|st| {
        assert!(st.handle_back_action());
    });
    assert_eq!(app.snap().routes_len, 1);

    // Rules template click + tab switch preservation + Apply Rules host bridge dispatch.
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(app.tree.press_text(&mut app.core, "cors *.vicanso.dev"));
    app.run_on_state(|st| {
        st.switch_tab(MobileTab::Sync);
        st.switch_tab(MobileTab::Rules);
    });
    assert!(app.snap().rules_text.contains("cors *.vicanso.dev"));
    assert!(app.tree.press_text(&mut app.core, "Apply Rules"));
    let cmds = app.mock.take_commands();
    assert!(
        cmds.iter()
            .any(|c| matches!(c, HostCommand::VpnReloadRules(p) if p.rules_text.contains("cors *.vicanso.dev")))
    );

    // Two-step Clear confirmation ("Clear" -> "Confirm") sends VpnClearRing & empties flows.
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));
    assert!(app.tree.press_text(&mut app.core, "Clear"));
    assert!(app.snap().clear_armed);
    assert!(app.tree.press_text(&mut app.core, "Confirm"));
    assert_eq!(app.snap().flows_len, 0);
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnClearRing(_)))
    );
}

#[test]
fn shared_zniff_ui_detail_widgets_sync_qr_and_settings_ca_install_render() {
    let dir = UiTempDir::new("all-tabs");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    let id = write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/profile",
        200,
        br#"{"id":42}"#,
        br#"{"user":{"name":"vicanso"}}"#,
    );

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    // Tablet SplitView mounts detail widgets live alongside list.
    app.run_on_state(move |st| {
        st.select_flow(id, false);
        st.denied_summary.set(AllowDeniedSummary {
            total: 3,
            hosts: vec![("blocked.vicanso.dev".into(), 3)],
        });
    });
    assert!(app.tree.has_text("Matched Rules"));
    assert!(app.tree.has_text("[mobile] header #1"));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    // `json_tree_panel` renders parsed JSON keys inside the shared L2 widget,
    // and shared `detail_filter_group` toggles Request (0) vs Response (1) body side.
    assert!(app.tree.has_text_containing("user"));
    assert_eq!(app.snap().body_side, 1);
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert_eq!(app.snap().body_side, 0);
    assert!(app.tree.press_text(&mut app.core, "Response"));
    assert_eq!(app.snap().body_side, 1);

    // Sync tab shows `allow_denied_summary_view` & handles QrScanned host event.
    assert!(app.tree.press_text(&mut app.core, "Sync"));
    assert!(app.tree.has_text_containing("3 requests denied"));
    assert!(app.tree.has_text_containing("blocked.vicanso.dev"));
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::QrScanned {
            uri: "zniff://pair?v=1&hosts=127.0.0.1&port=8877&token=abc".into(),
        });
    });
    assert_eq!(
        app.snap().pair_input,
        "zniff://pair?v=1&hosts=127.0.0.1&port=8877&token=abc"
    );

    // Settings tab displays zniff CA, shared theme segmented control, and CaInstall action.
    assert!(app.tree.press_text(&mut app.core, "Settings"));
    assert!(app.tree.has_text("HTTPS Root CA & Trust"));
    assert!(app.tree.press_text(&mut app.core, "Dark"));
    assert_eq!(app.snap().theme_mode, zniff_core::config::ThemeMode::Dark);
    assert!(app.tree.press_text(&mut app.core, "Light"));
    assert_eq!(app.snap().theme_mode, zniff_core::config::ThemeMode::Light);
    assert!(app.tree.press_text(&mut app.core, "Install CA Profile"));
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::CaInstall(p) if !p.sha256_fingerprint.is_empty()))
    );
}
