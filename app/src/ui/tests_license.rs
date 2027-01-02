//! Headless UI tests for 14-day trial, offline Ed25519 license activation,
//! Pro feature gating, 3.5s two-click deactivation, and release maintenance warning.

use std::cell::{Cell, RefCell};

use nsh_core::{EventKind, Size, ViewKind};
use ring::signature::{Ed25519KeyPair, KeyPair};

use super::tests_v05::{
    HeadlessTree, lock_shared_data_dir, make_ca_signals, make_compose, make_controls,
    make_profiles, make_rule_draft, make_seq_builder, mount_reduced, provide_base_contexts,
};
use super::*;

thread_local! {
    static TEST_LANG: Cell<Lang> = const { Cell::new(Lang::En) };
    static TEST_COMMERCIAL: Cell<bool> = const { Cell::new(true) };
    static TEST_EXPIRED: Cell<bool> = const { Cell::new(true) };
    static TEST_PUBKEY: Cell<[u8; 32]> = const { Cell::new(license::DEFAULT_PUBLIC_KEY) };
    static TEST_MAINTENANCE_VER: RefCell<Option<String>> = const { RefCell::new(None) };
    static LAST_CONTROLS: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
}

fn ephemeral_test_keypair() -> (Ed25519KeyPair, [u8; 32]) {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("ephemeral ed25519 pkcs8");
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse ephemeral kp");
    let pubkey: [u8; 32] = kp.public_key().as_ref().try_into().expect("32-byte pubkey");
    (kp, pubkey)
}

fn make_license_test_state(tag: &str) -> (Arc<Controls>, ProfileSignals) {
    let controls = make_controls(tag);
    let profiles = make_profiles();
    let commercial = TEST_COMMERCIAL.with(Cell::get);
    let pubkey = TEST_PUBKEY.with(Cell::get);
    let trial_started = if TEST_EXPIRED.with(Cell::get) { 1 } else { 0 };
    *controls.commercial_enabled.lock().unwrap() = commercial;
    profiles.commercial_enabled.set(commercial);
    *controls.license_pubkey.lock().unwrap() = pubkey;
    *controls.trial_started_at.lock().unwrap() = trial_started;
    let mut summary = if commercial {
        license::evaluate_license_with_pubkey(
            trial_started,
            "",
            license::clock_unix_secs(),
            &pubkey,
        )
    } else {
        license::LicenseSummary::unrestricted()
    };
    if let Some(ver) = TEST_MAINTENANCE_VER.with(|v| v.borrow().clone()) {
        summary.tier = license::LicenseTier::ProLicensed;
        summary.updates_until = Some(1_700_000_000);
        summary = summary.with_release_check(&ver, Some("2026-06-01T00:00:00Z"));
    }
    *controls.license.lock().unwrap() = summary.clone();
    profiles.license.set(summary);
    profiles.rules_on.set(false);
    profiles.breaks_on.set(false);
    controls.hub.set_rules_enabled(false);
    controls.hub.set_breaks_enabled(false);
    LAST_CONTROLS.with(|c| *c.borrow_mut() = Some(controls.clone()));
    (controls, profiles)
}

fn find_input_by_label(tree: &HeadlessTree, label: &str) -> nsh_core::NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| {
            tree.kinds.get(id) == Some(&ViewKind::Input)
                && tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label)
        })
        .unwrap_or_else(|| panic!("missing text input labeled `{label}`"))
}

#[component]
fn LicenseSettingsHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let (controls, profiles) = make_license_test_state("license-settings");
    provide_context(profiles);
    profiles.settings_tab.set(SettingsTab::License);
    let open_scripts_ctrl = controls.clone();
    let props = SettingsWindowProps {
        profiles,
        controls,
        ca_ui: make_ca_signals(false),
        running: signal(false),
        listen: signal(String::new()),
        proxy_on: signal(false),
        port_text: signal("8878".into()),
        listen_all: signal(false),
        pretty: signal(true),
        seq_builder: make_seq_builder(),
        rows: signal(Vec::new()),
        compose: make_compose(),
        selected: signal(None),
        shown_phase: signal(Phase::Empty),
        update_state: signal(UpdateState::default()),
        install_ca: Rc::new(|| {}),
        remove_ca: Rc::new(|| {}),
        toggle_proxy: Rc::new(|| {}),
    };
    view()
        .w(px(740.0))
        .h(px(640.0))
        .flex_col()
        .child(settings_shell(props, false))
        .child(
            button()
                .on_press(move |_: &()| {
                    open_scripts_window(profiles, None, &open_scripts_ctrl);
                })
                .child("PROBE_OPEN_SCRIPTS"),
        )
        .child(text(move || {
            SharedString::from(format!(
                "SCRIPTS_OPEN={}|TIER={:?}",
                profiles.scripts_open.get(),
                profiles.license.get().tier,
            ))
        }))
}

#[component]
fn RulesGateHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let (controls, profiles) = make_license_test_state("license-rules-gate");
    provide_context(profiles);
    let draft = make_rule_draft();
    let c_scripts = controls.clone();
    let c_pcap = controls.clone();
    let c_openapi = controls.clone();
    let c_all = controls.clone();
    view()
        .w(px(720.0))
        .h(px(720.0))
        .flex_col()
        .child(rules_panel(profiles, controls, draft))
        .child(
            ui_row()
                .child(
                    button()
                        .on_press(move |_: &()| open_scripts_window(profiles, None, &c_scripts))
                        .child("GATE_OPEN_SCRIPTS"),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            export_pcap_file(c_pcap.clone(), Some(profiles), "")
                        })
                        .child("GATE_EXPORT_PCAP"),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            export_openapi_file(c_openapi.clone(), Some(profiles), "", false)
                        })
                        .child("GATE_EXPORT_OPENAPI"),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            for feature in [
                                license::ProFeature::RulesAndMock,
                                license::ProFeature::Breakpoints,
                                license::ProFeature::Scripts,
                                license::ProFeature::TransparentProxy,
                                license::ProFeature::AdvancedExport,
                                license::ProFeature::McpServer,
                                license::ProFeature::DesktopBridge,
                            ] {
                                assert!(
                                    require_pro_feature(&c_all, profiles, feature),
                                    "expected {feature:?} unrestricted via require_pro_feature"
                                );
                                assert!(
                                    require_pro_feature_opt(&c_all, None, feature),
                                    "expected {feature:?} unrestricted via require_pro_feature_opt"
                                );
                            }
                            assert!(!profiles.settings_open.get_untracked());
                            assert!(matches!(*c_all.status.lock().unwrap(), StatusMsg::Idle));
                        })
                        .child("GATE_CHECK_ALL_PRO"),
                ),
        )
        .child(text(move || {
            SharedString::from(format!(
                "RULES={}|BREAKS={}|SETTINGS={}|TAB={:?}|SCRIPTS={}",
                profiles.rules_on.get(),
                profiles.breaks_on.get(),
                profiles.settings_open.get(),
                profiles.settings_tab.get(),
                profiles.scripts_open.get(),
            ))
        }))
}

#[test]
fn license_expired_trial_rejects_bad_key_and_gates_pro_features() {
    let _guard = lock_shared_data_dir();
    TEST_COMMERCIAL.set(true);
    TEST_EXPIRED.set(true);
    TEST_PUBKEY.set(license::DEFAULT_PUBLIC_KEY);
    TEST_MAINTENANCE_VER.with(|v| *v.borrow_mut() = None);

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);

        // 1. Rules & Breakpoints switches, Scripts, PCAP, and OpenAPI gate cleanly on expired trial.
        let (mut r_core, mut r_tree) =
            mount_reduced::<RulesGateHarness>(Size::new(px(720.0), px(720.0)));
        let controls = LAST_CONTROLS.with(|c| c.borrow().clone()).unwrap();

        assert!(r_tree.press_text(&mut r_core, t(lang, "启用", "Enabled")));
        assert!(
            r_tree.has_text("RULES=false|BREAKS=false|SETTINGS=true|TAB=License|SCRIPTS=false")
        );
        assert!(matches!(
            *controls.status.lock().unwrap(),
            StatusMsg::ProFeatureRequiresLicense(license::ProFeature::RulesAndMock)
        ));

        assert!(r_tree.press_text(&mut r_core, t(lang, "断点", "Breaks")));
        assert!(
            r_tree.has_text("RULES=false|BREAKS=false|SETTINGS=true|TAB=License|SCRIPTS=false")
        );
        assert!(matches!(
            *controls.status.lock().unwrap(),
            StatusMsg::ProFeatureRequiresLicense(license::ProFeature::Breakpoints)
        ));

        assert!(r_tree.press_text(&mut r_core, "GATE_OPEN_SCRIPTS"));
        assert!(
            r_tree.has_text("RULES=false|BREAKS=false|SETTINGS=true|TAB=License|SCRIPTS=false")
        );
        assert!(matches!(
            *controls.status.lock().unwrap(),
            StatusMsg::ProFeatureRequiresLicense(license::ProFeature::Scripts)
        ));

        assert!(r_tree.press_text(&mut r_core, "GATE_EXPORT_PCAP"));
        assert!(matches!(
            *controls.status.lock().unwrap(),
            StatusMsg::ProFeatureRequiresLicense(license::ProFeature::AdvancedExport)
        ));

        assert!(r_tree.press_text(&mut r_core, "GATE_EXPORT_OPENAPI"));
        assert!(matches!(
            *controls.status.lock().unwrap(),
            StatusMsg::ProFeatureRequiresLicense(license::ProFeature::AdvancedExport)
        ));

        // 2. License settings tab renders Free Edition and surfaces signature failure on bad key.
        let (mut s_core, mut s_tree) =
            mount_reduced::<LicenseSettingsHarness>(Size::new(px(740.0), px(640.0)));
        assert!(s_tree.has_text(t(lang, "基础免费版", "Free Edition")));
        let key_input =
            find_input_by_label(&s_tree, t(lang, "离线许可证密钥", "Offline License Key"));
        s_tree.set_input_text(
            &mut s_core,
            key_input,
            EventKind::ChangeText,
            "ZNIFF1.invalid.sig",
            1,
        );
        assert!(s_tree.press_text(&mut s_core, t(lang, "激活", "Activate")));
        assert!(s_tree.has_text_containing("Malformed") || s_tree.has_text_containing("Invalid"));
        assert!(s_tree.has_text(t(lang, "基础免费版", "Free Edition")));
    }
}

#[test]
fn license_ephemeral_activation_unlocks_pro_and_requires_two_click_deactivate() {
    let _guard = lock_shared_data_dir();
    TEST_COMMERCIAL.set(true);
    let (kp, pubkey) = ephemeral_test_keypair();
    let _pubkey_guard = license::override_test_public_key(pubkey);
    TEST_EXPIRED.set(true);
    TEST_PUBKEY.set(pubkey);
    TEST_MAINTENANCE_VER.with(|v| *v.borrow_mut() = None);

    let now = license::clock_unix_secs();
    let claims = license::LicenseClaims {
        license_id: "LIC-VICANSO-01".into(),
        email: "dev@vicanso.dev".into(),
        plan: license::LicensePlan::ProLifetime,
        issued_at: now.saturating_sub(60),
        expires_at: None,
        updates_until: Some(now.saturating_add(365 * 86_400)),
        seats: 3,
    };
    let token = license::sign_test_token(&claims, &kp);
    let expected_date = license::format_unix_date_utc(claims.updates_until.unwrap());

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut s_core, mut s_tree) =
            mount_reduced::<LicenseSettingsHarness>(Size::new(px(740.0), px(640.0)));
        let controls = LAST_CONTROLS.with(|c| c.borrow().clone()).unwrap();

        let key_input =
            find_input_by_label(&s_tree, t(lang, "离线许可证密钥", "Offline License Key"));
        s_tree.set_input_text(&mut s_core, key_input, EventKind::ChangeText, &token, 1);
        assert!(s_tree.press_text(&mut s_core, t(lang, "激活", "Activate")));

        assert_eq!(
            controls.license.lock().unwrap().tier,
            license::LicenseTier::ProLicensed
        );
        assert_eq!(controls_runtime::saved_config().license_key, token);
        assert!(s_tree.has_text("SCRIPTS_OPEN=false|TIER=ProLicensed"));
        assert!(s_tree.has_text(t(lang, "Pro 已激活", "Pro Active")));
        assert!(s_tree.has_text("dev@vicanso.dev"));
        assert!(s_tree.has_text("LIC-VICANSO-01"));
        assert!(s_tree.has_text(&expected_date));

        // Pro actions unlock once licensed.
        assert!(s_tree.press_text(&mut s_core, "PROBE_OPEN_SCRIPTS"));
        assert!(s_tree.has_text("SCRIPTS_OPEN=true|TIER=ProLicensed"));

        // First click arms two-step deactivation without revoking active Pro license.
        assert!(s_tree.press_text(&mut s_core, t(lang, "移除此设备许可证", "Deactivate")));
        assert_eq!(
            controls.license.lock().unwrap().tier,
            license::LicenseTier::ProLicensed
        );
        assert!(s_tree.has_text(t(lang, "再次点击确认移除", "Confirm deactivate")));

        // Second click completes deactivation back to Free Edition.
        assert!(s_tree.press_text(
            &mut s_core,
            t(lang, "再次点击确认移除", "Confirm deactivate")
        ));
        assert_eq!(
            controls.license.lock().unwrap().tier,
            license::LicenseTier::Free
        );
        assert!(controls_runtime::saved_config().license_key.is_empty());
        assert!(s_tree.has_text(t(lang, "基础免费版", "Free Edition")));
        assert!(!s_tree.has_text("dev@vicanso.dev"));
    }
}

#[test]
fn updates_tab_displays_maintenance_warning_when_release_exceeds_updates_until() {
    let _guard = lock_shared_data_dir();
    TEST_COMMERCIAL.set(true);
    TEST_EXPIRED.set(true);
    TEST_PUBKEY.set(license::DEFAULT_PUBLIC_KEY);
    TEST_MAINTENANCE_VER.with(|v| *v.borrow_mut() = Some("9.9.9".into()));

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<LicenseSettingsHarness>(Size::new(px(740.0), px(640.0)));
        assert!(tree.press_text(&mut core, t(lang, "更新", "Updates")));
        assert!(tree.has_text_containing("9.9.9"));
    }

    TEST_MAINTENANCE_VER.with(|v| *v.borrow_mut() = None);
}

#[test]
fn default_free_mode_unlocks_all_pro_features_hides_license_tab_and_skips_trial() {
    let _guard = lock_shared_data_dir();
    let fresh_dir = std::env::temp_dir().join(format!("zniff-free-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fresh_dir);
    let loaded = config::load_mode(&fresh_dir, false);
    if !license::is_commercial_build() {
        assert_eq!(loaded.trial_started_at, 0);
    }
    let _ = std::fs::remove_dir_all(&fresh_dir);

    TEST_COMMERCIAL.set(false);
    TEST_EXPIRED.set(true);
    TEST_PUBKEY.set(license::DEFAULT_PUBLIC_KEY);
    TEST_MAINTENANCE_VER.with(|v| *v.borrow_mut() = Some("9.9.9".into()));

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut r_core, mut r_tree) =
            mount_reduced::<RulesGateHarness>(Size::new(px(720.0), px(720.0)));
        assert!(r_tree.press_text(&mut r_core, "GATE_CHECK_ALL_PRO"));

        let controls = LAST_CONTROLS.with(|c| c.borrow().clone()).unwrap();
        assert!(require_pro_feature_opt(
            &controls,
            None,
            license::ProFeature::McpServer
        ));
        assert!(matches!(*controls.status.lock().unwrap(), StatusMsg::Idle));

        assert!(r_tree.press_text(&mut r_core, t(lang, "启用", "Enabled")));
        assert!(r_tree.press_text(&mut r_core, t(lang, "断点", "Breaks")));
        assert!(r_tree.press_text(&mut r_core, "GATE_OPEN_SCRIPTS"));
        assert!(
            r_tree.has_text("RULES=true|BREAKS=true|SETTINGS=false|TAB=General|SCRIPTS=true"),
            "{:?}",
            r_tree.all_live_texts()
        );

        let (mut s_core, mut s_tree) =
            mount_reduced::<LicenseSettingsHarness>(Size::new(px(740.0), px(640.0)));
        assert!(!s_tree.has_text(t(lang, "许可证", "License")));
        assert!(s_tree.has_text_containing(t(lang, "外观与语言", "Appearance & Language")));
        assert!(s_tree.press_text(&mut s_core, t(lang, "更新", "Updates")));
        assert!(!s_tree.has_text_containing("9.9.9"));
    }

    TEST_MAINTENANCE_VER.with(|v| *v.borrow_mut() = None);
    TEST_COMMERCIAL.set(true);
}
