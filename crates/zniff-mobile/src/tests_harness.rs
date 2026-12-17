use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::prelude::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Op, PressEvent, Prop,
    ROOT_ID, Tag, ViewKind,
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
    pub(crate) body_search: String,
    pub(crate) theme_mode: ThemeMode,
    pub(crate) replay_open: bool,
    pub(crate) routes_len: usize,
    pub(crate) flows_len: usize,
    pub(crate) clear_armed: bool,
    pub(crate) rules_text: String,
    pub(crate) pair_input: String,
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
    labels: HashMap<NodeId, Option<String>>,
    kinds: HashMap<NodeId, ViewKind>,
}

impl MobileTree {
    pub(crate) fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        let mut evs = Vec::new();
        for _ in 0..16 {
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
                            self.labels.remove(id);
                            self.kinds.remove(id);
                        }
                        MountItem::Frame { id, frame } => {
                            self.frames.insert(*id, *frame);
                        }
                        MountItem::Text { id, text, .. } => {
                            self.texts.insert(*id, text.text.clone());
                        }
                        MountItem::ViewProps { id, props } => {
                            self.labels.insert(
                                *id,
                                props.accessibility.label.as_deref().map(str::to_string),
                            );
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

    pub(crate) fn has_text_containing(&self, needle: &str) -> bool {
        self.live_texts().iter().any(|t| t.contains(needle))
    }

    pub(crate) fn press_text(&mut self, core: &mut Core<ApproxTextEngine>, exact: &str) -> bool {
        let Some(text_id) = self
            .live_ids()
            .into_iter()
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
            body_search: st_effect.body_search.get(),
            theme_mode: st_effect.appearance.theme_mode.get(),
            replay_open: st_effect.replay_open.get(),
            routes_len: st_effect.routes.with(Vec::len),
            flows_len: st_effect.flows.with(Vec::len),
            clear_armed: st_effect.clear_confirm_armed.get(),
            rules_text: st_effect.rules_text.get(),
            pair_input: st_effect.pair_input.get(),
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
    pub(crate) core: Core<ApproxTextEngine>,
    pub(crate) tree: MobileTree,
    queue: Rc<RefCell<VecDeque<TestAction>>>,
    obs: Arc<Mutex<ObservedSnapshot>>,
    pub(crate) mock: Arc<MockHostBridge>,
}

impl MountedMobile {
    pub(crate) fn mount(dir: &UiTempDir, env: nsh_core::element::Environment) -> Self {
        let mock = MockHostBridge::new();
        let queue = Rc::new(RefCell::new(VecDeque::new()));
        let obs = Arc::new(Mutex::new(ObservedSnapshot::default()));
        let cfg = MobileLaunchConfig {
            ring_dir: dir.0.join("ring"),
            ca_dir: dir.0.join("ca"),
            lang: Some(Lang::En),
            theme_mode: ThemeMode::Light,
            host: mock.clone(),
        };
        PENDING_TEST_HARNESS.with(|cell| {
            *cell.borrow_mut() = Some(PendingTestHarness {
                cfg,
                queue: Rc::clone(&queue),
                obs: Arc::clone(&obs),
            });
        });
        let mut core = Core::new(ApproxTextEngine, env.window);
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
