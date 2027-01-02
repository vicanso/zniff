use super::*;

#[test]
fn toolbar_side_padding_reserves_title_bar_controls_on_all_desktop_sides() {
    assert_eq!(
        super::toolbar_side_padding(0.0, 0.0),
        (super::LIST_INSET, super::TOOLBAR_PAD_END)
    );
    assert_eq!(
        super::toolbar_side_padding(78.0, 0.0),
        (78.0 + super::TITLE_BAR_CONTROLS_GAP, super::TOOLBAR_PAD_END)
    );
    assert_eq!(
        super::toolbar_side_padding(0.0, 104.0),
        (super::LIST_INSET, 104.0 + super::TITLE_BAR_CONTROLS_GAP)
    );
    assert_eq!(
        super::toolbar_side_padding(0.0, 138.0),
        (super::LIST_INSET, 138.0 + super::TITLE_BAR_CONTROLS_GAP)
    );
    assert_eq!(
        super::toolbar_side_padding(36.0, 104.0),
        (
            36.0 + super::TITLE_BAR_CONTROLS_GAP,
            104.0 + super::TITLE_BAR_CONTROLS_GAP
        )
    );
    assert_eq!(
        super::toolbar_side_padding(4.0, 4.0),
        (super::LIST_INSET, super::TOOLBAR_PAD_END)
    );
    assert_eq!(super::toolbar_bar_height(0.0), super::TOOLBAR_H);
    assert_eq!(super::toolbar_bar_height(42.0), 42.0);
    assert_eq!(super::toolbar_bar_height(48.0), 48.0);
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct ToggleTrace {
    running: bool,
    toggles: usize,
}

thread_local! {
    static TOOLBAR_TRACE: std::cell::RefCell<ToggleTrace> =
        std::cell::RefCell::new(ToggleTrace::default());
}

#[component]
fn ToolbarTitleBarHarness() -> impl IntoElement {
    provide_context(signal(Some(crate::i18n::Lang::En)));
    super::provide_mono_font(false);
    let controls = make_test_controls("toolbar-titlebar-test");
    let running = signal(false);
    let ca_ui = super::CaSignals {
        status: signal(crate::ca::CaStatus::NotInstalled),
        active_external: signal(None),
        detected_external: signal(Vec::new()),
    };
    let rows = signal(Vec::<Arc<RowLine>>::new());
    let filter = signal(String::new());
    let mut profiles = super::tests_v05::make_profiles();
    profiles.filter = filter;
    let mode_sig = profiles.layout_mode;
    let noop = || {};
    let bar = super::toolbar(
        signal(StatusMsg::Idle),
        running,
        ca_ui,
        signal(false),
        noop,
        noop,
        noop,
        noop,
        noop,
        noop,
        move || {
            let next = !running.get();
            running.set(next);
            TOOLBAR_TRACE.with(|cell| {
                let mut trace = cell.borrow_mut();
                trace.running = next;
                trace.toggles += 1;
            });
        },
        controls,
        rows,
        signal(0_usize),
        filter,
        signal(true),
        signal(Phase::Empty),
        signal(String::new()),
        profiles,
        super::tests_v05::make_compose(),
        super::tests_v05::make_seq_builder(),
        signal(None::<u64>),
        signal(UpdateState::default()),
    );
    view()
        .w(px(800.0))
        .h(px(500.0))
        .flex_col()
        .child(bar)
        .child(
            button()
                .on_press(move |_: &()| mode_sig.set(crate::config::LayoutMode::TopBottom))
                .child(text("TB")),
        )
}

#[derive(Default)]
struct MountedToolbarTree {
    kinds: HashMap<nsh_core::NodeId, nsh_core::ViewKind>,
    parent: HashMap<nsh_core::NodeId, nsh_core::NodeId>,
    children: HashMap<nsh_core::NodeId, Vec<nsh_core::NodeId>>,
    frames: HashMap<nsh_core::NodeId, Bounds<Points>>,
    window_drag: HashMap<nsh_core::NodeId, Option<bool>>,
    events: HashMap<nsh_core::NodeId, nsh_core::EventMask>,
}

impl MountedToolbarTree {
    fn pump(&mut self, core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>) {
        use nsh_core::MountItem;
        let mut evs = Vec::new();
        for _ in 0..12 {
            let batch = core.commit();
            if let Some(b) = &batch {
                for item in &b.items {
                    match item {
                        MountItem::Create { id, kind } => {
                            self.kinds.insert(*id, *kind);
                        }
                        MountItem::Insert {
                            parent,
                            child,
                            before,
                        } => {
                            self.parent.insert(*child, *parent);
                            let list = self.children.entry(*parent).or_default();
                            list.retain(|c| c != child);
                            match before.and_then(|b| list.iter().position(|c| *c == b)) {
                                Some(pos) => list.insert(pos, *child),
                                None => list.push(*child),
                            }
                        }
                        MountItem::Remove { id } => {
                            self.parent.remove(id);
                        }
                        MountItem::Delete { id } => {
                            self.parent.remove(id);
                            self.children.remove(id);
                            self.events.remove(id);
                        }
                        MountItem::Frame { id, frame } => {
                            self.frames.insert(*id, *frame);
                        }
                        MountItem::ViewProps { id, props } => {
                            self.window_drag.insert(*id, props.window_drag);
                        }
                        MountItem::Events { id, events } => {
                            self.events.insert(*id, *events);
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
            if batch.is_none() && !any {
                break;
            }
        }
    }

    fn live_kids(&self, root: nsh_core::NodeId) -> Vec<nsh_core::NodeId> {
        self.children[&root]
            .iter()
            .copied()
            .filter(|id| self.parent.get(id) == Some(&root))
            .collect()
    }
}

fn assert_toolbar_controls_opt_out_of_drag(
    tree: &MountedToolbarTree,
    toolbar_id: nsh_core::NodeId,
) {
    let mut stack = vec![toolbar_id];
    let mut pressable_in_toolbar = 0usize;
    while let Some(id) = stack.pop() {
        if id != toolbar_id
            && tree
                .events
                .get(&id)
                .is_some_and(|ev| ev.contains(nsh_core::EventKind::Press))
        {
            pressable_in_toolbar += 1;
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
                "interactive toolbar node {id} must opt out of window_drag"
            );
        }
        if let Some(kids) = tree.children.get(&id) {
            stack.extend(kids.iter().copied());
        }
    }
    assert!(pressable_in_toolbar >= 7, "got {pressable_in_toolbar}");
}

fn assert_platform_title_bar_insets(
    core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
    tree: &mut MountedToolbarTree,
    env: &mut nsh_core::element::Environment,
    toolbar_id: nsh_core::NodeId,
    kids: (nsh_core::NodeId, nsh_core::NodeId, nsh_core::NodeId),
) {
    use nsh_core::geometry::Edges;
    let (toggle_id, divider_id, start_btn_id) = kids;

    env.title_bar = Edges {
        top: Points(42.0),
        right: Points(104.0),
        bottom: Points(0.0),
        left: Points(0.0),
    };
    core.set_environment(*env);
    tree.pump(core);
    let linux_right = tree.frames[&toolbar_id].origin.x.0
        + tree.frames[&start_btn_id].origin.x.0
        + tree.frames[&start_btn_id].size.width.0;
    assert!(linux_right <= 800.0 - 104.0 - super::TITLE_BAR_CONTROLS_GAP + 0.5);
    assert!((tree.frames[&toggle_id].origin.x.0 - super::LIST_INSET).abs() < 0.5);

    env.os = nsh_core::platform::Os::Windows;
    env.title_bar.right = Points(138.0);
    core.set_environment(*env);
    tree.pump(core);
    let win_btn = tree.frames[&start_btn_id];
    assert!(
        win_btn.origin.x.0 + win_btn.size.width.0
            <= 800.0 - 138.0 - super::TITLE_BAR_CONTROLS_GAP + 0.5
    );

    env.os = nsh_core::platform::Os::MacOs;
    env.title_bar = Edges {
        top: Points(48.0),
        right: Points(0.0),
        bottom: Points(0.0),
        left: Points(78.0),
    };
    core.set_environment(*env);
    tree.pump(core);
    assert!((tree.frames[&toolbar_id].size.height.0 - 48.0).abs() < 0.5);
    assert!(tree.frames[&toggle_id].origin.x.0 >= 78.0 + super::TITLE_BAR_CONTROLS_GAP - 0.5);
    assert!(tree.frames[&divider_id].origin.x.0 > tree.frames[&toggle_id].origin.x.0);
    let mac_btn = tree.frames[&start_btn_id];
    assert!(
        (mac_btn.origin.x.0 + mac_btn.size.width.0 - (800.0 - super::TOOLBAR_PAD_END)).abs() < 0.5
    );
}

#[test]
fn toolbar_start_stop_clears_right_and_left_title_bar_controls() {
    use nsh_core::element::Environment;
    use nsh_core::{EventKind, EventPayload, PressEvent, ViewKind};

    TOOLBAR_TRACE.with(|cell| *cell.borrow_mut() = ToggleTrace::default());
    let mut core =
        super::tests_v05::init_core::<ToolbarTitleBarHarness>(Size::new(px(800.0), px(500.0)));
    let mut tree = MountedToolbarTree::default();
    let mut env = Environment {
        os: nsh_core::platform::Os::Linux,
        idiom: nsh_core::platform::Idiom::Desktop,
        window: Size::new(px(800.0), px(500.0)),
        ..Default::default()
    };
    core.set_environment(env);
    tree.pump(&mut core);

    let toolbar_shell_id = tree.children[&2][0];
    assert_eq!(tree.kinds.get(&toolbar_shell_id), Some(&ViewKind::View));
    assert_eq!(tree.window_drag.get(&toolbar_shell_id), Some(&Some(true)));
    let toolbar_id = tree.children[&toolbar_shell_id][0];
    assert_eq!(tree.window_drag.get(&toolbar_id), Some(&Some(true)));

    let toolbar_kids = tree.live_kids(toolbar_id);
    let initial_kid_count = toolbar_kids.len();
    let (toggle_id, divider_id, start_btn_id) = (
        toolbar_kids[0],
        toolbar_kids[1],
        *toolbar_kids.last().unwrap(),
    );
    assert_eq!(tree.window_drag.get(&toggle_id), Some(&Some(false)));
    assert_eq!(tree.window_drag.get(&start_btn_id), Some(&Some(false)));
    assert_toolbar_controls_opt_out_of_drag(&tree, toolbar_id);

    assert!((tree.frames[&toggle_id].origin.x.0 - super::LIST_INSET).abs() < 0.5);
    assert!(tree.frames[&divider_id].origin.x.0 > tree.frames[&toggle_id].origin.x.0);
    let default_btn = tree.frames[&start_btn_id];
    assert!(
        (default_btn.origin.x.0 + default_btn.size.width.0 - (800.0 - super::TOOLBAR_PAD_END))
            .abs()
            < 0.5
    );

    assert_platform_title_bar_insets(
        &mut core,
        &mut tree,
        &mut env,
        toolbar_id,
        (toggle_id, divider_id, start_btn_id),
    );

    let start_press_id = tree
        .children
        .get(&start_btn_id)
        .and_then(|kids| kids.first().copied())
        .filter(|id| {
            tree.events
                .get(id)
                .is_some_and(|ev| ev.contains(EventKind::Press))
        })
        .unwrap_or(start_btn_id);
    for (want_running, want_toggles) in [(true, 1), (false, 2)] {
        assert!(core.component_event(
            start_press_id,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        ));
        tree.pump(&mut core);
        TOOLBAR_TRACE.with(|cell| {
            let trace = cell.borrow();
            assert_eq!((trace.running, trace.toggles), (want_running, want_toggles));
        });
    }

    let tb_btn_id = tree.children[&2][1];
    assert!(core.component_event(
        tb_btn_id,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default())
    ));
    tree.pump(&mut core);
    let tb_kids = tree.live_kids(toolbar_id);
    assert_eq!(tb_kids.len(), initial_kid_count - 2);
    assert!(!tb_kids.contains(&toggle_id) && !tb_kids.contains(&divider_id));
    assert!(tree.frames[&tb_kids[0]].size.width.0 > 10.0);
    assert!(tree.frames[&tb_kids[0]].origin.x.0 >= 78.0 - 0.5);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn update_pill_tooltip_shows_release_notes_and_truncates_cleanly() {
    let with_notes = UpdateState {
        phase: UpdatePhase::Idle,
        nudge: Some("v0.2.0".into()),
        ignored: None,
        notes: Some("- Fix download\n- Auto restart".into()),
        published_at: None,
        last_check: None,
    };
    let zh = super::format_update_tooltip(&with_notes, Lang::Zh);
    assert!(zh.contains("v0.2.0"));
    assert!(zh.contains("- Fix download\n- Auto restart"));

    let no_notes = UpdateState {
        phase: UpdatePhase::Idle,
        nudge: Some("v0.2.0".into()),
        ignored: None,
        notes: None,
        published_at: None,
        last_check: None,
    };
    assert_eq!(
        super::format_update_tooltip(&no_notes, Lang::En),
        "New version v0.2.0 · Click to update and restart"
    );

    let many_lines = (1..=25)
        .map(|i| format!("- item {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let full = super::format_update_tooltip(
        &UpdateState {
            notes: Some(many_lines),
            ..with_notes
        },
        Lang::En,
    );
    assert!(full.contains("- item 1"));
    assert!(full.contains("- item 25"));
}

#[test]
fn about_modal_copyright_and_system_info_include_expected_fields() {
    assert_eq!(
        super::copyright_notice("2026"),
        "© 2026 Tree xie. All rights reserved."
    );
    assert_eq!(
        super::copyright_notice("2027"),
        "© 2026 - 2027 Tree xie. All rights reserved."
    );
    assert!(!env!("ZNIFF_GIT_SHA").is_empty());
    assert_eq!(env!("ZNIFF_BUILD_YEAR").len(), 4);
    assert!(super::about_logo_uri().starts_with("data:image/png;base64,"));
    assert_eq!(
        super::parse_macos_gpu_info("Graphics/Displays:\n  Chipset Model: Apple M3 Max\n")
            .as_deref(),
        Some("Apple M3 Max")
    );
    assert_eq!(super::parse_macos_gpu_info("  Chipset Model:   \n"), None);
    assert_eq!(
        super::parse_windows_gpu_info("Name\r\nNVIDIA GeForce RTX 4070\r\n\r\n").as_deref(),
        Some("NVIDIA GeForce RTX 4070")
    );
    assert_eq!(super::parse_windows_gpu_info("Name\r\n  \r\n"), None);
    assert_eq!(
        super::parse_linux_gpu_info(
            "00:02.0 VGA compatible controller: Intel Corporation UHD Graphics 770\n"
        )
        .as_deref(),
        Some("Intel Corporation UHD Graphics 770")
    );
    assert_eq!(super::parse_linux_gpu_info("   \n"), None);
}

#[test]
fn toolbar_status_summary_avoids_false_paused_label_and_counts_multi_rules() {
    let (rules_label, has_condition, dimmed) = super::toolbar_status_summary(
        "",
        "",
        false,
        "",
        "delay shop.io 120\nheader api.shop.io req set X-Demo 1",
        "",
        true,
        crate::i18n::Lang::Zh,
    );
    assert!(has_condition);
    assert!(!dimmed);
    assert!(
        !rules_label.contains("已暂停"),
        "unexpected paused label: {rules_label}"
    );
    assert!(
        rules_label.contains("规则×2:"),
        "expected multi-rule summary: {rules_label}"
    );

    let (secondary_label, sec_cond, sec_dimmed) = super::toolbar_status_summary(
        "",
        "app:curl",
        false,
        "",
        "delay shop.io 120\nheader api.shop.io req set X-Demo 1",
        "",
        true,
        crate::i18n::Lang::Zh,
    );
    assert!(sec_cond);
    assert!(!sec_dimmed);
    assert_eq!(secondary_label, "app:curl");

    let (paused_label, paused_cond, paused_dimmed) = super::toolbar_status_summary(
        "host:shop.io",
        "app:curl",
        false,
        "",
        "",
        "",
        true,
        crate::i18n::Lang::Zh,
    );
    assert!(paused_cond);
    assert!(!paused_dimmed);
    assert!(paused_label.contains("主过滤已暂停"), "{paused_label}");
}

thread_local! {
    static ACCESS_STRICT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ACCESS_LOCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ACCESS_HOSTS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static ACCESS_DENIED: std::cell::RefCell<crate::allow_hosts::AllowDeniedSummary> = const {
        std::cell::RefCell::new(crate::allow_hosts::AllowDeniedSummary {
            total: 0,
            hosts: Vec::new(),
        })
    };
}

#[component]
fn AccessPopoverHarness() -> impl IntoElement {
    provide_context(signal(Some(crate::i18n::Lang::En)));
    super::provide_mono_font(false);
    let controls = make_test_controls("access-popover-test");
    let open = signal(false);
    let props = super::AccessControlProps {
        open,
        proxy_auth: signal(String::new()),
        allow_hosts: signal(ACCESS_HOSTS.with(|c| c.borrow().clone())),
        allow_hosts_strict: signal(ACCESS_STRICT.with(std::cell::Cell::get)),
        allow_hosts_locked: signal(ACCESS_LOCKED.with(std::cell::Cell::get)),
        allow_denied: signal(ACCESS_DENIED.with(|c| c.borrow().clone())),
        controls: controls.clone(),
    };
    let on_change: std::rc::Rc<dyn Fn(&str)> = std::rc::Rc::new(|_| {});
    view()
        .w(px(380.0))
        .h(px(480.0))
        .p_2()
        .gap_2()
        .child(super::access_trigger_pill(open, &props))
        .child(super::allow_hosts_section(
            props.allow_hosts,
            props.allow_hosts_strict,
            props.allow_hosts_locked,
            on_change,
        ))
        .child(super::allow_denied_summary_section(
            props.allow_denied,
            props.allow_hosts,
            props.allow_hosts_locked,
            controls,
        ))
}

fn mount_access_state(
    strict: bool,
    locked: bool,
    hosts: &str,
    denied: crate::allow_hosts::AllowDeniedSummary,
) -> HeadlessMountTree {
    ACCESS_STRICT.with(|c| c.set(strict));
    ACCESS_LOCKED.with(|c| c.set(locked));
    ACCESS_HOSTS.with(|c| *c.borrow_mut() = hosts.to_string());
    ACCESS_DENIED.with(|c| *c.borrow_mut() = denied);
    mount_headless_component::<AccessPopoverHarness>(Size::new(px(380.0), px(480.0))).1
}

fn assert_access_denied_list_trees(denied: crate::allow_hosts::AllowDeniedSummary) {
    let tree_denied_unlocked =
        mount_access_state(true, false, "allowed.vicanso.dev", denied.clone());
    assert!(
        tree_denied_unlocked
            .texts
            .values()
            .any(|s| s == "Access · 3 denied")
    );
    assert!(
        tree_denied_unlocked
            .texts
            .values()
            .any(|s| s == "3 requests denied")
    );
    assert!(
        tree_denied_unlocked
            .texts
            .values()
            .any(|s| s == "blocked.vicanso.dev")
    );
    assert!(tree_denied_unlocked.texts.values().any(|s| s == "×2"));
    assert!(tree_denied_unlocked.texts.values().any(|s| s == "+ Allow"));

    let tree_denied_locked = mount_access_state(true, true, "allowed.vicanso.dev", denied);
    assert!(
        tree_denied_locked
            .texts
            .values()
            .any(|s| s == "Access · 3 denied")
    );
    assert!(
        tree_denied_locked
            .texts
            .values()
            .any(|s| s == "blocked.vicanso.dev")
    );
    assert!(!tree_denied_locked.texts.values().any(|s| s == "+ Allow"));
}

#[tokio::test]
async fn access_control_popover_reflects_strict_deny_all_and_locked_state() {
    use nsh_core::ViewKind;

    assert_eq!(
        super::access_summary_state("", "", false),
        (false, false, false)
    );
    assert_eq!(
        super::access_summary_state("", "", true),
        (false, true, true)
    );
    assert_eq!(
        super::access_summary_state("u:p", "*.vicanso.dev", true),
        (true, false, true)
    );
    assert_eq!(
        super::access_summary_state("", "*", true),
        (false, false, false)
    );

    let empty = crate::allow_hosts::AllowDeniedSummary::default();
    let tree_default = mount_access_state(false, false, "", empty.clone());
    assert!(tree_default.texts.values().any(|s| s == "Access"));
    assert!(!tree_default.texts.values().any(|s| s == "Access · Denied"));
    assert!(
        !tree_default
            .texts
            .values()
            .any(|s| s.contains("Strictly denying all proxied domains"))
    );
    assert!(tree_default.kinds.values().any(|k| *k == ViewKind::Input));

    let tree_strict_deny = mount_access_state(true, false, "", empty.clone());
    assert!(
        tree_strict_deny
            .texts
            .values()
            .any(|s| s == "Access · Denied")
    );
    assert!(
        tree_strict_deny
            .texts
            .values()
            .any(|s| s.contains("Strictly denying all proxied domains (403)"))
    );
    assert!(
        tree_strict_deny
            .kinds
            .values()
            .any(|k| *k == ViewKind::Input)
    );

    let tree_locked_deny = mount_access_state(true, true, "", empty.clone());
    assert!(
        tree_locked_deny
            .texts
            .values()
            .any(|s| s == "Access · Denied")
    );
    assert!(
        tree_locked_deny
            .texts
            .values()
            .any(|s| s == "(empty · all denied)")
    );
    assert!(
        !tree_locked_deny
            .kinds
            .values()
            .any(|k| *k == ViewKind::Input)
    );

    let tree_locked_hosts = mount_access_state(true, true, "*.vicanso.dev", empty);
    assert!(tree_locked_hosts.texts.values().any(|s| s == "Access"));
    assert!(
        !tree_locked_hosts
            .texts
            .values()
            .any(|s| s == "Access · Denied")
    );
    assert!(
        tree_locked_hosts
            .texts
            .values()
            .any(|s| s == "*.vicanso.dev")
    );
    assert!(
        !tree_locked_hosts
            .kinds
            .values()
            .any(|k| *k == ViewKind::Input)
    );

    let denied = crate::allow_hosts::AllowDeniedSummary {
        total: 3,
        hosts: vec![
            ("blocked.vicanso.dev".into(), 2),
            ("other.vicanso.dev".into(), 1),
        ],
    };
    assert_access_denied_list_trees(denied);
}

#[test]
fn toolbar_pill_tooltips_show_full_untruncated_content() {
    let long_filter = "host:www.baidu.com|baidu.com|api.example.org path:/v1/search status:200";

    // Filter pill: CN & EN, active & paused, with and without secondary filter
    assert_eq!(
        super::format_filter_pill_tooltip(long_filter, long_filter, true, Lang::Zh),
        format!("{long_filter}\n点击暂停主过滤")
    );
    assert_eq!(
        super::format_filter_pill_tooltip(long_filter, long_filter, true, Lang::En),
        format!("{long_filter}\nClick to pause primary filter")
    );
    assert_eq!(
        super::format_filter_pill_tooltip(long_filter, "", false, Lang::Zh),
        format!("{long_filter}\n主过滤已暂停 · 点击启用")
    );
    assert_eq!(
        super::format_filter_pill_tooltip(long_filter, "", false, Lang::En),
        format!("{long_filter}\nPrimary filter paused · Click to enable")
    );

    let combined = format!("{long_filter} app:curl");
    let zh_with_secondary =
        super::format_filter_pill_tooltip(long_filter, &combined, true, Lang::Zh);
    assert!(zh_with_secondary.contains(long_filter));
    assert!(zh_with_secondary.contains("二次过滤: app:curl"));
    assert!(zh_with_secondary.ends_with("点击暂停主过滤"));

    let en_paused_with_secondary =
        super::format_filter_pill_tooltip(long_filter, "app:curl", false, Lang::En);
    assert!(en_paused_with_secondary.contains(long_filter));
    assert!(en_paused_with_secondary.contains("Secondary filter: app:curl"));
    assert!(en_paused_with_secondary.ends_with("Primary filter paused · Click to enable"));

    // Preset pill: full preset name preserved on hover, plus dirty indicator copy
    let long_preset = "production-baidu-search-checkout-debug-profile";
    assert!(
        super::format_preset_pill_tooltip(Some(long_preset), false, Lang::Zh)
            .starts_with(&format!("当前预设: {long_preset}\n"))
    );
    assert!(
        super::format_preset_pill_tooltip(Some(long_preset), false, Lang::En)
            .starts_with(&format!("Active preset: {long_preset}\n"))
    );
    assert!(
        super::format_preset_pill_tooltip(Some(long_preset), true, Lang::Zh)
            .contains("有未保存修改")
    );
    assert!(
        super::format_preset_pill_tooltip(Some(long_preset), true, Lang::En)
            .contains("(unsaved changes)")
    );
    assert_eq!(
        super::format_preset_pill_tooltip(None, false, Lang::En),
        "Switch or save presets (filter + rules)"
    );

    // Rules pill: full rules & groups summary preserved on hover
    assert!(
        super::format_rules_pill_tooltip(12, 3, true, true, Lang::Zh)
            .starts_with("已启用 12 条规则 · 3 个分组\n")
    );
    assert!(
        super::format_rules_pill_tooltip(12, 3, false, true, Lang::En)
            .starts_with("Rules paused (12 rules · 3 groups)\n")
    );
}
