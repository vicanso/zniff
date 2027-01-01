//! Headless UI tests for row color highlight tags, `picked` vs `selected` context menu isolation,
//! adaptive row tint / dot contrast transitions, command palette color commands, and `color:` autocomplete.

use super::*;
use crate::ui::command_palette::{CommandPaletteState, build_command_items, command_palette_modal};
use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, NodeId, ViewKind};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Mutex;
use zniff_ui::filter_autocomplete::{filter_assist_input, filter_syntax_error_inline};

fn cell_for(row: u32, key: &'static str) -> DataTableCell {
    let mut cell = DataTableCell::default();
    cell.row = row;
    cell.key = SharedString::new_static(key);
    cell
}

fn project_hub_rows(controls: &Controls, lang: Lang, cache: &mut RowCache) -> Vec<Arc<RowLine>> {
    controls.hub.with_session(|s| {
        let matched = s.plan_filter("").finish();
        project_rows(
            s,
            &matched,
            lang,
            None,
            EffectivePathDisplay::HostAndPath,
            cache,
        )
    })
}

fn has_label(tree: &HeadlessTree, needle: &str) -> bool {
    tree.live_node_ids()
        .into_iter()
        .any(|id| tree.labels.get(&id).and_then(|l| l.as_deref()) == Some(needle))
}

fn press_option_with_text(
    tree: &mut HeadlessTree,
    core: &mut Core<ApproxTextEngine>,
    exact: &str,
) -> bool {
    let Some(text_id) = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.texts.get(id).is_some_and(|s| s == exact))
    else {
        return false;
    };
    let mut cur = tree.parent.get(&text_id).copied();
    for _ in 0..8 {
        let Some(node) = cur else { break };
        if tree.roles.get(&node) == Some(&AccessibilityRole::Option) {
            return tree.press_node(core, node);
        }
        cur = tree.parent.get(&node).copied();
    }
    false
}

fn find_input_with_placeholder(tree: &HeadlessTree, needle: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| {
            tree.kinds.get(id) == Some(&ViewKind::Input)
                && tree
                    .placeholders
                    .get(id)
                    .is_some_and(|p| p.contains(needle))
        })
        .unwrap_or_else(|| panic!("missing input matching placeholder `{needle}`"))
}

fn seed_two_color_flows(controls: &Controls) -> (u64, u64) {
    controls.hub.with_session(|s| {
        let a = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders".into(),
            url: "https://api.vicanso.dev/v1/orders".into(),
            request_headers: Vec::new(),
        });
        let b = s.open(session::FlowDraft {
            protocol: session::Protocol::Http2,
            method: "POST".into(),
            host: "auth.vicanso.dev".into(),
            path: "/v1/session".into(),
            url: "https://auth.vicanso.dev/v1/session".into(),
            request_headers: Vec::new(),
        });
        s.set_response(a, 200, Vec::new(), None);
        s.set_error(b, "connection reset");
        s.mark_finished(a);
        s.mark_finished(b);
        (a, b)
    })
}

fn open_ro_vicanso_tab(controls: &Arc<Controls>) {
    let har = serde_json::json!({
        "log": {
            "version": "1.2",
            "entries": [{
                "startedDateTime": "2026-11-21T10:00:00.000Z",
                "time": 10,
                "request": { "method": "GET", "url": "https://ro.vicanso.dev/x", "httpVersion": "HTTP/1.1", "headers": [] },
                "response": { "status": 200, "statusText": "OK", "httpVersion": "HTTP/1.1", "headers": [], "content": { "size": 0, "mimeType": "text/plain" } }
            }]
        }
    });
    let items = crate::har::import_har(&har);
    open_imported_flows_tab(controls, "/tmp/vicanso-ro.har", items);
}

fn labeled_btn(label: &'static str, on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .accessibility_label(Some(SharedString::from(label)))
        .on_press(on_press)
}

#[component]
fn RowColorMenuHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("row-color-menu");
    let (id1, id2) = seed_two_color_flows(&controls);

    let cache = Arc::new(Mutex::new(RowCache::new(lang)));
    let rows = signal(project_hub_rows(
        &controls,
        lang,
        &mut cache.lock().unwrap(),
    ));
    let selected = signal(Some(id1));
    let picked = signal(Some(id2));
    let baseline = signal(None::<u64>);
    let menu_open = signal(true);
    let columns = signal(ListColumns::from_config(&config::Config::default()));
    let filter = signal(String::new());
    let hover = CellHover {
        text: signal(None),
        at: signal(Point::<Points>::default()),
        intent: stored(None),
    };
    let (sync_c, sync_cache) = (controls.clone(), Arc::clone(&cache));
    let (ro_c, ro_cache) = (controls.clone(), Arc::clone(&cache));
    let st_c = controls.clone();
    let shown = make_empty_shown();
    let profiles = make_profiles();
    let compose = make_compose();

    view()
        .w(px(640.0))
        .h(px(480.0))
        .flex_col()
        .child(labeled_btn("SYNC_ROWS", move || {
            rows.set(project_hub_rows(
                &sync_c,
                lang,
                &mut sync_cache.lock().unwrap(),
            ));
        }))
        .child(labeled_btn("OPEN_PICK_2", move || {
            picked.set(Some(id2));
            menu_open.set(true);
        }))
        .child(labeled_btn("OPEN_PICK_1", move || {
            picked.set(Some(id1));
            menu_open.set(true);
        }))
        .child(labeled_btn("SWITCH_READONLY_TAB", move || {
            open_ro_vicanso_tab(&ro_c);
            rows.set(project_hub_rows(&ro_c, lang, &mut ro_cache.lock().unwrap()));
            picked.set(rows.get_untracked().first().map(|r| r.id));
            menu_open.set(true);
        }))
        .child(text(move || {
            let color_at = |idx: usize| {
                rows.with(|rs| rs.get(idx).and_then(|r| r.color))
                    .map(session::FlowColor::as_str)
                    .unwrap_or("-")
            };
            let s1 = st_c
                .hub
                .with_session(|s| s.get(id1).and_then(|f| f.flow_color()))
                .map(session::FlowColor::as_str)
                .unwrap_or("-");
            format!(
                "SEL={}|PICK={}|R1={}|R2={}|S1={s1}|OPEN={}",
                selected.get().unwrap_or(0),
                picked.get().unwrap_or(0),
                color_at(0),
                color_at(1),
                menu_open.get(),
            )
        }))
        .child(flow_cell(
            rows,
            selected,
            baseline,
            columns,
            filter,
            hover,
            &cell_for(0, "method"),
        ))
        .child(flow_cell(
            rows,
            selected,
            baseline,
            columns,
            filter,
            hover,
            &cell_for(1, "method"),
        ))
        .child(flow_cell(
            rows,
            selected,
            baseline,
            columns,
            filter,
            hover,
            &cell_for(1, "status"),
        ))
        .child(when(
            move || menu_open.get(),
            move || {
                row_context_menu(
                    picked,
                    selected,
                    signal(None),
                    compose,
                    controls.clone(),
                    filter,
                    shown,
                    baseline,
                    profiles,
                    menu_open,
                )
            },
        ))
}

#[tokio::test]
async fn row_colors_context_menu_picked_vs_selected_isolation_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<RowColorMenuHarness>(Size::new(px(640.0), px(480.0)));

        assert!(tree.has_text("SEL=1|PICK=2|R1=-|R2=-|S1=-|OPEN=true"));
        assert!(!has_label(&tree, "flow-color-dot:red"));

        // Highlighting picked row 2 (`Red`) MUST NOT mutate `selected` (stays 1).
        let (red_lbl, clear_lbl, green_lbl) = match lang {
            Lang::Zh => ("标记颜色 红色", "清除", "标记颜色 绿色"),
            Lang::En => ("Highlight Red", "Clear", "Highlight Green"),
        };
        assert!(tree.press_label(&mut core, red_lbl));
        assert!(tree.press_label(&mut core, "SYNC_ROWS"));
        assert!(tree.has_text("SEL=1|PICK=2|R1=-|R2=red|S1=-|OPEN=false"));
        assert!(has_label(&tree, "flow-color-dot:red"));
        assert!(tree.has_text("ERR"));

        // Reopen menu on picked row 2 and click Clear -> clears row 2 while keeping selected=1.
        assert!(tree.press_label(&mut core, "OPEN_PICK_2"));
        assert!(tree.press_matching(&mut core, |t| t == clear_lbl));
        assert!(tree.press_label(&mut core, "SYNC_ROWS"));
        assert!(tree.has_text("SEL=1|PICK=2|R1=-|R2=-|S1=-|OPEN=false"));
        assert!(!has_label(&tree, "flow-color-dot:red"));

        // Switch picked from row 2 -> row 1 (`A -> B`), set Green, then toggle Green off cleanly.
        assert!(tree.press_label(&mut core, "OPEN_PICK_1"));
        assert!(tree.press_label(&mut core, green_lbl));
        assert!(tree.press_label(&mut core, "SYNC_ROWS"));
        assert!(tree.has_text("SEL=1|PICK=1|R1=green|R2=-|S1=green|OPEN=false"));
        assert!(has_label(&tree, "flow-color-dot:green"));

        assert!(tree.press_label(&mut core, "OPEN_PICK_1"));
        assert!(tree.press_label(&mut core, green_lbl));
        assert!(tree.press_label(&mut core, "SYNC_ROWS"));
        assert!(tree.has_text("SEL=1|PICK=1|R1=-|R2=-|S1=-|OPEN=false"));
        assert!(!has_label(&tree, "flow-color-dot:green"));

        // Read-only imported tab disables highlight mutation cleanly.
        assert!(tree.press_label(&mut core, "SWITCH_READONLY_TAB"));
        let _ = tree.press_label(&mut core, red_lbl);
        assert!(!has_label(&tree, "flow-color-dot:red"));
    }
}

#[component]
fn CellRenderHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let mut r1 = make_row(1, "api.vicanso.dev", "/v1/fail");
    r1.failed = true;
    r1.status = None;
    r1.color = Some(session::FlowColor::Red);

    let mut r2 = make_row(2, "cdn.vicanso.dev", "/v1/ok");
    r2.pinned = true;
    r2.color = Some(session::FlowColor::Blue);

    let rows = signal(vec![Arc::new(r1), Arc::new(r2)]);
    let selected = signal(None::<u64>);
    let baseline = signal(None::<u64>);
    let columns = signal(ListColumns::from_config(&config::Config::default()));
    let filter = signal(String::new());
    let hover = CellHover {
        text: signal(None),
        at: signal(Point::<Points>::default()),
        intent: stored(None),
    };
    let row1_slot = computed(move || rows.with(|rs| rs.first().cloned().map(PtrEqRow)));
    let edge1 = computed(move || row_edge_mark_color(row1_slot, selected, baseline));
    let bg1 = computed(move || {
        cell_frame_row_bg(
            false,
            Some(1),
            Some(session::FlowColor::Red),
            selected.get(),
        )
    });
    let bg2 = computed(move || {
        cell_frame_row_bg(
            false,
            Some(2),
            Some(session::FlowColor::Blue),
            selected.get(),
        )
    });

    view()
        .w(px(480.0))
        .h(px(200.0))
        .flex_col()
        .child(
            button()
                .accessibility_label(Some(SharedString::from("SEL_1")))
                .on_press(move || selected.set(Some(1))),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("SEL_2")))
                .on_press(move || selected.set(Some(2))),
        )
        .child(text(move || {
            format!(
                "BG1_TINT={}|BG2_TINT={}|EDGE1_BLUE={}",
                bg1.get() == flow_color_row_bg(session::FlowColor::Red),
                bg2.get() == flow_color_row_bg(session::FlowColor::Blue),
                edge1.get() == accent_blue(),
            )
        }))
        .child(flow_cell(
            rows,
            selected,
            baseline,
            columns,
            filter,
            hover,
            &cell_for(0, "method"),
        ))
        .child(flow_cell(
            rows,
            selected,
            baseline,
            columns,
            filter,
            hover,
            &cell_for(1, "method"),
        ))
}

#[tokio::test]
async fn row_colors_cell_selected_contrast_tint_override_and_dots_render() {
    let (mut core, mut tree) = mount_desktop::<CellRenderHarness>(Size::new(px(480.0), px(200.0)));
    assert!(has_label(&tree, "flow-color-dot:red"));
    assert!(has_label(&tree, "flow-color-dot:blue"));
    assert!(tree.has_text("BG1_TINT=true|BG2_TINT=true|EDGE1_BLUE=false"));

    assert!(tree.press_label(&mut core, "SEL_1"));
    assert!(tree.has_text("BG1_TINT=false|BG2_TINT=true|EDGE1_BLUE=true"));
    assert!(has_label(&tree, "flow-color-dot:red"));

    // Switching selection A -> B (row 1 -> row 2) restores row 1 tint and overrides row 2.
    assert!(tree.press_label(&mut core, "SEL_2"));
    assert!(tree.has_text("BG1_TINT=true|BG2_TINT=false|EDGE1_BLUE=false"));
    assert!(has_label(&tree, "flow-color-dot:blue"));
}

#[component]
fn PaletteAndFilterHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    let (_, catalog) = provide_base_contexts(lang);
    let controls = make_controls("palette-color");
    let id = controls.hub.with_session(|s| {
        let f = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/colors".into(),
            url: "https://api.vicanso.dev/v1/colors".into(),
            request_headers: Vec::new(),
        });
        s.set_response(f, 200, Vec::new(), None);
        s.mark_finished(f);
        let _ = s.set_flow_color(f, Some(session::FlowColor::Purple));
        f
    });
    let loaded_cat = controls.hub.with_session(|s| {
        let flows: Vec<_> = s.iter().cloned().collect();
        let facets = session::SessionFacets::from_flows(&flows);
        zniff_ui::filter_autocomplete::FilterSuggestionsCatalog::from_flows(&flows, &facets)
    });
    catalog.set(loaded_cat);

    let palette_open = signal(true);
    let selected = signal(Some(id));
    let filter = signal(String::new());
    let rows = signal(vec![Arc::new(make_row(
        id,
        "api.vicanso.dev",
        "/v1/colors",
    ))]);
    let profiles = make_profiles();
    let compose = make_compose();
    let seq_builder = make_seq_builder();
    let shown = make_empty_shown();
    let c_snap = controls.clone();

    view()
        .w(px(800.0))
        .h(px(640.0))
        .flex_col()
        .child(
            button()
                .accessibility_label(Some(SharedString::from("REOPEN_PALETTE")))
                .on_press(move || palette_open.set(true)),
        )
        .child(filter_assist_input(
            filter,
            "filter-box",
            28.0,
            14.0,
            element_ref(),
        ))
        .child(filter_syntax_error_inline(filter))
        .child(text(move || {
            let _ = palette_open.get();
            let col = c_snap
                .hub
                .with_session(|s| s.get(id).and_then(|f| f.flow_color()))
                .map(session::FlowColor::as_str)
                .unwrap_or("-");
            format!("COLOR={col}|FILTER={}", filter.get())
        }))
        .child(command_palette_modal(
            palette_open,
            signal(false),
            element_ref(),
            controls,
            signal(false),
            signal(false),
            rows,
            filter,
            signal(true),
            profiles,
            compose,
            seq_builder,
            selected,
            signal(None),
            shown,
        ))
}

fn assert_command_palette_color_items_contract() {
    let base = CommandPaletteState {
        lang: Lang::En,
        running: false,
        proxy_on: false,
        has_rows: true,
        has_selection: true,
        selected_color: Some(session::FlowColor::Blue),
        active_tab_read_only: false,
        layout_mode: config::LayoutMode::Split,
        sidebar_collapsed: false,
        pretty: true,
        default_json_tree: false,
        show_non_http: false,
        adb_count: 0,
        network_preset: None,
        theme_mode: config::ThemeMode::System,
        action_scripts: Vec::new(),
        shortcut_overrides: BTreeMap::new(),
    };
    let items_sel = build_command_items(base);
    assert!(
        items_sel
            .iter()
            .find(|i| i.id == "color_blue")
            .is_some_and(|i| i.checked && !i.disabled)
    );
    assert!(
        items_sel
            .iter()
            .find(|i| i.id == "color_clear")
            .is_some_and(|i| !i.disabled)
    );

    let items_ro = build_command_items(CommandPaletteState {
        lang: Lang::Zh,
        running: false,
        proxy_on: false,
        has_rows: true,
        has_selection: true,
        selected_color: None,
        active_tab_read_only: true,
        layout_mode: config::LayoutMode::Split,
        sidebar_collapsed: false,
        pretty: true,
        default_json_tree: false,
        show_non_http: false,
        adb_count: 0,
        network_preset: None,
        theme_mode: config::ThemeMode::System,
        action_scripts: Vec::new(),
        shortcut_overrides: BTreeMap::new(),
    });
    assert!(
        items_ro
            .iter()
            .find(|i| i.id == "color_red")
            .is_some_and(|i| i.disabled)
    );
    assert!(
        items_ro
            .iter()
            .find(|i| i.id == "color_clear")
            .is_some_and(|i| i.disabled)
    );
}

#[tokio::test]
async fn command_palette_highlight_commands_and_filter_autocomplete_zh_en() {
    assert_command_palette_color_items_contract();

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<PaletteAndFilterHarness>(Size::new(px(800.0), px(640.0)));
        assert!(tree.has_text("COLOR=purple|FILTER="));

        // Filter virtualized `nsh_base::command()` list to highlight yellow, then execute via Enter.
        let search_ph = match lang {
            Lang::Zh => "输入命令",
            Lang::En => "Type a command",
        };
        let cmd_in = find_input_with_placeholder(&tree, search_ph);
        tree.set_input_text(&mut core, cmd_in, EventKind::ChangeText, "yellow", 1);
        let yellow_lbl = match lang {
            Lang::Zh => "标记颜色: 黄色",
            Lang::En => "Highlight color: Yellow",
        };
        assert!(tree.has_text(yellow_lbl));
        assert!(press_option_with_text(&mut tree, &mut core, yellow_lbl));
        assert!(tree.has_text("COLOR=yellow|FILTER="));

        // Reopen palette, filter for clear (`remove` keyword matches only `color_clear`), click item.
        assert!(tree.press_label(&mut core, "REOPEN_PALETTE"));
        let cmd_in2 = find_input_with_placeholder(&tree, search_ph);
        tree.set_input_text(&mut core, cmd_in2, EventKind::ChangeText, "remove", 1);
        let clear_lbl = match lang {
            Lang::Zh => "清除颜色标记",
            Lang::En => "Clear highlight color",
        };
        assert!(tree.has_text(clear_lbl));
        assert!(press_option_with_text(&mut tree, &mut core, clear_lbl));
        assert!(tree.has_text("COLOR=-|FILTER="));

        // Filter autocomplete & inline syntax validation on `color:` prefix.
        let filter_id = find_input_with_placeholder(&tree, "filter-box");
        core.component_event(filter_id, EventKind::Focus, &EventPayload::None);
        tree.pump(&mut core);
        tree.set_input_text(&mut core, filter_id, EventKind::ChangeText, "col", 1);
        assert!(tree.has_text("color:"));
        assert!(tree.press_matching(&mut core, |t| t == "color:"));
        assert!(tree.has_text("COLOR=-|FILTER=color:"));
        assert!(tree.has_text("purple"));

        tree.set_input_text(
            &mut core,
            filter_id,
            EventKind::ChangeText,
            "color:bogus",
            2,
        );
        let bad_err = match lang {
            Lang::Zh => "无效颜色",
            Lang::En => "Invalid color",
        };
        assert!(tree.has_text_containing(bad_err));

        tree.set_input_text(&mut core, filter_id, EventKind::ChangeText, "color:红", 3);
        assert!(!tree.has_text_containing(bad_err));
        let _ = tree.press_escape(&mut core, true);
    }
}
