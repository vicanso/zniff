//! Headless UI regression tests for NSH 0.12 component upgrades.

use super::tests_v05::{make_controls, make_shown, provide_base_contexts};
use super::*;

use std::collections::HashMap;

use nsh_core::{
    ApproxTextEngine, Color, Core, EventKind, EventPayload, MountItem, NodeId, Op, Point,
    PressEvent, Prop, ROOT_ID, Tag, TextSpan, ViewKind,
};

#[derive(Default)]
struct EditorProbeTree {
    kinds: HashMap<NodeId, ViewKind>,
    parent: HashMap<NodeId, NodeId>,
    children: HashMap<NodeId, Vec<NodeId>>,
    frames: HashMap<NodeId, Bounds<Points>>,
    scroll_contents: HashMap<NodeId, Size<Points>>,
    texts: HashMap<NodeId, String>,
    text_spans: HashMap<NodeId, Vec<TextSpan>>,
    labels: HashMap<NodeId, Option<String>>,
}

impl EditorProbeTree {
    fn apply_item(&mut self, item: &MountItem) {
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
                self.scroll_contents.remove(id);
                self.texts.remove(id);
                self.text_spans.remove(id);
                self.labels.remove(id);
            }
            MountItem::Frame { id, frame } => {
                self.frames.insert(*id, *frame);
            }
            MountItem::ScrollContent { id, size } => {
                self.scroll_contents.insert(*id, *size);
            }
            MountItem::Text { id, text, .. } => {
                self.texts.insert(*id, text.text.clone());
                self.text_spans.insert(*id, text.spans.clone());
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

    fn pump_sync(&mut self, core: &mut Core<ApproxTextEngine>) {
        let mut evs = Vec::new();
        let mut scroll_echoes = Vec::new();
        for _ in 0..16 {
            scroll_echoes.clear();
            core.run_component_tasks();
            let batch = core.commit();
            if let Some(b) = &batch {
                for item in &b.items {
                    if let MountItem::Command {
                        id,
                        command: nsh_core::Command::ScrollTo { x, y, .. },
                    } = item
                    {
                        scroll_echoes.push((*id, Point { x: *x, y: *y }));
                    }
                    self.apply_item(item);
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
    }

    async fn pump_async(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..12 {
            self.pump_sync(core);
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.pump_sync(core);
    }

    fn live_ids(&self) -> Vec<NodeId> {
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

    fn live_texts(&self) -> Vec<String> {
        self.live_ids()
            .into_iter()
            .filter_map(|id| self.texts.get(&id).cloned())
            .collect()
    }

    fn has_text(&self, exact: &str) -> bool {
        self.live_texts().iter().any(|t| t == exact)
    }

    fn has_text_containing(&self, needle: &str) -> bool {
        self.live_texts().iter().any(|t| t.contains(needle))
    }

    fn color_for_text(&self, exact: &str) -> Option<Color> {
        self.live_ids().into_iter().find_map(|id| {
            let line = self.texts.get(&id)?;
            let byte_start = line.find(exact)?;
            let u16_start = line[..byte_start].encode_utf16().count() as u32;
            let u16_end = u16_start + exact.encode_utf16().count() as u32;
            self.text_spans.get(&id)?.iter().find_map(|sp| {
                (sp.start <= u16_start && sp.end >= u16_end).then_some(sp.style.color)
            })
        })
    }

    fn first_editor_scroll_metrics(&self) -> (f32, f32) {
        self.live_ids()
            .into_iter()
            .find_map(|id| {
                (self.kinds.get(&id) == Some(&ViewKind::Scroll))
                    .then(|| (self.frames.get(&id), self.scroll_contents.get(&id)))
                    .and_then(|(f, c)| Some((f?.size.height.0, c?.height.0)))
            })
            .expect("missing editor Scroll node")
    }

    fn label_frame_height(&self, label: &str) -> f32 {
        let id = self
            .live_ids()
            .into_iter()
            .find(|id| self.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
            .unwrap_or_else(|| panic!("missing node labeled `{label}`"));
        self.frames[&id].size.height.0
    }

    async fn set_search_input(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        label: &str,
        value: &str,
        seq: u32,
    ) {
        let input_id = self
            .live_ids()
            .into_iter()
            .find(|id| {
                self.kinds.get(id) == Some(&ViewKind::Input)
                    && self.labels.get(id).and_then(|l| l.as_deref()) == Some(label)
            })
            .unwrap_or_else(|| panic!("missing Input `{label}`"));
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: value.into(),
                count: seq,
            },
        );
        self.pump_async(core).await;
    }

    async fn press_label(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
        let target = self
            .live_ids()
            .into_iter()
            .find(|id| self.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
            .unwrap_or_else(|| panic!("missing node labeled `{label}`"));
        core.component_event(
            target,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.pump_async(core).await;
    }
}

async fn mount_editor_harness<C: Component + 'static>(
    size: Size<Points>,
) -> (Core<ApproxTextEngine>, EditorProbeTree) {
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(tokio::runtime::Handle::current());
    let mut registry = Registry::new();
    registry.register::<C>();
    let mut sets: Vec<Registry> = nsh_core::runtime::registries().to_vec();
    sets.push(registry);
    core.set_components(Registry::merged(&sets));
    core.set_environment(nsh_core::element::Environment {
        window: size,
        os: nsh_core::platform::Os::MacOs,
        idiom: nsh_core::platform::Idiom::Desktop,
        reduce_motion: true,
        ..Default::default()
    });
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
        core.apply(op).expect("apply harness op");
    }
    let mut tree = EditorProbeTree::default();
    tree.pump_async(&mut core).await;
    (core, tree)
}

const JSON_FLOW_A: &str = concat!(
    "{\n",
    "  \"service\": \"gateway\",\n",
    "  \"primary\": \"api.vicanso.dev\",\n",
    "  \"port\": 8443,\n",
    "  \"retries\": 3,\n",
    "  \"tls\": true,\n",
    "  \"fallback\": \"auth.vicanso.dev\",\n",
    "  \"region\": \"us-east\",\n",
    "  \"ok\": true\n",
    "}"
);

const JSON_FLOW_A_UPDATED: &str = concat!(
    "{\n",
    "  \"service\": \"gateway\",\n",
    "  \"beta\": 1,\n",
    "  \"gamma\": 2,\n",
    "  \"primary\": \"api.vicanso.dev\",\n",
    "  \"fallback\": \"auth.vicanso.dev\"\n",
    "}"
);

const JSON_FLOW_B: &str = concat!(
    "{\n",
    "  \"service\": \"edge\",\n",
    "  \"primary\": \"cdn.vicanso.dev\",\n",
    "  \"port\": 443\n",
    "}"
);

#[component]
fn FilteredBodyHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let controls = make_controls("nsh012-filtered-body");
    let selected = signal(Some(1_u64));
    let body = signal(JSON_FLOW_A.to_string());
    let code = signal("json".to_string());
    let search = signal(String::new());
    let reset_key = computed(move || (selected.get(), 0usize));
    let editor_ref = component_ref::<Editor>();
    let shown = make_shown("https://api.vicanso.dev/v1", Some(200), "");
    let pane_width = shown.pane_width;
    let hex = signal(Vec::<u8>::new());
    let note = signal(String::new());
    let doc = signal(None);
    let form = signal(Vec::new());
    let folded = signal(0u8);
    let loading = signal(false);
    let json = signal(None);
    let tree_flag = signal(false);

    view()
        .w(px(720.0))
        .h(px(640.0))
        .flex_col()
        .gap_2()
        .child(zniff_ui::body_search::body_search_view(
            zniff_ui::body_search::BodySearchSignals {
                search,
                body,
                hex,
                form,
                json,
                tree_flag,
                pane_width,
            },
            || false,
            computed(|| false),
            || {},
        ))
        .child(view().label("UPDATE_SAME_FLOW").on_press(move || {
            body.set(JSON_FLOW_A_UPDATED.to_string());
        }))
        .child(view().label("SWITCH_TO_FLOW_B").on_press(move || {
            selected.set(Some(2));
            search.set(String::new());
            body.set(JSON_FLOW_B.to_string());
        }))
        .child(super::body_section(
            "响应正文",
            "Response Body",
            body,
            hex,
            note,
            code,
            doc,
            form,
            search,
            true,
            shown,
            controls,
            selected,
            signal(None),
            folded,
            FOLD_RES_BODY,
            loading,
        ))
        .child(super::code_body_with_ref(
            body, code, search, reset_key, editor_ref,
        ))
}

#[tokio::test]
async fn filtered_code_body_keeps_clean_syntax_highlighting_and_original_line_numbers() {
    let (mut core, mut tree) =
        mount_editor_harness::<FilteredBodyHarness>(Size::new(px(720.0), px(640.0))).await;

    // 1. Unfiltered state shows full line numbers 1..10 and JSON syntax token spans.
    assert!(tree.has_text("1"));
    assert!(tree.has_text("3"));
    assert!(tree.has_text("7"));
    assert!(tree.has_text("10"));
    let unfiltered_str_color = tree.color_for_text("\"api.vicanso.dev\"");
    let unfiltered_key_color = tree.color_for_text("\"primary\"");
    assert!(
        unfiltered_str_color.is_some() && unfiltered_key_color.is_some(),
        "JSON highlighter must emit distinct token spans before filtering"
    );
    assert_ne!(unfiltered_str_color, unfiltered_key_color);

    // 2. Filtering via Search input keeps clean prefix-free lines, original line numbers, and JSON highlighting.
    tree.set_search_input(&mut core, "Search body", "vicanso.dev", 1)
        .await;
    assert!(!tree.has_text_containing("[L"));
    assert!(tree.has_text("3"));
    assert!(tree.has_text("7"));
    assert!(!tree.has_text("1"));
    assert!(!tree.has_text("2"));
    assert_eq!(
        tree.color_for_text("\"api.vicanso.dev\""),
        unfiltered_str_color,
        "filtered code body must preserve JSON syntax highlighting instead of degrading to plaintext"
    );
    assert_eq!(tree.color_for_text("\"primary\""), unfiltered_key_color);

    // 3. Updating query narrows displayed line numbers from [3, 7] to [7].
    tree.set_search_input(&mut core, "Search body", "auth.vicanso", 2)
        .await;
    assert!(tree.has_text("7"));
    assert!(!tree.has_text("3"));
    assert!(!tree.has_text("1"));
    assert_eq!(
        tree.color_for_text("\"auth.vicanso.dev\""),
        unfiltered_str_color
    );

    // 4. Same-flow A -> A' body update recomputes filtered line numbers accurately ([7] -> [6]).
    tree.press_label(&mut core, "UPDATE_SAME_FLOW").await;
    assert!(tree.has_text("6"));
    assert!(!tree.has_text("7"));

    // 5. Zero-match query shows empty-state card in body_section and emits NO bogus "1" line number.
    tree.set_search_input(&mut core, "Search body", "missing.vicanso.dev", 3)
        .await;
    assert!(tree.has_text("No matching lines in body"));
    assert!(
        !tree.has_text("1"),
        "0-match editor state must hide gutter line numbers instead of showing bogus line 1"
    );

    // 6. Clearing search via clear button restores full JSON and 1..N gutter line numbers.
    tree.press_label(&mut core, "Clear search").await;
    assert!(!tree.has_text("No matching lines in body"));
    assert!(tree.has_text("1"));
    assert!(tree.has_text("6"));

    // 7. Switching A -> B resets body & filters cleanly on new flow JSON.
    tree.press_label(&mut core, "SWITCH_TO_FLOW_B").await;
    assert!(tree.has_text("1"));
    assert!(tree.has_text("3"));
    assert!(!tree.has_text("6"));
    tree.set_search_input(&mut core, "Search body", "cdn.vicanso", 4)
        .await;
    assert!(tree.has_text("3"));
    assert!(!tree.has_text("1"));
    assert_eq!(
        tree.color_for_text("\"cdn.vicanso.dev\""),
        unfiltered_str_color
    );
}

fn numbered_json_lines(count: usize) -> String {
    let body = (0..count)
        .map(|i| format!("  \"host_{i}\": \"api-{i}.vicanso.dev\""))
        .collect::<Vec<_>>()
        .join(",\n");
    format!("{{\n{body}\n}}")
}

#[component]
fn CodeBodyIntrinsicHeightHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let body = signal(r#"{"host":"api.vicanso.dev"}"#.to_string());
    let code = signal("json".to_string());
    let search = signal(String::new());
    let box_w = signal(520.0_f32);
    let reset_key = computed(|| (Some(1_u64), 0usize));

    view()
        .w(px(640.0))
        .h(px(640.0))
        .flex_col()
        .gap_2()
        .child(
            view()
                .w(move || px(box_w.get()))
                .label("CODE_WRAPPER")
                .child(super::code_body(body, code, search, reset_key)),
        )
        .child(view().label("SET_FIVE_LINES").on_press(move || {
            body.set(numbered_json_lines(3));
        }))
        .child(view().label("SET_FORTY_LINES").on_press(move || {
            body.set(numbered_json_lines(38));
        }))
        .child(view().label("SET_ONE_SHORT").on_press(move || {
            body.set(r#"{"host":"edge.vicanso.dev"}"#.to_string());
        }))
        .child(view().label("SET_LONG_SINGLE_NARROW").on_press(move || {
            box_w.set(180.0);
            body.set(
                "https://api.vicanso.dev/v1/services/orders/items/detail/metadata?region=ap-east-1&format=json&trace=enabled"
                    .to_string(),
            );
        }))
}

#[tokio::test]
async fn code_body_min_rows_max_rows_grows_wraps_caps_and_resizes_across_transitions() {
    let (mut core, mut tree) =
        mount_editor_harness::<CodeBodyIntrinsicHeightHarness>(Size::new(px(640.0), px(640.0)))
            .await;

    // 1. Single-line body uses min_rows(1) = 18pt.
    assert_eq!(tree.label_frame_height("CODE_WRAPPER"), 18.0);

    // 2. Multi-line body grows naturally to 5 * 18pt = 90pt.
    tree.press_label(&mut core, "SET_FIVE_LINES").await;
    assert_eq!(tree.label_frame_height("CODE_WRAPPER"), 90.0);

    // 3. Long 40-line body caps at max_rows(BODY_LINES = 15) = 270pt and overflows internal scroll.
    tree.press_label(&mut core, "SET_FORTY_LINES").await;
    assert_eq!(
        tree.label_frame_height("CODE_WRAPPER"),
        BODY_LINES as f32 * 18.0
    );
    let (frame_h, content_h) = tree.first_editor_scroll_metrics();
    assert_eq!(frame_h, BODY_LINES as f32 * 18.0);
    assert!(
        content_h > frame_h,
        "capped code_body must overflow vertically: content={content_h}, frame={frame_h}"
    );

    // 4. Transition back to 1-line shrinks immediately with zero stale cached height.
    tree.press_label(&mut core, "SET_ONE_SHORT").await;
    assert_eq!(tree.label_frame_height("CODE_WRAPPER"), 18.0);

    // 5. Long single-line URL in a narrowed container wraps natively and grows past 18pt.
    tree.press_label(&mut core, "SET_LONG_SINGLE_NARROW").await;
    let wrapped_h = tree.label_frame_height("CODE_WRAPPER");
    assert!(
        wrapped_h > 18.0,
        "wrapped single line must grow past 1 row without manual width estimation, got {wrapped_h}"
    );
}

#[component]
fn PreviewCodeIntrinsicHeightHarness() -> impl IntoElement {
    use crate::script_spec::{HookViewAction, PreviewCardNode};

    provide_base_contexts(Lang::En);
    let snippet = signal("export const host = 'api.vicanso.dev';".to_string());

    view()
        .w(px(640.0))
        .h(px(720.0))
        .flex_col()
        .gap_2()
        .child(
            view()
                .w(px(520.0))
                .label("PREVIEW_CODE_HOST")
                .child(dynamic(move || {
                    super::preview_cards::render_card_node(
                        PreviewCardNode::Code {
                            language: Some("tsx".to_string()),
                            code: snippet.get(),
                            action: HookViewAction::default(),
                        },
                        &super::preview_cards::InspectActionCtx::default(),
                    )
                })),
        )
        .child(view().label("PREVIEW_SIX").on_press(move || {
            snippet.set(
                (1..=6)
                    .map(|i| format!("export const k{i} = 'v{i}.vicanso.dev';"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }))
        .child(view().label("PREVIEW_THIRTY_FIVE").on_press(move || {
            snippet.set(
                (1..=35)
                    .map(|i| format!("export const k{i} = 'v{i}.vicanso.dev';"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }))
        .child(view().label("PREVIEW_TWO").on_press(move || {
            snippet.set("const a = 'api.vicanso.dev';\nconst b = 'cdn.vicanso.dev';".into());
        }))
}

#[tokio::test]
async fn preview_cards_code_node_uses_intrinsic_min_rows_max_rows_bounds() {
    let (mut core, mut tree) =
        mount_editor_harness::<PreviewCodeIntrinsicHeightHarness>(Size::new(px(640.0), px(720.0)))
            .await;

    let (h1, c1) = tree.first_editor_scroll_metrics();
    assert_eq!(h1, 18.0);
    assert!(c1 <= 18.5);

    tree.press_label(&mut core, "PREVIEW_SIX").await;
    let (h6, _) = tree.first_editor_scroll_metrics();
    assert_eq!(h6, 6.0 * 18.0);

    // 35 lines > INSPECT_CODE_MAX_LINES (22): caps at 22 * 18 = 396pt and scrolls internally.
    tree.press_label(&mut core, "PREVIEW_THIRTY_FIVE").await;
    let (h35, c35) = tree.first_editor_scroll_metrics();
    assert_eq!(h35, 22.0 * 18.0);
    assert!(
        c35 > h35,
        "preview code editor must scroll internally past 22 rows: content={c35}, frame={h35}"
    );

    tree.press_label(&mut core, "PREVIEW_TWO").await;
    let (h2, _) = tree.first_editor_scroll_metrics();
    assert_eq!(h2, 2.0 * 18.0);
}
