use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_ui::filter_autocomplete::validate_filter_syntax;

use crate::filter_sheet::{MOBILE_QUICK_FILTER_PRESETS, MOBILE_TYPE_FILTER_PRESETS};
use crate::host_bridge::HostCommand;
use crate::mobile_prefs::{load_mobile_prefs, mobile_prefs_path};
use crate::state::MobileTab;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

#[test]
fn all_mobile_filter_presets_validate_cleanly() {
    let mut combined = Vec::new();
    for preset in MOBILE_QUICK_FILTER_PRESETS
        .iter()
        .chain(MOBILE_TYPE_FILTER_PRESETS.iter())
    {
        let errs = validate_filter_syntax(preset.token);
        assert!(
            errs.is_empty(),
            "mobile filter preset `{}` failed syntax validation: {:?}",
            preset.token,
            errs
        );
        combined.push(preset.token);
    }
    let joined = combined.join(" ");
    assert!(
        validate_filter_syntax(&joined).is_empty(),
        "combined mobile presets failed syntax validation: {joined}"
    );
}

#[test]
fn saved_filters_lifecycle_and_restart_persistence() {
    let dir = UiTempDir::new("saved-filters-persist");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/ok", 200, b"", br#"{"ok":1}"#);
    write_sample_ring_flow(
        &sink,
        "err.vicanso.dev",
        "/v1/fail",
        503,
        br#"{"step":"pay"}"#,
        b"err",
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    assert!(app.tree.press_text(&mut app.core, "Filter flows"));
    assert!(app.snap().filter_sheet_open);

    // Combine POST + 5xx + Rule Hit, then save via the native Save Filter pill.
    assert!(app.tree.press_text(&mut app.core, "POST"));
    assert!(app.tree.press_text(&mut app.core, "5xx"));
    assert!(app.tree.press_text(&mut app.core, "Rule Hit"));
    assert!(app.tree.press_test_id(&mut app.core, "filter-save-toggle"));
    assert!(app.tree.has_text("Saved"));
    assert!(app.tree.has_text("method:POST status:5xx rule:"));

    // Save a second expression, then delete the first one in Edit mode.
    app.run_on_state(|st| st.filter_draft.set("host:api.vicanso.dev".to_string()));
    assert!(app.tree.press_test_id(&mut app.core, "filter-save-toggle"));
    assert!(app.tree.has_text("Edit"));
    assert!(app.tree.press_test_id(&mut app.core, "filter-saved-edit"));
    assert!(app.tree.has_text("Done"));
    assert!(
        app.tree
            .press_label(&mut app.core, "Remove method:POST status:5xx rule:")
    );
    assert!(app.tree.press_test_id(&mut app.core, "filter-saved-edit"));
    assert!(!app.tree.has_text("method:POST status:5xx rule:"));

    // Clear draft, re-select the kept saved chip, and tap Apply.
    app.run_on_state(|st| st.reset_filter_draft());
    assert!(app.tree.press_text(&mut app.core, "host:api.vicanso.dev"));
    assert!(app.tree.press_text(&mut app.core, "Apply"));
    assert!(!app.snap().filter_sheet_open);
    assert_eq!(app.snap().flows_len, 1);
    assert!(app.tree.has_text("api.vicanso.dev"));
    assert!(!app.tree.has_text("err.vicanso.dev"));
    assert!(mobile_prefs_path(&dir.0.join("ca")).exists());

    drop(app);

    // Cold relaunch restores active filter (pre-filtering flows) and saved filter chips.
    let mut restored = MountedMobile::mount_restored(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    assert_eq!(restored.snap().flows_len, 1);
    assert!(restored.tree.has_text("api.vicanso.dev"));
    assert!(!restored.tree.has_text("err.vicanso.dev"));
    restored.run_on_state(|st| {
        assert_eq!(st.filter.get_untracked(), "host:api.vicanso.dev");
        assert_eq!(
            st.saved_filters.get_untracked(),
            vec!["host:api.vicanso.dev".to_string()]
        );
    });
}

#[test]
fn rule_groups_save_dirty_sheet_reset_and_restart_persistence() {
    let dir = UiTempDir::new("rules-groups-persist");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));

    // Browse All Examples sheet and insert Map Remote directly.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "rules-browse-examples")
    );
    assert!(app.tree.has_text("All Rule Examples"));
    assert!(app.tree.press_text(&mut app.core, "Map Remote"));
    assert!(!app.tree.has_text("All Rule Examples"));
    assert!(
        app.snap()
            .rules_text
            .contains("map-remote api.vicanso.dev/v1 https://staging.vicanso.dev/v1")
    );

    // Save scratch workspace rules as a reusable group (moves workspace into enabled group).
    assert!(
        app.tree
            .press_test_id(&mut app.core, "rules-save-group-btn")
    );
    assert!(app.tree.has_text("Save Group"));
    let _ = app.mock.take_commands();
    app.run_on_state(|st| {
        st.rule_group_sheet
            .name_draft
            .set("Staging Env".to_string())
    });
    assert!(app.tree.press_test_id(&mut app.core, "rule-group-save"));
    assert!(!app.tree.has_text("Save Group"));
    assert!(app.tree.has_text("Staging Env"));
    assert!(app.snap().rules_text.is_empty());
    assert!(!app.snap().rules_dirty);
    let cmds = app.mock.take_commands();
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            HostCommand::VpnReloadRules(p)
                if p.rules_text.is_empty()
                    && p.groups.iter().any(|g| g.name == "Staging Env" && g.enabled)
        )),
        "expected VpnReloadRules to move workspace rule into enabled Staging Env group"
    );

    // Dirty A -> B transition: draft unapplied rule, open Save Group with abandoned name, back out,
    // then open existing Staging Env group and confirm zero stale draft leakage.
    app.run_on_state(|st| st.set_rules_draft_text("delay api.vicanso.dev 300ms".to_string()));
    assert!(app.snap().rules_dirty);
    assert!(
        app.tree
            .press_test_id(&mut app.core, "rules-save-group-btn")
    );
    app.run_on_state(|st| {
        st.rule_group_sheet
            .name_draft
            .set("Abandoned Name".to_string());
        assert!(st.handle_back_action());
    });
    assert!(app.tree.press_text(&mut app.core, "Staging Env"));
    assert!(app.tree.has_text("Edit Group"));
    app.run_on_state(|st| {
        assert_eq!(
            st.rule_group_sheet.editing_original_name.get_untracked(),
            Some("Staging Env".to_string())
        );
        assert_eq!(
            st.rule_group_sheet.name_draft.get_untracked(),
            "Staging Env"
        );
        assert!(!st.rule_group_sheet.from_workspace.get_untracked());
    });

    // Tapping Delete Group… -> Cancel on native alert_dialog keeps both group & Edit Group sheet open cleanly.
    assert!(app.tree.press_text(&mut app.core, "Delete Group…"));
    assert!(app.tree.has_dialog_titled("Delete group \"Staging Env\"?"));
    assert!(app.tree.press_dialog_button(&mut app.core, "Cancel"));
    assert!(app.tree.has_text("Edit Group"));
    app.run_on_state(|st| st.close_rule_group_sheet());

    // Toggle built-in group while workspace still has unapplied draft -> keeps rules_dirty == true.
    let _ = app.mock.take_commands();
    app.run_on_state(|st| st.toggle_rule_group_at(1, true));
    assert!(app.snap().rules_dirty);
    let toggle_cmds = app.mock.take_commands();
    assert!(
        toggle_cmds.iter().any(|c| matches!(
            c,
            HostCommand::VpnReloadRules(p)
                if p.rules_text.is_empty()
                    && p.groups.iter().any(|g| g.name == "No Cache" && g.enabled)
        )),
        "toggling a group must keep applied_rules_text instead of prematurely committing unapplied drafts"
    );

    // Apply workspace rule, verify debounced + immediate prefs persistence alongside appearance prefs.
    assert!(app.tree.press_test_id(&mut app.core, "rules-apply"));
    assert!(!app.snap().rules_dirty);
    app.run_on_state(|st| {
        st.set_theme_mode(ThemeMode::Dark);
        st.appearance.ui_zoom.set(110);
        st.appearance.reduce_transparency.set(true);
        st.set_language(Lang::Zh);
        // Verify debounced flush path clears any pending deadline after typing.
        st.set_rules_draft_text("delay api.vicanso.dev 450ms".to_string());
        st.flush_scheduled_prefs(nsh_core::time::now() + Duration::from_millis(600));
    });

    let on_disk = load_mobile_prefs(&dir.0.join("ca"));
    assert_eq!(on_disk.theme_mode, ThemeMode::Dark);
    assert_eq!(on_disk.ui_zoom, 110);
    assert!(on_disk.reduce_transparency);
    assert_eq!(on_disk.parsed_lang(), Some(Lang::Zh));

    drop(app);

    // Cold relaunch hydrates groups, rules, appearance, and language accurately.
    let mut restored = MountedMobile::mount_restored(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    assert_eq!(restored.snap().theme_mode, ThemeMode::Dark);
    assert_eq!(restored.snap().rules_text, "delay api.vicanso.dev 450ms");
    assert!(restored.snap().rules_dirty);
    restored.run_on_state(|st| {
        assert_eq!(st.lang(), Lang::Zh);
        assert_eq!(st.appearance.ui_zoom.get_untracked(), 110);
        assert!(st.appearance.reduce_transparency.get_untracked());
        let gs = st.rule_groups.get_untracked();
        assert!(gs.iter().any(|g| g.name == "Staging Env" && g.enabled));
        assert!(gs.iter().any(|g| g.name == "No Cache" && g.enabled));
    });
}
