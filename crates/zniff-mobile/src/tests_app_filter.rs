use nsh_core::prelude::*;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;

use crate::host_bridge::{HostCommand, HostEvent, MobileCaptureMode, MockHostBridge};
use crate::state::MobileTab;
use crate::state_app_filter::is_valid_android_package_id;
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

fn github_list_reply(selected: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "supported": true,
        "full_list": true,
        "apps": [
            { "package_name": "com.vicanso.dev.demo", "display_name": "Zniff Demo", "is_system": false },
            { "package_name": "api.vicanso.dev.client", "display_name": "API Client", "is_system": false },
            { "package_name": "com.android.systemui", "display_name": "System UI", "is_system": true }
        ],
        "selected_packages": selected,
    })
}

fn play_list_reply(selected: &[&str]) -> serde_json::Value {
    let apps: Vec<_> = selected
        .iter()
        .map(|pkg| {
            serde_json::json!({
                "package_name": pkg,
                "display_name": pkg,
                "is_system": false
            })
        })
        .collect();
    serde_json::json!({
        "supported": true,
        "full_list": false,
        "apps": apps,
        "selected_packages": selected,
    })
}

#[test]
fn android_package_id_validation_and_platform_visibility() {
    assert!(is_valid_android_package_id("com.vicanso.dev.demo"));
    assert!(is_valid_android_package_id("a.b_2"));
    assert!(!is_valid_android_package_id(""));
    assert!(!is_valid_android_package_id("single"));
    assert!(!is_valid_android_package_id("com..demo"));
    assert!(!is_valid_android_package_id("com.1invalid"));
    assert!(!is_valid_android_package_id("com.vicanso-dev.demo"));
    assert!(!is_valid_android_package_id("com.vicanso.dev."));

    // iOS omits Target Apps row by default.
    let ios_dir = UiTempDir::new("app-filter-ios-hidden");
    let mut ios_app = MountedMobile::mount(
        &ios_dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    ios_app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(!ios_app.snap().app_filter_supported);
    assert!(!ios_app.tree.has_test_id("settings-target-apps"));
    assert!(!ios_app.tree.has_text("Target Apps"));
}

#[test]
fn github_flavor_search_hide_system_multiselect_save_and_reset_all() {
    let dir = UiTempDir::new("app-filter-github");
    let mock = MockHostBridge::new();
    // Cold-start init sync shows pre-existing 1 selected app on Settings row.
    mock.push_reply(Ok(github_list_reply(&["com.vicanso.dev.demo"])));

    let mut app = MountedMobile::mount_with_host(
        &dir,
        android_phone_env(),
        Some(Lang::En),
        ThemeMode::Light,
        mock,
        None,
    );
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.snap().app_filter_supported);
    assert!(app.snap().app_filter_full_list);
    assert!(app.tree.has_test_id("settings-target-apps"));
    assert!(app.tree.has_text("1 Selected"));
    assert!(app.tree.has_tabular_nums_for_text_containing("1 Selected"));

    let _ = app.mock.take_commands();
    // Dirty transient fields before opening to ensure open_app_filter_sheet resets them cleanly.
    app.run_on_state(|st| {
        st.app_filter.search_query.set("stale-query".into());
        st.app_filter.hide_system.set(false);
    });
    app.mock
        .push_reply(Ok(github_list_reply(&["com.vicanso.dev.demo"])));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "settings-target-apps")
    );

    assert!(app.snap().app_filter_open);
    assert!(app.snap().app_filter_search.is_empty());
    assert!(app.snap().app_filter_hide_system);
    assert_eq!(app.snap().app_filter_draft, vec!["com.vicanso.dev.demo"]);
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::VpnListApps]
    ));

    // System UI hidden while hide_system == true; toggling switch reveals it.
    assert!(app.tree.has_text("Zniff Demo"));
    assert!(app.tree.has_text("API Client"));
    assert!(!app.tree.has_text("System UI"));

    assert!(
        app.tree
            .press_test_id(&mut app.core, "app-filter-hide-system")
    );
    assert!(!app.snap().app_filter_hide_system);
    assert!(app.tree.has_text("System UI"));

    // Search narrows down to API Client, then clear search and select API Client + System UI.
    assert!(
        app.tree
            .set_input_text_by_test_id(&mut app.core, "app-filter-search", "API")
    );
    assert!(app.tree.has_text("API Client"));
    assert!(!app.tree.has_text("Zniff Demo"));
    assert!(!app.tree.has_text("System UI"));

    assert!(
        app.tree
            .press_test_id(&mut app.core, "app-filter-item-api.vicanso.dev.client")
    );
    assert_eq!(
        app.snap().app_filter_draft,
        vec!["com.vicanso.dev.demo", "api.vicanso.dev.client"]
    );

    // Save commits VpnSetAllowedApps, updates Settings summary to "2 Selected", and clears search.
    app.mock.push_reply(Ok(serde_json::json!({
        "ok": true,
        "selected_packages": ["api.vicanso.dev.client", "com.vicanso.dev.demo"],
        "needs_restart": false
    })));
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-save"));
    assert!(!app.snap().app_filter_open);
    assert!(app.snap().app_filter_search.is_empty());
    assert!(app.snap().app_filter_hide_system);
    assert_eq!(
        app.snap().app_filter_selected,
        vec!["api.vicanso.dev.client", "com.vicanso.dev.demo"]
    );
    assert!(app.tree.has_text("2 Selected"));
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::VpnSetAllowedApps(p)]
            if p.packages == vec!["com.vicanso.dev.demo", "api.vicanso.dev.client"]
    ));

    // Reopen, click "All Apps" reset button, and Save -> resets to empty list ("All Apps").
    app.mock.push_reply(Ok(github_list_reply(&[
        "api.vicanso.dev.client",
        "com.vicanso.dev.demo",
    ])));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "settings-target-apps")
    );
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::VpnListApps]
    ));
    assert_eq!(
        app.tree.is_test_id_disabled("app-filter-reset-all"),
        Some(false)
    );
    assert!(
        app.tree
            .press_test_id(&mut app.core, "app-filter-reset-all")
    );
    assert!(app.snap().app_filter_draft.is_empty());
    assert_eq!(
        app.tree.is_test_id_disabled("app-filter-reset-all"),
        Some(true)
    );

    app.mock.push_reply(Ok(serde_json::json!({
        "ok": true,
        "selected_packages": [],
        "needs_restart": false
    })));
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-save"));
    assert!(app.snap().app_filter_selected.is_empty());
    assert!(app.tree.has_text("All Apps"));
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::VpnSetAllowedApps(p)] if p.packages.is_empty()
    ));
}

#[test]
fn play_flavor_validation_add_remove_needs_restart_toast_and_cancel_esc_reset() {
    let dir = UiTempDir::new("app-filter-play");
    let mock = MockHostBridge::new();
    mock.push_reply(Ok(play_list_reply(&[])));

    let mut app = MountedMobile::mount_with_host(
        &dir,
        android_phone_env(),
        Some(Lang::En),
        ThemeMode::Light,
        mock,
        Some(true),
    );
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.tree.has_text("All Apps"));

    let _ = app.mock.take_commands();
    app.mock.push_reply(Ok(play_list_reply(&[])));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "settings-target-apps")
    );
    assert!(app.snap().app_filter_open);
    assert!(!app.snap().app_filter_full_list);
    let _ = app.mock.take_commands();

    // Invalid package ID triggers validation error without modifying draft.
    assert!(app.tree.set_input_text_by_test_id(
        &mut app.core,
        "app-filter-pkg-input",
        "invalid-pkg"
    ));
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-pkg-add"));
    assert!(app.snap().app_filter_pkg_error.is_some());
    assert!(app.tree.has_test_id("app-filter-pkg-error"));
    assert!(app.snap().app_filter_draft.is_empty());

    // Typing valid package ID clears error and Add appends it.
    assert!(app.tree.set_input_text_by_test_id(
        &mut app.core,
        "app-filter-pkg-input",
        "com.vicanso.dev.demo"
    ));
    assert!(app.snap().app_filter_pkg_error.is_none());
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-pkg-add"));
    assert!(app.snap().app_filter_pkg_input.is_empty());
    assert_eq!(app.snap().app_filter_draft, vec!["com.vicanso.dev.demo"]);

    // Add second package, then remove first.
    assert!(app.tree.set_input_text_by_test_id(
        &mut app.core,
        "app-filter-pkg-input",
        "api.vicanso.dev.app"
    ));
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-pkg-add"));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "app-filter-remove-com.vicanso.dev.demo")
    );
    assert_eq!(app.snap().app_filter_draft, vec!["api.vicanso.dev.app"]);

    // Save while VPN is active (needs_restart = true) -> displays restart toast.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 0,
            bytes_out: 0,
            uptime_secs: 2,
            memory_pressure: false,
            error: None,
        });
    });
    app.mock.push_reply(Ok(serde_json::json!({
        "ok": true,
        "selected_packages": ["api.vicanso.dev.app"],
        "needs_restart": true
    })));
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-save"));
    assert!(!app.snap().app_filter_open);
    assert_eq!(app.snap().app_filter_selected, vec!["api.vicanso.dev.app"]);
    assert!(
        app.tree
            .has_text("Target apps saved; restart capture to apply")
    );
    assert!(app.tree.has_text("1 Selected"));
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::VpnSetAllowedApps(p)] if p.packages == vec!["api.vicanso.dev.app"]
    ));

    // Dirty edits dismissed via Cancel + Esc leave live selection intact and clear transient fields.
    app.mock
        .push_reply(Ok(play_list_reply(&["api.vicanso.dev.app"])));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "settings-target-apps")
    );
    assert!(
        app.tree
            .set_input_text_by_test_id(&mut app.core, "app-filter-pkg-input", "bad")
    );
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-pkg-add"));
    assert!(app.snap().app_filter_pkg_error.is_some());
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-cancel"));
    assert!(!app.snap().app_filter_open);
    assert!(app.snap().app_filter_pkg_input.is_empty());
    assert!(app.snap().app_filter_pkg_error.is_none());
    assert_eq!(app.snap().app_filter_selected, vec!["api.vicanso.dev.app"]);
    assert!(matches!(
        app.mock.take_commands().as_slice(),
        [HostCommand::VpnListApps]
    ));

    // Reopen, dirty draft via Esc (`handle_back_action`), verify ZH localization & reset.
    app.mock
        .push_reply(Ok(play_list_reply(&["api.vicanso.dev.app"])));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "settings-target-apps")
    );
    assert!(app.tree.set_input_text_by_test_id(
        &mut app.core,
        "app-filter-pkg-input",
        "staging.vicanso.dev.app"
    ));
    assert!(app.tree.press_test_id(&mut app.core, "app-filter-pkg-add"));
    assert_eq!(
        app.snap().app_filter_draft,
        vec!["api.vicanso.dev.app", "staging.vicanso.dev.app"]
    );
    app.run_on_state(|st| assert!(st.handle_back_action()));
    assert!(!app.snap().app_filter_open);
    assert_eq!(app.snap().app_filter_draft, vec!["api.vicanso.dev.app"]);
    assert_eq!(app.snap().app_filter_selected, vec!["api.vicanso.dev.app"]);

    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(app.tree.has_text("目标应用分流"));
    assert!(app.tree.has_text("已选 1 个"));
}
