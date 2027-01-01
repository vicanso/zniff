use super::*;

#[test]
fn dropped_files_keep_only_har_urls() {
    assert_eq!(
        super::dropped_har_path("file:///Users/tree/a.har").as_deref(),
        Some("/Users/tree/a.har")
    );
    assert_eq!(
        super::dropped_har_path("file://localhost/tmp/my%20capture.har").as_deref(),
        Some("/tmp/my capture.har")
    );
    assert_eq!(
        super::dropped_har_path("file:///C:/captures/one.HAR").as_deref(),
        Some("C:/captures/one.HAR")
    );
    assert_eq!(
        super::dropped_har_path("file:///tmp/%E4%B8%AD.har").as_deref(),
        Some("/tmp/中.har")
    );
    assert!(super::dropped_har_path("file:///tmp/a.txt").is_none());
    assert!(super::dropped_har_path("/tmp/a.har").is_none());
    assert!(super::dropped_har_path("file://server/tmp/a.har").is_none());
    assert!(super::dropped_har_path("file:///tmp/notes.har.bak").is_none());
    assert_eq!(
        super::dropped_toml_path("file:///Users/tree/profiles.toml").as_deref(),
        Some("/Users/tree/profiles.toml")
    );
    assert_eq!(
        super::dropped_toml_path("file:///C:/Users/tree/My%20Setups/dev.TOML").as_deref(),
        Some("C:/Users/tree/My Setups/dev.TOML")
    );
    assert!(super::dropped_toml_path("file:///Users/tree/a.har").is_none());
}

#[test]
fn profiles_export_and_parse_from_text_or_path() {
    let exported = super::profiles_for_export(
        &[],
        "Dev",
        "host:api.dev",
        "",
        "delay api.dev/v1 100ms",
        "",
        true,
        true,
        false,
    );
    assert_eq!(exported.len(), 1);
    assert_eq!(exported[0].name, "Dev");
    assert_eq!(
        super::profile_export_filename("Dev", &exported, 123),
        "zniff-Dev.toml"
    );
    assert_eq!(
        super::profile_export_filename("prod/api:v1", &exported, 123),
        "zniff-prod-api-v1.toml"
    );
    assert_eq!(
        super::profile_export_filename("", &[], 123),
        "zniff-profiles-123.toml"
    );
    let toml_text = crate::config::export_profiles_toml(&exported).unwrap();
    let parsed = super::parse_profiles_from_text_or_path(&toml_text).unwrap();
    assert_eq!(parsed, exported);
    assert!(super::parse_profiles_from_text_or_path("   ").is_err());

    // When `saved` already has a profile and the unnamed working setup matches it,
    // `profiles_for_export` updates that profile without creating a duplicate.
    let same_unnamed = super::profiles_for_export(
        &exported,
        "",
        "host:api.dev",
        "",
        "delay api.dev/v1 100ms",
        "",
        false,
        true,
        false,
    );
    assert_eq!(same_unnamed.len(), 1);
    assert_eq!(same_unnamed[0].name, "Dev");
    assert!(!same_unnamed[0].rules_enabled);

    // When `saved` has a profile and the user is editing a new or selected setup,
    // `profiles_for_export` exports only the currently selected/editing setup.
    let with_new_unnamed = super::profiles_for_export(
        &exported,
        "",
        "host:staging.dev",
        "",
        "",
        "",
        true,
        true,
        false,
    );
    assert_eq!(with_new_unnamed.len(), 1);
    assert_eq!(with_new_unnamed[0].name, "host:staging.dev");

    // When the working fields are empty, `profiles_for_export` falls back to `saved`.
    let fallback_all = super::profiles_for_export(&exported, "", "", "", "", "", true, true, false);
    assert_eq!(fallback_all.len(), 1);
    assert_eq!(fallback_all[0].name, "Dev");
}

#[test]
fn named_filters_and_rules_store_and_deduplicate() {
    let saved = super::push_saved_filter_named(&[], "调试接口", "host:example.com type:json");
    assert_eq!(
        saved,
        vec!["调试接口\thost:example.com type:json".to_string()]
    );
    assert_eq!(
        super::split_saved_filter(&saved[0]),
        ("调试接口", "host:example.com type:json")
    );
    // Updating the same expression with a new name replaces the old entry.
    let saved = super::push_saved_filter_named(&saved, "预发接口", "host:example.com type:json");
    assert_eq!(
        saved,
        vec!["预发接口\thost:example.com type:json".to_string()]
    );

    let rules = super::push_saved_rule(&[], "改文案", "replace example.com/api req hello -> hi");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].name, "改文案");
    // Unnamed rule auto-generates name from the first rule line.
    let rules = super::push_saved_rule(&rules, "", "break api.test/v1");
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].name, "break api.test/v1");
}

#[test]
fn save_stays_off_until_the_open_profile_changes() {
    let saved = [crate::config::SavedProfile {
        name: "test".into(),
        filter: "host:a.test".into(),
        bypass_hosts: String::new(),
        rules: "break a.test/api\n".into(),
        upstream_proxy: String::new(),
        rules_enabled: true,
        breaks_enabled: true,
        show_tunnel_failures: false,
    }];
    let ready = |name, filter, rules, rules_on, tunnels, host, from| {
        super::profile_save_ready(
            &saved, name, filter, "", rules, "", rules_on, true, tunnels, host, "", "", from, "",
            false, 0,
        )
    };
    assert!(!ready(
        "test",
        "host:a.test",
        "break a.test/api\n",
        true,
        false,
        "",
        ""
    ));
    assert!(!ready(
        "test",
        " host:a.test ",
        "break a.test/api",
        true,
        false,
        "",
        ""
    ));
    assert!(ready(
        "test",
        "host:b.test",
        "break a.test/api",
        true,
        false,
        "",
        ""
    ));
    assert!(ready(
        "test",
        "host:a.test",
        "break a.test/api",
        false,
        false,
        "",
        ""
    ));
    assert!(ready(
        "test",
        "host:a.test",
        "break a.test/api",
        true,
        true,
        "",
        ""
    ));
    assert!(ready(
        "Test",
        "host:a.test",
        "break a.test/api",
        true,
        false,
        "",
        ""
    ));
    assert!(ready(
        "other",
        "host:a.test",
        "break a.test/api",
        true,
        false,
        "",
        ""
    ));
    assert!(!ready("test", "", "", true, false, "", ""));
    assert!(ready("", "host:b.test", "", true, false, "", ""));
    assert!(ready(
        "test",
        "host:a.test",
        "break a.test/api",
        true,
        false,
        "a.test",
        "keep"
    ));
    assert_eq!(
        super::draft_rules("break a.test/api", "a.test", "", "keep", "", false, 0),
        "break a.test/api\nreplace a.test req keep -> \n"
    );
    assert_eq!(
        super::draft_rules("break a.test/api", "a.test", "", "with space", "", false, 0),
        "break a.test/api\nreplace a.test req \"with space\" -> \n"
    );
    assert!(!ready(
        "test",
        "host:a.test",
        "break a.test/api",
        true,
        false,
        "a.test",
        ""
    ));
}

#[test]
fn detached_owner_survives_child_owner_disposal() {
    use nsh_core::element::{Runtime, create_root};
    use nsh_core::prelude::{Owner, cleanup};
    use std::cell::Cell;
    use std::rc::Rc;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let scoped_cancelled = Rc::new(Cell::new(false));
    let detached_cancelled = Rc::new(Cell::new(false));
    let scoped_flag = Rc::clone(&scoped_cancelled);
    let detached_flag = Rc::clone(&detached_cancelled);
    let (menu_owner, ()) = create_root(move || {
        cleanup(move || scoped_flag.set(true));
        Owner::detached().run(|| {
            cleanup(move || detached_flag.set(true));
        });
    });
    menu_owner.dispose();
    assert!(scoped_cancelled.get());
    assert!(!detached_cancelled.get());
}

#[test]
fn seq_preview_height_fills_remaining_space_and_clamps_bounds() {
    assert_eq!(super::seq_preview_height(760.0, 7), 260.0);
    assert_eq!(super::seq_preview_height(900.0, 7), 400.0);
    assert_eq!(super::seq_preview_height(900.0, 20), 400.0);
    assert_eq!(super::seq_preview_height(900.0, 2), 560.0);
    assert_eq!(super::seq_preview_height(500.0, 7), 180.0);
    assert_eq!(super::seq_preview_height(0.0, 7), 260.0);
}

#[test]
fn push_profile_history_keeps_last_ten_distinct_versions() {
    let mut history = Vec::new();
    for idx in 1..=12 {
        history = super::push_profile_history(
            &history,
            "test",
            &format!("host:v{idx}.example.com"),
            "",
            "no-cache *",
            "",
            true,
            true,
            false,
        );
    }
    assert_eq!(history.len(), crate::config::PROFILE_HISTORY_CAP);
    assert_eq!(history[0].filter, "host:v12.example.com");
    assert_eq!(history[9].filter, "host:v3.example.com");

    // Re-recording an existing content snapshot moves it to the front without duplicating.
    history = super::push_profile_history(
        &history,
        "test-renamed",
        "host:v5.example.com",
        "",
        "no-cache *",
        "",
        true,
        true,
        false,
    );
    assert_eq!(history.len(), 10);
    assert_eq!(history[0].filter, "host:v5.example.com");
    assert_eq!(history[0].name, "test-renamed");
    assert_eq!(
        history
            .iter()
            .filter(|item| item.filter == "host:v5.example.com")
            .count(),
        1
    );
}

#[test]
fn format_bytes_avoids_clipping_for_large_values() {
    assert_eq!(super::format_bytes(0), "0 B");
    assert_eq!(super::format_bytes(512), "512 B");
    assert_eq!(super::format_bytes(1023), "1,023 B");
    assert_eq!(super::format_bytes(1024), "1.0 KB");
    assert_eq!(super::format_bytes(2048), "2.0 KB");
    assert_eq!(super::format_bytes(99 * 1024), "99.0 KB");
    // Values >= 100 KB omit decimal .0 to prevent cell clipping
    assert_eq!(super::format_bytes(100 * 1024), "100 KB");
    assert_eq!(super::format_bytes(256 * 1024), "256 KB");
    assert_eq!(super::format_bytes(1023 * 1024), "1,023 KB");
    // MB formatting
    assert_eq!(super::format_bytes(1024 * 1024), "1.0 MB");
    assert_eq!(super::format_bytes(12 * 1024 * 1024), "12.0 MB");
    assert_eq!(super::format_bytes(99 * 1024 * 1024), "99.0 MB");
    assert_eq!(super::format_bytes(100 * 1024 * 1024), "100 MB");
    assert_eq!(super::format_bytes(256 * 1024 * 1024), "256 MB");
    assert_eq!(super::format_bytes(1024 * 1024 * 1024), "1,024 MB");
}

#[test]
fn draft_rules_ignores_hidden_leftover_inputs_across_rule_kinds() {
    // Leftover `from` / `to` from Replace must not emit a global `cors *` when host & path are empty.
    assert_eq!(
        super::draft_rules("no-cache *", "", "", "old_from", "old_to", true, 8),
        "no-cache *"
    );
    assert!(!super::profile_save_ready(
        &[crate::config::SavedProfile {
            name: "dev".into(),
            filter: String::new(),
            bypass_hosts: String::new(),
            rules: "no-cache *".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        }],
        "dev",
        "",
        "",
        "no-cache *",
        "",
        true,
        true,
        false,
        "",
        "",
        "LeftoverOp",
        "old_from",
        "old_to",
        true,
        8,
    ));
    // When `op` is filled on an `op=`-capable rule (`break`, kind 4), `draft_rules_with_op` commits it.
    assert_eq!(
        super::draft_rules_with_op("", "api.test", "/graphql", "GetUser", "", "", false, 4),
        "break api.test/graphql op=GetUser\n"
    );
    // When `op` is left over on `cors` (`kind == 8`), it is ignored.
    assert_eq!(
        super::draft_rules_with_op("", "api.test", "", "GetUser", "", "", true, 8),
        "cors api.test\n"
    );
    // When `host` IS filled on `cors`, leftover `from`/`to` are ignored and `cors api.test` is appended.
    assert_eq!(
        super::draft_rules("", "api.test", "", "old_from", "old_to", true, 8),
        "cors api.test\n"
    );
    // On `block` (`kind == 13`) in `Drop` mode (`response == true`), hidden `to` is ignored.
    assert_eq!(
        super::draft_rules("", "", "", "", "leftover with spaces", true, 13),
        ""
    );
    assert_eq!(
        super::draft_rules("", "api.test", "", "", "leftover with spaces", true, 13),
        "block api.test drop\n"
    );
    // On `map-remote` (`kind == 1`), hidden `to` is ignored so spaces in `to` do not reject a valid target.
    assert_eq!(
        super::draft_rules(
            "",
            "api.test",
            "/v1",
            "https://staging.test/v1",
            "leftover with spaces",
            true,
            1,
        ),
        "map-remote api.test/v1 https://staging.test/v1\n"
    );
    // On `resolve` (`kind == 14`), hidden leftover `path` and `op` are ignored.
    assert_eq!(
        super::draft_rules_with_op("", "", "/v1", "GetUser", "", "", false, 14),
        ""
    );
    assert_eq!(
        super::draft_rules_with_op(
            "",
            "api.test",
            "/v1",
            "GetUser",
            "127.0.0.1",
            "8080",
            false,
            14,
        ),
        "resolve api.test 127.0.0.1:8080\n"
    );
}

#[test]
fn url_encode_query_component_encodes_filter_operators_and_utf8() {
    assert_eq!(
        super::url_encode_query_component("host:a.test|b.test 失败"),
        "host%3Aa.test%7Cb.test%20%E5%A4%B1%E8%B4%A5"
    );
}

#[test]
fn edit_action_label_and_seq_mermaid_mode_follow_context() {
    use crate::i18n::Lang;
    use crate::proxy::BreakSide;

    assert_eq!(
        super::edit_action_label(Lang::Zh, Some(5), None),
        "编辑重发"
    );
    assert_eq!(
        super::edit_action_label(Lang::En, Some(5), None),
        "Edit & resend"
    );
    assert_eq!(
        super::edit_action_label(Lang::En, Some(5), Some((5, BreakSide::Request))),
        "Edit request"
    );
    assert_eq!(
        super::edit_action_label(Lang::Zh, Some(5), Some((5, BreakSide::Response))),
        "编辑响应"
    );
    assert_eq!(
        super::edit_action_label(Lang::En, Some(6), Some((5, BreakSide::Response))),
        "Edit & resend"
    );

    assert_eq!(
        super::select_seq_mermaid_text(0, true, "sequenceDiagram\nA->>B: 1", "flowchart TD\nA-->B"),
        "sequenceDiagram\nA->>B: 1"
    );
    assert_eq!(
        super::select_seq_mermaid_text(
            2,
            false,
            "sequenceDiagram\nA->>B: 1",
            "flowchart TD\nA-->B"
        ),
        "flowchart TD\nA-->B"
    );
    assert_eq!(
        super::select_seq_mermaid_text(3, true, "sequenceDiagram\nA->>B: 1", "flowchart TD\nA-->B"),
        "flowchart TD\nA-->B"
    );
    assert_eq!(
        super::select_seq_mermaid_text(
            3,
            false,
            "sequenceDiagram\nA->>B: 1",
            "flowchart TD\nA-->B"
        ),
        "sequenceDiagram\nA->>B: 1"
    );
}

#[test]
fn rule_line_assist_toggles_comments_and_fills_draft_fields() {
    let sample = "delay api.shop.io 150\nblock ads.shop.io status=451";
    let commented = super::toggle_rule_line_comment(sample, 1);
    assert_eq!(
        commented,
        "delay api.shop.io 150\n# block ads.shop.io status=451"
    );
    let uncommented = super::toggle_rule_line_comment(&commented, 1);
    assert_eq!(uncommented, sample);

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let kind = signal(0_u8);
    let host = signal(String::new());
    let path = signal(String::new());
    let op = signal(String::new());
    let from = signal(String::new());
    let to = signal(String::new());
    let modes = super::QuickRuleModeSignals::new();
    let ok = super::fill_draft_from_rule_line(
        "header api.shop.io req set X-Env staging",
        kind,
        host,
        path,
        op,
        from,
        to,
        modes,
    );
    assert!(ok);
    assert_eq!(kind.get(), 6);
    assert_eq!(host.get(), "api.shop.io");
    assert_eq!(from.get(), "X-Env");
    assert_eq!(to.get(), "staging");
    assert!(!modes.req_res.get());
}

#[test]
fn wave1_onboarding_predicate_and_connect_hub_labels() {
    use crate::i18n::Lang;

    assert!(super::should_show_onboarding(super::Phase::Empty, 0));
    assert!(!super::should_show_onboarding(super::Phase::Empty, 3));
    assert!(!super::should_show_onboarding(super::Phase::Gone, 0));
    assert!(!super::should_show_onboarding(super::Phase::Ready, 0));

    assert_eq!(super::connect_hub_trigger_label(Lang::Zh, 0, false), "接入");
    assert_eq!(
        super::connect_hub_trigger_label(Lang::Zh, 2, false),
        "接入 · ADB 2"
    );
    assert_eq!(
        super::connect_hub_trigger_label(Lang::Zh, 0, true),
        "接入 · 透明"
    );
    assert_eq!(
        super::connect_hub_trigger_label(Lang::Zh, 2, true),
        "接入 · 透明 · ADB 2"
    );
    assert_eq!(
        super::connect_hub_trigger_label(Lang::En, 0, false),
        "Connect"
    );
    assert_eq!(
        super::connect_hub_trigger_label(Lang::En, 1, false),
        "Connect · ADB 1"
    );
    assert_eq!(
        super::connect_hub_trigger_label(Lang::En, 1, true),
        "Connect · TP · ADB 1"
    );
}

#[test]
fn wave2_migration_preview_and_dropped_extensions() {
    use crate::i18n::Lang;

    assert_eq!(
        super::dropped_ext_path("file:///tmp/session.chlsj", "chlsj").as_deref(),
        Some("/tmp/session.chlsj")
    );
    assert_eq!(
        super::dropped_ext_path("file:///tmp/charles.xml", "xml").as_deref(),
        Some("/tmp/charles.xml")
    );
    assert_eq!(
        super::dropped_ext_path("file:///tmp/whistle.txt", "txt").as_deref(),
        Some("/tmp/whistle.txt")
    );

    let w = super::preview_rule_import("api.vicanso.dev 127.0.0.1:8080", Lang::Zh).unwrap();
    assert!(w.contains("Whistle"), "{w}");
    assert!(w.contains('1'), "{w}");

    let c = super::preview_rule_import(
        "<charles-export><noCaching><locations><location><host>api.vicanso.dev</host></location></locations></noCaching></charles-export>",
        Lang::En,
    )
    .unwrap();
    assert!(c.contains("Charles XML"), "{c}");
    assert!(c.contains('1'), "{c}");

    assert_eq!(
        super::preview_rule_import("[[profiles]]\nname = \"a\"", Lang::En),
        None
    );
}

#[test]
fn wave3_rule_groups_buffer_toggle_and_remove() {
    use crate::config::RuleGroup;

    let groups = vec![
        RuleGroup {
            name: "Dev".into(),
            enabled: true,
            rules: "header api.vicanso.dev req set X-Env dev".into(),
        },
        RuleGroup {
            name: "Paused".into(),
            enabled: false,
            rules: "block test.vicanso.dev".into(),
        },
    ];

    assert_eq!(
        super::active_rules_buffer_text("cors api.vicanso.dev", &groups, None),
        "cors api.vicanso.dev"
    );
    assert_eq!(
        super::active_rules_buffer_text("cors api.vicanso.dev", &groups, Some("dev")),
        "header api.vicanso.dev req set X-Env dev"
    );

    let effective = super::effective_rules_text("cors api.vicanso.dev", &groups);
    assert!(effective.starts_with("cors api.vicanso.dev"));
    assert!(effective.contains("X-Env dev"));
    assert!(!effective.contains("test.vicanso.dev"));

    let toggled = super::toggle_rule_group_enabled(&groups, "paused");
    assert!(toggled[1].enabled);
    let effective_toggled = super::effective_rules_text("cors api.vicanso.dev", &toggled);
    assert!(effective_toggled.contains("test.vicanso.dev"));

    let removed = super::remove_rule_group(&toggled, "DEV");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].name, "Paused");
}
