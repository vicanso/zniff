#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
struct MoreMenuCtx {
    open: Signal<bool>,
    controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    filter: Signal<String>,
    shown_phase: Signal<Phase>,
    share_id: Signal<String>,
    profiles: ProfileSignals,
    compose: Compose,
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    update_state: Signal<UpdateState>,
}

fn append_export_items(
    mut items: View,
    ctx: &MoreMenuCtx,
    export_har: impl Fn() + 'static,
) -> View {
    let (open, ctrl) = (ctx.open, &ctx.controls);
    items = items
        .child(ui_menu_group_label("导出", "Export"))
        .child(menu_export_row(
            open,
            export_har,
            ctrl.clone(),
            ctx.rows,
            ctx.filter,
        ))
        .child(menu_openapi_row(open, ctrl.clone(), ctx.filter))
        .child(menu_collections_row(open, ctrl.clone(), ctx.filter));
    #[cfg(not(target_arch = "wasm32"))]
    let (rules_text, mock_filter, mock_ctrl) = (ctx.profiles.rules, ctx.filter, ctrl.clone());
    items = desktop_child!(
        items,
        ui_menu_action(
            Glyph::Download,
            tr("生成本地 Mock…", "Export Mock dir…"),
            move || {
                open.set(false);
                export_mock_dir(mock_ctrl.clone(), &mock_filter.get(), rules_text);
            }
        )
    );
    items
        .child(menu_share_row(
            open,
            ctrl.clone(),
            ctx.filter,
            ctx.share_id,
            ctx.profiles,
        ))
        .child(menu_redact_row(
            open,
            ctrl.clone(),
            ctx.rows,
            ctx.seq_builder,
            ctx.compose,
            ctx.selected,
            ctx.shown_phase,
        ))
}

fn append_tools_items(
    mut items: View,
    ctx: &MoreMenuCtx,
    copy_env: impl Fn() + 'static,
    clear_unpinned: impl Fn() + 'static,
) -> View {
    #[cfg(target_arch = "wasm32")]
    let _ = &copy_env;
    let (open, rows, seq, compose, selected, phase, profiles) = (
        ctx.open,
        ctx.rows,
        ctx.seq_builder,
        ctx.compose,
        ctx.selected,
        ctx.shown_phase,
        ctx.profiles,
    );
    let seq_ctrl = ctx.controls.clone();
    items = items
        .child(menu_rule())
        .child(ui_menu_group_label("工具", "Tools"))
        .child(ui_menu_action_enabled(
            Glyph::List,
            tr("生成时序图", "Sequence diagram"),
            move || {
                let n = rows.with(Vec::len);
                if n > 0 {
                    n.to_string().into()
                } else {
                    SharedString::default()
                }
            },
            move || !rows.with(Vec::is_empty),
            move || {
                open.set(false);
                begin_sequence_diagram(&seq_ctrl, rows, seq, compose, selected, phase);
            },
        ))
        .child(
            ui_menu_inline_row(Glyph::Prompt, tr("新建", "New")).child(
                ui_row()
                    .gap_1()
                    .child(menu_inline_pill(
                        tr("构造请求", "Request"),
                        || false,
                        move || {
                            open.set(false);
                            begin_new_request(compose, selected);
                        },
                    ))
                    .child(
                        view()
                            .tooltip(ui_tooltip(tr("插入会话标记", "Insert marker")))
                            .child(menu_inline_pill(
                                tr("会话标记", "Marker"),
                                || false,
                                move || {
                                    open.set(false);
                                    profiles.marker_modal_open.set(true);
                                },
                            )),
                    ),
            ),
        );
    items = desktop_child!(items, menu_import_row(open, ctx.controls.clone(), profiles));
    items = desktop_child!(
        items,
        menu_quick_launch_row(open, ctx.controls.clone(), selected)
    );
    items = desktop_child!(
        items,
        menu_copy_config_row(open, copy_env, ctx.controls.clone())
    );
    items.child(menu_clear_unstarred_row(open, rows, clear_unpinned))
}

fn append_help_items(mut items: View, ctx: &MoreMenuCtx) -> View {
    let apple = is_apple_platform();
    let (open, profiles) = (ctx.open, ctx.profiles);
    let (scripts_ui, scripts_c, diag_c) = (
        use_context::<ScriptsUiState>(),
        ctx.controls.clone(),
        ctx.controls.clone(),
    );
    #[cfg(not(target_arch = "wasm32"))]
    let (update_state, update_c) = (ctx.update_state, ctx.controls.clone());

    items = items
        .child(menu_rule())
        .child(ui_menu_group_label("帮助", "Help"))
        .child(ui_menu_action_meta(
            Glyph::Sliders,
            tr("设置…", "Settings…"),
            move || -> SharedString {
                profiles
                    .shortcuts
                    .effective_badge(ShortcutAction::OpenSettings, apple)
                    .into()
            },
            move || {
                open.set(false);
                open_settings_tab(profiles, SettingsTab::General);
            },
        ))
        .child(ui_menu_action(
            Glyph::Code,
            tr("脚本…", "Scripts…"),
            move || {
                open.set(false);
                open_scripts_window(profiles, scripts_ui, &scripts_c);
            },
        ))
        .child(ui_menu_action_meta(
            Glyph::List,
            tr("快捷键速查", "Keyboard shortcuts"),
            move || -> SharedString {
                profiles
                    .shortcuts
                    .effective_badge(ShortcutAction::OpenShortcuts, apple)
                    .into()
            },
            move || {
                open.set(false);
                profiles.shortcuts_open.set(true);
            },
        ));
    items = desktop_child!(
        items,
        update_check_row(
            Some(open),
            update_state,
            update_c,
            ui_langs(),
            Some(profiles)
        )
    );
    let diag_label = if cfg!(target_arch = "wasm32") {
        tr("复制诊断包", "Copy Diagnostics")
    } else {
        tr("导出诊断包…", "Export Diagnostics…")
    };
    items
        .child(ui_menu_action(Glyph::Download, diag_label, move || {
            open.set(false);
            export_diagnostics_file(diag_c.clone());
        }))
        .child(ui_menu_action_meta(
            Glyph::Badge,
            tr("关于 zniff", "About zniff"),
            || format!("v{}", env!("CARGO_PKG_VERSION")).into(),
            move || {
                open.set(false);
                profiles.about_open.set(true);
            },
        ))
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
pub(crate) fn more_menu(
    open: Signal<bool>,
    export_har: impl Fn() + 'static,
    copy_env: impl Fn() + 'static,
    clear_unpinned: impl Fn() + 'static,
    import_controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    filter: Signal<String>,
    shown_phase: Signal<Phase>,
    share_id: Signal<String>,
    profiles: ProfileSignals,
    compose: Compose,
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    update_state: Signal<UpdateState>,
) -> impl IntoElement {
    let ctx = MoreMenuCtx {
        open,
        controls: import_controls,
        rows,
        filter,
        shown_phase,
        share_id,
        profiles,
        compose,
        seq_builder,
        selected,
        update_state,
    };
    let mut items = view().w_full().p_1().gap_0p5();
    items = items
        .child(menu_layout_section(
            ctx.open,
            ctx.profiles,
            ctx.controls.clone(),
        ))
        .child(menu_rule());
    items = append_export_items(items, &ctx, export_har);
    items = append_tools_items(items, &ctx, copy_env, clear_unpinned);
    items = append_help_items(items, &ctx);
    ui_scroll_popup(304.0, None, 16.0, 68.0, items)
}

fn menu_clear_unstarred_row(
    open: Signal<bool>,
    rows: Signal<Vec<Arc<RowLine>>>,
    clear_unpinned: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let has_unpinned = move || rows.with(|list| list.iter().any(|r| !r.pinned));
    let confirm_clear = signal(false);
    let clear_job = stored(None::<Spawned<()>>);
    effect(move || {
        if !open.get() {
            clear_job.replace(None);
            untracked(|| confirm_clear.set(false));
        }
    });
    let row_fg = move || {
        ui_pick(
            confirm_clear.get(),
            status_warn_fg(),
            ui_pick(has_unpinned(), fg_secondary(), fg_muted()),
        )
    };
    ui_menu_item_base()
        .destructive(true)
        .disabled(move || !has_unpinned())
        .disabled_style(|s| s.opacity(0.45))
        .close_on_select(false)
        .on_select(move || {
            if !has_unpinned() {
                return;
            }
            if confirm_clear.get_untracked() {
                clear_job.replace(None);
                confirm_clear.set(false);
                open.set(false);
                clear_unpinned();
            } else {
                confirm_clear.set(true);
                clear_job.replace(Some(set_timeout(Duration::from_millis(3500), move || {
                    confirm_clear.set(false)
                })));
            }
        })
        .hover(move |s| {
            s.bg(move || {
                ui_pick(
                    !has_unpinned(),
                    AdaptiveColor::TRANSPARENT,
                    ui_pick(
                        confirm_clear.get(),
                        status_warn_bg_hover(),
                        bg_control_hover(),
                    ),
                )
            })
        })
        .active(move |s| {
            s.bg(move || {
                ui_pick(
                    has_unpinned(),
                    bg_control_active(),
                    AdaptiveColor::TRANSPARENT,
                )
            })
        })
        .child(glyph(|| Glyph::Trash, move || color(row_fg())))
        .child(
            control_text(move || -> SharedString {
                let (zh, en) = if confirm_clear.get() {
                    ("再次点击确认清空", "Click again to clear")
                } else {
                    ("清空未星标", "Clear unstarred")
                };
                t(ui_lang(langs), zh, en).into()
            })
            .flex_1()
            .text_color(row_fg),
        )
}

fn update_phase_text(st: &UpdateState, lang: Lang, compact: bool) -> String {
    match &st.phase {
        UpdatePhase::Downloading {
            version,
            received,
            total,
        } => {
            let verb = t(lang, ui_pick(compact, "下载", "正在下载"), "Downloading");
            let rx = format_bytes(*received as usize);
            match (*total > 0, compact) {
                (true, true) => {
                    let pct = ((*received as f64 / *total as f64) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u32;
                    format!("{verb} {version} · {pct}%")
                }
                (true, false) => format!(
                    "{verb} {version} ({rx} / {})",
                    format_bytes(*total as usize)
                ),
                (false, true) => format!("{verb} {version} · {rx}"),
                (false, false) => format!("{verb} {version} ({rx})"),
            }
        }
        UpdatePhase::Installing { version } => format!(
            "{} {version}…",
            t(
                lang,
                ui_pick(compact, "安装", "正在安装更新"),
                ui_pick(compact, "Installing", "Installing update")
            )
        ),
        UpdatePhase::ReadyToRestart { version } => format!(
            "{} {version}",
            t(
                lang,
                ui_pick(compact, "重启完成", "更新已就绪，点击立即重启"),
                ui_pick(compact, "Restart for", "Update ready, click to restart")
            )
        ),
        UpdatePhase::OpenedInstaller { version } if compact => {
            let _ = version;
            t(lang, "退出完成安装", "Quit to install").to_string()
        }
        UpdatePhase::OpenedInstaller { version } => format!(
            "{} {version}",
            t(
                lang,
                "已打开安装包，点击退出以完成安装",
                "Installer opened, click to quit and finish"
            )
        ),
        UpdatePhase::Idle | UpdatePhase::Checking => match st.nudge.as_deref() {
            _ if compact => format!(
                "{} {}",
                t(lang, "更新并重启", "Update & restart"),
                st.nudge.as_deref().unwrap_or_default()
            ),
            Some(ver) if !ver.is_empty() => format!(
                "{} {ver} · {}",
                t(lang, "发现新版本", "New version"),
                t(lang, "点击更新并自动重启", "Click to update and restart")
            ),
            _ => t(lang, "检查更新", "Check for updates").to_string(),
        },
    }
}

pub(crate) fn format_update_header(st: &UpdateState, lang: Lang) -> String {
    update_phase_text(st, lang, false)
}

pub(crate) fn format_update_notes_markdown(st: &UpdateState) -> Option<String> {
    st.notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
pub(crate) fn format_update_tooltip(st: &UpdateState, lang: Lang) -> String {
    let header = format_update_header(st, lang);
    match format_update_notes_markdown(st) {
        Some(body) => format!("{header}\n\n{body}"),
        None => header,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn update_hover_card(
    trigger: impl IntoElement,
    placement: Placement,
    align: Align,
    update_state: Signal<UpdateState>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let nested = use_context::<InsideModalSurface>().is_some();
    nsh_base::hover_card()
        .open_delay(250.0)
        .close_delay(250.0)
        .placement(placement)
        .align(align)
        .offset(px(6.0))
        .margin(px(10.0))
        .popup_style(move |s| ui_popup_style_for(s, placement, align, nested))
        .popup_starting_style(move |s| ui_popup_starting_style_for(s, placement, align))
        .popup_ending_style(move |s| ui_popup_ending_style_for(s, placement, align))
        .trigger(trigger)
        .child(
            ui_col()
                .max_w(px(460.0))
                .px_3()
                .py_2p5()
                .gap_2()
                .child(
                    text(move || format_update_header(&update_state.get(), ui_lang(langs)))
                        .text_size(px(TEXT_SM))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_primary()),
                )
                .child(when(
                    move || {
                        update_state
                            .with(|st| st.notes.as_deref().is_some_and(|s| !s.trim().is_empty()))
                    },
                    move || {
                        dismiss_keyboard_on_touch(
                            view()
                                .w(px(436.0))
                                .max_h(px(360.0))
                                .pt_2()
                                .border_t_1()
                                .border_t_color(border_subtle()),
                        )
                        .child(
                            scroll().w_full().max_h(px(348.0)).pr_2().child(
                                nsh_base::text_view::text_view()
                                    .document(move || {
                                        format_update_notes_markdown(&update_state.get()).map(
                                            |md| nsh_base::text_view::Parser::new().markdown(&md),
                                        )
                                    })
                                    .selectable(true)
                                    .render_image(
                                        |InContext(img, _): &InContext<
                                            nsh_base::text_view::Image,
                                            nsh_base::text_view::TextViewImageContext,
                                        >| {
                                            let name = if img.alt.is_empty() {
                                                &img.src
                                            } else {
                                                &img.alt
                                            };
                                            ui_mono_xs(format!("[img: {name}]"))
                                                .text_color(fg_muted())
                                        },
                                    ),
                            ),
                        )
                    },
                )),
        )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn toolbar_update_pill(
    update_state: Signal<UpdateState>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    when(
        move || update_state.get().has_toolbar_pill(),
        move || {
            let (ctrl, langs) = (controls.clone(), ui_langs());
            let idle_or = move |other: AdaptiveColor| {
                ui_pick(update_state.get().is_busy(), accent_blue_soft(), other)
            };
            let pill = no_drag(
                ui_button(ButtonVariant::Outline, ControlSize::Sm)
                    .h(move || scaled_px(CONTROL_H))
                    .px_2()
                    .gap_1p5()
                    .border_color(accent_blue_border())
                    .bg(accent_blue_soft())
                    .hover(move |s| s.bg(move || idle_or(accent_blue_soft_hover())))
                    .active(move |s| s.bg(move || idle_or(bg_control_active())))
                    .disabled(move || update_state.get().is_busy())
                    .on_press(move || match update_state.get().phase {
                        UpdatePhase::ReadyToRestart { .. } => relaunch_and_exit(&ctrl),
                        UpdatePhase::OpenedInstaller { .. } => quit_for_manual_install(&ctrl),
                        UpdatePhase::Idle => {
                            if let Some(version) = update_state.get().nudge {
                                start_upgrade(ctrl.clone(), version);
                            }
                        }
                        _ => {}
                    })
                    .child(glyph_px(
                        ControlSize::Sm.icon_size(),
                        || Glyph::Download,
                        || color(accent_blue_text()),
                    ))
                    .child(
                        control_text(move || {
                            SharedString::from(update_phase_text(
                                &update_state.get(),
                                ui_lang(langs),
                                true,
                            ))
                        })
                        .text_color(accent_blue_text()),
                    ),
            );
            update_hover_card(pill, Placement::Bottom, Align::End, update_state, langs)
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn update_phase_meta(st: &UpdateState) -> SharedString {
    match &st.phase {
        UpdatePhase::Downloading {
            received, total, ..
        } => {
            let rx = format_bytes(*received as usize);
            if *total > 0 {
                format!("{rx} / {}", format_bytes(*total as usize)).into()
            } else {
                rx.into()
            }
        }
        UpdatePhase::Installing { version }
        | UpdatePhase::ReadyToRestart { version }
        | UpdatePhase::OpenedInstaller { version } => version.clone().into(),
        UpdatePhase::Idle | UpdatePhase::Checking => SharedString::default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn close_menu_opt(open: Option<Signal<bool>>) {
    if let Some(m) = open {
        m.set(false);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn update_nudge_rows(
    open: Option<Signal<bool>>,
    update_state: Signal<UpdateState>,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    when(
        move || {
            matches!(update_state.get().phase, UpdatePhase::Idle)
                && update_state.get().nudge.is_some()
        },
        move || {
            let (cu, cs) = (controls.clone(), controls.clone());
            let nudge = move || update_state.get().nudge.unwrap_or_default();
            let card = update_hover_card(
                ui_menu_action_meta(
                    Glyph::Download,
                    move || {
                        SharedString::from(format!(
                            "{} {}",
                            t(ui_lang(langs), "更新并重启", "Update & restart"),
                            nudge()
                        ))
                    },
                    move || SharedString::from(format!("v{} → {}", updater::version(), nudge())),
                    move || {
                        close_menu_opt(open);
                        if let Some(ver) = update_state.get().nudge {
                            start_upgrade(cu.clone(), ver);
                        }
                    },
                ),
                Placement::Left,
                Align::Start,
                update_state,
                langs,
            );
            view().gap_0p5().child(card).child(ui_menu_action_meta(
                Glyph::Stop,
                tr("跳过此版本", "Skip this version"),
                move || SharedString::from(nudge()),
                move || {
                    if let Some(ver) = update_state.get().nudge {
                        skip_update(&cs, &ver);
                    }
                },
            ))
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
type UpdateAction = fn(&Arc<Controls>);

#[cfg(not(target_arch = "wasm32"))]
type PhaseSpec = (
    Glyph,
    (&'static str, &'static str),
    fn(&UpdatePhase) -> bool,
    Option<UpdateAction>,
);

#[cfg(not(target_arch = "wasm32"))]
fn update_phase_row(
    open: Option<Signal<bool>>,
    update_state: Signal<UpdateState>,
    spec: PhaseSpec,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (icon, label, show, action) = spec;
    when(
        move || show(&update_state.get().phase),
        move || {
            let act_c = controls.clone();
            ui_menu_action_enabled(
                icon,
                tr(label.0, label.1),
                move || update_phase_meta(&update_state.get()),
                move || action.is_some(),
                move || {
                    if let Some(f) = action {
                        close_menu_opt(open);
                        f(&act_c);
                    }
                },
            )
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn update_check_row(
    open: Option<Signal<bool>>,
    update_state: Signal<UpdateState>,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
    settings_profiles: Option<ProfileSignals>,
) -> impl IntoElement {
    ui_menu_action_enabled(
        Glyph::Download,
        tr("检查更新", "Check for updates"),
        move || {
            let (lang, st) = (ui_lang(langs), update_state.get());
            if settings_profiles.is_some()
                && let Some(ver) = st.nudge
            {
                return ver.into();
            }
            if matches!(st.phase, UpdatePhase::Checking) {
                return t(lang, "检查中…", "Checking…").into();
            }
            if settings_profiles.is_some() {
                return SharedString::default();
            }
            match st.last_check {
                Some(UpdateCheckNotice::UpToDate(ref ver)) => {
                    SharedString::from(format!("{}v{ver}", t(lang, "已是最新 ", "Up to date ")))
                }
                Some(UpdateCheckNotice::Available(ref ver)) => ver.clone().into(),
                Some(UpdateCheckNotice::Failed(_)) => t(lang, "检查失败", "Failed").into(),
                None => SharedString::default(),
            }
        },
        move || !update_state.get().is_busy(),
        move || {
            close_menu_opt(open);
            if let Some(p) = settings_profiles
                && update_state.get().nudge.is_some()
            {
                open_settings_tab(p, SettingsTab::Updates);
            } else {
                check_update_manual(controls.clone());
            }
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn update_menu_section(
    open: Option<Signal<bool>>,
    update_state: Signal<UpdateState>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    let c_unsk = controls.clone();
    let phases: [PhaseSpec; 4] = [
        (
            Glyph::Download,
            ("正在下载更新…", "Downloading update…"),
            |p| matches!(p, UpdatePhase::Downloading { .. }),
            None,
        ),
        (
            Glyph::Download,
            ("正在安装更新…", "Installing update…"),
            |p| matches!(p, UpdatePhase::Installing { .. }),
            None,
        ),
        (
            Glyph::Play,
            ("立即重启完成更新", "Restart to finish update"),
            |p| matches!(p, UpdatePhase::ReadyToRestart { .. }),
            Some(|c| relaunch_and_exit(c)),
        ),
        (
            Glyph::Stop,
            ("退出以完成安装", "Quit to finish install"),
            |p| matches!(p, UpdatePhase::OpenedInstaller { .. }),
            Some(|c| quit_for_manual_install(c)),
        ),
    ];
    let mut box_v = view().gap_0p5().child(update_nudge_rows(
        open,
        update_state,
        controls.clone(),
        langs,
    ));
    for spec in phases {
        box_v = box_v.child(update_phase_row(open, update_state, spec, controls.clone()));
    }
    box_v
        .child(when(
            move || {
                let st = update_state.get();
                matches!(st.phase, UpdatePhase::Idle) && st.nudge.is_none() && st.ignored.is_some()
            },
            move || {
                let c = c_unsk.clone();
                ui_menu_action_meta(
                    Glyph::Download,
                    tr("恢复版本提醒", "Unskip update"),
                    move || SharedString::from(update_state.get().ignored.unwrap_or_default()),
                    move || unskip_update(&c),
                )
            },
        ))
        .child(update_check_row(open, update_state, controls, langs, None))
}
