use super::*;

#[test]
fn wide_three_layout_places_request_and_response_side_by_side() {
    use nsh_core::prelude::*;
    use std::cell::RefCell;

    type SideBounds = (Option<Bounds<Points>>, Option<Bounds<Points>>);
    thread_local! {
        static BOUNDS: RefCell<SideBounds> = const { RefCell::new((None, None)) };
    }

    #[component]
    fn WideThreeHarness() -> impl IntoElement {
        let layout_mode = signal(crate::config::LayoutMode::TopBottom);
        let side_by_side = move || layout_mode.get() == crate::config::LayoutMode::TopBottom;
        view().w(px(600.0)).h(px(600.0)).child(
            scroll().w_full().h_full().child(
                super::uncull_nested_scroll(view())
                    .pl_3p5()
                    .pr_5()
                    .py_3p5()
                    .gap_3p5()
                    .child(
                        when(side_by_side, move || {
                            view()
                                .w_full()
                                .flex_row()
                                .items_start()
                                .gap_3p5()
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .on_layout(move |b: &Bounds<Points>| {
                                            BOUNDS.with(|cell| cell.borrow_mut().0 = Some(*b));
                                        })
                                        .child(view().w_full().h(px(100.0))),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .on_layout(move |b: &Bounds<Points>| {
                                            BOUNDS.with(|cell| cell.borrow_mut().1 = Some(*b));
                                        })
                                        .child(view().w_full().h(px(120.0))),
                                )
                        })
                        .otherwise(move || view().w_full().h(px(200.0))),
                    ),
            ),
        )
    }

    let _ = super::tests_v05::mount::<WideThreeHarness>(Size::new(px(600.0), px(600.0)));

    let (l, r) = BOUNDS.with(|cell| *cell.borrow());
    let l = l.expect("left_bounds");
    let r = r.expect("right_bounds");
    assert!(
        l.size.width.0 > 200.0 && r.size.width.0 > 200.0 && r.origin.x.0 > l.origin.x.0 + 100.0,
        "left={l:?}, right={r:?}"
    );
}

#[test]
fn top_bottom_detail_places_request_left_and_response_right() {
    let src = include_str!("../detail_summary.rs");
    let start = src.find("fn ready_detail(").expect("fn ready_detail");
    let rest = &src[start..];
    let end = rest.find("\nfn ").unwrap_or(rest.len());
    let body = &rest[..end];
    let (tb_branch, split_branch) = body
        .split_once(".otherwise(")
        .expect("ready_detail side_by_side/otherwise branches");
    let tb_req = tb_branch
        .find("request_cards(")
        .expect("request_cards in TopBottom branch");
    let tb_res = tb_branch
        .find("response_cards(")
        .expect("response_cards in TopBottom branch");
    assert!(
        tb_req < tb_res,
        "TopBottom detail must render request cards on the left before response cards on the right"
    );
    let split_res = split_branch
        .find("response_cards(")
        .expect("response_cards in Split branch");
    let split_req = split_branch
        .find("request_cards(")
        .expect("request_cards in Split branch");
    assert!(
        split_res < split_req,
        "Split detail stack order must stay response cards before request cards"
    );
}

#[test]
fn top_bottom_layout_expands_unset_columns_to_fill_window_width() {
    let shown = super::ListColumns::from_config(&crate::config::Config::default());
    let mut custom = std::collections::HashMap::new();
    custom.insert("path".to_string(), 300);

    let split_cols = super::flow_table_columns_for_layout(shown, &custom, false, 1200.0);
    let split_sum: f32 = split_cols
        .iter()
        .filter(|c| !c.hidden)
        .map(|c| c.width.unwrap().0)
        .sum();
    assert_eq!(split_sum, 662.0);

    let tb_unset = super::flow_table_columns_for_layout(
        shown,
        &std::collections::HashMap::new(),
        true,
        1200.0,
    );
    let tb_sum: f32 = tb_unset
        .iter()
        .filter(|c| !c.hidden)
        .map(|c| c.width.unwrap().0)
        .sum();
    assert!((1150.0..=1184.0).contains(&tb_sum), "tb_sum={tb_sum}");
    let hidden_host = tb_unset
        .iter()
        .find(|c| c.key.as_ref() == "host")
        .expect("hidden host column present");
    assert!(hidden_host.hidden);
    assert_eq!(hidden_host.width.unwrap().0, 88.0);
    let path_w = tb_unset
        .iter()
        .find(|c| !c.hidden && c.key.as_ref() == "path")
        .unwrap()
        .width
        .unwrap()
        .0;
    assert!(path_w > 500.0, "path_w={path_w}");

    // Explicitly set column keeps its custom width while unset columns expand.
    let tb_partial = super::flow_table_columns_for_layout(shown, &custom, true, 1200.0);
    let custom_path_w = tb_partial
        .iter()
        .find(|c| !c.hidden && c.key.as_ref() == "path")
        .unwrap()
        .width
        .unwrap()
        .0;
    assert_eq!(custom_path_w, 300.0);
}

#[test]
fn wide_three_layout_clamps_list_width_and_preserves_detail_space() {
    let clamped = super::clamp_list_px_for_layout(
        660.0,
        1200.0,
        crate::config::LayoutMode::Split,
        super::SIDEBAR_WIDTH_DEFAULT,
    );
    let detail_remaining = 1200.0 - super::SIDEBAR_WIDTH_DEFAULT - clamped;
    assert!(
        detail_remaining >= 396.0,
        "detail pane should stay >= 396px at 1200px Split with sidebar, got {detail_remaining}"
    );
    let split_clamped =
        super::clamp_list_px_for_layout(660.0, 1200.0, crate::config::LayoutMode::Split, 0.0);
    assert_eq!(split_clamped, 660.0);

    assert!(!super::sidebar_effectively_collapsed(false, 0.0));
    assert!(!super::sidebar_effectively_collapsed(false, 880.0));
    assert!(super::sidebar_effectively_collapsed(false, 879.0));
    assert!(super::sidebar_effectively_collapsed(false, 640.0));
    assert!(super::sidebar_effectively_collapsed(true, 1200.0));
}

#[test]
fn onboarding_grid_cols_responsive_threshold() {
    assert_eq!(super::onboarding_grid_cols(0.0), 2);
    assert_eq!(super::onboarding_grid_cols(396.0), 1);
    assert_eq!(super::onboarding_grid_cols(459.0), 1);
    assert_eq!(super::onboarding_grid_cols(460.0), 2);
    assert_eq!(super::onboarding_grid_cols(720.0), 2);
}

#[test]
fn onboarding_grid_aligns_columns_and_collapses_narrow() {
    use nsh_core::prelude::*;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static TEST_WIDTH: Cell<f32> = const { Cell::new(580.0) };
        static GRID_BOUNDS: RefCell<[Option<Bounds<Points>>; 4]> = const { RefCell::new([None; 4]) };
    }

    #[component]
    fn OnboardingGridHarness() -> impl IntoElement {
        let w = TEST_WIDTH.with(Cell::get);
        let tile = |idx: usize| {
            nsh_base::button()
                .w_full()
                .min_w(px(0.0))
                .h(px(56.0))
                .on_layout(move |b: &Bounds<Points>| {
                    GRID_BOUNDS.with(|cell| cell.borrow_mut()[idx] = Some(*b));
                })
                .child(text(format!("Card {idx}")))
        };
        view().w(px(w)).h(px(400.0)).child(
            scroll().w_full().h_full().child(
                super::uncull_nested_scroll(view()).w_full().p_4().child(
                    view()
                        .w_full()
                        .grid()
                        .grid_cols(super::onboarding_grid_cols(w))
                        .gap_2p5()
                        .child(tile(0))
                        .child(tile(1))
                        .child(tile(2))
                        .child(tile(3)),
                ),
            ),
        )
    }

    let measure_grid = |width: f32| -> [Bounds<Points>; 4] {
        TEST_WIDTH.with(|cell| cell.set(width));
        GRID_BOUNDS.with(|cell| *cell.borrow_mut() = [None; 4]);
        let _ = super::tests_v05::mount::<OnboardingGridHarness>(Size::new(px(width), px(400.0)));
        GRID_BOUNDS.with(|cell| {
            let arr = *cell.borrow();
            [
                arr[0].expect("card 0"),
                arr[1].expect("card 1"),
                arr[2].expect("card 2"),
                arr[3].expect("card 3"),
            ]
        })
    };

    let wide = measure_grid(580.0);
    assert!(
        (wide[0].size.width.0 - wide[1].size.width.0).abs() <= 0.5
            && (wide[0].size.width.0 - wide[2].size.width.0).abs() <= 0.5
            && (wide[0].size.width.0 - wide[3].size.width.0).abs() <= 0.5,
        "2x2 columns should share equal widths: {wide:?}"
    );
    assert!(
        (wide[0].origin.x.0 - wide[2].origin.x.0).abs() <= 0.5
            && (wide[1].origin.x.0 - wide[3].origin.x.0).abs() <= 0.5
            && wide[1].origin.x.0 > wide[0].origin.x.0 + 100.0
            && wide[2].origin.y.0 > wide[0].origin.y.0 + 40.0,
        "2x2 items should align vertically and horizontally: {wide:?}"
    );

    let narrow = measure_grid(410.0);
    for idx in 0..4 {
        assert!(
            (narrow[idx].origin.x.0 - narrow[0].origin.x.0).abs() <= 0.5
                && narrow[idx].size.width.0 > 360.0,
            "1-col card {idx} should fill narrow width cleanly: {narrow:?}"
        );
        if idx > 0 {
            assert!(
                narrow[idx].origin.y.0 > narrow[idx - 1].origin.y.0 + 40.0,
                "1-col cards should stack vertically: {narrow:?}"
            );
        }
    }
}

#[test]
fn single_entry_domain_group_updates_count_error_badge_and_label_reactively() {
    use crate::session::{FacetEntry, FacetKind, SessionFacets};
    use nsh_core::{EventKind, EventPayload, PressEvent};

    #[component]
    fn SingleDomainSidebarHarness() -> impl IntoElement {
        provide_context(signal(Some(crate::i18n::Lang::En)));
        super::provide_mono_font(false);
        let step = signal(0_u8);
        let facets = signal(SessionFacets {
            domains: vec![FacetEntry {
                label: "127.0.0.1".into(),
                token: "127.0.0.1".into(),
                kind: FacetKind::Domain,
                count: 1,
                error_count: 0,
            }],
            apps: Vec::new(),
        });
        let filter = signal(String::new());
        let width = signal(super::SIDEBAR_WIDTH_DEFAULT);
        let collapsed = signal(false);
        view()
            .w(px(260.0))
            .h(px(500.0))
            .on_press(move || {
                let next = step.get() + 1;
                step.set(next);
                let domain = match next {
                    1 => FacetEntry {
                        label: "127.0.0.1".into(),
                        token: "127.0.0.1".into(),
                        kind: FacetKind::Domain,
                        count: 5,
                        error_count: 1,
                    },
                    2 => FacetEntry {
                        label: "127.0.0.1".into(),
                        token: "127.0.0.1".into(),
                        kind: FacetKind::Domain,
                        count: 8,
                        error_count: 3,
                    },
                    _ => FacetEntry {
                        label: "api.local".into(),
                        token: "api.local".into(),
                        kind: FacetKind::Domain,
                        count: 8,
                        error_count: 0,
                    },
                };
                facets.set(SessionFacets {
                    domains: vec![domain],
                    apps: Vec::new(),
                });
            })
            .child(super::facet_sidebar(facets, filter, width, collapsed))
    }

    let (mut core, mut tree) =
        mount_headless_component::<SingleDomainSidebarHarness>(Size::new(px(260.0), px(500.0)));

    let row_texts = |tree: &HeadlessMountTree, host: &str| -> Vec<String> {
        let label_id = tree
            .texts
            .iter()
            .find_map(|(id, text)| (text == host && tree.parent.contains_key(id)).then_some(*id))
            .expect("domain label mounted");
        let row_id = tree.parent[&label_id];
        tree.collect_live_texts(row_id)
    };

    // Initial: count=1, error_count=0 (no error badge).
    assert_eq!(row_texts(&tree, "127.0.0.1"), vec!["127.0.0.1", "1"]);

    // Step 1: count 1 -> 5, error_count 0 -> 1.
    core.component_event(
        2,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    tree.pump(&mut core);
    assert_eq!(row_texts(&tree, "127.0.0.1"), vec!["127.0.0.1", "1", "5"]);

    // Step 2: count 5 -> 8, error_count 1 -> 3.
    core.component_event(
        2,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    tree.pump(&mut core);
    assert_eq!(row_texts(&tree, "127.0.0.1"), vec!["127.0.0.1", "3", "8"]);

    // Step 3: swapped single domain & error_count cleared to 0.
    core.component_event(
        2,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    tree.pump(&mut core);
    assert_eq!(row_texts(&tree, "api.local"), vec!["api.local", "8"]);
}
