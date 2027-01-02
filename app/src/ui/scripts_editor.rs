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
    let profiles = use_context::<ProfileSignals>();
    let (state, controls_run, filter_sig, selected_flow_sig) = (
        ctx.state,
        ctx.controls.clone(),
        ctx.filter,
        ctx.selected_flow,
    );
    let has_action = move || {
        state
            .inferred_roles
            .with(|r| r.contains(&ScriptRole::Action))
    };
    let can_run = move || {
        state.editing_original_id.with(Option::is_some)
            && !is_draft_dirty_tracked(state)
            && has_action()
    };
    when(has_action, move || {
        let rc = controls_run.clone();
        view()
            .tooltip(label_tip(
                "运行脚本导出的 onAction(ctx)（需先保存修改）",
                "Run exported onAction(ctx) (save edits first)",
            ))
            .child(
                xs_label_button(
                    ButtonVariant::Outline,
                    tr("运行", "Run Action"),
                    ("运行动作脚本", "Run action script"),
                    accent_blue_text(),
                    move || {
                        if let Some(id) = state.editing_original_id.get_untracked() {
                            launch_run_script(
                                rc.clone(),
                                profiles,
                                id,
                                filter_sig.get_untracked(),
                                selected_flow_sig.get_untracked(),
                            );
                        }
                    },
                )
                .disabled(move || state.busy.get() || !can_run()),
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
            ui_confirm_danger_button(
                ControlSize::Xs,
                delete_armed,
                tr("删除", "Delete"),
                tr("再次点击确认删除", "Confirm delete"),
                move || {
                    if let Some(id) = state.editing_original_id.get_untracked() {
                        let file = state.draft_file_name.get_untracked();
                        trigger_delete_script(state, dc.clone(), id, file);
                    }
                },
            )
            .accessibility_label(tr_opt("删除脚本", "Delete script"))
            .disabled(move || state.busy.get())
        },
    )
}

fn editor_action_buttons(ctx: ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    let (controls_reset, controls_del, controls_save) = (
        ctx.controls.clone(),
        ctx.controls.clone(),
        ctx.controls.clone(),
    );
    let is_tripped = move || selected_script_entry(state).is_some_and(|e| e.circuit_tripped);

    let check_group = nsh_base::toolbar_group()
        .items_center()
        .flex_wrap()
        .gap_1p5()
        .accessibility_label(tr_opt("脚本检查与运行", "Script checks and execution"))
        .child(
            xs_label_button(
                ButtonVariant::Outline,
                tr("校验", "Validate"),
                ("校验脚本", "Validate script"),
                fg_primary(),
                move || validate_draft_script(state),
            )
            .disabled(move || state.busy.get()),
        )
        .child(editor_run_action_btn(&ctx))
        .child(when(is_tripped, move || {
            let rc = controls_reset.clone();
            xs_label_button(
                ButtonVariant::Outline,
                tr("重置熔断", "Reset Circuit"),
                ("重置熔断", "Reset circuit"),
                status_err_fg(),
                move || {
                    if let Some(entry) = selected_script_entry(state) {
                        reset_script_circuit_action(state, rc.clone(), entry.file_name);
                    }
                },
            )
        }));

    let save_group = nsh_base::toolbar_group()
        .items_center()
        .flex_wrap()
        .gap_1p5()
        .accessibility_label(tr_opt("脚本保存与删除", "Script save and delete"))
        .child(editor_delete_btn(state, controls_del))
        .child(
            scripts_accent_button(
                tr("保存", "Save"),
                ("保存脚本", "Save script"),
                move || save_draft_script(state, controls_save.clone()),
            )
            .disabled(move || state.busy.get()),
        );

    nsh_base::toolbar()
        .items_center()
        .flex_wrap()
        .gap_1p5()
        .accessibility_label(tr_opt("脚本编辑器操作", "Script editor actions"))
        .child(check_group)
        .child(save_group)
}

fn editor_top_bar(ctx: ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    let narrow_web = ctx.narrow_web;
    let id_input = ui_text_input(
        move || state.draft_id.get(),
        tr("脚本 ID", "Script ID"),
        tr("例如：my-script", "e.g. my-script"),
        move |next| {
            state.draft_id.set(next.to_string());
            state.delete_confirm.set(None);
            state.action_error.set(None);
        },
    )
    .w(px(164.0))
    .h(move || scaled_px(ControlSize::Xs.height()))
    .px_2()
    .rounded(px(RADIUS_SM))
    .text_size(move || scaled_px(TEXT_XS));

    let left = ui_row()
        .flex_wrap()
        .gap_1p5()
        .child(when(
            move || narrow_web,
            move || {
                xs_label_button(
                    ButtonVariant::Ghost,
                    tr("← 列表", "← List"),
                    ("返回脚本列表", "Back to scripts list"),
                    fg_secondary(),
                    move || state.web_pane_editor.set(false),
                )
            },
        ))
        .child(compact_control_text(tr("ID", "ID"), TEXT_XS).text_color(fg_muted()))
        .child(id_input)
        .child(
            ui_mono_xs(move || {
                let raw = state.draft_id.get();
                let ext = state.draft_file_name.with(|f| script_ts_ext(f));
                SharedString::from(format!("{}.{ext}", raw.trim()))
            })
            .text_color(fg_muted()),
        )
        .child(when(
            move || is_draft_dirty_tracked(state),
            move || ui_badge(tr("未保存", "Unsaved"), BadgeTone::Warn),
        ));

    let drag_chrome = use_context::<DesktopChildChrome>().is_some();
    if drag_chrome {
        return nsh_base::title_bar()
            .w_full()
            .border_b_1()
            .border_b_color(border_subtle())
            .child(
                ui_row_between()
                    .flex_1()
                    .min_w(px(0.0))
                    .px_3()
                    .py_2p5()
                    .flex_wrap()
                    .child(no_drag(left))
                    .child(no_drag(editor_action_buttons(ctx))),
            )
            .into_element();
    }
    ui_row_between()
        .px_3()
        .py_2p5()
        .border_b_1()
        .border_b_color(border_subtle())
        .flex_wrap()
        .child(no_drag(left))
        .child(no_drag(editor_action_buttons(ctx)))
        .into_element()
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
            let mut strip = ui_row().w_full().flex_wrap().gap_1p5();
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
                    strip = strip.child(ui_badge(t(lang, zh, en), role_badge_tone(role)));
                }
            }
            if let Some(ms) = meta.timeout_ms {
                strip = strip.child(ui_badge(format!("{ms} ms"), BadgeTone::Neutral));
            }
            if !meta.match_patterns.is_empty() {
                strip = strip.child(
                    ui_mono_xs(format!("match: {}", meta.match_patterns.join(", ")))
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(fg_secondary()),
                );
            }
            strip
        }))
}

fn resetting_code_editor(
    reset_rev: Signal<u64>,
    value: Signal<String>,
    language: &'static str,
    opts: CodeEditorOpts,
    radius: f32,
    on_change: impl Fn(&SharedString) + Clone + 'static,
) -> impl IntoElement {
    each(
        move || vec![reset_rev.get()],
        |rev| *rev,
        move |_, _| {
            let cb = on_change.clone();
            view()
                .size_full()
                .rounded(px(radius))
                .border_1()
                .border_color(border_control())
                .bg(bg_code())
                .overflow_hidden()
                .child(ui_code_editor(
                    move || SharedString::from(value.get()),
                    language,
                    opts,
                    cb,
                ))
        },
    )
}

fn editor_feedback(state: ScriptsUiState) -> (BadgeTone, String) {
    if let Some(err) = state.action_error.get() {
        return (BadgeTone::Err, err);
    }
    let (ok, msg) = state
        .validation_status
        .get()
        .unwrap_or((true, String::new()));
    (if ok { BadgeTone::Ok } else { BadgeTone::Err }, msg)
}

fn editor_feedback_banner(state: ScriptsUiState) -> impl IntoElement {
    when(
        move || {
            state.action_error.with(Option::is_some)
                || state.validation_status.with(Option::is_some)
        },
        move || {
            ui_reactive_banner(
                move || editor_feedback(state).0,
                ui_selectable_text(
                    ui_xs(move || SharedString::from(editor_feedback(state).1)).text_color(
                        move || {
                            ui_pick(
                                matches!(editor_feedback(state).0, BadgeTone::Ok),
                                status_ok_fg(),
                                status_err_fg(),
                            )
                        },
                    ),
                ),
            )
            .py_1p5()
            .rounded_none()
            .border(px(0.0))
            .border_t_1()
            .border_t_color(border_subtle())
        },
    )
}

fn editor_vars_panel(state: ScriptsUiState) -> impl IntoElement {
    ui_col()
        .w_full()
        .px_3()
        .pb_2p5()
        .pt_1()
        .gap_1()
        .child(ui_muted_xs(tr(
            "每行一个 KEY=VALUE，在脚本中通过 ctx.vars.<KEY> 读取",
            "One KEY=VALUE per line, exposed inside scripts as ctx.vars.<KEY>",
        )))
        .child(view().w_full().h(px(84.0)).child(resetting_code_editor(
            state.editor_reset_rev,
            state.draft_vars_text,
            "sh",
            CodeEditorOpts::compact(),
            RADIUS_SM,
            move |next| {
                state.draft_vars_text.set(next.to_string());
                state.action_error.set(None);
            },
        )))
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
    let header_content = ui_row()
        .flex_1()
        .min_w(px(0.0))
        .gap_1p5()
        .child(
            ui_xs(tr("环境变量（Vars）", "Variables (Vars)"))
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
        ))
        .child(view().flex_1())
        .child(ui_mono_xs("KEY=VALUE").text_color(fg_muted()));

    ui_collapsible_section(
        move || state.vars_open.get(),
        move || state.vars_open.update(|v| *v = !*v),
        tr_opt("展开或折叠环境变量", "Toggle script variables"),
        header_content,
        editor_vars_panel(state),
    )
}

pub(crate) fn scripts_editor_pane(ctx: ScriptsEditorCtx) -> impl IntoElement {
    let state = ctx.state;
    let code_opts = CodeEditorOpts {
        line_height: 18.0,
        ..CodeEditorOpts::default()
    };
    ui_col()
        .w_full()
        .h_full()
        .bg(bg_card())
        .child(
            when(
                move || !matches!(state.selected.get(), ScriptSelection::None),
                move || {
                    ui_col()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(editor_top_bar(ctx.clone()))
                        .child(editor_capabilities_strip(state))
                        .child(
                            view().flex_1().min_h(px(200.0)).w_full().p_2p5().flex_col().child(
                                view().flex_1().min_h(px(180.0)).w_full().child(
                                    resetting_code_editor(
                                        state.editor_reset_rev,
                                        state.draft_source,
                                        "tsx",
                                        code_opts,
                                        RADIUS_MD,
                                        move |next| {
                                            state.draft_source.set(next.to_string());
                                            state.validation_status.set(None);
                                            state.action_error.set(None);
                                        },
                                    ),
                                ),
                            ),
                        )
                        .child(editor_feedback_banner(state))
                        .child(editor_vars_collapsible(state))
                },
            )
            .otherwise(move || {
                ui_col()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .gap_2()
                    .child(
                        text(tr(
                            "在左侧选择脚本，或点击「+ 新建脚本」创建 TSX 脚本",
                            "Select a script on the left, or click + New Script to create one",
                        ))
                        .text_size(px(TEXT_SM))
                        .text_color(fg_secondary()),
                    )
                    .child(ui_muted_xs(tr(
                        "通过源码导出的 meta.match、onRequest / onResponse / inspect / onAction 声明职责",
                        "Export meta.match and onRequest / onResponse / inspect / onAction directly in TSX",
                    )))
            }),
        )
}
