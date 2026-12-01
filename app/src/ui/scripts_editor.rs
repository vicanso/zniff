//! Right-hand TSX editor pane for the `Scripts` window (compact header, full-height editor, collapsed Vars).

#[allow(unused_imports)]
use super::*;

use crate::script_spec::{ScriptEntry, ScriptRole};

#[derive(Clone)]
pub(crate) struct ScriptsEditorCtx {
    pub(crate) state: ScriptsUiState,
    pub(crate) controls: Arc<Controls>,
    pub(crate) filter: Signal<String>,
    pub(crate) selected_flow: Signal<Option<u64>>,
    pub(crate) narrow_web: bool,
}

fn selected_script_entry(state: ScriptsUiState) -> Option<ScriptEntry> {
    let orig = state.editing_original_id.get()?;
    state.scripts.with(|list| {
        list.iter()
            .find(|e| e.id.eq_ignore_ascii_case(&orig))
            .cloned()
    })
}

fn editor_run_action_btn(ctx: &ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    let controls_run = ctx.controls.clone();
    let filter_sig = ctx.filter;
    let selected_flow_sig = ctx.selected_flow;
    let has_action_role = move || {
        state
            .inferred_roles
            .with(|r| r.contains(&ScriptRole::Action))
    };
    let can_run_saved = move || {
        state.editing_original_id.with(Option::is_some)
            && !is_draft_dirty_tracked(state)
            && has_action_role()
    };
    when(has_action_role, move || {
        let run_controls = controls_run.clone();
        view()
            .tooltip(label_tip(
                "运行脚本导出的 onAction(ctx)（需先保存修改）",
                "Run exported onAction(ctx) (save edits first)",
            ))
            .child(
                ui_button(ButtonVariant::Outline, ControlSize::Xs)
                    .accessibility_label(tr_opt("运行动作脚本", "Run action script"))
                    .disabled(move || state.busy.get() || !can_run_saved())
                    .on_press(move || {
                        if let Some(id) = state.editing_original_id.get_untracked() {
                            launch_run_script(
                                run_controls.clone(),
                                id,
                                filter_sig.get_untracked(),
                                selected_flow_sig.get_untracked(),
                            );
                        }
                    })
                    .child(
                        compact_control_text(tr("运行", "Run Action"), TEXT_XS)
                            .text_color(accent_blue_text()),
                    ),
            )
    })
}

fn editor_delete_btn(state: ScriptsUiState, controls: Arc<Controls>) -> impl IntoElement {
    let delete_armed = move || {
        let cur = state.editing_original_id.get();
        state.delete_confirm.with(|d| {
            d.as_ref()
                .is_some_and(|(id, _)| cur.as_deref() == Some(id.as_str()))
        })
    };
    when(
        move || state.editing_original_id.with(Option::is_some),
        move || {
            let dc = controls.clone();
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("删除脚本", "Delete script"))
                .border_color(move || {
                    if delete_armed() {
                        status_err_fg()
                    } else {
                        border_control()
                    }
                })
                .bg(move || {
                    if delete_armed() {
                        status_err_bg()
                    } else {
                        bg_control()
                    }
                })
                .disabled(move || state.busy.get())
                .on_press(move || {
                    if let Some(id) = state.editing_original_id.get_untracked() {
                        let file = state.draft_file_name.get_untracked();
                        trigger_delete_script(state, dc.clone(), id, file);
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
                    .text_color(move || {
                        if delete_armed() {
                            status_err_fg()
                        } else {
                            fg_secondary()
                        }
                    }),
                )
        },
    )
}

fn editor_action_buttons(ctx: ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    let controls_reset = ctx.controls.clone();
    let controls_del = ctx.controls.clone();
    let controls_save = ctx.controls.clone();
    let is_tripped = move || selected_script_entry(state).is_some_and(|e| e.circuit_tripped);

    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("校验脚本", "Validate script"))
                .disabled(move || state.busy.get())
                .on_press(move || validate_draft_script(state))
                .child(
                    compact_control_text(tr("校验", "Validate"), TEXT_XS).text_color(fg_primary()),
                ),
        )
        .child(editor_run_action_btn(&ctx))
        .child(when(is_tripped, move || {
            let rc = controls_reset.clone();
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("重置熔断", "Reset circuit"))
                .on_press(move || {
                    if let Some(entry) = selected_script_entry(state) {
                        reset_script_circuit_action(state, rc.clone(), entry.file_name);
                    }
                })
                .child(
                    compact_control_text(tr("重置熔断", "Reset Circuit"), TEXT_XS)
                        .text_color(status_err_fg()),
                )
        }))
        .child(editor_delete_btn(state, controls_del))
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .accessibility_label(tr_opt("保存脚本", "Save script"))
                .border_color(accent_blue_border())
                .bg(accent_blue_soft())
                .hover(|s| s.bg(accent_blue_soft_hover()))
                .disabled(move || state.busy.get())
                .on_press(move || save_draft_script(state, controls_save.clone()))
                .child(
                    compact_control_text(tr("保存", "Save"), TEXT_XS)
                        .text_color(accent_blue_text()),
                ),
        )
}

fn editor_top_bar(ctx: ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    let narrow_web = ctx.narrow_web;
    let id_input = ui_input_a11y(input(), tr("脚本 ID", "Script ID"))
        .value(move || state.draft_id.get())
        .placeholder(tr("例如：my-script", "e.g. my-script"))
        .placeholder_color(move || color(fg_muted()))
        .h(px(ControlSize::Xs.height()))
        .w(px(164.0))
        .px_2()
        .rounded(px(RADIUS_SM))
        .bg(bg_code())
        .border_1()
        .border_color(border_control())
        .text_size(move || scaled_px(TEXT_XS))
        .text_color(fg_primary())
        .on_change(move |next: &str| {
            state.draft_id.set(next.to_string());
            state.delete_confirm.set(None);
            state.action_error.set(None);
        });

    let left_identity = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(when(
            move || narrow_web,
            move || {
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .accessibility_label(tr_opt("返回脚本列表", "Back to scripts list"))
                    .on_press(move || state.web_pane_editor.set(false))
                    .child(
                        compact_control_text(tr("← 列表", "← List"), TEXT_XS)
                            .text_color(fg_secondary()),
                    )
            },
        ))
        .child(compact_control_text(tr("ID", "ID"), TEXT_XS).text_color(fg_muted()))
        .child(id_input)
        .child(
            mono(move || {
                let raw = state.draft_id.get();
                let ext = if state
                    .draft_file_name
                    .with(|f| f.ends_with(".ts") && !f.ends_with(".tsx"))
                {
                    "ts"
                } else {
                    "tsx"
                };
                SharedString::from(format!("{}.{ext}", raw.trim()))
            })
            .text_size(px(TEXT_XS))
            .text_color(fg_muted()),
        )
        .child(when(
            move || is_draft_dirty_tracked(state),
            move || ui_badge(tr("未保存", "Unsaved"), BadgeTone::Warn),
        ));

    view()
        .w_full()
        .px_3()
        .py_2p5()
        .gap_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(left_identity)
        .child(editor_action_buttons(ctx))
}

fn editor_capabilities_strip(state: ScriptsUiState) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .w_full()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_b_color(border_subtle())
        .bg(bg_chrome())
        .child(dynamic(move || {
            let lang = ui_lang(langs);
            let roles = state.inferred_roles.get();
            let meta = state.inferred_meta.get();
            let mut strip = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1p5();
            if roles.is_empty() {
                strip = strip.child(ui_badge(
                    t(
                        lang,
                        "导出 onRequest / onResponse / inspect / onAction 自动识别角色",
                        "Export onRequest / onResponse / inspect / onAction to infer roles",
                    ),
                    BadgeTone::Neutral,
                ));
            } else {
                for role in roles {
                    let (zh, en) = script_role_label(role);
                    let tone = match role {
                        ScriptRole::Interceptor => BadgeTone::Accent,
                        ScriptRole::Inspector => BadgeTone::Ok,
                        ScriptRole::Action => BadgeTone::Warn,
                    };
                    strip = strip.child(ui_badge(t(lang, zh, en), tone));
                }
            }
            if let Some(ms) = meta.timeout_ms {
                strip = strip.child(ui_badge(format!("{ms} ms"), BadgeTone::Neutral));
            }
            if !meta.match_patterns.is_empty() {
                strip = strip.child(
                    mono(format!("match: {}", meta.match_patterns.join(", ")))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(TEXT_XS))
                        .text_color(fg_secondary()),
                );
            }
            strip
        }))
}

fn editor_code_area(state: ScriptsUiState) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(200.0))
        .w_full()
        .p_2p5()
        .flex_col()
        .child(each(
            move || vec![state.editor_reset_rev.get()],
            |rev| *rev,
            move |_, _| {
                guard_culled_pointer_events(view())
                    .flex_1()
                    .min_h(px(180.0))
                    .w_full()
                    .rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(border_control())
                    .bg(bg_code())
                    .overflow_hidden()
                    .child(
                        editor()
                            .value(move || SharedString::from(state.draft_source.get()))
                            .language("tsx")
                            .line_numbers(true)
                            .folding(true)
                            .soft_wrap(false)
                            .font_size(move || scaled_px(12.0))
                            .line_height(move || scaled_px(18.0))
                            .scroll_beyond_last_line(false)
                            .on_change(move |next: &SharedString| {
                                state.draft_source.set(next.to_string());
                                state.validation_status.set(None);
                                state.action_error.set(None);
                            })
                            .size_full(),
                    )
            },
        ))
}

fn editor_feedback_banner(state: ScriptsUiState) -> impl IntoElement {
    when(
        move || {
            state.action_error.with(Option::is_some)
                || state.validation_status.with(Option::is_some)
        },
        move || {
            let err = state.action_error.get();
            let val = state.validation_status.get();
            let (ok, msg) = if let Some(err_msg) = err {
                (false, err_msg)
            } else if let Some((valid, text)) = val {
                (valid, text)
            } else {
                (true, String::new())
            };
            view()
                .w_full()
                .px_3()
                .py_1p5()
                .border_t_1()
                .border_t_color(border_subtle())
                .bg(if ok { status_ok_bg() } else { status_err_bg() })
                .child(ui_selectable_text(
                    text(msg).text_size(px(TEXT_XS)).text_color(if ok {
                        status_ok_fg()
                    } else {
                        status_err_fg()
                    }),
                ))
        },
    )
}

fn editor_vars_panel(state: ScriptsUiState) -> impl IntoElement {
    view()
        .w_full()
        .px_3()
        .pb_2p5()
        .pt_1()
        .gap_1()
        .flex_col()
        .child(
            text(tr(
                "每行一个 KEY=VALUE，在脚本中通过 ctx.vars.<KEY> 读取",
                "One KEY=VALUE per line, exposed inside scripts as ctx.vars.<KEY>",
            ))
            .text_size(px(TEXT_XS))
            .text_color(fg_muted()),
        )
        .child(each(
            move || vec![state.editor_reset_rev.get()],
            |rev| *rev,
            move |_, _| {
                guard_culled_pointer_events(view())
                    .w_full()
                    .h(px(84.0))
                    .rounded(px(RADIUS_SM))
                    .border_1()
                    .border_color(border_control())
                    .bg(bg_code())
                    .overflow_hidden()
                    .child(
                        editor()
                            .value(move || SharedString::from(state.draft_vars_text.get()))
                            .language("sh")
                            .line_numbers(false)
                            .folding(false)
                            .soft_wrap(false)
                            .font_size(move || scaled_px(TEXT_XS))
                            .line_height(move || scaled_px(17.0))
                            .scroll_beyond_last_line(false)
                            .on_change(move |next: &SharedString| {
                                state.draft_vars_text.set(next.to_string());
                                state.action_error.set(None);
                            })
                            .size_full(),
                    )
            },
        ))
}

fn editor_vars_collapsible(state: ScriptsUiState) -> impl IntoElement {
    let langs = ui_langs();
    let var_count = move || {
        state.draft_vars_text.with(|raw| {
            raw.lines()
                .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
                .count()
        })
    };

    collapsible()
        .open(move || state.vars_open.get())
        .reveal(true)
        .w_full()
        .border_t_1()
        .border_t_color(border_subtle())
        .bg(bg_chrome())
        .overflow_hidden()
        .content(editor_vars_panel(state))
        .child(
            button()
                .w_full()
                .px_3()
                .py_2()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(tr_opt("展开或折叠环境变量", "Toggle script variables"))
                .selected(move || state.vars_open.get())
                .on_press(move |_: &()| state.vars_open.update(|v| *v = !*v))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(ui_rotating_chevron(
                            10.0,
                            move || state.vars_open.get(),
                            || color(fg_secondary()),
                        ))
                        .child(
                            text(tr("环境变量（Vars）", "Variables (Vars)"))
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_primary()),
                        )
                        .child(when(
                            move || var_count() > 0,
                            move || {
                                ui_badge(
                                    move || -> SharedString {
                                        let n = var_count();
                                        match ui_lang(langs) {
                                            Lang::Zh => format!("{n} 项").into(),
                                            Lang::En => format!("{n} vars").into(),
                                        }
                                    },
                                    BadgeTone::Accent,
                                )
                            },
                        )),
                )
                .child(
                    mono("KEY=VALUE")
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                ),
        )
}

pub(crate) fn scripts_editor_pane(ctx: ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    view()
        .w_full()
        .h_full()
        .bg(bg_card())
        .flex_col()
        .child(
            when(
                move || !matches!(state.selected.get(), ScriptSelection::None),
                move || {
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .flex_col()
                        .child(editor_top_bar(ctx.clone()))
                        .child(editor_capabilities_strip(state))
                        .child(editor_code_area(state))
                        .child(editor_feedback_banner(state))
                        .child(editor_vars_collapsible(state))
                },
            )
            .otherwise(move || {
                view()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .gap_2()
                    .flex_col()
                    .child(
                        text(tr(
                            "在左侧选择脚本，或点击「+ 新建脚本」创建 TSX 脚本",
                            "Select a script on the left, or click + New Script to create one",
                        ))
                        .text_size(px(TEXT_SM))
                        .text_color(fg_secondary()),
                    )
                    .child(
                        text(tr(
                            "通过源码导出的 meta.match、onRequest / onResponse / inspect / onAction 声明职责",
                            "Export meta.match and onRequest / onResponse / inspect / onAction directly in TSX",
                        ))
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                    )
            }),
        )
}
