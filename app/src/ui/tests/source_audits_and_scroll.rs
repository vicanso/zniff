use super::*;

fn bundled_ui_production_sources() -> String {
    let ui_sources: &[&str] = &[
        include_str!("../action_run_modal.rs"),
        include_str!("../app_shell.rs"),
        include_str!("../access_popover.rs"),
        include_str!("../break_bar.rs"),
        include_str!("../cli_state.rs"),
        include_str!("../column_picker.rs"),
        include_str!("../compose_box.rs"),
        include_str!("../compose_multipart.rs"),
        include_str!("../controls_actions.rs"),
        include_str!("../controls_runtime.rs"),
        include_str!("../detail_actions.rs"),
        include_str!("../detail_body.rs"),
        include_str!("../detail_headers_msgs.rs"),
        include_str!("../detail_publish.rs"),
        include_str!("../detail_summary.rs"),
        include_str!("../detail_timing.rs"),
        include_str!("../../../../crates/zniff-ui/src/allow_denied_summary.rs"),
        include_str!("../../../../crates/zniff-ui/src/body_search.rs"),
        include_str!("../../../../crates/zniff-ui/src/detail_cards.rs"),
        include_str!("../../../../crates/zniff-ui/src/detail_diff.rs"),
        include_str!("../../../../crates/zniff-ui/src/detail_timing.rs"),
        include_str!("../facet_drawer.rs"),
        include_str!("../../../../crates/zniff-ui/src/filter_autocomplete/assist.rs"),
        include_str!("../filter_diagnose.rs"),
        include_str!("../filter_panel.rs"),
        include_str!("../../../../crates/zniff-ui/src/filter_tokens.rs"),
        include_str!("../../../../crates/zniff-ui/src/graphql_card.rs"),
        include_str!("../flow_cells.rs"),
        include_str!("../flow_table.rs"),
        include_str!("../footer_qr.rs"),
        include_str!("../../../../crates/zniff-ui/src/json_tree/mod.rs"),
        include_str!("../../../../crates/zniff-ui/src/kit/button.rs"),
        include_str!("../../../../crates/zniff-ui/src/kit/controls.rs"),
        include_str!("../../../../crates/zniff-ui/src/kit/modal.rs"),
        include_str!("../../../../crates/zniff-ui/src/kit/popup.rs"),
        include_str!("../../../../crates/zniff-ui/src/kit/segmented.rs"),
        include_str!("../../../../crates/zniff-ui/src/kit/surface.rs"),
        include_str!("../../../../crates/zniff-ui/src/llm_view.rs"),
        include_str!("../../../../crates/zniff-ui/src/rule_badges.rs"),
        include_str!("../lan_qr.rs"),
        include_str!("../layout_render.rs"),
        include_str!("../layout_settings.rs"),
        include_str!("../layout_settings_editor.rs"),
        include_str!("../list_columns.rs"),
        include_str!("../machine_settings.rs"),
        include_str!("../more_menu.rs"),
        include_str!("../more_menu_rows.rs"),
        include_str!("../preset_sync.rs"),
        include_str!("../preview_cards.rs"),
        include_str!("../profile_dock.rs"),
        include_str!("../profile_dock_menus.rs"),
        include_str!("../profile_io.rs"),
        include_str!("../profile_store.rs"),
        include_str!("../quick_rules.rs"),
        include_str!("../redact_preview.rs"),
        include_str!("../reverse_settings.rs"),
        include_str!("../row_projection.rs"),
        include_str!("../rules_panel.rs"),
        include_str!("../scripts_editor.rs"),
        include_str!("../scripts_list.rs"),
        include_str!("../scripts_state.rs"),
        include_str!("../scripts_window.rs"),
        include_str!("../seq_dep_waterfall.rs"),
        include_str!("../seq_panel.rs"),
        include_str!("../seq_swimlane.rs"),
        include_str!("../session_actions.rs"),
        include_str!("../settings_tabs.rs"),
        include_str!("../settings_window.rs"),
        include_str!("../theme.rs"),
        include_str!("../toolbar.rs"),
    ];
    ui_sources
        .iter()
        .map(|src| {
            let norm = src.replace("\r\n", "\n");
            norm.split("\n#[cfg(test)]\nmod tests")
                .next()
                .unwrap_or(&norm)
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_ui_scroll_and_pointer_guards(prod_src: &str) {
    assert!(
        !prod_src.contains("fn auto_height_popover_scroll_containers_never_use_flex_1"),
        "prod_src must exclude #[cfg(test)] mod tests on both LF and CRLF checkouts"
    );
    for (idx, _) in prod_src.match_indices("scroll()") {
        let tail = &prod_src[idx..];
        let head = tail.split(".child(").next().unwrap_or(tail);
        if head.contains(".w_full()") || head.contains(".max_h(") {
            assert!(
                !head.contains(".flex_1()"),
                "scroll() with .w_full()/.max_h() must never use .flex_1() (collapses to 0px in auto-height parent): {head}"
            );
        }
    }

    let fn_body = |name: &str| -> &str {
        prod_src
            .split(name)
            .nth(1)
            .and_then(|s| s.split("\npub(crate) fn ").next())
            .and_then(|s| s.split("\nfn ").next())
            .unwrap_or_else(|| panic!("{name} source"))
    };
    let rules_outer_and_scroll = fn_body("fn rules_panel(")
        .split("uncull_nested_scroll(view())\n                        .w_full()\n                        .p_3()")
        .next()
        .expect("rules_panel outer scroll header before uncull_nested_scroll");
    assert!(
        rules_outer_and_scroll.contains(".max_h(") && !rules_outer_and_scroll.contains(".flex_1()"),
        "rules_panel outer auto-height view + scroll() must not use .flex_1()"
    );
    let filter_panel_src = fn_body("fn saved_filter_panel(");
    assert!(
        filter_panel_src.contains(".max_h(") && !filter_panel_src.contains("scroll().flex_1()"),
        "saved_filter_panel outer auto-height view + scroll() must not use .flex_1()"
    );
    assert!(fn_body("fn ready_detail(").contains("uncull_nested_scroll(view())"));
    assert_eq!(
        fn_body("fn detail_pane(")
            .matches("uncull_nested_scroll(view())")
            .count(),
        4
    );
    assert!(fn_body("fn seq_swimlane_view(").contains(
        "scroll().horizontal().size_full().child(\n                    uncull_nested_scroll(view())"
    ));
    for needle in ["editor()\n", "diff_view()\n", "tree()\n"] {
        for (idx, _) in prod_src.match_indices(needle) {
            let start = prod_src.floor_char_boundary(idx.saturating_sub(600));
            let before = &prod_src[start..idx];
            assert!(
                before.contains("guard_culled_pointer_events(view())"),
                "every {needle} must be wrapped in guard_culled_pointer_events(view()): {before}"
            );
        }
    }
}

#[test]
fn auto_height_popover_scroll_containers_never_use_flex_1() {
    for window_h in [
        0.0, 320.0, 348.0, 420.0, 520.0, 760.0, 917.0, 1018.0, 1440.0,
    ] {
        for import_open in [false, true] {
            let panel_max = super::adaptive_filter_panel_max_height(window_h);
            let body_max = super::adaptive_filter_body_max_height(window_h, import_open);
            let import_h = if import_open {
                super::FILTER_PANEL_IMPORT_EXTRA_HEIGHT
            } else {
                0.0
            };
            assert!(body_max > 0.0);
            assert!(body_max + super::FILTER_PANEL_DOCK_HEIGHT + import_h <= panel_max);
        }
    }

    let bundled_ui_src = bundled_ui_production_sources();
    for raw_src in [
        std::borrow::Cow::Borrowed(bundled_ui_src.as_str()),
        std::borrow::Cow::Owned(bundled_ui_src.replace('\n', "\r\n")),
    ] {
        let normalized = raw_src.replace("\r\n", "\n");
        assert_ui_scroll_and_pointer_guards(normalized.as_str());
    }
}

#[test]
fn leaf_text_never_calls_selectable_view_or_on_press_up_dismiss_keyboard() {
    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("read ui dir")
            .filter_map(|e| e.ok())
            .collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.starts_with("tests") || name.ends_with("_tests.rs") {
                continue;
            }
            if path.is_dir() {
                collect_rs_files(&path, out);
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            out.push(path);
        }
    }

    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    let mut files = Vec::new();
    collect_rs_files(&ui_dir, &mut files);
    assert!(!files.is_empty(), "expected ui source files");

    for path in files {
        let raw = std::fs::read_to_string(&path).expect("read ui source");
        let norm = raw.replace("\r\n", "\n");
        let prod = norm
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or(&norm);
        let rel = path
            .strip_prefix(&ui_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");

        assert!(
            !prod.contains(".on_press_up(dismiss_keyboard)"),
            "{rel} must use dismiss_keyboard_on_touch / ui_selectable_text / ui_selectable_area instead of .on_press_up(dismiss_keyboard)"
        );

        for (idx, _) in prod.match_indices(".selectable(true)") {
            let start = prod.floor_char_boundary(idx.saturating_sub(450));
            let before = &prod[start..idx];
            let allowed_container = (rel == "kit/surface.rs"
                && before.contains("pub(crate) fn ui_selectable_area(v: View)"))
                || before.contains("text_view()");
            assert!(
                allowed_container,
                "{rel}: leaf Text/mono must use .select_text() or ui_selectable_text(...) instead of .selectable(true) (breaks Windows 11 selection): {before}"
            );
        }
    }
}

#[component]
fn UnguardedRawEditorHarness() -> impl IntoElement {
    let selected = signal(false);
    let body = signal({
        let lines = (0..30)
            .map(|i| format!("  \"k{i}\": {i}"))
            .collect::<Vec<_>>()
            .join(",\n");
        format!("{{\n{lines}\n}}")
    });
    view()
        .w(px(540.0))
        .h(px(600.0))
        .on_press(move || selected.set(true))
        .child(scroll().flex_1().w_full().child(view().p_3().child(when(
            move || selected.get(),
            move || {
                view().w_full().h(px(196.0)).overflow_hidden().child(
                    nsh_base::editor()
                        .value(move || SharedString::from(body.get()))
                        .read_only(true)
                        .language("json")
                        .line_numbers(true)
                        .folding(true)
                        .soft_wrap(true)
                        .font_size(Points(12.0))
                        .line_height(Points(18.0))
                        .scroll_beyond_last_line(false)
                        .size_full(),
                )
            },
        ))))
}

fn guarded_scroll_children(
    body: Signal<String>,
    editable: Signal<String>,
    lang: Signal<String>,
    search: Signal<String>,
) -> View {
    use nsh_base::{DiffLayout, diff_view, editor};

    let old_diff = (0..28)
        .map(|i| format!("old line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let new_diff = (0..28)
        .map(|i| format!("new line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let plain_tall = (0..30)
        .map(|i| format!("00{i:02}  48 65 6c 6c 6f 20 77 6f 72 6c 64"))
        .collect::<Vec<_>>()
        .join("\n");
    super::uncull_nested_scroll(view())
        .w_full()
        .gap_3()
        .children((0..80).map(|i| {
            view()
                .w_full()
                .h(px(22.0))
                .child(text(format!("header-{i}: val")))
        }))
        .child(super::code_body(
            body,
            lang,
            search,
            computed(|| (Some(1), 0)),
        ))
        .child(
            super::guard_culled_pointer_events(view())
                .w_full()
                .h(px(120.0))
                .overflow_hidden()
                .child(
                    editor()
                        .value(move || SharedString::from(editable.get()))
                        .language("plaintext")
                        .placeholder("headers")
                        .line_numbers(true)
                        .folding(true)
                        .soft_wrap(true)
                        .font_size(Points(12.0))
                        .line_height(Points(18.0))
                        .scroll_beyond_last_line(false)
                        .on_change(move |c: &nsh_base::EditorChange| {
                            editable.set(c.value.to_string())
                        })
                        .size_full(),
                ),
        )
        .child(
            view().w_full().h(px(196.0)).overflow_hidden().child(
                scroll()
                    .size_full()
                    .child(super::mono(plain_tall).text_size(px(12.0))),
            ),
        )
        .child(
            super::guard_culled_pointer_events(view())
                .w_full()
                .h(px(240.0))
                .overflow_hidden()
                .child(
                    diff_view()
                        .old_value(SharedString::from(old_diff))
                        .new_value(SharedString::from(new_diff))
                        .layout(DiffLayout::Unified)
                        .language("plaintext")
                        .soft_wrap(true)
                        .font_size(Points(12.0))
                        .line_height(Points(18.0))
                        .size_full(),
                ),
        )
        .child(
            view().w_full().h(px(180.0)).overflow_hidden().child(
                scroll().horizontal().size_full().child(
                    super::uncull_nested_scroll(view())
                        .h_full()
                        .w(px(960.0))
                        .child(
                            list(
                                || 25usize,
                                |at| {
                                    view()
                                        .h(px(28.0))
                                        .w_full()
                                        .child(text(move || format!("step {}", at.index())))
                                },
                            )
                            .estimated_item_size(px(28.0))
                            .flex_1()
                            .w_full(),
                        ),
                ),
            ),
        )
}

#[component]
fn GuardedScrollHarness() -> impl IntoElement {
    let selected = signal(false);
    let body = signal({
        let lines = (0..30)
            .map(|i| format!("  \"k{i}\": {i}"))
            .collect::<Vec<_>>()
            .join(",\n");
        format!("{{\n{lines}\n}}")
    });
    let editable = signal(
        (0..24)
            .map(|i| format!("X-Header-{i}: value-{i}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let lang = signal("json".to_string());
    let search = signal(String::new());
    view()
        .w(px(540.0))
        .h(px(600.0))
        .on_press(move || selected.set(true))
        .child(
            scroll().flex_1().w_full().child(
                super::uncull_nested_scroll(view())
                    .w_full()
                    .p_3()
                    .gap_3()
                    .child(when(
                        move || selected.get(),
                        move || guarded_scroll_children(body, editable, lang, search),
                    )),
            ),
        )
}

#[derive(Default)]
struct CulledScrollTree {
    kinds: HashMap<nsh_core::NodeId, nsh_core::ViewKind>,
    children: HashMap<nsh_core::NodeId, Vec<nsh_core::NodeId>>,
    frames: HashMap<nsh_core::NodeId, Bounds<Points>>,
    scroll_contents: HashMap<nsh_core::NodeId, Size<Points>>,
    scroll_horiz: HashMap<nsh_core::NodeId, bool>,
    pointer_events: HashMap<nsh_core::NodeId, PointerEvents>,
}

fn drive_culled_harness<C: nsh_core::element::Component + 'static>() -> CulledScrollTree {
    use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem};

    let mut core = super::tests_v05::init_core::<C>(Size::new(px(540.0), px(600.0)));
    core.set_content_culling(true);
    let mut tree = CulledScrollTree::default();
    let pump = |core: &mut Core<ApproxTextEngine>, tree: &mut CulledScrollTree| {
        let mut evs = Vec::new();
        for _ in 0..64 {
            let batch = core.commit();
            if let Some(b) = &batch {
                for item in &b.items {
                    match item {
                        MountItem::Create { id, kind } => {
                            tree.kinds.insert(*id, *kind);
                        }
                        MountItem::Insert {
                            parent,
                            child,
                            before,
                        } => {
                            let list = tree.children.entry(*parent).or_default();
                            list.retain(|c| c != child);
                            match before.and_then(|b| list.iter().position(|c| *c == b)) {
                                Some(pos) => list.insert(pos, *child),
                                None => list.push(*child),
                            }
                        }
                        MountItem::Frame { id, frame } => {
                            tree.frames.insert(*id, *frame);
                        }
                        MountItem::ScrollConfig { id, horizontal, .. } => {
                            tree.scroll_horiz.insert(*id, *horizontal);
                        }
                        MountItem::ScrollContent { id, size } => {
                            tree.scroll_contents.insert(*id, *size);
                        }
                        MountItem::ViewProps { id, props } => {
                            tree.pointer_events.insert(*id, props.pointer_events);
                        }
                        _ => {}
                    }
                }
            }
            evs.clear();
            core.take_events(&mut evs);
            let mut any = false;
            for ev in evs.drain(..) {
                if let nsh_core::element::JsEvent::Event(id, kind, payload) = ev {
                    any |= core.component_event(id, kind, &payload);
                }
            }
            if batch.is_none() && !any && !core.has_paced_mounts() {
                break;
            }
        }
    };
    pump(&mut core, &mut tree);
    core.component_event(
        2,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    pump(&mut core, &mut tree);
    core.set_content_culling(false);
    pump(&mut core, &mut tree);
    tree
}

fn find_editor_paint_overlays(
    tree: &CulledScrollTree,
) -> Vec<(nsh_core::NodeId, nsh_core::NodeId, nsh_core::NodeId)> {
    use nsh_core::ViewKind;

    let mut found = Vec::new();
    for (&outer_id, kids) in &tree.children {
        if tree.kinds.get(&outer_id) != Some(&ViewKind::View) || kids.len() < 2 {
            continue;
        }
        let has_sink = kids
            .iter()
            .any(|k| tree.kinds.get(k) == Some(&ViewKind::Input));
        if tree.kinds.get(&kids[0]) != Some(&ViewKind::Scroll) || !has_sink {
            continue;
        }
        let vscroll_id = kids[0];
        let mut stack = vec![vscroll_id];
        let mut paint_id = None;
        while let Some(node) = stack.pop() {
            if let Some(node_kids) = tree.children.get(&node) {
                if node_kids.len() == 3
                    && node_kids
                        .iter()
                        .all(|k| tree.kinds.get(k) == Some(&ViewKind::View))
                    && tree.pointer_events.get(&node_kids[1]) == Some(&PointerEvents::BoxNone)
                {
                    paint_id = Some(node_kids[2]);
                    break;
                }
                stack.extend(node_kids.iter().copied());
            }
        }
        if let Some(paint_id) = paint_id {
            found.push((outer_id, vscroll_id, paint_id));
        }
    }
    found
}

#[tokio::test]
async fn nested_scroll_widgets_emit_scroll_content_under_content_culling() {
    use nsh_core::ViewKind;

    let sample_json: String = (0..32)
        .map(|i| format!("  \"field_{i:02}\": \"value_{i:02}\""))
        .collect::<Vec<_>>()
        .join(",\n");
    let sample_json = format!("{{\n{sample_json}\n}}");
    assert_eq!(super::editor_box_height(&sample_json, 0.0), 286.0);

    let unguarded = drive_culled_harness::<UnguardedRawEditorHarness>();
    let unguarded_editors = find_editor_paint_overlays(&unguarded);
    assert_eq!(unguarded_editors.len(), 1);
    assert_eq!(
        unguarded.pointer_events.get(&unguarded_editors[0].2),
        Some(&PointerEvents::None)
    );

    let guarded = drive_culled_harness::<GuardedScrollHarness>();
    let guarded_editors = find_editor_paint_overlays(&guarded);
    assert_eq!(
        guarded_editors.len(),
        2,
        "expected code_body + compose_editor to mount"
    );
    for (outer_id, vscroll_id, paint_id) in &guarded_editors {
        assert_eq!(
            guarded.pointer_events.get(paint_id),
            Some(&PointerEvents::None),
            "editor (outer={outer_id}) Layer::Paint ({paint_id}) MUST mount pointer_events: None!"
        );
        let vf = guarded.frames[vscroll_id];
        let vc = guarded.scroll_contents[vscroll_id];
        assert!(vc.height.0 > vf.size.height.0);
    }

    let vertical_overflowing = guarded
        .frames
        .iter()
        .filter(|(id, f)| {
            guarded.kinds.get(id) == Some(&ViewKind::Scroll)
                && !guarded.scroll_horiz.get(id).copied().unwrap_or(false)
                && guarded
                    .scroll_contents
                    .get(id)
                    .is_some_and(|c| c.height.0 > f.size.height.0)
        })
        .count();
    assert!(vertical_overflowing >= 5, "got {vertical_overflowing}");
    let horizontal_overflowing = guarded
        .frames
        .iter()
        .filter(|(id, f)| {
            guarded.kinds.get(id) == Some(&ViewKind::Scroll)
                && guarded.scroll_horiz.get(id).copied().unwrap_or(false)
                && guarded
                    .scroll_contents
                    .get(id)
                    .is_some_and(|c| c.width.0 > f.size.width.0)
        })
        .count();
    assert!(horizontal_overflowing >= 1, "got {horizontal_overflowing}");
}

#[test]
fn all_app_shell_on_key_bindings_are_non_reserved_and_mount_cleanly() {
    use nsh_core::keymap::Keystroke;
    use nsh_core::platform::Os;

    let src = include_str!("../app_shell.rs");
    let extract_bindings = |source: &str| {
        let mut out = Vec::new();
        for needle in ["on_key(", "on_key_with("] {
            let mut rest = source;
            while let Some(pos) = rest.find(needle) {
                let after = &rest[pos + needle.len()..];
                let Some(lit) = after.trim_start().strip_prefix('"') else {
                    rest = after;
                    continue;
                };
                if let Some(end) = lit.find('"') {
                    out.push(lit[..end].to_string());
                }
                rest = after;
            }
        }
        out
    };
    let bindings = extract_bindings(src);
    // Ensure Windows CRLF checkouts extract the exact same bindings as LF.
    let crlf_src = src.replace("\r\n", "\n").replace('\n', "\r\n");
    assert_eq!(bindings, extract_bindings(&crlf_src));
    assert!(
        bindings.len() >= 10,
        "expected to extract all on_key / on_key_with bindings from app_shell.rs, got {bindings:?}"
    );
    assert!(
        bindings.iter().any(|b| b == "mod+shift+m"),
        "marker shortcut should be mod+shift+m: {bindings:?}"
    );
    assert!(
        !bindings.iter().any(|b| b == "mod+m"),
        "reserved macOS shortcut mod+m must not be bound: {bindings:?}"
    );

    for spec in &bindings {
        let apple_ks = Keystroke::parse_with(spec, true)
            .unwrap_or_else(|e| panic!("apple keystroke parse failed for `{spec}`: {e}"));
        let other_ks = Keystroke::parse_with(spec, false)
            .unwrap_or_else(|e| panic!("non-apple keystroke parse failed for `{spec}`: {e}"));
        for os in [Os::MacOs, Os::Ios] {
            assert!(
                apple_ks.reserved(os).is_none(),
                "on_key `{spec}` is reserved on {os:?}: {:?}",
                apple_ks.reserved(os)
            );
        }
        for os in [Os::Linux, Os::Windows, Os::Android, Os::Web] {
            assert!(
                other_ks.reserved(os).is_none(),
                "on_key `{spec}` is reserved on {os:?}: {:?}",
                other_ks.reserved(os)
            );
        }
    }

    thread_local! {
        static TEST_BINDINGS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    TEST_BINDINGS.with(|cell| *cell.borrow_mut() = bindings);

    #[component]
    fn OnKeyAuditHarness() -> impl IntoElement {
        TEST_BINDINGS.with(|cell| {
            for spec in cell.borrow().iter() {
                on_key(spec, |_| {});
            }
        });
        view().w(px(200.0)).h(px(100.0))
    }

    let _ = mount_headless_component::<OnKeyAuditHarness>(Size::new(px(200.0), px(100.0)));
}
