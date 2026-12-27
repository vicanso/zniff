use nsh_core::prelude::*;
use zniff_core::ca::{Ca, export_p12, import_p12};
use zniff_core::i18n::Lang;
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::ca_manager::{CaStatusKind, TlsProbeState, load_ca_snapshot};
use crate::host_bridge::{HostCommand, HostEvent, MobileCaptureMode, encode_base64};
use crate::state::MobileTab;
use crate::sync_client::PairedDesktop;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

#[test]
fn ca_setup_banner_shows_live_checkmarks_trust_guide_and_dismiss_target() {
    let dir = UiTempDir::new("ca-banner-steps");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Initial LocalMitm + NotInstalled -> banner shows all 3 pending steps and Install CA pill.
    assert!(app.tree.has_text("Finish HTTPS Setup"));
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-1").as_deref(),
        Some("• Local VPN Ready")
    );
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-2").as_deref(),
        Some("• Install CA Profile")
    );
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-3").as_deref(),
        Some("• Enable Root Certificate Full Trust")
    );
    assert!(app.tree.has_test_id("ca-banner-install"));
    assert!(!app.tree.has_test_id("ca-banner-guide"));

    // Verify dismiss ✕ button meets >= 44pt effective touch hitbox via touch_hit_slop.
    let dismiss_size = app
        .tree
        .effective_size_for_test_id("ca-banner-dismiss")
        .expect("dismiss button bounds");
    assert!(
        dismiss_size.width.0 >= TOUCH_TARGET_MIN_PT && dismiss_size.height.0 >= TOUCH_TARGET_MIN_PT,
        "expected >= 44pt dismiss hit area, got {dismiss_size:?}"
    );

    // Step 1 completes on disclosure acceptance.
    app.run_on_state(|st| st.vpn_disclosure_accepted.set(true));
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-1").as_deref(),
        Some("✓ Local VPN Ready")
    );
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-2").as_deref(),
        Some("• Install CA Profile")
    );

    // Step 2: tapping Install CA posts HostCommand::CaInstall; InstalledUntrusted flips pill to Trust Guide.
    let _ = app.mock.take_commands();
    assert!(app.tree.press_test_id(&mut app.core, "ca-banner-install"));
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::CaInstall(_)))
    );

    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: false,
            detail: "Profile installed; enable Full Trust".to_string(),
        });
    });
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-2").as_deref(),
        Some("✓ Install CA Profile")
    );
    assert_eq!(
        app.tree.label_for_test_id("ca-banner-step-3").as_deref(),
        Some("• Enable Root Certificate Full Trust")
    );
    assert!(!app.tree.has_test_id("ca-banner-install"));
    assert!(app.tree.has_test_id("ca-banner-guide"));

    // Trust Guide action routes directly to Settings.
    assert!(app.tree.press_test_id(&mut app.core, "ca-banner-guide"));
    assert_eq!(app.snap().active_tab, MobileTab::Settings);
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));

    // Step 3 becoming Trusted auto-hides the banner.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: true,
            detail: "Trusted".to_string(),
        });
    });
    assert!(!app.tree.has_test_id("ca-banner-step-1"));

    // Untrusting again brings it back; explicit dismiss hides it cleanly for this session.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: false,
            detail: "Untrusted".to_string(),
        });
    });
    assert!(app.tree.has_test_id("ca-banner-step-1"));
    assert!(app.tree.press_test_id(&mut app.core, "ca-banner-dismiss"));
    assert!(app.snap().ca_banner_dismissed);
    assert!(!app.tree.has_test_id("ca-banner-step-1"));
}

#[test]
fn untrusted_ca_start_guard_routes_setup_safe_passthrough_mitm_and_resets_cleanly() {
    let dir = UiTempDir::new("ca-guard-flows");
    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    // First Start -> accept disclosure while untrusted -> opens CA Guard instead of silent MITM.
    let _ = app.mock.take_commands();
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.snap().vpn_disclosure_open);
    assert!(
        app.tree
            .press_test_id(&mut app.core, "vpn-disclosure-agree")
    );
    assert!(app.snap().vpn_disclosure_accepted);
    assert!(!app.snap().vpn_disclosure_open);
    assert!(app.snap().ca_guard_open);
    assert!(!app.snap().capturing);
    assert!(app.mock.take_commands().is_empty());

    // Back dismisses guard cleanly with zero VpnStart.
    app.run_on_state(|st| assert!(st.handle_back_action()));
    assert!(!app.snap().ca_guard_open);
    assert!(app.mock.take_commands().is_empty());

    // Start -> Set Up Certificate (NotInstalled) closes guard, switches to Settings, posts CaInstall.
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.snap().ca_guard_open);
    assert!(app.tree.press_test_id(&mut app.core, "ca-guard-setup"));
    assert!(!app.snap().ca_guard_open);
    assert_eq!(app.snap().active_tab, MobileTab::Settings);
    assert!(
        app.mock
            .take_commands()
            .iter()
            .any(|c| matches!(c, HostCommand::CaInstall(_)))
    );

    // When InstalledUntrusted, Set Up Certificate switches to Settings without re-posting CaInstall.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: false,
            detail: "Needs Trust".to_string(),
        });
        st.switch_tab(MobileTab::Capture);
    });
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(app.tree.press_test_id(&mut app.core, "ca-guard-setup"));
    assert!(!app.snap().ca_guard_open);
    assert_eq!(app.snap().active_tab, MobileTab::Settings);
    assert!(app.mock.take_commands().is_empty());

    // Safe Passthrough -> emits VpnStart { bypass_text: "*" } & shows localized TLS Passthrough status.
    app.run_on_state(|st| st.switch_tab(MobileTab::Capture));
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "ca-guard-passthrough")
    );
    assert!(!app.snap().ca_guard_open);
    assert!(app.snap().capturing);
    assert!(app.snap().passthrough_all_tls);
    assert!(app.tree.has_text_containing("TLS Passthrough"));

    let cmds = app.mock.take_commands();
    assert!(matches!(
        cmds.as_slice(),
        [HostCommand::VpnStart(p)] if p.mode == MobileCaptureMode::LocalMitm && p.bypass_text == "*"
    ));

    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(app.tree.has_text_containing("本机直通（未解密 HTTPS）"));
    app.run_on_state(|st| st.set_language(Lang::En));

    // Switching to DesktopBridge resets passthrough_all_tls = false.
    app.run_on_state(|st| {
        st.update_paired_desktop(Some(PairedDesktop {
            desktop_id: "desk-vicanso".into(),
            desktop_name: "Mac Studio".into(),
            host: "127.0.0.1".into(),
            control_port: 8877,
            base_url: "http://127.0.0.1:8877".into(),
            proxy_port: 8877,
            device_id: "mob-1".into(),
            device_token: "tok".into(),
            ca_fingerprint: "00:11".into(),
            mode: MobileCaptureMode::LocalMitm,
            candidate_hosts: vec![],
        }));
        st.switch_capture_mode(MobileCaptureMode::DesktopBridge);
    });
    assert!(!app.snap().passthrough_all_tls);

    // Stop -> switch back LocalMitm -> Start -> MITM Anyway protects system pinning without skipping normal hosts.
    assert!(app.tree.press_text(&mut app.core, "Stop"));
    assert!(!app.snap().capturing);
    app.run_on_state(|st| st.switch_capture_mode(MobileCaptureMode::LocalMitm));
    let _ = app.mock.take_commands();
    assert!(app.tree.press_text(&mut app.core, "Start"));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "ca-guard-mitm-anyway")
    );
    assert!(!app.snap().ca_guard_open);
    assert!(app.snap().capturing);
    assert!(!app.snap().passthrough_all_tls);
    assert!(app.tree.has_text_containing("Local MITM"));
    let mitm_cmds = app.mock.take_commands();
    assert!(matches!(
        mitm_cmds.as_slice(),
        [HostCommand::VpnStart(p)]
            if p.mode == MobileCaptureMode::LocalMitm
                && p.bypass_text != "*"
                && !zniff_core::bypass::BypassRules::parse(&p.bypass_text).skips("api.vicanso.dev")
                && zniff_core::bypass::BypassRules::parse(&p.bypass_text).skips("gateway.icloud.com")
    ));
}

#[test]
fn offline_verify_https_preserves_os_trust_and_guides_without_hitting_zniff_local() {
    let dir = UiTempDir::new("offline-verify-https");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    app.run_on_state(|st| {
        st.switch_tab(MobileTab::Settings);
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: false,
            detail: "InstalledUntrusted".to_string(),
        });
    });
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::InstalledUntrusted);

    // Offline Verify HTTPS when InstalledUntrusted guides user without clobbering status to NotInstalled.
    assert!(app.tree.press_text(&mut app.core, "Verify HTTPS"));
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::InstalledUntrusted);
    assert!(!app.snap().ca_os_trusted);
    assert_eq!(
        app.snap().tls_probe,
        TlsProbeState::Untrusted("Enable Full Trust in Certificate Trust Settings".into())
    );

    // Offline Verify HTTPS when OS trusted preserves os_trusted = true without probing zniff.local.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: true,
            detail: "Trusted in iOS Certificate Trust Settings".to_string(),
        });
    });
    assert!(app.tree.press_text(&mut app.core, "Verify HTTPS"));
    assert!(app.snap().ca_os_trusted);
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::Trusted);
    assert_eq!(
        app.snap().tls_probe,
        TlsProbeState::Trusted("Trusted by OS (start capture for live probe)".into())
    );

    // Reload CA on the same cert also preserves host trust.
    assert!(app.tree.press_text(&mut app.core, "Reload CA"));
    assert!(app.snap().ca_os_trusted);
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::Trusted);
}

#[test]
fn p12_file_picker_and_base64_import_refresh_fingerprint_and_reload_active_vpn() {
    let dir = UiTempDir::new("p12-live-reload");
    let ca2_dir = dir.0.join("ca2");
    let ca3_dir = dir.0.join("ca3");
    let ca2 = Ca::open_in_dir(&ca2_dir).expect("init ca2");
    let ca3 = Ca::open_in_dir(&ca3_dir).expect("init ca3");
    let p12_two = export_p12(&ca2, "pass1234").expect("export ca2 p12");
    let p12_three = export_p12(&ca3, "pass1234").expect("export ca3 p12");

    // Pre-install CA2 into a scratch dir via load_ca_snapshot to know expected fingerprint.
    let fp2 = zniff_core::ca::cert_sha256_fingerprint(ca2.cert_der().as_ref());
    let fp3 = zniff_core::ca::cert_sha256_fingerprint(ca3.cert_der().as_ref());

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );
    let initial_fp = app.snap().ca_fingerprint;
    assert_ne!(initial_fp, fp2);
    assert_ne!(fp2, fp3);

    // Start active LocalMitm passthrough capture, then open .p12 sheet in Settings.
    app.run_on_state(|st| {
        st.vpn_disclosure_accepted.set(true);
        st.start_passthrough_from_guard();
        st.switch_tab(MobileTab::Settings);
    });
    assert!(app.snap().capturing);
    assert!(app.snap().passthrough_all_tls);
    let _ = app.mock.take_commands();

    assert!(app.tree.press_text(&mut app.core, "Import / Export .p12"));
    assert!(app.snap().p12_sheet_open);
    app.run_on_state(|st| st.p12_password.set("pass1234".to_string()));

    // Simulate native Pick .p12 File: native side writes new ca.crt/ca.key into ca_dir & replies trusted=true.
    let _ = import_p12(&dir.0.join("ca"), &p12_two, "pass1234").expect("host writes ca2");
    app.mock
        .push_reply(Ok(serde_json::json!({ "ok": true, "trusted": true })));
    app.mock.push_reply(Ok(serde_json::json!({ "ok": true })));

    assert!(app.tree.press_test_id(&mut app.core, "p12-pick-file"));

    assert_eq!(app.snap().ca_fingerprint, fp2);
    assert!(app.snap().ca_os_trusted);
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::Trusted);
    assert!(!app.snap().p12_sheet_open);
    assert!(app.snap().p12_password.is_empty());
    assert!(app.snap().p12_paste_b64.is_empty());
    assert!(app.tree.has_text("Imported CA & reloaded VPN"));

    let cmds = app.mock.take_commands();
    assert!(matches!(cmds.first(), Some(HostCommand::CaImportP12(_))));
    assert!(matches!(cmds.get(1), Some(HostCommand::VpnStop)));
    assert!(matches!(
        cmds.get(2),
        Some(HostCommand::VpnStart(p)) if p.bypass_text == "*"
    ));

    // Base64 .p12 import shares finish_ca_p12_import: swaps CA3, closes sheet, clears inputs, reloads active VPN.
    let b64_three = encode_base64(&p12_three);
    assert!(app.tree.press_text(&mut app.core, "Import / Export .p12"));
    app.run_on_state(move |st| {
        st.p12_password.set("pass1234".to_string());
        st.p12_paste_b64.set(b64_three);
    });
    app.mock.push_reply(Ok(serde_json::json!({ "ok": true })));
    assert!(app.tree.press_test_id(&mut app.core, "p12-import-b64"));

    assert_eq!(app.snap().ca_fingerprint, fp3);
    assert_eq!(load_ca_snapshot(&dir.0.join("ca")).fingerprint_sha256, fp3);
    assert!(!app.snap().p12_sheet_open);
    assert!(app.snap().p12_password.is_empty());
    assert!(app.snap().p12_paste_b64.is_empty());

    let b64_cmds = app.mock.take_commands();
    assert!(matches!(
        b64_cmds.as_slice(),
        [HostCommand::VpnStop, HostCommand::VpnStart(_)]
    ));
}
