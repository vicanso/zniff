//! Multipart/form-data builder controls and editable part rows for Compose.

#[allow(unused_imports)]
use super::*;
use crate::multipart_build::MultipartPartKind;

pub(crate) fn compose_body_mode_switch(
    compose: Compose,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (r_raw, r_mp) = (element_ref(), element_ref());
    let target_ref = move || {
        Some(if compose.body_mode.get() == ComposeBodyMode::Multipart {
            r_mp
        } else {
            r_raw
        })
    };
    let is_raw = move || compose.body_mode.get() == ComposeBodyMode::Raw;
    let is_mp = move || compose.body_mode.get() == ComposeBodyMode::Multipart;
    let (c_raw, c_mp) = (controls.clone(), controls);
    ui_segmented_radio_track(tr_opt("请求正文模式", "Request body mode"))
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
        .child(ui_tracked_radio(
            r_raw,
            is_raw,
            tr_opt("原文", "Raw"),
            move || {
                c_raw.hub.touch_break();
                switch_compose_body_mode(compose, ComposeBodyMode::Raw);
            },
            ui_xs(tr("原文", "Raw"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(is_raw(), accent_blue_text(), fg_secondary())),
        ))
        .child(ui_tracked_radio(
            r_mp,
            is_mp,
            tr_opt("Multipart", "Multipart"),
            move || {
                c_mp.hub.touch_break();
                switch_compose_body_mode(compose, ComposeBodyMode::Multipart);
            },
            ui_xs(tr("Multipart", "Multipart"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(is_mp(), accent_blue_text(), fg_secondary())),
        ))
}

pub(crate) fn compose_multipart_builder(
    compose: Compose,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let c_add = controls.clone();
    let c_empty = controls.clone();
    let c_rows = controls;
    ui_col()
        .w_full()
        .gap_2()
        .child(
            ui_row_between()
                .flex_wrap()
                .gap_1p5()
                .child(
                    ui_xs(tr(
                        "发送时自动生成 boundary 并更新 Content-Type 请求头。",
                        "Sending generates boundary and updates Content-Type.",
                    ))
                    .flex_1()
                    .min_w(px(140.0))
                    .text_color(fg_muted()),
                )
                .child(multipart_add_button(compose, c_add)),
        )
        .child(when(
            move || !compose.multipart_error.get().is_empty(),
            move || {
                ui_banner(
                    BadgeTone::Err,
                    ui_banner_text(BadgeTone::Err, move || compose.multipart_error.get()),
                )
            },
        ))
        .child(
            when(
                move || compose.multipart_parts.with(Vec::is_empty),
                move || multipart_empty_box(compose, c_empty.clone()),
            )
            .otherwise(move || {
                let c_list = c_rows.clone();
                ui_col().w_full().gap_1p5().child(each(
                    move || compose.multipart_parts.get(),
                    |row| row.id,
                    move |item, _| multipart_part_row(compose, c_list.clone(), item),
                ))
            }),
        )
}

fn multipart_add_button(compose: Compose, controls: Arc<Controls>) -> impl IntoElement {
    ui_button(ButtonVariant::Outline, ControlSize::Xs)
        .h(move || scaled_px(24.0))
        .px_2()
        .gap_1()
        .on_press(move || {
            controls.hub.touch_break();
            add_multipart_part(compose);
        })
        .child(glyph_px(11.0, || Glyph::Plus, || color(fg_secondary())))
        .child(compact_control_text(tr("添加字段", "Add part"), TEXT_XS).text_color(fg_secondary()))
}

fn multipart_empty_box(compose: Compose, controls: Arc<Controls>) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .flex_wrap()
        .gap_2()
        .px_3()
        .py_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .child(
            ui_xs(tr(
                "暂无表单字段，点击「添加字段」新增文本或文件项。",
                "No form parts yet. Click Add part to attach text or a file.",
            ))
            .flex_1()
            .min_w(px(140.0))
            .text_color(fg_muted()),
        )
        .child(multipart_add_button(compose, controls))
}

fn mp_input(
    value: impl IntoReactive<String> + 'static,
    a11y: impl Fn() -> String + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    ui_text_input_sized(
        value,
        move || SharedString::from(a11y()),
        placeholder,
        26.0,
        false,
        on_change,
    )
    .text_size(move || scaled_px(12.0))
}

fn multipart_kind_switch(
    compose: Compose,
    controls: Arc<Controls>,
    row_id: u64,
    item: ReadSignal<ComposeMultipartRow>,
) -> impl IntoElement {
    let (r_text, r_file) = (element_ref(), element_ref());
    let is_text = move || item.with(|r| r.kind == MultipartPartKind::Text);
    let is_file = move || item.with(|r| r.kind == MultipartPartKind::File);
    let target_ref = move || Some(if is_file() { r_file } else { r_text });
    let (c_text, c_file) = (controls.clone(), controls);
    ui_segmented_radio_track(tr_opt("字段类型", "Part kind"))
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
        .child(ui_tracked_radio(
            r_text,
            is_text,
            tr_opt("文本", "Text"),
            move || {
                c_text.hub.touch_break();
                update_multipart_part(compose, row_id, |r| r.kind = MultipartPartKind::Text);
            },
            ui_xs(tr("文本", "Text"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(is_text(), accent_blue_text(), fg_secondary())),
        ))
        .child(ui_tracked_radio(
            r_file,
            is_file,
            tr_opt("文件", "File"),
            move || {
                c_file.hub.touch_break();
                update_multipart_part(compose, row_id, |r| r.kind = MultipartPartKind::File);
            },
            ui_xs(tr("文件", "File"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(is_file(), accent_blue_text(), fg_secondary())),
        ))
}

#[cfg(not(target_arch = "wasm32"))]
fn multipart_file_picker_button(
    compose: Compose,
    controls: Arc<Controls>,
    row_id: u64,
) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "选择要上传的本地文件",
            "Choose a local file to attach",
        ))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .h(move || scaled_px(26.0))
                .px_2()
                .on_press(move || {
                    controls.hub.touch_break();
                    spawn_detached(async move {
                        if let DialogOutcome::Picked(path) =
                            pick_file_after_paint(open_files_dialog()).await
                        {
                            update_multipart_part(compose, row_id, |r| {
                                r.kind = MultipartPartKind::File;
                                r.value = path.display().to_string();
                            });
                        }
                    });
                })
                .child(
                    compact_control_text(tr("选择文件…", "Choose file…"), TEXT_XS)
                        .text_color(fg_secondary()),
                ),
        )
}

fn multipart_part_row_header(
    compose: Compose,
    controls: Arc<Controls>,
    item: ReadSignal<ComposeMultipartRow>,
    row_id: u64,
) -> impl IntoElement {
    let (c_name, c_kind, c_rm) = (controls.clone(), controls.clone(), controls);
    ui_row()
        .w_full()
        .items_center()
        .gap_1p5()
        .child(view().flex_1().min_w(px(96.0)).child(mp_input(
            move || item.with(|r| r.name.clone()),
            tr("字段名", "Field name"),
            tr("字段名（如 file）", "Field name (e.g. file)"),
            move |next| {
                c_name.hub.touch_break();
                update_multipart_part(compose, row_id, |r| r.name = next.to_string());
            },
        )))
        .child(multipart_kind_switch(compose, c_kind, row_id, item))
        .child(
            view()
                .flex_shrink_0()
                .tooltip(label_tip("移除此字段", "Remove this part"))
                .child(
                    ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .w(move || scaled_px(26.0))
                        .h(move || scaled_px(26.0))
                        .accessibility_label(tr_opt("移除字段", "Remove part"))
                        .on_press(move || {
                            c_rm.hub.touch_break();
                            remove_multipart_part(compose, row_id);
                        })
                        .child(glyph_px(12.0, || Glyph::Close, || color(fg_muted()))),
                ),
        )
}

fn multipart_part_value_row(
    compose: Compose,
    controls: Arc<Controls>,
    item: ReadSignal<ComposeMultipartRow>,
    row_id: u64,
    is_file: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let (c_val, c_ct, c_pick) = (controls.clone(), controls.clone(), controls);
    #[cfg(target_arch = "wasm32")]
    let _ = c_pick;
    let value_a11y = move || {
        let l = ui_lang(langs);
        if is_file() {
            t(l, "文件路径", "File path").to_string()
        } else {
            t(l, "字段值", "Field value").to_string()
        }
    };
    let value_ph = move || {
        let l = ui_lang(langs);
        if is_file() {
            t(l, "本地文件路径", "Local file path").to_string()
        } else {
            t(l, "字段值", "Field value").to_string()
        }
    };
    let row = ui_row()
        .w_full()
        .items_center()
        .gap_1p5()
        .child(view().flex_1().min_w(px(120.0)).child(mp_input(
            move || item.with(|r| r.value.clone()),
            value_a11y,
            value_ph,
            move |next| {
                c_val.hub.touch_break();
                update_multipart_part(compose, row_id, |r| r.value = next.to_string());
            },
        )))
        .child(when(
            move || !is_file(),
            move || {
                let c_ct = c_ct.clone();
                view().w(px(156.0)).flex_shrink_0().child(mp_input(
                    move || item.with(|r| r.content_type.clone()),
                    tr("Content-Type", "Content-Type"),
                    tr("Content-Type（可选）", "Content-Type (optional)"),
                    move |next| {
                        c_ct.hub.touch_break();
                        update_multipart_part(compose, row_id, |r| {
                            r.content_type = next.to_string();
                        });
                    },
                ))
            },
        ));
    desktop_child!(
        row,
        when(is_file, move || {
            multipart_file_picker_button(compose, c_pick.clone(), row_id)
        })
    )
}

fn multipart_part_file_meta_row(
    compose: Compose,
    controls: Arc<Controls>,
    item: ReadSignal<ComposeMultipartRow>,
    row_id: u64,
) -> impl IntoElement {
    let (c_fn, c_ct) = (controls.clone(), controls);
    let base = ui_col().w_full().gap_1().child(
        ui_row()
            .w_full()
            .items_center()
            .gap_1p5()
            .child(view().flex_1().min_w(px(100.0)).child(mp_input(
                move || item.with(|r| r.filename.clone()),
                tr("文件名", "Filename"),
                tr(
                    "文件名（可选，默认取路径文件名）",
                    "Filename (optional, defaults to basename)",
                ),
                move |next| {
                    c_fn.hub.touch_break();
                    update_multipart_part(compose, row_id, |r| r.filename = next.to_string());
                },
            )))
            .child(view().w(px(156.0)).flex_shrink_0().child(mp_input(
                move || item.with(|r| r.content_type.clone()),
                tr("Content-Type", "Content-Type"),
                tr("Content-Type（可选）", "Content-Type (optional)"),
                move |next| {
                    c_ct.hub.touch_break();
                    update_multipart_part(compose, row_id, |r| {
                        r.content_type = next.to_string();
                    });
                },
            ))),
    );
    #[cfg(target_arch = "wasm32")]
    let base = base.child(
        ui_xs(tr(
            "Web 控制台暂不支持读取本地文件，请改用「文本」或在桌面端发送。",
            "Web console cannot read local files; switch to Text or send from desktop.",
        ))
        .text_color(fg_muted()),
    );
    base
}

fn multipart_part_row(
    compose: Compose,
    controls: Arc<Controls>,
    item: ReadSignal<ComposeMultipartRow>,
) -> impl IntoElement {
    let row_id = item.get_untracked().id;
    let is_file = move || item.with(|r| r.kind == MultipartPartKind::File);
    let (c_hdr, c_val, c_meta) = (controls.clone(), controls.clone(), controls);
    ui_col()
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .child(multipart_part_row_header(compose, c_hdr, item, row_id))
        .child(multipart_part_value_row(
            compose, c_val, item, row_id, is_file,
        ))
        .child(when(is_file, move || {
            multipart_part_file_meta_row(compose, c_meta.clone(), item, row_id)
        }))
}
