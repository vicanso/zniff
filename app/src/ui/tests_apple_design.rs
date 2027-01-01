use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use nsh_core::NodeId;

use super::tests_v05::{
    HeadlessTree, desktop_env, make_ca_signals, make_compose, make_controls,
    make_empty_filter_state, make_profiles, make_row, make_seq_builder, make_shown, mount_desktop,
    mount_env, mount_reduced, provide_base_contexts,
};
use super::*;
use super::{InsideModalSurface, ui_modal, use_solid_surface};
use crate::i18n::Lang;

fn has_hidden_ancestor(tree: &HeadlessTree, exact_text: &str) -> bool {
    let Some(text_id) = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.texts.get(id).is_some_and(|s| s == exact_text))
    else {
        return false;
    };
    let mut cur = Some(text_id);
    while let Some(id) = cur {
        if tree.elements_hidden.get(&id) == Some(&true) {
            return true;
        }
        cur = tree.parent.get(&id).copied();
    }
    false
}

fn find_label_ids(tree: &HeadlessTree, label: &str) -> Vec<NodeId> {
    tree.live_node_ids()
        .into_iter()
        .filter(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
        .collect()
}

fn find_text_ids(tree: &HeadlessTree, text_val: &str) -> Vec<NodeId> {
    tree.live_node_ids()
        .into_iter()
        .filter(|id| tree.texts.get(id).is_some_and(|s| s == text_val))
        .collect()
}

fn touch_path_for(tree: &HeadlessTree, node_id: NodeId) -> Vec<NodeId> {
    let mut path = Vec::new();
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        path.push(id);
        cur = tree.parent.get(&id).copied();
    }
    path
}

fn dispatch_touch_drag(
    core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
    tree: &mut HeadlessTree,
    target: NodeId,
    dx: f32,
    t0: f64,
) {
    let frame = tree.abs_frame(target);
    let sx = frame.origin.x.0 + frame.size.width.0 * 0.5;
    let sy = frame.origin.y.0 + frame.size.height.0 * 0.5;
    let path = touch_path_for(tree, target);
    let make_ev = |phase: nsh_core::TouchPhase, ts: f64, x: f32, down: bool| {
        nsh_core::EventPayload::Touch(Box::new(nsh_core::TouchEvent {
            phase,
            timestamp: ts,
            points: vec![nsh_core::TouchPoint {
                id: 1,
                target,
                path: path.clone(),
                page: point(px(x), px(sy)),
                location: point(px(x - frame.origin.x.0), px(sy - frame.origin.y.0)),
                changed: true,
                pointer_type: nsh_core::PointerType::Mouse,
                pressure: if down { 0.5 } else { 0.0 },
                tilt_x: 0.0,
                tilt_y: 0.0,
                coalesced: Vec::new(),
                eraser: false,
                barrel: false,
            }],
            activated: None,
            modifiers: Default::default(),
        }))
    };

    core.component_event(
        nsh_core::ROOT_ID,
        nsh_core::EventKind::Touch,
        &make_ev(nsh_core::TouchPhase::Start, t0, sx, true),
    );
    tree.pump(core);

    if dx.abs() > 0.01 {
        core.component_event(
            nsh_core::ROOT_ID,
            nsh_core::EventKind::Touch,
            &make_ev(nsh_core::TouchPhase::Move, t0 + 16.0, sx + dx, true),
        );
        tree.pump(core);
    }

    core.component_event(
        nsh_core::ROOT_ID,
        nsh_core::EventKind::Touch,
        &make_ev(nsh_core::TouchPhase::End, t0 + 32.0, sx + dx, false),
    );
    tree.pump(core);
}

#[test]
fn modal_shell_interruptible_exit_reopen_and_reduced_motion_sync_unmount() {
    #[component]
    fn ModalExitHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let open = signal(false);
        let draft = signal("draft-123".to_string());
        view()
            .w(px(900.0))
            .h(px(700.0))
            .flex_col()
            .child(
                button()
                    .on_press(move |_: &()| open.set(true))
                    .child(text("OPEN")),
            )
            .child(
                button()
                    .on_press(move |_: &()| open.set(true))
                    .child(text("REOPEN")),
            )
            .child(text(move || format!("OPEN:{}", open.get())))
            .child(
                ui_modal(
                    move || open.get(),
                    Some(SharedString::from("Test")),
                    move || open.set(false),
                )
                .width(280.0, 460.0)
                .render(move || text(move || format!("DIRTY:{}", draft.get())).into_element()),
            )
    }

    // 1. Standard motion (`!reduce_motion`): Escape keeps modal mounted during 110ms exit
    //    with `accessibility_elements_hidden = true`, and mid-exit reopen restores it intact.
    let mut non_reduced_env = desktop_env(Size::new(px(900.0), px(700.0)));
    non_reduced_env.reduce_motion = false;
    let (mut core, mut tree) =
        mount_env::<ModalExitHarness>(Size::new(px(900.0), px(700.0)), Some(non_reduced_env));
    assert!(tree.press_text(&mut core, "OPEN"));
    assert!(tree.has_text("OPEN:true"));
    assert!(tree.has_text("DIRTY:draft-123"));
    assert!(!has_hidden_ancestor(&tree, "DIRTY:draft-123"));

    assert!(tree.press_escape(&mut core, false));
    assert!(tree.has_text("OPEN:false"));
    assert!(
        tree.has_text("DIRTY:draft-123"),
        "interruptible exit must keep modal rendered during 110ms fade-out"
    );
    assert!(
        has_hidden_ancestor(&tree, "DIRTY:draft-123"),
        "exiting modal host must hide contents from assistive technology"
    );

    assert!(tree.press_text(&mut core, "REOPEN"));
    assert!(tree.has_text("OPEN:true"));
    assert!(tree.has_text("DIRTY:draft-123"));
    assert!(
        !has_hidden_ancestor(&tree, "DIRTY:draft-123"),
        "reopening before 110ms must cancel exit and restore accessibility exposure"
    );

    // 2. Reduced motion: Escape unmounts modal synchronously without exit delay.
    let (mut r_core, mut r_tree) =
        mount_reduced::<ModalExitHarness>(Size::new(px(900.0), px(700.0)));
    assert!(r_tree.press_text(&mut r_core, "OPEN"));
    assert!(r_tree.has_text("DIRTY:draft-123"));
    assert!(r_tree.press_escape(&mut r_core, false));
    assert!(r_tree.has_text("OPEN:false"));
    assert!(
        !r_tree.has_text("DIRTY:draft-123"),
        "reduced-motion Escape must unmount modal synchronously"
    );
}

#[test]
fn inside_modal_surface_anti_stacking_and_live_reduce_transparency() {
    #[component]
    fn SurfaceAntiStackingHarness() -> impl IntoElement {
        provide_context(signal(Some(Lang::En)));
        provide_mono_font(false);
        provide_appearance_prefs(config::ThemeMode::Dark, 100, false);
        let controls = make_controls("surface-anti-stacking");
        let open = signal(true);
        view()
            .w(px(860.0))
            .h(px(640.0))
            .flex_col()
            .child(text(move || {
                format!("TOP|top_solid={}", use_solid_surface(false))
            }))
            .child(settings_reduce_transparency_row(controls))
            .child(
                ui_modal(
                    move || open.get(),
                    Some(SharedString::from("Surface")),
                    move || open.set(false),
                )
                .width(320.0, 520.0)
                .render(|| {
                    let nested = use_context::<InsideModalSurface>().is_some();
                    text(move || {
                        format!(
                            "MODAL|nested={nested}|modal_solid={}|top_solid={}",
                            use_solid_surface(nested),
                            use_solid_surface(false)
                        )
                    })
                    .into_element()
                }),
            )
    }

    let (mut core, mut tree) =
        mount_reduced::<SurfaceAntiStackingHarness>(Size::new(px(860.0), px(640.0)));
    assert!(tree.has_text("TOP|top_solid=false"));
    assert!(tree.has_text("MODAL|nested=true|modal_solid=true|top_solid=false"));

    // Toggle real Settings `Reduce transparency` switch on -> top-level becomes solid + persisted.
    let rt_label = "Reduce transparency";
    assert!(tree.press_text(&mut core, rt_label));
    assert!(tree.has_text("TOP|top_solid=true"));
    assert!(tree.has_text("MODAL|nested=true|modal_solid=true|top_solid=true"));
    assert!(saved_config().reduce_transparency);

    // Toggle off -> top-level returns to frosted translucency while nested modal stays solid.
    assert!(tree.press_text(&mut core, rt_label));
    assert!(tree.has_text("TOP|top_solid=false"));
    assert!(tree.has_text("MODAL|nested=true|modal_solid=true|top_solid=false"));
    assert!(!saved_config().reduce_transparency);
}

#[test]
fn toolbar_three_zone_summary_pill_and_network_preset_placement() {
    #[component]
    fn ThreeZoneWorkspaceHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let controls = make_controls("three-zone-ws");
        let profiles = make_profiles();
        let compose = make_compose();
        let seq_builder = make_seq_builder();
        let rows = signal(vec![
            Arc::new(make_row(1, "api.vicanso.dev", "/v1/a")),
            Arc::new(make_row(2, "api.vicanso.dev", "/v1/b")),
            Arc::new(make_row(3, "api.vicanso.dev", "/v1/c")),
        ]);
        let flow_total = signal(5_usize);
        let filter = signal("api".to_string());
        let selected = signal(Some(1_u64));
        let shown_phase = signal(Phase::Ready);
        let list_filter = signal(String::new());
        let columns = signal(ListColumns::from_config(&config::Config::default()));
        let filter_focus = element_ref();
        let empty_state = make_empty_filter_state(
            filter,
            filter,
            profiles.filter_enabled,
            list_filter,
            signal(EmptyFilterDiagnosis::default()),
            signal(false),
        );

        provide_context(profiles);
        provide_context(FlowListSummaryProps {
            rows,
            flow_total,
            filter,
            selected,
            shown_phase,
            compose,
            seq_builder,
        });

        let bar = toolbar(
            signal(StatusMsg::Idle),
            signal(false),
            make_ca_signals(true),
            signal(false),
            || {},
            || {},
            || {},
            || {},
            || {},
            || {},
            || {},
            controls.clone(),
            rows,
            flow_total,
            filter,
            signal(true),
            shown_phase,
            signal(String::new()),
            profiles,
            compose,
            seq_builder,
            selected,
            signal(UpdateState::default()),
        );

        let list_bar = flow_list_toolbar(
            profiles,
            empty_state,
            selected,
            columns,
            controls.clone(),
            filter_focus,
            Rc::new(|| {}),
        );

        let access = AccessControlProps {
            open: profiles.access_open,
            proxy_auth: profiles.proxy_auth,
            allow_hosts: profiles.allow_hosts,
            allow_hosts_strict: profiles.allow_hosts_strict,
            allow_hosts_locked: profiles.allow_hosts_locked,
            allow_denied: profiles.allow_denied,
            controls: controls.clone(),
        };
        let connect_hub = ConnectHubProps {
            controls: controls.clone(),
            running: signal(false),
            listen: signal("127.0.0.1:8877".into()),
            listen_all: signal(false),
            proxy_auth: profiles.proxy_auth,
            ca_ui: make_ca_signals(true),
            use_system_proxy: signal(false),
            adb_count: signal(0),
            tp_active: signal(false),
            #[cfg(not(target_arch = "wasm32"))]
            tp_status: signal(crate::transparent_proxy::TransparentProxyStatus::default()),
            #[cfg(not(target_arch = "wasm32"))]
            tp_apps: signal(Vec::new()),
            selected,
            install_ca: Rc::new(|| {}),
            toggle_system_proxy: Rc::new(|| {}),
            qr_open: signal(false),
            pending_qr: signal(false),
        };
        let watch = WatchPopoverProps {
            open: profiles.watch_open,
            rules: signal(Vec::new()),
            eval: signal(crate::watch::WatchEvaluation::default()),
            effective_filter: filter,
            list_filter,
            selected,
            active_tab: signal(0),
            baseline: signal(None),
            primary_filter: filter,
            filter_enabled: profiles.filter_enabled,
            controls: controls.clone(),
        };
        let foot = footer(
            signal("127.0.0.1:8877".into()),
            signal(false),
            signal("0 B".into()),
            signal(0),
            signal("8877".into()),
            signal(String::new()),
            signal(String::new()),
            signal(Vec::new()),
            signal("/zniff".into()),
            signal(false),
            access,
            signal(None),
            signal(false),
            connect_hub,
            watch,
            controls,
        );

        view()
            .w(px(1200.0))
            .h(px(760.0))
            .flex_col()
            .child(bar)
            .child(view().flex_1().child(list_bar))
            .child(foot)
            .child(text(move || format!("SEL:{:?}", selected.get())))
    }

    let (mut core, mut tree) =
        mount_reduced::<ThreeZoneWorkspaceHarness>(Size::new(px(1200.0), px(760.0)));

    // 1. Every interactive pressable inside toolbar opts out of window dragging.
    let root_col_id = tree.children[&nsh_core::ROOT_ID][0];
    let toolbar_id = tree.children[&root_col_id][0];
    assert_eq!(tree.window_drag.get(&toolbar_id), Some(&Some(true)));
    let mut stack = vec![toolbar_id];
    let mut pressable_count = 0_usize;
    while let Some(id) = stack.pop() {
        if id != toolbar_id
            && tree
                .events
                .get(&id)
                .is_some_and(|ev| ev.contains(nsh_core::EventKind::Press))
        {
            pressable_count += 1;
            let mut cur = Some(id);
            let mut opted_out = false;
            while let Some(node) = cur {
                if node == toolbar_id {
                    break;
                }
                if tree.window_drag.get(&node) == Some(&Some(false)) {
                    opted_out = true;
                    break;
                }
                cur = tree.parent.get(&node).copied();
            }
            assert!(
                opted_out,
                "toolbar pressable {id} must opt out of window_drag"
            );
        }
        if let Some(kids) = tree.children.get(&id) {
            stack.extend(kids.iter().copied());
        }
    }
    assert!(
        pressable_count >= 7,
        "expected >= 7 toolbar buttons, got {pressable_count}"
    );

    // 2. Layout switcher lives inside `More` menu (not top-left toolbar) and preserves dirty workspace state across A -> B -> A.
    assert!(find_label_ids(&tree, "Split layout").is_empty());
    assert!(!find_label_ids(&tree, "Collapse Domains & Apps sidebar").is_empty());
    assert!(tree.press_label(&mut core, "More"));
    assert!(tree.has_text("Layout"));
    assert!(tree.has_text("Top / Bottom"));
    assert!(tree.press_escape(&mut core, false));
    assert!(!tree.has_text("Top / Bottom"));

    assert!(tree.press_label(&mut core, "More"));
    assert!(tree.press_label(&mut core, "Top / Bottom split"));
    assert!(!tree.has_text("Top / Bottom"));
    assert!(find_label_ids(&tree, "Collapse Domains & Apps sidebar").is_empty());
    assert!(tree.has_text("SEL:Some(1)"));
    assert!(tree.has_text("api"));
    assert!(tree.has_text("3 / 5"));

    assert!(tree.press_label(&mut core, "More"));
    assert!(tree.press_label(&mut core, "Left / Right split"));
    assert!(!tree.has_text("Top / Bottom"));
    assert!(!find_label_ids(&tree, "Collapse Domains & Apps sidebar").is_empty());
    assert!(tree.has_text("SEL:Some(1)"));
    assert!(tree.has_text("api"));
    assert!(tree.has_text("3 / 5"));

    // 3. Idle Network preset lives in Footer (not Toolbar); Summary lives in Flow List toolbar.
    assert!(tree.has_text("Network"));
    assert!(!tree.has_text("Slow 3G"));
    let foot_net_id = find_text_ids(&tree, "Network")[0];
    assert!(tree.abs_frame(foot_net_id).origin.y.0 > 700.0);

    assert!(tree.has_text("SEL:Some(1)"));
    assert!(tree.has_text("3 / 5"));
    assert!(tree.press_text(&mut core, "Summary"));
    assert!(tree.has_text("SEL:None"));

    // 4. Selecting Slow 3G from Footer surfaces the active-only alert chip in Toolbar center.
    let foot_trigger_id = find_label_ids(&tree, "Network conditions")
        .into_iter()
        .find(|id| tree.abs_frame(*id).origin.y.0 > 700.0)
        .expect("footer network trigger");
    assert!(tree.press_node(&mut core, foot_trigger_id));
    assert!(tree.press_text(&mut core, "Slow 3G"));
    let top_alerts: Vec<_> = find_text_ids(&tree, "Slow 3G")
        .into_iter()
        .filter(|id| tree.abs_frame(*id).origin.y.0 < 52.0)
        .collect();
    assert!(
        !top_alerts.is_empty(),
        "active Slow 3G alert must surface in toolbar center island"
    );

    // Clearing throttling directly from the Toolbar active alert popover must close without
    // panicking when its own `when(is_throttled)` branch unmounts.
    let top_trigger_id = find_label_ids(&tree, "Network conditions")
        .into_iter()
        .find(|id| tree.abs_frame(*id).origin.y.0 < 52.0)
        .expect("toolbar network alert trigger");
    assert!(tree.press_node(&mut core, top_trigger_id));
    assert!(tree.press_text(&mut core, "No throttling"));
    assert!(!tree.has_text("Slow 3G"));

    // Re-enable Slow 3G and verify clearing via Footer trigger also succeeds cleanly.
    let foot_trigger_id = find_label_ids(&tree, "Network conditions")
        .into_iter()
        .find(|id| tree.abs_frame(*id).origin.y.0 > 700.0)
        .expect("footer network trigger");
    assert!(tree.press_node(&mut core, foot_trigger_id));
    assert!(tree.press_text(&mut core, "Slow 3G"));
    assert!(
        find_text_ids(&tree, "Slow 3G")
            .into_iter()
            .any(|id| tree.abs_frame(id).origin.y.0 < 52.0)
    );
    let foot_trigger_id = find_label_ids(&tree, "Network conditions")
        .into_iter()
        .find(|id| tree.abs_frame(*id).origin.y.0 > 700.0)
        .expect("footer network trigger");
    assert!(tree.press_node(&mut core, foot_trigger_id));
    assert!(tree.press_text(&mut core, "No throttling"));
    assert!(!tree.has_text("Slow 3G"));
    assert!(tree.has_text("Network"));
}

#[tokio::test]
async fn detail_sticky_summary_bar_transitions_and_top_bottom_compact() {
    thread_local! {
        static PIN_CHECK: std::cell::RefCell<Option<(Arc<Controls>, u64)>> =
            const { std::cell::RefCell::new(None) };
    }

    #[component]
    fn DetailStickyHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let controls = make_controls("detail-sticky");
        let id_a = controls.hub.with_session(|s| {
            s.open(crate::session::FlowDraft {
                protocol: crate::session::Protocol::Http11,
                method: "GET".into(),
                host: "api.vicanso.dev".into(),
                path: "/v1/orders".into(),
                url: "https://api.vicanso.dev/v1/orders".into(),
                request_headers: Vec::new(),
            })
        });
        let id_b = controls.hub.with_session(|s| {
            s.open(crate::session::FlowDraft {
                protocol: crate::session::Protocol::Http2,
                method: "POST".into(),
                host: "api.vicanso.dev".into(),
                path: "/v1/payments".into(),
                url: "https://api.vicanso.dev/v1/payments".into(),
                request_headers: Vec::new(),
            })
        });
        controls.hub.touch();
        PIN_CHECK.with(|slot| *slot.borrow_mut() = Some((controls.clone(), id_a)));

        let profiles = make_profiles();
        let shown = make_shown("https://api.vicanso.dev/v1/orders", Some(200), "");
        shown.res_search.set("needle".into());
        shown.pretty.set(true);
        let selected = signal(Some(id_a));
        let compose = make_compose();
        let seq_builder = make_seq_builder();
        let rows = signal(Vec::new());
        let list_filter = signal(String::new());
        let effective_filter = signal(String::new());
        let baseline = signal(None);
        let folded = signal(0_u8);
        let pane_px = Rc::new(Cell::new(560.0_f32));
        let filtered_stats = signal(session::FilteredStats::default());
        let detail_scroll = element_ref();
        let onboarding = OnboardingProps {
            controls: controls.clone(),
            running: signal(false),
            listen: signal("127.0.0.1:8877".into()),
            ca_ui: make_ca_signals(true),
            use_system_proxy: signal(false),
            adb_count: signal(0),
            flow_total: signal(2),
            onboarding_traffic: signal(OnboardingTraffic::default()),
            compose,
            selected,
            profiles,
            install_ca: Rc::new(|| {}),
            toggle_system_proxy: Rc::new(|| {}),
            qr_open: signal(false),
            pending_qr: signal(false),
        };
        let pane = detail_pane(
            shown,
            controls,
            selected,
            signal(None),
            compose,
            seq_builder,
            rows,
            list_filter,
            effective_filter,
            baseline,
            folded,
            pane_px,
            filtered_stats,
            detail_scroll,
            profiles.layout_mode,
            onboarding,
        );

        view()
            .w(px(640.0))
            .h(px(620.0))
            .flex_col()
            .child(
                ui_row()
                    .gap_1()
                    .child(
                        button()
                            .on_press(move |_: &()| {
                                shown.status.set(Some(201));
                                shown.response_body.set("{\"ok\":true,\"rev\":2}".into());
                            })
                            .child(text("SWITCH_A_PRIME")),
                    )
                    .child(
                        button()
                            .on_press(move |_: &()| {
                                selected.set(Some(id_b));
                                shown.method.set("POST".into());
                                shown.status.set(Some(502));
                                shown.url.set("https://api.vicanso.dev/v1/payments".into());
                                shown.res_search.set(String::new());
                                shown.pretty.set(false);
                            })
                            .child(text("SWITCH_B")),
                    )
                    .child(
                        button()
                            .on_press(move |_: &()| {
                                profiles.layout_mode.set(config::LayoutMode::TopBottom);
                            })
                            .child(text("TOGGLE_LAYOUT")),
                    )
                    .child(text(move || {
                        format!(
                            "STATE|sel={}|search={}|pretty={}",
                            selected.get().unwrap_or(0),
                            shown.res_search.get(),
                            shown.pretty.get()
                        )
                    })),
            )
            .child(view().flex_1().min_h(px(0.0)).child(pane))
    }

    let (mut core, mut tree) =
        mount_reduced::<DetailStickyHarness>(Size::new(px(640.0), px(620.0)));
    assert!(tree.has_text("GET"));
    assert!(tree.has_text("200"));
    assert!(tree.has_text_containing("v1/orders"));
    assert_eq!(find_label_ids(&tree, "Star").len(), 1);
    let is_a_pinned = || {
        PIN_CHECK.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|(c, id)| c.hub.with_session(|s| s.get(*id).is_some_and(|f| f.pinned)))
        })
    };
    assert!(!is_a_pinned());

    // Real Star button click mutates hub pin state cleanly.
    assert!(tree.press_label(&mut core, "Star"));
    assert!(is_a_pinned());
    assert!(tree.has_text("STATE|sel=1|search=needle|pretty=true"));

    // A -> A' incremental update preserves dirty search/pretty/selection while refreshing status.
    assert!(tree.press_text(&mut core, "SWITCH_A_PRIME"));
    assert!(tree.has_text("201"));
    assert!(!tree.has_text("200"));
    assert!(tree.has_text("STATE|sel=1|search=needle|pretty=true"));

    // A -> B transition replaces sticky bar tokens cleanly without keeping stale 201 status.
    assert!(tree.press_text(&mut core, "SWITCH_B"));
    assert!(tree.has_text("POST"));
    assert!(tree.has_text("502"));
    assert!(tree.has_text_containing("v1/payments"));
    assert!(!tree.has_text("201"));

    // Split -> TopBottom collapses sticky summary bar to single compact horizontal row.
    assert!(tree.press_text(&mut core, "TOGGLE_LAYOUT"));
    let post_id = find_text_ids(&tree, "POST")[0];
    let status_id = find_text_ids(&tree, "502")[0];
    let post_y = tree.abs_frame(post_id).origin.y.0;
    let status_y = tree.abs_frame(status_id).origin.y.0;
    assert!((post_y - status_y).abs() < 4.0);
    assert!(tree.abs_frame(status_id).size.height.0 <= 24.0);
}

#[test]
fn responsive_facet_sheet_and_splitter_gestures() {
    #[component]
    fn ResponsiveSheetHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let open = signal(false);
        let tab = signal(0_u8);
        let filter = signal(String::new());
        let facets = signal(session::SessionFacets {
            domains: vec![session::FacetEntry {
                label: "api.vicanso.dev".into(),
                token: "host:api.vicanso.dev".into(),
                kind: session::FacetKind::Domain,
                count: 2,
                error_count: 0,
            }],
            apps: vec![session::FacetEntry {
                label: "curl".into(),
                token: "app:curl".into(),
                kind: session::FacetKind::App,
                count: 2,
                error_count: 0,
            }],
        });
        view()
            .size_full()
            .child(
                button()
                    .on_press(move |_: &()| open.set(true))
                    .child(text("OPEN_SHEET")),
            )
            .child(facet_drawer_overlay(
                facets,
                open,
                tab,
                filter,
                move || open.get(),
                || 320.0,
            ))
    }

    // 1. Narrow (< 640px): sheet anchors to Bottom with full width.
    let (mut n_core, mut n_tree) = mount_env::<ResponsiveSheetHarness>(
        Size::new(px(520.0), px(640.0)),
        Some(nsh_core::element::Environment {
            window: Size::new(px(520.0), px(640.0)),
            reduce_motion: true,
            ..Default::default()
        }),
    );
    assert!(n_tree.press_text(&mut n_core, "OPEN_SHEET"));
    let domains_id_n = find_text_ids(&n_tree, "Domains")[0];
    assert!(
        n_tree.abs_frame(domains_id_n).origin.y.0 > 60.0,
        "narrow (< 640px) sheet must place drawer near Bottom, got y={}",
        n_tree.abs_frame(domains_id_n).origin.y.0
    );
    assert!(n_tree.press_text(&mut n_core, "Apps"));
    assert!(n_tree.has_text("curl"));
    assert!(n_tree.press_escape(&mut n_core, false));
    assert!(!n_tree.has_text("curl"));

    // 2. Wide (>= 640px): sheet anchors to Left sidebar edge.
    let (mut w_core, mut w_tree) = mount_env::<ResponsiveSheetHarness>(
        Size::new(px(900.0), px(640.0)),
        Some(nsh_core::element::Environment {
            window: Size::new(px(900.0), px(640.0)),
            reduce_motion: true,
            ..Default::default()
        }),
    );
    assert!(w_tree.press_text(&mut w_core, "OPEN_SHEET"));
    let domains_id_w = find_text_ids(&w_tree, "Domains")[0];
    let df_w = w_tree.abs_frame(domains_id_w);
    assert!(df_w.origin.y.0 < 60.0 && df_w.origin.x.0 < 160.0);
    assert!(w_tree.press_text(&mut w_core, "Apps"));
    assert!(w_tree.has_text("curl"));
    assert!(w_tree.press_escape(&mut w_core, false));
    assert!(!w_tree.has_text("curl"));

    // 3. Splitter double-click spring-reset + sidebar < 120px snap-to-collapse preserving width.
    #[component]
    fn SplitterGestureHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let controls = make_controls("splitter-gestures");
        let list_width = signal(500.0_f32);
        let sidebar_width = signal(218.0_f32);
        let sidebar_collapsed = signal(false);
        let layout_mode = signal(config::LayoutMode::Split);
        let facets = signal(session::SessionFacets::default());
        let filter = signal(String::new());
        view()
            .w(px(1400.0))
            .h(px(700.0))
            .flex_row()
            .child(facet_sidebar(
                facets,
                filter,
                sidebar_width,
                sidebar_collapsed,
            ))
            .child(
                view()
                    .w(move || px(list_width.get()))
                    .h_full()
                    .child(text(move || {
                        format!(
                            "SPL|lw={:.0}|sw={:.0}|col={}",
                            list_width.get(),
                            sidebar_width.get(),
                            sidebar_collapsed.get()
                        )
                    })),
            )
            .child(column_splitter(
                list_width,
                layout_mode,
                sidebar_width,
                sidebar_collapsed,
                controls,
            ))
    }

    let (mut s_core, mut s_tree) =
        mount_desktop::<SplitterGestureHarness>(Size::new(px(1400.0), px(700.0)));
    assert!(s_tree.has_text("SPL|lw=500|sw=218|col=false"));

    let list_handle = find_label_ids(&s_tree, "Resize list and detail width")[0];
    dispatch_touch_drag(&mut s_core, &mut s_tree, list_handle, 0.0, 100.0);
    dispatch_touch_drag(&mut s_core, &mut s_tree, list_handle, 0.0, 180.0);
    assert!(
        s_tree.has_text(&format!(
            "SPL|lw={:.0}|sw=218|col=false",
            config::LIST_WIDTH_DEFAULT
        )),
        "double-click splitter tap within 320ms must reset list_width to default"
    );

    let side_handle = find_label_ids(&s_tree, "Resize sidebar width")[0];
    dispatch_touch_drag(&mut s_core, &mut s_tree, side_handle, -120.0, 300.0);
    assert!(
        s_tree.has_text(&format!(
            "SPL|lw={:.0}|sw=218|col=true",
            config::LIST_WIDTH_DEFAULT
        )),
        "dragging sidebar below 120px must snap-collapse while preserving previous width 218"
    );
}

#[test]
fn optical_typography_zoom_and_chrome_cap() {
    thread_local! {
        static ZOOM_STEP: Cell<u16> = const { Cell::new(100) };
    }

    #[component]
    fn OpticalZoomHarness() -> impl IntoElement {
        provide_context(signal(Some(Lang::En)));
        provide_mono_font(false);
        let prefs = provide_appearance_prefs(config::ThemeMode::Dark, ZOOM_STEP.get(), false);
        view()
            .w(px(400.0))
            .h(px(200.0))
            .child(
                button()
                    .on_press(move |_: &()| prefs.ui_zoom.set(125))
                    .child(text("ZOOM_125")),
            )
            .child(text(move || {
                format!(
                    "SCALE|body={:.2}|chrome={:.2}",
                    scaled_px(14.0).0,
                    scaled_chrome_px(32.0).0
                )
            }))
    }

    ZOOM_STEP.set(100);
    let mut env = desktop_env(Size::new(px(400.0), px(200.0)));
    env.font_scale = 1.0;
    let (mut core, mut tree) =
        mount_env::<OpticalZoomHarness>(Size::new(px(400.0), px(200.0)), Some(env));
    assert!(tree.has_text("SCALE|body=14.00|chrome=32.00"));

    // ui_zoom 125% -> body 17.50 (1.25x), chrome capped at 1.15x (36.8 snapped to 0.5pt -> 37.00).
    assert!(tree.press_text(&mut core, "ZOOM_125"));
    assert!(tree.has_text("SCALE|body=17.50|chrome=37.00"));

    // System font_scale 1.4x + ui_zoom 125% -> product 1.75 clamped to 1.6x (22.4 snapped -> 22.50),
    // chrome stays capped at 1.15x (37.00).
    env.font_scale = 1.4;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(tree.has_text("SCALE|body=22.50|chrome=37.00"));
}

#[test]
fn tooltips_keep_safe_macos_panel_margin_and_never_overlap_trigger() {
    #[component]
    fn TooltipPlacementHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let rows = signal(vec![Arc::new(make_row(1, "api.vicanso.dev", "/v1/ping"))]);
        let props = FlowListSummaryProps {
            rows,
            flow_total: signal(1_usize),
            filter: signal(String::new()),
            selected: signal(Some(1_u64)),
            shown_phase: signal(Phase::Ready),
            compose: make_compose(),
            seq_builder: make_seq_builder(),
        };

        view()
            .w(px(1200.0))
            .h(px(760.0))
            .flex_col()
            .child(view().w_full().h(px(42.0)))
            .child(
                ui_row()
                    .w_full()
                    .h(px(46.0))
                    .px_3()
                    .child(flow_list_summary_button(props)),
            )
            .child(view().flex_1())
            .child(
                ui_row().w_full().h(px(32.0)).px_3().child(
                    view()
                        .flex_shrink_0()
                        .tooltip(label_tip("弱网提示", "Footer tip"))
                        .child(button().child(text("FOOT_BTN"))),
                ),
            )
    }

    let (mut core, mut tree) = mount_env::<TooltipPlacementHarness>(
        Size::new(px(1200.0), px(760.0)),
        Some(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Linux,
            idiom: nsh_core::platform::Idiom::Desktop,
            window: Size::new(px(1200.0), px(760.0)),
            reduce_motion: true,
            ..Default::default()
        }),
    );
    core.set_root_overlay_area(
        nsh_core::ROOT_ID,
        Some(nsh_core::Bounds::new(
            point(px(0.0), px(0.0)),
            Size::new(px(1200.0), px(760.0)),
        )),
    );
    tree.pump(&mut core);

    // 1. Top list-toolbar Summary button tooltip opens below its trigger without entering the
    //    < 20pt macOS PopupPanel shadow+motion clamp zone.
    let summary_text_id = find_text_ids(&tree, "Summary")[0];
    let summary_btn_id = tree.parent[&summary_text_id];
    let summary_wrap_id = tree.parent[&summary_btn_id];
    let btn_frame = tree.abs_frame(summary_wrap_id);

    core.set_input_modality(nsh_core::platform::InputModality::Keyboard);
    core.set_states(summary_btn_id, nsh_core::tailwind::state::FOCUSED);
    tree.pump(&mut core);
    assert!(tree.has_text("View session summary"));

    let tip_text_id = find_text_ids(&tree, "View session summary")[0];
    let tip_surface_id = tree.parent[&tip_text_id];
    let tip_frame = tree.abs_frame(tip_surface_id);
    assert!(
        tip_frame.origin.y.0 >= btn_frame.bottom().0 + 4.0,
        "Summary tooltip must open below trigger (btn bottom={:.1}, tip y={:.1})",
        btn_frame.bottom().0,
        tip_frame.origin.y.0
    );
    assert!(
        tip_frame.origin.y.0 >= 20.0,
        "Top tooltip must clear >= 20pt macOS PopupPanel margin, got y={:.1}",
        tip_frame.origin.y.0
    );

    // 2. Footer trigger near the bottom edge automatically flips its tooltip above the trigger
    //    and preserves >= 20pt bottom clearance.
    let foot_text_id = find_text_ids(&tree, "FOOT_BTN")[0];
    let foot_btn_id = tree.parent[&foot_text_id];
    let foot_wrap_id = tree.parent[&foot_btn_id];
    let foot_btn_frame = tree.abs_frame(foot_wrap_id);

    core.set_input_modality(nsh_core::platform::InputModality::Keyboard);
    core.set_states(foot_btn_id, nsh_core::tailwind::state::FOCUSED);
    tree.pump(&mut core);
    assert!(tree.has_text("Footer tip"));

    let foot_tip_text_id = find_text_ids(&tree, "Footer tip")[0];
    let foot_tip_surface_id = tree.parent[&foot_tip_text_id];
    let foot_tip_frame = tree.abs_frame(foot_tip_surface_id);
    assert!(
        foot_tip_frame.bottom().0 <= foot_btn_frame.origin.y.0 - 4.0,
        "Footer tooltip must flip above trigger (foot y={:.1}, tip bottom={:.1})",
        foot_btn_frame.origin.y.0,
        foot_tip_frame.bottom().0
    );
    assert!(
        760.0 - foot_tip_frame.bottom().0 >= 20.0,
        "Footer tooltip must clear >= 20pt bottom macOS PopupPanel margin, got bottom={:.1}",
        foot_tip_frame.bottom().0
    );
}

#[test]
fn sliding_indicator_preserves_cross_axis_size_for_horizontal_and_nav_tracks() {
    fn find_hidden_descendant(tree: &HeadlessTree, root: NodeId) -> Option<NodeId> {
        let children = tree.children.get(&root)?;
        for &child in children {
            if tree.elements_hidden.get(&child) == Some(&true) {
                return Some(child);
            }
            if let Some(found) = find_hidden_descendant(tree, child) {
                return Some(found);
            }
        }
        None
    }

    #[component]
    fn SlidingIndicatorHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let h_idx = signal(0_u8);
        let (h1, h2) = (element_ref(), element_ref());
        let h_target = move || Some(if h_idx.get() == 0 { h1 } else { h2 });

        let v_idx = signal(0_u8);
        let (v1, v2) = (element_ref(), element_ref());
        let v_target = move || Some(if v_idx.get() == 0 { v1 } else { v2 });

        view()
            .w(px(480.0))
            .h(px(320.0))
            .flex_col()
            .gap_4()
            .child(
                ui_segmented_radio_track(tr_opt("横", "H_TRACK"))
                    .child(ui_sliding_indicator(h_target, SegmentedTone::Accent))
                    .child(ui_tracked_radio(
                        h1,
                        move || h_idx.get() == 0,
                        tr_opt("选项一", "H1"),
                        move || h_idx.set(0),
                        text("System"),
                    ))
                    .child(ui_tracked_radio(
                        h2,
                        move || h_idx.get() == 1,
                        tr_opt("选项二", "H2"),
                        move || h_idx.set(1),
                        text("Dark"),
                    )),
            )
            .child(
                tabs()
                    .orientation(Axis::Vertical)
                    .accessibility_label(tr_opt("竖", "V_NAV"))
                    .w(px(196.0))
                    .p_2p5()
                    .gap_0p5()
                    .flex_col()
                    .child(ui_sliding_indicator(v_target, SegmentedTone::Nav))
                    .child(
                        view().w_full().element_ref(&v1).child(
                            tab()
                                .selected(move || v_idx.get() == 0)
                                .on_press(move |_: &()| v_idx.set(0))
                                .w_full()
                                .h(px(32.0))
                                .child(text("General")),
                        ),
                    )
                    .child(
                        view().w_full().element_ref(&v2).child(
                            tab()
                                .selected(move || v_idx.get() == 1)
                                .on_press(move |_: &()| v_idx.set(1))
                                .w_full()
                                .h(px(32.0))
                                .child(text("Certificate")),
                        ),
                    ),
            )
    }

    let (mut core, mut tree) =
        mount_reduced::<SlidingIndicatorHarness>(Size::new(px(480.0), px(320.0)));
    tree.pump(&mut core);

    let h_track_id = find_label_ids(&tree, "H_TRACK")[0];
    let h_ind_id =
        find_hidden_descendant(&tree, h_track_id).expect("horizontal sliding indicator mounted");
    let h_frame = tree.abs_frame(h_ind_id);
    assert!(
        h_frame.size.height.0 >= 18.0 && h_frame.size.width.0 >= 30.0,
        "Horizontal segmented indicator must span target height & width, got {:?}",
        h_frame.size
    );

    let v_nav_id = find_label_ids(&tree, "V_NAV")[0];
    let v_ind_id =
        find_hidden_descendant(&tree, v_nav_id).expect("vertical nav sliding indicator mounted");
    let v_frame = tree.abs_frame(v_ind_id);
    assert!(
        v_frame.size.width.0 >= 150.0 && v_frame.size.height.0 >= 24.0,
        "Vertical nav indicator must span sidebar width & row height, got {:?}",
        v_frame.size
    );
}
