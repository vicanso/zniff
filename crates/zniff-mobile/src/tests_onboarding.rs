use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::host_bridge::{HostCommand, HostEvent, MobileCaptureMode};
use crate::mobile_prefs::{MobilePrefs, load_mobile_prefs, mobile_prefs_path, save_mobile_prefs};
use crate::state::MobileTab;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

#[test]
fn mobile_prefs_vpn_disclosure_defaults_false_and_persists_roundtrip() {
    let dir = UiTempDir::new("prefs-vpn-disclosure");
    let ca_dir = dir.0.join("ca");

    // Fresh install defaults to unaccepted.
    assert!(!MobilePrefs::default().vpn_disclosure_accepted);
    assert!(!load_mobile_prefs(&ca_dir).vpn_disclosure_accepted);

    // Legacy mobile-prefs.json without `vpn_disclosure_accepted` defaults to false.
    std::fs::create_dir_all(&ca_dir).expect("mkdir ca");
    std::fs::write(
        mobile_prefs_path(&ca_dir),
        br#"{"version":1,"lang":"en","filter":"status:5xx"}"#,
    )
    .expect("write legacy prefs");
    let legacy = load_mobile_prefs(&ca_dir);
    assert!(!legacy.vpn_disclosure_accepted);
    assert_eq!(legacy.filter, "status:5xx");

    // Explicit acceptance survives sanitized() and disk roundtrip.
    let accepted = MobilePrefs {
        vpn_disclosure_accepted: true,
        ..Default::default()
    };
    save_mobile_prefs(&ca_dir, &accepted).expect("save accepted prefs");
    assert!(load_mobile_prefs(&ca_dir).vpn_disclosure_accepted);
}

#[test]
fn vpn_disclosure_gates_first_start_handles_cancel_esc_and_persists_consent() {
    let dir = UiTempDir::new("onboarding-disclosure-flow");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: true,
            detail: "Trusted in disclosure test setup".to_string(),
        });
    });

    assert!(!app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().vpn_disclosure_open);
    assert!(!app.snap().capturing);
    assert!(!app.tree.has_text("Agree & Continue"));

    // First tap on Start opens the prominent disclosure instead of emitting VpnStart.
    let _ = app.mock.take_commands();
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.snap().vpn_disclosure_open);
    assert!(!app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().capturing);
    assert!(
        !app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnStart(_))),
        "first Start must not emit VpnStart before user accepts disclosure"
    );

    // All three disclosure points & primary CTA are visible with >= 44pt touch target.
    assert!(app.tree.has_text("On-Device Virtual VPN Capture"));
    assert!(app.tree.has_text("HTTPS Certificate Safety"));
    assert!(app.tree.has_text("Optional Desktop Sync"));
    assert!(app.tree.has_text("Agree & Continue"));
    let cta_h = app
        .tree
        .frame_height_for_text_parent("Agree & Continue")
        .expect("Agree & Continue button frame");
    assert!(
        cta_h >= TOUCH_TARGET_MIN_PT,
        "expected >= 44pt CTA height, got {cta_h}"
    );

    // Cancel closes the sheet with zero VpnStart and keeps consent false.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "vpn-disclosure-cancel")
    );
    assert!(!app.snap().vpn_disclosure_open);
    assert!(!app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().capturing);
    assert!(!app.tree.has_text("Agree & Continue"));
    assert!(app.mock.take_commands().is_empty());

    // Reopen via Start -> dismiss via back/Esc transition -> still unaccepted & idle.
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.snap().vpn_disclosure_open);
    assert!(app.tree.has_text("Agree & Continue"));
    app.run_on_state(|st| {
        assert!(st.handle_back_action());
    });
    assert!(!app.snap().vpn_disclosure_open);
    assert!(!app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().capturing);
    assert!(app.mock.take_commands().is_empty());

    // Reopen and verify localized Chinese copy before accepting.
    assert!(app.tree.press_text(&mut app.core, "Start"));
    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(app.tree.has_text("本机虚拟网卡抓包"));
    assert!(app.tree.has_text("HTTPS 证书安全"));
    assert!(app.tree.has_text("可选桌面协同"));
    assert!(app.tree.has_text("同意并继续"));

    // Accept via primary CTA -> closes sheet, persists consent, and emits VpnStart.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "vpn-disclosure-agree")
    );
    assert!(app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().vpn_disclosure_open);
    assert!(app.snap().capturing);
    assert!(app.tree.has_text("停止"));
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnStart(_))),
        "accepting disclosure must immediately start VPN capture"
    );
    assert!(load_mobile_prefs(&dir.0.join("ca")).vpn_disclosure_accepted);

    // Stop and restart -> skips disclosure sheet once accepted.
    assert!(app.tree.press_text(&mut app.core, "停止"));
    assert!(!app.snap().capturing);
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnStop))
    );
    assert!(app.tree.press_text(&mut app.core, "开始抓包"));
    assert!(!app.snap().vpn_disclosure_open);
    assert!(app.snap().capturing);
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnStart(_)))
    );

    drop(app);

    // Cold relaunch restores persisted consent and starts capture directly without re-prompting.
    let mut restored = MountedMobile::mount_restored(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    restored.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: true,
            detail: "Trusted in disclosure relaunch setup".to_string(),
        });
    });
    assert!(restored.snap().vpn_disclosure_accepted);
    assert!(!restored.snap().vpn_disclosure_open);
    assert!(!restored.snap().capturing);
    let _ = restored.mock.take_commands();
    assert!(restored.tree.press_text(&mut restored.core, "开始抓包"));
    assert!(!restored.snap().vpn_disclosure_open);
    assert!(restored.snap().capturing);
    assert!(
        restored
            .mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnStart(_)))
    );
}

#[test]
fn vpn_disclosure_desktop_bridge_guard_dirty_state_and_active_stop_bypass() {
    let dir = UiTempDir::new("onboarding-bridge-dirty");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/ping", 200, b"", b"ok");

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    // Dirty state: unapplied rules draft + DesktopBridge mode selected without pairing.
    app.run_on_state(|st| {
        st.set_rules_draft_text("cors *.vicanso.dev".to_string());
        st.capture_mode.set(MobileCaptureMode::DesktopBridge);
    });
    assert!(app.snap().rules_dirty);

    // Tap toolbar Start -> opens disclosure first; switching tabs closes disclosure cleanly without consent.
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.snap().vpn_disclosure_open);
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(!app.snap().vpn_disclosure_open);
    assert!(!app.snap().vpn_disclosure_accepted);
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));

    // Tap Start again -> accept disclosure -> consent persists, DesktopBridge guard blocks VpnStart.
    let _ = app.mock.take_commands();
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.snap().vpn_disclosure_open);
    assert!(
        app.tree
            .press_test_id(&mut app.core, "vpn-disclosure-agree")
    );
    assert!(app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().vpn_disclosure_open);
    assert!(!app.snap().capturing);
    assert!(app.snap().rules_dirty);
    assert!(app.mock.take_commands().is_empty());
    assert!(
        app.tree
            .has_text("Pair a desktop in the Sync tab before starting Desktop Bridge")
    );
    assert!(load_mobile_prefs(&dir.0.join("ca")).vpn_disclosure_accepted);

    // Stopping an already-active VPN bypasses disclosure even if unaccepted.
    app.run_on_state(|st| {
        st.vpn_disclosure_accepted.set(false);
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 0,
            bytes_out: 0,
            uptime_secs: 1,
            memory_pressure: false,
            error: None,
        });
    });
    assert!(app.snap().capturing);
    assert!(app.tree.press_text(&mut app.core, "Stop"));
    assert!(!app.snap().vpn_disclosure_open);
    assert!(!app.snap().capturing);
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::VpnStop))
    );
}
