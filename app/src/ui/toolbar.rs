#[allow(unused_imports)]
use super::*;

pub(crate) const TOOLBAR_H: f32 = 42.0;
pub(crate) const TOOLBAR_PAD_END: f32 = 12.0;
pub(crate) const TITLE_BAR_CONTROLS_GAP: f32 = 6.0;

/// Reserves horizontal toolbar padding for native window controls (macOS traffic
/// lights, GTK `WindowControls`, Windows caption buttons) so edge controls remain clickable.
pub(crate) fn toolbar_side_padding(title_left: f32, title_right: f32) -> (f32, f32) {
    let left = if title_left > 0.0 {
        (title_left + TITLE_BAR_CONTROLS_GAP).max(LIST_INSET)
    } else {
        LIST_INSET
    };
    let right = if title_right > 0.0 {
        (title_right + TITLE_BAR_CONTROLS_GAP).max(TOOLBAR_PAD_END)
    } else {
        TOOLBAR_PAD_END
    };
    (left, right)
}

pub(crate) fn toolbar_bar_height(title_top: f32) -> f32 {
    title_top.max(TOOLBAR_H)
}

fn toolbar_divider() -> nsh_base::ToolbarSeparatorElement {
    toolbar_separator()
        .w(px(1.0))
        .h(px(16.0))
        .mx_0p5()
        .flex_shrink_0()
        .bg(border_divider())
}

fn status_has_error(status: StatusMsg) -> bool {
    matches!(
        status,
        StatusMsg::BindFailed { .. }
            | StatusMsg::CaUnavailable(_)
            | StatusMsg::StopRestoreFailed(_)
            | StatusMsg::ProxyApplyFailed { .. }
            | StatusMsg::ProxyRestoreFailed(_)
    )
}

pub(crate) fn toolbar_shows_sidebar_toggle(
    layout_mode: Signal<config::LayoutMode>,
    layout_ui: Option<LayoutUiState>,
) -> bool {
    match layout_ui {
        Some(ui) => ui.active_spec.with(|s| {
            s.root
                .contains_module(crate::layout_spec::ViewModule::Sidebar)
        }),
        None => layout_mode.get() == config::LayoutMode::Split,
    }
}

/// Title-bar toggle button for the left Domains & Apps sidebar in Split layout.
pub(crate) fn toolbar_sidebar_toggle(
    layout_mode: Signal<config::LayoutMode>,
    sidebar_collapsed: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let layout_ui = use_context::<LayoutUiState>();
    when(
        move || toolbar_shows_sidebar_toggle(layout_mode, layout_ui),
        move || {
            let ctrl = controls.clone();
            let c = move || sidebar_collapsed.get();
            view()
                .window_drag(false)
                .ml(move || px(toolbar_lead_gap()))
                .mr_1()
                .flex_shrink_0()
                .tooltip(ui_tooltip(move || {
                    tr(
                        ui_pick(c(), "展开侧边栏", "收起侧边栏"),
                        ui_pick(c(), "Expand sidebar", "Collapse sidebar"),
                    )()
                }))
                .child(
                    ui_icon_button(ButtonVariant::Ghost, ControlSize::Sm)
                        .selected(move || !c())
                        .expanded(move || Some(!c()))
                        .selected_style(|s| s.bg(bg_control()))
                        .accessibility_label(move || {
                            Some(SharedString::from(tr(
                                ui_pick(c(), "展开域名与应用栏", "收起域名与应用栏"),
                                ui_pick(
                                    c(),
                                    "Expand Domains & Apps sidebar",
                                    "Collapse Domains & Apps sidebar",
                                ),
                            )()))
                        })
                        .on_press(move || {
                            if let Some(layout_ref) = use_context::<SidebarLayoutRef>() {
                                layout_ref.animate();
                            }
                            let next = !c();
                            sidebar_collapsed.set(next);
                            ui_save_pref(&ctrl, PrefName::List, |cfg| cfg.sidebar_collapsed = next);
                        })
                        .child(glyph_px(
                            ControlSize::Sm.icon_size(),
                            move || ui_pick(c(), Glyph::Sidebar, Glyph::SidebarOpen),
                            move || color(ui_pick(c(), fg_secondary(), fg_primary())),
                        )),
                )
        },
    )
}

/// Formats the hover tooltip for the toolbar primary filter pill, preserving the
/// full untruncated filter expression (and any active secondary filter) plus the
/// click-to-toggle hint.
pub(crate) fn format_filter_pill_tooltip(
    primary_filter: &str,
    effective_filter: &str,
    filter_enabled: bool,
    lang: Lang,
) -> String {
    let (primary, effective) = (primary_filter.trim(), effective_filter.trim());
    let secondary = if !filter_enabled {
        effective
    } else if !effective.is_empty() && effective != primary {
        effective
            .strip_prefix(primary)
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or(effective)
    } else {
        ""
    };
    let hint = t(
        lang,
        ui_pick(filter_enabled, "点击暂停主过滤", "主过滤已暂停 · 点击启用"),
        ui_pick(
            filter_enabled,
            "Click to pause primary filter",
            "Primary filter paused · Click to enable",
        ),
    );
    let mut lines = Vec::with_capacity(3);
    if !primary.is_empty() {
        lines.push(primary.to_string());
    }
    if !secondary.is_empty() {
        lines.push(format!(
            "{}{secondary}",
            t(lang, "二次过滤: ", "Secondary filter: ")
        ));
    }
    lines.push(hint.to_string());
    lines.join("\n")
}

#[cfg(target_arch = "wasm32")]
fn toolbar_brand_view() -> View {
    ui_row().pr_1().child(
        apply_type_role(text("zniff"), TypeRole::Heading)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg_primary()),
    )
}

fn toolbar_filter_toggle_pill(
    profiles: ProfileSignals,
    filter: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let active = move || profiles.filter_enabled.get();
    let fg = move || ui_pick(active(), accent_blue_text(), fg_muted());
    view()
        .window_drag(false)
        .max_w(px(240.0))
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .tooltip(ui_tooltip(move || -> SharedString {
            format_filter_pill_tooltip(
                &profiles.filter.get(),
                &filter.get(),
                profiles.filter_enabled.get(),
                ui_lang(langs),
            )
            .into()
        }))
        .child(
            ui_toggle_button(ControlSize::Sm, active)
                .h(move || scaled_chrome_px(CONTROL_H))
                .max_w(px(240.0))
                .min_w(px(0.0))
                .px_2()
                .gap_1()
                .overflow_hidden()
                .flex_shrink(1.0)
                .justify_start()
                .border_color(move || ui_pick(active(), accent_blue_border(), border_control()))
                .bg(move || ui_pick(active(), accent_blue_soft(), bg_control()))
                .hover(move |s| {
                    s.bg(move || ui_pick(active(), accent_blue_soft_hover(), bg_control_hover()))
                })
                .accessibility_label(tr_opt("切换过滤生效状态", "Toggle filter active state"))
                .on_press(move || profiles.filter_enabled.update(|on| *on = !*on))
                .child(glyph_px(
                    ControlSize::Xs.icon_size(),
                    move || ui_pick(active(), Glyph::Check, Glyph::History),
                    move || color(fg()),
                ))
                .child(
                    mono(move || -> SharedString {
                        format!(
                            "{}{}",
                            t(ui_lang(langs), "过滤: ", "Filter: "),
                            profiles.filter.get().trim()
                        )
                        .into()
                    })
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_size(px(TEXT_SM))
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(fg),
                ),
        )
}

fn toolbar_condition_summary(
    startup_error: impl Fn() -> Option<String> + Copy + 'static,
    condition_info: impl Fn() -> (String, bool, bool) + Copy + 'static,
) -> impl IntoElement {
    when(
        move || startup_error().is_none() && condition_info().1,
        move || {
            mono(move || condition_info().0)
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_SM))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || {
                    if condition_info().2 {
                        fg_muted()
                    } else {
                        fg_secondary()
                    }
                })
        },
    )
    .otherwise(move || {
        text(move || startup_error().unwrap_or_else(|| condition_info().0))
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(px(TEXT_SM))
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(move || {
                if startup_error().is_some() {
                    status_warn_fg()
                } else {
                    fg_muted()
                }
            })
    })
}

fn toolbar_center_strip(
    status: Signal<StatusMsg>,
    profiles: ProfileSignals,
    filter: Signal<String>,
    controls: &Arc<Controls>,
    draft: QuickRuleDraftSignals,
    update_state: Signal<UpdateState>,
) -> View {
    let langs = ui_langs();
    let (preset_c, net_c) = (controls.clone(), controls.clone());
    #[cfg(not(target_arch = "wasm32"))]
    let update_c = controls.clone();
    #[cfg(target_arch = "wasm32")]
    let _ = update_state;
    let startup_error = move || {
        let s = status.get();
        status_has_error(s.clone()).then(|| s.text(ui_lang(langs)))
    };
    let condition_info = move || {
        let effective = effective_rules_text(&profiles.rules.get(), &profiles.rule_groups.get());
        toolbar_status_summary(
            &profiles.filter.get(),
            &filter.get(),
            profiles.filter_enabled.get(),
            &profiles.bypass.get(),
            &effective,
            &profiles.upstream.get(),
            profiles.rules_on.get(),
            ui_lang(langs),
        )
    };
    let has_primary = move || !profiles.filter.get().trim().is_empty();

    let island = ui_row()
        .min_w(px(0.0))
        .max_w(px(620.0))
        .flex_shrink(1.0)
        .h(move || scaled_chrome_px(CONTROL_H + 4.0))
        .px_1p5()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_control())
        .overflow_hidden()
        .child(when(
            move || startup_error().is_none(),
            move || {
                view()
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .child(preset_pill_popover(profiles, preset_c.clone(), draft))
            },
        ))
        .child(when(
            move || startup_error().is_none() && has_primary(),
            move || toolbar_filter_toggle_pill(profiles, filter, langs),
        ))
        .child(when(
            move || startup_error().is_some() || !has_primary(),
            move || toolbar_condition_summary(startup_error, condition_info),
        ))
        .child(when(
            move || startup_error().is_none(),
            move || {
                view()
                    .min_w(px(0.0))
                    .flex_shrink(0.0)
                    .child(toolbar_active_network_alert(profiles, net_c.clone()))
            },
        ));
    let island = desktop_child!(island, toolbar_update_pill(update_state, update_c));

    ui_row()
        .flex_1()
        .min_w(px(0.0))
        .px_2()
        .justify_center()
        .overflow_hidden()
        .child(island)
}

fn empty_quick_draft() -> QuickRuleDraftSignals {
    QuickRuleDraftSignals::new()
}

fn desktop_title_bar_edges() -> Edges<Points> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::element::desktop::title_bar()
    }
    #[cfg(target_arch = "wasm32")]
    {
        Edges::default()
    }
}

pub(crate) fn desktop_has_left_window_controls() -> bool {
    desktop_title_bar_edges().left.0 > 0.0 || cfg!(target_os = "macos")
}

fn toolbar_lead_gap() -> f32 {
    let edges = desktop_title_bar_edges();
    let (left, _) = toolbar_side_padding(edges.left.0, edges.right.0);
    (left - edges.left.0).max(0.0)
}

fn toolbar_trail_gap() -> f32 {
    let edges = desktop_title_bar_edges();
    let (_, right) = toolbar_side_padding(edges.left.0, edges.right.0);
    (right - edges.right.0).max(0.0)
}

fn toolbar_frame_shell(bar: nsh_base::TitleBarElement) -> View {
    apply_macos_window_material(
        view().w_full().flex_shrink_0().window_drag(true),
        nsh_core::MacOsBackdropMaterial::Titlebar,
        bg_chrome(),
    )
    .child(bar)
}

fn toolbar_frame() -> nsh_base::TitleBarElement {
    nsh_base::title_bar()
        .w_full()
        .gap_1()
        .h(move || scaled_chrome_px(toolbar_bar_height(desktop_title_bar_edges().top.0)))
        .border_b_1()
        .border_b_color(border_subtle())
}

fn toolbar_start_button(running: Signal<bool>, toggle: impl Fn() + 'static) -> impl IntoElement {
    let langs = ui_langs();
    primary_button(
        move || {
            SharedString::from(t(
                ui_lang(langs),
                ui_pick(running.get(), "停止", "开始"),
                ui_pick(running.get(), "Stop", "Start"),
            ))
        },
        move || running.get(),
        toggle,
    )
    .mr(move || px(toolbar_trail_gap()))
}

fn toolbar_lead_bar(
    status: Signal<StatusMsg>,
    profiles: ProfileSignals,
    filter: Signal<String>,
    controls: &Arc<Controls>,
    draft: QuickRuleDraftSignals,
    update_state: Signal<UpdateState>,
) -> nsh_base::TitleBarElement {
    let left = toolbar_frame()
        .child(toolbar_sidebar_toggle(
            profiles.layout_mode,
            profiles.sidebar_collapsed,
            controls.clone(),
        ))
        .child(toolbar_layout_switcher(
            profiles.layout_mode,
            controls.clone(),
        ));
    #[cfg(target_arch = "wasm32")]
    let left = left.child(toolbar_brand_view());
    left.child(toolbar_divider()).child(toolbar_center_strip(
        status,
        profiles,
        filter,
        controls,
        draft,
        update_state,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn toolbar(
    status: Signal<StatusMsg>,
    running: Signal<bool>,
    ca_ui: CaSignals,
    use_system_proxy: Signal<bool>,
    install: impl Fn() + 'static,
    remove: impl Fn() + 'static,
    toggle_proxy: impl Fn() + 'static,
    clear_unpinned: impl Fn() + 'static,
    export_har: impl Fn() + 'static,
    copy_env: impl Fn() + 'static,
    toggle: impl Fn() + 'static,
    import_controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    flow_total: Signal<usize>,
    filter: Signal<String>,
    pretty: Signal<bool>,
    shown_phase: Signal<Phase>,
    share_id: Signal<String>,
    profiles: ProfileSignals,
    compose: Compose,
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    update_state: Signal<UpdateState>,
) -> impl IntoElement {
    let _ = (install, remove, toggle_proxy, pretty, flow_total);
    let (draft, ic, more_open) = (empty_quick_draft(), &import_controls, signal(false));
    let bar = toolbar_lead_bar(status, profiles, filter, ic, draft, update_state)
        .child(saved_filter_menu(profiles, ic.clone(), draft))
        .child(rules_menu_popover(profiles, ic.clone(), draft))
        .child(toolbar_scripts_button(profiles, ic.clone()))
        .child(
            ui_popover(more_open, Placement::Bottom, Align::End)
                .trigger(more_trigger(
                    ca_ui.status,
                    use_system_proxy,
                    update_state,
                    more_open,
                ))
                .child(more_menu(
                    more_open,
                    export_har,
                    copy_env,
                    clear_unpinned,
                    import_controls,
                    rows,
                    filter,
                    shown_phase,
                    share_id,
                    profiles,
                    compose,
                    seq_builder,
                    selected,
                    update_state,
                )),
        )
        .child(toolbar_divider())
        .child(toolbar_start_button(running, toggle));
    toolbar_frame_shell(bar)
}

/// Session size for the toolbar Summary button. A filter shows
/// `matched / total`; an empty filter shows the total alone.
pub(crate) fn flow_count_text(filtered: usize, total: usize, filtering: bool) -> String {
    let total_str = present::format_thousands(total as u64);
    if filtering {
        format!(
            "{} / {total_str}",
            present::format_thousands(filtered as u64)
        )
    } else {
        total_str
    }
}

pub(crate) fn flow_count_now(
    rows: Signal<Vec<Arc<RowLine>>>,
    flow_total: Signal<usize>,
    filter: Signal<String>,
) -> String {
    flow_count_text(
        rows.with(Vec::len),
        flow_total.get(),
        !filter.get().is_empty(),
    )
}

fn layout_menu_row(
    icon: Glyph,
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_row_button(selected, on_press)
        .h(px(ControlSize::Sm.height()))
        .px_2()
        .py_0()
        .justify_start()
        .child(glyph_px(
            ControlSize::Sm.icon_size(),
            move || icon,
            move || color(ui_pick(selected(), accent_blue_text(), fg_muted())),
        ))
        .child(
            ui_sm_text(label)
                .text_color(move || ui_pick(selected(), accent_blue_text(), fg_primary())),
        )
}

fn custom_layout_section(
    ui: LayoutUiState,
    open: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    when(
        move || !ui.custom_layouts.with(Vec::is_empty),
        move || {
            let c = controls.clone();
            ui_col()
                .w_full()
                .gap_0p5()
                .child(ui_divider().bg(border_subtle()).my_0p5())
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(216.0))
                        .child(ui_col().w_full().gap_0p5().child(each(
                            move || ui.custom_layouts.get(),
                            |item| (item.id.clone(), item.label.clone()),
                            move |item, _| {
                                let (item_id, label) =
                                    item.with_untracked(|it| (it.id.clone(), it.label.clone()));
                                let c = c.clone();
                                layout_menu_row(
                                    Glyph::Columns,
                                    label.clone(),
                                    move || item.with(|it| ui.active_id.with(|cur| *cur == it.id)),
                                    move || {
                                        open.set(false);
                                        select_custom_layout(ui, &item_id, &c);
                                    },
                                )
                                .accessibility_label(Some(SharedString::from(label)))
                            },
                        ))),
                )
        },
    )
}

fn layout_switcher_menu(
    layout_mode: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
    layout_ui: Option<LayoutUiState>,
    profiles: Option<ProfileSignals>,
    open: Signal<bool>,
) -> View {
    const MODES: [(config::LayoutMode, Glyph, &str, &str); 2] = [
        (
            config::LayoutMode::Split,
            Glyph::LayoutSplit,
            "左右分栏",
            "Left / Right split",
        ),
        (
            config::LayoutMode::TopBottom,
            Glyph::LayoutTopBottom,
            "上下分栏",
            "Top / Bottom split",
        ),
    ];
    let mut menu = view().w(px(196.0)).p_1().gap_0p5().flex_col();
    for (mode, icon, zh, en) in MODES {
        let mode_c = controls.clone();
        let is_active = move || {
            layout_mode.get() == mode
                && layout_ui.is_none_or(|ui| ui.active_id.with(String::is_empty))
        };
        menu = menu.child(
            layout_menu_row(icon, tr(zh, en), is_active, move || {
                open.set(false);
                if let Some(ui) = layout_ui {
                    if !is_active() {
                        select_builtin_layout(ui, layout_mode, mode, &mode_c);
                    }
                } else if layout_mode.get() != mode {
                    layout_mode.set(mode);
                    ui_save_pref(&mode_c, PrefName::List, |cfg| cfg.layout_mode = mode);
                }
            })
            .accessibility_label(tr_opt(zh, en)),
        );
    }
    if let Some(ui) = layout_ui {
        menu = menu
            .child(custom_layout_section(ui, open, controls))
            .child(ui_divider().bg(border_subtle()).my_0p5())
            .child(
                layout_menu_row(
                    Glyph::RuleRewrite,
                    tr("自定义布局…", "Custom layouts…"),
                    || false,
                    move || {
                        open.set(false);
                        let cur = ui.active_id.get_untracked();
                        open_custom_layout_in_editor(
                            ui,
                            (!cur.is_empty()).then_some(cur).as_deref(),
                        );
                        if let Some(p) = profiles {
                            p.settings_tab.set(SettingsTab::General);
                            p.settings_open.set(true);
                        }
                    },
                )
                .accessibility_label(tr_opt("自定义布局…", "Custom layouts…")),
            );
    }
    menu
}

pub(crate) fn toolbar_layout_switcher(
    layout_mode: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (layout_ui, profiles, open) = (
        use_context::<LayoutUiState>(),
        use_context::<ProfileSignals>(),
        signal(false),
    );
    let current_icon = move || {
        if layout_ui.is_some_and(|ui| !ui.active_id.with(String::is_empty)) {
            return Glyph::Columns;
        }
        match layout_mode.get() {
            config::LayoutMode::Split => Glyph::LayoutSplit,
            config::LayoutMode::TopBottom => Glyph::LayoutTopBottom,
        }
    };
    let fg = move || color(ui_pick(open.get(), accent_blue_text(), fg_secondary()));
    let trigger = ui_toolbar_trigger(move || open.get())
        .h(move || scaled_chrome_px(CONTROL_H))
        .px_1p5()
        .label(tr("分栏布局", "Split layout"))
        .tooltip(label_tip_unless(
            open,
            "切换分栏布局",
            "Switch split layout",
        ))
        .child(glyph_px(ControlSize::Sm.icon_size(), current_icon, fg));

    ui_popover_with(open, Placement::Bottom, Align::End, move |next| {
        if next && let Some(ui) = layout_ui {
            ensure_custom_layouts_loaded(ui);
        }
    })
    .ml(move || {
        px(if toolbar_shows_sidebar_toggle(layout_mode, layout_ui) {
            0.0
        } else {
            toolbar_lead_gap()
        })
    })
    .trigger(trigger)
    .child(layout_switcher_menu(
        layout_mode,
        controls,
        layout_ui,
        profiles,
        open,
    ))
}

/// Workspace context powering the Session Summary toggle pill inside `flow_list_toolbar`.
#[derive(Clone, Copy)]
pub(crate) struct FlowListSummaryProps {
    pub(crate) rows: Signal<Vec<Arc<RowLine>>>,
    pub(crate) flow_total: Signal<usize>,
    pub(crate) filter: Signal<String>,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) shown_phase: Signal<Phase>,
    pub(crate) compose: Compose,
    pub(crate) seq_builder: SeqBuilder,
}

/// Session Summary toggle + `matched / total` counter mounted inside the Flow List toolbar.
pub(crate) fn flow_list_summary_button(props: FlowListSummaryProps) -> impl IntoElement {
    let is_active = move || {
        props.selected.get().is_none()
            && !props.compose.composing.get()
            && !props.seq_builder.open.get()
            && !props.seq_builder.redact_open.get()
            && !props.rows.with(Vec::is_empty)
    };
    view()
        .flex_shrink_0()
        .tooltip(ui_tooltip(tr("查看会话统计概览", "View session summary")))
        .child(
            ui_toggle_button(ControlSize::Xs, is_active)
                .on_press(move || {
                    reset_compose(props.compose);
                    props.seq_builder.resume_ids.set(Vec::new());
                    close_sequence_diagram(props.seq_builder);
                    props.selected.set(None);
                    props.shown_phase.set(Phase::Empty);
                })
                .child(
                    compact_control_text(tr("统计", "Summary"), TEXT_XS)
                        .text_color(move || ui_pick(is_active(), accent_blue_text(), fg_primary())),
                )
                .child(
                    ui_row()
                        .h(px(16.0))
                        .px_1()
                        .rounded(px(RADIUS_SM))
                        .justify_center()
                        .bg(move || ui_pick(is_active(), accent_blue_soft_hover(), bg_control()))
                        .child(
                            ui_mono_xs(move || {
                                SharedString::from(flow_count_now(
                                    props.rows,
                                    props.flow_total,
                                    props.filter,
                                ))
                            })
                            .tabular_nums()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || {
                                ui_pick(is_active(), accent_blue_text(), fg_secondary())
                            }),
                        ),
                ),
        )
}

pub(crate) fn more_trigger(
    ca_status: Signal<ca::CaStatus>,
    proxy_on: Signal<bool>,
    update_state: Signal<UpdateState>,
    open: Signal<bool>,
) -> impl IntoElement {
    let _ = (ca_status, proxy_on);
    let is_tinted = move || open.get();
    ui_toolbar_trigger(is_tinted)
        .h(move || scaled_chrome_px(CONTROL_H))
        .pl(px(8.5))
        .pr(px(7.0))
        .gap_1()
        .child(when(
            move || {
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = update_state.get().nudge.is_some();
                    false
                }
                #[cfg(not(target_arch = "wasm32"))]
                update_state.get().nudge.is_some()
            },
            move || ui_status_dot(accent_blue),
        ))
        .child(
            control_text(tr("更多", "More"))
                .text_color(move || ui_pick(is_tinted(), accent_blue_text(), fg_primary())),
        )
        .child(glyph_px(
            ControlSize::Xs.icon_size(),
            || Glyph::Chevron,
            move || color(ui_pick(is_tinted(), accent_blue_text(), fg_secondary())),
        ))
}
