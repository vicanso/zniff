#[allow(unused_imports)]
use super::*;

fn profile_export_current_snapshot(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
) -> Option<config::SavedProfile> {
    let kind_now = draft.kind.get();
    let rules_now = if profiles.editing_group.with(|g| g.is_some()) {
        profiles.rules.get()
    } else {
        draft_rules_with_op(
            &profiles.rules.get(),
            &draft.host.get(),
            &draft.path.get(),
            &draft.op.get(),
            &draft.from.get(),
            &draft.to.get(),
            draft.modes.mode_for(kind_now),
            kind_now,
        )
    };
    let (name_now, f, b, u) = (
        profiles.name.get(),
        profiles.filter.get(),
        profiles.bypass.get(),
        profiles.upstream.get(),
    );
    let effective_name = if !name_now.trim().is_empty() {
        name_now.trim().to_string()
    } else {
        profiles
            .saved
            .with(|items| matched_saved_profile(items, &f, &b, &rules_now, &u))
            .unwrap_or_default()
    };
    push_saved_profile(
        &[],
        &effective_name,
        &f,
        &b,
        &rules_now,
        &u,
        profiles.rules_on.get(),
        profiles.breaks_on.get(),
        profiles.show_tunnels.get(),
    )
    .pop()
    .or_else(|| {
        (!effective_name.is_empty()).then(|| {
            profiles.saved.with(|items| {
                items
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(&effective_name))
                    .cloned()
            })
        })?
    })
}

fn profile_export_menu(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    dropdown_open: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (langs, open) = (ui_langs(), signal(false));
    let can_current = move || profile_export_current_snapshot(profiles, draft).is_some();
    let can_all = move || !profiles.saved.with(Vec::is_empty);
    let (cur_c, all_c) = (controls.clone(), controls);

    let trigger = ui_control_trigger(move || open.get())
        .h(move || scaled_px(CONTROL_H))
        .gap_1()
        .tooltip(ui_tooltip_disabled(
            move || open.get(),
            tr(
                "选择导出当前预设或全部已保存预设（TOML）",
                "Export current or all saved presets as TOML",
            ),
        ))
        .child(control_text(tr("导出", "Export")).text_color(fg_secondary()))
        .child(glyph_px(10.0, || Glyph::Chevron, || color(fg_muted())));

    ui_menu_with(open, Placement::Bottom, Align::End, move |next| {
        if next {
            dropdown_open.set(false);
        }
    })
    .offset(px(4.0))
    .margin(px(8.0))
    .trigger(trigger)
    .child(
        ui_col()
            .w(px(236.0))
            .p_1()
            .gap_0p5()
            .child(action_item_enabled(
                tr("导出当前预设 TOML", "Export current preset"),
                can_current,
                move || {
                    open.set(false);
                    if let Some(snapshot) = profile_export_current_snapshot(profiles, draft) {
                        export_profiles_clipboard(&cur_c, &[snapshot]);
                    }
                },
            ))
            .child(action_item_enabled(
                move || {
                    let n = profiles.saved.with(Vec::len);
                    SharedString::from(match ui_lang(langs) {
                        Lang::Zh => format!("导出全部已保存预设（{n}）"),
                        Lang::En => format!("Export all saved presets ({n})"),
                    })
                },
                can_all,
                move || {
                    open.set(false);
                    let all = profiles.saved.get_untracked();
                    if !all.is_empty() {
                        export_profiles_clipboard(&all_c, &all);
                    }
                },
            )),
    )
}

fn preview_import_status(raw: &str, lang: Lang) -> Option<(String, bool)> {
    if let Some(msg) = preview_rule_import(raw, lang) {
        return Some((msg, false));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(match parse_profiles_from_text_or_path(trimmed) {
        Ok(list) => (
            match lang {
                Lang::Zh => format!("检测到 TOML 预设：{} 个", list.len()),
                Lang::En => format!("TOML presets detected: {}", list.len()),
            },
            false,
        ),
        Err(err) => (
            match lang {
                Lang::Zh => format!("解析提示：{err}"),
                Lang::En => format!("Parse notice: {err}"),
            },
            true,
        ),
    })
}

fn profile_primary_btn(
    size: ControlSize,
    ready: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
    label: impl IntoElement,
) -> ButtonElement {
    ui_button(ButtonVariant::Primary, size)
        .border_1()
        .border_color(move || ui_pick(ready(), accent_blue(), border_control()))
        .bg(move || ui_pick(ready(), accent_blue(), bg_control()))
        .hover(move |s| s.bg(move || ui_pick(ready(), accent_blue_hover(), bg_control())))
        .active(move |s| s.bg(move || ui_pick(ready(), accent_blue_active(), bg_control())))
        .disabled(move || !ready())
        .disabled_style(|s| s.opacity(0.55))
        .on_press(move || {
            if ready() {
                on_press();
            }
        })
        .child(label)
}

fn import_outline_btn(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    ui_button(ButtonVariant::Outline, ControlSize::Xs)
        .bg(bg_control())
        .on_press(on_press)
        .child(compact_control_text(label, TEXT_XS).text_color(fg_secondary()))
}

fn profile_import_header(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    import_open: Signal<bool>,
    import_text: Signal<String>,
    controls: Arc<Controls>,
) -> View {
    let ready = move || !import_text.get().trim().is_empty();
    let title = ui_sm_text(tr(
        "粘贴 TOML / Whistle / Charles XML 导入",
        "Paste TOML, Whistle, or Charles XML to import",
    ))
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(fg_muted());
    let actions = ui_row()
        .flex_shrink_0()
        .gap_1p5()
        .child(when(
            move || !import_text.get().is_empty(),
            move || {
                import_outline_btn(tr("清空", "Clear"), move || {
                    import_text.set(String::new())
                })
            },
        ))
        .child(
            import_outline_btn(tr("取消", "Cancel"), move || {
                import_text.set(String::new());
                import_open.set(false);
            })
            .px_2p5(),
        )
        .child(
            profile_primary_btn(
                ControlSize::Xs,
                ready,
                move || {
                    if import_profiles_text(&controls, &import_text.get(), profiles) {
                        clear_quick_draft(draft);
                        import_text.set(String::new());
                        import_open.set(false);
                    }
                },
                compact_control_text(tr("确认导入", "Confirm Import"), TEXT_XS)
                    .text_color(move || ui_pick(ready(), fg_on_accent(), fg_muted())),
            )
            .px_2p5(),
        );
    ui_row_between().child(title).child(actions)
}

fn profile_import_editor(import_text: Signal<String>) -> View {
    ensure_highlighters_registered();
    guard_culled_pointer_events(view())
        .w_full()
        .h(px(116.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_code())
        .overflow_hidden()
        .child(
            editor()
                .value(move || SharedString::from(import_text.get()))
                .auto_focus(true)
                .language("toml")
                .line_numbers(true)
                .folding(false)
                .soft_wrap(true)
                .font_size(move || scaled_px(12.0))
                .line_height(move || scaled_px(18.0))
                .scroll_beyond_last_line(false)
                .placeholder(move || {
                    SharedString::from(tr(
                        "粘贴 TOML 预设、Whistle 规则或 Charles XML…",
                        "Paste TOML preset, Whistle rules, or Charles XML…",
                    )())
                })
                .on_change(move |text: &SharedString| import_text.set(text.to_string()))
                .size_full(),
        )
}

fn profile_import_drawer(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    import_open: Signal<bool>,
    import_text: Signal<String>,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    when(
        move || import_open.get(),
        move || {
            let import_preview =
                computed(move || import_text.with(|t| preview_import_status(t, ui_lang(langs))));
            ui_col()
                .w_full()
                .p_2p5()
                .gap_2()
                .rounded(px(RADIUS_MD))
                .bg(bg_canvas())
                .child(profile_import_header(
                    profiles,
                    draft,
                    import_open,
                    import_text,
                    controls.clone(),
                ))
                .child(profile_import_editor(import_text))
                .child(when(
                    move || import_preview.with(Option::is_some),
                    move || {
                        let is_err =
                            move || import_preview.with(|p| p.as_ref().is_some_and(|(_, e)| *e));
                        ui_xs(move || {
                            SharedString::from(
                                import_preview.with(|p| {
                                    p.as_ref().map(|(m, _)| m.clone()).unwrap_or_default()
                                }),
                            )
                        })
                        .number_of_lines(2)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(move || ui_pick(is_err(), status_warn_fg(), accent_blue_text()))
                    },
                ))
        },
    )
}

fn profile_dock_top_row(ctx: &ProfileDockMenuCtx, import_open: Signal<bool>) -> View {
    let (profiles, draft, dropdown_open, history_open) =
        (ctx.profiles, ctx.draft, ctx.dropdown_open, ctx.history_open);
    let tip = ui_tooltip(if cfg!(target_arch = "wasm32") {
        tr(
            "展开/收起粘贴 TOML / Whistle / Charles XML 导入面板",
            "Toggle import drawer (TOML / Whistle / Charles XML)",
        )
    } else {
        tr(
            "展开/收起导入面板，支持 TOML / Whistle / Charles XML（或拖拽文件到窗口）",
            "Toggle import drawer for TOML, Whistle, or Charles XML (or drop file)",
        )
    });
    ui_row_between()
        .h(px(CONTROL_H))
        .gap_1p5()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_1p5()
                .child(profile_saved_menu(ctx.clone()))
                .child(profile_history_menu(ctx.clone())),
        )
        .child(
            ui_row()
                .flex_shrink_0()
                .gap_1p5()
                .child(profile_export_menu(
                    profiles,
                    draft,
                    dropdown_open,
                    ctx.controls.clone(),
                ))
                .child(
                    ui_control_trigger(move || import_open.get())
                        .flex_shrink_0()
                        .h(move || scaled_px(CONTROL_H))
                        .px_2p5()
                        .justify_center()
                        .tooltip(tip)
                        .on_press(move || {
                            dropdown_open.set(false);
                            history_open.set(false);
                            import_open.update(|open| *open = !*open);
                        })
                        .child(control_text(tr("导入", "Import")).text_color(move || {
                            ui_pick(import_open.get(), accent_blue_text(), fg_secondary())
                        })),
                ),
        )
}

fn profile_save_tip(
    profiles: ProfileSignals,
    save_ready: Memo<bool>,
    langs: Signal<Option<Lang>>,
) -> nsh_base::TooltipElement {
    ui_tooltip(move || -> SharedString {
        let lang = ui_lang(langs);
        let (zh, en) = if save_ready.get() {
            ("保存或更新同名预设", "Save or update matching preset")
        } else if !config_set(profiles.filter, profiles.bypass, profiles.upstream)
            && profiles.rules.get().trim().is_empty()
        {
            (
                "工作区为空，请先填写过滤、规则、直通或上游",
                "Workspace is empty — add filter, rules, bypass, or upstream first",
            )
        } else {
            (
                "当前工作区与已保存预设一致，无需重复保存",
                "No unsaved changes against matching preset",
            )
        };
        t(lang, zh, en).into()
    })
}

fn profile_dock_name_row(
    ctx: &ProfileDockMenuCtx,
    save_ready: Memo<bool>,
    langs: Signal<Option<Lang>>,
) -> View {
    let (profiles, draft, adopted, dropdown_open, history_open) = (
        ctx.profiles,
        ctx.draft,
        ctx.adopted,
        ctx.dropdown_open,
        ctx.history_open,
    );
    let (blank_c, save_c) = (ctx.controls.clone(), ctx.controls.clone());
    ui_row()
        .w_full()
        .h(px(CONTROL_H))
        .gap_1p5()
        .child(view().flex_1().min_w(px(0.0)).child(side_input(
            profiles.name,
            tr("预设名称（可选，同名覆盖）", "Preset name (optional, overwrites match)"),
            CONTROL_H,
            false,
            move |text| profiles.name.set(text.to_string()),
        )))
        .child(
            view()
                .flex_shrink_0()
                .tooltip(ui_tooltip(tr(
                    "清空当前工作区条件以开始新预设（原内容会保留在历史中）",
                    "Clear workspace filter/rules to start a new preset (previous state kept in History)",
                )))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Sm)
                        .h(move || scaled_px(CONTROL_H))
                        .px_3()
                        .bg(bg_control())
                        .on_press(move || {
                            dropdown_open.set(false);
                            history_open.set(false);
                            adopted.set(true);
                            record_current_profile_history(profiles);
                            blank_working_setup(profiles, draft, &blank_c);
                        })
                        .child(control_text(tr("新建预设", "New preset")).text_color(fg_secondary())),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .tooltip(profile_save_tip(profiles, save_ready, langs))
                .child(
                    profile_primary_btn(
                        ControlSize::Sm,
                        move || save_ready.get(),
                        move || {
                            dropdown_open.set(false);
                            commit_and_save_profile(profiles, draft, None, &save_c);
                            dismiss_keyboard();
                        },
                        control_text(tr("保存", "Save"))
                            .text_color(move || ui_pick(save_ready.get(), fg_on_accent(), fg_muted())),
                    )
                    .h(px(CONTROL_H))
                    .px_3p5(),
                ),
        )
}

fn setup_profile_dock_effects(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    adopted: Signal<bool>,
    dropdown_open: Signal<bool>,
    history_open: Signal<bool>,
) {
    effect(move || {
        if adopted.get() {
            return;
        }
        if !profiles.name.get().trim().is_empty() {
            untracked(|| adopted.set(true));
            return;
        }
        if let Some(name) = profiles.saved.with(|items| {
            matched_saved_profile(
                items,
                &profiles.filter.get(),
                &profiles.bypass.get(),
                &profiles.rules.get(),
                &profiles.upstream.get(),
            )
        }) {
            untracked(|| {
                profiles.name.set(name);
                adopted.set(true);
            });
        }
    });
    let seen_deselect_rev = signal(profiles.deselect_rev.get_untracked());
    effect(move || {
        let rev = profiles.deselect_rev.get();
        if rev != seen_deselect_rev.get_untracked() {
            untracked(|| {
                seen_deselect_rev.set(rev);
                adopted.set(true);
                dropdown_open.set(false);
                history_open.set(false);
                clear_quick_draft(draft);
            });
        }
    });
}

pub(crate) fn profile_dock(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    import_open: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    let (dropdown_open, history_open, adopted, import_text) = (
        signal(false),
        signal(false),
        signal(false),
        signal(String::new()),
    );
    let menu_ctx = ProfileDockMenuCtx {
        profiles,
        draft,
        adopted,
        dropdown_open,
        history_open,
        controls: controls.clone(),
    };
    setup_profile_dock_effects(profiles, draft, adopted, dropdown_open, history_open);
    let save_ready = computed(move || {
        let kind_now = draft.kind.get();
        profiles.saved.with(|saved_list| {
            profile_save_ready(
                saved_list,
                &profiles.name.get(),
                &profiles.filter.get(),
                &profiles.bypass.get(),
                &profiles.rules.get(),
                &profiles.upstream.get(),
                profiles.rules_on.get(),
                profiles.breaks_on.get(),
                profiles.show_tunnels.get(),
                &draft.host.get(),
                &draft.path.get(),
                &draft.op.get(),
                &draft.from.get(),
                &draft.to.get(),
                draft.modes.mode_for(kind_now),
                kind_now,
            )
        })
    });

    ui_col()
        .w_full()
        .flex_shrink_0()
        .px_3()
        .py_2p5()
        .gap_2()
        .border_t_1()
        .border_t_color(border_subtle())
        .child(profile_import_drawer(
            profiles,
            draft,
            import_open,
            import_text,
            controls,
            langs,
        ))
        .child(
            ui_col()
                .w_full()
                .gap_1p5()
                .child(profile_dock_top_row(&menu_ctx, import_open))
                .child(profile_dock_name_row(&menu_ctx, save_ready, langs)),
        )
}
