//! Validation, persistence actions, and Settings inline editor for custom TSX layouts.

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use crate::layout_spec::LayoutContext;

pub(crate) fn validate_draft_layout(state: LayoutUiState, ctx: LayoutContext) {
    state.draft_pending_at.replace(None);
    let seq = state.draft_eval_seq.get().wrapping_add(1);
    state.draft_eval_seq.replace(seq);
    if let Err(err) = validate_layout_id_syntax(&state.draft_id.get_untracked()) {
        state.preview_status.set(Err(err));
        return;
    }
    let source = state.draft_source.get_untracked();
    #[cfg(not(target_arch = "wasm32"))]
    state.preview_status.set(
        crate::layout_runtime::eval_layout_tsx(&source, ctx).map(|spec| format_spec_summary(&spec)),
    );
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            let outcome = proxy::eval_web_layout(&source, ctx).await;
            if state.draft_eval_seq.get() == seq {
                state.preview_status.set(
                    outcome
                        .map(|spec| format_spec_summary(&spec))
                        .map_err(|err| err.to_string()),
                );
            }
            state.busy.set(false);
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_desktop_layout(
    state: LayoutUiState,
    id: &str,
    source: &str,
    ctx: LayoutContext,
    controls: &Controls,
) -> Result<(), String> {
    let spec = crate::layout_runtime::eval_layout_tsx(source, ctx)?;
    let dir = layout_store_dir();
    let entry = crate::layout_runtime::save_custom_layout(&dir, id, source)?;
    crate::layout_runtime::store_cached_layout_spec(&dir, &entry.id, ctx, &spec);
    let list = crate::layout_runtime::list_custom_layouts(&dir)
        .into_iter()
        .map(|e| CustomLayoutMeta {
            id: e.id,
            label: e.label,
            file_name: e.file_name,
            source: e.source,
        })
        .collect();
    state.custom_layouts.set(list);
    state.layouts_loaded.set(true);
    state
        .active_source
        .set(Some((entry.id.clone(), entry.source)));
    state.circuit_tripped.set(false);
    state.preview_status.set(Ok(format_spec_summary(&spec)));
    if state.active_spec.with_untracked(|cur| *cur != spec) {
        state.active_spec.set(spec);
    }
    select_custom_layout(state, &entry.id, controls);
    state.active_error.set(None);
    state.reload_rev.update(|v| *v += 1);
    Ok(())
}

pub(crate) fn save_draft_layout(state: LayoutUiState, ctx: LayoutContext, controls: Arc<Controls>) {
    state.draft_pending_at.replace(None);
    let id = match validate_layout_id_syntax(&state.draft_id.get_untracked()) {
        Ok(id) => id,
        Err(err) => {
            state.preview_status.set(Err(err));
            return;
        }
    };
    let source = state.draft_source.get_untracked();
    state.delete_confirm.set(None);

    #[cfg(not(target_arch = "wasm32"))]
    if let Err(err) = save_desktop_layout(state, &id, &source, ctx, &controls) {
        state.preview_status.set(Err(err));
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            match proxy::save_web_layout(&id, &source, ctx).await {
                Ok(entry) => {
                    let meta = CustomLayoutMeta {
                        id: entry.id.clone(),
                        label: entry.label,
                        file_name: entry.file_name,
                        source: entry.source,
                    };
                    state.custom_layouts.update(|list| {
                        list.retain(|item| item.id != meta.id);
                        list.push(meta);
                        list.sort_by(|a, b| a.id.cmp(&b.id));
                    });
                    select_custom_layout(state, &entry.id, &controls);
                    state.active_error.set(None);
                    state
                        .preview_status
                        .set(Ok("✓ 已保存并应用（Save & apply complete）".to_string()));
                    state.reload_rev.update(|v| *v += 1);
                }
                Err(err) => state.preview_status.set(Err(err.to_string())),
            }
            state.busy.set(false);
        });
    }
}

pub(crate) fn trigger_delete_layout(
    state: LayoutUiState,
    layout_mode_sig: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
) {
    let Ok(id) = validate_layout_id_syntax(&state.draft_id.get_untracked()) else {
        state.preview_status.set(Err(t_now(
            "请先输入有效的布局 ID",
            "Enter a valid layout ID first",
        )));
        return;
    };
    let now = clock::now();
    let confirmed = state.delete_confirm.with_untracked(
        |slot| matches!(slot, Some((target, until)) if target == &id && now <= *until),
    );
    if !confirmed {
        let arm_until = now + Duration::from_millis(3500);
        let armed_id = id.clone();
        state.delete_confirm.set(Some((id, arm_until)));
        set_timeout(Duration::from_millis(3500), move || {
            state.delete_confirm.update(|slot| {
                if let Some((cur_id, cur_until)) = slot
                    && *cur_id == armed_id
                    && *cur_until <= clock::now()
                {
                    *slot = None;
                }
            });
        });
        return;
    }
    state.delete_confirm.set(None);

    #[cfg(not(target_arch = "wasm32"))]
    match crate::layout_runtime::delete_custom_layout(&layout_store_dir(), &id) {
        Ok(()) => apply_deleted_layout_state(state, &id, layout_mode_sig, &controls),
        Err(err) => state.preview_status.set(Err(err)),
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            match proxy::delete_web_layout(&id).await {
                Ok(()) => apply_deleted_layout_state(state, &id, layout_mode_sig, &controls),
                Err(err) => state.preview_status.set(Err(err.to_string())),
            }
            state.busy.set(false);
        });
    }
}

fn apply_deleted_layout_state(
    state: LayoutUiState,
    id: &str,
    layout_mode_sig: Signal<config::LayoutMode>,
    controls: &Controls,
) {
    state
        .custom_layouts
        .update(|list| list.retain(|item| item.id != id));
    let mut all = state.all_pane_sizes.get_untracked();
    if all.remove(id).is_some() {
        state.all_pane_sizes.set(all.clone());
        ui_save_pref(controls, PrefName::List, |cfg| cfg.layout_pane_sizes = all);
    }
    state.editor_open.set(false);
    if state.active_id.get_untracked() == id {
        select_builtin_layout(
            state,
            layout_mode_sig,
            layout_mode_sig.get_untracked(),
            controls,
        );
    }
    state.reload_rev.update(|v| *v += 1);
}

#[cfg(not(target_arch = "wasm32"))]
fn open_layouts_folder() {
    #[cfg(not(test))]
    {
        let store_dir = layout_store_dir();
        let dir = crate::layout_runtime::layouts_dir(&store_dir);
        let _ = crate::layout_runtime::ensure_layout_types(&store_dir);
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&dir).spawn();
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("explorer").arg(&dir).spawn();
        });
    }
}

fn layout_btn(
    variant: ButtonVariant,
    zh: &'static str,
    en: &'static str,
    a11y: (&'static str, &'static str),
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let fg = match variant {
        ButtonVariant::Primary => fg_on_accent(),
        ButtonVariant::Ghost => fg_secondary(),
        _ => fg_primary(),
    };
    ui_button(variant, ControlSize::Xs)
        .accessibility_label(tr_opt(a11y.0, a11y.1))
        .on_press(on_press)
        .child(compact_control_text(tr(zh, en), TEXT_XS).text_color(fg))
}

/// Custom TSX layout selector and inline script editor inside Settings -> General -> Reading & Layout.
pub(crate) fn settings_custom_layouts_section(
    state: LayoutUiState,
    layout_mode: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ensure_custom_layouts_loaded(state);
    let (controls_chips, controls_reset) = (controls.clone(), controls.clone());
    let header_actions = ui_row()
        .gap_1()
        .child(layout_btn(
            ButtonVariant::Outline,
            "新建",
            "New",
            ("新建布局脚本", "New layout script"),
            move || {
                open_custom_layout_in_editor(state, None);
            },
        ))
        .child(layout_btn(
            ButtonVariant::Outline,
            "重载",
            "Reload",
            ("重载布局列表", "Reload layouts"),
            move || {
                reload_custom_layouts(state);
            },
        ))
        .child(when(
            move || {
                !state.active_id.with(String::is_empty)
                    && !state.active_pane_overrides.with(BTreeMap::is_empty)
            },
            move || {
                let c = controls_reset.clone();
                layout_btn(
                    ButtonVariant::Outline,
                    "重置尺寸",
                    "Reset sizes",
                    ("重置分栏尺寸", "Reset pane sizes"),
                    move || {
                        reset_pane_size_overrides(state, &c);
                    },
                )
            },
        ));
    #[cfg(not(target_arch = "wasm32"))]
    let header_actions = header_actions.child(layout_btn(
        ButtonVariant::Outline,
        "打开目录",
        "Open folder",
        ("打开布局目录", "Open layouts folder"),
        open_layouts_folder,
    ));

    ui_col()
        .w_full()
        .pt_1()
        .gap_2()
        .border_t_1()
        .border_t_color(border_subtle())
        .child(
            ui_row()
                .w_full()
                .px_2p5()
                .gap_2()
                .child(
                    control_text(tr("自定义 TSX 布局", "Custom TSX layouts"))
                        .flex_1()
                        .text_color(fg_secondary()),
                )
                .child(header_actions),
        )
        .child(custom_layout_chips(state, controls_chips))
        .child(when(
            move || state.editor_open.get(),
            move || custom_layout_editor_card(state, layout_mode, controls.clone()),
        ))
}

fn custom_layout_chips(state: LayoutUiState, controls: Arc<Controls>) -> impl IntoElement {
    view()
        .w_full()
        .px_2p5()
        .child(when(
            move || state.custom_layouts.with(Vec::is_empty),
            move || {
                ui_muted_xs(tr(
                    "暂无自定义布局脚本（点击“新建”或向 layouts/ 目录添加 .tsx 文件）",
                    "No custom TSX layouts yet (click New or add .tsx files to layouts/)",
                ))
            },
        ))
        .child(ui_row().w_full().flex_wrap().gap_1p5().child(each(
            move || state.custom_layouts.get(),
            |item| (item.id.clone(), item.label.clone()),
            move |item, _| {
                let (item_id, label) = item.with_untracked(|it| (it.id.clone(), it.label.clone()));
                let (sel_id, edit_id, b_id, bg_id, txt_id) = (
                    item_id.clone(),
                    item_id.clone(),
                    item_id.clone(),
                    item_id.clone(),
                    item_id,
                );
                let c = controls.clone();
                ui_row()
                    .h(px(ControlSize::Xs.height()))
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .rounded(px(RADIUS_SM))
                    .border_1()
                    .border_color(move || {
                        ui_pick(
                            state.active_id.with(|cur| *cur == b_id),
                            accent_blue_border(),
                            border_control(),
                        )
                    })
                    .bg(move || {
                        ui_pick(
                            state.active_id.with(|cur| *cur == bg_id),
                            accent_blue_soft(),
                            bg_control(),
                        )
                    })
                    .child(
                        button()
                            .accessibility_label(label.clone())
                            .on_press(move || select_custom_layout(state, &sel_id, &c))
                            .child(compact_control_text(label.clone(), TEXT_XS).text_color(
                                move || {
                                    ui_pick(
                                        state.active_id.with(|cur| *cur == txt_id),
                                        accent_blue_text(),
                                        fg_primary(),
                                    )
                                },
                            )),
                    )
                    .child(
                        ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                            .accessibility_label(tr_opt("编辑此布局", "Edit layout"))
                            .on_press(move || open_custom_layout_in_editor(state, Some(&edit_id)))
                            .child(glyph_px(11.0, || Glyph::RuleRewrite, || color(fg_muted()))),
                    )
            },
        )))
}

fn layout_id_row(state: LayoutUiState) -> View {
    let draft_id = state.draft_id;
    ui_row()
        .w_full()
        .gap_2()
        .child(compact_control_text(tr("布局 ID", "Layout ID"), TEXT_XS).text_color(fg_secondary()))
        .child(
            ui_text_input(
                move || draft_id.get(),
                tr("布局 ID", "Layout ID"),
                tr("例如：focus", "e.g. focus"),
                move |next| {
                    draft_id.set(next.to_string());
                    state.delete_confirm.set(None);
                },
            )
            .w(px(160.0))
            .h(move || scaled_px(ControlSize::Xs.height()))
            .px_2()
            .rounded(px(RADIUS_SM))
            .text_size(move || scaled_px(TEXT_XS)),
        )
        .child(
            compact_control_text(
                move || SharedString::from(format!("{}.tsx", draft_id.get().trim())),
                TEXT_XS,
            )
            .text_color(fg_muted()),
        )
}

fn custom_layout_editor_card(
    state: LayoutUiState,
    layout_mode: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let draft_source = state.draft_source;
    let editor_box = view()
        .w_full()
        .h(px(210.0))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(border_control())
        .bg(bg_code())
        .overflow_hidden()
        .child(ui_code_editor(
            move || SharedString::from(draft_source.get()),
            "javascript",
            CodeEditorOpts {
                font_size: 12.0,
                line_height: 18.0,
                ..CodeEditorOpts::default()
            },
            move |next| {
                draft_source.set(next.to_string());
                schedule_debounced_draft_validation(state);
            },
        ));

    ui_col()
        .w_full()
        .p_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_card())
        .child(layout_id_row(state))
        .child(editor_box)
        .child(when(
            move || {
                state
                    .preview_status
                    .with(|r| !r.as_ref().map_or_else(|e| e.is_empty(), String::is_empty))
            },
            move || {
                ui_xs(move || -> SharedString {
                    state
                        .preview_status
                        .with(|r| r.as_ref().map_or_else(Clone::clone, Clone::clone))
                        .into()
                })
                .number_of_lines(2)
                .text_overflow(EllipsizeMode::Tail)
                .text_color(move || {
                    ui_pick(
                        state.preview_status.with(Result::is_ok),
                        status_ok_fg(),
                        status_err_fg(),
                    )
                })
            },
        ))
        .child(custom_layout_actions_row(state, layout_mode, controls))
}

fn custom_layout_actions_row(
    state: LayoutUiState,
    layout_mode: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let delete_armed = move || {
        let cur = state.draft_id.get().trim().to_string();
        state
            .delete_confirm
            .with(|slot| matches!(slot, Some((id, _)) if *id == cur && !cur.is_empty()))
    };
    let can_delete = move || {
        let cur = state.draft_id.get().trim().to_string();
        !cur.is_empty()
            && state
                .custom_layouts
                .with(|list| list.iter().any(|e| e.id == cur))
    };
    let (controls_save, controls_del) = (controls.clone(), controls);
    ui_row()
        .w_full()
        .gap_1p5()
        .child(
            layout_btn(
                ButtonVariant::Outline,
                "校验",
                "Validate",
                ("校验布局脚本", "Validate layout script"),
                move || {
                    validate_draft_layout(state, current_layout_context());
                },
            )
            .disabled(move || state.busy.get()),
        )
        .child(
            layout_btn(
                ButtonVariant::Primary,
                "保存并应用",
                "Save & Apply",
                ("保存并应用布局", "Save and apply layout"),
                move || {
                    save_draft_layout(state, current_layout_context(), controls_save.clone());
                },
            )
            .disabled(move || state.busy.get()),
        )
        .child(view().flex_1())
        .child(when(can_delete, move || {
            let c = controls_del.clone();
            ui_confirm_danger_button(
                ControlSize::Xs,
                delete_armed,
                tr("删除", "Delete"),
                tr("再次点击确认删除", "Confirm delete"),
                move || trigger_delete_layout(state, layout_mode, c.clone()),
            )
            .border_color(status_err_fg())
            .accessibility_label(tr_opt("删除自定义布局", "Delete custom layout"))
        }))
        .child(layout_btn(
            ButtonVariant::Ghost,
            "取消",
            "Cancel",
            ("收起布局编辑器", "Close layout editor"),
            move || {
                state.delete_confirm.set(None);
                state.editor_open.set(false);
            },
        ))
}
