//! Left pane for the `Scripts` window + compact Toolbar button (`<data_dir>/scripts/`).

#[allow(unused_imports)]
use super::*;

use nsh_base::switch;

use crate::script_spec::{ScriptEntry, ScriptInitStatus, ScriptRole};

fn init_status_badge(state: ScriptsUiState) -> impl IntoElement {
    let langs = ui_langs();
    let label = move || -> SharedString {
        let st = state.init_status.get();
        let lang = ui_lang(langs);
        if st.is_initialized() {
            t(lang, "✓ 已初始化", "✓ Initialized").into()
        } else if st.needs_dts_sync() {
            t(lang, "类型需更新", "Types outdated").into()
        } else {
            t(lang, "未初始化", "Not initialized").into()
        }
    };
    let bg_fn = move || {
        let st = state.init_status.get();
        if st.is_initialized() {
            status_ok_bg()
        } else if st.needs_dts_sync() {
            status_warn_bg()
        } else {
            bg_control()
        }
    };
    let fg_fn = move || {
        let st = state.init_status.get();
        if st.is_initialized() {
            status_ok_fg()
        } else if st.needs_dts_sync() {
            status_warn_fg()
        } else {
            fg_secondary()
        }
    };
    view()
        .px_2()
        .py(px(2.0))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .bg(bg_fn)
        .child(
            text(label)
                .number_of_lines(1)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_fn),
        )
}

fn dir_action_row(state: ScriptsUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let init_controls = controls.clone();
    let init_label = move || -> SharedString {
        let st = state.init_status.get();
        let lang = ui_lang(langs);
        if !st.dir_exists || !st.dts_exists {
            t(lang, "初始化目录", "Init dir").into()
        } else if !st.dts_up_to_date {
            t(lang, "更新类型", "Update types").into()
        } else {
            t(lang, "同步类型", "Sync types").into()
        }
    };
    let row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt(
                    "初始化或同步脚本类型声明",
                    "Initialize or sync script types",
                ))
                .on_press(move || initialize_scripts_dir_action(state, init_controls.clone()))
                .child(compact_control_text(init_label, TEXT_XS).text_color(fg_primary())),
        );
    let row = desktop_child!(
        row,
        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
            .accessibility_label(tr_opt("打开脚本目录", "Open scripts folder"))
            .on_press(move || {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let dir = crate::script_store::scripts_dir(controls.hub.ca.dir());
                    let _ = std::fs::create_dir_all(&dir);
                    open_scripts_folder(dir);
                }
            })
            .child(
                compact_control_text(tr("打开目录", "Open folder"), TEXT_XS)
                    .text_color(fg_secondary())
            )
    );
    row.child(
        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
            .accessibility_label(tr_opt("复制脚本目录路径", "Copy scripts path"))
            .on_press(move || trigger_copy_scripts_dir(state))
            .child(
                compact_control_text(
                    move || -> SharedString {
                        let lang = ui_lang(langs);
                        if state.copy_path_done.get() {
                            t(lang, "✓ 已复制", "✓ Copied").into()
                        } else {
                            t(lang, "复制路径", "Copy path").into()
                        }
                    },
                    TEXT_XS,
                )
                .text_color(move || {
                    if state.copy_path_done.get() {
                        status_ok_fg()
                    } else {
                        fg_secondary()
                    }
                }),
            ),
    )
}

fn scripts_dir_header(state: ScriptsUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let refresh_controls = controls.clone();
    let top_row = view()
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
                .child(
                    text(tr("脚本", "Scripts"))
                        .text_size(px(TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .accessibility_label(tr_opt("刷新脚本列表", "Refresh scripts"))
                        .on_press(move || refresh_scripts_state(state, &refresh_controls))
                        .child(
                            compact_control_text(tr("刷新", "Reload"), TEXT_XS)
                                .text_color(fg_secondary()),
                        ),
                )
                .child(
                    ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                        .accessibility_label(tr_opt("新建脚本", "New script"))
                        .border_color(accent_blue_border())
                        .bg(accent_blue_soft())
                        .hover(|s| s.bg(accent_blue_soft_hover()))
                        .on_press(move || {
                            transition_script_selection(
                                state,
                                ScriptSelection::NewDraft,
                                SelectionMode::ForceReload,
                            );
                        })
                        .child(
                            compact_control_text(tr("+ 新建脚本", "+ New Script"), TEXT_XS)
                                .text_color(accent_blue_text()),
                        ),
                ),
        );

    let status_row = view()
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
                .child(init_status_badge(state))
                .child(
                    text(move || -> SharedString {
                        let count = state
                            .init_status
                            .with(|s: &ScriptInitStatus| s.script_count);
                        match ui_lang(langs) {
                            Lang::Zh => format!("{count} 个脚本").into(),
                            Lang::En => format!("{count} scripts").into(),
                        }
                    })
                    .tabular_nums()
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
                ),
        );

    view()
        .w_full()
        .p_3()
        .gap_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .flex_col()
        .child(top_row)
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
            view()
                .w_full()
                .px_3()
                .py_2()
                .gap_0p5()
                .border_b_1()
                .border_b_color(border_subtle())
                .bg(status_warn_bg())
                .flex_col()
                .child(
                    text(tr(
                        "检测到旧版 hooks/ 目录（已忽略）",
                        "Legacy hooks/ directory detected (ignored)",
                    ))
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(status_warn_fg()),
                )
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

fn script_enabled_switch(
    checked: impl Fn() -> bool + 'static,
    script_id: String,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let a11y_id = script_id.clone();
    let langs = ui_langs();
    switch()
        .flex_shrink_0()
        .p_0p5()
        .rounded_full()
        .focus_visible(apply_focus_ring)
        .accessibility_label(move || -> Option<SharedString> {
            let label = match ui_lang(langs) {
                Lang::Zh => format!("启用脚本 @{a11y_id}"),
                Lang::En => format!("Enable script @{a11y_id}"),
            };
            Some(label.into())
        })
        .checked(checked)
        .on_change(move |next: &bool| on_toggle(*next))
        .track_style(|s| {
            s.w(px(28.0))
                .h(px(16.0))
                .p(px(2.0))
                .flex_row()
                .items_center()
                .rounded_full()
                .bg(switch_track_off())
                .checked(|c| c.bg(accent_blue()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
        })
        .thumb_style(|s| {
            s.w(px(12.0))
                .h(px(12.0))
                .rounded_full()
                .bg(switch_thumb())
                .checked(|c| c.translate_x(px(12.0)))
                .transition_transform()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
        })
}

fn role_badge_tone(role: ScriptRole) -> BadgeTone {
    match role {
        ScriptRole::Interceptor => BadgeTone::Accent,
        ScriptRole::Inspector => BadgeTone::Ok,
        ScriptRole::Action => BadgeTone::Warn,
    }
}

fn script_row_badges(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    entry: &ScriptEntry,
) -> impl IntoElement {
    let disabled_id = entry.id.clone();
    let is_disabled = move || {
        !state.scripts.with(|list| {
            list.iter()
                .find(|item| item.id.eq_ignore_ascii_case(&disabled_id))
                .is_some_and(|item| item.enabled)
        })
    };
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
            let badge = ui_badge(tr(zh, en), role_badge_tone(role));
            let badge = if role == ScriptRole::Interceptor {
                let row_id = entry.id.clone();
                badge.bg(move || {
                    let selected = matches!(
                        state.selected.get(),
                        ScriptSelection::Existing(ref cur) if cur.eq_ignore_ascii_case(&row_id)
                    );
                    if selected {
                        accent_blue_soft_hover()
                    } else {
                        accent_blue_soft()
                    }
                })
            } else {
                badge
            };
            row = row.child(badge);
        }
    }
    row = row.child(when(is_disabled, move || {
        ui_badge(tr("已停用", "Disabled"), BadgeTone::Neutral)
    }));
    if entry.circuit_tripped {
        let reset_file = entry.file_name.clone();
        row = row
            .child(ui_badge(tr("已熔断", "Circuit tripped"), BadgeTone::Err))
            .child(
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .h(px(18.0))
                    .px_1p5()
                    .accessibility_label(tr_opt("重置熔断", "Reset circuit"))
                    .on_press(move || {
                        reset_script_circuit_action(state, controls.clone(), reset_file.clone());
                    })
                    .child(
                        compact_control_text(tr("重置", "Reset"), TEXT_XS)
                            .text_color(status_err_fg()),
                    ),
            );
    }
    row
}

fn script_row_header(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    entry: &ScriptEntry,
    is_sel_title: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    let id = entry.id.clone();
    let id_for_dirty = id.clone();
    let id_for_enabled = id.clone();
    let select_id = id.clone();
    let toggle_id = id.clone();
    let is_enabled = move || {
        state.scripts.with(|list| {
            list.iter()
                .find(|item| item.id.eq_ignore_ascii_case(&id_for_enabled))
                .is_some_and(|item| item.enabled)
        })
    };
    let display_name = entry
        .meta
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&entry.id)
        .to_string();
    let is_row_dirty = move || {
        matches!(
            state.selected.get(),
            ScriptSelection::Existing(ref cur) if cur.eq_ignore_ascii_case(&id_for_dirty)
        ) && is_draft_dirty_tracked(state)
    };

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            button()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .items_start()
                .gap_0p5()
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
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(
                            text(display_name)
                                .flex_shrink(1.0)
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Tail)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || {
                                    if is_sel_title() {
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
                        .child(when(is_row_dirty, move || {
                            view()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(status_warn_fg())
                        })),
                ),
        )
        .child(script_enabled_switch(
            is_enabled,
            toggle_id.clone(),
            move |next| {
                toggle_script_enabled_action(state, controls.clone(), toggle_id.clone(), next);
            },
        ))
}

fn script_row_preview_line(entry: &ScriptEntry) -> AnyElement {
    if let Some(ref err) = entry.meta_error {
        text(err.clone())
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(px(TEXT_XS))
            .text_color(status_err_fg())
            .into_element()
    } else if !entry.meta.match_patterns.is_empty() {
        mono(entry.meta.match_patterns.join(", "))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(px(TEXT_XS))
            .text_color(fg_secondary())
            .into_element()
    } else {
        text(tr("未声明 meta.match", "No meta.match"))
            .number_of_lines(1)
            .text_size(px(TEXT_XS))
            .text_color(fg_muted())
            .into_element()
    }
}

fn script_list_row(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    entry: ScriptEntry,
) -> impl IntoElement {
    let id_for_sel = entry.id.clone();
    let is_selected = move || {
        matches!(
            state.selected.get(),
            ScriptSelection::Existing(ref cur) if cur.eq_ignore_ascii_case(&id_for_sel)
        )
    };
    let is_sel_title = is_selected.clone();
    let is_sel_border = is_selected.clone();
    let is_sel_bg = is_selected;

    let header = script_row_header(state, controls.clone(), &entry, is_sel_title);
    let badges = script_row_badges(state, controls, &entry);
    let preview_line = script_row_preview_line(&entry);

    view()
        .w_full()
        .p_2p5()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(move || {
            if is_sel_border() {
                accent_blue_border()
            } else {
                border_subtle()
            }
        })
        .bg(move || {
            if is_sel_bg() {
                accent_blue_soft()
            } else {
                bg_card()
            }
        })
        .flex_col()
        .child(header)
        .child(badges)
        .child(preview_line)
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
                                view()
                                    .w_full()
                                    .p_4()
                                    .rounded(px(RADIUS_MD))
                                    .border_1()
                                    .border_color(border_subtle())
                                    .bg(bg_card())
                                    .gap_1()
                                    .flex_col()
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
                            |entry| {
                                (
                                    entry.id.clone(),
                                    entry.file_name.clone(),
                                    entry.has_file,
                                    entry.circuit_tripped,
                                    entry.roles.clone(),
                                    entry.meta.name.clone(),
                                    entry.meta.match_patterns.clone(),
                                    entry.meta.timeout_ms,
                                    entry.meta_error.clone(),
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
    let is_tinted = move || open.get();
    let check_controls = controls.clone();
    let text_controls = controls.clone();
    let click_controls = controls;
    view()
        .window_drag(false)
        .flex_shrink_0()
        .tooltip(label_tip(
            "管理 TSX 脚本（改包器 / 解析器 / 动作）",
            "Manage TSX Scripts",
        ))
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Sm)
                .h(px(CONTROL_H))
                .px_2()
                .gap_1()
                .border_1()
                .border_color(move || {
                    if is_tinted() {
                        accent_blue_border()
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .bg(move || {
                    if is_tinted() {
                        accent_blue_soft()
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .accessibility_label(tr_opt("脚本", "Scripts"))
                .on_press(move || {
                    open_scripts_window(profiles, scripts_ui, &click_controls);
                })
                .child(glyph_px(
                    ControlSize::Sm.icon_size(),
                    || Glyph::Code,
                    move || {
                        color(if is_tinted() {
                            accent_blue_text()
                        } else {
                            fg_secondary()
                        })
                    },
                ))
                .child(when(
                    move || window().width.0 >= 860.0,
                    move || {
                        control_text(tr("脚本", "Scripts")).text_color(move || {
                            if is_tinted() {
                                accent_blue_text()
                            } else {
                                fg_primary()
                            }
                        })
                    },
                ))
                .child(when(
                    move || scripts_badge_count(scripts_ui, &check_controls) > 0,
                    move || {
                        let text_controls = text_controls.clone();
                        mono(move || scripts_badge_count(scripts_ui, &text_controls).to_string())
                            .tabular_nums()
                            .text_size(px(TEXT_XS))
                            .text_color(move || {
                                if is_tinted() {
                                    accent_blue_text()
                                } else {
                                    fg_muted()
                                }
                            })
                    },
                )),
        )
}
