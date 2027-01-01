use super::*;
use nsh_core::{EventKind, NodeId, ViewKind};
use std::cell::Cell;
#[test]
fn rules_panel_redesign_tabs_grouped_kind_menu_and_collapsible_quick_add() {
    use std::collections::BTreeSet;

    assert_eq!(QUICK_KIND_GROUPS.len(), 4);
    let seen: BTreeSet<u8> = QUICK_KIND_GROUPS
        .iter()
        .flat_map(|g| g.items.iter().map(|it| it.idx))
        .collect();
    assert_eq!(seen.len(), 18);
    assert_eq!(*seen.first().unwrap(), 0);
    assert_eq!(*seen.last().unwrap(), 17);

    #[component]
    fn RulesPanelHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("rules-panel-redesign");
        let profiles = make_profiles();
        profiles.rules.set("cors *\ndelay * 2000ms".into());
        let draft = make_rule_draft();
        view()
            .w(px(720.0))
            .h(px(800.0))
            .child(rules_panel(profiles, controls, draft))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<RulesPanelHarness>(Size::new(px(720.0), px(800.0)));

        // Default Tab 0: underline tabs + mini toggles (`Enabled` / `Breaks`),
        // single unified `+ Add rule` menu, no idle bottom form bar, and collapsed line chips.
        assert!(tree.has_text(t(lang, "规则", "Rules")));
        assert!(tree.has_text(t(lang, "直通与上游", "Bypass & Proxy")));
        assert!(tree.has_text(t(lang, "启用", "Enabled")));
        assert!(tree.has_text(t(lang, "断点", "Breaks")));
        assert!(tree.has_text(t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.has_text(t(lang, "管理单条", "Manage")));
        assert!(!tree.has_text(t(lang, "+ 表单添加规则", "+ Add rule via form")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(!tree.has_text("#1 cors *"));
        assert!(!tree.has_text(t(lang, "直通名单（不解密）", "TLS Bypass (No MITM)")));
        assert!(!tree.has_text(t(lang, "上游代理", "Upstream Proxy")));
        assert!(!tree.has_text(t(lang, "开发期 CORS", "Dev CORS")));

        // Open `+ Add rule` -> click 1-click preset `Throttle (3G)` -> inserts directly without opening form.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.has_text(t(lang, "开发期 CORS", "Dev CORS")));
        assert!(tree.has_text(t(lang, "弱网限速（3G）", "Throttle (3G)")));
        assert!(tree.press_text(&mut core, t(lang, "弱网限速（3G）", "Throttle (3G)")));
        assert!(tree.has_text_containing(t(lang, "3 条规则", "3 rules")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));

        // Expand per-line manage chips on demand.
        assert!(tree.press_text(&mut core, t(lang, "管理单条", "Manage")));
        assert!(tree.has_text("#1 cors *"));
        assert!(tree.has_text("#3 throttle * 3g"));
        assert!(tree.press_text(&mut core, t(lang, "收起", "Hide")));
        assert!(!tree.has_text("#1 cors *"));

        // Open `+ Add rule` -> choose parameterized common example `Force 500` -> pre-fills form.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.has_text(t(lang, "常用示例", "Common Examples")));
        assert!(tree.press_text(&mut core, t(lang, "强制 500", "Force 500")));
        assert!(tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(tree.has_text(t(lang, "填入示例", "Use example")));
        assert!(tree.has_text("map-local api.example.com/v1 status=500"));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(tree.has_text_containing(t(lang, "4 条规则", "4 rules")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));

        // Open `+ Add rule` -> choose typed builder `Replace` -> opens form with contextual example.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        let replace_label = t(lang, "替换", "Replace");
        let resolve_label = t(lang, "解析", "Resolve");
        assert!(tree.has_text(replace_label));
        assert!(tree.press_text(&mut core, replace_label));
        assert!(tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(tree.has_text(r#"replace api.example.com/v1 res "old" -> "new""#));
        assert!(tree.press_text(&mut core, t(lang, "填入示例", "Use example")));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(tree.has_text_containing(t(lang, "5 条规则", "5 rules")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));

        // Open `+ Add rule` -> `Replace` -> test `GQL`, switch kind dropdown to `Resolve`, and close.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, replace_label));
        assert!(tree.has_text("GQL"));
        assert!(tree.press_text(&mut core, "GQL"));

        // Switch kind via form dropdown and confirm the contextual example updates, then close.
        assert!(tree.press_text(&mut core, replace_label));
        assert!(
            tree.has_text(resolve_label),
            "grouped rule kind dropdown should reveal '{resolve_label}' in {lang:?}"
        );
        assert!(tree.press_text(&mut core, resolve_label));
        assert!(tree.has_text(resolve_label));
        assert!(tree.has_text("resolve api.example.com 127.0.0.1 8080"));
        assert!(tree.press_text(&mut core, t(lang, "关闭", "Close")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));

        // Switch to Tab 1 ("直通与上游" / "Bypass & Proxy").
        assert!(tree.press_text(&mut core, t(lang, "直通与上游", "Bypass & Proxy")));
        assert!(tree.has_text(t(lang, "直通名单（不解密）", "TLS Bypass (No MITM)")));
        assert!(tree.has_text(t(lang, "上游代理", "Upstream Proxy")));
        assert!(tree.has_text(t(lang, "显示隧道失败", "Show tunnel failures")));
    }
}

#[test]
fn bug1_break_conditions_preserved_on_add_dry_run_and_save() {
    assert_eq!(
        effective_quick_inputs(4, false, "X-Debug:1", "error"),
        ("X-Debug:1", "error")
    );
    assert_eq!(
        effective_quick_inputs(5, false, "X-Trace:1", "timeout"),
        ("X-Trace:1", "timeout")
    );
    assert_eq!(
        draft_rules_with_op(
            "",
            "api.example.com",
            "/v1",
            "GetUser",
            "X-Debug:1",
            "error",
            false,
            4
        ),
        "break api.example.com/v1 header=X-Debug:1 body=error op=GetUser\n"
    );
    assert_eq!(
        draft_rules_with_op("", "api.example.com", "/v1", "", "", "error", false, 5),
        "break-res api.example.com/v1 body=error\n"
    );

    #[component]
    fn BreakAddHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("bug1-break-conds");
        let profiles = make_profiles();
        let draft = make_rule_draft();
        view()
            .w(px(720.0))
            .h(px(800.0))
            .flex_col()
            .child(rules_panel(profiles, controls, draft))
            .child(text(move || format!("RULES_NOW:{}", profiles.rules.get())))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<BreakAddHarness>(Size::new(px(720.0), px(800.0)));

        // Kind 4 (`break`) example carries `header=X-Debug:1`.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, "break"));
        assert!(tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(tree.press_text(&mut core, t(lang, "填入示例", "Use example")));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(
            tree.has_text_containing("break api.example.com/v1 header=X-Debug:1"),
            "break header condition must survive Add in {lang:?}: {:?}",
            tree.all_live_texts()
        );

        // Kind 5 (`break-res`) example carries `body=error`.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, "break-res"));
        assert!(tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(tree.press_text(&mut core, t(lang, "填入示例", "Use example")));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(
            tree.has_text_containing("break-res api.example.com/v1 body=error"),
            "break-res body condition must survive Add in {lang:?}: {:?}",
            tree.all_live_texts()
        );
    }
}

#[test]
fn bug2_closing_quick_add_clears_draft_and_preset_dirty_state() {
    #[component]
    fn CloseDraftHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("bug2-close-draft");
        let profiles = make_profiles();
        let saved = config::SavedProfile {
            name: "dev".into(),
            filter: String::new(),
            bypass_hosts: String::new(),
            rules: "cors *".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        };
        profiles.saved.set(vec![saved]);
        profiles.name.set("dev".into());
        profiles.rules.set("cors *".into());
        let draft = make_rule_draft();
        view()
            .w(px(720.0))
            .h(px(800.0))
            .flex_col()
            .child(rules_panel(profiles, controls, draft))
            .child(text(move || {
                format!("STATE:{:?}", live_preset_save_state(profiles, draft))
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<CloseDraftHarness>(Size::new(px(720.0), px(800.0)));
        assert!(tree.has_text("STATE:Clean"));

        // Pre-fill parameterized example `Force 500` -> marks preset dirty.
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, t(lang, "强制 500", "Force 500")));
        assert!(tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(
            tree.has_text("STATE:UpdateExisting(\"dev\")"),
            "expected dirty preset state while draft is open in {lang:?}"
        );

        // Clicking Close clears draft and restores Clean preset state.
        assert!(tree.press_text(&mut core, t(lang, "关闭", "Close")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(
            tree.has_text("STATE:Clean"),
            "closing quick-add form must clear draft and restore Clean state in {lang:?}"
        );
    }
}

#[test]
fn bug3_external_jumps_switch_rules_panel_active_tab() {
    #[component]
    fn TabJumpHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("bug3-tab-jump");
        let profiles = make_profiles();
        profiles
            .rules
            .set("map-local api.example.com/v1 status=201".into());
        let draft = make_rule_draft();
        let shown = make_shown(
            "https://api.example.com/v1/orders",
            None,
            "connection refused",
        );
        shown.rule_hits.set(vec![session::RuleHit {
            verb: "map-local".into(),
            group_name: None,
            line_no: 1,
        }]);
        view()
            .w(px(760.0))
            .h(px(860.0))
            .flex_col()
            .gap_2()
            .child(detail_rule_badges(shown, profiles, controls.clone()))
            .child(error_summary_banner(shown, controls.clone(), profiles))
            .child(rules_panel(profiles, controls, draft))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<TabJumpHarness>(Size::new(px(760.0), px(860.0)));

        // Start on Tab 0, switch manually to Tab 1.
        assert!(tree.press_text(&mut core, t(lang, "直通与上游", "Bypass & Proxy")));
        assert!(tree.has_text(t(lang, "上游代理", "Upstream Proxy")));

        // Clicking a detail rule badge jumps back to Tab 0 and highlights the rule chip.
        assert!(tree.press_text(&mut core, "map-local #1"));
        assert!(
            tree.has_text("#1 map-local api.example.com/v1 status=201"),
            "focus_rule_hit must switch to Tab 0 and reveal highlighted chip in {lang:?}"
        );
        assert!(!tree.has_text(t(lang, "上游代理", "Upstream Proxy")));

        // Clicking `Check Upstream` jumps to Tab 1 where Upstream Proxy lives.
        assert!(tree.press_text(&mut core, t(lang, "检查上游", "Check Upstream")));
        assert!(
            tree.has_text(t(lang, "上游代理", "Upstream Proxy")),
            "ErrorAction::CheckUpstream must open Tab 1 in {lang:?}"
        );

        // Clicking `Add resolve` jumps back to Tab 0 and opens the pre-filled form.
        assert!(tree.press_text(&mut core, t(lang, "添加 resolve", "Add resolve")));
        assert!(
            tree.has_text(t(lang, "按类型配置规则", "Configure Rule")),
            "ErrorAction::AddResolve must switch back to Tab 0 and open quick-add in {lang:?}"
        );
        assert!(!tree.has_text(t(lang, "上游代理", "Upstream Proxy")));
    }
}

#[test]
fn bug4_proto_and_invalid_chips_do_not_open_stale_form() {
    #[component]
    fn ChipGuardHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("bug4-chip-guard");
        let profiles = make_profiles();
        profiles
            .rules
            .set("cors *\nproto api.example.com/grpc /tmp/schema.proto\nbad syntax line".into());
        let draft = make_rule_draft();
        view()
            .w(px(720.0))
            .h(px(800.0))
            .child(rules_panel(profiles, controls, draft))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ChipGuardHarness>(Size::new(px(720.0), px(800.0)));

        // Expand line chips.
        assert!(tree.press_text(&mut core, t(lang, "管理单条", "Manage")));
        assert!(tree.has_text("#2 proto api.example.com/grpc /tmp/schema.proto"));
        assert!(tree.has_text("#3 bad syntax line"));

        // Clicking proto chip must NOT open the quick-add form.
        assert!(tree.press_text(&mut core, "#2 proto api.example.com/grpc /tmp/schema.proto"));
        assert!(
            !tree.has_text(t(lang, "按类型配置规则", "Configure Rule")),
            "proto chip must not open quick-add form in {lang:?}"
        );

        // Clicking invalid chip must NOT open the quick-add form.
        assert!(tree.press_text(&mut core, "#3 bad syntax line"));
        assert!(
            !tree.has_text(t(lang, "按类型配置规则", "Configure Rule")),
            "invalid chip must not open quick-add form in {lang:?}"
        );

        // Clicking a supported rule chip (`cors *`) still opens the form.
        assert!(tree.press_text(&mut core, "#1 cors *"));
        assert!(
            tree.has_text(t(lang, "按类型配置规则", "Configure Rule")),
            "supported chip should open quick-add form in {lang:?}"
        );
    }
}

#[test]
fn popover_closes_when_focus_moves_into_outside_workspace_input() {
    #[component]
    fn OutsideInputDismissHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let dismiss = provide_popover_dismiss();
        let workspace_ref = element_ref();
        workspace_ref.on_focus_in(move || dismiss.dismiss());
        let open = signal(true);
        bind_popover_dismiss(open);
        let inside_text = signal(String::new());
        let outside_text = signal(String::new());

        view()
            .w(px(640.0))
            .h(px(480.0))
            .flex_col()
            .child(
                popover()
                    .open(move || Some(open.get()))
                    .on_open_change(move |event: &nsh_base::PopoverEvent| {
                        if let nsh_base::PopoverEvent::OpenChange(next, _) = event {
                            open.set(*next);
                        }
                    })
                    .trigger(view().child(text("PRESET_TRIGGER")))
                    .child(
                        view().p_2().child(text("INSIDE_HOST")).child(
                            input()
                                .value(inside_text)
                                .on_change(move |s: &str| inside_text.set(s.to_string())),
                        ),
                    ),
            )
            .child(
                view()
                    .element_ref(&workspace_ref)
                    .flex_1()
                    .child(text("OUTSIDE_HOST"))
                    .child(
                        input()
                            .value(outside_text)
                            .on_change(move |s: &str| outside_text.set(s.to_string())),
                    ),
            )
            .child(text(move || format!("POPOVER_OPEN:{}", open.get())))
    }

    TEST_LANG.set(Lang::En);
    let (mut core, mut tree) = mount::<OutsideInputDismissHarness>(Size::new(px(640.0), px(480.0)));
    assert!(tree.has_text("POPOVER_OPEN:true"));

    let find_sibling_input = |marker: &str| -> NodeId {
        let marker_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.texts.get(id).is_some_and(|s| s == marker))
            .unwrap_or_else(|| panic!("missing marker {marker}"));
        let parent_id = tree.parent[&marker_id];
        tree.children[&parent_id]
            .iter()
            .copied()
            .find(|id| tree.kinds.get(id) == Some(&ViewKind::Input))
            .unwrap_or_else(|| panic!("missing Input under {marker}"))
    };
    let inside_input = find_sibling_input("INSIDE_HOST");
    let outside_input = find_sibling_input("OUTSIDE_HOST");

    // Focusing an input inside the popover keeps the popover open.
    core.set_states(inside_input, nsh_core::tailwind::state::FOCUSED);
    tree.pump(&mut core);
    assert!(tree.has_text("POPOVER_OPEN:true"));

    // Moving focus into the outside workspace input closes the popover.
    core.set_states(outside_input, nsh_core::tailwind::state::FOCUSED);
    tree.pump(&mut core);
    assert!(tree.has_text("POPOVER_OPEN:false"));
}

#[component]
fn QuickKindSwitchHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let controls = make_controls("quick-kind-switch");
    let profiles = make_profiles();
    let draft = make_rule_draft();
    draft.kind.set(6);
    draft.host.set("api.vicanso.dev".into());
    draft.path.set("/v1".into());
    draft.op.set("GetUser".into());
    draft.from.set("X-Signature123".into());
    draft
        .to
        .set(r#"{{hmac_sha256("dev-secret", req.body)}}"#.into());

    view()
        .w(px(720.0))
        .h(px(640.0))
        .flex_col()
        .child(quick_add_section(
            RuleEditTarget::from_profiles(profiles),
            controls,
            draft,
            signal(true),
        ))
        .child(
            view()
                .role(AccessibilityRole::Button)
                .on_press(move || switch_quick_kind(draft, 6))
                .child(text("btn_same")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .on_press(move || switch_quick_kind(draft, 4))
                .child(text("btn_to_break")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .on_press(move || {
                    draft.from.set("X-Debug:1".into());
                    draft.to.set("error".into());
                    switch_quick_kind(draft, 5);
                })
                .child(text("btn_to_break_res")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .on_press(move || switch_quick_kind(draft, 3))
                .child(text("btn_to_delay")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .on_press(move || draft.from.set("2000ms".into()))
                .child(text("btn_seed_delay")),
        )
        .child(text(move || {
            format!(
                "DRAFT|{}|{}|{}|{}|{}|{}",
                draft.kind.get(),
                draft.host.get(),
                draft.path.get(),
                draft.op.get(),
                draft.from.get(),
                draft.to.get(),
            )
        }))
}

fn find_input_by_exact_placeholder(tree: &HeadlessTree, placeholder: &str) -> Option<NodeId> {
    tree.live_node_ids().into_iter().find(|id| {
        tree.kinds.get(id) == Some(&ViewKind::Input)
            && tree.placeholders.get(id).is_some_and(|p| p == placeholder)
    })
}

#[test]
fn switching_quick_rule_kind_clears_incompatible_action_inputs_and_preserves_target() {
    assert!(quick_kind_shares_action_inputs(6, 6));
    assert!(quick_kind_shares_action_inputs(0, 0));
    assert!(quick_kind_shares_action_inputs(4, 5));
    assert!(quick_kind_shares_action_inputs(5, 4));
    assert!(!quick_kind_shares_action_inputs(6, 4));
    assert!(!quick_kind_shares_action_inputs(0, 3));
    assert_eq!(quick_action_input_group(4), quick_action_input_group(5));
    assert_ne!(quick_action_input_group(6), quick_action_input_group(4));

    let (mut core, mut tree) = mount::<QuickKindSwitchHarness>(Size::new(px(720.0), px(640.0)));
    assert!(tree.has_text(
        r#"DRAFT|6|api.vicanso.dev|/v1|GetUser|X-Signature123|{{hmac_sha256("dev-secret", req.body)}}"#
    ));
    let header_from_id = find_input_by_exact_placeholder(&tree, "Header name: X-Debug").unwrap();
    let header_to_id = find_input_by_exact_placeholder(&tree, "Value (empty to delete)").unwrap();

    assert!(tree.press_text(&mut core, "btn_same"));
    assert_eq!(
        find_input_by_exact_placeholder(&tree, "Value (empty to delete)"),
        Some(header_to_id)
    );

    assert!(tree.press_text(&mut core, "btn_to_break"));
    assert!(tree.has_text("DRAFT|4|api.vicanso.dev|/v1|GetUser||"));
    let live_ids = tree.live_node_ids();
    assert!(!live_ids.contains(&header_from_id) && !live_ids.contains(&header_to_id));
    let break_from_id =
        find_input_by_exact_placeholder(&tree, "Header cond (optional): X-Debug:1").unwrap();
    let break_to_id =
        find_input_by_exact_placeholder(&tree, "Body substr (optional): error").unwrap();

    assert!(tree.press_text(&mut core, "btn_to_break_res"));
    assert!(tree.has_text("DRAFT|5|api.vicanso.dev|/v1|GetUser|X-Debug:1|error"));
    assert_eq!(
        find_input_by_exact_placeholder(&tree, "Header cond (optional): X-Debug:1"),
        Some(break_from_id)
    );
    assert_eq!(
        find_input_by_exact_placeholder(&tree, "Body substr (optional): error"),
        Some(break_to_id)
    );

    assert!(tree.press_text(&mut core, "btn_to_delay"));
    assert!(tree.has_text("DRAFT|3|api.vicanso.dev|/v1|GetUser||"));
    assert!(find_input_by_exact_placeholder(&tree, "Body substr (optional): error").is_none());
    assert!(find_input_by_exact_placeholder(&tree, "Delay duration: 2000ms or 2s").is_some());

    assert!(tree.press_text(&mut core, "btn_seed_delay"));
    assert!(tree.has_text("DRAFT|3|api.vicanso.dev|/v1|GetUser|2000ms|"));
    assert!(tree.press_text(&mut core, "Delay") && tree.press_text(&mut core, "Break"));
    assert!(tree.has_text("DRAFT|4|api.vicanso.dev|/v1|GetUser||"));
    assert!(find_input_by_exact_placeholder(&tree, "Body substr (optional): error").is_some());
}

#[component]
fn DelayBodyHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("delay-body-cond");
    let profiles = make_profiles();
    let draft = make_rule_draft();
    view()
        .w(px(760.0))
        .h(px(840.0))
        .flex_col()
        .child(rules_panel(profiles, controls, draft))
        .child(text(move || format!("RULES_NOW:{}", profiles.rules.get())))
}

#[test]
fn quick_rule_delay_res_and_body_condition_dirty_switch_roundtrip_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<DelayBodyHarness>(Size::new(px(760.0), px(840.0)));

        let delay_lbl = t(lang, "延迟", "Delay");
        let local_lbl = t(lang, "文件", "File");
        let resolve_lbl = t(lang, "解析", "Resolve");
        let host_ph = t(lang, "域名（*）", "Host (*)");
        let path_ph = t(lang, "路径（*）", "Path (*)");
        let body_ph = t(
            lang,
            "请求体包含（可选）: createOrder",
            "Req body contains (opt): createOrder",
        );
        let hdr_ph = t(
            lang,
            "请求头条件（可选）: X-Env:gray",
            "Req header cond (opt): X-Env:gray",
        );
        let delay_ph = t(
            lang,
            "延迟时长: 2000ms 或 2s",
            "Delay duration: 2000ms or 2s",
        );
        let res_lbl = t(lang, "响应", "Res");

        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, delay_lbl));
        assert!(
            tree.has_text(t(lang, "按类型配置规则", "Configure Rule")) && tree.has_text("Body")
        );
        assert!(tree.press_text(&mut core, "Body") && tree.press_text(&mut core, res_lbl));

        let host_id = find_input_by_exact_placeholder(&tree, host_ph).unwrap();
        let path_id = find_input_by_exact_placeholder(&tree, path_ph).unwrap();
        let body_id = find_input_by_exact_placeholder(&tree, body_ph).unwrap();
        let hdr_id = find_input_by_exact_placeholder(&tree, hdr_ph).unwrap();
        let delay_id = find_input_by_exact_placeholder(&tree, delay_ph).unwrap();

        tree.set_input_text(
            &mut core,
            host_id,
            EventKind::ChangeText,
            "api.vicanso.dev",
            1,
        );
        tree.set_input_text(&mut core, path_id, EventKind::ChangeText, "/rpc", 1);
        tree.set_input_text(
            &mut core,
            body_id,
            EventKind::ChangeText,
            "\"cmd\":\"pay\"",
            1,
        );
        tree.set_input_text(&mut core, hdr_id, EventKind::ChangeText, "X-Env:gray", 1);
        tree.set_input_text(&mut core, delay_id, EventKind::ChangeText, "1500ms", 1);

        assert!(tree.press_text(&mut core, delay_lbl) && tree.has_text(resolve_lbl));
        assert!(tree.press_escape(&mut core, false) && !tree.has_text(resolve_lbl));
        assert!(tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));
        assert!(find_input_by_exact_placeholder(&tree, body_ph).is_some());

        assert!(tree.press_text(&mut core, delay_lbl) && tree.press_text(&mut core, local_lbl));
        assert!(find_input_by_exact_placeholder(&tree, delay_ph).is_none());
        assert!(find_input_by_exact_placeholder(&tree, body_ph).is_some());
        assert!(find_input_by_exact_placeholder(&tree, hdr_ph).is_some());

        assert!(tree.press_text(&mut core, local_lbl) && tree.press_text(&mut core, resolve_lbl));
        assert!(find_input_by_exact_placeholder(&tree, body_ph).is_none());
        assert!(find_input_by_exact_placeholder(&tree, hdr_ph).is_none());

        assert!(tree.press_text(&mut core, resolve_lbl) && tree.press_text(&mut core, delay_lbl));
        assert!(find_input_by_exact_placeholder(&tree, body_ph).is_some());
        let delay_id2 = find_input_by_exact_placeholder(&tree, delay_ph).unwrap();
        tree.set_input_text(&mut core, delay_id2, EventKind::ChangeText, "1500ms", 1);
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));

        let expected = "delay api.vicanso.dev/rpc res 1500ms header=X-Env:gray \"body=\\\"cmd\\\":\\\"pay\\\"\"\n";
        assert!(tree.has_text(&format!("RULES_NOW:{expected}")));

        assert!(tree.press_text(&mut core, t(lang, "管理单条", "Manage")));
        let assist_chip = "#1 delay api.vicanso.dev/rpc res 1500ms header=X-Env:gray \"body=\\\"cmd\\\":\\\"pay\\\"\"";
        assert!(tree.press_text(&mut core, assist_chip));
        assert!(tree.has_text(t(lang, "编辑第 1 行", "Editing line 1")));
        assert!(tree.press_text(&mut core, t(lang, "关闭", "Close")));
        assert!(!tree.has_text(t(lang, "按类型配置规则", "Configure Rule")));

        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, delay_lbl));
        assert!(find_input_by_exact_placeholder(&tree, body_ph).is_none());
        assert!(find_input_by_exact_placeholder(&tree, hdr_ph).is_none());
    }
}

#[tokio::test]
async fn preset_sync_bar_shows_diff_and_discards_with_two_step_confirm_zh_en() {
    #[component]
    fn SyncDiscardHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("preset-sync-discard");
        let profiles = make_profiles();
        let draft = make_rule_draft();
        profiles.saved.set(vec![config::SavedProfile {
            name: "test".into(),
            filter: "host:api.vicanso.dev".into(),
            bypass_hosts: String::new(),
            rules: "cors *".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        }]);
        profiles.name.set("test".into());
        profiles.filter.set("host:api.vicanso.dev".into());
        profiles.rules.set("cors *".into());
        profiles.rules_on.set(true);
        profiles.breaks_on.set(true);

        view()
            .w(px(720.0))
            .h(px(360.0))
            .flex_col()
            .child(
                view()
                    .role(AccessibilityRole::Button)
                    .on_press(move || {
                        profiles.filter.set("host:api.vicanso.dev path:/v2".into());
                        profiles.breaks_on.set(false);
                        draft.kind.set(4);
                        draft.host.set("api.vicanso.dev".into());
                        draft.path.set("/v1".into());
                    })
                    .child(text("DIRTY_ALL")),
            )
            .child(
                view()
                    .role(AccessibilityRole::Button)
                    .on_press(move || {
                        profiles.filter.set("host:cdn.vicanso.dev".into());
                    })
                    .child(text("DIRTY_CDN")),
            )
            .child(
                view()
                    .role(AccessibilityRole::Button)
                    .on_press(move || {
                        profiles.filter.set("host:api.vicanso.dev".into());
                    })
                    .child(text("DIRTY_API")),
            )
            .child(text(move || {
                format!(
                    "SNAP|{}|{}|{}|{}",
                    profiles.filter.get(),
                    profiles.rules.get(),
                    profiles.breaks_on.get(),
                    draft.host.get(),
                )
            }))
            .child(preset_sync_bar(profiles, draft, controls))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<SyncDiscardHarness>(Size::new(px(720.0), px(360.0)));
        assert!(!tree.has_text(t(lang, "更新预设", "Update preset")));
        assert!(!tree.has_text(t(lang, "丢弃", "Discard")));

        // Dirty filter + toggle + quick-rule draft -> status lists every changed part.
        assert!(tree.press_text(&mut core, "DIRTY_ALL"));
        assert!(tree.has_text(t(
            lang,
            "预设「test」未保存：过滤、规则（含草稿）、断点开关",
            "Preset \"test\" unsaved: Filter, Rules (incl. draft), Breaks toggle",
        )));
        assert!(tree.has_text(t(lang, "丢弃", "Discard")));

        // First click arms confirm state without reverting workspace changes.
        assert!(tree.press_text(&mut core, t(lang, "丢弃", "Discard")));
        assert!(tree.has_text(t(lang, "确认丢弃", "Confirm")));
        assert!(tree.has_text("SNAP|host:api.vicanso.dev path:/v2|cors *|false|api.vicanso.dev"));

        // Second click discards all edits + draft and returns preset to Clean.
        assert!(tree.press_text(&mut core, t(lang, "确认丢弃", "Confirm")));
        assert!(tree.has_text("SNAP|host:api.vicanso.dev|cors *|true|"));
        assert!(!tree.has_text(t(lang, "更新预设", "Update preset")));
        assert!(!tree.has_text(t(lang, "丢弃", "Discard")));

        // Arming Discard then clicking Update preset clears pending confirm state cleanly.
        assert!(tree.press_text(&mut core, "DIRTY_CDN"));
        assert!(tree.press_text(&mut core, t(lang, "丢弃", "Discard")));
        assert!(tree.has_text(t(lang, "确认丢弃", "Confirm")));
        assert!(tree.press_text(&mut core, t(lang, "更新预设", "Update preset")));
        assert!(!tree.has_text(t(lang, "更新预设", "Update preset")));

        assert!(tree.press_text(&mut core, "DIRTY_API"));
        assert!(tree.has_text(t(lang, "丢弃", "Discard")));
        assert!(!tree.has_text(t(lang, "确认丢弃", "Confirm")));
    }
}

#[tokio::test]
async fn rules_quick_add_webhook_only_and_switch_clears_dirty_fields_zh_en() {
    thread_local! {
        static PICKER_DIR: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    }

    #[component]
    fn WebhookQuickAddHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("rules-webhook-only");
        PICKER_DIR.with(|slot| *slot.borrow_mut() = Some(controls.hub.ca.dir().to_path_buf()));

        let profiles = make_profiles();
        let draft = make_rule_draft();
        draft.kind.set(15);
        let quick_open = signal(true);

        view()
            .w(px(760.0))
            .h(px(720.0))
            .flex_col()
            .child(quick_add_section(
                RuleEditTarget::from_profiles(profiles),
                controls,
                draft,
                quick_open,
            ))
            .child(
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .on_press(move || {
                        draft.host.set("api.vicanso.dev".into());
                        draft.from.set("@legacy-script".into());
                        draft.to.set(String::new());
                        quick_open.set(true);
                    })
                    .child(text("PREP_LEGACY_AT_ID")),
            )
            .child(
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .on_press(move || {
                        draft.host.set("api.vicanso.dev".into());
                        draft.from.set("http://127.0.0.1:9100/webhook".into());
                        draft.to.set("both 1500ms".into());
                        quick_open.set(true);
                    })
                    .child(text("PREP_VALID_WEBHOOK")),
            )
            .child(
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .on_press(move || switch_quick_kind(draft, 0))
                    .child(text("SWITCH_TO_REPLACE")),
            )
            .child(text(move || {
                format!(
                    "WEBHOOK_HUD|kind={}|host={}|from={}|to={}|res={}|rules={}",
                    draft.kind.get(),
                    draft.host.get(),
                    draft.from.get(),
                    draft.to.get(),
                    draft.modes.req_res.get(),
                    profiles.rules.get().replace('\n', ";"),
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<WebhookQuickAddHarness>(Size::new(px(760.0), px(720.0)));
        let _cleanup = TempCleanup(PICKER_DIR.with(|slot| slot.borrow().clone().unwrap()));

        // 1. Rules UI exposes Webhook (never @id script picker or hook/preview hints).
        assert!(tree.has_text("Webhook"));
        assert!(!tree.has_text(t(lang, "选择脚本", "Scripts")));
        assert!(!tree.has_text_containing("@my-hook"));
        assert!(!tree.has_text_containing("preview"));
        assert!(!tree.has_text(t(lang, "脚本勾子", "Hooks")));

        // 2. Legacy `@id` input is rejected by validation and cannot be added.
        assert!(tree.press_text(&mut core, "PREP_LEGACY_AT_ID"));
        assert!(tree.has_text(t(
            lang,
            "请输入本机回环 Webhook URL（http://127.0.0.1 或 ::1）",
            "Enter a local loopback Webhook URL (http://127.0.0.1 or ::1)",
        )));

        // 3. Valid loopback URL adds a `webhook` rule cleanly.
        assert!(tree.press_text(&mut core, "PREP_VALID_WEBHOOK"));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(
            tree.has_text_containing(
                "rules=webhook api.vicanso.dev http://127.0.0.1:9100/webhook both timeout=1500ms;"
            ),
            "after Add in {lang:?}, texts={:?}",
            tree.all_live_texts()
        );

        // 4. Re-prepare dirty Webhook fields and switch Webhook -> Replace: host stays, action fields clear.
        assert!(tree.press_text(&mut core, "PREP_VALID_WEBHOOK"));
        assert!(tree.press_text(&mut core, "SWITCH_TO_REPLACE"));
        assert!(tree.has_text_containing("WEBHOOK_HUD|kind=0|host=api.vicanso.dev|from=|to=|"));
    }
}

#[test]
fn upstream_quick_rule_ui_roundtrip_and_grouped_menu() {
    #[component]
    fn UpstreamQuickAddHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("upstream-quick-add");
        let profiles = make_profiles();
        let draft = make_rule_draft();
        view()
            .w(px(760.0))
            .h(px(860.0))
            .flex_col()
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(rules_panel(profiles, controls, draft)),
            )
            .child(
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .on_press(move || {
                        let ok = fill_draft_signals_from_rule_line(
                            "upstream api.vicanso.dev/v1 direct op=PayOp header=X-Env:gray",
                            draft,
                        );
                        assert!(ok);
                    })
                    .child(text("FILL_UPSTREAM_LINE")),
            )
            .child(text(move || {
                format!(
                    "UPSTREAM_HUD|kind={}|host={}|path={}|op={}|hdr={}|from={}|rules={}",
                    draft.kind.get(),
                    draft.host.get(),
                    draft.path.get(),
                    draft.op.get(),
                    draft.req_header.get(),
                    draft.from.get(),
                    profiles.rules.get().replace('\n', ";"),
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount::<UpstreamQuickAddHarness>(Size::new(px(760.0), px(860.0)));

        let upstream_lbl = t(lang, "上游", "Upstream");
        let host_ph = t(lang, "域名（*）", "Host (*)");
        let from_ph = t(
            lang,
            "目标代理或直连: http://127.0.0.1:8888 / socks5h://... / direct",
            "Target proxy or direct: http://127.0.0.1:8888 / socks5h://... / direct",
        );

        let replace_lbl = t(lang, "替换", "Replace");
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, replace_lbl));
        assert!(tree.press_text(&mut core, replace_lbl));
        assert!(
            tree.has_text(upstream_lbl),
            "missing {upstream_lbl:?} in {lang:?}, texts={:?}",
            tree.all_live_texts()
        );
        assert!(tree.press_text(&mut core, upstream_lbl));
        assert!(tree.has_text("upstream api.example.com socks5h://127.0.0.1:1080"));

        let host_id = find_input_by_exact_placeholder(&tree, host_ph).unwrap();
        let from_id = find_input_by_exact_placeholder(&tree, from_ph).unwrap();
        tree.set_input_text(
            &mut core,
            host_id,
            EventKind::ChangeText,
            "a.vicanso.dev",
            1,
        );
        tree.set_input_text(&mut core, from_id, EventKind::ChangeText, "bad-upstream", 1);
        assert!(tree.has_text(t(
            lang,
            "请输入 direct 或以 http:// / https:// / ntlm:// / socks5:// / socks5h:// 开头的上游地址",
            "Enter direct or a URL starting with http://, https://, ntlm://, socks5://, or socks5h://",
        )));

        tree.set_input_text(
            &mut core,
            from_id,
            EventKind::ChangeText,
            "socks5h://127.0.0.1:1080",
            1,
        );
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(
            tree.has_text_containing("rules=upstream a.vicanso.dev socks5h://127.0.0.1:1080;"),
            "after Add in {lang:?}, texts={:?}",
            tree.all_live_texts()
        );

        assert!(tree.press_text(&mut core, "FILL_UPSTREAM_LINE"));
        assert!(tree.has_text_containing(
            "UPSTREAM_HUD|kind=16|host=api.vicanso.dev|path=/v1|op=PayOp|hdr=X-Env:gray|from=direct|"
        ));
    }
}

#[test]
fn ws_replace_quick_rule_builder_and_example_roundtrip() {
    #[component]
    fn WsReplaceQuickAddHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("ws-replace-quick-add");
        let profiles = make_profiles();
        let draft = make_rule_draft();
        view()
            .w(px(760.0))
            .h(px(860.0))
            .flex_col()
            .child(rules_panel(profiles, controls, draft))
            .child(text(move || {
                format!("RULES={}", profiles.rules.get().replace('\n', ";"))
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount::<WsReplaceQuickAddHarness>(Size::new(px(760.0), px(860.0)));
        let replace_lbl = t(lang, "替换", "Replace");
        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        assert!(tree.press_text(&mut core, replace_lbl));
        assert!(tree.press_text(&mut core, replace_lbl));
        let ws_lbl = t(lang, "WS 替换", "WS Replace");
        assert!(tree.has_text(ws_lbl));
        assert!(tree.press_text(&mut core, ws_lbl));
        assert!(tree.has_text(r#"ws-replace api.vicanso.dev/ws both "old" -> "new""#));
        assert!(tree.press_text(&mut core, t(lang, "填入示例", "Use example")));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(tree.has_text_containing(r#"RULES=ws-replace api.vicanso.dev/ws"#));
    }
}
