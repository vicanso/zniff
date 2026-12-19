mod builder;

#[allow(unused_imports)]
pub use self::builder::*;

use crate::prelude::*;
use nsh_core::element::{LinkedSignal, linked_signal};

const TREE_ROW_H: f32 = 22.0;
const TREE_ROW_TOUCH_H: f32 = 40.0;
const TREE_CHROME: f32 = 12.0;
const TREE_BAR_H: f32 = 26.0;
const TREE_BAR_TOUCH_H: f32 = 48.0;

fn tree_row_height() -> f32 {
    if current_density().is_touch() {
        scaled_px(TREE_ROW_TOUCH_H).0
    } else {
        TREE_ROW_H
    }
}

fn tree_bar_height() -> f32 {
    if current_density().is_touch() {
        scaled_px(TREE_BAR_TOUCH_H).0
    } else {
        TREE_BAR_H
    }
}
#[derive(Clone)]
struct TreeViewArc(Arc<JsonTreeView>);

impl PartialEq for TreeViewArc {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Copy)]
struct TreeState {
    langs: Signal<Option<Lang>>,
    json: Signal<Option<JsonBody>>,
    search: Signal<String>,
    user_expanded: LinkedSignal<Vec<SharedString>>,
    search_expanded: LinkedSignal<Option<(String, Vec<SharedString>)>>,
    selected_node: LinkedSignal<Option<SharedString>>,
    tree_view: Memo<TreeViewArc>,
    is_empty: Memo<bool>,
    effective_expanded: Memo<Vec<SharedString>>,
}

pub fn tree_box_height(visible_rows: usize) -> f32 {
    visible_rows.clamp(1, MAX_TREE_ROWS) as f32 * TREE_ROW_H + TREE_CHROME
}

fn tree_panel_box_height(visible_rows: usize) -> f32 {
    if current_density().is_touch() {
        (visible_rows.clamp(1, MAX_TREE_ROWS) as f32 * tree_row_height() + TREE_CHROME).min(420.0)
            + tree_bar_height()
    } else {
        tree_box_height(visible_rows) + TREE_BAR_H
    }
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
    let base = if current_density().is_touch() {
        touch_grouped_cell_bg()
    } else {
        bg_code()
    };
    match (selected, hovered) {
        (true, true) => accent_blue_soft_hover(),
        (true, false) => accent_blue_soft(),
        (false, true) => bg_control_hover(),
        (false, false) => base,
    }
}

fn mono_scaled_adaptive(
    label: impl IntoReactive<SharedString>,
    touch_size: f32,
    compact_size: f32,
) -> Text {
    mono(label).text_size(move || {
        scaled_px(if current_density().is_touch() {
            touch_size
        } else {
            compact_size
        })
    })
}

fn key_label(key: SharedString, is_index: bool) -> Text {
    mono_scaled_adaptive(key, 14.0, TEXT_SM)
        .flex_shrink_0()
        .font_weight(UI_WEIGHT_MEDIUM)
        .text_color(ui_pick(is_index, fg_muted(), fg_primary()))
}

fn render_leaf_row(row: View, meta: JsonNodeMeta, kind: JsonNodeKind) -> View {
    let show_tip = matches!(kind, JsonNodeKind::Str)
        && (meta.preview.chars().count() > 48 || meta.preview.ends_with("…\""));
    let tip_preview = meta.preview.clone();
    let val_txt = mono_scaled_adaptive(meta.preview, 14.0, TEXT_SM)
        .flex_1()
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_color(value_color(kind));
    let leaf = row
        .child(key_label(meta.key, meta.is_index))
        .child(
            mono_scaled_adaptive(
                move || {
                    SharedString::from(if current_density().is_touch() {
                        ":"
                    } else {
                        " : "
                    })
                },
                14.0,
                TEXT_SM,
            )
            .mr(move || {
                px(if current_density().is_touch() {
                    6.0
                } else {
                    0.0
                })
            })
            .flex_shrink_0()
            .text_color(fg_muted()),
        )
        .child(val_txt);
    if !show_tip || current_density().is_touch() {
        return leaf;
    }
    leaf.tooltip(ui_tooltip_box(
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
    ))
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
            .child(glyph_px(
                if current_density().is_touch() {
                    13.0
                } else {
                    11.0
                },
                || Glyph::ChevronRight,
                || color(fg_muted()),
            ));
    }
    let row = ui_row()
        .flex_1()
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
            mono_scaled_adaptive(
                tr("… 节点过多，已省略剩余项", "… Remaining nodes omitted"),
                13.0,
                TEXT_XS,
            )
            .text_color(fg_muted()),
        ),
        JsonNodeKind::Object(_) | JsonNodeKind::Array(_) => row
            .gap_1p5()
            .child(key_label(meta.key, meta.is_index))
            .child(
                mono_scaled_adaptive(
                    move || folder_summary(meta.kind, ui_lang(langs)),
                    13.0,
                    TEXT_XS,
                )
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_color(fg_muted()),
            ),
        kind => render_leaf_row(row, meta, kind),
    }
}

fn build_tree_state(json: Signal<Option<JsonBody>>, search: Signal<String>) -> TreeState {
    let langs = ui_langs();
    let flow_id = computed(move || json.with(|jb| jb.as_ref().map(|b| b.flow_id)));
    let user_expanded = linked_signal(move || {
        let _ = flow_id.get();
        vec![SharedString::from(JSON_ROOT_ID)]
    });
    let search_expanded = linked_signal(move || {
        let _ = flow_id.get();
        None::<(String, Vec<SharedString>)>
    });
    let selected_node = linked_signal(move || {
        let _ = flow_id.get();
        None::<SharedString>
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
    let langs = st.langs;
    let hint = text(move || -> SharedString {
        let lang = ui_lang(langs);
        if current_density().is_touch() {
            t(lang, "点选节点后可复制", "Tap a node to copy it").into()
        } else {
            t(
                lang,
                "双击或按 Enter 复制节点值",
                "Double-click or press Enter to copy value",
            )
            .into()
        }
    })
    .text_size(move || {
        scaled_px(if current_density().is_touch() {
            13.0
        } else {
            TEXT_XS
        })
    })
    .text_color(fg_muted())
    .flex_1()
    .min_w(px(0.0))
    .number_of_lines(1)
    .text_overflow(EllipsizeMode::Tail);

    let on_copy_touch = on_copy.clone();
    let on_copy_compact = on_copy;
    let copy_btn = when(
        move || current_density().is_touch(),
        move || {
            let cb = on_copy_touch.clone();
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .accessibility_label(tr_opt("复制选中值", "Copy value"))
                .disabled(move || st.selected_node.with(Option::is_none))
                .on_press(move || {
                    if let Some(id) = st.selected_node.get_untracked() {
                        copy_json_id(st.json, id.as_ref(), &cb);
                    }
                })
                .child(glyph_px(
                    14.0,
                    || Glyph::Copy,
                    move || {
                        color(ui_pick(
                            st.selected_node.with(Option::is_some),
                            accent_blue_text(),
                            fg_muted(),
                        ))
                    },
                ))
                .child(
                    compact_control_text(tr("复制", "Copy"), 13.0).text_color(move || {
                        ui_pick(
                            st.selected_node.with(Option::is_some),
                            fg_primary(),
                            fg_muted(),
                        )
                    }),
                )
        },
    )
    .otherwise(move || {
        let cb = on_copy_compact.clone();
        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
            .accessibility_label(tr_opt("复制选中值", "Copy value"))
            .disabled(move || st.selected_node.with(Option::is_none))
            .on_press(move || {
                if let Some(id) = st.selected_node.get_untracked() {
                    copy_json_id(st.json, id.as_ref(), &cb);
                }
            })
            .child(
                ui_xs(tr("复制值", "Copy value"))
                    .number_of_lines(1)
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(move || {
                        ui_pick(
                            st.selected_node.with(Option::is_some),
                            accent_blue_text(),
                            fg_muted(),
                        )
                    }),
            )
    });

    ui_row_between()
        .h(move || px(tree_bar_height()))
        .px_2p5()
        .style_with(|s| {
            if current_density().is_touch() {
                s.px_4()
                    .border_b(px(0.5))
                    .border_b_color(separator_hairline())
            } else {
                s.border_b_1().border_b_color(border_subtle())
            }
        })
        .gap_2()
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
                .item_style(|s| {
                    s.w_full()
                        .h(move || px(tree_row_height()))
                        .flex_row()
                        .items_center()
                })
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

pub fn json_tree_panel(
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
                px(tree_panel_box_height(rows))
            }
        })
        .bg(move || {
            if current_density().is_touch() {
                touch_grouped_cell_bg()
            } else {
                bg_code()
            }
        })
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded(px(RADIUS_GROUP_TOUCH))
            } else {
                s
            }
        })
        .overflow_hidden()
        .child(dynamic(move || {
            if st.is_empty.get() {
                view()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        text(tr("无匹配节点", "No matching nodes"))
                            .text_size(move || {
                                scaled_px(if current_density().is_touch() {
                                    14.0
                                } else {
                                    TEXT_SM
                                })
                            })
                            .text_color(fg_muted()),
                    )
                    .into_element()
            } else {
                render_tree_panel_body(st, on_copy.clone()).into_element()
            }
        }))
}
