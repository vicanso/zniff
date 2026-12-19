#![cfg(test)]

use std::cell::RefCell;

use zniff_core::{allow_hosts, i18n::Lang, llm_stream, present, session};

use crate::allow_denied_summary::allow_denied_summary_view;
use crate::body_search::{BodySearchSignals, body_search_empty_state, body_search_view};
use crate::detail_diff::{DiffCardSignals, diff_card_view};
use crate::detail_timing::summary_timing_bar;
use crate::filter_autocomplete::{
    FilterSuggestionsCatalog, filter_assist_input, filter_syntax_error_inline,
};
use crate::filter_tokens::{ERR_ALIASES, filter_chip};
use crate::json_tree::{JsonBody, json_tree_panel};
use crate::kit::{ControlSize, TOUCH_TARGET_MIN_PT, current_density, ui_toast_card};
use crate::llm_view::{LlmCopyKind, llm_stream_panel};
use crate::prelude::*;
use crate::primitives::HeaderLine;
use crate::rule_badges::rule_badges_strip;
use crate::test_harness::{
    android_phone_env, desktop_env, ios_phone_env, mount_env, provide_base_contexts,
};

thread_local! {
    static COPIED_LLM: RefCell<Vec<(LlmCopyKind, String)>> = const { RefCell::new(Vec::new()) };
    static FOCUSED_HITS: RefCell<Vec<session::RuleHit>> = const { RefCell::new(Vec::new()) };
    static ALLOWED_HOSTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static RESET_COUNT: Cell<usize> = const { Cell::new(0) };
    static CLEAR_BASELINE_COUNT: Cell<usize> = const { Cell::new(0) };
    static JUMP_PAGE_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[component]
fn TimingAndBadgesHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let timing = signal(present::TimingBreakdown {
        dns_ms: Some(12),
        tcp_ms: Some(25),
        tls_ms: Some(40),
        wait_ms: Some(85),
        download_ms: Some(15),
        total_ms: 177,
        reused: false,
        tls_version: "TLS 1.3".into(),
        client_cert: "/tmp/client.pem".into(),
        server_addr: "127.0.0.1:443".into(),
    });
    let hits = signal(vec![session::RuleHit {
        group_name: Some("qa".into()),
        line_no: 2,
        verb: "break-req".into(),
    }]);
    let rules_summary = signal(String::new());
    let gql_badge = signal("query GetUser".into());

    view()
        .w(px(420.0))
        .flex_col()
        .gap_2()
        .child(text(move || format!("DENSITY|{:?}", current_density())))
        .child(summary_timing_bar(timing))
        .child(rule_badges_strip(hits, rules_summary, gql_badge, |hit| {
            FOCUSED_HITS.with(|list| list.borrow_mut().push(hit));
        }))
}

#[test]
fn headless_timing_bar_and_rule_badges_adapt_compact_vs_touch() {
    FOCUSED_HITS.with(|list| list.borrow_mut().clear());
    let size = Size::new(px(480.0), px(640.0));
    let mut env = desktop_env(size);
    let (mut core, mut tree) = mount_env::<TimingAndBadgesHarness>(size, Some(env));

    assert!(tree.has_text("DENSITY|Compact"));
    assert!(tree.has_text("New conn"));
    assert!(tree.has_text("TLS 1.3"));
    assert!(tree.has_text("query GetUser"));
    assert!(tree.has_text("[qa] break-req #2"));

    let badge_id = tree.node_id_by_label("[qa] break-req #2");
    assert!(tree.abs_frame(badge_id).size.height.0 < TOUCH_TARGET_MIN_PT);

    env.os = nsh_core::platform::Os::Ios;
    env.idiom = nsh_core::platform::Idiom::Phone;
    core.set_environment(env);
    tree.pump(&mut core);

    assert!(tree.has_text("DENSITY|Touch"));
    let badge_id = tree.node_id_by_label("[qa] break-req #2");
    assert!(tree.abs_frame(badge_id).size.height.0 >= 28.0);
    assert!(
        tree.effective_touch_size(badge_id).height.0 >= TOUCH_TARGET_MIN_PT,
        "touch badge effective hitbox height should reach >= 44pt"
    );

    assert!(tree.press_label(&mut core, "[qa] break-req #2"));
    FOCUSED_HITS.with(|list| {
        let borrowed = list.borrow();
        assert_eq!(borrowed.len(), 1);
        assert_eq!(borrowed[0].line_no, 2);
        assert_eq!(borrowed[0].group_name.as_deref(), Some("qa"));
    });
}

#[component]
fn LlmPanelHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let summary = signal(Some(llm_stream::LlmStreamSummary {
        provider: llm_stream::LlmProvider::Anthropic,
        model: Some("claude-sonnet".into()),
        finish_reason: Some("stop".into()),
        thinking: "Step 1: inspect traffic".into(),
        content: "Response ready".into(),
        tool_calls: vec![llm_stream::LlmToolCall {
            id: "call_1".into(),
            name: "fetch_host".into(),
            arguments: r#"{"host":"api.vicanso.dev"}"#.into(),
        }],
        usage: llm_stream::LlmUsage {
            input_tokens: Some(10),
            output_tokens: Some(20),
            reasoning_tokens: None,
            total_tokens: Some(30),
        },
        chunk_count: 4,
        ttft_ms: Some(90),
        total_ms: Some(300),
    }));

    view()
        .w(px(480.0))
        .flex_col()
        .child(text(move || format!("LLM|{:?}", current_density())))
        .child(llm_stream_panel(summary, |kind, payload| {
            COPIED_LLM.with(|v| v.borrow_mut().push((kind, payload)));
        }))
}

#[test]
fn headless_llm_panel_copy_targets_adapt_to_touch_and_emit_kinds() {
    COPIED_LLM.with(|v| v.borrow_mut().clear());
    let size = Size::new(px(520.0), px(720.0));
    let mut env = desktop_env(size);
    let (mut core, mut tree) = mount_env::<LlmPanelHarness>(size, Some(env));

    assert!(tree.has_text("LLM|Compact"));
    assert!(tree.has_text("Anthropic"));
    assert!(tree.has_text("claude-sonnet"));

    let copy_btn = tree.node_id_by_text_parent("Copy text");
    assert_eq!(
        tree.abs_frame(copy_btn).size.height.0,
        ControlSize::Sm.height()
    );

    env.os = nsh_core::platform::Os::Android;
    env.idiom = nsh_core::platform::Idiom::Phone;
    core.set_environment(env);
    tree.pump(&mut core);

    assert!(tree.has_text("LLM|Touch"));
    let copy_btn = tree.node_id_by_text_parent("Copy text");
    assert!(
        tree.effective_touch_size(copy_btn).height.0 >= TOUCH_TARGET_MIN_PT,
        "touch Copy text effective hitbox height should be >= 44pt"
    );
    let copy_think_btn = tree.node_id_by_text_parent("Copy");
    assert!(tree.effective_touch_size(copy_think_btn).height.0 >= TOUCH_TARGET_MIN_PT);
    let copy_args_btn = tree.node_id_by_text_parent("Copy args");
    assert!(tree.effective_touch_size(copy_args_btn).height.0 >= TOUCH_TARGET_MIN_PT);

    assert!(tree.press_text(&mut core, "Copy"));
    assert!(tree.press_text(&mut core, "Copy text"));
    assert!(tree.press_text(&mut core, "Copy args"));

    COPIED_LLM.with(|v| {
        let items = v.borrow();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].0, LlmCopyKind::Thinking);
        assert_eq!(items[1], (LlmCopyKind::Message, "Response ready".into()));
        assert_eq!(items[2].0, LlmCopyKind::ToolArgs);
        assert!(items[2].1.contains("api.vicanso.dev"));
    });
}

#[component]
fn JsonAndSearchHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let json = signal(Some(JsonBody {
        flow_id: 7,
        body_hash: 99,
        value: Arc::new(serde_json::json!({
            "service": {
                "host": "api.vicanso.dev",
                "healthy": true
            }
        })),
    }));

    let tree_search = signal(String::new());
    let body_search = signal(String::from("vicanso"));

    let body = signal(String::from("host: api.vicanso.dev\nstatus: ok"));
    let hex = signal(Vec::new());
    let form = signal(Vec::<HeaderLine>::new());
    let tree_flag = signal(false);
    let pane_width = signal(420.0_f32);
    let has_other_page = computed(|| true);

    view()
        .w(px(460.0))
        .flex_col()
        .gap_2()
        .child(text(move || format!("PANEL|{:?}", current_density())))
        .child(body_search_view(
            BodySearchSignals {
                search: body_search,
                body,
                hex,
                form,
                json,
                tree_flag,
                pane_width,
            },
            || true,
            has_other_page,
            || JUMP_PAGE_COUNT.set(JUMP_PAGE_COUNT.get() + 1),
        ))
        .child(body_search_empty_state(body_search))
        .child(json_tree_panel(json, tree_search, |_| {}))
}

#[test]
fn headless_json_tree_and_body_search_respect_compact_and_touch() {
    JUMP_PAGE_COUNT.set(0);
    let size = Size::new(px(480.0), px(720.0));
    let (mut core, mut tree) = mount_env::<JsonAndSearchHarness>(size, Some(desktop_env(size)));

    assert!(tree.has_text("PANEL|Compact"));
    let clear_chip = tree.node_id_by_label("Clear search");
    assert_eq!(
        tree.abs_frame(clear_chip).size.height.0,
        ControlSize::Xs.height()
    );
    let copy_val = tree.node_id_by_label("Copy value");
    assert_eq!(
        tree.abs_frame(copy_val).size.height.0,
        ControlSize::Xs.height()
    );

    core.set_environment(ios_phone_env(size));
    tree.pump(&mut core);
    assert!(tree.has_text("PANEL|Touch"));

    let clear_chip = tree.node_id_by_label("Clear search");
    assert!(tree.effective_touch_size(clear_chip).height.0 >= TOUCH_TARGET_MIN_PT);
    let copy_val = tree.node_id_by_label("Copy value");
    assert!(tree.effective_touch_size(copy_val).height.0 >= TOUCH_TARGET_MIN_PT);

    assert!(tree.has_text("Page · Next"));
    assert!(tree.has_text("1 ×"));

    assert!(tree.press_text(&mut core, "Page · Next"));
    assert_eq!(JUMP_PAGE_COUNT.get(), 1);

    assert!(tree.press_label(&mut core, "Clear search"));
    assert!(!tree.has_text("Page · Next"));
    assert!(!tree.has_text("1 ×"));
}

#[component]
fn AllowDeniedDiffFilterHarness() -> impl IntoElement {
    let (_, catalog) = provide_base_contexts(Lang::En);
    catalog.set(FilterSuggestionsCatalog {
        hosts: vec!["api.vicanso.dev".into()],
        ..Default::default()
    });

    let denied = signal(allow_hosts::AllowDeniedSummary {
        total: 3,
        hosts: vec![("api.vicanso.dev".into(), 3)],
    });
    let locked = signal(false);

    let diff = DiffCardSignals {
        old_value: signal("GET /v1\n".into()),
        new_value: signal("GET /v2\n".into()),
        loading: signal(false),
        scope: signal(0_u8),
        baseline_label: signal("#1".into()),
        current_id: signal(Some(2)),
        folded: signal(0_u8),
    };

    let filter_val = signal(String::from("bad:"));
    let focus_ref = element_ref();

    view()
        .w(px(460.0))
        .flex_col()
        .gap_2()
        .child(allow_denied_summary_view(
            denied,
            locked,
            || RESET_COUNT.set(RESET_COUNT.get() + 1),
            |host| ALLOWED_HOSTS.with(|list| list.borrow_mut().push(host)),
        ))
        .child(diff_card_view(diff, || {
            CLEAR_BASELINE_COUNT.set(CLEAR_BASELINE_COUNT.get() + 1);
        }))
        .child(filter_assist_input(
            filter_val,
            "Filter…",
            28.0,
            24.0,
            focus_ref,
        ))
        .child(filter_syntax_error_inline(filter_val))
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .on_press(move || filter_val.set(String::from("host:api.vicanso.dev")))
                .child(text("SET_VALID_FILTER")),
        )
}

#[test]
fn headless_allow_denied_diff_and_filter_assist_touch_targets_and_actions() {
    RESET_COUNT.set(0);
    CLEAR_BASELINE_COUNT.set(0);
    ALLOWED_HOSTS.with(|list| list.borrow_mut().clear());

    let size = Size::new(px(480.0), px(820.0));
    let (mut core, mut tree) =
        mount_env::<AllowDeniedDiffFilterHarness>(size, Some(desktop_env(size)));

    assert!(tree.has_text("3 requests denied"));
    assert!(tree.has_text("api.vicanso.dev"));
    let reset_id = tree.node_id_by_label("Reset");
    assert_eq!(tree.abs_frame(reset_id).size.height.0, 20.0);
    let allow_id = tree.node_id_by_label("Allow api.vicanso.dev");
    assert_eq!(tree.abs_frame(allow_id).size.height.0, 18.0);
    let ws_id = tree.node_id_by_label("Ignore whitespace");
    assert_eq!(
        tree.abs_frame(ws_id).size.height.0,
        ControlSize::Xs.height()
    );
    let clear_id = tree.node_id_by_label("Clear baseline");
    assert_eq!(
        tree.abs_frame(clear_id).size.height.0,
        ControlSize::Xs.height()
    );
    assert!(tree.has_text_containing("bad:"));
    assert!(
        tree.has_text("+1") && tree.has_text("-1"),
        "diff legend should render live DiffView::stats (+1/-1); texts={:?}",
        tree.collect_live_texts(nsh_core::ROOT_ID)
    );

    core.set_environment(android_phone_env(size));
    tree.pump(&mut core);

    for label in [
        "Reset",
        "Allow api.vicanso.dev",
        "Ignore whitespace",
        "Clear baseline",
    ] {
        let id = tree.node_id_by_label(label);
        assert!(
            tree.effective_touch_size(id).height.0 >= TOUCH_TARGET_MIN_PT,
            "{label} should meet 44pt minimum effective touch target height"
        );
    }

    assert!(tree.press_label(&mut core, "Allow api.vicanso.dev"));
    assert!(tree.press_label(&mut core, "Reset"));
    assert!(tree.press_label(&mut core, "Clear baseline"));
    ALLOWED_HOSTS.with(|list| assert_eq!(*list.borrow(), vec!["api.vicanso.dev".to_string()]));
    assert_eq!(RESET_COUNT.get(), 1);
    assert_eq!(CLEAR_BASELINE_COUNT.get(), 1);

    assert!(tree.press_text(&mut core, "SET_VALID_FILTER"));
    assert!(!tree.has_text_containing("bad:"));
}

#[component]
fn ToastRoleThemeAndChipHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let mode = signal(zniff_core::config::ThemeMode::System);
    let filter = signal(String::new());

    view()
        .w(px(460.0))
        .flex_col()
        .gap_2()
        .child(
            toast_stack()
                .w(px(320.0))
                .child(
                    ui_toast_card(|| true, || {})
                        .transition_status(ToastTransitionStatus::Present)
                        .accessibility_label(Some(SharedString::from("toast_alert")))
                        .child(text("Alert toast")),
                )
                .child(
                    ui_toast_card(|| false, || {})
                        .transition_status(ToastTransitionStatus::Present)
                        .accessibility_label(Some(SharedString::from("toast_status")))
                        .child(text("Status toast")),
                ),
        )
        .child(text(move || format!("THEME|{:?}", mode.get())))
        .child(theme_mode_segmented_control(mode, move |next| {
            mode.set(next)
        }))
        .child(ui_row().child(filter_chip(
            filter,
            "出错",
            "Errors",
            "status:4xx|5xx|err",
            ERR_ALIASES,
        )))
}

#[test]
fn headless_toast_roles_theme_mode_and_filter_chip_density() {
    let size = Size::new(px(480.0), px(720.0));
    let (mut core, mut tree) =
        mount_env::<ToastRoleThemeAndChipHarness>(size, Some(desktop_env(size)));

    let alert_id = tree.node_id_by_label("toast_alert");
    let status_id = tree.node_id_by_label("toast_status");
    assert_eq!(tree.roles.get(&alert_id), Some(&AccessibilityRole::Alert));
    assert_eq!(tree.roles.get(&status_id), Some(&AccessibilityRole::Status));

    assert!(tree.has_text("THEME|System"));
    assert!(tree.press_text(&mut core, "Dark"));
    assert!(tree.has_text("THEME|Dark"));
    assert!(tree.press_text(&mut core, "Light"));
    assert!(tree.has_text("THEME|Light"));
    assert!(tree.press_text(&mut core, "System"));
    assert!(tree.has_text("THEME|System"));

    let chip_id = tree.node_id_by_label("Errors");
    assert_eq!(
        tree.abs_frame(chip_id).size.height.0,
        ControlSize::Sm.height()
    );

    core.set_environment(ios_phone_env(size));
    tree.pump(&mut core);
    let chip_id_touch = tree.node_id_by_label("Errors");
    assert!(tree.abs_frame(chip_id_touch).size.height.0 >= 28.0);
    assert!(
        tree.effective_touch_size(chip_id_touch).height.0 >= TOUCH_TARGET_MIN_PT,
        "filter_chip should satisfy 44pt minimum effective touch height"
    );
    for mode_label in ["System", "Light", "Dark"] {
        let id = tree.node_id_by_label(mode_label);
        let drawn = tree.abs_frame(id).size;
        let effective = tree.effective_touch_size(id);
        assert!(
            drawn.height.0 >= 28.0
                && effective.width.0 >= TOUCH_TARGET_MIN_PT
                && effective.height.0 >= TOUCH_TARGET_MIN_PT,
            "theme radio `{mode_label}` must satisfy 44x44pt effective touch target, got drawn={}x{} effective={}x{}",
            drawn.width.0,
            drawn.height.0,
            effective.width.0,
            effective.height.0,
        );
    }
}
