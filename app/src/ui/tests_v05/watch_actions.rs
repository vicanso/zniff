//! Headless UI tests for Watch rule actions (`auto_pin`, `auto_color`, `auto_comment`,
//! loopback `webhook_url` validation), dirty `A -> B` action editor transitions, and evaluation.

use super::*;
use crate::session::{FlowColor, FlowDraft, Protocol};
use nsh_core::{EventKind, NodeId};
use std::cell::Cell;

thread_local! {
    static WATCH_TEST_LANG: Cell<Lang> = const { Cell::new(Lang::Zh) };
}

fn find_input_id(tree: &HeadlessTree, label: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
        .unwrap_or_else(|| panic!("input label not found: {label}"))
}

fn find_input_id_by_placeholder(tree: &HeadlessTree, placeholder: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| tree.placeholders.get(id).is_some_and(|p| p == placeholder))
        .unwrap_or_else(|| panic!("input placeholder not found: {placeholder}"))
}

fn seeded_ab_rules() -> Vec<config::WatchRule> {
    vec![
        config::WatchRule {
            name: "Pay 5xx".into(),
            filter: "status:5xx host:pay.vicanso.dev".into(),
            enabled: true,
            auto_pin: true,
            auto_color: Some("red".into()),
            auto_comment: "[oncall]".into(),
            webhook_url: "http://127.0.0.1:9100/a".into(),
        },
        config::WatchRule {
            name: "Auth 4xx".into(),
            filter: "status:4xx host:auth.vicanso.dev".into(),
            enabled: true,
            auto_pin: false,
            auto_color: Some("blue".into()),
            auto_comment: "[auth]".into(),
            webhook_url: String::new(),
        },
    ]
}

fn eval_once_on_pay_flow(controls: &Controls, rules: &[config::WatchRule]) -> u64 {
    let mut tracker = crate::watch::WatchTracker::default();
    let _ = controls.hub.with_session(|s| tracker.evaluate(rules, s));
    let flow_id = controls.hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "pay.vicanso.dev".into(),
        path: "/v1/pay".into(),
        url: "https://pay.vicanso.dev/v1/pay".into(),
        request_headers: vec![],
    });
    controls.hub.set_response_for_test(flow_id, 502, vec![]);
    let ev = controls.hub.with_session(|s| tracker.evaluate(rules, s));
    crate::watch::apply_watch_actions(&controls.hub, &ev.actions, |_, _| {});
    flow_id
}

fn format_watch_hud(
    controls: &Controls,
    rules: Signal<Vec<config::WatchRule>>,
    selected: Signal<Option<u64>>,
) -> String {
    let list = rules.get();
    let summary = list
        .iter()
        .map(|r| {
            format!(
                "{}:{}:{}:{}:{}",
                r.filter,
                r.auto_pin,
                r.auto_color.as_deref().unwrap_or("-"),
                r.auto_comment,
                r.webhook_url
            )
        })
        .collect::<Vec<_>>()
        .join("||");
    let flow_state = selected
        .get()
        .and_then(|id| {
            controls.hub.with_session(|s| {
                s.get(id).map(|f| {
                    format!(
                        "PIN={}|COL={}|CMT={}",
                        f.pinned,
                        f.color().unwrap_or("-"),
                        f.comment
                    )
                })
            })
        })
        .unwrap_or_default();
    format!("CNT={}|RULES={summary}|{flow_state}", list.len())
}

#[component]
fn WatchActionsHarness() -> impl IntoElement {
    let lang = WATCH_TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("watch-actions");
    let open = signal(true);
    let rules: Signal<Vec<config::WatchRule>> = signal(Vec::new());
    let eval = signal(crate::watch::WatchEvaluation::default());
    let selected = signal(None);
    let (controls_eval, controls_view) = (controls.clone(), controls.clone());

    view()
        .w(px(640.0))
        .h(px(640.0))
        .flex_col()
        .gap_2()
        .child(
            button()
                .accessibility_label(Some(SharedString::from("SEED_AB")))
                .on_press(move || rules.set(seeded_ab_rules())),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("CLOSE_POPOVER")))
                .on_press(move || open.set(false)),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("OPEN_POPOVER")))
                .on_press(move || open.set(true)),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("EVAL_ONCE")))
                .on_press(move || {
                    let flow_id = eval_once_on_pay_flow(&controls_eval, &rules.get_untracked());
                    selected.set(Some(flow_id));
                }),
        )
        .child(text(move || {
            format_watch_hud(&controls_view, rules, selected)
        }))
        .child(watch_popover(WatchPopoverProps {
            open,
            rules,
            eval,
            effective_filter: signal(String::new()),
            list_filter: signal(String::new()),
            selected,
            active_tab: signal(LIVE_TAB_ID),
            baseline: signal(None),
            primary_filter: signal(String::new()),
            filter_enabled: signal(false),
            controls,
        }))
}

#[tokio::test]
async fn watch_popover_actions_validation_and_dirty_ab_editor_transitions_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        WATCH_TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<WatchActionsHarness>(Size::new(px(640.0), px(640.0)));

        let filter_ph = t(
            lang,
            "过滤表达式（如 status:5xx host:api.vicanso.dev）",
            "Filter expr (e.g. status:5xx host:api.vicanso.dev)",
        );
        let filter_id = find_input_id_by_placeholder(&tree, filter_ph);
        tree.set_input_text(
            &mut core,
            filter_id,
            EventKind::ChangeText,
            "status:5xx host:pay.vicanso.dev",
            1,
        );

        assert!(tree.press_label(&mut core, t(lang, "配置自动动作", "Configure auto actions")));
        assert!(tree.press_label(
            &mut core,
            t(lang, "自动星标命中流量", "Auto-pin matched flows")
        ));
        let red_lbl = format!(
            "{} {}",
            t(lang, "自动颜色", "Auto color"),
            FlowColor::Red.label_full(lang)
        );
        assert!(tree.press_label(&mut core, &red_lbl));

        let cmt_id = find_input_id(&tree, t(lang, "自动附加备注标签", "Auto tag comment"));
        tree.set_input_text(&mut core, cmt_id, EventKind::ChangeText, "[oncall]", 1);

        let hook_id = find_input_id(&tree, t(lang, "回环 Webhook 地址", "Loopback webhook URL"));
        tree.set_input_text(
            &mut core,
            hook_id,
            EventKind::ChangeText,
            "https://evil.vicanso.dev/hook",
            1,
        );
        let bad_hook_err = t(
            lang,
            "仅允许本机回环地址 http(s)://127.0.0.1、localhost 或 [::1]",
            "Loopback only: http(s)://127.0.0.1, localhost, or [::1]",
        );
        assert!(tree.has_text(bad_hook_err));

        // Add remains blocked while webhook URL is non-loopback.
        assert!(tree.press_label(&mut core, t(lang, "添加提醒规则", "Add watch rule")));
        assert!(tree.has_text_containing("CNT=0|"));

        // Fix to loopback URL -> inline error vanishes -> Add succeeds and resets draft.
        let hook_id = find_input_id(&tree, t(lang, "回环 Webhook 地址", "Loopback webhook URL"));
        tree.set_input_text(
            &mut core,
            hook_id,
            EventKind::ChangeText,
            "http://127.0.0.1:9100/watch",
            2,
        );
        assert!(!tree.has_text(bad_hook_err));
        assert!(tree.press_label(&mut core, t(lang, "添加提醒规则", "Add watch rule")));
        assert!(tree.has_text_containing(
            "CNT=1|RULES=status:5xx host:pay.vicanso.dev:true:red:[oncall]:http://127.0.0.1:9100/watch"
        ));

        // Evaluating against live flow applies pin, red highlight, and tag comment automatically.
        assert!(tree.press_label(&mut core, "EVAL_ONCE"));
        assert!(tree.has_text_containing("PIN=true|COL=red|CMT=[oncall]"));

        // Seed A and B, dirty-edit A, switch directly to B -> A's unsaved edits must not leak or save.
        assert!(tree.press_label(&mut core, "SEED_AB"));
        let edit_a = format!(
            "{}: status:5xx host:pay.vicanso.dev",
            t(lang, "编辑自动动作", "Edit auto actions")
        );
        let edit_b = format!(
            "{}: status:4xx host:auth.vicanso.dev",
            t(lang, "编辑自动动作", "Edit auto actions")
        );
        assert!(tree.press_label(&mut core, &edit_a));
        let edit_hook = find_input_id(&tree, t(lang, "回环 Webhook 地址", "Loopback webhook URL"));
        tree.set_input_text(
            &mut core,
            edit_hook,
            EventKind::ChangeText,
            "https://bad.vicanso.dev/x",
            3,
        );
        assert!(tree.has_text(bad_hook_err));

        // Switch directly A -> B: error clears, B's own `[auth]` is loaded, A remains pristine.
        assert!(tree.press_label(&mut core, &edit_b));
        assert!(!tree.has_text(bad_hook_err));

        let edit_cmt_b = find_input_id(&tree, t(lang, "自动附加备注标签", "Auto tag comment"));
        tree.set_input_text(&mut core, edit_cmt_b, EventKind::ChangeText, "[auth-v2]", 2);
        assert!(tree.press_label(&mut core, t(lang, "保存提醒动作", "Save watch actions")));
        assert!(tree.has_text_containing(
            "status:5xx host:pay.vicanso.dev:true:red:[oncall]:http://127.0.0.1:9100/a"
        ));
        assert!(tree.has_text_containing("status:4xx host:auth.vicanso.dev:false:blue:[auth-v2]:"));

        // Open editor on A then close popover -> editor closes and resets cleanly on reopen.
        assert!(tree.press_label(&mut core, &edit_a));
        assert!(tree.has_text(t(lang, "保存动作", "Save actions")));
        assert!(tree.press_label(&mut core, "CLOSE_POPOVER"));
        assert!(tree.press_label(&mut core, "OPEN_POPOVER"));
        assert!(!tree.has_text(t(lang, "保存动作", "Save actions")));

        // Open editor on A with dirty webhook error, dismiss via Escape -> resets on reopen.
        assert!(tree.press_label(&mut core, &edit_a));
        let esc_hook = find_input_id(&tree, t(lang, "回环 Webhook 地址", "Loopback webhook URL"));
        tree.set_input_text(
            &mut core,
            esc_hook,
            EventKind::ChangeText,
            "https://dirty.vicanso.dev/hook",
            4,
        );
        assert!(tree.has_text(bad_hook_err));
        assert!(tree.press_escape(&mut core, true));
        assert!(tree.press_label(&mut core, "OPEN_POPOVER"));
        assert!(!tree.has_text(t(lang, "保存动作", "Save actions")));
        assert!(!tree.has_text(bad_hook_err));
    }
}
