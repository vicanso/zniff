use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::prelude::*;
use nsh_core::{
    AlertDialogRequest, ApproxTextEngine, Command, Core, EventKind, EventPayload, JsonValue,
    MountItem, NodeId, Op, PayloadValue, PressEvent, Prop, ROOT_ID, Tag, ViewKind,
};
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;

use crate::host_bridge::MockHostBridge;
use crate::state::{DetailSection, MobileAppState, MobileTab};
use crate::{MobileLaunchConfig, register_components};

pub(crate) struct UiTempDir(pub(crate) PathBuf);

impl UiTempDir {
    pub(crate) fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zniff-mobile-ui-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for UiTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) type TestAction = Box<dyn FnOnce(&MobileAppState)>;

#[derive(Clone, Default)]
pub(crate) struct ObservedSnapshot {
    pub(crate) split: bool,
    pub(crate) active_tab: MobileTab,
    pub(crate) filter_sheet_open: bool,
    pub(crate) selected_id: Option<u64>,
    pub(crate) detail_section: DetailSection,
    pub(crate) body_side: u8,
    pub(crate) body_raw_mode: bool,
    pub(crate) body_search: String,
    pub(crate) theme_mode: ThemeMode,
    pub(crate) replay_open: bool,
    pub(crate) routes_len: usize,
    pub(crate) flows_len: usize,
    pub(crate) mdns_discovering: bool,
    pub(crate) rules_text: String,
    pub(crate) rules_dirty: bool,
    pub(crate) pair_input: String,
    pub(crate) pin_pair_open: bool,
    pub(crate) pin_pair_draft: String,
    pub(crate) capturing: bool,
    pub(crate) vpn_disclosure_accepted: bool,
    pub(crate) vpn_disclosure_open: bool,
    pub(crate) ca_banner_dismissed: bool,
    pub(crate) ca_guard_open: bool,
    pub(crate) passthrough_all_tls: bool,
    pub(crate) ca_trust_status: crate::ca_manager::CaStatusKind,
    pub(crate) ca_os_trusted: bool,
    pub(crate) ca_fingerprint: String,
    pub(crate) tls_probe: crate::ca_manager::TlsProbeState,
    pub(crate) p12_sheet_open: bool,
    pub(crate) p12_password: String,
    pub(crate) p12_paste_b64: String,
    pub(crate) bypass_mode_only: bool,
    pub(crate) bypass_hosts_text: String,
    pub(crate) system_pinning_bypass: bool,
    pub(crate) bypass_sheet_open: bool,
    pub(crate) bypass_mode_only_draft: bool,
    pub(crate) bypass_hosts_draft: String,
    pub(crate) system_pinning_draft: bool,
    pub(crate) dns_mode: crate::host_bridge::MobileDnsMode,
    pub(crate) block_quic: bool,
    pub(crate) vpn_memory_pressure: bool,
    pub(crate) redact_export: bool,
    pub(crate) quick_rule_open: bool,
    pub(crate) quick_rule_kind: crate::state_quick_rule::QuickRuleKind,
    pub(crate) quick_rule_mock_sub: crate::state_quick_rule::MockSubKind,
    pub(crate) quick_rule_host: String,
    pub(crate) quick_rule_path: String,
    pub(crate) quick_rule_match_path_too: bool,
    pub(crate) quick_rule_preview: Option<String>,
    pub(crate) applied_rules_text: String,
    pub(crate) app_filter_supported: bool,
    pub(crate) app_filter_full_list: bool,
    pub(crate) app_filter_open: bool,
    pub(crate) app_filter_hide_system: bool,
    pub(crate) app_filter_selected: Vec<String>,
    pub(crate) app_filter_draft: Vec<String>,
    pub(crate) app_filter_search: String,
    pub(crate) app_filter_pkg_input: String,
    pub(crate) app_filter_pkg_error: Option<String>,
    pub(crate) ca_guide_supported: bool,
    pub(crate) ca_guide_open: bool,
    pub(crate) ca_guide_allow_root_helper: bool,
    pub(crate) ca_guide_scope: Option<String>,
    pub(crate) ca_guide_helper_info: String,
}

struct PendingTestHarness {
    cfg: MobileLaunchConfig,
    queue: Rc<RefCell<VecDeque<TestAction>>>,
    obs: Arc<Mutex<ObservedSnapshot>>,
}

std::thread_local! {
    static PENDING_TEST_HARNESS: RefCell<Option<PendingTestHarness>> =
        const { RefCell::new(None) };
}

#[derive(Default)]
pub(crate) struct MobileTree {
    parent: HashMap<NodeId, NodeId>,
    children: HashMap<NodeId, Vec<NodeId>>,
    frames: HashMap<NodeId, Bounds<Points>>,
    texts: HashMap<NodeId, String>,
    tabular_nums: HashMap<NodeId, bool>,
    labels: HashMap<NodeId, Option<String>>,
    hit_slops: HashMap<NodeId, EdgeInsets>,
    test_ids: HashMap<NodeId, Option<String>>,
    selected: HashMap<NodeId, bool>,
    disabled: HashMap<NodeId, bool>,
    kinds: HashMap<NodeId, ViewKind>,
    native_components: HashMap<NodeId, String>,
    native_props: HashMap<NodeId, HashMap<String, JsonValue>>,
    images: HashMap<NodeId, Option<String>>,
    input_event_seq: u32,
    clipboard_writes: Vec<String>,
    dialogs: VecDeque<AlertDialogRequest>,
}

impl MobileTree {
    pub(crate) fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        let mut evs = Vec::new();
        for _ in 0..16 {
            core.run_component_tasks();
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
                            if let Some(old) = self.parent.insert(*child, *parent)
                                && let Some(list) = self.children.get_mut(&old)
                            {
                                list.retain(|c| c != child);
                            }
                            let list = self.children.entry(*parent).or_default();
                            list.retain(|c| c != child);
                            match before.and_then(|x| list.iter().position(|c| *c == x)) {
                                Some(pos) => list.insert(pos, *child),
                                None => list.push(*child),
                            }
                        }
                        MountItem::Remove { id } => {
                            if let Some(old) = self.parent.remove(id)
                                && let Some(list) = self.children.get_mut(&old)
                            {
                                list.retain(|c| c != id);
                            }
                        }
                        MountItem::Delete { id } => {
                            if let Some(old) = self.parent.remove(id)
                                && let Some(list) = self.children.get_mut(&old)
                            {
                                list.retain(|c| c != id);
                            }
                            self.children.remove(id);
                            self.frames.remove(id);
                            self.texts.remove(id);
                            self.tabular_nums.remove(id);
                            self.labels.remove(id);
                            self.hit_slops.remove(id);
                            self.test_ids.remove(id);
                            self.selected.remove(id);
                            self.disabled.remove(id);
                            self.kinds.remove(id);
                            self.native_components.remove(id);
                            self.native_props.remove(id);
                            self.images.remove(id);
                        }
                        MountItem::Frame { id, frame } => {
                            self.frames.insert(*id, *frame);
                        }
                        MountItem::Text { id, text, .. } => {
                            let is_tabular = text.paragraph_strut.is_some_and(|s| {
                                s.font_variant.has(nsh_core::FontVariant::TABULAR_NUMS)
                            }) || text.spans.iter().any(|sp| {
                                sp.style
                                    .font_variant
                                    .has(nsh_core::FontVariant::TABULAR_NUMS)
                            });
                            self.texts.insert(*id, text.text.clone());
                            self.tabular_nums.insert(*id, is_tabular);
                        }
                        MountItem::Image { id, source, .. } => {
                            self.images
                                .insert(*id, source.as_ref().map(|s| s.uri.to_string()));
                        }
                        MountItem::ViewProps { id, props } => {
                            self.labels.insert(
                                *id,
                                props.accessibility.label.as_deref().map(str::to_string),
                            );
                            self.hit_slops.insert(*id, props.hit_slop);
                            self.test_ids
                                .insert(*id, props.test_id.as_deref().map(str::to_string));
                            self.selected
                                .insert(*id, props.accessibility.state.selected);
                            self.disabled
                                .insert(*id, props.accessibility.state.disabled);
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            self.labels
                                .insert(*id, label.as_deref().map(str::to_string));
                        }
                        MountItem::Component { id, name } => {
                            self.native_components.insert(*id, name.to_string());
                        }
                        MountItem::ComponentProps { id, props } => {
                            let entry = self.native_props.entry(*id).or_default();
                            for (name, value) in props {
                                if let Some(val) = value {
                                    entry.insert(name.to_string(), val.clone());
                                } else {
                                    entry.remove(name.as_ref());
                                }
                            }
                        }
                        MountItem::Command { id, command } if *id == ROOT_ID => match command {
                            Command::Dialog(req) => {
                                self.dialogs.push_back((**req).clone());
                            }
                            Command::CloseDialog(dialog_id) => {
                                self.dialogs.retain(|d| d.id != *dialog_id);
                            }
                            Command::SetClipboard(text) => {
                                self.clipboard_writes.push(text.clone());
                            }
                            _ => {}
                        },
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
            if batch.is_none() && !any && !core.has_due_answers() {
                break;
            }
        }
    }

    fn live_ids(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![ROOT_ID];
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(kids) = self.children.get(&id) {
                for &k in kids.iter().rev() {
                    stack.push(k);
                }
            }
        }
        out
    }

    pub(crate) fn live_texts(&self) -> Vec<String> {
        self.live_ids()
            .into_iter()
            .filter_map(|id| self.texts.get(&id).cloned())
            .collect()
    }

    pub(crate) fn has_text(&self, needle: &str) -> bool {
        self.live_texts().iter().any(|t| t == needle)
    }

    pub(crate) fn count_text(&self, needle: &str) -> usize {
        self.live_texts()
            .iter()
            .filter(|t| t.as_str() == needle)
            .count()
    }

    pub(crate) fn has_text_containing(&self, needle: &str) -> bool {
        self.live_texts().iter().any(|t| t.contains(needle))
    }

    pub(crate) fn has_tabular_nums_for_text_containing(&self, needle: &str) -> bool {
        self.live_ids().into_iter().any(|id| {
            self.texts.get(&id).is_some_and(|t| t.contains(needle))
                && self.tabular_nums.get(&id).copied() == Some(true)
        })
    }

    pub(crate) fn last_clipboard(&self) -> Option<&str> {
        self.clipboard_writes.last().map(String::as_str)
    }

    pub(crate) fn has_image_uri_containing(&self, needle: &str) -> bool {
        self.live_ids().into_iter().any(|id| {
            self.images
                .get(&id)
                .and_then(|u| u.as_deref())
                .is_some_and(|u| u.contains(needle))
        })
    }

    pub(crate) fn press_test_id_near_text(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        row_text: &str,
        test_id: &str,
    ) -> bool {
        let Some(target) = self.find_test_id_near_text(row_text, test_id) else {
            return false;
        };
        if self.disabled.get(&target).copied() == Some(true) {
            return false;
        }
        core.component_event(
            target,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.pump(core);
        true
    }

    pub(crate) fn effective_size_for_test_id_near_text(
        &self,
        row_text: &str,
        test_id: &str,
    ) -> Option<Size<Points>> {
        let target = self.find_test_id_near_text(row_text, test_id)?;
        let base = self.frames.get(&target)?.size;
        let slop = self.hit_slops.get(&target).copied().unwrap_or_default();
        Some(Size::new(
            Points(base.width.0 + slop.left.0 + slop.right.0),
            Points(base.height.0 + slop.top.0 + slop.bottom.0),
        ))
    }

    fn find_test_id_near_text(&self, row_text: &str, test_id: &str) -> Option<NodeId> {
        for text_id in self
            .live_ids()
            .into_iter()
            .filter(|id| self.texts.get(id).is_some_and(|t| t == row_text))
        {
            let mut cur = self.parent.get(&text_id).copied();
            for _ in 0..8 {
                let Some(ancestor) = cur else {
                    break;
                };
                if let Some(found) = self.find_descendant_test_id(ancestor, test_id) {
                    return Some(found);
                }
                cur = self.parent.get(&ancestor).copied();
            }
        }
        None
    }

    fn find_descendant_test_id(&self, root: NodeId, test_id: &str) -> Option<NodeId> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if self.test_ids.get(&id).and_then(|s| s.as_deref()) == Some(test_id) {
                return Some(id);
            }
            if let Some(kids) = self.children.get(&id) {
                stack.extend(kids.iter().copied());
            }
        }
        None
    }

    pub(crate) fn has_label(&self, exact: &str) -> bool {
        self.live_ids()
            .into_iter()
            .any(|id| self.labels.get(&id).and_then(|l| l.as_deref()) == Some(exact))
    }

    pub(crate) fn press_text(&mut self, core: &mut Core<ApproxTextEngine>, exact: &str) -> bool {
        let Some(text_id) = self
            .live_ids()
            .into_iter()
            .rev()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact))
        else {
            return false;
        };
        let mut cur = match self.parent.get(&text_id).copied() {
            Some(p) => p,
            None => return false,
        };
        for _ in 0..4 {
            core.component_event(
                cur,
                EventKind::Press,
                &EventPayload::Press(PressEvent::default()),
            );
            self.pump(core);
            let Some(&next) = self.parent.get(&cur) else {
                break;
            };
            cur = next;
        }
        true
    }

    pub(crate) fn press_label(&mut self, core: &mut Core<ApproxTextEngine>, exact: &str) -> bool {
        let Some(target) = self
            .live_ids()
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

    pub(crate) fn frame_height_for_text_parent(&self, exact: &str) -> Option<f32> {
        let tid = self
            .live_ids()
            .into_iter()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact))?;
        let pid = self.parent.get(&tid).copied()?;
        self.frames.get(&pid).map(|b| b.size.height.0)
    }

    pub(crate) fn effective_size_for_text_parent(&self, exact: &str) -> Option<Size<Points>> {
        let tid = self
            .live_ids()
            .into_iter()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact))?;
        let pid = self.parent.get(&tid).copied()?;
        let base = self.frames.get(&pid)?.size;
        let slop = self.hit_slops.get(&pid).copied().unwrap_or_default();
        Some(Size::new(
            Points(base.width.0 + slop.left.0 + slop.right.0),
            Points(base.height.0 + slop.top.0 + slop.bottom.0),
        ))
    }

    pub(crate) fn input_frame_for_label(&self, exact: &str) -> Option<Bounds<Points>> {
        let tid = self.live_ids().into_iter().find(|id| {
            self.kinds.get(id) == Some(&ViewKind::Input)
                && self.labels.get(id).and_then(|l| l.as_deref()) == Some(exact)
        })?;
        self.frames.get(&tid).copied()
    }

    pub(crate) fn ancestor_has_selected(&self, exact: &str) -> bool {
        let Some(tid) = self
            .live_ids()
            .into_iter()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact))
        else {
            return false;
        };
        let mut cur = self.parent.get(&tid).copied();
        for _ in 0..8 {
            let Some(nid) = cur else {
                break;
            };
            if self.selected.get(&nid).copied() == Some(true) {
                return true;
            }
            cur = self.parent.get(&nid).copied();
        }
        false
    }

    pub(crate) fn press_test_id(&mut self, core: &mut Core<ApproxTextEngine>, id: &str) -> bool {
        let Some(target) = self
            .live_ids()
            .into_iter()
            .find(|nid| self.test_ids.get(nid).and_then(|s| s.as_deref()) == Some(id))
        else {
            return false;
        };
        if self.disabled.get(&target).copied() == Some(true) {
            return false;
        }
        core.component_event(
            target,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.pump(core);
        true
    }

    pub(crate) fn has_test_id(&self, id: &str) -> bool {
        self.live_ids()
            .into_iter()
            .any(|nid| self.test_ids.get(&nid).and_then(|s| s.as_deref()) == Some(id))
    }

    pub(crate) fn is_test_id_disabled(&self, id: &str) -> Option<bool> {
        let target = self
            .live_ids()
            .into_iter()
            .find(|nid| self.test_ids.get(nid).and_then(|s| s.as_deref()) == Some(id))?;
        Some(self.disabled.get(&target).copied().unwrap_or(false))
    }

    pub(crate) fn set_input_text_by_test_id(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        id: &str,
        value: &str,
    ) -> bool {
        let Some(host) = self
            .live_ids()
            .into_iter()
            .find(|nid| self.test_ids.get(nid).and_then(|s| s.as_deref()) == Some(id))
        else {
            return false;
        };
        let input_id = if self.kinds.get(&host) == Some(&ViewKind::Input) {
            host
        } else {
            let mut stack = vec![host];
            let mut found = None;
            while let Some(nid) = stack.pop() {
                if self.kinds.get(&nid) == Some(&ViewKind::Input) {
                    found = Some(nid);
                    break;
                }
                if let Some(kids) = self.children.get(&nid) {
                    stack.extend(kids.iter().copied());
                }
            }
            let Some(nid) = found else {
                return false;
            };
            nid
        };
        self.input_event_seq = self.input_event_seq.saturating_add(1);
        let count = self.input_event_seq;
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: value.into(),
                count,
            },
        );
        self.pump(core);
        true
    }

    pub(crate) fn label_for_test_id(&self, id: &str) -> Option<String> {
        let target = self
            .live_ids()
            .into_iter()
            .find(|nid| self.test_ids.get(nid).and_then(|s| s.as_deref()) == Some(id))?;
        self.labels.get(&target).and_then(|s| s.clone())
    }

    pub(crate) fn effective_size_for_test_id(&self, id: &str) -> Option<Size<Points>> {
        let target = self
            .live_ids()
            .into_iter()
            .find(|nid| self.test_ids.get(nid).and_then(|s| s.as_deref()) == Some(id))?;
        let base = self.frames.get(&target)?.size;
        let slop = self.hit_slops.get(&target).copied().unwrap_or_default();
        Some(Size::new(
            Points(base.width.0 + slop.left.0 + slop.right.0),
            Points(base.height.0 + slop.top.0 + slop.bottom.0),
        ))
    }

    pub(crate) fn has_dialog_titled(&self, exact: &str) -> bool {
        self.dialogs
            .front()
            .and_then(|d| d.title.as_deref())
            .is_some_and(|title| title == exact)
    }

    pub(crate) fn press_dialog_button(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        exact: &str,
    ) -> bool {
        let Some(req) = self.dialogs.pop_front() else {
            return false;
        };
        let Some(idx) = req.buttons.iter().position(|b| b.text == exact) else {
            self.dialogs.push_front(req);
            return false;
        };
        let payload = EventPayload::Map(vec![
            ("id", PayloadValue::Number(f64::from(req.id))),
            ("index", PayloadValue::Number(idx as f64)),
        ]);
        core.component_event(ROOT_ID, EventKind::Dialog, &payload);
        self.pump(core);
        true
    }

    pub(crate) fn choose_menu_button_item(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        test_id: &str,
        item_label: &str,
    ) -> bool {
        let Some(host_id) = self
            .live_ids()
            .into_iter()
            .find(|nid| self.test_ids.get(nid).and_then(|s| s.as_deref()) == Some(test_id))
        else {
            return false;
        };
        if self.disabled.get(&host_id).copied() == Some(true) {
            return false;
        }
        let Some((native_id, item_id)) = self.find_menu_button_item_id(host_id, item_label) else {
            return false;
        };
        core.component_event(
            native_id,
            EventKind::NativeEvent,
            &EventPayload::Native {
                name: "select".into(),
                data: JsonValue::String(item_id),
            },
        );
        self.pump(core);
        true
    }

    fn find_menu_button_item_id(&self, root: NodeId, item_label: &str) -> Option<(NodeId, String)> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let is_menu_native = self
                .native_components
                .get(&id)
                .is_some_and(|n| n == nsh_core::platform::MENU_BUTTON_COMPONENT);
            if is_menu_native
                && let Some(items) = self
                    .native_props
                    .get(&id)
                    .and_then(|p| p.get("items"))
                    .and_then(JsonValue::as_array)
                && let Some(item_id) = find_label_in_menu_json(items, item_label)
            {
                return Some((id, item_id));
            }
            if let Some(kids) = self.children.get(&id) {
                stack.extend(kids.iter().copied());
            }
        }
        None
    }
}

fn find_label_in_menu_json(items: &[JsonValue], item_label: &str) -> Option<String> {
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("disabled").and_then(JsonValue::as_bool) == Some(true) {
            continue;
        }
        if let Some(sub) = obj.get("items").and_then(JsonValue::as_array)
            && let Some(found) = find_label_in_menu_json(sub, item_label)
        {
            return Some(found);
        }
        if obj.get("label").and_then(JsonValue::as_str) == Some(item_label)
            && let Some(id) = obj.get("id").and_then(JsonValue::as_str)
            && !id.is_empty()
        {
            return Some(id.to_owned());
        }
    }
    None
}

pub(crate) fn phone_env(size: Size<Points>) -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::Ios,
        idiom: nsh_core::platform::Idiom::Phone,
        horizontal_size_class: Some(SizeClass::Compact),
        reduce_motion: true,
        tab_bar: true,
        ..Default::default()
    }
}

pub(crate) fn tablet_env(size: Size<Points>) -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::Ios,
        idiom: nsh_core::platform::Idiom::Pad,
        horizontal_size_class: Some(SizeClass::Regular),
        reduce_motion: true,
        ..Default::default()
    }
}

#[component]
fn TestMobileRoot() -> impl IntoElement {
    let pending = PENDING_TEST_HARNESS
        .with(|cell| cell.borrow_mut().take())
        .expect("pending test harness config");
    let root = crate::mount_mobile_app_with(pending.cfg);
    let state = use_context::<MobileAppState>().expect("MobileAppState context");

    let obs_effect = Arc::clone(&pending.obs);
    let st_effect = state.clone();
    effect(move || {
        let snap = ObservedSnapshot {
            split: st_effect.is_tablet_split(),
            active_tab: st_effect.active_tab.get(),
            filter_sheet_open: st_effect.filter_sheet_open.get(),
            selected_id: st_effect.selected_flow_id.get(),
            detail_section: st_effect.detail_section.get(),
            body_side: st_effect.body_side.get(),
            body_raw_mode: st_effect.body_raw_mode.get(),
            body_search: st_effect.body_search.get(),
            theme_mode: st_effect.appearance.theme_mode.get(),
            replay_open: st_effect.replay_open.get(),
            routes_len: st_effect.routes.with(Vec::len),
            flows_len: st_effect.flows.with(Vec::len),
            mdns_discovering: st_effect.mdns_discovering.get(),
            rules_text: st_effect.rules_text.get(),
            rules_dirty: st_effect.rules_dirty.get(),
            pair_input: st_effect.pair_input.get(),
            pin_pair_open: st_effect.pin_pair_sheet.open.get(),
            pin_pair_draft: st_effect.pin_pair_sheet.draft.get(),
            capturing: st_effect.capturing.get(),
            vpn_disclosure_accepted: st_effect.vpn_disclosure_accepted.get(),
            vpn_disclosure_open: st_effect.vpn_disclosure_open.get(),
            ca_banner_dismissed: st_effect.ca_banner_dismissed.get(),
            ca_guard_open: st_effect.ca_guard_open.get(),
            passthrough_all_tls: st_effect.passthrough_all_tls.get(),
            ca_trust_status: st_effect.ca_state.with(|c| c.trust_status),
            ca_os_trusted: st_effect.ca_state.with(|c| c.os_trusted),
            ca_fingerprint: st_effect.ca_state.with(|c| c.fingerprint_sha256.clone()),
            tls_probe: st_effect.ca_state.with(|c| c.tls_probe.clone()),
            p12_sheet_open: st_effect.p12_sheet_open.get(),
            p12_password: st_effect.p12_password.get(),
            p12_paste_b64: st_effect.p12_paste_b64.get(),
            bypass_mode_only: st_effect.bypass_mode_only.get(),
            bypass_hosts_text: st_effect.bypass_hosts_text.get(),
            system_pinning_bypass: st_effect.system_pinning_bypass.get(),
            bypass_sheet_open: st_effect.bypass_sheet_open.get(),
            bypass_mode_only_draft: st_effect.bypass_sheet.mode_only_draft.get(),
            bypass_hosts_draft: st_effect.bypass_sheet.hosts_draft.get(),
            system_pinning_draft: st_effect.bypass_sheet.system_pinning_draft.get(),
            dns_mode: st_effect.dns_mode.get(),
            block_quic: st_effect.block_quic.get(),
            vpn_memory_pressure: st_effect.vpn_memory_pressure.get(),
            redact_export: st_effect.redact_export.get(),
            quick_rule_open: st_effect.quick_rule.open.get(),
            quick_rule_kind: st_effect.quick_rule.kind.get(),
            quick_rule_mock_sub: st_effect.quick_rule.mock_sub.get(),
            quick_rule_host: st_effect.quick_rule.host.get(),
            quick_rule_path: st_effect.quick_rule.path.get(),
            quick_rule_match_path_too: st_effect.quick_rule.match_path_too.get(),
            quick_rule_preview: st_effect.generated_quick_rule_line(),
            applied_rules_text: st_effect.applied_rules_text.get(),
            app_filter_supported: st_effect.app_filter.supported.get(),
            app_filter_full_list: st_effect.app_filter.full_list.get(),
            app_filter_open: st_effect.app_filter.open.get(),
            app_filter_hide_system: st_effect.app_filter.hide_system.get(),
            app_filter_selected: st_effect.app_filter.selected_packages.get(),
            app_filter_draft: st_effect.app_filter.draft_packages.get(),
            app_filter_search: st_effect.app_filter.search_query.get(),
            app_filter_pkg_input: st_effect.app_filter.package_input.get(),
            app_filter_pkg_error: st_effect.app_filter.package_error.get(),
            ca_guide_supported: st_effect.ca_guide.supported.get(),
            ca_guide_open: st_effect.ca_guide.open.get(),
            ca_guide_allow_root_helper: st_effect.ca_guide.allow_root_ca_helper.get(),
            ca_guide_scope: st_effect.ca_guide.trust_scope.get(),
            ca_guide_helper_info: st_effect.ca_guide.helper_info.get(),
        };
        *obs_effect.lock().expect("obs lock") = snap;
    });

    let q_btn = Rc::clone(&pending.queue);
    let st_btn = state;
    view()
        .size_full()
        .flex_col()
        .child(view().flex_1().min_h(px(0.0)).w_full().child(root))
        .child(
            nsh_base::button()
                .w(px(1.0))
                .h(px(1.0))
                .accessibility_label("__run_test_action")
                .on_press(move || {
                    while let Some(action) = q_btn.borrow_mut().pop_front() {
                        action(&st_btn);
                    }
                }),
        )
}

pub(crate) struct MountedMobile {
    _rt: tokio::runtime::Runtime,
    pub(crate) core: Core<ApproxTextEngine>,
    pub(crate) tree: MobileTree,
    queue: Rc<RefCell<VecDeque<TestAction>>>,
    obs: Arc<Mutex<ObservedSnapshot>>,
    pub(crate) mock: Arc<MockHostBridge>,
}

#[derive(Clone)]
pub(crate) struct ProMountOpts {
    pub(crate) app_filter_supported: Option<bool>,
    pub(crate) distribution_channel: Option<String>,
    pub(crate) license_pubkey: Option<[u8; 32]>,
    pub(crate) commercial_enabled: bool,
}

impl Default for ProMountOpts {
    fn default() -> Self {
        Self {
            app_filter_supported: None,
            distribution_channel: None,
            license_pubkey: None,
            commercial_enabled: zniff_core::license::is_commercial_build(),
        }
    }
}

impl MountedMobile {
    pub(crate) fn mount(dir: &UiTempDir, env: nsh_core::element::Environment) -> Self {
        Self::mount_with_host(
            dir,
            env,
            Some(Lang::En),
            ThemeMode::Light,
            MockHostBridge::new(),
            None,
        )
    }

    pub(crate) fn mount_restored(dir: &UiTempDir, env: nsh_core::element::Environment) -> Self {
        Self::mount_with_host(
            dir,
            env,
            None,
            ThemeMode::System,
            MockHostBridge::new(),
            None,
        )
    }

    pub(crate) fn mount_with_host(
        dir: &UiTempDir,
        env: nsh_core::element::Environment,
        lang: Option<Lang>,
        theme_mode: ThemeMode,
        mock: Arc<MockHostBridge>,
        app_filter_supported: Option<bool>,
    ) -> Self {
        Self::mount_with_pro(
            dir,
            env,
            lang,
            theme_mode,
            mock,
            ProMountOpts {
                app_filter_supported,
                ..Default::default()
            },
        )
    }

    pub(crate) fn mount_with_pro(
        dir: &UiTempDir,
        env: nsh_core::element::Environment,
        lang: Option<Lang>,
        theme_mode: ThemeMode,
        mock: Arc<MockHostBridge>,
        opts: ProMountOpts,
    ) -> Self {
        let queue = Rc::new(RefCell::new(VecDeque::new()));
        let obs = Arc::new(Mutex::new(ObservedSnapshot::default()));
        let cfg = MobileLaunchConfig {
            ring_dir: dir.0.join("ring"),
            ca_dir: dir.0.join("ca"),
            lang,
            theme_mode,
            host: mock.clone(),
            app_filter_supported: opts.app_filter_supported,
            distribution_channel: opts.distribution_channel,
            license_pubkey: opts.license_pubkey,
            commercial_enabled: opts.commercial_enabled,
        };
        PENDING_TEST_HARNESS.with(|cell| {
            *cell.borrow_mut() = Some(PendingTestHarness {
                cfg,
                queue: Rc::clone(&queue),
                obs: Arc::clone(&obs),
            });
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio test rt");
        let mut core = Core::new(ApproxTextEngine, env.window);
        core.set_task_runtime(rt.handle().clone());
        let mut registry = Registry::new();
        register_components(&mut registry);
        registry.register::<TestMobileRoot>();
        let mut sets: Vec<Registry> = nsh_core::runtime::registries().to_vec();
        sets.push(registry);
        core.set_components(Registry::merged(&sets));
        core.set_environment(env);
        for op in [
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<TestMobileRoot>().into()),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ] {
            core.apply(op).expect("mount root");
        }
        let mut tree = MobileTree::default();
        tree.pump(&mut core);
        Self {
            _rt: rt,
            core,
            tree,
            queue,
            obs,
            mock,
        }
    }

    pub(crate) fn run_on_state(&mut self, f: impl FnOnce(&MobileAppState) + 'static) {
        self.queue.borrow_mut().push_back(Box::new(f));
        assert!(
            self.tree.press_label(&mut self.core, "__run_test_action"),
            "test action runner button missing"
        );
    }

    pub(crate) fn snap(&self) -> ObservedSnapshot {
        self.obs.lock().expect("obs").clone()
    }
}
