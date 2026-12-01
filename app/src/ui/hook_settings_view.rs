//! Settings -> Script Hooks tab UI: hooks directory initialization & status card,
//! configured/discovered script list card, and inline TSX editor card.

#[allow(unused_imports)]
use super::*;

use crate::hook_spec::{HookInitStatus, HookStage, ScriptHookEntry};

pub(crate) fn stage_short_label(stage: HookStage) -> &'static str {
    match stage {
        HookStage::Request => "req",
        HookStage::Response => "res",
        HookStage::Preview => "preview",
        HookStage::Run => "run",
    }
}

fn hooks_init_badge(state: HookUiState) -> impl IntoElement {
    let langs = ui_langs();
    let label = move || -> SharedString {
        let st = state.init_status.get();
        let lang = ui_lang(langs);
        if st.is_initialized() {
            t(lang, "✓ 已初始化", "✓ Initialized").into()
        } else if st.needs_dts_sync() {
            t(lang, "类型定义需更新", "Types outdated").into()
        } else {
            t(lang, "未初始化", "Not initialized").into()
        }
    };
    let (bg_fn, fg_fn) = (
        move || {
            let st = state.init_status.get();
            if st.is_initialized() {
                status_ok_bg()
            } else if st.needs_dts_sync() {
                status_warn_bg()
            } else {
                bg_control()
            }
        },
        move || {
            let st = state.init_status.get();
            if st.is_initialized() {
                status_ok_fg()
            } else if st.needs_dts_sync() {
                status_warn_fg()
            } else {
                fg_secondary()
            }
        },
    );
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

fn hooks_init_card(state: HookUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let init_controls = controls.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let folder_controls = controls;
    #[cfg(target_arch = "wasm32")]
    let _ = controls;

    let status_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(hooks_init_badge(state))
                .child(
                    text(move || -> SharedString {
                        let count = state.init_status.with(|s| s.script_count);
                        match ui_lang(langs) {
                            Lang::Zh => format!("脚本文件 {count} 个").into(),
                            Lang::En => format!("{count} script files").into(),
                        }
                    })
                    .tabular_nums()
                    .text_size(px(TEXT_XS))
                    .text_color(fg_secondary()),
                ),
        )
        .child(hooks_init_actions(
            state,
            init_controls,
            #[cfg(not(target_arch = "wasm32"))]
            folder_controls,
        ));

    let path_row = view()
        .w_full()
        .p_2()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .child(
            mono(move || -> SharedString {
                let p = state.init_status.with(|s| s.dir_path.clone());
                if p.is_empty() {
                    "hooks/".into()
                } else {
                    p.into()
                }
            })
            .selectable(true)
            .text_size(move || scaled_px(TEXT_XS))
            .text_color(fg_primary()),
        );

    let detail_note = text(move || -> SharedString {
        let st = state.init_status.get();
        let lang = ui_lang(langs);
        if st.is_initialized() {
            t(
                lang,
                "hooks/ 目录与 zniff-hook.d.ts 类型定义已就绪，可直接点击下方「新建脚本」或使用外部编辑器编写并自动热加载。",
                "hooks/ directory and zniff-hook.d.ts are ready. Create scripts below or edit files externally with hot reload.",
            )
            .into()
        } else if st.needs_dts_sync() {
            t(
                lang,
                "hooks/ 目录已存在，但 zniff-hook.d.ts 缺失或已过期，点击「更新类型定义」即可同步最新 SDK 类型提示。",
                "hooks/ exists, but zniff-hook.d.ts is missing or outdated. Click Update types to sync the latest SDK definitions.",
            )
            .into()
        } else {
            t(
                lang,
                "尚未初始化脚本目录。点击「初始化勾子目录」创建 hooks/ 与 zniff-hook.d.ts 类型定义（也可直接新建脚本自动完成初始化）。",
                "Hooks directory is not initialized yet. Click Initialize hooks dir to create hooks/ and zniff-hook.d.ts (or create a hook below).",
            )
            .into()
        }
    })
    .text_size(px(TEXT_XS))
    .line_height(Points(16.0))
    .text_color(fg_muted());

    settings_card(
        "脚本目录与类型提示",
        "Script Hooks Directory & Types",
        view()
            .w_full()
            .gap_2()
            .flex_col()
            .child(status_row)
            .child(path_row)
            .child(detail_note),
    )
}

fn hooks_init_actions(
    state: HookUiState,
    init_controls: Arc<Controls>,
    #[cfg(not(target_arch = "wasm32"))] folder_controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    let is_init = move || state.init_status.with(HookInitStatus::is_initialized);
    let needs_sync = move || state.init_status.with(HookInitStatus::needs_dts_sync);
    let init_btn_label = move || -> SharedString {
        let lang = ui_lang(langs);
        if is_init() {
            t(lang, "重新同步类型", "Sync types").into()
        } else if needs_sync() {
            t(lang, "更新类型定义", "Update types").into()
        } else {
            t(lang, "初始化勾子目录", "Initialize hooks dir").into()
        }
    };
    let init_controls_alt = init_controls.clone();
    let row = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(when(
            move || !is_init(),
            move || {
                let c = init_controls.clone();
                ui_button(ButtonVariant::Primary, ControlSize::Xs)
                    .disabled(move || state.busy.get())
                    .accessibility_label(tr_opt(
                        "初始化或更新脚本勾子目录",
                        "Initialize or update hooks directory",
                    ))
                    .on_press(move || initialize_hooks_dir_action(state, c.clone()))
                    .child(compact_control_text(init_btn_label, TEXT_XS).text_color(fg_on_accent()))
            },
        ))
        .child(when(is_init, move || {
            let c = init_controls_alt.clone();
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(tr_opt("重新同步类型定义", "Sync type definitions"))
                .on_press(move || initialize_hooks_dir_action(state, c.clone()))
                .child(compact_control_text(init_btn_label, TEXT_XS).text_color(fg_primary()))
        }))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("复制脚本目录路径", "Copy hooks path"))
                .on_press(move || trigger_copy_hooks_dir(state))
                .child(
                    compact_control_text(
                        move || -> SharedString {
                            if state.copy_path_done.get() {
                                tr("✓ 已复制", "✓ Copied")().into()
                            } else {
                                tr("复制路径", "Copy path")().into()
                            }
                        },
                        TEXT_XS,
                    )
                    .text_color(move || {
                        if state.copy_path_done.get() {
                            status_ok_fg()
                        } else {
                            fg_primary()
                        }
                    }),
                ),
        );
    #[cfg(not(target_arch = "wasm32"))]
    let row = row.child(
        ui_button(ButtonVariant::Outline, ControlSize::Xs)
            .accessibility_label(tr_opt("打开脚本目录", "Open hooks folder"))
            .on_press(move || open_hooks_folder(&folder_controls))
            .child(
                compact_control_text(tr("打开目录", "Open folder"), TEXT_XS)
                    .text_color(fg_primary()),
            ),
    );
    row
}

fn hook_list_badges(entry: &ScriptHookEntry) -> View {
    let mut badges = view().flex_row().flex_wrap().items_center().gap_1();
    badges = badges.child(ui_badge(format!("@{}", entry.id), BadgeTone::Accent));
    for st in &entry.stages {
        badges = badges.child(ui_badge(stage_short_label(*st), BadgeTone::Neutral));
    }
    if !entry.configured {
        badges = badges.child(ui_badge(tr("未配置", "File only"), BadgeTone::Neutral));
    }
    if !entry.has_file {
        badges = badges.child(ui_badge(tr("缺少文件", "Missing file"), BadgeTone::Warn));
    }
    if entry.circuit_tripped {
        badges = badges.child(ui_badge(tr("已熔断", "Circuit tripped"), BadgeTone::Err));
    }
    badges
}

fn hook_list_actions(
    entry: &ScriptHookEntry,
    state: HookUiState,
    controls: Arc<Controls>,
    filter: Signal<String>,
    selected: Signal<Option<u64>>,
) -> View {
    let reset_controls = controls.clone();
    let run_controls = controls.clone();
    let del_controls = controls;
    let id_for_del = entry.id.clone();
    let file_for_del = entry.file_name.clone();
    let file_for_reset = entry.file_name.clone();
    let id_for_run = entry.id.clone();
    let id_for_arm_border = entry.id.clone();
    let id_for_arm_bg = entry.id.clone();
    let id_for_arm_text = entry.id.clone();
    let id_for_arm_fg = entry.id.clone();
    let armed_for = move |id: &str| {
        state
            .delete_confirm
            .with(|slot| matches!(slot, Some((cur, _)) if cur == id))
    };

    let mut actions = view().flex_shrink_0().flex_row().items_center().gap_1();
    if entry.circuit_tripped {
        actions = actions.child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(tr_opt("重置熔断器", "Reset circuit breaker"))
                .on_press(move || {
                    reset_hook_circuit_action(state, &file_for_reset, reset_controls.clone());
                })
                .child(
                    compact_control_text(tr("重置熔断", "Reset"), TEXT_XS)
                        .text_color(status_warn_fg()),
                ),
        );
    }
    if entry.stages.contains(&HookStage::Run) && entry.has_file {
        actions = actions.child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(tr_opt("试跑脚本勾子", "Run hook now"))
                .on_press(move || {
                    launch_run_script_hook(
                        run_controls.clone(),
                        id_for_run.clone(),
                        filter.get_untracked(),
                        selected.get_untracked(),
                    );
                })
                .child(
                    compact_control_text(tr("试跑", "Run"), TEXT_XS).text_color(accent_blue_text()),
                ),
        );
    }
    let edit_entry = entry.clone();
    actions
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("编辑脚本勾子", "Edit script hook"))
                .on_press(move || open_hook_in_editor(state, Some(&edit_entry)))
                .child(compact_control_text(tr("编辑", "Edit"), TEXT_XS).text_color(fg_primary())),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .border_color(move || {
                    if armed_for(&id_for_arm_border) {
                        status_err_fg()
                    } else {
                        border_control()
                    }
                })
                .bg(move || {
                    if armed_for(&id_for_arm_bg) {
                        status_err_bg()
                    } else {
                        bg_card()
                    }
                })
                .accessibility_label(tr_opt("删除脚本勾子", "Delete script hook"))
                .on_press(move || {
                    trigger_delete_hook(state, &id_for_del, &file_for_del, del_controls.clone());
                })
                .child(
                    compact_control_text(
                        move || -> SharedString {
                            if armed_for(&id_for_arm_text) {
                                tr("确认删除", "Confirm")().into()
                            } else {
                                tr("删除", "Delete")().into()
                            }
                        },
                        TEXT_XS,
                    )
                    .text_color(move || {
                        if armed_for(&id_for_arm_fg) {
                            status_err_fg()
                        } else {
                            fg_muted()
                        }
                    }),
                ),
        )
}

fn hook_list_row(
    entry: ScriptHookEntry,
    state: HookUiState,
    controls: Arc<Controls>,
    filter: Signal<String>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let edit_id_border = entry.id.clone();
    let edit_id_bg = entry.id.clone();
    let editing_id = move |id: &str| {
        state.editor_open.get()
            && state
                .editing_original_id
                .with(|cur| cur.as_deref() == Some(id))
    };
    let title = if entry.name.is_empty() {
        entry.id.clone()
    } else {
        entry.name.clone()
    };

    let info_col = view()
        .flex_1()
        .min_w(px(0.0))
        .gap_1()
        .flex_col()
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(
                    text(title)
                        .number_of_lines(1)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                )
                .child(hook_list_badges(&entry)),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    mono(entry.file_name.clone())
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                )
                .child(
                    mono(format!("{} ms", entry.timeout_ms))
                        .tabular_nums()
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                ),
        );

    view()
        .w_full()
        .px_2p5()
        .py_2()
        .gap_2()
        .flex_row()
        .items_center()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(move || {
            if editing_id(&edit_id_border) {
                accent_blue_border()
            } else {
                border_subtle()
            }
        })
        .bg(move || {
            if editing_id(&edit_id_bg) {
                accent_blue_soft()
            } else {
                bg_card()
            }
        })
        .child(info_col)
        .child(hook_list_actions(&entry, state, controls, filter, selected))
}

fn hooks_list_card(
    state: HookUiState,
    controls: Arc<Controls>,
    filter: Signal<String>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let reload_controls = controls.clone();
    let list_controls = controls;
    let header_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(
                    control_text(tr("已配置与发现的脚本", "Configured & discovered scripts"))
                        .text_color(fg_secondary()),
                )
                .child(
                    mono(move || state.hooks.with(|l| l.len().to_string()))
                        .tabular_nums()
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .disabled(move || state.busy.get())
                        .accessibility_label(tr_opt("新建脚本勾子", "New script hook"))
                        .on_press(move || open_hook_in_editor(state, None))
                        .child(
                            compact_control_text(tr("新建脚本", "New hook"), TEXT_XS)
                                .text_color(fg_primary()),
                        ),
                )
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .disabled(move || state.busy.get())
                        .accessibility_label(tr_opt("刷新脚本列表", "Reload hooks list"))
                        .on_press(move || refresh_hooks_state(state, &reload_controls))
                        .child(
                            compact_control_text(tr("刷新", "Reload"), TEXT_XS)
                                .text_color(fg_primary()),
                        ),
                ),
        );

    let empty_block = when(
        move || state.hooks.with(Vec::is_empty),
        move || {
            view()
                .w_full()
                .py_3()
                .px_2()
                .gap_2()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_code())
                .child(
                    text(tr(
                        "暂无脚本勾子（点击「新建脚本」在应用内编写 TSX，保存后在「规则」中选择启用）",
                        "No script hooks yet (click New hook to author TSX, then enable it in Rules)",
                    ))
                    .flex_1()
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
                )
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Xs)
                        .accessibility_label(tr_opt("新建第一个脚本", "Create first hook"))
                        .on_press(move || open_hook_in_editor(state, None))
                        .child(
                            compact_control_text(tr("新建第一个脚本", "Create first hook"), TEXT_XS)
                                .text_color(fg_on_accent()),
                        ),
                )
        },
    );

    let list_block = view().w_full().gap_1p5().flex_col().child(each(
        move || state.hooks.get(),
        |item| {
            (
                item.id.clone(),
                item.file_name.clone(),
                item.configured,
                item.has_file,
                item.stages.clone(),
                item.timeout_ms,
                item.circuit_tripped,
                item.source.len(),
            )
        },
        move |item, _| {
            let entry = item.get_untracked();
            hook_list_row(entry, state, list_controls.clone(), filter, selected)
        },
    ));

    settings_card(
        "脚本勾子列表",
        "Script Hooks",
        view()
            .w_full()
            .gap_2()
            .flex_col()
            .child(header_row)
            .child(empty_block)
            .child(list_block),
    )
}

/// Complete Script Hooks Settings tab combining directory init status, list CRUD, and TSX editor.
pub(crate) fn settings_hooks_tab(props: SettingsWindowProps) -> impl IntoElement {
    let state = use_context::<HookUiState>().unwrap_or_else(init_hook_ui_state);
    ensure_hooks_loaded(state, &props.controls);

    let controls_init = props.controls.clone();
    let controls_list = props.controls.clone();
    let controls_editor = props.controls;
    let filter = props.profiles.filter;
    let selected = props.selected;

    view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(hooks_init_card(state, controls_init))
        .child(hooks_list_card(state, controls_list, filter, selected))
        .child(when(
            move || state.editor_open.get(),
            move || hook_editor_card(state, controls_editor.clone()),
        ))
}
