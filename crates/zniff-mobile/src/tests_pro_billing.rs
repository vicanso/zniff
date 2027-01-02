//! Headless UI & contract tests for mobile dual-channel Pro monetization:
//! `play` (Google Play Billing v7, zero external buy links/ZNIFF1 keys) vs
//! `github` (14-day trial, offline Ed25519 key activation, and Pro feature gating).

use nsh_core::prelude::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use zniff_core::config::ThemeMode;
use zniff_core::i18n::{Lang, t};
use zniff_core::license::{
    LicenseClaims, LicensePlan, LicenseTier, ProFeature, clock_unix_secs, is_commercial_build,
    sign_test_token,
};
use zniff_core::ring_log::{RingLogConfig, RingLogSink};

use crate::host_bridge::{HostCommand, HostEvent, MobileCaptureMode, MockHostBridge};
use crate::mobile_prefs::{MobilePrefs, load_mobile_prefs, save_mobile_prefs};
use crate::state::MobileTab;
use crate::state_pro::{PLAY_PRODUCT_LIFETIME, PLAY_PRODUCT_YEARLY};
use crate::sync_client::PairedDesktop;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, ProMountOpts, UiTempDir, phone_env};

fn ephemeral_test_kp() -> (Ed25519KeyPair, [u8; 32]) {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("pkcs8");
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("ed25519 kp");
    let pubkey: [u8; 32] = kp.public_key().as_ref().try_into().expect("32-byte pubkey");
    (kp, pubkey)
}

fn play_billing_reply(active: bool, product_id: &str) -> serde_json::Value {
    serde_json::json!({
        "channel": "play",
        "billing_supported": true,
        "active": active,
        "product_id": product_id,
        "formatted_price_yearly": "$19.99/yr",
        "formatted_price_lifetime": "$49.99",
    })
}

#[test]
fn play_channel_hides_offline_keys_handles_pending_and_unlocks_on_purchase_or_restore() {
    for lang in [Lang::En, Lang::Zh] {
        let dir = UiTempDir::new("pro-play");
        let ca_dir = dir.0.join("ca");
        let (kp, pubkey) = ephemeral_test_kp();
        let now = clock_unix_secs();
        let offline_tok = sign_test_token(
            &LicenseClaims {
                license_id: "LIC-PLAY-IGNORED".into(),
                email: "ignored@vicanso.dev".into(),
                plan: LicensePlan::ProLifetime,
                issued_at: now.saturating_sub(60),
                expires_at: None,
                updates_until: None,
                seats: 1,
            },
            &kp,
        );
        save_mobile_prefs(
            &ca_dir,
            &MobilePrefs {
                trial_started_at: 1, // Expired trial -> must stay Free on Play despite offline key.
                license_key: offline_tok,
                ..Default::default()
            },
        )
        .expect("save prefs");

        let mock = MockHostBridge::new();
        // Order of startup calls when app_filter_supported=true & channel=play:
        // 1) VpnListApps, 2) BillingStatus
        mock.push_reply(Ok(serde_json::json!({
            "supported": true,
            "full_list": false,
            "apps": [],
            "selected_packages": []
        })));
        mock.push_reply(Ok(play_billing_reply(false, "")));

        let mut app = MountedMobile::mount_with_pro(
            &dir,
            phone_env(Size {
                width: px(390.0),
                height: px(844.0),
            }),
            Some(lang),
            ThemeMode::Light,
            mock,
            ProMountOpts {
                app_filter_supported: Some(true),
                distribution_channel: Some("play".to_string()),
                license_pubkey: Some(pubkey),
                commercial_enabled: true,
            },
        );
        app.run_on_state(|st| st.switch_tab(MobileTab::Settings));

        // Strict Play isolation: zero ZNIFF1 key input, zero external checkout URLs.
        assert!(!app.tree.has_test_id("mobile-license-key-input"));
        assert!(!app.tree.has_test_id("mobile-license-activate"));
        assert!(!app.tree.has_test_id("mobile-pro-buy-link"));
        assert!(!app.tree.has_text_containing("zniff.dev/pricing"));
        assert!(app.tree.has_test_id("mobile-play-buy-yearly"));
        assert!(app.tree.has_test_id("mobile-play-buy-lifetime"));
        assert!(app.tree.has_test_id("mobile-play-restore"));
        assert!(app.tree.has_text(t(lang, "基础免费版", "Free Edition")));
        assert!(app.tree.has_text("$19.99/yr"));
        assert!(app.tree.has_text("$49.99"));
        app.run_on_state(|st| assert!(!st.allows_pro_feature(ProFeature::RulesAndMock)));

        // Pending purchase must NEVER grant entitlement.
        let _ = app.mock.take_commands();
        app.mock.push_reply(Ok(play_billing_reply(false, "")));
        assert!(
            app.tree
                .press_test_id(&mut app.core, "mobile-play-buy-yearly")
        );
        assert!(matches!(
            app.mock.take_commands().as_slice(),
            [HostCommand::BillingPurchase(p)] if p.product_id == PLAY_PRODUCT_YEARLY
        ));
        assert!(app.tree.has_text(t(lang, "基础免费版", "Free Edition")));
        app.run_on_state(|st| assert!(!st.allows_pro_feature(ProFeature::RulesAndMock)));

        // Restore purchases returning verified lifetime purchase unlocks Pro.
        app.mock
            .push_reply(Ok(play_billing_reply(true, PLAY_PRODUCT_LIFETIME)));
        assert!(app.tree.press_test_id(&mut app.core, "mobile-play-restore"));
        assert!(matches!(
            app.mock.take_commands().as_slice(),
            [HostCommand::BillingRestore]
        ));
        assert!(app.tree.has_text(t(lang, "Pro 已激活", "Pro Active")));
        app.run_on_state(|st| {
            assert!(st.allows_pro_feature(ProFeature::RulesAndMock));
            assert!(st.allows_pro_feature(ProFeature::TransparentProxy));
            assert!(st.allows_pro_feature(ProFeature::DesktopBridge));
        });

        // Host revocation / expiry via BillingUpdated event reverts to Free on expired trial.
        app.run_on_state(|st| {
            st.apply_host_event(HostEvent::BillingUpdated {
                channel: "play".into(),
                billing_supported: true,
                active: false,
                product_id: String::new(),
                formatted_price_yearly: "$19.99/yr".into(),
                formatted_price_lifetime: "$49.99".into(),
            });
            assert_eq!(
                st.pro.license_summary.get_untracked().tier,
                LicenseTier::Free
            );
        });
    }
}

#[test]
fn github_channel_fresh_trial_and_expired_gates_plus_offline_ed25519_unlock_and_free_core() {
    let dir_trial = UiTempDir::new("pro-trial");
    let mut trial_app = MountedMobile::mount_with_pro(
        &dir_trial,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
        Some(Lang::En),
        ThemeMode::Light,
        MockHostBridge::new(),
        ProMountOpts {
            commercial_enabled: true,
            ..Default::default()
        },
    );
    trial_app.run_on_state(|st| {
        st.switch_tab(MobileTab::Settings);
        assert_eq!(
            st.pro.license_summary.get_untracked().tier,
            LicenseTier::ProTrial
        );
        assert!(st.allows_pro_feature(ProFeature::RulesAndMock));
        assert!(st.allows_pro_feature(ProFeature::TransparentProxy));
        assert!(st.allows_pro_feature(ProFeature::DesktopBridge));
    });
    assert!(
        trial_app
            .tree
            .has_tabular_nums_for_text_containing("d left")
    );
    drop(trial_app);

    let (kp, pubkey) = ephemeral_test_kp();
    let now = clock_unix_secs();
    let token = sign_test_token(
        &LicenseClaims {
            license_id: "LIC-MOB-01".into(),
            email: "mobile@vicanso.dev".into(),
            plan: LicensePlan::ProLifetime,
            issued_at: now.saturating_sub(60),
            expires_at: None,
            updates_until: Some(now.saturating_add(180 * 86_400)),
            seats: 2,
        },
        &kp,
    );

    for lang in [Lang::En, Lang::Zh] {
        let dir = UiTempDir::new("pro-github-expired");
        let ca_dir = dir.0.join("ca");
        save_mobile_prefs(
            &ca_dir,
            &MobilePrefs {
                trial_started_at: 1, // Expired trial -> Free Edition
                paired: Some(PairedDesktop {
                    desktop_id: "desk-1".into(),
                    desktop_name: "Mac Studio".into(),
                    host: "127.0.0.1".into(),
                    control_port: 8080,
                    base_url: "http://127.0.0.1:8080".into(),
                    proxy_port: 8877,
                    device_id: "dev-1".into(),
                    device_token: "tok-1".into(),
                    ca_fingerprint: String::new(),
                    mode: MobileCaptureMode::LocalMitm,
                    candidate_hosts: vec!["127.0.0.1".into()],
                }),
                ..Default::default()
            },
        )
        .expect("save expired prefs");

        let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
        let flow_id = write_sample_ring_flow(
            &sink,
            "api.vicanso.dev",
            "/v1/health",
            200,
            b"",
            br#"{"status":"ok"}"#,
        );

        let mock = MockHostBridge::new();
        mock.push_reply(Ok(serde_json::json!({
            "supported": true,
            "full_list": true,
            "apps": [],
            "selected_packages": []
        })));
        let mut app = MountedMobile::mount_with_pro(
            &dir,
            phone_env(Size {
                width: px(390.0),
                height: px(844.0),
            }),
            Some(lang),
            ThemeMode::Light,
            mock,
            ProMountOpts {
                app_filter_supported: Some(true),
                distribution_channel: Some("github".to_string()),
                license_pubkey: Some(pubkey),
                commercial_enabled: true,
            },
        );

        // Core features stay 100% functional in Free: filtering, flow detail, single replay, HAR export.
        assert!(app.tree.has_text("api.vicanso.dev"));
        app.run_on_state(move |st| {
            st.open_filter_sheet();
            assert!(st.filter_sheet_open.get_untracked());
            st.clear_filter_and_close_sheet();
            st.select_flow(flow_id, true);
            assert!(st.detail_flow.with_untracked(Option::is_some));
            st.open_replay_for_flow(flow_id);
            assert!(st.replay_open.get_untracked());
            st.replay_open.set(false);
            st.pop_detail_route();
            st.export_har_via_host();
        });
        assert!(
            app.mock
                .take_commands()
                .iter()
                .any(|c| matches!(c, HostCommand::ShareExportHar(_)))
        );

        // Pro features gate cleanly & navigate user to Settings (Pro section).
        app.run_on_state(|st| {
            st.switch_tab(MobileTab::Rules);
            st.open_new_rule_group();
            assert!(!st.rule_group_sheet.open.get_untracked());
            assert_eq!(st.active_tab.get_untracked(), MobileTab::Settings);

            st.open_app_filter_sheet();
            assert!(!st.app_filter.open.get_untracked());

            st.switch_tab(MobileTab::Sync);
            st.switch_capture_mode(MobileCaptureMode::DesktopBridge);
            assert_eq!(
                st.capture_mode.get_untracked(),
                MobileCaptureMode::LocalMitm
            );
            assert_eq!(st.active_tab.get_untracked(), MobileTab::Settings);
        });

        assert!(app.tree.has_test_id("mobile-pro-buy-link"));
        assert!(app.tree.has_text(t(lang, "基础免费版", "Free Edition")));

        // Bad key rejected cleanly without unlocking.
        assert!(app.tree.set_input_text_by_test_id(
            &mut app.core,
            "mobile-license-key-input",
            "ZNIFF1.bad.sig"
        ));
        assert!(
            app.tree
                .press_test_id(&mut app.core, "mobile-license-activate")
        );
        assert!(app.tree.has_test_id("mobile-license-error"));
        assert!(app.tree.has_text(t(lang, "基础免费版", "Free Edition")));

        // Real Ed25519 key activates Pro offline, persists to disk, and unlocks Pro gates.
        assert!(app.tree.set_input_text_by_test_id(
            &mut app.core,
            "mobile-license-key-input",
            &token
        ));
        assert!(
            app.tree
                .press_test_id(&mut app.core, "mobile-license-activate")
        );
        assert!(app.tree.has_text(t(lang, "Pro 已激活", "Pro Active")));
        assert!(app.tree.has_text("mobile@vicanso.dev"));
        assert!(app.tree.has_text("LIC-MOB-01"));
        assert_eq!(load_mobile_prefs(&ca_dir).license_key, token);

        app.run_on_state(|st| {
            assert!(st.allows_pro_feature(ProFeature::RulesAndMock));
            assert!(st.allows_pro_feature(ProFeature::TransparentProxy));
            assert!(st.allows_pro_feature(ProFeature::DesktopBridge));
        });

        // Two-step destructive deactivation via native alert_dialog reverts cleanly to Free.
        assert!(
            app.tree
                .press_test_id(&mut app.core, "mobile-pro-deactivate")
        );
        assert!(app.tree.has_dialog_titled(t(
            lang,
            "移除此设备许可证？",
            "Deactivate this device?"
        )));
        assert!(
            app.tree
                .press_dialog_button(&mut app.core, t(lang, "移除", "Deactivate"))
        );
        assert!(app.tree.has_text(t(lang, "基础免费版", "Free Edition")));
        assert!(!app.tree.has_text("mobile@vicanso.dev"));
        assert!(load_mobile_prefs(&ca_dir).license_key.is_empty());
    }
}

#[test]
fn default_free_mode_hides_pro_ui_skips_billing_and_keeps_all_features_unrestricted() {
    if !is_commercial_build() {
        let fresh_dir = UiTempDir::new("pro-free-fresh");
        let mut fresh_app = MountedMobile::mount(
            &fresh_dir,
            phone_env(Size {
                width: px(390.0),
                height: px(844.0),
            }),
        );
        assert_eq!(
            load_mobile_prefs(&fresh_dir.0.join("ca")).trial_started_at,
            0
        );
        fresh_app.run_on_state(|st| {
            assert_eq!(
                st.pro.license_summary.get_untracked().tier,
                LicenseTier::ProLicensed
            );
        });
    }
    let free_helper_dir = UiTempDir::new("pro-free-helper");
    assert_eq!(
        crate::mobile_prefs::load_mobile_prefs_with_commercial(
            &free_helper_dir.0.join("ca"),
            false
        )
        .trial_started_at,
        0
    );

    let (_, pubkey) = ephemeral_test_kp();
    for channel in ["play", "github"] {
        for lang in [Lang::En, Lang::Zh] {
            let dir = UiTempDir::new(&format!("pro-free-{channel}"));
            let ca_dir = dir.0.join("ca");
            save_mobile_prefs(
                &ca_dir,
                &MobilePrefs {
                    trial_started_at: 1,
                    paired: Some(PairedDesktop {
                        desktop_id: "desk-1".into(),
                        desktop_name: "Mac Studio".into(),
                        host: "127.0.0.1".into(),
                        control_port: 8080,
                        base_url: "http://127.0.0.1:8080".into(),
                        proxy_port: 8877,
                        device_id: "dev-1".into(),
                        device_token: "tok-1".into(),
                        ca_fingerprint: String::new(),
                        mode: MobileCaptureMode::LocalMitm,
                        candidate_hosts: vec!["127.0.0.1".into()],
                    }),
                    ..Default::default()
                },
            )
            .expect("save prefs");

            let mock = MockHostBridge::new();
            mock.push_reply(Ok(serde_json::json!({
                "supported": true,
                "full_list": channel == "github",
                "apps": [],
                "selected_packages": []
            })));
            let mut app = MountedMobile::mount_with_pro(
                &dir,
                phone_env(Size {
                    width: px(390.0),
                    height: px(844.0),
                }),
                Some(lang),
                ThemeMode::Light,
                mock,
                ProMountOpts {
                    app_filter_supported: Some(true),
                    distribution_channel: Some(channel.to_string()),
                    license_pubkey: Some(pubkey),
                    commercial_enabled: false,
                },
            );

            assert!(
                !app.mock
                    .take_commands()
                    .iter()
                    .any(|c| matches!(c, HostCommand::BillingStatus))
            );

            app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
            for id in [
                "mobile-license-key-input",
                "mobile-license-activate",
                "mobile-pro-buy-link",
                "mobile-play-buy-yearly",
                "mobile-play-buy-lifetime",
                "mobile-play-restore",
            ] {
                assert!(!app.tree.has_test_id(id), "unexpected test_id {id}");
            }
            assert!(!app.tree.has_text_containing("ZNIFF1"));
            assert!(!app.tree.has_text(t(lang, "基础免费版", "Free Edition")));
            assert!(!app.tree.has_text(t(lang, "Pro 已激活", "Pro Active")));

            app.run_on_state(|st| {
                assert_eq!(
                    st.pro.license_summary.get_untracked().tier,
                    LicenseTier::ProLicensed
                );
                for feat in [
                    ProFeature::RulesAndMock,
                    ProFeature::Breakpoints,
                    ProFeature::Scripts,
                    ProFeature::TransparentProxy,
                    ProFeature::AdvancedExport,
                    ProFeature::McpServer,
                    ProFeature::DesktopBridge,
                ] {
                    assert!(st.allows_pro_feature(feat));
                    assert!(st.require_pro_feature(feat));
                }

                st.switch_tab(MobileTab::Rules);
                st.open_new_rule_group();
                assert!(st.rule_group_sheet.open.get_untracked());
                assert_eq!(st.active_tab.get_untracked(), MobileTab::Rules);

                st.open_app_filter_sheet();
                assert!(st.app_filter.open.get_untracked());

                st.switch_tab(MobileTab::Sync);
                st.switch_capture_mode(MobileCaptureMode::DesktopBridge);
                assert_eq!(
                    st.capture_mode.get_untracked(),
                    MobileCaptureMode::DesktopBridge
                );
                assert_eq!(st.active_tab.get_untracked(), MobileTab::Sync);
            });
        }
    }
}
