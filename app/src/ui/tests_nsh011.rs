//! Headless dirty-state A -> B regression tests for NSH 0.11 native component migrations.

use super::tests_v05::*;
use super::*;

use nsh_core::keymap::Modifiers;
use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, KeyEvent, NodeId};

use std::cell::Cell;
use std::collections::BTreeMap;

thread_local! {
    static NSH011_LANG: Cell<Lang> = const { Cell::new(Lang::En) };
}

fn find_role_label(tree: &HeadlessTree, role: AccessibilityRole, label: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| {
            tree.roles.get(id) == Some(&role)
                && tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label)
        })
        .unwrap_or_else(|| panic!("missing {role:?} node labeled `{label}`"))
}

fn focus_and_pump(tree: &mut HeadlessTree, core: &mut Core<ApproxTextEngine>, id: NodeId) {
    core.component_event(id, EventKind::Focus, &EventPayload::None);
    tree.pump(core);
}

fn blur_and_pump(tree: &mut HeadlessTree, core: &mut Core<ApproxTextEngine>, id: NodeId) {
    core.component_event(id, EventKind::Blur, &EventPayload::None);
    tree.pump(core);
}

fn send_key(
    tree: &mut HeadlessTree,
    core: &mut Core<ApproxTextEngine>,
    id: NodeId,
    key: &str,
    code: &str,
    modifiers: Modifiers,
) {
    let mut ev = KeyEvent::default();
    ev.key = key.to_owned().into();
    ev.code = code.to_owned().into();
    ev.modifiers = modifiers;
    core.component_event(id, EventKind::KeyDown, &EventPayload::Key(ev));
    tree.pump(core);
}

#[test]
fn shortcuts_modal_recording_conflict_modifier_guard_persistence_and_reset_zh_en() {
    #[component]
    fn ShortcutsHarness() -> impl IntoElement {
        let lang = NSH011_LANG.get();
        provide_base_contexts(lang);
        let controls = make_controls("nsh011-shortcuts");
        let profiles = make_profiles();
        profiles.shortcuts_open.set(true);
        provide_context(profiles);
        provide_context(controls);
        view()
            .w(px(960.0))
            .h(px(640.0))
            .child(text(move || {
                format!(
                    "OPEN={};FOCUS={:?};CLEAR={:?}",
                    profiles.shortcuts_open.get(),
                    profiles
                        .shortcuts
                        .effective_spec(ShortcutAction::FocusFilter),
                    profiles
                        .shortcuts
                        .effective_spec(ShortcutAction::ClearSession),
                )
            }))
            .child(shortcuts_modal(profiles.shortcuts_open))
    }

    let cmd = Modifiers {
        cmd: true,
        ..Default::default()
    };
    let cmd_shift = Modifiers {
        cmd: true,
        shift: true,
        ..Default::default()
    };

    for lang in [Lang::Zh, Lang::En] {
        NSH011_LANG.set(lang);
        reset_test_config();
        let (mut core, mut tree) =
            mount_desktop::<ShortcutsHarness>(Size::new(px(960.0), px(640.0)));
        let filter_id = find_role_label(
            &tree,
            AccessibilityRole::Button,
            t(lang, "聚焦列表过滤输入框", "Focus list filter input"),
        );

        // 1. Escape while recording cancels focus cleanly without closing modal.
        focus_and_pump(&mut tree, &mut core, filter_id);
        tree.blur_commands.clear();
        send_key(
            &mut tree,
            &mut core,
            filter_id,
            "Escape",
            "Escape",
            Modifiers::default(),
        );
        assert!(tree.blur_commands.contains(&filter_id));
        blur_and_pump(&mut tree, &mut core, filter_id);
        assert!(tree.has_text("OPEN=true;FOCUS=Some(\"mod+f\");CLEAR=Some(\"mod+k\")"));

        // 2. Conflicting Cmd+K & bare "f" show validation notices and preserve "mod+f".
        focus_and_pump(&mut tree, &mut core, filter_id);
        send_key(&mut tree, &mut core, filter_id, "k", "KeyK", cmd);
        assert!(tree.has_text_containing(t(lang, "清空会话流量", "Clear session flows")));
        assert!(tree.has_text_containing("FOCUS=Some(\"mod+f\")"));
        send_key(
            &mut tree,
            &mut core,
            filter_id,
            "f",
            "KeyF",
            Modifiers::default(),
        );
        assert!(tree.has_text_containing("F1–F24"));
        assert!(tree.has_text_containing("FOCUS=Some(\"mod+f\")"));

        // 3. Valid Cmd+Shift+F clears notice and persists to config.
        send_key(&mut tree, &mut core, filter_id, "F", "KeyF", cmd_shift);
        assert!(!tree.has_text_containing("F1–F24"));
        assert!(tree.has_text_containing("FOCUS=Some(\"mod+shift+f\")"));
        assert_eq!(
            saved_config()
                .shortcuts
                .get("focus_filter")
                .map(String::as_str),
            Some("mod+shift+f")
        );

        // 4. Backspace on ClearSession unbinds it without clobbering FocusFilter.
        let clear_id = find_role_label(
            &tree,
            AccessibilityRole::Button,
            t(
                lang,
                "清空会话流量（5 秒内可撤销）",
                "Clear session flows (5s undo)",
            ),
        );
        focus_and_pump(&mut tree, &mut core, clear_id);
        send_key(
            &mut tree,
            &mut core,
            clear_id,
            "Backspace",
            "Backspace",
            Modifiers::default(),
        );
        assert!(tree.has_text("OPEN=true;FOCUS=Some(\"mod+shift+f\");CLEAR=None"));
        assert!(tree.has_text(t(lang, "未绑定", "Unbound")));
        blur_and_pump(&mut tree, &mut core, clear_id);

        // 5. Reset Defaults clears saved overrides and Escape closes modal.
        assert!(tree.press_label(&mut core, t(lang, "恢复默认快捷键", "Reset all shortcuts")));
        assert!(tree.has_text("OPEN=true;FOCUS=Some(\"mod+f\");CLEAR=Some(\"mod+k\")"));
        assert!(saved_config().shortcuts.is_empty());
        assert!(tree.press_escape(&mut core, false));
        assert!(tree.has_text_containing("OPEN=false"));
    }
}

#[test]
fn port_field_number_input_spinbutton_validation_and_empty_blur_restore_zh_en() {
    thread_local! {
        static CONTROLS_OUT: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
    }

    #[component]
    fn PortHarness() -> impl IntoElement {
        let lang = NSH011_LANG.get();
        provide_base_contexts(lang);
        let controls = make_controls("nsh011-port");
        let port_text = signal("8877".to_string());
        CONTROLS_OUT.with(|c| *c.borrow_mut() = Some(controls.clone()));
        view()
            .w(px(360.0))
            .h(px(64.0))
            .child(text(move || format!("PORT_TEXT={}", port_text.get())))
            .child(port_field(port_text, controls))
    }

    for lang in [Lang::Zh, Lang::En] {
        NSH011_LANG.set(lang);
        let (mut core, mut tree) = mount_desktop::<PortHarness>(Size::new(px(360.0), px(64.0)));
        let controls = CONTROLS_OUT.with(|c| c.borrow().clone().unwrap());
        let spin_id = find_role_label(
            &tree,
            AccessibilityRole::Spinbutton,
            t(lang, "监听端口", "Listen port"),
        );

        tree.set_input_text(&mut core, spin_id, EventKind::ChangeText, "9099", 1);
        assert_eq!(lock_port(&controls.listen_port), 9099);
        assert!(tree.has_text("PORT_TEXT=9099"));

        tree.set_input_text(&mut core, spin_id, EventKind::ChangeText, "70000", 2);
        assert_eq!(lock_port(&controls.listen_port), 9099);

        tree.set_input_text(&mut core, spin_id, EventKind::ChangeText, "", 3);
        focus_and_pump(&mut tree, &mut core, spin_id);
        blur_and_pump(&mut tree, &mut core, spin_id);
        assert!(tree.has_text("PORT_TEXT=9099"));
        assert_eq!(lock_port(&controls.listen_port), 9099);
    }
}

#[test]
fn compose_method_picker_select_dirty_custom_verb_and_escape_zh_en() {
    #[component]
    fn ComposeMethodHarness() -> impl IntoElement {
        let lang = NSH011_LANG.get();
        provide_base_contexts(lang);
        let controls = make_controls("nsh011-compose");
        let compose = make_compose();
        compose.composing.set(true);
        compose.method.set("PROPFIND".into());
        compose.url.set("https://api.vicanso.dev/dav".into());
        view()
            .w(px(760.0))
            .h(px(480.0))
            .child(text(move || {
                format!("METHOD={};URL={}", compose.method.get(), compose.url.get())
            }))
            .child(
                view()
                    .label("SET_PURGE")
                    .on_press(move || compose.method.set("PURGE".into())),
            )
            .child(compose_box(compose, controls, signal(None), signal(None)))
    }

    for lang in [Lang::Zh, Lang::En] {
        NSH011_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<ComposeMethodHarness>(Size::new(px(760.0), px(480.0)));

        assert!(tree.has_text("METHOD=PROPFIND;URL=https://api.vicanso.dev/dav"));
        assert!(tree.press_label(&mut core, t(lang, "选择 HTTP 方法", "Pick HTTP method")));
        assert!(tree.press_text(&mut core, "PATCH"));
        assert!(tree.has_text("METHOD=PATCH;URL=https://api.vicanso.dev/dav"));

        assert!(tree.press_label(&mut core, "SET_PURGE"));
        assert!(tree.press_label(&mut core, t(lang, "选择 HTTP 方法", "Pick HTTP method")));
        assert!(tree.press_escape(&mut core, false));
        assert!(tree.has_text("METHOD=PURGE;URL=https://api.vicanso.dev/dav"));
    }
}

#[test]
fn body_window_pagination_and_detail_kv_table_semantics_zh_en() {
    #[component]
    fn BodyAndTableHarness() -> impl IntoElement {
        let lang = NSH011_LANG.get();
        provide_base_contexts(lang);
        let controls = make_controls("nsh011-body-table");
        let id = seed_http_flow(
            &controls,
            "api.vicanso.dev",
            "/large",
            200,
            "v".repeat(600 * 1024).as_bytes(),
        );
        let shown = make_shown("https://api.vicanso.dev/large", Some(200), "");
        let selected = signal(Some(id));
        let baseline = signal(None);
        publish_detail_for_controls(&shown, &controls, Some(id), lang, None);
        let lines = signal(vec![HeaderLine {
            key: 1,
            name: "x-zniff-host".into(),
            value: "api.vicanso.dev".into(),
            hint: None,
        }]);
        view()
            .w(px(720.0))
            .h(px(420.0))
            .flex_col()
            .child(text(move || {
                format!("RESP_OFFSET={}", shown.response_offset.get())
            }))
            .child(body_window_nav(true, shown, controls, selected, baseline))
            .child(detail_kv_rows(move || lines.get(), shown.pane_width, true))
    }

    for lang in [Lang::Zh, Lang::En] {
        NSH011_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<BodyAndTableHarness>(Size::new(px(720.0), px(420.0)));

        for role in [
            AccessibilityRole::Navigation,
            AccessibilityRole::Table,
            AccessibilityRole::RowGroup,
            AccessibilityRole::Row,
            AccessibilityRole::Cell,
        ] {
            assert!(tree.roles.values().any(|r| *r == role), "missing {role:?}");
        }
        assert!(tree.has_text("RESP_OFFSET=0"));
        assert!(tree.has_text("1 / 3"));
        assert!(tree.has_text("x-zniff-host"));
        assert!(tree.has_text("api.vicanso.dev"));

        tree.press_label(&mut core, t(lang, "往前", "Previous"));
        assert!(tree.has_text("RESP_OFFSET=0"));
        assert!(tree.has_text("1 / 3"));

        assert!(tree.press_label(&mut core, t(lang, "往后", "Next")));
        assert!(tree.has_text(&format!("RESP_OFFSET={BODY_DISPLAY_CAP}")));
        assert!(tree.has_text("2 / 3"));
        assert!(tree.press_label(&mut core, t(lang, "往前", "Previous")));
        assert!(tree.has_text("RESP_OFFSET=0"));
        assert!(tree.has_text("1 / 3"));
    }
}

#[test]
fn custom_layout_resizable_handles_and_sidebar_collapse_zh_en() {
    use crate::layout_spec::{FooterDock, LayoutNode, LayoutSize, LayoutSpec, ViewModule};

    #[component]
    fn CustomLayoutHarness() -> impl IntoElement {
        let lang = NSH011_LANG.get();
        provide_base_contexts(lang);
        let controls = make_controls("nsh011-layout");
        let profiles = make_profiles();
        let spec = signal(LayoutSpec {
            name: "custom_qa".into(),
            footer: FooterDock::Bottom,
            root: LayoutNode::row(vec![
                LayoutNode::pane(ViewModule::Sidebar, LayoutSize::Px(220.0)),
                LayoutNode::pane(ViewModule::FlowList, LayoutSize::Fr(1.0)),
                LayoutNode::pane(ViewModule::Detail, LayoutSize::Percent(48.0)),
            ]),
        });
        let stub = |lbl: &'static str| -> Rc<dyn Fn() -> AnyElement> {
            Rc::new(move || view().child(text(lbl)).into_element())
        };
        let host = WorkspaceLayoutHost {
            workspace_ref: element_ref(),
            profiles,
            list_width: profiles.list_width,
            controls,
            pane_overrides: signal(BTreeMap::new()),
            on_save_pane_size: Rc::new(|_, _| {}),
            modules: WorkspaceModules {
                sidebar: stub("SIDEBAR_STUB"),
                flow_list: stub("FLOW_LIST_STUB"),
                detail: stub("DETAIL_STUB"),
                summary: stub("SUMMARY_STUB"),
            },
        };
        view()
            .w(px(1200.0))
            .h(px(760.0))
            .child(
                view()
                    .label("COLLAPSE_SIDEBAR")
                    .on_press(move || profiles.sidebar_collapsed.set(true)),
            )
            .child(render_workspace_layout(spec, host))
    }

    for lang in [Lang::Zh, Lang::En] {
        NSH011_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<CustomLayoutHarness>(Size::new(px(1200.0), px(760.0)));
        let handle_lbl = t(lang, "调整分栏宽度", "Resize pane width");
        let count_handles = |t: &HeadlessTree| {
            t.live_node_ids()
                .into_iter()
                .filter(|id| {
                    t.roles.get(id) == Some(&AccessibilityRole::Adjustable)
                        && t.labels.get(id).and_then(|l| l.as_deref()) == Some(handle_lbl)
                })
                .count()
        };

        assert!(tree.has_text("SIDEBAR_STUB"));
        assert!(tree.has_text("FLOW_LIST_STUB"));
        assert!(tree.has_text("DETAIL_STUB"));
        assert_eq!(count_handles(&tree), 2);

        assert!(tree.press_label(&mut core, "COLLAPSE_SIDEBAR"));
        assert_eq!(count_handles(&tree), 1);
        assert!(tree.has_text("FLOW_LIST_STUB"));
        assert!(tree.has_text("DETAIL_STUB"));
    }
}
