use super::*;

#[test]
fn hex_display_numbers_each_row_and_copy_does_not() {
    let body: Vec<u8> = (0..20).collect();
    let shown = super::hex_display_rows(&body, 16);
    let mut lines = shown.lines();
    let first = lines.next().unwrap();
    let second = lines.next().unwrap();
    assert!(first.starts_with("0001  "), "{first}");
    assert!(second.starts_with("0002  "), "{second}");
    assert!(first.split_whitespace().skip(1).count() == 16);
    let wide = super::hex_display_rows(&body, 32);
    assert_eq!(wide.lines().count(), 1, "{wide}");
    assert!(wide.split_whitespace().skip(1).count() == 20);
    assert!(wide.contains("0f  10 "), "{wide}");
    assert_eq!(super::hex_row_bytes(400.0), 16);
    assert_eq!(super::hex_row_bytes(super::hex_line_width(32)), 32);
    assert_eq!(super::hex_row_bytes(super::hex_line_width(32) - 1.0), 16);
    assert_eq!(super::hex_cols_for_pane(0.0), 16);
    assert_eq!(super::hex_cols_for_pane(400.0), 16);
    let wide_pane = super::hex_line_width(32) + super::HEX_TEXT_PAD + super::HEX_AREA_CHROME;
    assert_eq!(super::hex_cols_for_pane(wide_pane), 32);
    assert_eq!(super::hex_cols_for_pane(wide_pane - 1.0), 16);
    let copied = super::hex_dump(&body);
    assert!(!copied.contains("0001"), "{copied}");
    assert!(copied.starts_with("00 01 02 "));
    assert!(
        super::response_hex_for_view(true, "/tmp/preview.png", body.clone()).is_empty(),
        "pretty image view hides hex bytes"
    );
    assert_eq!(
        super::response_hex_for_view(false, "/tmp/preview.png", body.clone()),
        body,
        "raw image view keeps hex bytes for 16/32-byte responsive reflow"
    );
}

#[test]
fn body_box_follows_the_text_and_stops_at_fifteen_lines() {
    assert_eq!(super::body_box_height(1), 34.0);
    assert_eq!(super::body_box_height(super::body_line_count("a\nb")), 52.0);
    assert_eq!(super::body_box_height(10), 196.0);
    assert_eq!(super::body_box_height(15), 286.0);
    assert_eq!(super::body_box_height(40), 286.0);
    assert_eq!(super::editor_box_height("only", 0.0), 34.0);
    let long = "x\n".repeat(30);
    assert_eq!(super::editor_box_height(&long, 0.0), 286.0);
}

#[test]
fn soft_wrapped_long_lines_open_the_editor_box() {
    // Minified JS: one line, many rows once wrapped, so the box goes full height.
    let minified = "a".repeat(20_000);
    assert!(super::wrapped_line_count(&minified, 100) > super::BODY_LINES);
    assert_eq!(super::editor_box_height(&minified, 800.0), 286.0);
    // A line a bit wider than the box takes two rows, not the full height.
    let cols = super::editor_wrap_cols(800.0);
    let two_rows = "b".repeat(cols + 1);
    assert_eq!(super::wrapped_line_count(&two_rows, cols), 2);
    assert_eq!(super::editor_box_height(&two_rows, 800.0), 52.0);
    // Short lines still count one row each; empty lines too.
    assert_eq!(super::wrapped_line_count("a\n\nb", 80), 3);
    assert_eq!(super::editor_wrap_cols(0.0), 80);
    assert_eq!(super::editor_wrap_cols(100.0), 20);
}

#[test]
fn body_text_cuts_on_a_char_boundary() {
    let mut raw = vec![b'a'; 256 * 1024 - 2];
    raw.extend_from_slice("不".as_bytes());
    raw.extend(std::iter::repeat_n(b'b', 40));
    let shown = super::body_text(&raw, false, None, None, super::Lang::Zh, 0);
    assert_eq!(shown.text.len(), 256 * 1024 - 2);
    assert!(shown.text.is_char_boundary(shown.text.len()));
    assert!(shown.text.chars().all(|ch| ch == 'a'));
    let rest = raw.len() - shown.text.len();
    assert!(shown.note.contains(&rest.to_string()), "{}", shown.note);
    assert!(shown.window.has_more());
    assert!(!shown.window.has_prev());

    let ascii = vec![b'x'; 256 * 1024 + 10];
    let ascii_shown = super::body_text(&ascii, false, None, None, super::Lang::En, 0);
    assert_eq!(ascii_shown.text.len(), 256 * 1024);
    assert!(
        ascii_shown.note.contains("10 more bytes"),
        "{}",
        ascii_shown.note
    );

    let next = super::body_text(
        &ascii,
        false,
        None,
        None,
        super::Lang::En,
        ascii_shown.window.end,
    );
    assert_eq!(next.text, "x".repeat(10));
    assert!(next.window.has_prev());
    assert!(!next.window.has_more());
    assert!(
        next.note.contains("Showing bytes 262145-262154 of 262154"),
        "{}",
        next.note
    );

    let continued = super::body_text(&raw, false, None, None, super::Lang::Zh, shown.window.end);
    assert!(continued.text.starts_with('不'), "{}", continued.text);
    assert!(continued.text.ends_with('b'));
    assert!(continued.window.has_prev());
    let inside = super::body_text(&raw, false, None, None, super::Lang::Zh, 256 * 1024);
    assert_eq!(inside.text, continued.text);

    let mut binary = vec![0xff; 5000];
    binary[0] = 0xfe;
    let binary_shown = super::body_text(&binary, false, None, None, super::Lang::Zh, 4096);
    assert_eq!(binary_shown.hex.len(), 4096);
    assert!(!binary_shown.window.has_more());
    assert!(!binary_shown.window.has_prev());
    assert!(
        binary_shown.note.contains("4,096") && binary_shown.note.contains("5,000"),
        "{}",
        binary_shown.note
    );

    let payload = format!("{{\"k\":\"{}\"}}", "a".repeat(super::BODY_DISPLAY_CAP));
    let mut pretty_first =
        super::body_text(payload.as_bytes(), false, None, None, super::Lang::En, 0);
    super::apply_pretty(
        &mut pretty_first,
        payload.as_bytes(),
        Some("application/json"),
        super::Lang::En,
        0,
    );
    assert!(pretty_first.window.has_more(), "{}", pretty_first.note);
    assert!(pretty_first.text.len() <= super::BODY_DISPLAY_CAP);
    assert!(
        pretty_first.note.contains("more bytes"),
        "{}",
        pretty_first.note
    );
    let mut pretty_next = super::body_text(
        payload.as_bytes(),
        false,
        None,
        None,
        super::Lang::En,
        pretty_first.window.end,
    );
    super::apply_pretty(
        &mut pretty_next,
        payload.as_bytes(),
        Some("application/json"),
        super::Lang::En,
        pretty_first.window.end,
    );
    assert!(pretty_next.window.has_prev());
    assert_ne!(pretty_next.text, pretty_first.text);
    assert!(
        pretty_next.note.contains("Showing bytes"),
        "{}",
        pretty_next.note
    );

    let expired_shown = super::body_text(&[], false, Some(65536), None, super::Lang::Zh, 0);
    assert!(expired_shown.text.is_empty());
    assert!(
        expired_shown.note.contains("64.0 KB"),
        "{}",
        expired_shown.note
    );
}

fn assert_narrow_body_header_layout(
    pane_w: f32,
    with_query: bool,
    expect_single_row: bool,
    body_pane_w: &std::cell::Cell<f32>,
    body_search_q: &std::cell::Cell<bool>,
    mount_fn: impl Fn(
        f32,
    ) -> (
        nsh_core::Core<nsh_core::ApproxTextEngine>,
        HeadlessMountTree,
    ),
) {
    use nsh_core::ViewKind;

    body_pane_w.set(pane_w);
    body_search_q.set(with_query);
    let (_core, tree) = mount_fn(pane_w);
    let title_id = tree
        .texts
        .iter()
        .find_map(|(id, text)| (text == "Response body").then_some(*id))
        .expect("Response body title");
    let badge_id = tree
        .texts
        .iter()
        .find_map(|(id, text)| (text == "11 B").then_some(*id))
        .expect("Response body byte badge");
    let search_id = tree
        .kinds
        .iter()
        .find_map(|(id, kind)| {
            (*kind == ViewKind::Input
                && tree.frames.get(id).is_some_and(|f| f.size.width.0 >= 40.0))
            .then_some(*id)
        })
        .expect("Search input");
    let title = tree.abs_frame(title_id);
    let badge = tree.abs_frame(badge_id);
    let search = tree.abs_frame(search_id);
    assert!(
        (title.origin.y.0 - badge.origin.y.0).abs() < 10.0
            && badge.origin.x.0 >= title.origin.x.0 + title.size.width.0,
        "pane_w={pane_w}: byte badge must stay on title row right of title: title={title:?} badge={badge:?}"
    );
    let same_row = (title.origin.y.0 - search.origin.y.0).abs() < 10.0;
    if expect_single_row {
        assert!(same_row, "pane_w={pane_w}: expected single-row header");
        let gap = search.origin.x.0 - (badge.origin.x.0 + badge.size.width.0);
        assert!(gap >= 8.0, "pane_w={pane_w}: gap={gap:.1}px < 8px");
    } else if same_row {
        let gap = search.origin.x.0 - (badge.origin.x.0 + badge.size.width.0);
        assert!(gap >= 8.0, "pane_w={pane_w}: gap={gap:.1}px < 8px");
    } else {
        assert!(
            search.origin.y.0 >= title.origin.y.0 + title.size.height.0,
            "pane_w={pane_w}: wrapped search row must sit below title"
        );
    }
}

#[tokio::test]
async fn body_section_header_keeps_gap_between_title_and_search_at_narrow_split() {
    use nsh_core::ViewKind;
    use std::cell::Cell;

    thread_local! {
        static BODY_PANE_W: Cell<f32> = const { Cell::new(400.0) };
        static BODY_SEARCH_Q: Cell<bool> = const { Cell::new(false) };
        static BODY_FOLDED: Cell<bool> = const { Cell::new(false) };
    }

    #[component]
    fn NarrowBodyHeaderHarness() -> impl IntoElement {
        provide_context(signal(Some(crate::i18n::Lang::En)));
        super::provide_mono_font(false);
        let pane_w = BODY_PANE_W.with(Cell::get);
        let controls = make_test_controls("body-header-test");
        let shown = make_test_json_shown(pane_w);
        if BODY_SEARCH_Q.with(Cell::get) {
            shown.res_search.set("ok".into());
        }
        let selected = signal(Some(2_u64));
        let baseline = signal(None::<u64>);
        let folded = signal(if BODY_FOLDED.with(Cell::get) {
            super::FOLD_RES_BODY
        } else {
            0_u8
        });
        view()
            .w(px(pane_w))
            .h(px(400.0))
            .pl_3p5()
            .pr_5()
            .py_3p5()
            .child(super::body_section(
                "响应正文",
                "Response body",
                shown.response_body,
                shown.response_hex,
                shown.response_note,
                shown.response_language,
                shown.response_doc,
                signal(Vec::new()),
                shown.res_search,
                true,
                shown,
                controls,
                selected,
                baseline,
                folded,
                super::FOLD_RES_BODY,
                shown.res_body_loading,
            ))
    }

    BODY_FOLDED.with(|c| c.set(false));
    for (pane_w, with_query, expect_single_row) in [
        (460.0, false, true),
        (400.0, false, false),
        (396.0, false, false),
        (400.0, true, false),
        (300.0, false, false),
    ] {
        BODY_PANE_W.with(|pw| {
            BODY_SEARCH_Q.with(|sq| {
                assert_narrow_body_header_layout(
                    pane_w,
                    with_query,
                    expect_single_row,
                    pw,
                    sq,
                    |w| {
                        mount_headless_component::<NarrowBodyHeaderHarness>(Size::new(
                            px(w),
                            px(400.0),
                        ))
                    },
                );
            });
        });
    }

    BODY_PANE_W.with(|c| c.set(460.0));
    BODY_SEARCH_Q.with(|c| c.set(false));
    BODY_FOLDED.with(|c| c.set(true));
    let (_core, folded_tree) =
        mount_headless_component::<NarrowBodyHeaderHarness>(Size::new(px(460.0), px(400.0)));
    assert!(folded_tree.texts.values().any(|t| t == "Response body"));
    assert!(folded_tree.texts.values().any(|t| t == "11 B"));
    assert!(
        !folded_tree
            .kinds
            .values()
            .any(|kind| *kind == ViewKind::Input)
    );
    assert!(
        !folded_tree
            .texts
            .values()
            .any(|t| t == "Pretty" || t == "Raw")
    );
}

#[tokio::test]
async fn code_body_resets_scroll_on_flow_or_page_change_and_keeps_same_flow_scroll() {
    fn json_lines(prefix: &str, count: usize) -> String {
        let lines = (0..count)
            .map(|i| format!("  \"{prefix}_{i}\": {i}"))
            .collect::<Vec<_>>()
            .join(",\n");
        format!("{{\n{lines}\n}}")
    }

    #[component]
    fn CodeBodyScrollResetHarness() -> impl IntoElement {
        let selected = signal(Some(1_u64));
        let page_offset = signal(0_usize);
        let reset_key = computed(move || (selected.get(), page_offset.get()));
        let body = signal(json_lines("flow1", 80));
        let lang = signal("json".to_string());
        let search = signal(String::new());
        let editor_ref = component_ref::<super::Editor>();
        let step = signal(0_u8);
        let readout = signal(String::new());

        view()
            .w(px(560.0))
            .h(px(500.0))
            .on_press(move || {
                let cur = step.get();
                step.set(cur + 1);
                let y = editor_ref
                    .api::<super::EditorApi>()
                    .map(|api| api.scroll_offset().y.0);
                match cur {
                    0 => {
                        if let Some(api) = editor_ref.api::<super::EditorApi>() {
                            api.set_scroll_offset(Point::new(px(0.0), px(240.0)));
                        }
                        let after = editor_ref
                            .api::<super::EditorApi>()
                            .map(|api| api.scroll_offset().y.0);
                        readout.set(format!("step0={after:?}"));
                    }
                    1 => {
                        readout.set(format!("scrolled={y:?}"));
                        body.set(json_lines("flow1_chunk2", 80));
                    }
                    2 => {
                        readout.set(format!("same_flow={y:?}"));
                        selected.set(Some(2));
                        body.set(json_lines("flow2", 80));
                    }
                    3 => {
                        readout.set(format!("after_flow={y:?}"));
                        if let Some(api) = editor_ref.api::<super::EditorApi>() {
                            api.set_scroll_offset(Point::new(px(0.0), px(180.0)));
                        }
                    }
                    4 => {
                        readout.set(format!("rescrolled={y:?}"));
                        page_offset.set(65_536);
                        body.set(json_lines("flow2_page2", 80));
                    }
                    _ => {
                        readout.set(format!("after_page={y:?}"));
                    }
                }
            })
            .child(text(move || readout.get()))
            .child(super::code_body_with_ref(
                body, lang, search, reset_key, editor_ref,
            ))
    }

    let (mut core, mut tree) =
        mount_headless_component::<CodeBodyScrollResetHarness>(Size::new(px(560.0), px(500.0)));

    let step_press = |core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
                      tree: &mut HeadlessMountTree,
                      expected: &str| {
        tree.press_node(core, 2);
        let texts = tree.collect_live_texts(2);
        assert!(
            texts.iter().any(|t| t == expected),
            "expected `{expected}` in live texts, got: {texts:?}"
        );
    };

    step_press(&mut core, &mut tree, "step0=Some(240.0)");
    step_press(&mut core, &mut tree, "scrolled=Some(240.0)");
    step_press(&mut core, &mut tree, "same_flow=Some(240.0)");
    step_press(&mut core, &mut tree, "after_flow=Some(0.0)");
    step_press(&mut core, &mut tree, "rescrolled=Some(180.0)");
    step_press(&mut core, &mut tree, "after_page=Some(0.0)");
}
