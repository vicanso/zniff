#[allow(unused_imports)]
use super::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

pub(crate) const JSON_ROOT_ID: &str = "$";
pub(crate) const MAX_JSON_TREE_NODES: usize = 20_000;
const TREE_ROW_H: f32 = 22.0;
const MAX_TREE_ROWS: usize = 13;
const TREE_CHROME: f32 = 12.0;
const TREE_BAR_H: f32 = 26.0;
const MAX_PREVIEW_CHARS: usize = 320;
const TRUNCATED_PREFIX: &str = "__truncated:";

#[derive(Clone)]
pub(crate) struct JsonBody {
    pub(crate) flow_id: u64,
    pub(crate) body_hash: u64,
    pub(crate) value: Arc<serde_json::Value>,
}

impl PartialEq for JsonBody {
    fn eq(&self, other: &Self) -> bool {
        self.flow_id == other.flow_id
            && self.body_hash == other.body_hash
            && Arc::ptr_eq(&self.value, &other.value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JsonNodeKind {
    Object(usize),
    Array(usize),
    EmptyObject,
    EmptyArray,
    Str,
    Num,
    Literal,
    Truncated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JsonNodeMeta {
    pub(crate) key: SharedString,
    pub(crate) is_index: bool,
    pub(crate) kind: JsonNodeKind,
    pub(crate) preview: SharedString,
}

pub(crate) struct JsonTreeView {
    pub(crate) items: Vec<TreeItem>,
    pub(crate) meta: HashMap<SharedString, JsonNodeMeta>,
    pub(crate) auto_expand_ids: Vec<SharedString>,
}

#[derive(Clone)]
struct TreeViewArc(Arc<JsonTreeView>);

impl PartialEq for TreeViewArc {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

struct BuildCtx {
    meta: HashMap<SharedString, JsonNodeMeta>,
    auto_expand_ids: Vec<SharedString>,
    remaining: usize,
}

#[derive(Clone, Copy)]
struct TreeState {
    langs: Signal<Option<Lang>>,
    json: Signal<Option<JsonBody>>,
    search: Signal<String>,
    user_expanded: Signal<Vec<SharedString>>,
    search_expanded: Signal<Option<(String, Vec<SharedString>)>>,
    selected_node: Signal<Option<SharedString>>,
    tree_view: Memo<TreeViewArc>,
    is_empty: Memo<bool>,
    effective_expanded: Memo<Vec<SharedString>>,
}

pub(crate) fn update_json_body_signal(
    sig: Signal<Option<JsonBody>>,
    flow_id: u64,
    content_type: Option<&str>,
    body: &[u8],
    skip: bool,
) {
    if skip || body.is_empty() {
        if sig.with_untracked(Option::is_some) {
            sig.set(None);
        }
        return;
    }
    let mut hasher = DefaultHasher::new();
    content_type.hash(&mut hasher);
    body.hash(&mut hasher);
    let body_hash = hasher.finish();
    let unchanged = sig.with_untracked(|prev| {
        prev.as_ref()
            .is_some_and(|p| p.flow_id == flow_id && p.body_hash == body_hash)
    });
    if unchanged {
        return;
    }
    sig.set(
        present::parse_json_body(content_type, body).map(|value| JsonBody {
            flow_id,
            body_hash,
            value: Arc::new(value),
        }),
    );
}

fn escape_json_pointer(token: &str) -> String {
    if !token.contains(['~', '/']) {
        return token.to_string();
    }
    token.replace('~', "~0").replace('/', "~1")
}

pub(crate) fn copy_json_node_value(root: &serde_json::Value, id: &str) -> Option<String> {
    if id.starts_with(TRUNCATED_PREFIX) {
        return None;
    }
    let target = root.pointer(id.strip_prefix(JSON_ROOT_ID)?)?;
    match target {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(_) | serde_json::Value::Bool(_) | serde_json::Value::Null => {
            Some(target.to_string())
        }
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            serde_json::to_string_pretty(target).ok()
        }
    }
}

fn format_string_preview(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len().min(MAX_PREVIEW_CHARS) + 4);
    out.push('"');
    for (count, ch) in s.chars().enumerate() {
        if count >= MAX_PREVIEW_CHARS {
            out.push('…');
            break;
        }
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn scalar_kind_and_preview(val: &serde_json::Value) -> (JsonNodeKind, SharedString) {
    match val {
        serde_json::Value::String(s) => (JsonNodeKind::Str, format_string_preview(s).into()),
        serde_json::Value::Number(n) => (JsonNodeKind::Num, n.to_string().into()),
        serde_json::Value::Bool(b) => (
            JsonNodeKind::Literal,
            if *b { "true" } else { "false" }.into(),
        ),
        serde_json::Value::Null => (JsonNodeKind::Literal, "null".into()),
        serde_json::Value::Object(_) => (JsonNodeKind::EmptyObject, "{}".into()),
        serde_json::Value::Array(_) => (JsonNodeKind::EmptyArray, "[]".into()),
    }
}

fn container_kind(val: &serde_json::Value) -> Option<(JsonNodeKind, usize)> {
    match val {
        serde_json::Value::Object(m) if !m.is_empty() => {
            Some((JsonNodeKind::Object(m.len()), m.len()))
        }
        serde_json::Value::Array(a) if !a.is_empty() => {
            Some((JsonNodeKind::Array(a.len()), a.len()))
        }
        _ => None,
    }
}

fn for_each_child(
    parent_id: &str,
    val: &serde_json::Value,
    mut visit: impl FnMut(String, String, bool, &serde_json::Value) -> bool,
) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if !visit(
                    format!("{parent_id}/{}", escape_json_pointer(k)),
                    k.clone(),
                    false,
                    child,
                ) {
                    break;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for (idx, child) in arr.iter().enumerate() {
                if !visit(
                    format!("{parent_id}/{idx}"),
                    format!("[{idx}]"),
                    true,
                    child,
                ) {
                    break;
                }
            }
        }
        _ => {}
    }
}

impl BuildCtx {
    fn record(
        &mut self,
        id: &str,
        key: &str,
        is_index: bool,
        kind: JsonNodeKind,
        preview: SharedString,
    ) -> SharedString {
        let id_s = SharedString::from(id.to_owned());
        let meta = JsonNodeMeta {
            key: SharedString::from(key.to_owned()),
            is_index,
            kind,
            preview,
        };
        self.meta.insert(id_s.clone(), meta);
        id_s
    }

    fn truncated_item(&mut self, parent_id: &str) -> TreeItem {
        let id = self.record(
            &format!("{TRUNCATED_PREFIX}{parent_id}"),
            "",
            false,
            JsonNodeKind::Truncated,
            Default::default(),
        );
        TreeItem::new(id, "…").disabled(true)
    }

    fn finish_leaf(
        &mut self,
        id: &str,
        key: &str,
        is_index: bool,
        val: &serde_json::Value,
    ) -> TreeItem {
        self.remaining -= 1;
        let (kind, preview) = scalar_kind_and_preview(val);
        let id_s = self.record(id, key, is_index, kind, preview.clone());
        TreeItem::new(id_s, format!("{key}: {preview}"))
    }

    fn unfiltered_children(&mut self, parent_id: &str, val: &serde_json::Value) -> Vec<TreeItem> {
        let mut children = Vec::new();
        for_each_child(parent_id, val, |child_id, key, is_index, child| {
            if self.remaining == 0 {
                children.push(self.truncated_item(parent_id));
                return false;
            }
            if let Some(item) = self.build_node(child_id, key, is_index, child, "") {
                children.push(item);
            }
            true
        });
        children
    }

    fn filtered_children(
        &mut self,
        parent_id: &str,
        val: &serde_json::Value,
        q_lower: &str,
    ) -> Vec<TreeItem> {
        let mut children = Vec::new();
        let mut truncated = false;
        for_each_child(parent_id, val, |child_id, key, is_index, child| {
            if let Some(item) = self.build_node(child_id, key.clone(), is_index, child, q_lower) {
                children.push(item);
            } else if self.remaining == 0
                && !truncated
                && walk_matches(&key, child, q_lower, &mut 0, true)
            {
                truncated = true;
            }
            true
        });
        if truncated {
            children.push(self.truncated_item(parent_id));
        }
        children
    }

    fn build_node(
        &mut self,
        id: String,
        key: String,
        is_index: bool,
        val: &serde_json::Value,
        q_lower: &str,
    ) -> Option<TreeItem> {
        let filtering = !q_lower.is_empty();
        let self_matches = !filtering || node_self_matches(&key, val, q_lower);
        let Some((kind, len)) = container_kind(val) else {
            return (self_matches && self.remaining > 0)
                .then(|| self.finish_leaf(&id, &key, is_index, val));
        };
        let mut children = if filtering {
            self.filtered_children(&id, val, q_lower)
        } else {
            if self.remaining == 0 {
                return None;
            }
            self.remaining -= 1;
            self.unfiltered_children(&id, val)
        };
        if filtering {
            let has_desc = !children.is_empty();
            if (!has_desc && !self_matches) || self.remaining == 0 {
                return None;
            }
            self.remaining -= 1;
            if has_desc {
                self.auto_expand_ids.push(SharedString::from(id.clone()));
            } else {
                children = self.unfiltered_children(&id, val);
            }
        }
        let id_s = self.record(&id, &key, is_index, kind, Default::default());
        Some(TreeItem::new(id_s, format!("{key} ({len})")).children(children))
    }
}

fn node_self_matches(key: &str, val: &serde_json::Value, q_lower: &str) -> bool {
    if key.to_lowercase().contains(q_lower) {
        return true;
    }
    match val {
        serde_json::Value::String(s) => s.to_lowercase().contains(q_lower),
        serde_json::Value::Number(n) => n.to_string().to_lowercase().contains(q_lower),
        serde_json::Value::Bool(b) => (if *b { "true" } else { "false" }).contains(q_lower),
        serde_json::Value::Null => "null".contains(q_lower),
        serde_json::Value::Object(map) if map.is_empty() => "{}".contains(q_lower),
        serde_json::Value::Array(arr) if arr.is_empty() => "[]".contains(q_lower),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => false,
    }
}

fn walk_matches(
    key: &str,
    val: &serde_json::Value,
    q_lower: &str,
    hits: &mut usize,
    stop_first: bool,
) -> bool {
    if node_self_matches(key, val, q_lower) {
        *hits += 1;
        if stop_first {
            return true;
        }
    }
    match val {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if walk_matches(k, child, q_lower, hits, stop_first) && stop_first {
                    return true;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for (idx, child) in arr.iter().enumerate() {
                if walk_matches(&format!("[{idx}]"), child, q_lower, hits, stop_first) && stop_first
                {
                    return true;
                }
            }
        }
        _ => {}
    }
    false
}

pub(crate) fn build_json_tree_with_limit(
    value: &serde_json::Value,
    query: &str,
    limit: usize,
) -> JsonTreeView {
    let mut ctx = BuildCtx {
        meta: HashMap::new(),
        auto_expand_ids: Vec::new(),
        remaining: limit.max(1),
    };
    let q_lower = query.trim().to_lowercase();
    let root = JSON_ROOT_ID.to_string();
    let item = ctx.build_node(root.clone(), root, false, value, &q_lower);
    if q_lower.is_empty() && item.as_ref().is_some_and(|it| !it.children.is_empty()) {
        ctx.auto_expand_ids.push(SharedString::from(JSON_ROOT_ID));
    }
    JsonTreeView {
        items: item.into_iter().collect(),
        meta: ctx.meta,
        auto_expand_ids: ctx.auto_expand_ids,
    }
}

pub(crate) fn build_json_tree_view(value: &serde_json::Value, query: &str) -> JsonTreeView {
    build_json_tree_with_limit(value, query, MAX_JSON_TREE_NODES)
}

pub(crate) fn json_tree_search_hits(jb: &JsonBody, query: &str) -> usize {
    let q_lower = query.trim().to_lowercase();
    if q_lower.is_empty() {
        return 0;
    }
    let mut hits = 0usize;
    walk_matches(JSON_ROOT_ID, &jb.value, &q_lower, &mut hits, false);
    hits
}

pub(crate) fn visible_tree_row_count(items: &[TreeItem], expanded: &[SharedString]) -> usize {
    let mut count = 0usize;
    for item in items {
        count += 1;
        if count > MAX_TREE_ROWS {
            return count;
        }
        if !item.children.is_empty() && expanded.iter().any(|id| id == &item.id) {
            count += visible_tree_row_count(&item.children, expanded);
            if count > MAX_TREE_ROWS {
                return count;
            }
        }
    }
    count
}

pub(crate) fn tree_box_height(visible_rows: usize) -> f32 {
    visible_rows.clamp(1, MAX_TREE_ROWS) as f32 * TREE_ROW_H + TREE_CHROME
}

fn folder_summary(kind: JsonNodeKind, lang: Lang) -> String {
    match (kind, lang) {
        (JsonNodeKind::Object(n), Lang::Zh) => format!("{n} 个字段"),
        (JsonNodeKind::Object(1), Lang::En) => String::from("1 field"),
        (JsonNodeKind::Object(n), Lang::En) => format!("{n} fields"),
        (JsonNodeKind::Array(n), Lang::Zh) => format!("{n} 项"),
        (JsonNodeKind::Array(1), Lang::En) => String::from("1 item"),
        (JsonNodeKind::Array(n), Lang::En) => format!("{n} items"),
        _ => String::new(),
    }
}

fn value_color(kind: JsonNodeKind) -> AdaptiveColor {
    match kind {
        JsonNodeKind::Str => json_string_fg(),
        JsonNodeKind::Num => json_number_fg(),
        JsonNodeKind::Literal => json_literal_fg(),
        _ => fg_muted(),
    }
}

fn node_row_bg(selected: bool, hovered: bool) -> AdaptiveColor {
    match (selected, hovered) {
        (true, true) => accent_blue_soft_hover(),
        (true, false) => accent_blue_soft(),
        (false, true) => bg_control_hover(),
        (false, false) => bg_code(),
    }
}

fn mono_scaled(label: impl IntoReactive<SharedString>, size: f32) -> Text {
    mono(label).text_size(move || scaled_px(size))
}

fn key_label(key: SharedString, is_index: bool) -> Text {
    mono_scaled(key, TEXT_SM)
        .flex_shrink_0()
        .font_weight(FontWeight::MEDIUM)
        .text_color(ui_pick(is_index, fg_muted(), fg_primary()))
}

fn render_leaf_row(row: View, meta: JsonNodeMeta, kind: JsonNodeKind) -> View {
    let show_tip = matches!(kind, JsonNodeKind::Str)
        && (meta.preview.chars().count() > 48 || meta.preview.ends_with("…\""));
    let tip_preview = meta.preview.clone();
    let val_txt = mono_scaled(meta.preview, TEXT_SM)
        .flex_1()
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_color(value_color(kind));
    let leaf = row
        .child(key_label(meta.key, meta.is_index))
        .child(
            mono_scaled(" : ", TEXT_SM)
                .flex_shrink_0()
                .text_color(fg_muted()),
        )
        .child(val_txt);
    if !show_tip {
        return leaf;
    }
    leaf.tooltip(
        tooltip().child(ui_tooltip_surface(
            ui_col()
                .max_w(px(420.0))
                .gap_1()
                .child(
                    mono(tip_preview)
                        .text_size(px(TEXT_XS))
                        .text_color(fg_primary()),
                )
                .child(ui_muted_xs(tr(
                    "双击或按 Enter 复制完整值",
                    "Double-click or press Enter to copy full value",
                ))),
        )),
    )
}

fn render_node_row(
    depth: u32,
    folder: bool,
    meta: JsonNodeMeta,
    langs: Signal<Option<Lang>>,
    is_selected: Memo<bool>,
) -> impl IntoElement {
    let mut slot = view().w(px(16.0)).h(px(16.0)).flex_shrink_0();
    if folder {
        slot = slot
            .items_center()
            .justify_center()
            .app_class("transition-transform group-aria-expanded:rotate-90")
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .child(glyph_px(11.0, || Glyph::ChevronRight, || color(fg_muted())));
    }
    let row = ui_row()
        .w_full()
        .h_full()
        .min_w(px(0.0))
        .pl(px(10.0 + depth as f32 * 16.0))
        .pr_3()
        .bg(move || node_row_bg(is_selected.get(), false))
        .hover(move |h| h.bg(move || node_row_bg(is_selected.get(), true)))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .group_focus_visible(|fv| fv.border_l(px(2.0)).border_l_color(accent_blue()))
        .child(slot);

    match meta.kind {
        JsonNodeKind::Truncated => row.child(
            mono_scaled(
                tr("… 节点过多，已省略剩余项", "… Remaining nodes omitted"),
                TEXT_XS,
            )
            .text_color(fg_muted()),
        ),
        JsonNodeKind::Object(_) | JsonNodeKind::Array(_) => row
            .gap_1p5()
            .child(key_label(meta.key, meta.is_index))
            .child(
                mono_scaled(move || folder_summary(meta.kind, ui_lang(langs)), TEXT_XS)
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_color(fg_muted()),
            ),
        kind => render_leaf_row(row, meta, kind),
    }
}

fn build_tree_state(json: Signal<Option<JsonBody>>, search: Signal<String>) -> TreeState {
    let (langs, user_expanded, search_expanded, selected_node) = (
        ui_langs(),
        signal(vec![SharedString::from(JSON_ROOT_ID)]),
        signal(None::<(String, Vec<SharedString>)>),
        signal(None::<SharedString>),
    );
    let last_flow_id = stored(None::<u64>);
    effect(move || {
        let now_flow = json.with(|jb| jb.as_ref().map(|b| b.flow_id));
        untracked(|| {
            if last_flow_id.get() != now_flow {
                last_flow_id.replace(now_flow);
                user_expanded.set(vec![SharedString::from(JSON_ROOT_ID)]);
                search_expanded.set(None);
                selected_node.set(None);
            }
        });
    });
    let tree_view = computed(move || {
        let q = search.get();
        TreeViewArc(Arc::new(json.with(|jb| match jb.as_ref() {
            Some(body) => build_json_tree_view(&body.value, &q),
            None => JsonTreeView {
                items: Vec::new(),
                meta: HashMap::new(),
                auto_expand_ids: Vec::new(),
            },
        })))
    });
    let is_empty = computed(move || tree_view.with(|v| v.0.items.is_empty()));
    let effective_expanded = computed(move || {
        let q = search.get();
        let trimmed = q.trim();
        if trimmed.is_empty() {
            return user_expanded.get();
        }
        search_expanded
            .with(|s| {
                s.as_ref()
                    .filter(|(sq, _)| sq == trimmed)
                    .map(|(_, ids)| ids.clone())
            })
            .unwrap_or_else(|| tree_view.with(|v| v.0.auto_expand_ids.clone()))
    });
    TreeState {
        langs,
        json,
        search,
        user_expanded,
        search_expanded,
        selected_node,
        tree_view,
        is_empty,
        effective_expanded,
    }
}

fn copy_json_id(json: Signal<Option<JsonBody>>, id: &str, on_copy: &(impl Fn(String) + 'static)) {
    if let Some(payload) =
        json.with_untracked(|jb| jb.as_ref().and_then(|b| copy_json_node_value(&b.value, id)))
    {
        on_copy(payload);
    }
}

fn tree_header_bar(st: TreeState, on_copy: impl Fn(String) + Clone + 'static) -> View {
    let hint = ui_muted_xs(tr(
        "双击或按 Enter 复制节点值",
        "Double-click or press Enter to copy value",
    ))
    .number_of_lines(1)
    .text_overflow(EllipsizeMode::Tail);
    let copy_btn = ui_button(ButtonVariant::Ghost, ControlSize::Xs)
        .accessibility_label(tr_opt("复制选中值", "Copy value"))
        .disabled(move || st.selected_node.with(Option::is_none))
        .on_press(move || {
            if let Some(id) = st.selected_node.get_untracked() {
                copy_json_id(st.json, id.as_ref(), &on_copy);
            }
        })
        .child(
            ui_xs(tr("复制值", "Copy value"))
                .number_of_lines(1)
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    ui_pick(
                        st.selected_node.with(Option::is_some),
                        accent_blue_text(),
                        fg_muted(),
                    )
                }),
        );
    ui_row_between()
        .h(px(TREE_BAR_H))
        .px_2p5()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(hint)
        .child(copy_btn)
}

fn render_tree_panel_body(st: TreeState, on_copy: impl Fn(String) + Clone + 'static) -> View {
    let on_copy_btn = on_copy.clone();
    let body = guard_culled_pointer_events(view())
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(
            tree()
                .size_full()
                .accessibility_label("JSON Tree")
                .items(move || st.tree_view.with(|v| v.0.items.clone()))
                .expanded(move || Some(st.effective_expanded.get()))
                .selected(move || st.selected_node.get())
                .on_expanded_change(move |ids: &Vec<SharedString>| {
                    let q = st.search.get_untracked();
                    let trimmed = q.trim();
                    if trimmed.is_empty() {
                        st.user_expanded.set(ids.clone());
                    } else {
                        st.search_expanded
                            .set(Some((trimmed.to_string(), ids.clone())));
                    }
                })
                .on_selected_change(move |id: &SharedString| st.selected_node.set(Some(id.clone())))
                .on_action(move |id: &SharedString| copy_json_id(st.json, id.as_ref(), &on_copy))
                .list_style(|s| s.py_1p5())
                .item_class("group")
                .item_style(|s| s.w_full().h(px(TREE_ROW_H)).flex_row().items_center())
                .render_item(move |entry: &TreeEntry| {
                    let (node_id, sel_id, depth, folder) = (
                        entry.id.clone(),
                        entry.id.clone(),
                        entry.depth,
                        entry.folder,
                    );
                    let is_selected =
                        computed(move || st.selected_node.with(|s| s.as_ref() == Some(&sel_id)));
                    let node_meta =
                        computed(move || st.tree_view.with(|v| v.0.meta.get(&node_id).cloned()));
                    dynamic(move || {
                        node_meta
                            .get()
                            .map(|meta| render_node_row(depth, folder, meta, st.langs, is_selected))
                    })
                }),
        );
    ui_col()
        .size_full()
        .child(tree_header_bar(st, on_copy_btn))
        .child(body)
}

pub(crate) fn json_tree_body(
    json: Signal<Option<JsonBody>>,
    search: Signal<String>,
    side: Side,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let _ = side;
    json_tree_panel(json, search, move |payload| {
        set_clipboard(payload);
        set_status(&controls, StatusMsg::CopiedJsonValue);
    })
}

pub(crate) fn json_tree_panel(
    json: Signal<Option<JsonBody>>,
    search: Signal<String>,
    on_copy: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    let st = build_tree_state(json, search);
    view()
        .w_full()
        .h(move || {
            if st.is_empty.get() {
                px(body_box_height(2))
            } else {
                let rows = st.tree_view.with(|v| {
                    st.effective_expanded
                        .with(|exp| visible_tree_row_count(&v.0.items, exp))
                });
                px(tree_box_height(rows) + TREE_BAR_H)
            }
        })
        .bg(bg_code())
        .overflow_hidden()
        .child(dynamic(move || {
            if st.is_empty.get() {
                view()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        text(tr("无匹配节点", "No matching nodes"))
                            .text_size(px(TEXT_SM))
                            .text_color(fg_muted()),
                    )
                    .into_element()
            } else {
                render_tree_panel_body(st, on_copy.clone()).into_element()
            }
        }))
}
