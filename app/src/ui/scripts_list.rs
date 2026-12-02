//! Left pane for the `Scripts` window + compact Toolbar button (`<data_dir>/scripts/`).

#[allow(unused_imports)]
use super::*;

use crate::script_spec::{ScriptEntry, ScriptInitStatus, ScriptRole};

pub(super) fn xs_label_button(
    variant: ButtonVariant,
    label: impl IntoReactive<SharedString>,
    a11y: (&'static str, &'static str),
    text_col: AdaptiveColor,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_button(variant, ControlSize::Xs)
        .accessibility_label(tr_opt(a11y.0, a11y.1))
        .on_press(on_press)
        .child(compact_control_text(label, TEXT_XS).text_color(text_col))
}

pub(super) fn scripts_accent_button(
    label: impl IntoReactive<SharedString>,
    a11y: (&'static str, &'static str),
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    xs_label_button(
        ButtonVariant::Secondary,
        label,
        a11y,
        accent_blue_text(),
        on_press,
    )
    .border_1()
    .border_color(accent_blue_border())
    .bg(accent_blue_soft())
    .hover(|s| s.bg(accent_blue_soft_hover()))
}

fn init_status_badge(state: ScriptsUiState) -> impl IntoElement {
    let langs = ui_langs();
    let classify = move || {
        let st = state.init_status.get();
        if st.is_initialized() {
            (BadgeTone::Ok, "✓ 已初始化", "✓ Initialized")
        } else if st.needs_dts_sync() {
            (BadgeTone::Warn, "类型需更新", "Types outdated")
        } else {
            (BadgeTone::Neutral, "未初始化", "Not initialized")
        }
    };
    ui_tone_badge(
        move || SharedString::from(t(ui_lang(langs), classify().1, classify().2)),
        move || classify().0,
    )
}

fn dir_action_row(state: ScriptsUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let init_controls = controls.clone();
    let init_label = move || -> SharedString {
        let st = state.init_status.get();
        let (zh, en) = if !st.dir_exists || !st.dts_exists {
            ("初始化目录", "Init dir")
        } else if !st.dts_up_to_date {
            ("更新类型", "Update types")
        } else {
            ("同步类型", "Sync types")
        };
        t(ui_lang(langs), zh, en).into()
    };
    let row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(xs_label_button(
            ButtonVariant::Outline,
            init_label,
            (
                "初始化或同步脚本类型声明",
                "Initialize or sync script types",
            ),
            fg_primary(),
            move || initialize_scripts_dir_action(state, init_controls.clone()),
        ));
    let row = desktop_child!(
        row,
        xs_label_button(
            ButtonVariant::Ghost,
            tr("打开目录", "Open folder"),
            ("打开脚本目录", "Open scripts folder"),
            fg_secondary(),
            move || {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let dir = crate::script_store::scripts_dir(controls.hub.ca.dir());
                    let _ = std::fs::create_dir_all(&dir);
                    open_scripts_folder(dir);
                }
            },
        )
    );
    row.child(ui_copy_button(
        ControlSize::Xs,
        ButtonVariant::Ghost,
        state.copy_path_done,
        "复制路径",
        "Copy path",
        move || trigger_copy_scripts_dir(state),
    ))
}

fn scripts_dir_top_row(state: ScriptsUiState, controls: Arc<Controls>) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(glyph_px(13.0, || Glyph::Code, || color(accent_blue_text())))
                .child(ui_section_header(tr("脚本", "Scripts"))),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(xs_label_button(
                    ButtonVariant::Ghost,
                    tr("刷新", "Reload"),
                    ("刷新脚本列表", "Refresh scripts"),
                    fg_secondary(),
                    move || refresh_scripts_state(state, &controls),
                ))
                .child(scripts_accent_button(
                    tr("+ 新建脚本", "+ New Script"),
                    ("新建脚本", "New script"),
                    move || {
                        transition_script_selection(
                            state,
                            ScriptSelection::NewDraft,
                            SelectionMode::ForceReload,
                        );
                    },
                )),
        )
}

fn scripts_dir_header(state: ScriptsUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let status_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(init_status_badge(state))
        .child(
            text(move || -> SharedString {
                let n = state
                    .init_status
                    .with(|s: &ScriptInitStatus| s.script_count);
                match ui_lang(langs) {
                    Lang::Zh => format!("{n} 个脚本").into(),
                    Lang::En => format!("{n} scripts").into(),
                }
            })
            .tabular_nums()
            .text_size(px(TEXT_XS))
            .text_color(fg_muted()),
        );

    view()
        .w_full()
        .p_3()
        .gap_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .flex_col()
        .child(scripts_dir_top_row(state, controls.clone()))
        .child(status_row)
        .child(
            mono(move || SharedString::from(state.init_status.with(|s| s.dir_path.clone())))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Middle)
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .child(dir_action_row(state, controls))
}

fn legacy_hooks_banner(state: ScriptsUiState) -> impl IntoElement {
    when(
        move || state.init_status.with(|s| s.legacy_hooks_present),
        move || {
            ui_banner(
                BadgeTone::Warn,
                ui_banner_text(
                    BadgeTone::Warn,
                    tr(
                        "检测到旧版 hooks/ 目录（已忽略）",
                        "Legacy hooks/ directory detected (ignored)",
                    ),
                )
                .font_weight(FontWeight::SEMIBOLD),
            )
            .gap_0p5()
            .rounded_none()
            .border(px(0.0))
            .border_b_1()
            .border_b_color(border_subtle())
            .child(
                text(tr(
                    "现已统一使用 scripts/ 与源码内 export const meta；请迁移旧脚本至 scripts/。",
                    "Scripts now live in scripts/ with export const meta; migrate legacy files when ready.",
                ))
                .text_size(px(TEXT_XS))
                .text_color(fg_secondary()),
            )
        },
    )
}

fn script_row_badges(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    entry: &ScriptEntry,
) -> impl IntoElement {
    let disabled_id = entry.id.clone();
    let mut row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1();
    if entry.roles.is_empty() {
        let label = if entry.has_file {
            tr("无导出", "No exports")
        } else {
            tr("文件缺失", "Missing file")
        };
        row = row.child(ui_badge(label, BadgeTone::Neutral));
    } else {
        for &role in &entry.roles {
            let (zh, en) = script_role_label(role);
            let mut badge = ui_badge(tr(zh, en), role_badge_tone(role));
            if role == ScriptRole::Interceptor {
                let row_id = entry.id.clone();
                badge = badge.bg(move || {
                    if is_selected_existing(state, &row_id) {
                        accent_blue_soft_hover()
                    } else {
                        accent_blue_soft()
                    }
                });
            }
            row = row.child(badge);
        }
    }
    row = row.child(when(
        move || !is_script_enabled(state, &disabled_id),
        move || ui_badge(tr("已停用", "Disabled"), BadgeTone::Neutral),
    ));
    if entry.circuit_tripped {
        let reset_file = entry.file_name.clone();
        row = row
            .child(ui_badge(tr("已熔断", "Circuit tripped"), BadgeTone::Err))
            .child(
                xs_label_button(
                    ButtonVariant::Ghost,
                    tr("重置", "Reset"),
                    ("重置熔断", "Reset circuit"),
                    status_err_fg(),
                    move || {
                        reset_script_circuit_action(state, controls.clone(), reset_file.clone());
                    },
                )
                .h(px(18.0))
                .px_1p5(),
            );
    }
    row
}

fn script_row_title_button(state: ScriptsUiState, entry: &ScriptEntry) -> impl IntoElement {
    let id = entry.id.clone();
    let (id_sel, id_dirty, select_id) = (id.clone(), id.clone(), id.clone());
    let display_name = entry
        .meta
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&entry.id)
        .to_string();
    button()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap_1p5()
        .rounded(px(RADIUS_SM))
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| {
            transition_script_selection(
                state,
                ScriptSelection::Existing(select_id.clone()),
                SelectionMode::KeepDirtySame,
            );
        })
        .child(
            text(display_name)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if is_selected_existing(state, &id_sel) {
                        accent_blue_text()
                    } else {
                        fg_primary()
                    }
                }),
        )
        .child(
            mono(format!("@{id}"))
                .number_of_lines(1)
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .child(when(
            move || is_selected_existing(state, &id_dirty) && is_draft_dirty_tracked(state),
            move || ui_status_dot(status_warn_fg),
        ))
}

fn script_row_header(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    entry: &ScriptEntry,
) -> impl IntoElement {
    let (id_enabled, toggle_id, a11y_id) = (entry.id.clone(), entry.id.clone(), entry.id.clone());
    let langs = ui_langs();
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(script_row_title_button(state, entry))
        .child(
            ui_compact_switch(
                move || is_script_enabled(state, &id_enabled),
                || None,
                move |next| {
                    toggle_script_enabled_action(state, controls.clone(), toggle_id.clone(), next);
                },
            )
            .accessibility_label(move || -> Option<SharedString> {
                let prefix = t(ui_lang(langs), "启用脚本 @", "Enable script @");
                Some(format!("{prefix}{a11y_id}").into())
            }),
        )
}

fn preview_line(t: Text, col: AdaptiveColor) -> AnyElement {
    t.number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(px(TEXT_XS))
        .text_color(col)
        .into_element()
}

fn script_row_preview_line(entry: &ScriptEntry) -> AnyElement {
    if let Some(ref err) = entry.meta_error {
        preview_line(text(err.clone()), status_err_fg())
    } else if !entry.meta.match_patterns.is_empty() {
        preview_line(mono(entry.meta.match_patterns.join(", ")), fg_secondary())
    } else {
        preview_line(text(tr("未声明 meta.match", "No meta.match")), fg_muted())
    }
}

fn script_list_row(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    entry: ScriptEntry,
) -> impl IntoElement {
    let (border_id, bg_id) = (entry.id.clone(), entry.id.clone());
    ui_card()
        .p_2p5()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .border_color(move || {
            if is_selected_existing(state, &border_id) {
                accent_blue_border()
            } else {
                border_subtle()
            }
        })
        .bg(move || {
            if is_selected_existing(state, &bg_id) {
                accent_blue_soft()
            } else {
                bg_card()
            }
        })
        .child(script_row_header(state, controls.clone(), &entry))
        .child(script_row_badges(state, controls, &entry))
        .child(script_row_preview_line(&entry))
}

pub(crate) fn scripts_list_pane(
    state: ScriptsUiState,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ensure_scripts_loaded(state, &controls);
    let list_controls = controls.clone();
    view()
        .w_full()
        .h_full()
        .bg(bg_chrome())
        .flex_col()
        .child(scripts_dir_header(state, controls))
        .child(legacy_hooks_banner(state))
        .child(
            view().flex_1().min_h(px(0.0)).w_full().child(
                scroll().w_full().h_full().child(
                    uncull_nested_scroll(view())
                        .w_full()
                        .p_2p5()
                        .gap_1p5()
                        .flex_col()
                        .child(when(
                            move || state.scripts.with(Vec::is_empty),
                            move || {
                                ui_card()
                                    .p_4()
                                    .gap_1()
                                    .rounded(px(RADIUS_MD))
                                    .child(
                                        text(tr("暂无脚本", "No scripts yet"))
                                            .text_size(px(TEXT_SM))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg_secondary()),
                                    )
                                    .child(
                                        text(tr(
                                            "点击上方「+ 新建脚本」编写 TSX，系统会从导出函数自动识别 Interceptor / Inspector / Action 角色。",
                                            "Click + New Script above to create a TSX script. Roles are inferred automatically from exported functions.",
                                        ))
                                        .text_size(px(TEXT_XS))
                                        .text_color(fg_muted()),
                                    )
                            },
                        ))
                        .child(each(
                            move || state.scripts.get(),
                            |e| {
                                (
                                    e.id.clone(),
                                    e.file_name.clone(),
                                    e.has_file,
                                    e.circuit_tripped,
                                    e.roles.clone(),
                                    e.meta.name.clone(),
                                    e.meta.match_patterns.clone(),
                                    e.meta.timeout_ms,
                                    e.meta_error.clone(),
                                )
                            },
                            move |item, _| {
                                script_list_row(state, list_controls.clone(), item.get_untracked())
                            },
                        )),
                ),
            ),
        )
}

fn scripts_badge_count(scripts_ui: Option<ScriptsUiState>, controls: &Controls) -> usize {
    scripts_ui
        .map(|st| st.scripts.with(Vec::len))
        .unwrap_or_else(|| controls.hub.scripts().len())
}

/// Compact Toolbar trigger opening the dedicated `Scripts` window (`scripts_open`).
pub(crate) fn toolbar_scripts_button(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let scripts_ui = use_context::<ScriptsUiState>();
    let open = profiles.scripts_open;
    let tint = move |rest: AdaptiveColor| {
        if open.get() { accent_blue_text() } else { rest }
    };
    let (check_controls, text_controls, click_controls) =
        (controls.clone(), controls.clone(), controls);
    no_drag(
        view()
            .tooltip(label_tip(
                "管理 TSX 脚本（改包器 / 解析器 / 动作）",
                "Manage TSX Scripts",
            ))
            .child(
                ui_toggle_button(ControlSize::Sm, move || open.get())
                    .h(px(CONTROL_H))
                    .px_2()
                    .gap_1()
                    .accessibility_label(tr_opt("脚本", "Scripts"))
                    .on_press(move || {
                        open_scripts_window(profiles, scripts_ui, &click_controls);
                    })
                    .child(glyph_px(
                        ControlSize::Sm.icon_size(),
                        || Glyph::Code,
                        move || color(tint(fg_secondary())),
                    ))
                    .child(when(
                        move || window().width.0 >= 860.0,
                        move || {
                            control_text(tr("脚本", "Scripts"))
                                .text_color(move || tint(fg_primary()))
                        },
                    ))
                    .child(when(
                        move || scripts_badge_count(scripts_ui, &check_controls) > 0,
                        move || {
                            let tc = text_controls.clone();
                            mono(move || scripts_badge_count(scripts_ui, &tc).to_string())
                                .tabular_nums()
                                .text_size(px(TEXT_XS))
                                .text_color(move || tint(fg_muted()))
                        },
                    )),
            ),
    )
}
