//! Inline TSX Script Hook editor card rendered inside Settings -> Script Hooks.

#[allow(unused_imports)]
use super::*;

use crate::hook_spec::{HookStage, HookValidationResult};

fn stage_fn_name(stage: HookStage) -> &'static str {
    match stage {
        HookStage::Request => "onRequest",
        HookStage::Response => "onResponse",
        HookStage::Preview => "onPreview",
        HookStage::Run => "onRun",
    }
}

fn editor_text_input(
    sig: Signal<String>,
    a11y_zh: &'static str,
    a11y_en: &'static str,
    ph_zh: &'static str,
    ph_en: &'static str,
    state: HookUiState,
) -> Input {
    ui_input_a11y(input(), tr(a11y_zh, a11y_en))
        .value(move || sig.get())
        .placeholder(tr(ph_zh, ph_en))
        .placeholder_color(move || color(fg_muted()))
        .h(px(ControlSize::Xs.height()))
        .px_2()
        .rounded(px(RADIUS_SM))
        .bg(bg_code())
        .border_1()
        .border_color(border_control())
        .text_size(move || scaled_px(TEXT_XS))
        .text_color(fg_primary())
        .on_change(move |next: &str| {
            sig.set(next.to_string());
            state.delete_confirm.set(None);
            state.action_error.set(None);
        })
}

fn stage_checkbox(label: &'static str, sig: Signal<bool>) -> impl IntoElement {
    let checked = move || sig.get();
    checkbox()
        .checked(checked)
        .h(px(ControlSize::Xs.height()))
        .px_2()
        .gap_1p5()
        .flex_row()
        .items_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(move || {
            if checked() {
                accent_blue_border()
            } else {
                border_control()
            }
        })
        .bg(move || {
            if checked() {
                accent_blue_soft()
            } else {
                bg_card()
            }
        })
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(label)
        .on_change(move |next: &bool| sig.set(*next))
        .indicator_style(|s| {
            s.w(px(13.0))
                .h(px(13.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(border_control())
                .bg(bg_card())
                .checked(|c| c.border_color(accent_blue()).bg(accent_blue()))
        })
        .indicator(when(checked, move || {
            glyph_px(8.5, || Glyph::Check, || color(fg_on_accent()))
        }))
        .child(mono(label).text_size(px(TEXT_XS)).text_color(move || {
            if checked() {
                accent_blue_text()
            } else {
                fg_secondary()
            }
        }))
}

fn editor_identity_row(state: HookUiState) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(
                    compact_control_text(tr("脚本 ID", "Hook ID"), TEXT_XS)
                        .text_color(fg_secondary()),
                )
                .child(
                    editor_text_input(
                        state.draft_id,
                        "脚本 ID",
                        "Hook ID",
                        "例如：my-hook",
                        "e.g. my-hook",
                        state,
                    )
                    .w(px(148.0)),
                )
                .child(
                    mono(move || {
                        SharedString::from(format!("{}.tsx", state.draft_id.get().trim()))
                    })
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(150.0))
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(compact_control_text(tr("名称", "Name"), TEXT_XS).text_color(fg_secondary()))
                .child(
                    editor_text_input(
                        state.draft_name,
                        "脚本名称",
                        "Hook name",
                        "显示名称",
                        "Display name",
                        state,
                    )
                    .flex_1(),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(
                    compact_control_text(tr("超时 (ms)", "Timeout (ms)"), TEXT_XS)
                        .text_color(fg_secondary()),
                )
                .child(
                    editor_text_input(
                        state.draft_timeout_ms,
                        "超时时间（毫秒）",
                        "Timeout in milliseconds",
                        "80",
                        "80",
                        state,
                    )
                    .w(px(74.0)),
                ),
        )
}

fn editor_stages_and_hint_rows(state: HookUiState) -> impl IntoElement {
    let stages_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(compact_control_text(tr("支持阶段", "Stages"), TEXT_XS).text_color(fg_secondary()))
        .child(stage_checkbox("onRequest", state.draft_stage_req))
        .child(stage_checkbox("onResponse", state.draft_stage_res))
        .child(stage_checkbox("onPreview", state.draft_stage_preview))
        .child(stage_checkbox("onRun", state.draft_stage_run));

    view()
        .w_full()
        .gap_1p5()
        .flex_col()
        .child(stages_row)
        .child(
            text(tr(
                "保存后请在「规则 → 按类型配置规则 → 钩子」中选择 @id 配置域名并启用",
                "After saving, select @id under Rules → Configure Rule → Hook to match hosts and enable",
            ))
            .text_size(px(TEXT_XS))
            .text_color(fg_muted()),
        )
}

fn editor_vars_and_code_boxes(state: HookUiState) -> impl IntoElement {
    let draft_vars = state.draft_vars_text;
    let draft_source = state.draft_source;
    view()
        .w_full()
        .gap_1p5()
        .flex_col()
        .child(
            text(tr(
                "变量（每行 KEY=VALUE，# 开头为注释，脚本通过 ctx.vars 读取）",
                "Variables (KEY=VALUE per line, # comment; read via ctx.vars)",
            ))
            .text_size(px(TEXT_XS))
            .text_color(fg_muted()),
        )
        .child(
            guard_culled_pointer_events(view())
                .w_full()
                .h(px(58.0))
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(border_control())
                .bg(bg_code())
                .overflow_hidden()
                .child(
                    editor()
                        .value(move || SharedString::from(draft_vars.get()))
                        .line_numbers(false)
                        .folding(false)
                        .soft_wrap(false)
                        .font_size(move || scaled_px(TEXT_XS))
                        .line_height(move || scaled_px(17.0))
                        .scroll_beyond_last_line(false)
                        .on_change(move |next: &SharedString| {
                            draft_vars.set(next.to_string());
                            state.action_error.set(None);
                        })
                        .size_full(),
                ),
        )
        .child(
            text(tr(
                "TSX 脚本源码（支持 $ / zniff SDK 与声明式预览组件）",
                "TSX Script Source (supports $ / zniff SDK & declarative preview components)",
            ))
            .text_size(px(TEXT_XS))
            .text_color(fg_muted()),
        )
        .child(
            guard_culled_pointer_events(view())
                .w_full()
                .h(px(240.0))
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(border_control())
                .bg(bg_code())
                .overflow_hidden()
                .child(
                    editor()
                        .value(move || SharedString::from(draft_source.get()))
                        .language("javascript")
                        .line_numbers(true)
                        .folding(true)
                        .soft_wrap(false)
                        .font_size(move || scaled_px(12.0))
                        .line_height(move || scaled_px(18.0))
                        .scroll_beyond_last_line(false)
                        .on_change(move |next: &SharedString| {
                            draft_source.set(next.to_string());
                            state.validation_status.set(None);
                            state.action_error.set(None);
                        })
                        .size_full(),
                ),
        )
}

fn format_validation_summary(res: &HookValidationResult, lang: Lang) -> (bool, String) {
    if !res.ok {
        return (
            false,
            res.error
                .clone()
                .unwrap_or_else(|| t(lang, "脚本校验失败", "Validation failed").to_string()),
        );
    }
    let exports: Vec<&'static str> = res
        .exported_stages
        .iter()
        .copied()
        .map(stage_fn_name)
        .collect();
    if exports.is_empty() {
        (
            true,
            t(
                lang,
                "✓ 编译通过（尚未检测到导出的阶段函数：onRequest / onResponse / onPreview / onRun）",
                "✓ Compiled (no exported stage functions detected yet: onRequest / onResponse / onPreview / onRun)",
            )
            .to_string(),
        )
    } else {
        let joined = exports.join(", ");
        (
            true,
            match lang {
                Lang::Zh => format!("✓ 编译通过 · 已导出：{joined}"),
                Lang::En => format!("✓ Compiled · Exports: {joined}"),
            },
        )
    }
}

fn missing_checked_exports(state: HookUiState, exported: &[HookStage]) -> Vec<&'static str> {
    let checks = [
        (state.draft_stage_req.get(), HookStage::Request),
        (state.draft_stage_res.get(), HookStage::Response),
        (state.draft_stage_preview.get(), HookStage::Preview),
        (state.draft_stage_run.get(), HookStage::Run),
    ];
    checks
        .into_iter()
        .filter(|&(checked, stage)| checked && !exported.contains(&stage))
        .map(|(_, stage)| stage_fn_name(stage))
        .collect()
}

fn editor_feedback_banner(state: HookUiState) -> impl IntoElement {
    let langs = ui_langs();
    let has_feedback = move || {
        state.action_error.with(Option::is_some) || state.validation_status.with(Option::is_some)
    };
    when(has_feedback, move || {
        let missing_msg = move || -> SharedString {
            let Some(res) = state.validation_status.get() else {
                return SharedString::default();
            };
            if !res.ok || state.action_error.with(Option::is_some) {
                return SharedString::default();
            }
            let missing = missing_checked_exports(state, &res.exported_stages);
            if missing.is_empty() {
                return SharedString::default();
            }
            let joined = missing.join(", ");
            match ui_lang(langs) {
                Lang::Zh => format!("注意：已勾选阶段未检测到对应导出函数：{joined}").into(),
                Lang::En => {
                    format!("Note: checked stages lack exported functions: {joined}").into()
                }
            }
        };
        let has_missing = move || !missing_msg().is_empty();
        view()
            .w_full()
            .gap_1()
            .flex_col()
            .child(
                text(move || -> SharedString {
                    if let Some(err) = state.action_error.get() {
                        return err.into();
                    }
                    if let Some(res) = state.validation_status.get() {
                        return format_validation_summary(&res, ui_lang(langs)).1.into();
                    }
                    SharedString::default()
                })
                .number_of_lines(3)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_XS))
                .text_color(move || {
                    if state.action_error.with(Option::is_some) {
                        status_err_fg()
                    } else if state
                        .validation_status
                        .with(|opt| opt.as_ref().is_some_and(|r| r.ok))
                    {
                        status_ok_fg()
                    } else {
                        status_err_fg()
                    }
                }),
            )
            .child(when(has_missing, move || {
                text(missing_msg)
                    .number_of_lines(2)
                    .text_size(px(TEXT_XS))
                    .text_color(status_warn_fg())
            }))
    })
}

fn editor_actions_row(state: HookUiState, controls: Arc<Controls>) -> impl IntoElement {
    let controls_save = controls.clone();
    let controls_del = controls;
    let can_delete = move || state.editing_original_id.with(Option::is_some);
    let delete_armed = move || {
        let cur = state.editing_original_id.get();
        matches!(
            (cur.as_deref(), state.delete_confirm.get()),
            (Some(id), Some((target, _))) if id == target
        )
    };
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(tr_opt("校验勾子脚本", "Validate hook script"))
                .on_press(move || validate_draft_hook(state))
                .child(
                    compact_control_text(tr("校验", "Validate"), TEXT_XS).text_color(fg_primary()),
                ),
        )
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(tr_opt("保存脚本勾子", "Save script hook"))
                .on_press(move || save_draft_hook(state, controls_save.clone()))
                .child(
                    compact_control_text(tr("保存脚本", "Save script"), TEXT_XS)
                        .text_color(fg_on_accent()),
                ),
        )
        .child(view().flex_1())
        .child(when(can_delete, move || {
            let c = controls_del.clone();
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .border_color(status_err_fg())
                .bg(move || {
                    if delete_armed() {
                        status_err_bg()
                    } else {
                        bg_card()
                    }
                })
                .accessibility_label(tr_opt("删除脚本勾子", "Delete script hook"))
                .on_press(move || {
                    if let Some(id) = state.editing_original_id.get_untracked() {
                        let file = state
                            .editing_original_file
                            .get_untracked()
                            .unwrap_or_else(|| format!("{id}.tsx"));
                        trigger_delete_hook(state, &id, &file, c.clone());
                    }
                })
                .child(
                    compact_control_text(
                        move || -> SharedString {
                            if delete_armed() {
                                tr("再次点击确认删除", "Confirm delete")().into()
                            } else {
                                tr("删除", "Delete")().into()
                            }
                        },
                        TEXT_XS,
                    )
                    .text_color(status_err_fg()),
                )
        }))
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .accessibility_label(tr_opt("收起脚本编辑器", "Close hook editor"))
                .on_press(move || close_hook_editor(state))
                .child(
                    compact_control_text(tr("取消", "Cancel"), TEXT_XS).text_color(fg_secondary()),
                ),
        )
}

/// Inline TSX Script Hook editor card rendered below the hooks list when editing or creating.
pub(crate) fn hook_editor_card(state: HookUiState, controls: Arc<Controls>) -> impl IntoElement {
    settings_card(
        "脚本编辑器",
        "Hook Script Editor",
        view()
            .w_full()
            .gap_2()
            .flex_col()
            .child(editor_identity_row(state))
            .child(editor_stages_and_hint_rows(state))
            .child(editor_vars_and_code_boxes(state))
            .child(editor_feedback_banner(state))
            .child(editor_actions_row(state, controls)),
    )
}
