use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::host_bridge::MobileCaptureMode;
use crate::state::MobileTab;
use crate::sync_client::PairedDesktop;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

fn sample_paired_desktop() -> PairedDesktop {
    PairedDesktop {
        desktop_id: "desk-1".into(),
        desktop_name: "Studio Mac".into(),
        host: "127.0.0.1".into(),
        control_port: 8877,
        base_url: "http://127.0.0.1:8877".into(),
        proxy_port: 8877,
        device_id: "dev-1".into(),
        device_token: "tok-1".into(),
        ca_fingerprint: "AA:BB".into(),
        mode: MobileCaptureMode::LocalMitm,
        candidate_hosts: vec![],
    }
}

#[test]
fn rules_tab_desktop_bridge_guidance_switches_states_and_jumps_to_sync_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        let dir = UiTempDir::new("bridge-rules");
        let mut app = MountedMobile::mount(
            &dir,
            phone_env(Size {
                width: px(390.0),
                height: px(844.0),
            }),
        );
        app.run_on_state(move |st| {
            st.langs.set(Some(lang));
            st.switch_tab(MobileTab::Rules);
        });

        let open_sync = t(lang, "前往协同开启", "Open Sync");
        let bridge_mode = t(lang, "需桌面桥接", "Bridge Mode");
        let bridge_active = t(lang, "桌面桥接已开启", "Bridge Active");

        assert!(
            app.tree
                .has_text(t(lang, "TSX 脚本与断点", "Scripts & Breakpoints"))
        );
        assert!(app.tree.has_text(bridge_mode));
        assert!(app.tree.has_text(open_sync));

        let effective_h = app
            .tree
            .effective_size_for_test_id("rules-bridge-open-sync")
            .expect("Open Sync touch hitbox")
            .height
            .0;
        assert!(
            effective_h >= TOUCH_TARGET_MIN_PT,
            "expected >= 44pt effective touch hitbox, got {effective_h}"
        );

        // Unbridged tap jumps directly to Sync tab.
        assert!(
            app.tree
                .press_test_id(&mut app.core, "rules-bridge-open-sync")
        );
        assert_eq!(app.snap().active_tab, MobileTab::Sync);

        // Return to Rules and transition into active DesktopBridge -> shows live bridge indicator.
        app.run_on_state(move |st| {
            st.switch_tab(MobileTab::Rules);
            st.update_paired_desktop(Some(sample_paired_desktop()));
            st.switch_capture_mode(MobileCaptureMode::DesktopBridge);
        });
        assert!(app.tree.has_text(bridge_active));
        assert!(app.tree.has_text_containing("Studio Mac"));
        assert!(!app.tree.has_text(open_sync));

        // Transition back to LocalMitm -> restores Open Sync jump CTA cleanly.
        app.run_on_state(|st| st.switch_capture_mode(MobileCaptureMode::LocalMitm));
        assert!(app.tree.has_text(open_sync));
        assert!(!app.tree.has_text(bridge_active));
    }
}

#[test]
fn detail_overview_desktop_bridge_guidance_pops_detail_and_opens_sync() {
    let dir = UiTempDir::new("bridge-detail");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/users",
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
    app.run_on_state(|st| st.langs.set(Some(Lang::En)));

    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().routes_len, 2);
    assert!(app.tree.has_text("Scripts & Breakpoints"));
    assert!(app.tree.has_text("Open Sync"));

    // Enabling DesktopBridge live updates Detail Overview indicator immediately.
    app.run_on_state(|st| {
        st.update_paired_desktop(Some(sample_paired_desktop()));
        st.switch_capture_mode(MobileCaptureMode::DesktopBridge);
    });
    assert!(app.tree.has_text("Bridge Active"));
    assert!(!app.tree.has_text("Open Sync"));

    // Disabling DesktopBridge restores Open Sync, and tapping it pops FlowDetail + opens Sync.
    app.run_on_state(|st| st.switch_capture_mode(MobileCaptureMode::LocalMitm));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "detail-bridge-open-sync")
    );
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(app.snap().active_tab, MobileTab::Sync);
}
