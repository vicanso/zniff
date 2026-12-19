#![cfg(test)]
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use nsh_core::prelude::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Op, Point, PressEvent,
    Prop, ROOT_ID, Tag, ViewKind,
};
use zniff_core::{config, i18n::Lang};

use crate::appearance::{AppearancePrefs, provide_appearance_prefs};
use crate::filter_autocomplete::FilterSuggestionsCatalog;
use crate::font::provide_mono_font;

#[derive(Default)]
pub struct HeadlessTree {
    pub kinds: HashMap<NodeId, ViewKind>,
    pub parent: HashMap<NodeId, NodeId>,
    pub children: HashMap<NodeId, Vec<NodeId>>,
    pub frames: HashMap<NodeId, Bounds<Points>>,
    pub texts: HashMap<NodeId, String>,
    pub placeholders: HashMap<NodeId, String>,
    pub pressed: HashMap<NodeId, Option<nsh_core::Checked>>,
    pub roles: HashMap<NodeId, AccessibilityRole>,
    pub labels: HashMap<NodeId, Option<String>>,
    pub hit_slops: HashMap<NodeId, EdgeInsets>,
    pub elements_hidden: HashMap<NodeId, bool>,
    pub events: HashMap<NodeId, nsh_core::EventMask>,
    pub keymap: Option<Arc<nsh_core::keymap::Keymap>>,
}

impl HeadlessTree {
    pub fn pump(&mut self, core: &mut Core<ApproxTextEngine>) -> bool {
        let mut any_commit = false;
        let mut evs = Vec::new();
        let mut scroll_echoes = Vec::new();
        for _ in 0..16 {
            scroll_echoes.clear();
            let batch = core.commit();
            if let Some(b) = &batch {
                any_commit = true;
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
                            match before.and_then(|b| list.iter().position(|c| *c == b)) {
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
                            self.kinds.remove(id);
                            self.frames.remove(id);
                            self.texts.remove(id);
                            self.placeholders.remove(id);
                            self.pressed.remove(id);
                            self.roles.remove(id);
                            self.labels.remove(id);
                            self.hit_slops.remove(id);
                            self.elements_hidden.remove(id);
                            self.events.remove(id);
                        }
                        MountItem::Frame { id, frame } => {
                            self.frames.insert(*id, *frame);
                        }
                        MountItem::Text { id, text, .. } => {
                            self.texts.insert(*id, text.text.clone());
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
                            self.hit_slops.insert(*id, props.hit_slop);
                            self.elements_hidden.insert(*id, props.accessibility.hidden);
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
                        MountItem::Keymap(km) => {
                            self.keymap = Some(km.clone());
                        }
                        _ => {}
                    }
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
            if batch.is_none() && !any {
                break;
            }
        }
        any_commit
    }

    pub fn collect_live_texts(&self, root: NodeId) -> Vec<String> {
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

    pub fn abs_frame(&self, id: NodeId) -> Bounds<Points> {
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

    /// Returns the laid-out bounds extended by any configured `hit_slop`.
    pub fn effective_touch_size(&self, id: NodeId) -> Size<Points> {
        let base = self.abs_frame(id).size;
        let slop = self.hit_slops.get(&id).copied().unwrap_or_default();
        Size::new(
            Points(base.width.0 + slop.left.0 + slop.right.0),
            Points(base.height.0 + slop.top.0 + slop.bottom.0),
        )
    }

    pub fn has_text(&self, needle: &str) -> bool {
        self.collect_live_texts(ROOT_ID).iter().any(|t| t == needle)
    }

    pub fn has_text_containing(&self, needle: &str) -> bool {
        self.collect_live_texts(ROOT_ID)
            .iter()
            .any(|t| t.contains(needle))
    }

    pub fn live_node_ids(&self) -> Vec<NodeId> {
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

    pub fn press_text(&mut self, core: &mut Core<ApproxTextEngine>, exact: &str) -> bool {
        let target = self
            .live_node_ids()
            .into_iter()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact));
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

    pub fn press_label(&mut self, core: &mut Core<ApproxTextEngine>, exact: &str) -> bool {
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

    pub fn node_id_by_label(&self, label: &str) -> NodeId {
        self.live_node_ids()
            .into_iter()
            .find(|id| self.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
            .unwrap_or_else(|| panic!("missing node with label {label:?}"))
    }

    pub fn node_id_by_text_parent(&self, exact: &str) -> NodeId {
        let text_id = self
            .live_node_ids()
            .into_iter()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact))
            .unwrap_or_else(|| panic!("missing node with text {exact:?}"));
        self.parent[&text_id]
    }
}

pub fn desktop_env(size: Size<Points>) -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::MacOs,
        idiom: nsh_core::platform::Idiom::Desktop,
        reduce_motion: true,
        ..Default::default()
    }
}

pub fn ios_phone_env(size: Size<Points>) -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::Ios,
        idiom: nsh_core::platform::Idiom::Phone,
        reduce_motion: true,
        ..Default::default()
    }
}

pub fn android_phone_env(size: Size<Points>) -> nsh_core::element::Environment {
    nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::Android,
        idiom: nsh_core::platform::Idiom::Phone,
        reduce_motion: true,
        ..Default::default()
    }
}

pub fn init_core<C: Component + 'static>(size: Size<Points>) -> Core<ApproxTextEngine> {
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

pub fn mount_env<C: Component + 'static>(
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

pub fn mount_desktop<C: Component + 'static>(
    size: Size<Points>,
) -> (Core<ApproxTextEngine>, HeadlessTree) {
    mount_env::<C>(size, Some(desktop_env(size)))
}

pub fn provide_base_contexts(lang: Lang) -> (AppearancePrefs, Signal<FilterSuggestionsCatalog>) {
    provide_context(signal(Some(lang)));
    provide_mono_font(false);
    let appearance = provide_appearance_prefs(config::ThemeMode::System, 100, false);
    let catalog = signal(FilterSuggestionsCatalog::default());
    provide_context(catalog);
    (appearance, catalog)
}
