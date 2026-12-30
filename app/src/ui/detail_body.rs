#[allow(unused_imports)]
use super::*;

#[derive(Clone, PartialEq)]
struct FilteredBodyView {
    text: SharedString,
    line_count: usize,
    empty: bool,
}

#[derive(Clone, PartialEq)]
struct FilteredCodeBody {
    text: SharedString,
    hits: usize,
    filtered: bool,
    line_numbers: Arc<Vec<u32>>,
}

#[derive(Clone, Copy)]
struct BodySide {
    body: Signal<String>,
    hex: Signal<Vec<u8>>,
    note: Signal<String>,
    code: Signal<String>,
    doc: Signal<Option<nsh_base::text_view::Document>>,
    doc_source: Signal<Option<DocSource>>,
    form: Signal<Vec<HeaderLine>>,
    search: Signal<String>,
    loading: Signal<bool>,
    preview_flag: Signal<bool>,
    json: Signal<Option<JsonBody>>,
    tree_flag: Signal<bool>,
    body_bytes: Signal<usize>,
    body_window: Signal<TextWindow>,
    side: Side,
    embed_image: bool,
}

impl BodySide {
    fn doc_on(self) -> bool {
        self.preview_flag.get() && self.doc.with(Option::is_some)
    }

    fn tree_on(self) -> bool {
        !self.doc_on() && self.tree_flag.get() && self.json.with(Option::is_some)
    }

    fn image_on(self, shown: Shown) -> bool {
        self.embed_image && shown.pretty.get() && !shown.preview.get().is_empty()
    }

    fn has_body_below(self, shown: Shown) -> bool {
        self.doc_on()
            || self.tree_on()
            || self.image_on(shown)
            || !self.form.with(Vec::is_empty)
            || !self.body.get().is_empty()
    }

    fn is_paged(self) -> bool {
        !self.tree_on() && {
            let w = self.body_window.get();
            w.has_prev() || w.has_more()
        }
    }
}

#[derive(Clone)]
struct BodyCardCtx {
    zh: &'static str,
    en: &'static str,
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    bit: u8,
}

fn on_body_scroll_reset(reset_key: Memo<(Option<u64>, usize)>, reset: impl Fn() + 'static) {
    let prev = stored(None::<(Option<u64>, usize)>);
    effect(move || {
        let key = reset_key.get();
        if prev.replace(Some(key)).is_some_and(|old| old != key) {
            untracked(&reset);
        }
    });
}

fn copy_side_body(s: BodySide, shown: Shown, controls: &Controls, selected_id: Option<u64>) {
    let part = if s.embed_image {
        CopyPart::Response
    } else {
        CopyPart::Request
    };
    if shown.pretty.get_untracked() && !s.doc_on() {
        let visible = s.body.get_untracked();
        if !visible.is_empty() {
            set_clipboard(visible);
            set_status(
                controls,
                StatusMsg::CopiedBody {
                    side: s.side,
                    hex: false,
                },
            );
            return;
        }
    }
    copy_part(controls, selected_id, part);
}

fn body_bytes_badge(s: BodySide) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || s.loading.get() || s.body_bytes.get() > 0,
        move || {
            card_count_badge(move || {
                if s.loading.get() {
                    "…".into()
                } else {
                    format_bytes(s.body_bytes.get())
                }
            })
            .flex_shrink_0()
            .tooltip(ui_tooltip_box(
                mono(move || {
                    if s.loading.get() {
                        t(ui_lang(langs), "加载中…", "Loading…").into()
                    } else {
                        present::format_exact_bytes(s.body_bytes.get() as u64)
                    }
                })
                .tabular_nums()
                .text_size(px(TEXT_SM))
                .text_color(fg_primary()),
            ))
        },
    )
}

fn body_toolbar(
    s: BodySide,
    ctx: BodyCardCtx,
    can_search: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    when(
        move || s.loading.get(),
        || {
            view()
                .py(px(2.0))
                .child(muted_line(tr("加载中…", "Loading…")))
        },
    )
    .otherwise(move || {
        let (c_nav, c_search, c_copy, c_sw) = (
            ctx.controls.clone(),
            ctx.controls.clone(),
            ctx.controls.clone(),
            ctx.controls.clone(),
        );
        ui_row()
            .flex_wrap()
            .gap_1()
            .child(when(
                move || s.is_paged(),
                move || {
                    body_window_nav(
                        s.embed_image,
                        ctx.shown,
                        c_nav.clone(),
                        ctx.selected,
                        ctx.baseline,
                    )
                },
            ))
            .child(when(can_search, move || {
                body_search_box(
                    s.search,
                    s.body,
                    s.hex,
                    s.form,
                    s.json,
                    s.tree_flag,
                    ctx.shown,
                    s.embed_image,
                    c_search.clone(),
                    ctx.selected,
                    ctx.baseline,
                    move || s.is_paged(),
                )
            }))
            .child(row_copy_button(
                "复制正文",
                "Copy body",
                "复制当前正文",
                "Copy body",
                move || {
                    copy_side_body(s, ctx.shown, &c_copy, ctx.selected.get_untracked());
                },
            ))
            .child(when(
                move || s.doc.with(Option::is_some) || s.doc_source.with(Option::is_some),
                move || doc_preview_chip(s.preview_flag, s.doc, s.doc_source),
            ))
            .child(pretty_switch(
                ctx.shown,
                s.preview_flag,
                s.json,
                s.tree_flag,
                c_sw,
                ctx.selected,
                ctx.baseline,
            ))
    })
}

fn body_note_banner(s: BodySide, shown: Shown) -> impl IntoElement {
    view()
        .px_3()
        .pt_3()
        .pb(move || px(if s.has_body_below(shown) { 0.0 } else { 12.0 }))
        .child(
            view()
                .px_3()
                .py_2()
                .rounded(px(RADIUS_MD))
                .bg(status_warn_bg())
                .border_1()
                .border_color(status_warn_fg())
                .child(
                    text(move || s.note.get())
                        .text_size(px(TEXT_SM))
                        .text_color(status_warn_fg()),
                ),
        )
}

fn body_doc_view(s: BodySide, reset_key: Memo<(Option<u64>, usize)>) -> impl IntoElement {
    let doc_scroll = element_ref();
    on_body_scroll_reset(reset_key, move || {
        doc_scroll.scroll_to_offset(px(0.0), false)
    });
    view()
        .w_full()
        .h(move || px(editor_box_height(&s.body.get(), 0.0).max(140.0)))
        .bg(bg_code())
        .overflow_hidden()
        .border_t(move || {
            px(if s.note.with(String::is_empty) {
                0.0
            } else {
                1.0
            })
        })
        .border_t_color(border_subtle())
        .child(
            scroll()
                .element_ref(&doc_scroll)
                .size_full()
                .pl_3p5()
                .pr_5()
                .py_2p5()
                .child(doc_body(s.doc)),
        )
}

fn body_image_view(shown: Shown) -> impl IntoElement {
    ui_col()
        .px_3()
        .py_3()
        .gap_1p5()
        .items_center()
        .justify_center()
        .child(
            view()
                .w(move || px(shown.preview_w.get()))
                .h(move || px(shown.preview_h.get()))
                .min_w(px(64.0))
                .min_h(px(64.0))
                .flex_shrink_0()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_strong())
                .bg(bg_code())
                .overflow_hidden()
                .child(
                    image(move || shown.preview.get())
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::ScaleDown),
                ),
        )
        .child(when(
            move || !shown.image_caption.get().is_empty(),
            move || muted_line(move || shown.image_caption.get()),
        ))
}

fn body_plain_view(
    s: BodySide,
    shown: Shown,
    reset_key: Memo<(Option<u64>, usize)>,
) -> impl IntoElement {
    let divided = s.image_on(shown) || !s.note.get().is_empty();
    let plain_filtered = computed(move || {
        let q = s.search.get();
        let text = if s.hex.with(Vec::is_empty) {
            s.body.with(|raw| {
                if q.trim().is_empty() {
                    raw.clone()
                } else {
                    present::filter_body_lines(raw, &q).1
                }
            })
        } else {
            s.hex
                .with(|bytes| filtered_plain_body("", bytes, shown.pane_width.get(), &q))
        };
        let empty = text.is_empty();
        let line_count = body_line_count(&text);
        FilteredBodyView {
            text: SharedString::from(text),
            line_count,
            empty,
        }
    });
    when(
        move || !s.search.get().trim().is_empty() && plain_filtered.with(|p| p.empty),
        move || body_search_empty_state(s.search),
    )
    .otherwise(move || {
        let plain_scroll = element_ref();
        on_body_scroll_reset(reset_key, move || {
            plain_scroll.scroll_to_offset(px(0.0), false)
        });
        view()
            .w_full()
            .min_w(move || px(hex_area_width(shown.pane_width.get())))
            .on_layout(move |b: &Bounds<Points>| {
                let pane = b.size.width.0 + HEX_AREA_CHROME;
                if hex_cols_for_pane(pane) != hex_cols_for_pane(shown.pane_width.get_untracked()) {
                    shown.pane_width.set(pane);
                }
            })
            .bg(bg_code())
            .h(move || px(body_box_height(plain_filtered.with(|p| p.line_count))))
            .overflow_hidden()
            .border_t(move || px(if divided { 1.0 } else { 0.0 }))
            .border_t_color(border_subtle())
            .child(
                scroll()
                    .element_ref(&plain_scroll)
                    .size_full()
                    .child(ui_selectable_text(
                        mono(move || plain_filtered.with(|p| p.text.clone()))
                            .pl_3p5()
                            .pr_5()
                            .py_2()
                            .text_size(move || scaled_px(TEXT_SM))
                            .text_color(fg_primary()),
                    )),
            )
    })
}

fn filtered_code_memo(body: Signal<String>, search: Signal<String>) -> Memo<FilteredCodeBody> {
    computed(move || {
        search.with(|q| {
            let trimmed = q.trim();
            body.with(|raw| {
                if trimmed.is_empty() {
                    FilteredCodeBody {
                        text: SharedString::from(raw.clone()),
                        hits: 0,
                        filtered: false,
                        line_numbers: Arc::new(Vec::new()),
                    }
                } else {
                    let res = zniff_ui::body_search::filter_code_body_lines(raw, trimmed);
                    FilteredCodeBody {
                        text: SharedString::from(res.text),
                        hits: res.hits,
                        filtered: true,
                        line_numbers: res.line_numbers,
                    }
                }
            })
        })
    })
}

fn editor_line_numbers_for(filtered: &FilteredCodeBody) -> nsh_base::EditorLineNumbers {
    if !filtered.filtered {
        nsh_base::EditorLineNumbers::Lines
    } else if filtered.line_numbers.is_empty() {
        nsh_base::EditorLineNumbers::None
    } else {
        let nums = Arc::clone(&filtered.line_numbers);
        nsh_base::EditorLineNumbers::from_fn(move |idx| {
            nums.get(idx as usize)
                .map_or_else(SharedString::default, |n| SharedString::from(n.to_string()))
        })
    }
}

fn body_code_view(
    s: BodySide,
    shown: Shown,
    reset_key: Memo<(Option<u64>, usize)>,
) -> impl IntoElement {
    let divided = s.image_on(shown) || !s.note.get().is_empty();
    let filtered_code = filtered_code_memo(s.body, s.search);
    let no_match = move || filtered_code.with(|c| c.filtered && c.hits == 0);
    when(no_match, move || body_search_empty_state(s.search)).otherwise(move || {
        view()
            .border_t(move || px(if divided { 1.0 } else { 0.0 }))
            .border_t_color(border_subtle())
            .child(code_body_from_memo(
                filtered_code,
                s.code,
                reset_key,
                component_ref::<Editor>(),
            ))
    })
}

fn body_form_view(s: BodySide, shown: Shown) -> impl IntoElement {
    let no_match = move || {
        !s.search.get().trim().is_empty()
            && filtered_form_lines(&s.form.get(), &s.search.get()).is_empty()
    };
    when(no_match, move || body_search_empty_state(s.search)).otherwise(move || {
        detail_kv_rows(
            move || filtered_form_lines(&s.form.get(), &s.search.get()),
            shown.pane_width,
            false,
        )
    })
}

fn body_section_panes(
    s: BodySide,
    shown: Shown,
    folded: Signal<u8>,
    bit: u8,
    controls: Arc<Controls>,
    reset_key: Memo<(Option<u64>, usize)>,
) -> View {
    let active = move || !card_folded(folded, bit) && !s.loading.get();
    let no_tree_or_doc = move || active() && !s.doc_on() && !s.tree_on();
    let is_plain =
        move || s.form.with(Vec::is_empty) && !s.body.get().is_empty() && s.code.get().is_empty();
    let is_code =
        move || s.form.with(Vec::is_empty) && !s.body.get().is_empty() && !s.code.get().is_empty();
    view()
        .w_full()
        .child(when(
            move || !card_folded(folded, bit) && s.loading.get(),
            detail_loading_box,
        ))
        .child(when(
            move || active() && !s.note.get().is_empty(),
            move || body_note_banner(s, shown),
        ))
        .child(when(
            move || active() && s.doc_on(),
            move || body_doc_view(s, reset_key),
        ))
        .child(when(
            move || active() && s.tree_on(),
            move || {
                view()
                    .border_t(move || {
                        px(if s.note.with(String::is_empty) {
                            0.0
                        } else {
                            1.0
                        })
                    })
                    .border_t_color(border_subtle())
                    .child(json_tree_body(s.json, s.search, s.side, controls.clone()))
            },
        ))
        .child(when(
            move || no_tree_or_doc() && s.image_on(shown),
            move || body_image_view(shown),
        ))
        .child(when(
            move || no_tree_or_doc() && is_plain(),
            move || body_plain_view(s, shown, reset_key),
        ))
        .child(when(
            move || no_tree_or_doc() && is_code(),
            move || body_code_view(s, shown, reset_key),
        ))
        .child(when(
            move || no_tree_or_doc() && !s.form.with(Vec::is_empty),
            move || body_form_view(s, shown),
        ))
}

fn body_section_card(s: BodySide, ctx: BodyCardCtx, reset_key: Memo<(Option<u64>, usize)>) -> View {
    let (folded, bit, shown) = (ctx.folded, ctx.bit, ctx.shown);
    let can_search = move || {
        !card_folded(folded, bit)
            && !s.loading.get()
            && !s.doc_on()
            && (s.tree_on() || !s.form.with(Vec::is_empty) || !s.body.get().is_empty())
    };
    let (fold_c, bar_ctx, pane_c) = (ctx.controls.clone(), ctx.clone(), ctx.controls);
    let header = detail_card_header_bar(folded, bit)
        .flex_wrap()
        .gap_x_2()
        .gap_y_1p5()
        .child(
            card_fold_button(folded, bit, tr_opt(ctx.zh, ctx.en), move || {
                toggle_card_and_persist(folded, bit, &fold_c)
            })
            .flex_shrink_0()
            .max_w(relative(1.0))
            .overflow_hidden()
            .child(
                section_title(tr(ctx.zh, ctx.en))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail),
            )
            .child(body_bytes_badge(s)),
        )
        .child(when(
            move || !card_folded(folded, bit),
            move || body_toolbar(s, bar_ctx.clone(), can_search),
        ));
    detail_card_box()
        .child(header)
        .child(body_section_panes(s, shown, folded, bit, pane_c, reset_key))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn body_section(
    zh: &'static str,
    en: &'static str,
    body: Signal<String>,
    hex: Signal<Vec<u8>>,
    note: Signal<String>,
    code: Signal<String>,
    doc: Signal<Option<nsh_base::text_view::Document>>,
    form: Signal<Vec<HeaderLine>>,
    search: Signal<String>,
    embed_image: bool,
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    bit: u8,
    loading: Signal<bool>,
) -> impl IntoElement {
    let (preview_flag, json, doc_source, tree_flag, side, body_bytes, body_window) = if embed_image
    {
        (
            shown.res_doc_preview,
            shown.response_json,
            shown.response_doc_source,
            shown.res_json_tree,
            Side::Response,
            shown.response_body_bytes,
            shown.response_window,
        )
    } else {
        (
            shown.req_doc_preview,
            shown.request_json,
            shown.request_doc_source,
            shown.req_json_tree,
            Side::Request,
            shown.request_body_bytes,
            shown.request_window,
        )
    };
    let s = BodySide {
        body,
        hex,
        note,
        code,
        doc,
        doc_source,
        form,
        search,
        loading,
        preview_flag,
        json,
        tree_flag,
        body_bytes,
        body_window,
        side,
        embed_image,
    };
    let reset_key = computed(move || (selected.get(), s.body_window.get().offset));
    body_section_card(
        s,
        BodyCardCtx {
            zh,
            en,
            shown,
            controls,
            selected,
            baseline,
            folded,
            bit,
        },
        reset_key,
    )
}

pub(crate) fn body_window_page_state(w: TextWindow) -> (u32, u32) {
    let raw_total = w.total.div_ceil(BODY_DISPLAY_CAP).max(1) as u32;
    let total_pages = if w.has_prev() && w.has_more() {
        raw_total.max(3)
    } else if w.has_prev() || w.has_more() {
        raw_total.max(2)
    } else {
        1
    };
    let page = if !w.has_prev() {
        1
    } else if !w.has_more() {
        total_pages
    } else {
        ((w.offset / BODY_DISPLAY_CAP) as u32 + 1).clamp(2, total_pages - 1)
    };
    (page, total_pages)
}

pub(crate) fn body_window_nav(
    response: bool,
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
) -> impl IntoElement {
    let langs = ui_langs();
    let win = move || {
        if response {
            shown.response_window.get()
        } else {
            shown.request_window.get()
        }
    };
    let page_state = move || body_window_page_state(win());

    nsh_base::pagination()
        .compact(true)
        .items_center()
        .gap_1()
        .page(move || page_state().0)
        .total_pages(move || page_state().1)
        .accessibility_label(tr_opt("正文分片翻页", "Body window pagination"))
        .previous_accessibility_label(tr_opt("往前", "Previous"))
        .next_accessibility_label(tr_opt("往后", "Next"))
        .item_class(Some(SharedString::new_static(
            "hover:opacity-85 active:opacity-65 disabled:opacity-40 transition-opacity",
        )))
        .item_style(|s| {
            s.h(move || {
                if current_density().is_touch() {
                    control_height_px(ControlSize::Xs)
                } else {
                    control_height_px(ControlSize::Sm)
                }
            })
            .px_2()
            .rounded(px(ControlSize::Sm.radius()))
            .border_1()
            .border_color(border_control())
            .bg(bg_control())
            .items_center()
            .justify_center()
        })
        .render_item(move |st: &nsh_base::PaginationItemState| {
            let label = match st.kind {
                nsh_base::PaginationItemKind::Previous => tr("往前", "Previous"),
                nsh_base::PaginationItemKind::Next => tr("往后", "Next"),
                _ => return view().into_element(),
            };
            compact_control_text(label, TEXT_XS)
                .text_color(fg_secondary())
                .into_element()
        })
        .on_change(move |next_page: &u32| {
            let cur = page_state().0;
            if *next_page != cur {
                nudge_body_window(
                    shown,
                    &controls,
                    selected,
                    baseline,
                    ui_lang(langs),
                    response,
                    *next_page > cur,
                );
            }
        })
        .child(
            ui_mono_xs(move || {
                let (p, t) = page_state();
                SharedString::from(format!("{p} / {t}"))
            })
            .tabular_nums()
            .px_1()
            .text_color(fg_muted()),
        )
}

pub(crate) fn nudge_body_window(
    shown: Shown,
    controls: &Controls,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    lang: Lang,
    response: bool,
    forward: bool,
) {
    let w = if response {
        shown.response_window.get()
    } else {
        shown.request_window.get()
    };
    if (forward && !w.has_more()) || (!forward && !w.has_prev()) {
        return;
    }
    let next = if forward {
        w.end
    } else {
        w.offset.saturating_sub(BODY_DISPLAY_CAP)
    };
    if response {
        shown.response_offset.set(next);
    } else {
        shown.request_offset.set(next);
    }
    publish_detail_for_controls(&shown, controls, selected.get(), lang, baseline.get());
}

pub(crate) fn reset_body_offsets(shown: Shown) {
    if shown.request_offset.get_untracked() != 0 {
        shown.request_offset.set(0);
    }
    if shown.response_offset.get_untracked() != 0 {
        shown.response_offset.set(0);
    }
}

#[allow(unused_imports)]
pub(crate) use zniff_ui::primitives::{
    BODY_CHROME, BODY_LINE_H, BODY_LINES, body_box_height, body_line_count, editor_box_height,
    editor_wrap_cols, wrapped_line_count,
};

#[cfg(test)]
pub(crate) fn code_body(
    body: Signal<String>,
    code: Signal<String>,
    search: Signal<String>,
    reset_key: Memo<(Option<u64>, usize)>,
) -> impl IntoElement {
    code_body_with_ref(body, code, search, reset_key, component_ref::<Editor>())
}

#[cfg(test)]
pub(crate) fn code_body_with_ref(
    body: Signal<String>,
    code: Signal<String>,
    search: Signal<String>,
    reset_key: Memo<(Option<u64>, usize)>,
    editor_ref: ComponentRef<Editor>,
) -> impl IntoElement {
    let filtered_code = filtered_code_memo(body, search);
    code_body_from_memo(filtered_code, code, reset_key, editor_ref)
}

fn code_body_from_memo(
    filtered_code: Memo<FilteredCodeBody>,
    code: Signal<String>,
    reset_key: Memo<(Option<u64>, usize)>,
    editor_ref: ComponentRef<Editor>,
) -> impl IntoElement {
    let width = signal(0.0_f32);
    on_body_scroll_reset(reset_key, move || {
        if let Some(api) = editor_ref.api::<EditorApi>() {
            api.set_scroll_offset(Point::new(px(0.0), px(0.0)));
        }
    });
    ensure_highlighters_registered();
    guard_culled_pointer_events(view())
        .w_full()
        .h(move || filtered_code.with(|c| px(editor_box_height(&c.text, width.get()))))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if editor_wrap_cols(w) != editor_wrap_cols(width.get_untracked()) {
                width.set(w);
            }
        })
        .bg(bg_code())
        .overflow_hidden()
        .child(
            editor()
                .component_ref(&editor_ref)
                .value(move || filtered_code.with(|c| c.text.clone()))
                .read_only(true)
                .language(move || SharedString::from(code.get()))
                .line_numbers(move || filtered_code.with(editor_line_numbers_for))
                .folding(true)
                .soft_wrap(true)
                .font_size(move || scaled_px(12.0))
                .line_height(move || scaled_px(18.0))
                .scroll_beyond_last_line(false)
                .size_full(),
        )
}

pub(crate) fn doc_body(doc: Signal<Option<nsh_base::text_view::Document>>) -> impl IntoElement {
    dismiss_keyboard_on_touch(view().w_full()).child(
        nsh_base::text_view::text_view()
            .document(move || doc.get())
            .selectable(true)
            .render_image(
                |InContext(img, _): &InContext<
                    nsh_base::text_view::Image,
                    nsh_base::text_view::TextViewImageContext,
                >| {
                    let label = if img.alt.is_empty() {
                        format!("[img: {}]", img.src)
                    } else {
                        format!("[img: {} ({})]", img.alt, img.src)
                    };
                    mono(label).text_size(px(TEXT_XS)).text_color(fg_muted())
                },
            ),
    )
}

macro_rules! style_active_chip {
    ($el:expr, $active:expr, $zh:expr, $en:expr) => {{
        let (on_bg, rest_bg, hov_on, act_on, fg_on) = chip_palette(true);
        $el.h(px(ControlSize::Xs.height()))
            .bg(move || if $active() { on_bg } else { rest_bg })
            .hover(move |s| {
                s.bg(move || {
                    if $active() {
                        hov_on
                    } else {
                        bg_control_hover()
                    }
                })
            })
            .active(move |s| {
                s.bg(move || {
                    if $active() {
                        act_on
                    } else {
                        bg_control_active()
                    }
                })
            })
            .transition_colors()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_out()
            .focus_visible(apply_focus_ring)
            .flex_row()
            .items_center()
            .child(
                ui_xs(tr($zh, $en))
                    .number_of_lines(1)
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(move || if $active() { fg_on } else { fg_secondary() }),
            )
    }};
}

pub(crate) fn doc_preview_chip(
    preview: Signal<bool>,
    doc: Signal<Option<nsh_base::text_view::Document>>,
    doc_source: Signal<Option<DocSource>>,
) -> impl IntoElement {
    let active = move || preview.get() && doc.with(Option::is_some);
    style_active_chip!(
        toggle()
            .pressed(active)
            .px_2()
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(move || if active() {
                accent_blue()
            } else {
                border_control()
            })
            .accessibility_label(tr_opt("预览", "Preview"))
            .on_change(move |next: &bool| {
                if !*next {
                    preview.set(false);
                    return;
                }
                if doc.with_untracked(Option::is_none)
                    && let Some(src) = doc_source.get_untracked()
                {
                    let parsed = present::parse_text_view_doc(
                        src.content_type.as_deref(),
                        src.text.as_bytes(),
                    );
                    if parsed.is_some() {
                        doc.set(parsed);
                        preview.set(true);
                    } else {
                        doc_source.set(None);
                        preview.set(false);
                    }
                    return;
                }
                preview.set(doc.with_untracked(Option::is_some));
            }),
        active,
        "预览",
        "Preview"
    )
}

pub(crate) fn pretty_switch(
    shown: Shown,
    preview: Signal<bool>,
    json: Signal<Option<JsonBody>>,
    tree_flag: Signal<bool>,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
) -> impl IntoElement {
    let (r_pretty, r_tree, r_raw) = (element_ref(), element_ref(), element_ref());
    let target_ref = move || {
        if preview.get() {
            None
        } else if tree_flag.get() {
            json.with(Option::is_some).then_some(r_tree)
        } else if shown.pretty.get() {
            Some(r_pretty)
        } else {
            Some(r_raw)
        }
    };
    ui_segmented_tabs_track(tr_opt("正文视图", "Body view"))
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
        .child(pretty_chip(
            r_pretty,
            shown,
            preview,
            tree_flag,
            controls.clone(),
            selected,
            baseline,
            true,
            "美化",
            "Pretty",
        ))
        .child(when(
            move || json.with(Option::is_some),
            move || tree_chip(r_tree, preview, tree_flag),
        ))
        .child(pretty_chip(
            r_raw, shown, preview, tree_flag, controls, selected, baseline, false, "原文", "Raw",
        ))
}

fn body_mode_chip(
    item_ref: ElementRef,
    zh: &'static str,
    en: &'static str,
    is_active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_tracked_tab(
        item_ref,
        is_active,
        on_press,
        ui_xs(tr(zh, en))
            .number_of_lines(1)
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(move || ui_pick(is_active(), fg_primary(), fg_secondary())),
    )
}

fn tree_chip(
    item_ref: ElementRef,
    preview: Signal<bool>,
    tree_flag: Signal<bool>,
) -> impl IntoElement {
    body_mode_chip(
        item_ref,
        "树形",
        "Tree",
        move || !preview.get() && tree_flag.get(),
        move || {
            preview.set(false);
            tree_flag.set(true);
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn pretty_chip(
    item_ref: ElementRef,
    shown: Shown,
    preview: Signal<bool>,
    tree_flag: Signal<bool>,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    on: bool,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    let langs = ui_langs();
    let is_active = move || !preview.get() && !tree_flag.get() && shown.pretty.get() == on;
    body_mode_chip(item_ref, zh, en, is_active, move || {
        let changed = shown.pretty.get() != on;
        preview.set(false);
        tree_flag.set(false);
        if changed {
            shown.pretty.set(on);
            reset_body_offsets(shown);
            publish_detail_for_controls(
                &shown,
                &controls,
                selected.get(),
                ui_lang(langs),
                baseline.get(),
            );
        }
    })
}
