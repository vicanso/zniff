//! Headless UI functional tests for v0.4.x & v0.5.x features in both Zh and En.

use super::*;

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;

use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Op, Point, PressEvent,
    Prop, ROOT_ID, Tag, ViewKind,
};

pub(in crate::ui) static TEST_SEQ: AtomicUsize = AtomicUsize::new(1);

pub(in crate::ui) fn lock_shared_data_dir() -> std::sync::MutexGuard<'static, ()> {
    static DATA_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    DATA_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    pub(super) static TEST_LANG: Cell<Lang> = const { Cell::new(Lang::En) };
    pub(super) static TEST_LOCKED: Cell<bool> = const { Cell::new(false) };
    pub(super) static TEST_CA_TRUSTED: Cell<bool> = const { Cell::new(false) };
}

#[derive(Default)]
pub(in crate::ui) struct HeadlessTree {
    pub(in crate::ui) kinds: HashMap<NodeId, ViewKind>,
    pub(in crate::ui) parent: HashMap<NodeId, NodeId>,
    pub(in crate::ui) children: HashMap<NodeId, Vec<NodeId>>,
    pub(in crate::ui) frames: HashMap<NodeId, Bounds<Points>>,
    pub(in crate::ui) texts: HashMap<NodeId, String>,
    pub(in crate::ui) text_selectable: HashMap<NodeId, Option<bool>>,
    pub(in crate::ui) placeholders: HashMap<NodeId, String>,
    pub(in crate::ui) pressed: HashMap<NodeId, Option<nsh_core::Checked>>,
    pub(in crate::ui) roles: HashMap<NodeId, AccessibilityRole>,
    pub(in crate::ui) labels: HashMap<NodeId, Option<String>>,
    pub(in crate::ui) elements_hidden: HashMap<NodeId, bool>,
    pub(in crate::ui) focusable: HashMap<NodeId, Option<bool>>,
    pub(in crate::ui) selectable_views: HashMap<NodeId, bool>,
    pub(in crate::ui) blur_commands: Vec<NodeId>,
    pub(in crate::ui) keymap: Option<Arc<nsh_core::keymap::Keymap>>,
    pub(in crate::ui) window_drag: HashMap<NodeId, Option<bool>>,
    pub(in crate::ui) pointer_events: HashMap<NodeId, nsh_core::PointerEvents>,
    pub(in crate::ui) events: HashMap<NodeId, nsh_core::EventMask>,
}

impl HeadlessTree {
    fn remove_node_from_parent(&mut self, id: NodeId) {
        if let Some(old) = self.parent.remove(&id)
            && let Some(list) = self.children.get_mut(&old)
        {
            list.retain(|c| *c != id);
        }
    }

    fn delete_node(&mut self, id: NodeId) {
        self.remove_node_from_parent(id);
        self.children.remove(&id);
        self.kinds.remove(&id);
        self.frames.remove(&id);
        self.texts.remove(&id);
        self.text_selectable.remove(&id);
        self.placeholders.remove(&id);
        self.pressed.remove(&id);
        self.roles.remove(&id);
        self.labels.remove(&id);
        self.elements_hidden.remove(&id);
        self.focusable.remove(&id);
        self.selectable_views.remove(&id);
        self.window_drag.remove(&id);
        self.pointer_events.remove(&id);
        self.events.remove(&id);
    }

    fn apply_mount_item(
        &mut self,
        item: &MountItem,
        scroll_echoes: &mut Vec<(NodeId, Point<Points>)>,
    ) {
        match item {
            MountItem::Create { id, kind } => {
                self.kinds.insert(*id, *kind);
            }
            MountItem::Insert {
                parent,
                child,
                before,
            } => {
                self.remove_node_from_parent(*child);
                self.parent.insert(*child, *parent);
                let list = self.children.entry(*parent).or_default();
                list.retain(|c| c != child);
                match before.and_then(|b| list.iter().position(|c| *c == b)) {
                    Some(pos) => list.insert(pos, *child),
                    None => list.push(*child),
                }
            }
            MountItem::Remove { id } => self.remove_node_from_parent(*id),
            MountItem::Delete { id } => self.delete_node(*id),
            MountItem::Frame { id, frame } => {
                self.frames.insert(*id, *frame);
            }
            MountItem::Text { id, text, .. } => {
                self.texts.insert(*id, text.text.clone());
                self.text_selectable.insert(*id, text.selectable);
            }
            MountItem::Input { id, config } => {
                self.placeholders.insert(*id, config.placeholder.clone());
            }
            MountItem::ViewProps { id, props } => {
                self.pressed.insert(*id, props.accessibility.state.pressed);
                self.roles.insert(*id, props.accessibility.role);
                self.labels.insert(
                    *id,
                    props.accessibility.label.as_deref().map(str::to_string),
                );
                self.elements_hidden.insert(*id, props.accessibility.hidden);
                self.focusable.insert(*id, props.focusable);
                self.selectable_views.insert(*id, props.selectable_view);
                self.window_drag.insert(*id, props.window_drag);
                self.pointer_events.insert(*id, props.pointer_events);
            }
            MountItem::Events { id, events } => {
                self.events.insert(*id, *events);
            }
            MountItem::Command {
                id,
                command: nsh_core::Command::ScrollTo { x, y, .. },
            } => {
                scroll_echoes.push((*id, Point { x: *x, y: *y }));
            }
            MountItem::Command {
                id,
                command: nsh_core::Command::Blur,
            } => {
                self.blur_commands.push(*id);
            }
            MountItem::Keymap(km) => {
                self.keymap = Some(km.clone());
            }
            _ => {}
        }
    }

    pub(in crate::ui) fn pump(&mut self, core: &mut Core<ApproxTextEngine>) -> bool {
        let mut any_commit = false;
        let mut evs = Vec::new();
        let mut scroll_echoes = Vec::new();
        for _ in 0..64 {
            scroll_echoes.clear();
            let batch = core.commit();
            if let Some(b) = &batch {
                any_commit = true;
                for item in &b.items {
                    self.apply_mount_item(item, &mut scroll_echoes);
                }
            }
            evs.clear();
            core.take_events(&mut evs);
            let mut any = false;
            for (id, offset) in scroll_echoes.drain(..) {
                any |= core.component_event(id, EventKind::Scroll, &EventPayload::Scroll(offset));
            }
            for ev in evs.drain(..) {
                if let nsh_core::element::JsEvent::Event(id, kind, payload) = ev {
                    any |= core.component_event(id, kind, &payload);
                }
            }
            if batch.is_none() && !any && !core.has_paced_mounts() {
                break;
            }
        }
        any_commit
    }

    pub(in crate::ui) fn collect_live_texts(&self, root: NodeId) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(s) = self.texts.get(&id) {
                out.push(s.clone());
            }
            if let Some(kids) = self.children.get(&id) {
                for &child in kids.iter().rev() {
                    stack.push(child);
                }
            }
        }
        out
    }

    pub(in crate::ui) fn abs_frame(&self, id: NodeId) -> Bounds<Points> {
        let mut frame = self.frames[&id];
        let mut cur = self.parent.get(&id).copied();
        while let Some(p) = cur {
            if let Some(pf) = self.frames.get(&p) {
                frame.origin.x = Points(frame.origin.x.0 + pf.origin.x.0);
                frame.origin.y = Points(frame.origin.y.0 + pf.origin.y.0);
            }
            cur = self.parent.get(&p).copied();
        }
        frame
    }

    /// Collects all live text nodes reachable from `ROOT_ID` (including overlays/popovers).
    pub(in crate::ui) fn all_live_texts(&self) -> Vec<String> {
        self.collect_live_texts(ROOT_ID)
    }

    pub(in crate::ui) fn press_node(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        id: NodeId,
    ) -> bool {
        core.component_event(
            id,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.pump(core)
    }

    pub(in crate::ui) fn set_input_text(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        id: NodeId,
        kind: EventKind,
        text: &str,
        count: u32,
    ) {
        core.component_event(
            id,
            kind,
            &EventPayload::Text {
                text: text.into(),
                count,
            },
        );
        self.pump(core);
    }

    pub(in crate::ui) fn send_close_press(&mut self, core: &mut Core<ApproxTextEngine>, msg: &str) {
        let modal_id = self
            .kinds
            .iter()
            .find_map(|(id, kind)| (*kind == ViewKind::Modal).then_some(*id))
            .expect(msg);
        core.component_event(
            modal_id,
            EventKind::Window,
            &EventPayload::Window(Box::new(nsh_core::desktop::WindowEvent::ClosePress {
                reason: nsh_core::desktop::CloseReason::CloseButton,
            })),
        );
        self.pump(core);
    }

    pub(in crate::ui) fn has_text(&self, needle: &str) -> bool {
        self.all_live_texts().iter().any(|t| t == needle)
    }

    pub(in crate::ui) fn has_text_containing(&self, needle: &str) -> bool {
        self.all_live_texts().iter().any(|t| t.contains(needle))
    }

    /// Finds a live text node matching `predicate` and dispatches `Press` on its parent
    /// view (or up to 2 levels higher if the immediate parent doesn't trigger a state update).
    pub(in crate::ui) fn is_pointer_hittable(&self, id: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(node) = cur {
            if self.pointer_events.get(&node) == Some(&nsh_core::PointerEvents::None) {
                return false;
            }
            cur = self.parent.get(&node).copied();
        }
        true
    }

    pub(in crate::ui) fn press_matching(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        predicate: impl Fn(&str) -> bool,
    ) -> bool {
        let target = self.live_node_ids().into_iter().find(|id| {
            self.is_pointer_hittable(*id) && self.texts.get(id).is_some_and(|s| predicate(s))
        });
        let Some(text_id) = target else {
            return false;
        };
        let mut cur = match self.parent.get(&text_id).copied() {
            Some(p) => p,
            None => return false,
        };
        for _ in 0..3 {
            core.component_event(
                cur,
                EventKind::Press,
                &EventPayload::Press(PressEvent::default()),
            );
            if self.pump(core) {
                return true;
            }
            let Some(&next) = self.parent.get(&cur) else {
                break;
            };
            cur = next;
        }
        true
    }

    pub(in crate::ui) fn press_text(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        exact: &str,
    ) -> bool {
        self.press_matching(core, |s| s == exact)
    }

    pub(in crate::ui) fn press_label(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        exact: &str,
    ) -> bool {
        let Some(target) = self
            .live_node_ids()
            .into_iter()
            .find(|id| self.labels.get(id).and_then(|l| l.as_deref()) == Some(exact))
        else {
            return false;
        };
        core.component_event(
            target,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.pump(core);
        true
    }

    pub(in crate::ui) fn live_node_ids(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![ROOT_ID];
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(kids) = self.children.get(&id) {
                for &child in kids.iter().rev() {
                    stack.push(child);
                }
            }
        }
        out
    }

    pub(in crate::ui) fn press_escape(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        editing: bool,
    ) -> bool {
        let Some(km) = self.keymap.as_ref() else {
            return false;
        };
        let stroke = nsh_core::keymap::Keystroke::parse_with("escape", true).unwrap();
        let mut focus = nsh_core::keymap::KeyFocus::default();
        focus.editing = editing;
        let Some(id) = km.find_with(ROOT_ID, stroke, focus, false).fired() else {
            return false;
        };
        core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(nsh_core::PayloadValue::Number(id as f64)),
        );
        self.pump(core);
        true
    }
}

pub(in crate::ui) struct TempCleanup(pub(in crate::ui) std::path::PathBuf);
impl Drop for TempCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(in crate::ui) fn desktop_env(size: Size<Points>) -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::MacOs,
        idiom: nsh_core::platform::Idiom::Desktop,
        reduce_motion: true,
        ..Default::default()
    }
}

pub(in crate::ui) fn init_core<C: Component + 'static>(
    size: Size<Points>,
) -> Core<ApproxTextEngine> {
    let mut core = Core::new(ApproxTextEngine, size);
    let mut registry = Registry::new();
    registry.register::<C>();
    core.set_components(registry);
    for op in [
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        Op::SetProp {
            id: 2,
            prop: Prop::Component(std::any::type_name::<C>().into()),
        },
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
    ] {
        core.apply(op).expect("apply op");
    }
    core
}

pub(in crate::ui) fn mount_env<C: Component + 'static>(
    size: Size<Points>,
    env: Option<nsh_core::element::Environment>,
) -> (Core<ApproxTextEngine>, HeadlessTree) {
    let mut core = init_core::<C>(size);
    if let Some(env) = env {
        core.set_environment(env);
    }
    let mut tree = HeadlessTree::default();
    tree.pump(&mut core);
    (core, tree)
}

pub(in crate::ui) fn mount<C: Component + 'static>(
    size: Size<Points>,
) -> (Core<ApproxTextEngine>, HeadlessTree) {
    mount_env::<C>(size, None)
}

pub(in crate::ui) fn mount_reduced<C: Component + 'static>(
    size: Size<Points>,
) -> (Core<ApproxTextEngine>, HeadlessTree) {
    mount_env::<C>(
        size,
        Some(nsh_core::element::Environment {
            reduce_motion: true,
            ..Default::default()
        }),
    )
}

pub(in crate::ui) fn mount_desktop<C: Component + 'static>(
    size: Size<Points>,
) -> (Core<ApproxTextEngine>, HeadlessTree) {
    mount_env::<C>(size, Some(desktop_env(size)))
}

pub(in crate::ui) fn provide_base_contexts(
    lang: Lang,
) -> (AppearancePrefs, Signal<FilterSuggestionsCatalog>) {
    provide_context(signal(Some(lang)));
    provide_mono_font(false);
    let appearance = provide_appearance_prefs(config::ThemeMode::System, 100, false);
    let catalog = signal(FilterSuggestionsCatalog::default());
    provide_context(catalog);
    (appearance, catalog)
}

pub(in crate::ui) fn make_controls_at(tag: &str, listen: &str, port: u16) -> Arc<Controls> {
    reset_test_config();
    let n = TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("zniff-v05-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).expect("ca"));
    let hub = Arc::new(new_desktop_hub(ca).expect("hub"));
    let _ = std::fs::remove_dir_all(&dir);
    Arc::new(Controls {
        hub,
        capture: Mutex::new(None),
        status: Mutex::new(StatusMsg::Idle),
        running: Mutex::new(false),
        listen: Mutex::new(listen.into()),
        listen_port: Mutex::new(port),
        ca_status: Mutex::new(crate::ca::CaStatus::NotInstalled),
        active_external_ca: Mutex::new(None),
        external_cas: Mutex::new(Vec::new()),
        use_system_proxy: Mutex::new(false),
        proxy_applied: Mutex::new(false),
        ops: Mutex::new(()),
        listen_all: Mutex::new(false),
        update_state: Mutex::new(UpdateState::default()),
        redact_export: Mutex::new(false),
        redact_strict: Mutex::new(false),
        redact_fields: Mutex::new(String::new()),
        relay_url: Mutex::new(String::new()),
        relay_token: Mutex::new(String::new()),
        update_mirror_url: Mutex::new(String::new()),
        commercial_enabled: Mutex::new(license::is_commercial_build()),
        license: Mutex::new(if license::is_commercial_build() {
            license::LicenseSummary::default()
        } else {
            license::LicenseSummary::unrestricted()
        }),
        trial_started_at: Mutex::new(0),
        license_pubkey: Mutex::new(license::default_public_key()),
        relay_push: Mutex::new(None),
        reverse_capture: Mutex::new(None),
        reverse_error: Mutex::new(String::new()),
        toast_seq: std::sync::atomic::AtomicU64::new(0),
        toast_queue: Mutex::new(Vec::new()),
        config_error: Mutex::new(None),
        config_path: Mutex::new(String::new()),
        pending_replay_diff: Mutex::new(None),
        pending_action_run: Mutex::new(None),
        session_tabs: Mutex::new(SessionTabsStore::new()),
    })
}

pub(in crate::ui) fn make_controls(tag: &str) -> Arc<Controls> {
    make_controls_at(tag, "127.0.0.1:8877", 8877)
}

pub(in crate::ui) fn make_profiles() -> ProfileSignals {
    ProfileSignals {
        saved: signal(Vec::new()),
        history: signal(Vec::new()),
        name: signal(String::new()),
        filter: signal(String::new()),
        filter_enabled: signal(true),
        bypass: signal(String::new()),
        rules: signal(String::new()),
        rule_groups: signal(Vec::new()),
        editing_group: signal(None),
        focused_rule_line: signal(None),
        upstream: signal(String::new()),
        timeouts: signal(config::ProxyTimeouts::default()),
        max_body_mb: signal(config::DEFAULT_MAX_BODY_MB),
        rules_on: signal(true),
        breaks_on: signal(true),
        show_tunnels: signal(false),
        show_non_http: signal(false),
        hidden_non_http: signal(0),
        proxy_auth: signal(String::new()),
        allow_hosts: signal(String::new()),
        allow_hosts_strict: signal(false),
        allow_hosts_locked: signal(false),
        allow_denied: signal(allow_hosts::AllowDeniedSummary::default()),
        ssl_keylog_path: signal(String::new()),
        ssl_keylog_locked: signal(false),
        relay_url: signal(String::new()),
        relay_accept: signal(false),
        update_mirror_url: signal(String::new()),
        commercial_enabled: signal(license::is_commercial_build()),
        license: signal(if license::is_commercial_build() {
            license::LicenseSummary::default()
        } else {
            license::LicenseSummary::unrestricted()
        }),
        list_width: signal(660.0),
        list_height: signal(320.0),
        sidebar_width: signal(SIDEBAR_WIDTH_DEFAULT),
        sidebar_collapsed: signal(false),
        layout_mode: signal(config::LayoutMode::Split),
        panel_open: signal(false),
        rules_panel_tab: signal(0),
        filter_panel_open: signal(false),
        preset_panel_open: signal(false),
        import_open: signal(false),
        access_open: signal(false),
        quick_rule_prefill: signal(None),
        machine_settings_open: signal(false),
        settings_open: signal(false),
        settings_tab: signal(SettingsTab::General),
        scripts_open: signal(false),
        shortcuts_open: signal(false),
        shortcuts: ShortcutBindings::default_only(),
        marker_modal_open: signal(false),
        watch_open: signal(false),
        watch_rules: signal(Vec::new()),
        about_open: signal(false),
        default_json_tree: signal(false),
        show_tray: signal(true),
        minimize_to_tray: signal(false),
        onboarding_strip_dismissed: signal(false),
        deselect_rev: signal(0),
    }
}

pub(in crate::ui) fn make_compose() -> Compose {
    Compose {
        composing: signal(false),
        response: signal(false),
        paused_id: signal(None),
        method: signal(String::new()),
        url: signal(String::new()),
        headers: signal(String::new()),
        body: signal(String::new()),
        body_mode: signal(ComposeBodyMode::Raw),
        multipart_parts: signal(Vec::new()),
        multipart_error: signal(String::new()),
        status: signal(String::new()),
        draft_saved: signal((String::new(), String::new(), String::new(), String::new())),
        multipart_draft_saved: signal((ComposeBodyMode::Raw, Vec::new())),
        recent: signal(Vec::new()),
        inline_mock: InlineMockSignals::new(),
    }
}

pub(in crate::ui) fn make_seq_builder() -> SeqBuilder {
    let seq_diagram = signal(present::SequenceDiagramData::default());
    let seq_viewport_w = signal(0.0_f32);
    SeqBuilder {
        open: signal(false),
        items: signal(Vec::new()),
        resume_ids: signal(Vec::new()),
        resume_view_mode: signal(0),
        include_response: signal(true),
        include_query: signal(false),
        output: signal(String::new()),
        diagram: seq_diagram,
        view_mode: signal(0),
        source_flowchart: signal(false),
        hover_bar: signal(None),
        redact_open: signal(false),
        redact_export: signal(false),
        redact_strict: signal(false),
        redact_fields: signal(String::new()),
        redact_flow_id: signal(None),
        viewport_w: seq_viewport_w,
        track_w: signal(0.0_f32),
        layout: computed(move || seq_diagram.with(|d| swimlane_layout(d, seq_viewport_w.get()))),
        flat_rows: computed(move || seq_diagram.with(build_dep_flat_rows)),
    }
}

pub(in crate::ui) fn make_ca_signals(trusted: bool) -> CaSignals {
    CaSignals {
        status: signal(if trusted {
            ca::CaStatus::Trusted
        } else {
            ca::CaStatus::NotInstalled
        }),
        active_external: signal(None),
        detected_external: signal(Vec::new()),
    }
}

pub(in crate::ui) fn make_rule_draft() -> QuickRuleDraftSignals {
    QuickRuleDraftSignals::new()
}

pub(in crate::ui) fn make_shown(url: &str, status: Option<u16>, error: &str) -> Shown {
    Shown {
        phase: signal(Phase::Ready),
        method: signal("GET".into()),
        url: signal(url.into()),
        protocol: signal("HTTP/1.1".into()),
        rules: signal(String::new()),
        rule_hits: signal(Vec::new()),
        gql_badge: signal(String::new()),
        graphql_info: signal(None),
        graphql_folded: signal(false),
        status: signal(status),
        grpc_status: signal(None),
        grpc_message: signal(String::new()),
        error: signal(error.into()),
        request_headers: signal(Vec::new()),
        response_headers: signal(Vec::new()),
        response_trailers: signal(Vec::new()),
        request_body: signal(String::new()),
        response_body: signal(r#"{"ok":true}"#.into()),
        request_body_bytes: signal(0),
        response_body_bytes: signal(11),
        request_hex: signal(Vec::new()),
        response_hex: signal(Vec::new()),
        pane_width: signal(520.0),
        request_language: signal(String::new()),
        response_language: signal("json".into()),
        request_doc: signal(None),
        response_doc: signal(None),
        request_doc_source: signal(None),
        response_doc_source: signal(None),
        req_doc_preview: signal(false),
        res_doc_preview: signal(false),
        request_json: signal(None),
        response_json: signal(None),
        req_json_tree: signal(false),
        res_json_tree: signal(false),
        request_form: signal(Vec::new()),
        request_note: signal(String::new()),
        response_note: signal(String::new()),
        inspect_overview_cards: signal(Vec::new()),
        inspect_req_cards: signal(Vec::new()),
        inspect_res_cards: signal(Vec::new()),
        metrics: signal(String::new()),
        timing_bar: signal(present::TimingBreakdown::default()),
        query: signal(Vec::new()),
        preview: signal(String::new()),
        preview_w: signal(0.0),
        preview_h: signal(0.0),
        image_caption: signal(String::new()),
        pretty: signal(true),
        default_json_tree: signal(false),
        messages: signal(Vec::new()),
        llm_stream: signal(None),
        msg_llm_view: signal(true),
        diff: signal(String::new()),
        diff_old: signal(String::new()),
        diff_new: signal(String::new()),
        diff_baseline_label: signal(String::new()),
        diff_scope: signal(0_u8),
        pinned: signal(false),
        is_marker: signal(false),
        comment: signal(String::new()),
        editing_comment: signal(false),
        repeating: signal(false),
        repeat_count: signal("1".into()),
        repeat_interval: signal("0".into()),
        repeat_concurrency: signal("1".into()),
        req_search: signal(String::new()),
        res_search: signal(String::new()),
        msg_search: signal(String::new()),
        msg_dir: signal(0),
        msg_kind: signal(0),
        relay: signal(String::new()),
        request_offset: signal(0),
        response_offset: signal(0),
        request_window: signal(TextWindow::default()),
        response_window: signal(TextWindow::default()),
        request_full_text: signal(None),
        response_full_text: signal(None),
        req_headers_loading: signal(false),
        res_headers_loading: signal(false),
        req_body_loading: signal(false),
        res_body_loading: signal(false),
        messages_loading: signal(false),
        diff_loading: signal(false),
        ws: WsSendSignals::new(),
    }
}

pub(in crate::ui) fn make_empty_shown() -> Shown {
    let s = make_shown("", None, "");
    s.phase.set(Phase::Empty);
    s.method.set(String::new());
    s.protocol.set(String::new());
    s.response_body.set(String::new());
    s.response_body_bytes.set(0);
    s.pane_width.set(0.0);
    s.response_language.set(String::new());
    s
}

pub(in crate::ui) fn make_empty_filter_state(
    effective_filter: Signal<String>,
    main_filter: Signal<String>,
    filter_enabled: Signal<bool>,
    list_filter: Signal<String>,
    diagnosis: Signal<EmptyFilterDiagnosis>,
    running: Signal<bool>,
) -> EmptyFilterState {
    EmptyFilterState {
        effective_filter,
        main_filter,
        filter_enabled,
        list_filter,
        diagnosis,
        running,
        non_http: None,
        on_clear_primary: None,
    }
}

pub(in crate::ui) fn make_row(id: u64, host: &str, path: &str) -> RowLine {
    RowLine {
        id,
        id_str: SharedString::from(id.to_string()),
        method: "GET".into(),
        status: Some(200),
        grpc_status: None,
        grpc_message: None,
        time: "0 ms".into(),
        gap_nanos: 0,
        clock: "12:00:00.000".into(),
        clock_at: None,
        elapsed: "10 ms".into(),
        elapsed_nanos: Some(10_000_000),
        elapsed_slow: false,
        host: host.to_owned().into(),
        client_ip: "127.0.0.1".into(),
        path: path.to_owned().into(),
        host_path: format!("{host}{path}").into(),
        url: format!("https://{host}{path}").into(),
        comment: String::new(),
        protocol: "HTTP/1.1".into(),
        size: "128 B".into(),
        size_bytes: 128,
        failed: false,
        tunnel_passthrough: false,
        tunnel_open: false,
        pinned: false,
        color: None,
        is_marker: false,
        rule_marker: String::new(),
        rule_summary: String::new(),
        relay_short: String::new(),
    }
}

pub(in crate::ui) fn seed_http_flow(
    controls: &Controls,
    host: &str,
    path: &str,
    status: u16,
    body: &[u8],
) -> u64 {
    let doc = serde_json::json!({
        "log": {
            "version": "1.2",
            "entries": [{
                "startedDateTime": "2026-11-21T10:00:00.000Z",
                "time": 42,
                "request": {
                    "method": "GET",
                    "url": format!("https://{host}{path}"),
                    "httpVersion": "HTTP/1.1",
                    "headers": [{"name": "Host", "value": host}],
                    "queryString": [],
                    "headersSize": -1,
                    "bodySize": 0
                },
                "response": {
                    "status": status,
                    "statusText": "OK",
                    "httpVersion": "HTTP/1.1",
                    "headers": [{"name": "Content-Type", "value": "application/json"}],
                    "content": {
                        "size": body.len(),
                        "mimeType": "application/json",
                        "text": String::from_utf8_lossy(body)
                    },
                    "headersSize": -1,
                    "bodySize": body.len()
                },
                "cache": {},
                "timings": {"send": 1, "wait": 20, "receive": 21}
            }]
        }
    });
    let imported = controls.hub.import_har(&doc);
    assert_eq!(imported, 1);
    controls
        .hub
        .with_session(|s| s.iter().last().map(|f| f.id).expect("seeded flow"))
}

// ---------------------------------------------------------------------------
// 1. A1: Filter popover, Rules popover, and Preset pill mount cleanly & independently
// ---------------------------------------------------------------------------
