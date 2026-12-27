//! Mobile Body inspector panel: Request/Response switcher, structured vs raw mode chips,
//! inline raster image preview, JSON tree, form KV breakdown, search filtering, and Copy Body.

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_ui::appearance::scaled_px;
use zniff_ui::body_search::{
    BodySearchSignals, body_search_empty_state, body_search_view, filtered_form_lines,
    filtered_plain_body,
};
use zniff_ui::context::{set_clipboard, tr, tr_opt, ui_lang};
use zniff_ui::icon::Glyph;
use zniff_ui::json_tree::json_tree_panel;
use zniff_ui::kit::{
    CodeEditorOpts, RADIUS_GROUP_TOUCH, SegmentedTone, TypeRole, UI_WEIGHT_MEDIUM, apply_type_role,
    ui_chip, ui_col, ui_group_section, ui_icon_chip, ui_inset_group, ui_pick,
    ui_readonly_code_editor, ui_row, ui_row_between, ui_segmented_radio_track,
    ui_sliding_indicator, ui_tracked_radio,
};
use zniff_ui::theme::{bg_grouped_cell, border_control, fg_muted, fg_primary};

use crate::state::MobileAppState;
use crate::ui_helpers::{empty_cell_row, tappable_kv_row};

/// Body section inside the detail inspector supporting Request/Response, Tree/Form/Preview vs Raw, and copy.
pub fn body_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let derived = state.detail_derived;
    let side = state.body_side;
    let search = state.body_search;

    let search_signals = BodySearchSignals {
        search,
        body: derived.body_text,
        hex: derived.body_hex,
        form: derived.body_form,
        json: derived.body_json,
        tree_flag: state.body_tree_mode,
        pane_width: state.window_width,
    };

    ui_col()
        .w_full()
        .gap_3()
        .child(body_side_segmented_bar(state.clone(), side, langs))
        .child(body_search_view(
            search_signals,
            || false,
            computed(|| false),
            || {},
        ))
        .child(body_toolbar_row(state.clone(), langs))
        .child(body_content_pane(state, side, search, langs))
}

fn body_side_segmented_bar(
    state: MobileAppState,
    side: Signal<u8>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let req_ref = element_ref();
    let res_ref = element_ref();
    let target_ref = move || {
        if side.get() == 0 {
            Some(req_ref)
        } else {
            Some(res_ref)
        }
    };
    let mk_radio = move |value: u8, item_ref: ElementRef, zh: &'static str, en: &'static str| {
        let st = state.clone();
        ui_tracked_radio(
            item_ref,
            move || side.get() == value,
            tr_opt(zh, en),
            move || st.set_body_side(value),
            apply_type_role(text(tr(zh, en)), TypeRole::Caption)
                .text_size(move || scaled_px(13.5))
                .style_with(move |s| {
                    s.font_weight(if side.get() == value {
                        FontWeight::SEMIBOLD
                    } else {
                        UI_WEIGHT_MEDIUM
                    })
                })
                .number_of_lines(1)
                .text_color(move || {
                    let _ = langs.get();
                    ui_pick(side.get() == value, fg_primary(), fg_muted())
                }),
        )
        .flex_1()
        .min_w(px(0.0))
        .items_stretch()
    };

    ui_segmented_radio_track(tr_opt("正文方向", "Body side"))
        .w_full()
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
        .child(mk_radio(0, req_ref, "请求正文", "Request"))
        .child(mk_radio(1, res_ref, "响应正文", "Response"))
}

fn body_toolbar_row(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let d = state.detail_derived;
    let raw_mode = state.body_raw_mode;
    let json_sig = d.body_json;
    let form_sig = d.body_form;
    let image_sig = d.body_image_uri;
    let empty_sig = d.body_empty;

    let has_structured = move || {
        image_sig.with(Option::is_some)
            || json_sig.with(Option::is_some)
            || !form_sig.with(Vec::is_empty)
    };
    let can_copy = move || !empty_sig.get() || image_sig.with(Option::is_some);
    let mode_state = state.clone();
    let copy_state = state;

    when(
        move || has_structured() || can_copy(),
        move || {
            let m_st = mode_state.clone();
            let cp_st = copy_state.clone();
            ui_row_between()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    when(has_structured, move || {
                        let st_struct = m_st.clone();
                        let st_raw = m_st.clone();
                        ui_row()
                            .gap_2()
                            .items_center()
                            .child(
                                ui_chip(
                                    move || {
                                        structured_mode_label(
                                            ui_lang(langs),
                                            image_sig.with(Option::is_some),
                                            json_sig.with(Option::is_some),
                                        )
                                    },
                                    move || !raw_mode.get(),
                                    false,
                                )
                                .test_id("body-structured-btn")
                                .on_press(move || st_struct.set_body_raw_mode(false)),
                            )
                            .child(
                                ui_chip(tr("原文", "Raw"), move || raw_mode.get(), false)
                                    .test_id("body-raw-btn")
                                    .on_press(move || st_raw.set_body_raw_mode(true)),
                            )
                    })
                    .otherwise(|| view().into_element()),
                )
                .child(when(can_copy, move || {
                    let st = cp_st.clone();
                    ui_icon_chip(Glyph::Copy, tr("复制正文", "Copy Body"), move || {
                        copy_current_body(&st);
                    })
                    .test_id("body-copy-btn")
                }))
        },
    )
}

fn structured_mode_label(lang: Lang, has_image: bool, has_json: bool) -> SharedString {
    match (has_image, has_json, lang) {
        (true, _, Lang::Zh) => SharedString::from("预览"),
        (true, _, Lang::En) => SharedString::from("Preview"),
        (false, true, Lang::Zh) => SharedString::from("树形"),
        (false, true, Lang::En) => SharedString::from("Tree"),
        (false, false, Lang::Zh) => SharedString::from("表单"),
        (false, false, Lang::En) => SharedString::from("Form"),
    }
}

fn copy_current_body(state: &MobileAppState) {
    let d = state.detail_derived;
    let body = d.body_text.get_untracked();
    let copied = if !body.is_empty() {
        body
    } else {
        d.body_hex.with_untracked(|hex| {
            if hex.is_empty() {
                String::new()
            } else {
                present::hex_dump_raw(hex)
            }
        })
    };
    if !copied.is_empty() {
        set_clipboard(copied);
        state.notify("已复制正文", "Copied body", false);
    }
}

fn body_content_pane(
    state: MobileAppState,
    side: Signal<u8>,
    search: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let d = state.detail_derived;
    let raw_mode = state.body_raw_mode;
    let json_sig = d.body_json;
    let form_sig = d.body_form;
    let image_sig = d.body_image_uri;

    let raw_state = state.clone();
    let json_state = state.clone();
    let form_state = state;

    when(
        move || raw_mode.get(),
        move || raw_body_editor_or_empty(raw_state.clone(), side, search, langs),
    )
    .otherwise(move || {
        let j_st = json_state.clone();
        let f_st = form_state.clone();
        let r_st = json_state.clone();
        when(
            move || image_sig.with(Option::is_some),
            move || image_preview_card(d.body_image_uri, d.body_image_meta),
        )
        .otherwise(move || {
            let j_st = j_st.clone();
            let f_st = f_st.clone();
            let r_st = r_st.clone();
            when(
                move || json_sig.with(Option::is_some),
                move || {
                    let cp = j_st.clone();
                    json_tree_panel(json_sig, search, move |copied| {
                        set_clipboard(copied);
                        cp.notify("已复制 JSON 值", "Copied JSON value", false);
                    })
                },
            )
            .otherwise(move || {
                let f_st = f_st.clone();
                let r_st = r_st.clone();
                when(
                    move || !form_sig.with(Vec::is_empty),
                    move || form_fields_card(f_st.clone(), form_sig, search, langs),
                )
                .otherwise(move || raw_body_editor_or_empty(r_st.clone(), side, search, langs))
            })
        })
    })
}

fn image_preview_card(
    image_uri: Signal<Option<SharedString>>,
    image_meta: Signal<Option<String>>,
) -> impl IntoElement {
    ui_inset_group(vec![
        ui_col()
            .w_full()
            .px_4()
            .py_4()
            .gap_2()
            .items_center()
            .justify_center()
            .child(
                view()
                    .w_full()
                    .max_h(px(240.0))
                    .min_h(px(72.0))
                    .rounded(px(RADIUS_GROUP_TOUCH))
                    .border_1()
                    .border_color(border_control())
                    .bg(bg_grouped_cell())
                    .overflow_hidden()
                    .items_center()
                    .justify_center()
                    .child(
                        image(move || image_uri.get().unwrap_or_default())
                            .w_full()
                            .h(px(200.0))
                            .object_fit(ResizeMode::ScaleDown),
                    ),
            )
            .child(when(
                move || image_meta.with(Option::is_some),
                move || {
                    apply_type_role(
                        text(move || SharedString::from(image_meta.get().unwrap_or_default())),
                        TypeRole::Caption,
                    )
                    .tabular_nums()
                    .text_color(fg_muted())
                },
            ))
            .into_element(),
    ])
}

fn form_fields_card(
    state: MobileAppState,
    form_sig: Signal<Vec<zniff_ui::primitives::HeaderLine>>,
    search: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let list_state = state;
    ui_group_section(
        Some(
            (move || {
                let count = form_sig.with(Vec::len);
                match ui_lang(langs) {
                    Lang::Zh => SharedString::from(format!("表单字段 · {count}")),
                    Lang::En => SharedString::from(format!("Form Fields · {count}")),
                }
            })
            .into_reactive(),
        ),
        None,
        dynamic(move || {
            let q = search.get();
            let lines = form_sig.with(|all| filtered_form_lines(all, &q));
            if lines.is_empty() {
                return ui_inset_group(vec![empty_cell_row(tr(
                    "无匹配的表单字段",
                    "No matching form fields",
                ))])
                .into_element();
            }
            ui_inset_group(
                lines
                    .into_iter()
                    .map(|line| {
                        let st = list_state.clone();
                        let name_toast = line.name.clone();
                        let value_copy = line.value.clone();
                        tappable_kv_row(line.name, line.value, None, true, move || {
                            set_clipboard(value_copy.clone());
                            st.notify(
                                &format!("已复制 {name_toast}"),
                                &format!("Copied {name_toast}"),
                                false,
                            );
                        })
                    })
                    .collect(),
            )
            .into_element()
        }),
    )
}

fn raw_body_editor_or_empty(
    state: MobileAppState,
    side: Signal<u8>,
    search: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let d = state.detail_derived;
    let pane_w = state.window_width;
    let body_sig = d.body_text;
    let body_empty = d.body_empty;
    let body_hex = d.body_hex;
    let lang_sig = d.body_lang;

    when(
        move || body_empty.get(),
        move || {
            ui_inset_group(vec![empty_cell_row(move || {
                let lang = ui_lang(langs);
                match (side.get() == 0, lang) {
                    (true, Lang::Zh) => SharedString::from("当前请求无请求正文"),
                    (true, Lang::En) => SharedString::from("No request body"),
                    (false, Lang::Zh) => SharedString::from("当前请求无响应正文"),
                    (false, Lang::En) => SharedString::from("No response body"),
                }
            })])
        },
    )
    .otherwise(move || {
        let displayed = computed(move || {
            body_hex
                .with(|hex| filtered_plain_body(&body_sig.get(), hex, pane_w.get(), &search.get()))
        });
        when(
            move || !search.with(|q| q.trim().is_empty()) && displayed.with(String::is_empty),
            move || body_search_empty_state(search),
        )
        .otherwise(move || {
            view()
                .w_full()
                .h(move || px((window().height.0 * 0.5).max(280.0)))
                .rounded(px(RADIUS_GROUP_TOUCH))
                .bg(bg_grouped_cell())
                .overflow_hidden()
                .child(ui_readonly_code_editor(
                    move || Some(SharedString::from(displayed.get())),
                    move || {
                        if !search.with(|q| q.trim().is_empty()) || !body_hex.with(Vec::is_empty) {
                            Some(SharedString::from("txt"))
                        } else {
                            lang_sig.get()
                        }
                    },
                    CodeEditorOpts {
                        read_only: true,
                        line_numbers: false,
                        folding: false,
                        soft_wrap: true,
                        font_size: 13.0,
                        line_height: 19.0,
                    },
                ))
        })
    })
}
