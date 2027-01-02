use super::*;
use nsh_core::element::{LinkedSignal, linked_signal};

pub fn filter_catalog_context() -> Signal<FilterSuggestionsCatalog> {
    use_context::<Signal<FilterSuggestionsCatalog>>()
        .unwrap_or_else(|| signal(FilterSuggestionsCatalog::default()))
}

fn filter_syntax_error_text(first_error: Memo<Option<FilterSyntaxError>>) -> Text {
    let langs = ui_langs();
    text(move || -> SharedString {
        let lang = ui_lang(langs);
        first_error
            .get()
            .map(|err| format_filter_syntax_error(lang, &err))
            .unwrap_or_default()
            .into()
    })
    .number_of_lines(1)
    .text_size(move || {
        scaled_px(if current_density().is_touch() {
            13.0
        } else {
            TEXT_XS
        })
    })
    .text_color(status_err_fg())
}

/// Compact inline syntax error strip shown directly below a filter input when syntax errors exist.
pub fn filter_syntax_error_strip(value: Signal<String>) -> impl IntoElement {
    let first_error = computed(move || validate_filter_syntax(&value.get()).into_iter().next());
    when(
        move || first_error.get().is_some(),
        move || {
            view()
                .w_full()
                .px(px(LIST_INSET))
                .py_1()
                .flex_row()
                .items_center()
                .gap_1p5()
                .bg(status_err_bg())
                .border_b_1()
                .border_b_color(border_strong())
                .child(filter_syntax_error_text(first_error))
        },
    )
}

/// Compact inline syntax error text for inside popovers (like the primary Filter Expression field).
pub fn filter_syntax_error_inline(value: Signal<String>) -> impl IntoElement {
    let first_error = computed(move || validate_filter_syntax(&value.get()).into_iter().next());
    when(
        move || first_error.get().is_some(),
        move || filter_syntax_error_text(first_error),
    )
}

#[derive(Clone, Copy)]
struct AssistCtx {
    value: Signal<String>,
    open: LinkedSignal<bool>,
    selected_idx: LinkedSignal<Option<usize>>,
    focus_ref: ElementRef,
}

fn accept_assist_pick(ctx: AssistCtx, item: &FilterSuggestion) {
    ctx.value
        .set(apply_filter_suggestion(&ctx.value.get_untracked(), item));
    ctx.selected_idx.set(None);
    ctx.open.set(!item.append_space);
    ctx.focus_ref.focus();
}

fn handle_assist_key(key: &str, ctx: AssistCtx, suggestions: Memo<Vec<FilterSuggestion>>) {
    if key == "Escape" {
        ctx.open.set(false);
        ctx.selected_idx.set(None);
    } else if key == "ArrowDown" || key == "ArrowUp" {
        ctx.open.set(true);
        let count = suggestions.with_untracked(Vec::len);
        if count > 0 {
            ctx.selected_idx.update(|s| {
                *s = Some(match (key == "ArrowDown", *s) {
                    (true, Some(i)) => (i + 1) % count,
                    (true, None) => 0,
                    (false, Some(0) | None) => count - 1,
                    (false, Some(i)) => i - 1,
                });
            });
        }
    } else if key == "Tab"
        && ctx.open.get_untracked()
        && let Some(item) = suggestions.with_untracked(|list| {
            list.get(ctx.selected_idx.get_untracked().unwrap_or(0))
                .cloned()
        })
    {
        accept_assist_pick(ctx, &item);
    }
}

fn filter_assist_overlay(
    anchor: ElementRef,
    ctx: AssistCtx,
    suggestions: Memo<Vec<FilterSuggestion>>,
) -> impl IntoElement {
    overlay()
        .anchor(&anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .on_press_outside(move |_: &Point<Points>| {
            ctx.open.set(false);
            ctx.selected_idx.set(None);
        })
        .on_cancel(move || {
            ctx.open.set(false);
            ctx.selected_idx.set(None);
        })
        .child(filter_autocomplete_popup(suggestions, ctx))
}

fn handle_assist_submit(ctx: AssistCtx, suggestions: Memo<Vec<FilterSuggestion>>) {
    if ctx.open.get_untracked()
        && let Some(idx) = ctx.selected_idx.get_untracked()
        && let Some(item) = suggestions.with_untracked(|list| list.get(idx).cloned())
    {
        accept_assist_pick(ctx, &item);
    } else {
        ctx.open.set(false);
        ctx.selected_idx.set(None);
    }
}

/// Filter input with inline red syntax error border and anchored prefix/value autocomplete dropdown.
pub fn filter_assist_input(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    pad_right_when_non_empty: f32,
    focus_ref: ElementRef,
) -> impl IntoElement {
    let langs = ui_langs();
    let catalog = filter_catalog_context();
    let anchor = element_ref();
    let ctx = AssistCtx {
        value,
        open: linked_signal(move || {
            let _ = value.get();
            false
        }),
        selected_idx: linked_signal(move || {
            let _ = value.get();
            None
        }),
        focus_ref,
    };
    let has_error = computed(move || !validate_filter_syntax(&value.get()).is_empty());
    let suggestions = computed(move || {
        catalog.with(|cat| suggest_filter_completions(&value.get(), cat, ui_lang(langs)))
    });
    let placeholder_rx = placeholder.into_reactive();
    let label_rx = placeholder_rx.clone();

    view()
        .element_ref(&anchor)
        .w_full()
        .relative()
        .flex_row()
        .items_center()
        .child(
            ui_text_input(
                value,
                move || SharedString::from(label_rx.get()),
                placeholder_rx,
                move |text| {
                    ctx.value.set(text.to_string());
                    ctx.selected_idx.set(None);
                    ctx.open.set(true);
                },
            )
            .element_ref(&focus_ref)
            .h(move || {
                if current_density().is_touch() {
                    scaled_px(TOUCH_ROW_MIN_PT)
                } else {
                    scaled_px(height)
                }
            })
            .text_size(move || {
                if current_density().is_touch() {
                    scaled_px(15.0)
                } else {
                    scaled_px(TEXT_SM)
                }
            })
            .style_with(|s| {
                if current_density().is_touch() {
                    s.font_family(move || {
                        theme().font_mono.clone().unwrap_or_else(|| "Menlo".into())
                    })
                } else {
                    s
                }
            })
            .pr(move || {
                px(if value.get().is_empty() {
                    14.0
                } else {
                    pad_right_when_non_empty
                })
            })
            .border(move || {
                px(if !current_density().is_touch() || has_error.get() {
                    1.0
                } else {
                    0.0
                })
            })
            .border_color(move || {
                if has_error.get() {
                    status_err_fg()
                } else {
                    border_control()
                }
            })
            .focus(move |s| {
                s.border(move || {
                    px(if current_density().is_touch() && !has_error.get() {
                        2.0
                    } else {
                        1.0
                    })
                })
                .border_color(move || {
                    if has_error.get() {
                        status_err_fg()
                    } else if current_density().is_touch() {
                        focus_ring()
                    } else {
                        accent_blue()
                    }
                })
            })
            .on_focus(move || {
                ctx.selected_idx.set(None);
                ctx.open.set(true);
            })
            .on_key_press(move |key: &str| handle_assist_key(key, ctx, suggestions))
            .on_submit(move |_: &str| handle_assist_submit(ctx, suggestions)),
        )
        .child(when(
            move || ctx.open.get() && !suggestions.with(Vec::is_empty),
            move || filter_assist_overlay(anchor, ctx, suggestions),
        ))
}

fn filter_autocomplete_popup(
    suggestions: Memo<Vec<FilterSuggestion>>,
    ctx: AssistCtx,
) -> impl IntoElement {
    view()
        .w(px(300.0))
        .max_w(move || px((window().width.0 - 24.0).max(200.0)))
        .p_1()
        .rounded(px(RADIUS_LG))
        .bg(move || {
            if current_density().is_touch() {
                touch_grouped_cell_bg()
            } else {
                bg_card()
            }
        })
        .border_1()
        .border_color(border_strong())
        .shadow_lg()
        .flex_col()
        .child(scroll().w_full().max_h(px(260.0)).child(dynamic(move || {
            let mut col = view().w_full().flex_col().gap_0p5();
            for (idx, item) in suggestions.get().into_iter().enumerate() {
                let pick = item.clone();
                let is_selected = move || ctx.selected_idx.get() == Some(idx);
                col = col.child(
                    ui_row_button(is_selected, move || accept_assist_pick(ctx, &pick))
                        .h(move || {
                            if current_density().is_touch() {
                                px(TOUCH_TARGET_MIN_PT)
                            } else {
                                px(26.0)
                            }
                        })
                        .px_2()
                        .py_0()
                        .border_color(AdaptiveColor::TRANSPARENT)
                        .accessibility_label(item.insert_token.clone())
                        .child(
                            mono(item.label)
                                .flex_1()
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Tail)
                                .text_size(move || {
                                    scaled_px(if current_density().is_touch() {
                                        14.0
                                    } else {
                                        TEXT_SM
                                    })
                                })
                                .text_color(move || {
                                    if is_selected() {
                                        accent_blue_text()
                                    } else {
                                        fg_primary()
                                    }
                                }),
                        )
                        .child(
                            text(item.hint)
                                .flex_shrink_0()
                                .number_of_lines(1)
                                .text_size(move || {
                                    scaled_px(if current_density().is_touch() {
                                        12.5
                                    } else {
                                        TEXT_XS
                                    })
                                })
                                .text_color(fg_muted()),
                        ),
                );
            }
            Some(col)
        })))
}
