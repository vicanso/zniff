use super::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, NodeId, PressEvent, ROOT_ID, ViewKind,
};
use std::cell::Cell;
#[test]
fn persisted_folded_cards_cover_content_cards_and_skip_diff() {
    let restored = folded_bits_from_config(&[
        " QUERY ".to_string(),
        "Req_Headers".to_string(),
        "res_headers".to_string(),
        "REQ_BODY".to_string(),
        "res_body".to_string(),
        "messages".to_string(),
        "diff".to_string(),
        "unknown".to_string(),
    ]);
    assert_eq!(
        restored,
        FOLD_REQ_HEADERS
            | FOLD_RES_HEADERS
            | FOLD_QUERY
            | FOLD_REQ_BODY
            | FOLD_RES_BODY
            | FOLD_MESSAGES
    );

    let canonical = folded_cards_from_bits(
        FOLD_REQ_HEADERS
            | FOLD_RES_HEADERS
            | FOLD_QUERY
            | FOLD_REQ_BODY
            | FOLD_RES_BODY
            | FOLD_MESSAGES
            | FOLD_DIFF,
    );
    assert_eq!(
        canonical,
        vec![
            "req_headers",
            "res_headers",
            "query",
            "req_body",
            "res_body",
            "messages",
        ]
    );

    let (next, persisted) = toggle_card_bits(FOLD_DIFF, FOLD_RES_BODY);
    assert_eq!(next, FOLD_DIFF | FOLD_RES_BODY);
    assert_eq!(persisted, Some(vec!["res_body".to_string()]));

    let (next, persisted) = toggle_card_bits(next, FOLD_MESSAGES);
    assert_eq!(next, FOLD_DIFF | FOLD_RES_BODY | FOLD_MESSAGES);
    assert_eq!(
        persisted,
        Some(vec!["res_body".to_string(), "messages".to_string()])
    );

    let (next, persisted) = toggle_card_bits(next, FOLD_REQ_HEADERS);
    assert_eq!(
        next,
        FOLD_DIFF | FOLD_RES_BODY | FOLD_MESSAGES | FOLD_REQ_HEADERS
    );
    assert_eq!(
        persisted,
        Some(vec![
            "req_headers".to_string(),
            "res_body".to_string(),
            "messages".to_string(),
        ])
    );

    let (next, persisted) = toggle_card_bits(next, FOLD_RES_BODY);
    assert_eq!(next, FOLD_DIFF | FOLD_MESSAGES | FOLD_REQ_HEADERS);
    assert_eq!(
        persisted,
        Some(vec!["req_headers".to_string(), "messages".to_string()])
    );

    let (toggled_diff, persisted) = toggle_card_bits(next, FOLD_DIFF);
    assert_eq!(toggled_diff, next ^ FOLD_DIFF);
    assert_eq!(persisted, None);

    assert_eq!(effective_body_bytes(256, 256, false), 256);
    assert_eq!(effective_body_bytes(12_698, 2048, false), 12_698);
    assert_eq!(effective_body_bytes(80, 100, false), 80);
    assert_eq!(effective_body_bytes(1_048_576, 5_242_880, true), 5_242_880);
    assert_eq!(effective_body_bytes(0, 3_145_728, false), 3_145_728);
}

#[test]
fn header_and_message_rows_omit_per_row_copy_buttons_and_keep_copy_all() {
    #[component]
    fn HoverRowHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("hover-row-copy");
        let headers = signal(vec![
            HeaderLine {
                key: 0,
                name: "content-type".into(),
                value: "application/json".into(),
                hint: None,
            },
            HeaderLine {
                key: 1,
                name: "x-trace-id".into(),
                value: "trace-xyz".into(),
                hint: None,
            },
            HeaderLine {
                key: 2,
                name: "authorization".into(),
                value: "Bearer secret".into(),
                hint: None,
            },
        ]);
        let shown = make_shown("http://127.0.0.1:8877/ws", Some(101), "");
        shown.messages.set(vec![
            HeaderLine {
                key: 0,
                name: "↑ text".into(),
                value: "msg-alpha".into(),
                hint: None,
            },
            HeaderLine {
                key: 1,
                name: "↓ text".into(),
                value: "msg-beta".into(),
                hint: None,
            },
        ]);
        view()
            .w(px(520.0))
            .h(px(640.0))
            .gap_3()
            .child(header_section(HeaderSectionProps {
                zh: "响应头",
                en: "Response headers",
                lines: headers,
                loading: signal(false),
                pane_width: shown.pane_width,
                folded: signal(0_u8),
                bit: FOLD_RES_HEADERS,
                controls: controls.clone(),
            }))
            .child(messages_section(shown, controls, signal(0_u8)))
    }

    let live_canvas_count = |tree: &HeadlessTree| -> usize {
        tree.live_node_ids()
            .into_iter()
            .filter(|id| tree.kinds.get(id) == Some(&ViewKind::Canvas))
            .count()
    };

    let enter_ancestors =
        |tree: &mut HeadlessTree, core: &mut Core<ApproxTextEngine>, exact: &str| {
            let text_id = tree
                .live_node_ids()
                .into_iter()
                .find(|id| tree.texts.get(id).is_some_and(|s| s == exact))
                .expect("target row text");
            let mut cur = tree.parent.get(&text_id).copied().expect("row text parent");
            for _ in 0..3 {
                core.component_event(
                    cur,
                    EventKind::MouseEnter,
                    &EventPayload::Mouse(MouseEvent::default()),
                );
                tree.pump(core);
                cur = tree.parent.get(&cur).copied().expect("ancestor view");
            }
        };

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<HoverRowHarness>(Size::new(px(520.0), px(640.0)));
        assert!(tree.has_text("x-trace-id"));
        assert!(tree.has_text("msg-alpha"));
        assert!(tree.has_text(t(lang, "复制全部", "Copy all")));
        assert_eq!(
            live_canvas_count(&tree),
            2,
            "at rest, only the 2 card chevrons should render canvases in {lang:?}"
        );

        enter_ancestors(&mut tree, &mut core, "x-trace-id");
        assert_eq!(
            live_canvas_count(&tree),
            2,
            "hovering a header row must not add a per-row copy icon in {lang:?}"
        );

        enter_ancestors(&mut tree, &mut core, "msg-alpha");
        assert_eq!(
            live_canvas_count(&tree),
            2,
            "hovering a message row must not add a per-row copy icon in {lang:?}"
        );
    }
}

#[test]
fn facet_tab_has_filter_tracks_domain_mute_and_app_tokens() {
    assert!(!facet_tab_has_filter("", 0));
    assert!(!facet_tab_has_filter("", 1));

    assert!(facet_tab_has_filter("host:api.example.com", 0));
    assert!(!facet_tab_has_filter("host:api.example.com", 1));

    assert!(facet_tab_has_filter("mute:ads.example.com", 0));
    assert!(!facet_tab_has_filter("mute:ads.example.com", 1));

    assert!(!facet_tab_has_filter("app:curl", 0));
    assert!(facet_tab_has_filter("app:curl", 1));

    assert!(facet_tab_has_filter("host:api.example.com app:curl", 0));
    assert!(facet_tab_has_filter("host:api.example.com app:curl", 1));

    assert!(!facet_tab_has_filter("type:json slow:", 0));
    assert!(!facet_tab_has_filter("type:json slow:", 1));
}

#[test]
fn facet_drawer_overlay_dismisses_on_press_outside_and_toggles_tabs() {
    use crate::session::{FacetEntry, FacetKind, SessionFacets};

    #[component]
    fn FacetOverlayHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let facets = signal(SessionFacets {
            domains: vec![FacetEntry {
                label: "api.vicanso.dev".into(),
                token: "api.vicanso.dev".into(),
                kind: FacetKind::Domain,
                count: 1,
                error_count: 0,
            }],
            apps: vec![FacetEntry {
                label: "curl".into(),
                token: "curl".into(),
                kind: FacetKind::App,
                count: 1,
                error_count: 0,
            }],
        });
        let facets_open = signal(false);
        let facet_tab = signal(0_u8);
        let filter = signal(String::new());
        view()
            .w(px(520.0))
            .h(px(640.0))
            .child(facet_quick_bar(facets, facets_open, facet_tab, filter))
            .child(facet_drawer_overlay(
                facets,
                facets_open,
                facet_tab,
                filter,
                move || facets_open.get(),
                || 360.0,
            ))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<FacetOverlayHarness>(Size::new(px(520.0), px(640.0)));
        let domains_btn = t(lang, "域名 (1)", "Domains (1)");
        let sheet_apps_tab = t(lang, "应用", "Apps");

        assert!(!tree.has_text("api.vicanso.dev"));
        assert!(tree.press_text(&mut core, domains_btn));
        assert!(tree.has_text("api.vicanso.dev"));

        // Pressing the sheet backdrop closes the left drawer.
        let modal_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.kinds.get(id) == Some(&ViewKind::Modal))
            .expect("sheet modal");
        let backdrop_id = tree
            .children
            .get(&modal_id)
            .and_then(|kids| kids.first().copied())
            .expect("sheet backdrop");
        core.component_event(
            backdrop_id,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        tree.pump(&mut core);
        assert!(
            !tree.has_text("api.vicanso.dev"),
            "backdrop press must dismiss facet sheet in {lang:?}"
        );

        // Re-open Domains, switch to Apps tab inside the sheet, then dismiss with Escape.
        assert!(tree.press_text(&mut core, domains_btn));
        assert!(tree.has_text("api.vicanso.dev"));

        assert!(tree.press_text(&mut core, sheet_apps_tab));
        assert!(!tree.has_text("api.vicanso.dev"));
        assert!(tree.has_text("curl"));

        let modal_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.kinds.get(id) == Some(&ViewKind::Modal))
            .expect("sheet modal after tab switch");
        core.component_event(modal_id, EventKind::RequestClose, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            !tree.has_text("curl"),
            "Escape/RequestClose must dismiss facet sheet in {lang:?}"
        );
    }
}

#[component]
fn ResizeHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("resize-handles");
    let list_width = signal(380.0_f32);
    let list_height = signal(320.0_f32);
    let sidebar_width = signal(SIDEBAR_WIDTH_DEFAULT);
    let layout_mode = signal(config::LayoutMode::Split);
    let sidebar_collapsed = signal(false);

    view()
        .w(px(1200.0))
        .h(px(800.0))
        .flex_col()
        .child(row_splitter(list_height, controls.clone()))
        .child(column_splitter(
            list_width,
            layout_mode,
            sidebar_width,
            sidebar_collapsed,
            controls,
        ))
        .child(text(move || {
            format!(
                "DIMS|{}|{}",
                list_width.get().round() as i32,
                list_height.get().round() as i32
            )
        }))
}

fn touch_drag_payload(
    phase: nsh_core::TouchPhase,
    path: Vec<NodeId>,
    x: f32,
    y: f32,
    ts: f64,
) -> EventPayload {
    EventPayload::Touch(Box::new(nsh_core::TouchEvent {
        phase,
        timestamp: ts,
        points: vec![nsh_core::TouchPoint {
            id: 1,
            target: path[0],
            path: if phase == nsh_core::TouchPhase::Start {
                path
            } else {
                Vec::new()
            },
            page: Point::new(px(x), px(y)),
            location: Point::new(px(x), px(y)),
            changed: true,
            pointer_type: nsh_core::PointerType::Mouse,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
        activated: None,
        modifiers: Default::default(),
    }))
}

fn drag_resize_handle(
    core: &mut Core<ApproxTextEngine>,
    tree: &mut HeadlessTree,
    harness_root: NodeId,
    label: &str,
    from: (f32, f32),
    to: (f32, f32),
    t0: f64,
) {
    let handle = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
        .unwrap_or_else(|| panic!("resize handle `{label}`"));
    let wrapper = tree.parent[&handle];
    let start_path = vec![handle, wrapper, harness_root, ROOT_ID];
    for (phase, path, (x, y), ts) in [
        (nsh_core::TouchPhase::Start, start_path, from, t0),
        (nsh_core::TouchPhase::Move, vec![handle], to, t0 + 16.0),
        (nsh_core::TouchPhase::End, vec![handle], to, t0 + 32.0),
    ] {
        core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &touch_drag_payload(phase, path, x, y, ts),
        );
        tree.pump(core);
    }
}

#[test]
fn resize_handles_update_and_clamp_pane_dimensions() {
    TEST_LANG.set(Lang::En);
    let (mut core, mut tree) = mount::<ResizeHarness>(Size::new(px(1200.0), px(800.0)));
    assert!(tree.has_text("DIMS|380|320"));

    let harness_root = tree.children[&ROOT_ID][0];
    drag_resize_handle(
        &mut core,
        &mut tree,
        harness_root,
        "Resize list and detail width",
        (380.0, 200.0),
        (428.0, 200.0),
        0.0,
    );
    assert!(
        tree.has_text("DIMS|428|320"),
        "expected column resize to apply offset; texts={:?}",
        tree.all_live_texts()
    );

    drag_resize_handle(
        &mut core,
        &mut tree,
        harness_root,
        "Resize list and detail height",
        (200.0, 320.0),
        (200.0, 280.0),
        48.0,
    );
    assert!(
        tree.has_text("DIMS|428|280"),
        "expected row resize to apply offset; texts={:?}",
        tree.all_live_texts()
    );
}

#[test]
fn folded_header_and_message_sections_stay_hidden_after_async_hydration() {
    #[component]
    fn FoldedHydrationHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("folded-hydrate");
        let shown = make_shown("https://api.vicanso.dev/v1/orders", Some(200), "");
        let folded = signal(FOLD_RES_HEADERS | FOLD_MESSAGES);
        let hydrate_headers = shown.response_headers;
        let hydrate_messages = shown.messages;
        view()
            .w(px(640.0))
            .h(px(600.0))
            .flex_col()
            .gap_2()
            .child(
                button()
                    .on_press(move |_: &()| {
                        hydrate_headers.set(vec![HeaderLine {
                            key: 1,
                            name: "X-Hydrated-Header".into(),
                            value: "hydrated-secret-value".into(),
                            hint: None,
                        }]);
                        hydrate_messages.set(vec![HeaderLine {
                            key: 2,
                            name: "↑ 文本".into(),
                            value: "ws-hydrated-frame".into(),
                            hint: None,
                        }]);
                    })
                    .child(text("HYDRATE_ASYNC")),
            )
            .child(header_section(HeaderSectionProps {
                zh: "响应头",
                en: "Response headers",
                lines: shown.response_headers,
                loading: shown.res_headers_loading,
                pane_width: shown.pane_width,
                folded,
                bit: FOLD_RES_HEADERS,
                controls: controls.clone(),
            }))
            .child(messages_section(shown, controls, folded))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<FoldedHydrationHarness>(Size::new(px(640.0), px(600.0)));

        let hdr_title = t(lang, "响应头", "Response headers");
        let msg_title = t(lang, "消息", "Messages");
        assert!(tree.has_text(hdr_title));
        assert!(tree.has_text(msg_title));
        assert!(!tree.has_text("hydrated-secret-value"));
        assert!(!tree.has_text("ws-hydrated-frame"));

        // Simulate async `/api/flows/{id}` payload arriving while cards are pre-folded.
        assert!(tree.press_text(&mut core, "HYDRATE_ASYNC"));
        assert!(
            !tree.has_text("hydrated-secret-value"),
            "pre-folded header_section leaked content on async hydration in {lang:?}"
        );
        assert!(
            !tree.has_text("ws-hydrated-frame"),
            "pre-folded messages_section leaked content on async hydration in {lang:?}"
        );

        // Expanding each section reveals the hydrated rows; collapsing hides them again.
        assert!(tree.press_text(&mut core, hdr_title));
        assert!(tree.has_text("hydrated-secret-value"));
        assert!(tree.press_text(&mut core, hdr_title));
        assert!(!tree.has_text("hydrated-secret-value"));

        assert!(tree.press_text(&mut core, msg_title));
        assert!(tree.has_text("ws-hydrated-frame"));
        assert!(tree.press_text(&mut core, msg_title));
        assert!(!tree.has_text("ws-hydrated-frame"));
    }
}

#[test]
fn pane_splitter_stacks_above_detail_pane_in_split_and_top_bottom_modes() {
    #[component]
    fn SplitterStackingHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("splitter-z");
        let list_width = signal(config::LIST_WIDTH_DEFAULT as f32);
        let list_height = signal(320.0_f32);
        let layout_mode = signal(config::LayoutMode::Split);
        let sidebar_width = signal(config::SIDEBAR_WIDTH_DEFAULT as f32);
        let sidebar_collapsed = signal(false);

        view()
            .w(px(1200.0))
            .h(px(760.0))
            .flex_col()
            .child(
                button()
                    .on_press(move |_: &()| {
                        layout_mode.set(config::LayoutMode::TopBottom);
                    })
                    .child(text("TO_TOP_BOTTOM")),
            )
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_row()
                    .child(view().w(px(500.0)).h_full().child(text("FLOW_LIST_STUB")))
                    .child(pane_splitter(
                        list_width,
                        list_height,
                        layout_mode,
                        sidebar_width,
                        sidebar_collapsed,
                        controls,
                    ))
                    .child(view().flex_1().h_full().child(text("DETAIL_PANE_STUB"))),
            )
    }

    TEST_LANG.set(Lang::En);
    let (mut core, mut tree) = mount::<SplitterStackingHarness>(Size::new(px(1200.0), px(760.0)));
    tree.pump(&mut core);

    let assert_splitter_after_detail = |tree: &HeadlessTree, handle_label: &str| {
        let detail_text = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.texts.get(id).is_some_and(|s| s == "DETAIL_PANE_STUB"))
            .expect("detail stub text");
        let detail_pane = tree.parent[&detail_text];
        let container = tree.parent[&detail_pane];
        let handle_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(handle_label))
            .expect("resize handle");
        let mut splitter_top = handle_id;
        while let Some(&p) = tree.parent.get(&splitter_top) {
            if p == container {
                break;
            }
            splitter_top = p;
        }
        assert_eq!(tree.parent.get(&splitter_top), Some(&container));
        let siblings = &tree.children[&container];
        let detail_pos = siblings
            .iter()
            .position(|&id| id == detail_pane)
            .expect("detail pane in container");
        let splitter_pos = siblings
            .iter()
            .position(|&id| id == splitter_top)
            .expect("splitter in container");
        assert!(
            splitter_pos > detail_pos,
            "{handle_label} (pos {splitter_pos}) must stack after detail_pane (pos {detail_pos}) so center/trailing hit area is unoccluded"
        );
    };

    assert_splitter_after_detail(&tree, "Resize list and detail width");
    assert!(tree.press_text(&mut core, "TO_TOP_BOTTOM"));
    assert_splitter_after_detail(&tree, "Resize list and detail height");
}

#[test]
fn llm_stream_panel_renders_individual_wrapping_metric_badges_and_zh_punctuation() {
    #[component]
    fn LlmBadgesHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("llm-badges");
        let summary = signal(Some(llm_stream::LlmStreamSummary {
            provider: llm_stream::LlmProvider::OpenAiChat,
            model: Some("gpt-4o-mini".into()),
            finish_reason: Some("tool_calls".into()),
            thinking: "Step 1: inspect api.vicanso.dev".into(),
            content: "All checks green.".into(),
            tool_calls: vec![llm_stream::LlmToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: r#"{"city":"Shanghai"}"#.into(),
            }],
            usage: llm_stream::LlmUsage {
                input_tokens: Some(42),
                output_tokens: Some(18),
                reasoning_tokens: Some(10),
                total_tokens: Some(60),
            },
            chunk_count: 4,
            ttft_ms: Some(12),
            total_ms: Some(250),
        }));
        view()
            .w(px(360.0))
            .h(px(520.0))
            .child(llm_stream_panel(summary, controls))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<LlmBadgesHarness>(Size::new(px(360.0), px(520.0)));
        tree.pump(&mut core);

        assert!(tree.has_text("OpenAI Chat"));
        assert!(tree.has_text("gpt-4o-mini"));
        assert!(tree.has_text("TTFT 12ms"));
        assert!(tree.has_text("75.6 tok/s"));
        // Metrics must render as separate wrapping badges, never one long concatenated line.
        assert!(!tree.has_text_containing("TTFT 12ms · "));
        match lang {
            Lang::Zh => {
                assert!(tree.has_text("总耗时 250ms"));
                assert!(tree.has_text("输入：42 输出：18 思考：10（60）"));
                assert!(tree.has_text("4 帧"));
                assert!(tree.has_text("结束原因：tool_calls"));
            }
            Lang::En => {
                assert!(tree.has_text("Total 250ms"));
                assert!(tree.has_text("in:42 out:18 reason:10 (60)"));
                assert!(tree.has_text("4 chunks"));
                assert!(tree.has_text("finish: tool_calls"));
            }
        }
    }
}

#[test]
fn diff_card_ignore_whitespace_toggle_and_radio_group_controls_work() {
    #[component]
    fn DiffCardHarness() -> impl IntoElement {
        let lang = TEST_LANG.get();
        provide_base_contexts(lang);
        let controls = make_controls("diff-card-ignore-ws");
        let selected = signal(Some(1_u64));
        let baseline = signal(Some(0_u64));
        let folded = signal(0_u8);
        let shown = make_shown("https://api.vicanso.dev/v1/diff", Some(200), "");
        shown.diff_baseline_label.set("#0".into());
        shown.diff_old.set("alpha beta\ngamma\n".into());
        shown.diff_new.set("alpha   beta\ngamma\n".into());
        view()
            .w(px(760.0))
            .h(px(460.0))
            .flex_col()
            .child(diff_card(shown, controls, selected, baseline, folded))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<DiffCardHarness>(Size::new(px(760.0), px(460.0)));
        tree.pump(&mut core);

        let scope_label = t(lang, "对比范围", "Diff scope");
        let scope_group = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(scope_label))
            .expect("Diff scope RadioGroup");
        assert_eq!(
            tree.roles.get(&scope_group),
            Some(&AccessibilityRole::Radiogroup)
        );
        let radio_children = tree.children[&scope_group]
            .iter()
            .filter(|id| tree.roles.get(id) == Some(&AccessibilityRole::Radio))
            .count();
        assert_eq!(radio_children, 3);

        let ws_label = t(lang, "忽略空白", "Ignore whitespace");
        let ws_toggle_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(ws_label))
            .expect("Ignore whitespace toggle");
        assert_eq!(
            tree.roles.get(&ws_toggle_id),
            Some(&AccessibilityRole::Button)
        );
        assert_eq!(
            tree.pressed.get(&ws_toggle_id).copied().flatten(),
            Some(nsh_core::Checked::False)
        );

        tree.press_node(&mut core, ws_toggle_id);
        assert_eq!(
            tree.pressed.get(&ws_toggle_id).copied().flatten(),
            Some(nsh_core::Checked::True)
        );
    }
}

#[derive(Clone)]
struct GrpcDetailSwitchState {
    controls: Arc<Controls>,
    id_grpc: u64,
    id_http: u64,
}

thread_local! {
    static GRPC_DETAIL_ST: std::cell::RefCell<Option<GrpcDetailSwitchState>> =
        const { std::cell::RefCell::new(None) };
}

#[component]
fn GrpcDetailHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = GRPC_DETAIL_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let profiles = make_profiles();
    let selected = signal(None::<u64>);
    let paused = signal(None::<(u64, crate::proxy::BreakSide)>);
    let compose = make_compose();
    let baseline = signal(None::<u64>);
    let folded = signal(0_u8);
    let shown = make_shown("", None, "");
    let (c_grpc, c_http) = (st.controls.clone(), st.controls.clone());
    let (id_grpc, id_http) = (st.id_grpc, st.id_http);
    view()
        .w(px(960.0))
        .h(px(900.0))
        .flex_col()
        .gap_2()
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(id_grpc));
                            publish_detail_for_controls(&shown, &c_grpc, Some(id_grpc), lang, None);
                        })
                        .child(text("LOAD_GRPC")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(id_http));
                            publish_detail_for_controls(&shown, &c_http, Some(id_http), lang, None);
                        })
                        .child(text("LOAD_HTTP")),
                ),
        )
        .child(scroll().w_full().flex_1().child(ready_detail(
            shown,
            st.controls,
            selected,
            paused,
            compose,
            profiles.filter,
            baseline,
            folded,
            profiles,
        )))
}

fn seed_grpc_switch_flows(controls: &Controls) -> (u64, u64) {
    controls.hub.with_session(|s| {
        let g = s.open(session::FlowDraft {
            protocol: session::Protocol::Http2,
            method: "POST".into(),
            host: "grpc.vicanso.dev".into(),
            path: "/vicanso.Auth/Check".into(),
            url: "https://grpc.vicanso.dev/vicanso.Auth/Check".into(),
            request_headers: vec![("content-type".into(), "application/grpc".into())],
        });
        let mut req = vec![0_u8, 0, 0, 0, 5];
        req.extend_from_slice(b"\x0a\x03abc");
        s.append_body(g, session::Direction::Request, &req);
        s.replace_response(
            g,
            200,
            vec![("content-type".into(), "application/grpc".into())],
            Vec::new(),
        );
        s.set_response_trailers(
            g,
            vec![
                ("grpc-status".into(), "7".into()),
                ("grpc-message".into(), "denied%20here".into()),
            ],
        );
        s.mark_finished(g);

        let h = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/ok".into(),
            url: "https://api.vicanso.dev/ok".into(),
            request_headers: vec![],
        });
        s.replace_response(h, 200, vec![], b"{}".to_vec());
        s.mark_finished(h);
        (g, h)
    })
}

#[tokio::test]
async fn ready_detail_renders_grpc_status_trailers_messages_and_clears_on_flow_switch() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let controls = make_controls("grpc-detail-switch");
        let (id_grpc, id_http) = seed_grpc_switch_flows(&controls);
        GRPC_DETAIL_ST.with(|slot| {
            *slot.borrow_mut() = Some(GrpcDetailSwitchState {
                controls,
                id_grpc,
                id_http,
            });
        });

        let (mut core, mut tree) = mount::<GrpcDetailHarness>(Size::new(px(960.0), px(900.0)));
        tree.pump(&mut core);
        assert!(tree.press_text(&mut core, "LOAD_GRPC"));
        assert!(tree.has_text("gRPC 7"));
        assert!(tree.has_text("gRPC 7 (PERMISSION_DENIED): denied here"));
        assert!(tree.has_text(t(lang, "响应 Trailers", "Response Trailers")));
        assert!(tree.has_text("→ gRPC #1"));

        // Switching A -> B (gRPC -> plain HTTP) must clear gRPC pill, note, and Trailers card.
        assert!(tree.press_text(&mut core, "LOAD_HTTP"));
        assert!(!tree.has_text("gRPC 7"));
        assert!(!tree.has_text(t(lang, "响应 Trailers", "Response Trailers")));
        assert!(!tree.has_text("→ gRPC #1"));
    }
}

struct LiveWsUiState {
    controls: Arc<Controls>,
    ws_id: u64,
    other_id: u64,
}

thread_local! {
    static LIVE_WS_UI_ST: RefCell<Option<LiveWsUiState>> = const { RefCell::new(None) };
}

#[component]
fn LiveWsMessagesHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let (controls, ws_id, other_id) = LIVE_WS_UI_ST.with(|s| {
        let b = s.borrow();
        let st = b.as_ref().expect("live ws state");
        (st.controls.clone(), st.ws_id, st.other_id)
    });
    let shown = make_shown("api.vicanso.dev", Some(101), "");
    let folded = signal(0_u8);
    let (c_load, c_other, c_msg) = (controls.clone(), controls.clone(), controls);

    view()
        .w(px(760.0))
        .h(px(760.0))
        .flex_col()
        .child(
            ui_row()
                .child(
                    button()
                        .on_press(move || {
                            publish_detail_for_controls(&shown, &c_load, Some(ws_id), lang, None);
                        })
                        .child(text("LOAD_WS")),
                )
                .child(
                    button()
                        .on_press(move || {
                            publish_detail_for_controls(
                                &shown,
                                &c_other,
                                Some(other_id),
                                lang,
                                None,
                            );
                        })
                        .child(text("LOAD_OTHER")),
                ),
        )
        .child(messages_section(shown, c_msg, folded))
}

fn find_ws_input(tree: &HeadlessTree, placeholder: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| {
            tree.kinds.get(id) == Some(&ViewKind::Input)
                && tree.placeholders.get(id).is_some_and(|p| p == placeholder)
        })
        .unwrap_or_else(|| panic!("missing Input `{placeholder}`"))
}

async fn start_live_ws_ui_fixture(
    lang: Lang,
) -> (
    Arc<Controls>,
    crate::proxy::Capture,
    tokio::net::TcpStream,
    tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    u64,
    u64,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let (origin_rx_tx, origin_rx_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let _ = sock.read(&mut b).await.unwrap();
            head.push(b[0]);
        }
        sock.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = [0u8; 256];
        while let Ok(n) = sock.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let _ = origin_rx_tx.send(buf[..n].to_vec());
        }
    });

    let controls = make_controls(&format!("live-ws-ui-{lang:?}"));
    let proxy =
        crate::proxy::Capture::spawn(Arc::clone(&controls.hub), "127.0.0.1:0".parse().unwrap())
            .unwrap();
    let mut client = TcpStream::connect(proxy.addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/ws HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut b).await.unwrap();
        head.push(b[0]);
    }
    while controls.hub.active_ws_ids().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let ws_id = controls.hub.active_ws_ids()[0];
    let other_id = controls.hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/plain".into(),
        url: "https://api.vicanso.dev/plain".into(),
        request_headers: Vec::new(),
    });
    controls.hub.mark_finished(other_id);
    (controls, proxy, client, origin_rx_rx, ws_id, other_id)
}

#[tokio::test]
async fn live_websocket_messages_card_sends_validates_resends_and_preserves_draft_across_same_flow_refresh()
 {
    use tokio::io::AsyncReadExt;

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (controls, proxy, mut client, mut origin_rx, ws_id, other_id) =
            start_live_ws_ui_fixture(lang).await;
        LIVE_WS_UI_ST.with(|s| {
            *s.borrow_mut() = Some(LiveWsUiState {
                controls,
                ws_id,
                other_id,
            });
        });

        let (mut core, mut tree) =
            mount_reduced::<LiveWsMessagesHarness>(Size::new(px(760.0), px(760.0)));
        assert!(tree.press_text(&mut core, "LOAD_WS"));
        assert!(tree.has_text(t(lang, "实时连接中", "Live")));
        assert!(tree.has_text(t(lang, "发往服务端", "To Server")));
        assert!(tree.has_text(t(lang, "发往客户端", "To Client")));
        assert!(tree.has_text(t(lang, "发送", "Send")));

        assert!(tree.press_text(&mut core, t(lang, "发送", "Send")));
        assert!(tree.has_text(t(lang, "请输入要发送的帧内容", "Enter a frame payload")));

        let input_id = find_ws_input(&tree, t(lang, "输入文本帧内容…", "Text frame payload…"));
        tree.set_input_text(&mut core, input_id, EventKind::ChangeText, "ui-live-msg", 1);
        assert!(tree.press_text(&mut core, "LOAD_WS"));
        assert!(tree.press_text(&mut core, t(lang, "发送", "Send")));

        let first_wire = tokio::time::timeout(Duration::from_secs(3), origin_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let mut feed = crate::ws::FrameFeed::default();
        assert_eq!(feed.push(&first_wire)[0].payload, b"ui-live-msg");

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(tree.press_text(&mut core, "LOAD_WS"));
        assert!(tree.has_text("ui-live-msg"));
        assert!(tree.press_text(&mut core, t(lang, "重发", "Resend")));
        let resent_wire = tokio::time::timeout(Duration::from_secs(3), origin_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(feed.push(&resent_wire)[0].payload, b"ui-live-msg");

        assert!(tree.press_text(&mut core, t(lang, "发往客户端", "To Client")));
        assert!(tree.press_text(&mut core, "Hex"));
        let hex_input = find_ws_input(
            &tree,
            t(
                lang,
                "十六进制字节，如 deadbeef…",
                "Hex bytes, e.g. deadbeef…",
            ),
        );
        tree.set_input_text(&mut core, hex_input, EventKind::ChangeText, "abc", 1);
        assert!(tree.press_text(&mut core, t(lang, "发送", "Send")));
        assert!(tree.has_text_containing("Hex"));

        tree.set_input_text(&mut core, hex_input, EventKind::ChangeText, "deadbeef", 1);
        assert!(tree.press_text(&mut core, t(lang, "发送", "Send")));
        let mut client_frame = [0u8; 6];
        tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut client_frame))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(client_frame, [0x82, 0x04, 0xde, 0xad, 0xbe, 0xef]);

        assert!(tree.press_text(&mut core, "LOAD_OTHER"));
        assert!(!tree.has_text(t(lang, "实时连接中", "Live")));
        assert!(!tree.has_text(t(lang, "发往服务端", "To Server")));

        drop(client);
        proxy.stop();
    }
}
