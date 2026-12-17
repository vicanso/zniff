use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};

use crate::host_bridge::HostEvent;
use crate::state::{DetailSection, MobileTab};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

fn advance_toast_to_removal(app: &mut MountedMobile) {
    let base = nsh_core::time::now();
    // Starting (400ms) -> Present -> Ending (4200ms err / 2800ms info) -> Removed (200ms).
    for offset_ms in [500_u64, 5_000, 5_400] {
        app.run_on_state(move |st| st.advance_timers_at(base + Duration::from_millis(offset_ms)));
    }
}

#[test]
fn dirty_flow_switch_resets_body_side_shows_empty_cards_and_pops_rule_jump() {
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

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Flow A: navigate to Body -> Request (side = 0), ensure A -> A' keeps body_side = 0.
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert_eq!(app.snap().body_side, 0);

    write_sample_ring_flow(&sink, "cdn.vicanso.dev", "/app.js", 200, b"", b"ok");
    app.run_on_state(|st| st.apply_host_event(HostEvent::RingUpdated { epoch: 1, rev: 77 }));
    assert_eq!(app.snap().body_side, 0);

    // Switch A -> B: resets section to Overview and body_side to Response (1).
    app.run_on_state(move |st| st.select_flow(id_b, true));
    assert_eq!(app.snap().selected_id, Some(id_b));
    assert_eq!(app.snap().detail_section, DetailSection::Overview);
    assert_eq!(app.snap().body_side, 1);

    // Empty request body shows friendly card instead of a 280px blank code box.
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert!(app.tree.has_text("No request body"));

    // Empty WebSocket / SSE messages tab renders fallback text.
    assert!(app.tree.press_text(&mut app.core, "Messages"));
    assert!(
        app.tree
            .has_text("No WebSocket or SSE message frames in this flow")
    );

    // Rule badge click pops phone detail route and jumps to Rules tab.
    app.run_on_state(move |st| st.select_flow(id_a, true));
    assert_eq!(app.snap().routes_len, 2);
    assert!(app.tree.press_label(&mut app.core, "[mobile] header #1"));
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(app.snap().active_tab, MobileTab::Rules);
}

#[test]
fn timed_clear_auto_resets_toast_expires_and_filter_empty_recovers() {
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

    // Clear button disarms automatically after 3.5s without clearing flows.
    assert!(app.tree.press_text(&mut app.core, "Clear"));
    assert!(app.snap().clear_armed);
    app.run_on_state(|st| {
        st.advance_timers_at(nsh_core::time::now() + Duration::from_secs(4));
    });
    assert!(!app.snap().clear_armed);
    assert_eq!(app.snap().flows_len, 1);

    // Settings clear confirmation also disarms after 3.5s.
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.tree.press_text(&mut app.core, "Clear Session & Ring"));
    assert!(app.snap().clear_armed);
    app.run_on_state(|st| {
        st.advance_timers_at(nsh_core::time::now() + Duration::from_secs(4));
    });
    assert!(!app.snap().clear_armed);

    // Toast displays inside root host AND inside Filter Sheet modal host, and auto-expires.
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));
    app.run_on_state(|st| st.notify("测试通知", "Test toast notice", false));
    assert!(app.tree.has_text("Test toast notice"));
    advance_toast_to_removal(&mut app);
    assert!(!app.tree.has_text("Test toast notice"));

    app.run_on_state(|st| st.open_filter_sheet());
    assert!(app.tree.press_text(&mut app.core, "Export HAR"));
    assert!(app.tree.has_text("HAR export ready"));
    advance_toast_to_removal(&mut app);
    assert!(!app.tree.has_text("HAR export ready"));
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

    // EN mode: Fingerprint Copy updates accessible label to "✓ Copied" and emits English toast.
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(
        app.tree
            .press_label(&mut app.core, "Copy SHA-256 Fingerprint")
    );
    assert!(app.tree.has_text("✓ Copied"));
    assert!(app.tree.has_text("Copied SHA-256 fingerprint"));
    advance_toast_to_removal(&mut app);

    // EN mode: short .p12 password yields English error toast, not Chinese.
    assert!(app.tree.press_text(&mut app.core, "Import / Export .p12"));
    app.run_on_state(|st| st.p12_password.set("123".to_string()));
    assert!(app.tree.has_text("Password must be at least 6 characters"));
    assert!(app.tree.press_text(&mut app.core, "Export .p12"));
    assert!(
        app.tree
            .has_text("Export .p12 password must be at least 6 characters")
    );
    advance_toast_to_removal(&mut app);
    assert!(app.tree.press_text(&mut app.core, "Done"));

    // Switch to ZH: rule groups, active filter badge, and empty pair URI error localize cleanly.
    app.run_on_state(|st| st.langs.set(Some(Lang::Zh)));
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(app.tree.has_text("跨域响应头 (cors *)"));
    assert!(app.tree.has_text("禁用缓存 (no-cache *)"));

    app.run_on_state(|st| {
        st.switch_tab(MobileTab::Capture);
        st.filter_draft.set("status:5xx".to_string());
        st.apply_filter_draft();
    });
    assert!(app.tree.has_text("过滤：status:5xx"));

    app.run_on_state(|st| st.switch_tab(MobileTab::Sync));
    assert!(app.tree.press_text(&mut app.core, "连接配对"));
    assert!(app.tree.has_text("配对链接必须以 zniff://pair? 开头"));
}
