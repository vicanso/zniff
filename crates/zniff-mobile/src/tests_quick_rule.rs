use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_core::rules;
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::host_bridge::HostCommand;
use crate::mobile_prefs::load_mobile_prefs;
use crate::state::MobileTab;
use crate::state_quick_rule::{
    MockSubKind, QuickRuleDraftSnapshot, QuickRuleKind, build_quick_rule_line, normalize_rule_path,
};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

fn assert_valid_rule(draft: &QuickRuleDraftSnapshot, expected: &str) -> Vec<rules::Rule> {
    let generated = build_quick_rule_line(draft).expect("expected valid rule line");
    assert_eq!(generated, expected);
    assert!(
        rules::invalid_rule_lines(&generated).is_empty(),
        "invalid rule line: {generated}"
    );
    let parsed = rules::parse_rules(&generated);
    assert!(
        !parsed.is_empty(),
        "parsed rule list unexpectedly empty for: {generated}"
    );
    parsed
}

#[test]
fn quick_rule_syntax_generation_and_parser_roundtrip() {
    assert_eq!(normalize_rule_path("/v1/orders?page=2#sec"), "/v1/orders");
    assert_eq!(normalize_rule_path(""), "/");

    let mut base = QuickRuleDraftSnapshot {
        host: "api.vicanso.dev".to_string(),
        path: "/v1/orders".to_string(),
        match_path_too: false,
        kind: QuickRuleKind::Delay,
        delay_spec: "300ms".to_string(),
        ..Default::default()
    };
    assert_valid_rule(&base, "delay api.vicanso.dev 300ms");

    base.match_path_too = true;
    base.delay_spec = "2s".to_string();
    assert_valid_rule(&base, "delay api.vicanso.dev/v1/orders 2s");

    base.delay_spec = "bad_unit".to_string();
    assert_eq!(build_quick_rule_line(&base), None);

    base.kind = QuickRuleKind::Block;
    base.block_mode = "DROP".to_string();
    assert_valid_rule(&base, "block api.vicanso.dev/v1/orders drop");
    base.block_mode = "403".to_string();
    assert_valid_rule(&base, "block api.vicanso.dev/v1/orders 403");
    base.block_mode = "999".to_string();
    assert_eq!(build_quick_rule_line(&base), None);

    base.kind = QuickRuleKind::Header;
    base.header_res = false;
    base.header_del = false;
    base.header_key = "Authorization:".to_string();
    base.header_val = "Bearer abc 123".to_string();
    assert_valid_rule(
        &base,
        "header api.vicanso.dev/v1/orders req set Authorization \"Bearer abc 123\"",
    );

    base.header_del = true;
    base.header_val.clear();
    assert_valid_rule(
        &base,
        "header api.vicanso.dev/v1/orders req del Authorization",
    );

    base.header_del = false;
    assert_eq!(build_quick_rule_line(&base), None);

    base.kind = QuickRuleKind::Mock;
    base.mock_sub = MockSubKind::Status;
    base.mock_status = "200".to_string();
    assert_valid_rule(&base, "map-local api.vicanso.dev/v1/orders status=200");
    base.mock_status = "999".to_string();
    assert_eq!(build_quick_rule_line(&base), None);

    base.mock_sub = MockSubKind::Json;
    base.mock_json_path = "data.enabled".to_string();
    base.mock_json_val = "true".to_string();
    assert_valid_rule(
        &base,
        "json api.vicanso.dev/v1/orders res set data.enabled true",
    );
    base.mock_json_val = "hello world".to_string();
    assert_valid_rule(
        &base,
        "json api.vicanso.dev/v1/orders res set data.enabled \"hello world\"",
    );

    base.mock_sub = MockSubKind::Replace;
    base.mock_replace_from = "old value".to_string();
    base.mock_replace_to = String::new();
    assert_valid_rule(
        &base,
        "replace api.vicanso.dev/v1/orders res \"old value\" -> \"\"",
    );

    // Reject line-break injection and `#` inside non-value tokens.
    base.mock_replace_to = "ok\nblock * 500".to_string();
    assert_eq!(build_quick_rule_line(&base), None);

    // `#` inside value tokens must be quoted so `strip_rule_comment` preserves it verbatim.
    base.mock_replace_from = "old".into();
    base.mock_replace_to = "#new".into();
    assert!(matches!(
        assert_valid_rule(&base, "replace api.vicanso.dev/v1/orders res old -> \"#new\"").as_slice(),
        [rules::Rule::Replace { from, to, .. }] if from == "old" && to == "#new"
    ));
    base.mock_replace_from = "a#b".into();
    base.mock_replace_to = "c#d".into();
    assert!(matches!(
        assert_valid_rule(&base, "replace api.vicanso.dev/v1/orders res \"a#b\" -> \"c#d\"").as_slice(),
        [rules::Rule::Replace { from, to, .. }] if from == "a#b" && to == "c#d"
    ));
    base.kind = QuickRuleKind::Header;
    base.header_res = true;
    base.header_del = false;
    base.header_key = "X-Tag".into();
    base.header_val = "foo#bar".into();
    assert!(matches!(
        assert_valid_rule(&base, "header api.vicanso.dev/v1/orders res set X-Tag \"foo#bar\"").as_slice(),
        [rules::Rule::Header { name, value, .. }] if name == "X-Tag" && value == "foo#bar"
    ));
    base.kind = QuickRuleKind::Mock;
    base.mock_sub = MockSubKind::Json;
    base.mock_json_path = "tag".into();
    base.mock_json_val = "#tag".into();
    assert!(matches!(
        assert_valid_rule(&base, "json api.vicanso.dev/v1/orders res set tag \"#tag\"").as_slice(),
        [rules::Rule::Json { json_path, value, .. }]
            if json_path == "tag" && *value == serde_json::Value::String("#tag".into())
    ));

    // Reject `#` inside non-value tokens (would otherwise corrupt or truncate tokens).
    for mutate in [
        (|d: &mut QuickRuleDraftSnapshot| d.mock_json_path = "a#b".into()) as fn(&mut _),
        |d| {
            d.mock_sub = MockSubKind::Status;
            d.mock_status = "200#x".into();
        },
        |d| {
            d.kind = QuickRuleKind::Delay;
            d.delay_spec = "300ms#x".into();
        },
        |d| {
            d.kind = QuickRuleKind::Block;
            d.block_mode = "403#x".into();
        },
        |d| {
            d.kind = QuickRuleKind::Header;
            d.header_key = "X#Key".into();
        },
        |d| d.host = "api.vicanso.dev#x".into(),
    ] {
        let mut bad = base.clone();
        mutate(&mut bad);
        assert_eq!(build_quick_rule_line(&bad), None);
    }
}

#[test]
fn quick_rule_a_to_b_transition_preserves_target_and_resets_incompatible_fields() {
    let dir = UiTempDir::new("quick-rule-ab");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/orders?page=2",
        200,
        b"",
        b"ok",
    );
    write_sample_ring_flow(&sink, "auth.vicanso.dev", "/oauth/token", 200, b"", b"ok");

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Open row quick actions menu for api.vicanso.dev -> press Create Rule…
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "api.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "Create Rule…"));
    assert!(app.snap().quick_rule_open);
    assert_eq!(app.snap().quick_rule_host, "api.vicanso.dev");
    assert_eq!(app.snap().quick_rule_path, "/v1/orders");
    assert_eq!(app.snap().quick_rule_kind, QuickRuleKind::Delay);
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("delay api.vicanso.dev 300ms")
    );
    for id in [
        "quick-rule-cancel",
        "quick-rule-save",
        "quick-rule-delay-300ms",
        "quick-rule-delay-5000ms",
    ] {
        let size = app
            .tree
            .effective_size_for_test_id(id)
            .unwrap_or_else(|| panic!("missing size for {id}"));
        assert!(size.height.0 >= TOUCH_TARGET_MIN_PT, "{id} height={size:?}");
        assert!(size.width.0 >= TOUCH_TARGET_MIN_PT, "{id} width={size:?}");
    }
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-delay-5000ms")
    );
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("delay api.vicanso.dev 5000ms")
    );

    // Toggle Host + Path -> updates target cleanly and keeps Delay preview valid.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-scope-path")
    );
    assert!(app.snap().quick_rule_match_path_too);
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("delay api.vicanso.dev/v1/orders 5000ms")
    );

    // Switch Delay -> Header with dirty inputs.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-kind-header")
    );
    assert_eq!(app.snap().quick_rule_kind, QuickRuleKind::Header);
    assert_eq!(app.snap().quick_rule_preview, None);
    assert_eq!(app.tree.is_test_id_disabled("quick-rule-save"), Some(true));

    assert!(
        app.tree
            .set_input_text_by_test_id(&mut app.core, "quick-rule-header-key", "X-Trace",)
    );
    assert!(
        app.tree
            .set_input_text_by_test_id(&mut app.core, "quick-rule-header-val", "abc 123",)
    );
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("header api.vicanso.dev/v1/orders res set X-Trace \"abc 123\"")
    );
    assert_eq!(app.tree.is_test_id_disabled("quick-rule-save"), Some(false));

    // A -> B: Header -> Mock preserves Host+Path target & clears incompatible Header inputs cleanly.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-kind-mock")
    );
    assert_eq!(app.snap().quick_rule_kind, QuickRuleKind::Mock);
    assert!(app.snap().quick_rule_match_path_too);
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("map-local api.vicanso.dev/v1/orders status=200")
    );

    // Switching back Mock -> Header confirms dirty Header fields were reset, not leaked.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-kind-header")
    );
    assert_eq!(app.snap().quick_rule_preview, None);
    assert_eq!(app.tree.is_test_id_disabled("quick-rule-save"), Some(true));

    // Exercise Request + Delete sub-toggles (`header <target> req del <key>`).
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-header-req")
    );
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-header-del")
    );
    assert!(
        app.tree
            .set_input_text_by_test_id(&mut app.core, "quick-rule-header-key", "X-Debug")
    );
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("header api.vicanso.dev/v1/orders req del X-Debug")
    );
    assert!(!app.tree.has_test_id("quick-rule-header-val"));

    // Test Mock JSON -> Replace sub-mode transition resets JSON inputs cleanly.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-kind-mock")
    );
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-mock-json")
    );
    assert!(app.tree.press_text(&mut app.core, "ok = true"));
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("json api.vicanso.dev/v1/orders res set ok true")
    );

    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-mock-replace")
    );
    assert_eq!(app.snap().quick_rule_mock_sub, MockSubKind::Replace);
    assert_eq!(app.snap().quick_rule_preview, None);
    assert!(app.tree.set_input_text_by_test_id(
        &mut app.core,
        "quick-rule-mock-replace-from",
        "old",
    ));
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("replace api.vicanso.dev/v1/orders res old -> \"\"")
    );

    // Back/Esc closes sheet cleanly without mutating rules or emitting VPN reload.
    let _ = app.mock.take_commands();
    app.run_on_state(|st| assert!(st.handle_back_action()));
    assert!(!app.snap().quick_rule_open);
    assert!(app.snap().rules_text.is_empty());
    assert!(app.mock.take_commands().is_empty());
}

#[test]
fn quick_rule_from_detail_menu_saves_reloads_vpn_persists_and_localizes() {
    let dir = UiTempDir::new("quick-rule-save");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_sample_ring_flow(&sink, "auth.vicanso.dev", "/oauth/token", 200, b"", b"ok");
    write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/me", 200, b"", b"ok");

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    // Select flow -> open from Detail `detail-more` native menu.
    assert!(app.tree.press_text(&mut app.core, "auth.vicanso.dev"));
    let _ = app.mock.take_commands();
    assert!(app.tree.choose_menu_button_item(
        &mut app.core,
        "detail-more",
        "Create Rule for Flow…",
    ));
    assert!(app.snap().quick_rule_open);
    assert_eq!(app.snap().quick_rule_host, "auth.vicanso.dev");

    // Pick Block -> tap `drop` preset -> Save.
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-kind-block")
    );
    assert!(app.tree.press_text(&mut app.core, "drop"));
    assert_eq!(
        app.snap().quick_rule_preview.as_deref(),
        Some("block auth.vicanso.dev drop")
    );
    assert!(app.tree.press_test_id(&mut app.core, "quick-rule-save"));

    assert!(!app.snap().quick_rule_open);
    assert_eq!(app.snap().rules_text, "block auth.vicanso.dev drop");
    assert_eq!(app.snap().applied_rules_text, "block auth.vicanso.dev drop");
    assert!(!app.snap().rules_dirty);
    assert!(app.tree.has_text("Rule added & applied"));

    let cmds = app.mock.take_commands();
    assert!(matches!(
        cmds.as_slice(),
        [HostCommand::VpnReloadRules(p)] if p.rules_text == "block auth.vicanso.dev drop"
    ));

    let prefs = load_mobile_prefs(&dir.0.join("ca"));
    assert_eq!(prefs.rules_text, "block auth.vicanso.dev drop");

    // Append second rule in Chinese locale to verify bilingual labels & multi-line append.
    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(
        app.tree
            .press_test_id_near_text(&mut app.core, "api.vicanso.dev", "flow-row-more")
    );
    assert!(app.tree.press_text(&mut app.core, "创建规则…"));
    assert!(app.tree.has_text("创建规则"));
    assert!(app.tree.has_text("取消"));
    assert!(app.tree.has_text("保存"));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "quick-rule-kind-mock")
    );
    assert!(app.tree.press_test_id(&mut app.core, "quick-rule-save"));

    assert_eq!(
        app.snap().rules_text,
        "block auth.vicanso.dev drop\nmap-local api.vicanso.dev status=200"
    );
    assert!(app.tree.has_text("已添加规则并生效"));

    // Rules tab shows both appended lines cleanly.
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert_eq!(
        app.snap().rules_text,
        "block auth.vicanso.dev drop\nmap-local api.vicanso.dev status=200"
    );
}
