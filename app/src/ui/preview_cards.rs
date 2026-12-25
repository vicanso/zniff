//! Declarative TSX Inspector view renderer (`<Section>`, `<KeyValue>`, `<Badge>`,
//! `<Code>`, `<View>`, `<Row>`, `<Col>`, `<Text>`, `<Divider>`, `<Callout>`,
//! `<Table>`, `<Collapsible>`, `<Tabs>`, `<Tab>`) with zero-JS-residency host actions.

#[allow(unused_imports)]
use super::*;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use nsh_base::{table, table_body, table_cell, table_head, table_header, table_row};

use crate::script_spec::{
    HookViewAction, HookViewTabItem, PreviewCardNode, PreviewTone, TextSizeTier,
};

#[derive(Clone, Default)]
pub(crate) struct InspectActionCtx {
    pub(crate) on_select_flow: Option<Rc<dyn Fn(u64)>>,
    pub(crate) on_set_filter: Option<Rc<dyn Fn(String)>>,
    pub(crate) on_copy: Option<Rc<dyn Fn(String)>>,
}

fn wrap_after<T: 'static>(
    cb: Option<Rc<dyn Fn(T)>>,
    after: impl Fn() + Clone + 'static,
) -> Option<Rc<dyn Fn(T)>> {
    cb.map(|f| -> Rc<dyn Fn(T)> {
        Rc::new(move |v| {
            f(v);
            after();
        })
    })
}

impl InspectActionCtx {
    pub(crate) fn for_inspector(
        selected: Signal<Option<u64>>,
        filter: Signal<String>,
        filter_enabled: Option<Signal<bool>>,
    ) -> Self {
        Self {
            on_select_flow: Some(Rc::new(move |id| selected.set(Some(id)))),
            on_set_filter: Some(Rc::new(move |query| {
                if let Some(enabled) = filter_enabled {
                    enabled.set(true);
                }
                filter.set(query);
            })),
            on_copy: Some(Rc::new(set_clipboard)),
        }
    }

    pub(crate) fn with_after_action(self, after: impl Fn() + Clone + 'static) -> Self {
        Self {
            on_select_flow: wrap_after(self.on_select_flow, after.clone()),
            on_set_filter: wrap_after(self.on_set_filter, after),
            on_copy: self.on_copy,
        }
    }
}

fn tone_style(tone: PreviewTone) -> (BadgeTone, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match tone {
        PreviewTone::Neutral => (BadgeTone::Neutral, bg_code(), border_subtle(), fg_primary()),
        PreviewTone::Ok => (
            BadgeTone::Ok,
            status_ok_bg(),
            status_ok_fg(),
            status_ok_fg(),
        ),
        PreviewTone::Warn => (
            BadgeTone::Warn,
            status_warn_bg(),
            status_warn_fg(),
            status_warn_fg(),
        ),
        PreviewTone::Danger => (
            BadgeTone::Err,
            status_err_bg(),
            status_err_fg(),
            status_err_fg(),
        ),
        PreviewTone::Accent => (
            BadgeTone::Accent,
            accent_blue_soft(),
            accent_blue_border(),
            accent_blue_text(),
        ),
    }
}

fn copy_text_with_ctx(ctx: &InspectActionCtx, value: &str) {
    match ctx.on_copy {
        Some(ref on_copy) => on_copy(value.to_string()),
        None => set_clipboard(value),
    }
}

fn with_children(
    mut parent: View,
    children: impl IntoIterator<Item = PreviewCardNode>,
    ctx: &InspectActionCtx,
) -> View {
    for child in children {
        parent = parent.child(render_card_node(child, ctx));
    }
    parent
}

fn capped_px(val: Option<u8>, default: u8) -> Points {
    px(f32::from(val.unwrap_or(default).min(64)))
}

fn card_chrome<T: Styled>(el: T, bg: AdaptiveColor, border: AdaptiveColor) -> T {
    el.w_full()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border)
        .bg(bg)
}

fn bordered_box(bg: AdaptiveColor, border: AdaptiveColor) -> View {
    card_chrome(ui_col(), bg, border)
}

fn action_chip(
    label: impl IntoReactive<SharedString>,
    a11y_label: impl Fn() -> Option<SharedString> + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Secondary, ControlSize::Xs)
        .px_1p5()
        .border_1()
        .border_color(border_control())
        .accessibility_label(a11y_label)
        .on_press(on_press)
        .child(
            ui_xs(label)
                .number_of_lines(1)
                .tabular_nums()
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(fg_secondary()),
        )
}

fn render_action_strip(action: &HookViewAction, ctx: &InspectActionCtx) -> Option<AnyElement> {
    if action.is_empty() {
        return None;
    }
    let mut chips: Vec<AnyElement> = Vec::new();
    if let Some(ref copy_val) = action.copy_value {
        let (copied, value, ctx_copy, langs) =
            (signal(false), copy_val.clone(), ctx.clone(), ui_langs());
        let label = move || -> SharedString {
            let (zh, en) = ui_pick(copied.get(), ("✓ 已复制", "✓ Copied"), ("复制", "Copy"));
            t(ui_lang(langs), zh, en).into()
        };
        let chip = action_chip(label, tr_opt("复制内容", "Copy value"), move || {
            copy_text_with_ctx(&ctx_copy, &value);
            copied.set(true);
        });
        chips.push(chip.into_element());
    }
    if let (Some(flow_id), Some(on_select)) = (action.select_flow_id, &ctx.on_select_flow) {
        let on_select = Rc::clone(on_select);
        let a11y = move || Some(SharedString::from(format!("Flow #{flow_id}")));
        let chip = action_chip(format!("#{flow_id}"), a11y, move || on_select(flow_id));
        chips.push(chip.into_element());
    }
    if let (Some(filter_q), Some(on_filter)) = (&action.set_filter, &ctx.on_set_filter) {
        let (query, on_filter) = (filter_q.clone(), Rc::clone(on_filter));
        let chip = action_chip(
            tr("过滤", "Filter"),
            tr_opt("应用过滤条件", "Apply filter query"),
            move || on_filter(query.clone()),
        );
        chips.push(chip.into_element());
    }
    (!chips.is_empty()).then(|| {
        chips
            .into_iter()
            .fold(ui_row().flex_wrap().flex_shrink_0().gap_1(), View::child)
            .into_element()
    })
}

fn trigger_primary_action(action: &HookViewAction, ctx: &InspectActionCtx, copied: Signal<bool>) {
    if let Some(ref copy_val) = action.copy_value {
        copy_text_with_ctx(ctx, copy_val);
        copied.set(true);
    }
    if let (Some(flow_id), Some(on_select)) = (action.select_flow_id, &ctx.on_select_flow) {
        on_select(flow_id);
    }
    if let (Some(filter_q), Some(on_filter)) = (&action.set_filter, &ctx.on_set_filter) {
        on_filter(filter_q.clone());
    }
}

fn attach_action_row(content: View, action: &HookViewAction, ctx: &InspectActionCtx) -> AnyElement {
    match render_action_strip(action, ctx) {
        Some(strip) => ui_row_between()
            .flex_wrap()
            .items_start()
            .child(content.flex_1().min_w(px(0.0)))
            .child(strip)
            .into_element(),
        None => content.into_element(),
    }
}

fn render_badge_node(
    tone: PreviewTone,
    label: String,
    action: HookViewAction,
    ctx: &InspectActionCtx,
) -> AnyElement {
    let badge_tone = tone_style(tone).0;
    if action.is_empty() {
        return ui_row()
            .w_full()
            .child(ui_badge(label, badge_tone))
            .into_element();
    }
    let (copied, has_copy, ctx_click, a11y) = (
        signal(false),
        action.copy_value.is_some(),
        ctx.clone(),
        label.clone(),
    );
    button()
        .rounded(px(RADIUS_SM))
        .focus_visible(apply_focus_ring)
        .accessibility_label(move || Some(SharedString::from(a11y.clone())))
        .on_press(move |_: &()| trigger_primary_action(&action, &ctx_click, copied))
        .child(ui_badge(
            move || -> SharedString {
                if has_copy && copied.get() {
                    format!("✓ {label}").into()
                } else {
                    label.clone().into()
                }
            },
            badge_tone,
        ))
        .into_element()
}

fn render_table_node(columns: Vec<String>, rows: Vec<Vec<String>>) -> AnyElement {
    let (col_count, total_rows) = (columns.len(), rows.len());
    let mut tbl = card_chrome(
        table().accessibility_label(tr_opt("数据表", "Table")),
        bg_card(),
        border_subtle(),
    )
    .overflow_hidden();
    if !columns.is_empty() {
        let mut hr = table_row()
            .w_full()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_1p5()
            .bg(bg_control())
            .border_b_1()
            .border_b_color(border_subtle());
        for col in &columns {
            hr = hr.child(
                table_head().flex_1().min_w(px(48.0)).child(
                    ui_xs(col.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_secondary()),
                ),
            );
        }
        tbl = tbl.child(table_header().w_full().child(hr));
    }
    let mut body = table_body().w_full();
    for (r_idx, row_cells) in rows.into_iter().enumerate() {
        let mut row_el = table_row().w_full().items_start().gap_2().px_2p5().py_1p5();
        if r_idx + 1 < total_rows {
            row_el = row_el.border_b_1().border_b_color(border_subtle());
        }
        for c_idx in 0..col_count.max(row_cells.len()) {
            let val = row_cells.get(c_idx).cloned().unwrap_or_default();
            row_el = row_el.child(
                table_cell().flex_1().min_w(px(48.0)).child(
                    mono(val)
                        .tabular_nums()
                        .text_size(move || scaled_px(TEXT_XS))
                        .text_color(fg_primary()),
                ),
            );
        }
        body = body.child(row_el);
    }
    tbl.child(body).into_element()
}

fn render_collapsible_node(
    title: String,
    default_open: bool,
    children: Vec<PreviewCardNode>,
    ctx: &InspectActionCtx,
) -> AnyElement {
    let open = signal(default_open);
    let header_title = if title.is_empty() {
        "Details".to_string()
    } else {
        title
    };
    let stored_title = stored(SharedString::from(header_title.clone()));
    let inner = with_children(ui_col().w_full().p_2p5().gap_2(), children, ctx);
    card_chrome(
        ui_collapsible_section(
            move || open.get(),
            move || open.update(|v| *v = !*v),
            move || Some(stored_title.get()),
            ui_xs(header_title)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_primary()),
            ui_col().w_full().child(ui_divider()).child(inner),
        ),
        bg_card(),
        border_subtle(),
    )
    .into_element()
}

fn tab_colors(active: bool) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if active {
        (
            accent_blue(),
            accent_blue_hover(),
            accent_blue_active(),
            fg_on_accent(),
        )
    } else {
        (
            bg_card(),
            bg_control_hover(),
            bg_control_active(),
            fg_secondary(),
        )
    }
}

fn seg_tabs(a11y_label: impl Fn() -> Option<SharedString> + 'static) -> nsh_base::TabsElement {
    tabs()
        .orientation(Axis::Horizontal)
        .accessibility_label(a11y_label)
        .flex_row()
        .items_center()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .overflow_hidden()
}

fn seg_tab(
    label: impl IntoReactive<SharedString>,
    px_pad: f32,
    divider: bool,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::TabElement {
    tab()
        .selected(active)
        .h(px(ControlSize::Xs.height()))
        .px(px(px_pad))
        .flex_row()
        .items_center()
        .border_r(if divider { px(1.0) } else { px(0.0) })
        .border_r_color(border_control())
        .bg(move || tab_colors(active()).0)
        .hover(move |s| s.bg(move || tab_colors(active()).1))
        .active(move |s| s.bg(move || tab_colors(active()).2))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| on_press())
        .child(
            ui_xs(label)
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || tab_colors(active()).3),
        )
}

fn render_tabs_node(items: Vec<HookViewTabItem>, ctx: &InspectActionCtx) -> AnyElement {
    if items.is_empty() {
        return view().into_element();
    }
    let (active_idx, total) = (signal(0usize), items.len());
    let mut strip = seg_tabs(tr_opt("检查器标签", "Inspector tabs")).flex_wrap();
    for (idx, item) in items.iter().enumerate() {
        let lbl = if item.label.is_empty() {
            format!("Tab {}", idx + 1)
        } else {
            item.label.clone()
        };
        strip = strip.child(seg_tab(
            lbl,
            8.0,
            idx + 1 < total,
            move || active_idx.get() == idx,
            move || active_idx.set(idx),
        ));
    }
    let ctx_panel = ctx.clone();
    ui_col()
        .w_full()
        .gap_2()
        .child(ui_row().child(strip))
        .child(dynamic(move || {
            let cur = active_idx.get().min(items.len().saturating_sub(1));
            let children = items
                .get(cur)
                .map(|p| p.children.clone())
                .unwrap_or_default();
            with_children(ui_col().w_full().gap_2(), children, &ctx_panel)
        }))
        .into_element()
}

const INSPECT_CODE_MAX_LINES: usize = 22;

/// Normalizes an optional Inspector `<Code language="...">` hint into an editor syntax token,
/// auto-detecting JSON when no explicit language hint is provided and returning `None`
/// for plain text.
pub(crate) fn resolve_code_editor_language(language: Option<&str>, code: &str) -> Option<String> {
    if code.is_empty() {
        return None;
    }
    if let Some(raw) = language.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        let normalized = match lower.as_str() {
            "text" | "txt" | "plain" | "plaintext" => return None,
            "json" | "jsonc" | "json5" | "jsonl" => "json",
            "js" | "mjs" | "cjs" | "javascript" => "javascript",
            "ts" | "typescript" => "typescript",
            "jsx" | "tsx" => "tsx",
            "yml" | "yaml" => "yaml",
            "md" | "markdown" => "markdown",
            "sh" | "bash" | "zsh" | "shell" | "shellscript" | "console" => "sh",
            "py" | "python" => "python",
            "rs" | "rust" => "rust",
            other => other,
        };
        return Some(normalized.to_string());
    }
    (present::editor_language(None, code) == Some("json")).then(|| "json".to_string())
}

fn inspect_code_box_height(text: &str, width: f32) -> f32 {
    let cols = editor_wrap_cols(width).max(1);
    let mut rows = 0usize;
    for line in text.lines() {
        rows += line.chars().count().div_ceil(cols).max(1);
        if rows >= INSPECT_CODE_MAX_LINES {
            rows = INSPECT_CODE_MAX_LINES;
            break;
        }
    }
    rows.clamp(1, INSPECT_CODE_MAX_LINES) as f32 * BODY_LINE_H + BODY_CHROME
}

fn parse_inspect_code_json(editor_lang: &str, code: &str) -> Option<JsonBody> {
    if editor_lang != "json" {
        return None;
    }
    let val = present::parse_json_body(Some("application/json"), code.as_bytes())?;
    matches!(
        val,
        serde_json::Value::Object(_) | serde_json::Value::Array(_)
    )
    .then(|| {
        let mut hasher = DefaultHasher::new();
        code.hash(&mut hasher);
        JsonBody {
            flow_id: 0,
            body_hash: hasher.finish(),
            value: Arc::new(val),
        }
    })
}

fn code_mode_toggle(tree_mode: Signal<bool>) -> impl IntoElement {
    seg_tabs(tr_opt("代码视图模式", "Code view mode"))
        .flex_shrink_0()
        .h(px(ControlSize::Xs.height()))
        .child(seg_tab(
            tr("高亮", "Code"),
            6.0,
            true,
            move || !tree_mode.get(),
            move || tree_mode.set(false),
        ))
        .child(seg_tab(
            tr("树形", "Tree"),
            6.0,
            false,
            move || tree_mode.get(),
            move || tree_mode.set(true),
        ))
}

fn render_highlighted_code_editor(code: String, lang: String) -> impl IntoElement {
    let width = signal(0.0_f32);
    let code_for_h = code.clone();
    ensure_highlighters_registered();
    guard_culled_pointer_events(view())
        .w_full()
        .h(move || px(inspect_code_box_height(&code_for_h, width.get())))
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            if editor_wrap_cols(w) != editor_wrap_cols(width.get_untracked()) {
                width.set(w);
            }
        })
        .bg(bg_code())
        .overflow_hidden()
        .child(
            editor()
                .value(SharedString::from(code))
                .read_only(true)
                .language(SharedString::from(lang))
                .line_numbers(true)
                .folding(true)
                .soft_wrap(true)
                .font_size(move || scaled_px(12.0))
                .line_height(move || scaled_px(18.0))
                .scroll_beyond_last_line(false)
                .size_full(),
        )
}

fn render_highlighted_code_node(
    display_label: String,
    lang_token: String,
    code: String,
    action: &HookViewAction,
    ctx: &InspectActionCtx,
) -> AnyElement {
    let json_body = parse_inspect_code_json(&lang_token, &code);
    let tree_mode = signal(false);
    let mut right_row = ui_row().flex_wrap().flex_shrink_0().gap_1p5();
    if json_body.is_some() {
        right_row = right_row.child(code_mode_toggle(tree_mode));
    }
    if let Some(a) = render_action_strip(action, ctx) {
        right_row = right_row.child(a);
    }
    let header = ui_row_between()
        .flex_wrap()
        .px_2p5()
        .py_1p5()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(ui_muted_xs(display_label).font_weight(UI_WEIGHT_MEDIUM))
        .child(right_row);

    let body: AnyElement = if let Some(jb) = json_body {
        let (json_sig, empty_search, ctx_tree) =
            (signal(Some(jb)), signal(String::new()), ctx.clone());
        when(
            move || !tree_mode.get(),
            move || render_highlighted_code_editor(code.clone(), lang_token.clone()),
        )
        .otherwise(move || {
            let ctx_copy = ctx_tree.clone();
            json_tree_panel(json_sig, empty_search, move |p| {
                copy_text_with_ctx(&ctx_copy, &p);
            })
        })
        .into_element()
    } else {
        render_highlighted_code_editor(code, lang_token).into_element()
    };

    bordered_box(bg_code(), border_subtle())
        .overflow_hidden()
        .child(header)
        .child(body)
        .into_element()
}

fn render_code_node(
    language: Option<String>,
    code: String,
    action: HookViewAction,
    ctx: &InspectActionCtx,
) -> AnyElement {
    let lang_clean = language.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(lang_token) = resolve_code_editor_language(lang_clean, &code) {
        let display_label = lang_clean.unwrap_or(&lang_token).to_string();
        return render_highlighted_code_node(display_label, lang_token, code, &action, ctx);
    }
    let mut box_view = bordered_box(bg_code(), border_subtle()).p_2p5().gap_1();
    if lang_clean.is_some() || !action.is_empty() {
        let header = lang_clean.map_or_else(view, |lang| {
            view().child(ui_muted_xs(lang.to_string()).font_weight(UI_WEIGHT_MEDIUM))
        });
        box_view = box_view.child(attach_action_row(header, &action, ctx));
    }
    box_view
        .child(ui_selectable_text(
            mono(code)
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(fg_primary()),
        ))
        .into_element()
}

fn render_text_or_callout(node: PreviewCardNode, ctx: &InspectActionCtx) -> AnyElement {
    match node {
        PreviewCardNode::Text {
            text: content,
            tone,
            mono: is_mono,
            bold,
            size,
            action,
        } => {
            let font_sz = match size.unwrap_or(TextSizeTier::Sm) {
                TextSizeTier::Xs => TEXT_XS,
                TextSizeTier::Sm => TEXT_SM,
                TextSizeTier::Base => TEXT_MD,
            };
            let weight = if bold {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            };
            let el = if is_mono {
                mono(content)
            } else {
                text(content)
            }
            .text_size(move || scaled_px(font_sz))
            .font_weight(weight)
            .text_color(tone_style(tone).3);
            attach_action_row(view().child(ui_selectable_text(el)), &action, ctx)
        }
        PreviewCardNode::Callout {
            tone,
            title,
            text: body_text,
            children,
            action,
        } => {
            let (_, bg, border, fg) = tone_style(tone);
            let mut box_view = bordered_box(bg, border).p_2p5().gap_1p5();
            if let Some(t_str) = title.filter(|t| !t.trim().is_empty()) {
                box_view = box_view.child(
                    ui_xs(t_str)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg),
                );
            }
            if !body_text.is_empty() {
                box_view = box_view.child(ui_selectable_text(
                    text(body_text)
                        .text_size(move || scaled_px(TEXT_XS))
                        .text_color(fg_primary()),
                ));
            }
            attach_action_row(with_children(box_view, children, ctx), &action, ctx)
        }
        _ => view().into_element(),
    }
}

fn render_flex_box_node(node: PreviewCardNode, ctx: &InspectActionCtx) -> AnyElement {
    match node {
        PreviewCardNode::View {
            gap,
            padding,
            bordered,
            children,
            action,
        } => {
            let base = if bordered {
                bordered_box(bg_card(), border_subtle())
            } else {
                ui_col().w_full()
            };
            let box_v = with_children(
                base.gap(capped_px(gap, 8)).p(capped_px(padding, 0)),
                children,
                ctx,
            );
            attach_action_row(box_v, &action, ctx)
        }
        PreviewCardNode::Row {
            gap,
            wrap,
            align,
            justify,
            children,
            action,
        } => {
            let mut row = ui_row().w_full().gap(capped_px(gap, 8));
            if wrap {
                row = row.flex_wrap();
            }
            row = match align.as_deref() {
                Some("start") => row.items_start(),
                Some("end") => row.items_end(),
                _ => row.items_center(),
            };
            row = match justify.as_deref() {
                Some("center") => row.justify_center(),
                Some("end") => row.justify_end(),
                Some("between") => row.justify_between(),
                _ => row.justify_start(),
            };
            attach_action_row(with_children(row, children, ctx), &action, ctx)
        }
        PreviewCardNode::Col {
            gap,
            children,
            action,
        } => attach_action_row(
            with_children(ui_col().w_full().gap(capped_px(gap, 8)), children, ctx),
            &action,
            ctx,
        ),
        other => render_text_or_callout(other, ctx),
    }
}

fn render_layout_node(node: PreviewCardNode, ctx: &InspectActionCtx) -> AnyElement {
    match node {
        PreviewCardNode::Section {
            title,
            children,
            action,
        } => {
            let mut card = ui_card().border_color(border_strong()).gap_2();
            if !title.is_empty() || !action.is_empty() {
                let heading = if title.is_empty() {
                    view()
                } else {
                    view().child(
                        text(title)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg_primary()),
                    )
                };
                card = card.child(attach_action_row(heading, &action, ctx));
            }
            with_children(card, children, ctx).into_element()
        }
        PreviewCardNode::KeyValue {
            label,
            value,
            action,
        } => {
            let row = ui_row()
                .w_full()
                .items_start()
                .gap_2p5()
                .child(
                    ui_xs(label)
                        .min_w(px(88.0))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_secondary()),
                )
                .child(ui_selectable_text(
                    mono(value)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(move || scaled_px(TEXT_XS))
                        .text_color(fg_primary()),
                ));
            attach_action_row(row, &action, ctx)
        }
        other => render_flex_box_node(other, ctx),
    }
}

pub(crate) fn render_card_node(node: PreviewCardNode, ctx: &InspectActionCtx) -> AnyElement {
    match node {
        PreviewCardNode::Badge { tone, text, action } => render_badge_node(tone, text, action, ctx),
        PreviewCardNode::Code {
            language,
            code,
            action,
        } => render_code_node(language, code, action, ctx),
        PreviewCardNode::Divider => ui_divider().into_element(),
        PreviewCardNode::Table { columns, rows } => render_table_node(columns, rows),
        PreviewCardNode::Collapsible {
            title,
            default_open,
            children,
        } => render_collapsible_node(title, default_open, children, ctx),
        PreviewCardNode::Tabs { items } => render_tabs_node(items, ctx),
        other => render_layout_node(other, ctx),
    }
}

/// Renders structured `inspect(ctx)` view nodes in Inspector regions without host actions.
#[allow(dead_code)]
pub(crate) fn inspect_preview_cards(cards: Signal<Vec<PreviewCardNode>>) -> impl IntoElement {
    inspect_preview_cards_with_actions(cards, InspectActionCtx::default())
}

/// Renders structured `inspect(ctx)` view nodes with interactive Inspector actions.
pub(crate) fn inspect_preview_cards_with_actions(
    cards: Signal<Vec<PreviewCardNode>>,
    ctx: InspectActionCtx,
) -> impl IntoElement {
    when(
        move || !cards.with(Vec::is_empty),
        move || {
            let ctx = ctx.clone();
            dynamic(move || with_children(ui_col().w_full().gap_2p5(), cards.get(), &ctx))
        },
    )
}
