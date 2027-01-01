use super::*;
use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, NodeId, ROOT_ID, ViewKind};
use std::cell::Cell;
thread_local! {
    static REV_CAPTURED: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
}

#[component]
fn ReverseSettingsHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("reverse-settings-ui");
    let profiles = make_profiles();
    let reverse_ui = init_reverse_ui_state();
    provide_context(reverse_ui);
    REV_CAPTURED.with(|slot| *slot.borrow_mut() = Some(controls.clone()));
    let props = SettingsWindowProps {
        profiles,
        controls,
        ca_ui: make_ca_signals(false),
        running: signal(false),
        listen: signal(String::new()),
        proxy_on: signal(false),
        port_text: signal("8877".into()),
        listen_all: signal(false),
        pretty: signal(true),
        seq_builder: make_seq_builder(),
        rows: signal(Vec::new()),
        compose: make_compose(),
        selected: signal(None),
        shown_phase: signal(Phase::Empty),
        update_state: signal(UpdateState::default()),
        install_ca: Rc::new(|| {}),
        remove_ca: Rc::new(|| {}),
        toggle_proxy: Rc::new(|| {}),
    };
    view()
        .w(px(780.0))
        .h(px(680.0))
        .child(settings_shell(props, false))
}

fn find_input_by_placeholder(tree: &HeadlessTree, needle: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| {
            tree.placeholders
                .get(id)
                .is_some_and(|p| p.contains(needle))
        })
        .unwrap_or_else(|| panic!("missing input with placeholder `{needle}`"))
}

fn reserve_ephemeral_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn assert_forwarding_timeouts_section(
    core: &mut Core<ApproxTextEngine>,
    tree: &mut HeadlessTree,
    controls: &Controls,
    lang: Lang,
) {
    let (net_zh, net_en) = SettingsTab::Network.label();
    assert!(tree.press_text(core, t(lang, net_zh, net_en)));
    assert!(tree.has_text(t(lang, "反向代理", "Reverse Proxy")));
    assert!(tree.has_text(t(lang, "转发超时", "Forwarding Timeouts")));

    let find_exact_placeholder = |exact: &str| -> NodeId {
        tree.live_node_ids()
            .into_iter()
            .find(|id| tree.placeholders.get(id).is_some_and(|p| p == exact))
            .unwrap_or_else(|| panic!("missing input with exact placeholder `{exact}`"))
    };
    let connect_input = find_exact_placeholder("20");
    let resp_input = find_exact_placeholder("0");
    tree.set_input_text(core, connect_input, EventKind::ChangeText, "0", 10);
    assert!(tree.has_text_containing(t(lang, "请输入有效整数秒", "Enter integer seconds")));
    assert_eq!(controls.hub.timeouts(), config::ProxyTimeouts::default());
    tree.set_input_text(core, connect_input, EventKind::ChangeText, "35", 11);
    tree.set_input_text(core, resp_input, EventKind::ChangeText, "12", 12);
    assert!(!tree.has_text_containing(t(lang, "请输入有效整数秒", "Enter integer seconds")));
    assert_eq!(controls.hub.timeouts().connect_secs, 35);
    assert_eq!(controls.hub.timeouts().response_header_secs, 12);
    assert!(tree.press_text(core, t(lang, "恢复默认", "Reset defaults")));
    assert_eq!(controls.hub.timeouts(), config::ProxyTimeouts::default());
}

fn assert_reverse_proxy_lifecycle(
    core: &mut Core<ApproxTextEngine>,
    tree: &mut HeadlessTree,
    controls: &Controls,
    lang: Lang,
) {
    assert!(tree.has_text(t(lang, "未启动", "Stopped")));
    assert!(tree.has_text(t(lang, "0 条路由", "0 routes")));

    let routes_input = find_input_by_placeholder(tree, "vicanso.dev -> https://origin.vicanso.dev");
    let port_input = find_input_by_placeholder(tree, "8880");

    // 1. Dirty invalid route syntax shows validation error immediately.
    tree.set_input_text(
        core,
        routes_input,
        EventKind::ChangeText,
        "vicanso.dev -> ftp://bad.vicanso.dev",
        1,
    );
    assert!(tree.has_text_containing(t(lang, "路由格式有误", "Invalid route syntax")));

    // 2. Fix route + set ephemeral port -> click Save -> syncs Hub & shows saved badge.
    let port1 = reserve_ephemeral_port();
    tree.set_input_text(
        core,
        port_input,
        EventKind::ChangeText,
        &port1.to_string(),
        2,
    );
    tree.set_input_text(
        core,
        routes_input,
        EventKind::ChangeText,
        "vicanso.dev -> https://origin.vicanso.dev",
        3,
    );
    assert!(tree.has_text(t(lang, "1 条路由", "1 route")));
    assert!(tree.press_text(core, t(lang, "保存配置", "Save")));
    assert!(tree.has_text(t(lang, "✓ 已保存", "✓ Saved")));
    assert_eq!(
        controls.hub.reverse_routes_text(),
        "vicanso.dev -> https://origin.vicanso.dev"
    );

    // 3. Start reverse proxy via button click -> switches to Running status.
    assert!(tree.press_text(core, t(lang, "启动", "Start")));
    assert!(controls.reverse_capture.lock().unwrap().is_some());
    assert!(tree.has_text_containing(&format!(
        "{} http://127.0.0.1:{port1}",
        t(lang, "运行中", "Running")
    )));

    // 4. Edit port while running -> shows Restart banner.
    let port2 = reserve_ephemeral_port();
    tree.set_input_text(
        core,
        port_input,
        EventKind::ChangeText,
        &port2.to_string(),
        4,
    );
    assert!(tree.has_text(t(
        lang,
        "反向代理端口或绑定范围已修改，重启后生效",
        "Reverse proxy listener settings changed — restart to apply",
    )));

    // 5. Restart reverse proxy -> switches active port to port2.
    assert!(tree.press_text(core, t(lang, "重启生效", "Restart")));
    assert!(
        controls
            .reverse_capture
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.addr.port() == port2)
    );
    assert!(tree.has_text_containing(&format!(
        "{} http://127.0.0.1:{port2}",
        t(lang, "运行中", "Running")
    )));

    // 6. Stop reverse proxy cleanly.
    assert!(tree.press_text(core, t(lang, "停止", "Stop")));
    assert!(controls.reverse_capture.lock().unwrap().is_none());
    assert!(tree.has_text(t(lang, "未启动", "Stopped")));
}

fn assert_max_body_size_section(
    core: &mut Core<ApproxTextEngine>,
    tree: &mut HeadlessTree,
    controls: &Controls,
    lang: Lang,
) {
    assert!(tree.has_text(t(lang, "单条正文上限", "Max body size")));
    assert_eq!(controls.hub.max_body_mb(), 1);
    assert!(tree.press_text(core, "4 MB"));
    assert_eq!(controls.hub.max_body_mb(), 4);
    assert_eq!(controls.hub.body_cap(), 4 * 1024 * 1024);
    assert!(tree.press_text(core, "16 MB"));
    assert_eq!(controls.hub.max_body_mb(), 16);

    let note = super::detail_publish::body_text_with_cap(
        b"truncated-sample",
        true,
        None,
        None,
        lang,
        0,
        4,
    )
    .note;
    assert!(note.contains("4 MB"), "{note}");
}

#[test]
fn reverse_proxy_settings_save_start_restart_stop_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ReverseSettingsHarness>(Size::new(px(780.0), px(680.0)));
        let controls = REV_CAPTURED.with(|slot| slot.borrow().clone().unwrap());
        let data_dir = controls.hub.ca.dir().to_path_buf();
        let _cleanup = TempCleanup(data_dir);

        assert_max_body_size_section(&mut core, &mut tree, &controls, lang);
        assert_forwarding_timeouts_section(&mut core, &mut tree, &controls, lang);
        assert_reverse_proxy_lifecycle(&mut core, &mut tree, &controls, lang);
    }
}

#[derive(Clone)]
struct DetailSelState {
    controls: Arc<Controls>,
    flow_id: u64,
}

thread_local! {
    static DETAIL_SEL_ST: std::cell::RefCell<Option<DetailSelState>> =
        const { std::cell::RefCell::new(None) };
}

#[component]
fn DetailSelectionHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = DETAIL_SEL_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let profiles = make_profiles();
    let selected = signal(Some(st.flow_id));
    let paused = signal(None::<(u64, crate::proxy::BreakSide)>);
    let compose = make_compose();
    let baseline = signal(None::<u64>);
    let folded = signal(0_u8);
    let shown = make_shown(
        "https://api.vicanso.dev/v1/session?token=qs_vicanso_77",
        Some(200),
        "",
    );
    publish_detail_for_controls(&shown, &st.controls, Some(st.flow_id), lang, None);
    shown.messages.set(vec![HeaderLine {
        key: 0,
        name: "↑ text".into(),
        value: "ws-msg-vicanso".into(),
        hint: None,
    }]);
    view()
        .w(px(900.0))
        .h(px(860.0))
        .flex_col()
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

fn seed_selection_flow(controls: &Controls) -> u64 {
    controls.hub.with_session(|s| {
        let id = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/session?token=qs_vicanso_77".into(),
            url: "https://api.vicanso.dev/v1/session?token=qs_vicanso_77".into(),
            request_headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-req-id".into(), "req-vicanso-101".into()),
            ],
        });
        s.append_body(
            id,
            session::Direction::Request,
            b"{\n  \"user\": \"vicanso\",\n  \"scope\": \"admin\"\n}",
        );
        s.set_response(
            id,
            200,
            vec![
                ("content-type".into(), "application/json".into()),
                (
                    "authorization".into(),
                    "Bearer tok_vicanso_secret_99".into(),
                ),
                ("x-trace-id".into(), "trace-vicanso-01".into()),
            ],
            None,
        );
        s.append_body(id, session::Direction::Response, b"{\"ok\":true}");
        s.mark_finished(id);
        id
    })
}

fn ancestors_of(tree: &HeadlessTree, mut id: NodeId) -> Vec<NodeId> {
    let mut chain = vec![id];
    while let Some(&p) = tree.parent.get(&id) {
        chain.push(p);
        id = p;
    }
    chain
}

fn touch_start_at(tree: &mut HeadlessTree, core: &mut Core<ApproxTextEngine>, target: NodeId) {
    use nsh_core::{TouchEvent, TouchPhase, TouchPoint};
    let path = ancestors_of(tree, target);
    core.component_event(
        ROOT_ID,
        EventKind::Touch,
        &EventPayload::Touch(Box::new(TouchEvent {
            phase: TouchPhase::Start,
            timestamp: 10.0,
            points: vec![TouchPoint {
                id: 1,
                target,
                path,
                page: Point::new(px(120.0), px(220.0)),
                location: Point::new(px(12.0), px(8.0)),
                changed: true,
                pointer_type: PointerType::Mouse,
                pressure: 0.5,
                tilt_x: 0.0,
                tilt_y: 0.0,
                coalesced: Vec::new(),
                eraser: false,
                barrel: false,
            }],
            activated: None,
            modifiers: Default::default(),
        })),
    );
    tree.pump(core);
}

fn subtree_has_text(tree: &HeadlessTree, root: NodeId, exact: &str) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if tree.texts.get(&id).is_some_and(|s| s == exact) {
            return true;
        }
        if let Some(kids) = tree.children.get(&id) {
            stack.extend(kids);
        }
    }
    false
}

fn assert_cross_platform_text_selection(tree: &HeadlessTree) -> (NodeId, NodeId) {
    let text_id = |needle: &str| -> NodeId {
        tree.texts
            .iter()
            .find_map(|(&id, txt)| (txt == needle).then_some(id))
            .unwrap_or_else(|| panic!("expected text node `{needle}`"))
    };

    // Windows 11 & cross-platform selection contract: leaf Texts use `.select_text()`
    // (`text.selectable == Some(true)`), never `ViewProps::selectable_view = true`.
    let auth_val_id = text_id("Bearer tok_vicanso_secret_99");
    for (label, needle) in [
        (
            "summary_url",
            "https://api.vicanso.dev/v1/session?token=qs_vicanso_77",
        ),
        ("res_hdr_key", "authorization"),
        ("res_hdr_val", "Bearer tok_vicanso_secret_99"),
        ("req_hdr_val", "req-vicanso-101"),
        ("query_val", "qs_vicanso_77"),
        ("ws_val", "ws-msg-vicanso"),
    ] {
        let id = text_id(needle);
        assert_eq!(
            tree.text_selectable.get(&id).copied().flatten(),
            Some(true),
            "{label} leaf text must have AttributedText::selectable == Some(true) for Windows 11"
        );
        assert_ne!(
            tree.selectable_views.get(&id).copied(),
            Some(true),
            "{label} leaf text must NOT set ViewProps::selectable_view"
        );
    }

    // Container `View` wrapping multi-row items sets `ViewProps::selectable_view == true`.
    let res_hdr_area = ancestors_of(tree, auth_val_id)
        .into_iter()
        .skip(1)
        .find(|&id| tree.selectable_views.get(&id) == Some(&true))
        .expect("response headers must have an ancestor selectable_view container");
    let ws_area = ancestors_of(tree, text_id("ws-msg-vicanso"))
        .into_iter()
        .skip(1)
        .find(|&id| tree.selectable_views.get(&id) == Some(&true))
        .expect("messages section must have an ancestor selectable_view container");
    assert_ne!(res_hdr_area, ws_area);
    (res_hdr_area, auth_val_id)
}

fn assert_editor_blur_and_mod_c(
    core: &mut Core<ApproxTextEngine>,
    tree: &mut HeadlessTree,
    lang: Lang,
    os: nsh_core::platform::Os,
    res_hdr_area: NodeId,
    auth_val_id: NodeId,
) {
    let req_body_title = t(lang, "请求正文", "Request body");
    let res_body_title = t(lang, "响应正文", "Response body");
    let req_editor_input = tree
        .kinds
        .iter()
        .filter_map(|(&id, &kind)| {
            (kind == ViewKind::Input && tree.placeholders.get(&id).is_some_and(String::is_empty))
                .then_some(id)
        })
        .find(|&input_id| {
            ancestors_of(tree, input_id).into_iter().any(|anc| {
                subtree_has_text(tree, anc, req_body_title)
                    && !subtree_has_text(tree, anc, res_body_title)
            })
        })
        .expect("Request body editor hidden Input");

    core.component_event(req_editor_input, EventKind::Focus, &EventPayload::None);
    tree.pump(core);

    let mod_c = nsh_core::keymap::Keystroke::parse("mod+c", os).unwrap();
    let copy_bound = |t: &HeadlessTree| {
        t.keymap.as_ref().is_some_and(|km| {
            !matches!(
                km.find_at(ROOT_ID, mod_c, false, false, false),
                nsh_core::keymap::KeyMatch::None
            )
        })
    };
    assert!(
        copy_bound(tree),
        "Request Body editor() must bind mod+c while focused (reproduces copy hijack precondition)"
    );

    // Touch on Response Header emits Command::Blur on ROOT_ID before mouse release.
    tree.blur_commands.clear();
    touch_start_at(tree, core, auth_val_id);
    assert!(
        tree.blur_commands.contains(&ROOT_ID),
        "Clicking Response Header while Request Body editor() is focused must emit Command::Blur on ROOT_ID"
    );

    // Platform executes Command::Blur -> Request Body Input blurs -> editor drops `mod+c` trap.
    core.component_event(req_editor_input, EventKind::Blur, &EventPayload::None);
    tree.pump(core);
    assert!(
        !copy_bound(tree),
        "Blurred Request Body editor() must release mod+c so OS Copy copies Response Header selection"
    );

    // SelectionChange on Response Header container must also dismiss lingering editor focus.
    core.component_event(req_editor_input, EventKind::Focus, &EventPayload::None);
    tree.pump(core);
    tree.blur_commands.clear();
    core.component_event(
        res_hdr_area,
        EventKind::SelectionChange,
        &EventPayload::Map(vec![(
            "text",
            nsh_core::PayloadValue::Str("Bearer tok_vicanso_secret_99".into()),
        )]),
    );
    tree.pump(core);
    assert!(
        tree.blur_commands.contains(&ROOT_ID),
        "Non-empty SelectionChange on Response Headers must emit Command::Blur on ROOT_ID"
    );

    // Negative guard (A -> A'): clicking inside Request Body editor()'s subtree must NOT self-blur.
    tree.blur_commands.clear();
    touch_start_at(tree, core, req_editor_input);
    assert!(
        tree.blur_commands.is_empty(),
        "Touching inside Request Body editor() must not self-blur: {:?}",
        tree.blur_commands
    );
}

#[tokio::test]
async fn detail_headers_and_body_selection_cross_platform_and_editor_blur() {
    let controls = make_controls("detail-selection-blur");
    let flow_id = seed_selection_flow(&controls);

    for (lang, os) in [
        (Lang::Zh, nsh_core::platform::Os::MacOs),
        (Lang::En, nsh_core::platform::Os::Windows),
        (Lang::En, nsh_core::platform::Os::Linux),
    ] {
        reset_test_config();
        TEST_LANG.set(lang);
        DETAIL_SEL_ST.with(|slot| {
            *slot.borrow_mut() = Some(DetailSelState {
                controls: controls.clone(),
                flow_id,
            });
        });

        let size = Size::new(px(900.0), px(860.0));
        let (mut core, mut tree) = mount_env::<DetailSelectionHarness>(
            size,
            Some(nsh_core::element::Environment {
                os,
                ..desktop_env(size)
            }),
        );
        tree.pump(&mut core);

        let (res_hdr_area, auth_val_id) = assert_cross_platform_text_selection(&tree);
        assert_editor_blur_and_mod_c(&mut core, &mut tree, lang, os, res_hdr_area, auth_val_id);
    }
}
