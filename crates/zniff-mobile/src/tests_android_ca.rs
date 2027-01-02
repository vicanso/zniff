use nsh_core::prelude::*;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;

use crate::android_ca_guide_sheet::ANDROID_NSC_SNIPPET;
use crate::ca_manager::{CaStatusKind, TlsProbeState};
use crate::host_bridge::{HostCommand, HostEvent, MockHostBridge};
use crate::state::MobileTab;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

fn android_phone_env() -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: Size {
            width: px(390.0),
            height: px(844.0),
        },
        os: nsh_core::platform::Os::Android,
        idiom: nsh_core::platform::Idiom::Phone,
        horizontal_size_class: Some(SizeClass::Compact),
        reduce_motion: true,
        tab_bar: true,
        ..Default::default()
    }
}

fn android_probe_reply(
    trusted: bool,
    scope: &str,
    detail: &str,
    allow_root: bool,
    helper_info: &str,
) -> serde_json::Value {
    serde_json::json!({
        "handled": true,
        "trusted": trusted,
        "scope": scope,
        "detail": detail,
        "allow_root_ca_helper": allow_root,
        "helper_info": helper_info,
    })
}

#[test]
fn android_ca_probe_platform_updates_user_system_and_untrusted_without_local_probe() {
    let dir = UiTempDir::new("android-ca-probe");
    let mock = MockHostBridge::new();
    // Consume init VpnListApps cleanly.
    mock.push_reply(Ok(
        serde_json::json!({ "supported": true, "full_list": false }),
    ));

    let mut app = MountedMobile::mount_with_host(
        &dir,
        android_phone_env(),
        Some(Lang::En),
        ThemeMode::Light,
        mock,
        None,
    );
    app.run_on_state(|st| {
        st.dismiss_ca_banner();
        st.capturing.set(true);
        st.switch_tab(MobileTab::Settings);
    });
    let _ = app.mock.take_commands();

    assert!(app.snap().ca_guide_supported);
    assert!(app.tree.has_test_id("ca-install-profile"));
    assert!(app.tree.has_text("Install CA Certificate"));
    assert!(!app.tree.has_text("Install CA Profile"));
    assert!(app.tree.has_test_id("ca-android-guide"));

    // 1) Android User CA store (`scope: "user"`, `trusted: true`) while capturing=true skips local TLS probe.
    app.mock.push_reply(Ok(android_probe_reply(
        true,
        "user",
        "Installed in Android user CA store (user:abc)",
        false,
        "Google Play edition uses non-root user CA",
    )));
    let expected_fp = app.snap().ca_fingerprint;
    assert!(app.tree.press_text(&mut app.core, "Verify HTTPS"));
    assert!(app.snap().ca_os_trusted);
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::Trusted);
    assert_eq!(app.snap().ca_guide_scope.as_deref(), Some("user"));
    assert!(!app.snap().ca_guide_allow_root_helper);
    assert_eq!(
        app.snap().tls_probe,
        TlsProbeState::Trusted("Android User CA Store".into())
    );
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::CaProbePlatform(p)] if p.sha256_fingerprint == expected_fp
    ));

    // 2) Android System CA store (`scope: "system"`, `trusted: true`) updates localized label in Zh.
    app.run_on_state(|st| st.set_language(Lang::Zh));
    app.mock.push_reply(Ok(android_probe_reply(
        true,
        "system",
        "Installed in Android system CA store (system:abc)",
        true,
        "Root /apex/com.android.conscrypt/cacerts helper",
    )));
    assert!(app.tree.press_test_id(&mut app.core, "ca-verify-https"));
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::Trusted);
    assert_eq!(app.snap().ca_guide_scope.as_deref(), Some("system"));
    assert!(app.snap().ca_guide_allow_root_helper);
    assert_eq!(
        app.snap().tls_probe,
        TlsProbeState::Trusted("Android 系统证书库（System CA）".into())
    );
    assert!(app.tree.has_text("安装根证书"));
    assert!(app.tree.has_text("Android 证书配置指南"));

    // 3) Probe returns `trusted: false` -> sets NotInstalled + Untrusted(detail).
    app.run_on_state(|st| st.set_language(Lang::En));
    app.mock.push_reply(Ok(android_probe_reply(
        false,
        "none",
        "Not installed in AndroidCAStore",
        false,
        "",
    )));
    assert!(app.tree.press_test_id(&mut app.core, "ca-verify-https"));
    assert!(!app.snap().ca_os_trusted);
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::NotInstalled);
    assert_eq!(
        app.snap().tls_probe,
        TlsProbeState::Untrusted("Not installed in AndroidCAStore".into())
    );
}

#[test]
fn android_ca_guide_play_flavor_renders_nsc_copies_and_omits_conscrypt_apex() {
    let dir = UiTempDir::new("android-ca-play");
    let mock = MockHostBridge::new();
    mock.push_reply(Ok(
        serde_json::json!({ "supported": true, "full_list": false }),
    ));

    let mut app = MountedMobile::mount_with_host(
        &dir,
        android_phone_env(),
        Some(Lang::En),
        ThemeMode::Light,
        mock,
        None,
    );
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    let _ = app.mock.take_commands();

    // Opening guide refreshes via CaProbePlatform with `allow_root_ca_helper: false` (`play` flavor).
    app.mock.push_reply(Ok(android_probe_reply(
        false,
        "none",
        "Not installed in AndroidCAStore",
        false,
        "Google Play edition does not use root helpers",
    )));
    assert!(app.tree.press_test_id(&mut app.core, "ca-android-guide"));

    assert!(app.snap().ca_guide_open);
    assert!(!app.snap().ca_guide_allow_root_helper);
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::CaProbePlatform(_)]
    ));

    // Card 1 (`network_security_config.xml`) present; Card 2 (Conscrypt APEX) strictly omitted.
    assert!(app.tree.has_text_containing("network_security_config.xml"));
    assert!(app.tree.has_text_containing("<debug-overrides>"));
    assert!(
        app.tree
            .has_text_containing("<certificates src=\"user\" />")
    );
    assert!(
        app.tree
            .has_text_containing("android:networkSecurityConfig=\"@xml/network_security_config\"")
    );
    assert!(
        !app.tree
            .has_text_containing("/apex/com.android.conscrypt/cacerts")
    );
    assert!(!app.tree.has_test_id("android-ca-copy-apex"));

    // One-tap Copy writes NSC snippet and flips label to ✓ Copied.
    assert!(app.tree.press_test_id(&mut app.core, "android-ca-copy-nsc"));
    assert_eq!(app.tree.last_clipboard(), Some(ANDROID_NSC_SNIPPET));
    assert!(app.tree.has_text("✓ Copied"));
    assert!(app.tree.has_text("Copied Network Security Config snippet"));
}

#[test]
fn android_ca_guide_github_flavor_renders_conscrypt_apex_copies_and_dismisses_cleanly() {
    let dir = UiTempDir::new("android-ca-github");
    let mock = MockHostBridge::new();
    mock.push_reply(Ok(
        serde_json::json!({ "supported": true, "full_list": true }),
    ));

    let mut app = MountedMobile::mount_with_host(
        &dir,
        android_phone_env(),
        Some(Lang::En),
        ThemeMode::Light,
        mock,
        None,
    );
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    let _ = app.mock.take_commands();

    let apex_script = "CA_CERT='/data/user/0/dev.zniff.app/files/zniff/ca.crt'\nmount -t tmpfs tmpfs /apex/com.android.conscrypt/cacerts";
    app.mock.push_reply(Ok(android_probe_reply(
        true,
        "system",
        "Installed in Android system CA store",
        true,
        apex_script,
    )));
    assert!(app.tree.press_test_id(&mut app.core, "ca-android-guide"));

    assert!(app.snap().ca_guide_open);
    assert!(app.snap().ca_guide_allow_root_helper);
    assert_eq!(app.snap().ca_guide_helper_info, apex_script);
    assert!(app.tree.has_text_containing("network_security_config.xml"));
    assert!(
        app.tree
            .has_text_containing("/apex/com.android.conscrypt/cacerts")
    );
    assert!(app.tree.has_test_id("android-ca-copy-apex"));

    // One-tap Copy on Card 2 copies the helper_info snippet.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "android-ca-copy-apex")
    );
    assert_eq!(app.tree.last_clipboard(), Some(apex_script));
    assert!(app.tree.has_text("Copied System CA helper snippet"));

    // Hardware Back / Esc closes the sheet cleanly; Cancel button also dismisses cleanly.
    app.run_on_state(|st| assert!(st.handle_back_action()));
    assert!(!app.snap().ca_guide_open);

    app.mock.push_reply(Ok(android_probe_reply(
        true,
        "system",
        "Installed in Android system CA store",
        true,
        apex_script,
    )));
    assert!(app.tree.press_test_id(&mut app.core, "ca-android-guide"));
    assert!(app.snap().ca_guide_open);
    assert!(
        app.tree
            .press_test_id(&mut app.core, "android-ca-guide-cancel")
    );
    assert!(!app.snap().ca_guide_open);
}

#[test]
fn ios_mode_keeps_install_profile_omits_android_guide_and_preserves_fallback() {
    let dir = UiTempDir::new("ios-ca-fallback");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    app.run_on_state(|st| {
        st.dismiss_ca_banner();
        st.switch_tab(MobileTab::Settings);
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: false,
            detail: "Needs Full Trust".into(),
        });
    });

    assert!(!app.snap().ca_guide_supported);
    assert!(app.tree.has_text("Install CA Profile"));
    assert!(!app.tree.has_text("Install CA Certificate"));
    assert!(!app.tree.has_test_id("ca-android-guide"));
    assert!(!app.tree.has_text("Android CA Setup Guide"));

    // Host returns {"handled": false} -> preserves offline Verify HTTPS fallback cleanly.
    app.mock
        .push_reply(Ok(serde_json::json!({ "handled": false })));
    assert!(app.tree.press_test_id(&mut app.core, "ca-verify-https"));
    assert_eq!(app.snap().ca_trust_status, CaStatusKind::InstalledUntrusted);
    assert_eq!(
        app.snap().tls_probe,
        TlsProbeState::Untrusted("Enable Full Trust in Certificate Trust Settings".into())
    );
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::CaProbePlatform(_)]
    ));

    // Launch-config override `app_filter_supported = Some(true)` can also exercise Android CA UI on test rigs.
    let override_dir = UiTempDir::new("ios-override-android-ca");
    let mock2 = MockHostBridge::new();
    mock2.push_reply(Ok(
        serde_json::json!({ "supported": true, "full_list": false }),
    ));
    let mut override_app = MountedMobile::mount_with_host(
        &override_dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
        Some(Lang::En),
        ThemeMode::Light,
        mock2,
        Some(true),
    );
    override_app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(override_app.snap().ca_guide_supported);
    assert!(override_app.tree.has_text("Install CA Certificate"));
    assert!(override_app.tree.has_test_id("ca-android-guide"));
}
