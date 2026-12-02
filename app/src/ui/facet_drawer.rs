#[allow(unused_imports)]
use super::*;

pub(crate) fn pane_splitter(
    width: Signal<f32>,
    height: Signal<f32>,
    layout_mode: Signal<config::LayoutMode>,
    sidebar_width: Signal<f32>,
    sidebar_collapsed: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (row_controls, col_controls) = (controls.clone(), controls);
    when(
        move || layout_mode.get() == config::LayoutMode::TopBottom,
        move || row_splitter(height, row_controls.clone()),
    )
    .otherwise(move || {
        column_splitter(
            width,
            layout_mode,
            sidebar_width,
            sidebar_collapsed,
            col_controls.clone(),
        )
    })
}

pub(crate) fn splitter_indicator(
    axis: Axis,
    state: Signal<ResizeHandleState>,
    active_thickness: f32,
) -> impl IntoElement {
    let thickness = move || {
        px(ui_pick(
            state.get() != ResizeHandleState::Idle,
            active_thickness,
            1.0,
        ))
    };
    let base = view().bg(move || {
        ui_pick(
            state.get() != ResizeHandleState::Idle,
            accent_blue(),
            border_strong(),
        )
    });
    match axis {
        Axis::Vertical => base.w_full().h(thickness),
        Axis::Horizontal => base.w(thickness).h_full(),
    }
}

pub(super) fn axis_splitter(
    axis: Axis,
    a11y: impl Fn() -> Option<SharedString> + Copy + 'static,
    active_thickness: f32,
    value: Signal<f32>,
    clamp: impl Fn(f32) -> f32 + Copy + 'static,
    on_commit: impl Fn(f32) + 'static,
) -> nsh_base::ResizeHandleElement {
    let origin = signal(0.0_f32);
    let state = signal(ResizeHandleState::Idle);
    resize_handle()
        .axis(axis)
        .accessibility_label(a11y)
        .on_state_change(move |next: &ResizeHandleState| state.set(*next))
        .on_drag_start(move || origin.set(clamp(value.get_untracked())))
        .on_drag_move(move |offset: &Points| value.set(clamp(origin.get() + offset.0)))
        .on_drag_end(move |offset: &Points| {
            let next = clamp(origin.get() + offset.0);
            value.set(next);
            on_commit(next);
        })
        .child(splitter_indicator(axis, state, active_thickness))
}

pub(crate) fn row_splitter(height: Signal<f32>, controls: Arc<Controls>) -> impl IntoElement {
    view()
        .relative()
        .z_index(10)
        .w_full()
        .h(px(1.0))
        .flex_shrink_0()
        .child(axis_splitter(
            Axis::Vertical,
            tr_opt("调整列表与详情高度", "Resize list and detail height"),
            3.0,
            height,
            |target| clamp_list_height_for_window(target, window().height.0),
            move |next| store_list_height(next, &controls),
        ))
}

pub(crate) fn column_splitter(
    width: Signal<f32>,
    layout_mode: Signal<config::LayoutMode>,
    sidebar_width: Signal<f32>,
    sidebar_collapsed: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    view()
        .relative()
        .z_index(10)
        .w(px(1.0))
        .self_stretch()
        .flex_shrink_0()
        .child(axis_splitter(
            Axis::Horizontal,
            tr_opt("调整列表与详情宽度", "Resize list and detail width"),
            3.0,
            width,
            move |target| {
                let mode = layout_mode.get();
                let collapsed =
                    sidebar_effectively_collapsed(sidebar_collapsed.get(), window().width.0);
                let side = effective_sidebar_px(mode, sidebar_width.get(), collapsed);
                clamp_list_px_for_layout(target, window().width.0, mode, side)
            },
            move |next| store_list_width(next, &controls),
        ))
}

pub(crate) fn store_list_width(width: f32, controls: &Controls) {
    let stored = clamp_list_px(width).round() as u32;
    ui_save_pref(controls, PrefName::List, |config| {
        config.list_width = stored
    });
}

pub(crate) fn store_list_height(height: f32, controls: &Controls) {
    let stored = clamp_list_height(height).round() as u32;
    ui_save_pref(controls, PrefName::List, |config| {
        config.list_height = stored
    });
}

pub(crate) fn merge_secondary_filter(main: &str, secondary: &str) -> String {
    let norm_main = crate::session::normalize_filter_pipes(main);
    let norm_sec = crate::session::normalize_filter_pipes(secondary);
    let mut out: Vec<String> = norm_main
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    for tok in norm_sec.split_whitespace().filter(|t| !t.is_empty()) {
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(tok))
        {
            out.push(tok.to_string());
        }
    }
    out.join(" ")
}

pub(super) fn facet_row_colors(
    active: bool,
    muted: bool,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if active {
        (
            accent_blue_soft(),
            accent_blue_soft_hover(),
            accent_blue(),
            accent_blue_text(),
        )
    } else if muted {
        (
            status_err_bg(),
            status_err_bg_hover(),
            status_err_fg(),
            status_err_fg(),
        )
    } else {
        (
            AdaptiveColor::TRANSPARENT,
            bg_control_hover(),
            fg_muted(),
            fg_primary(),
        )
    }
}

pub(super) fn style_facet_row_interactive<E: Styled + ComponentBuilder>(el: E) -> E {
    el.active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
}

pub(super) fn filter_facet_entries(
    entries: &[session::FacetEntry],
    q: &str,
) -> Vec<session::FacetEntry> {
    let q = q.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|e| {
            q.is_empty()
                || e.label.to_ascii_lowercase().contains(&q)
                || e.token.to_ascii_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

pub(super) fn facet_search_box(query: Signal<String>, compact: bool) -> impl IntoElement {
    let (h, radius, pr_idle, pr_busy, btn_sz, right, a11y_pair) = ui_pick(
        compact,
        (
            24.0,
            RADIUS_SM,
            6.0,
            20.0,
            18.0,
            2.0,
            ("清空搜索", "Clear search"),
        ),
        (
            CONTROL_H,
            RADIUS_MD,
            8.0,
            24.0,
            ControlSize::Xs.height(),
            3.0,
            ("清空过滤", "Clear filter"),
        ),
    );
    view()
        .flex_1()
        .min_w(px(0.0))
        .relative()
        .child(
            ui_text_input(
                query,
                tr("过滤域名或应用", "Filter domains or apps"),
                tr("过滤域名或应用…", "Filter domains / apps…"),
                move |text: &str| query.set(text.to_string()),
            )
            .h(px(h))
            .pl_2()
            .pr(move || px(ui_pick(query.get().is_empty(), pr_idle, pr_busy)))
            .rounded(px(radius)),
        )
        .child(when(
            move || !query.get().is_empty(),
            move || {
                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .absolute()
                    .right(px(right))
                    .top(px(3.0))
                    .w(px(btn_sz))
                    .h(px(btn_sz))
                    .accessibility_label(tr_opt(a11y_pair.0, a11y_pair.1))
                    .on_press(move || query.set(String::new()))
                    .child(
                        text("×")
                            .text_size(px(ui_pick(compact, TEXT_SM, TEXT_MD)))
                            .text_color(fg_muted()),
                    )
            },
        ))
}

type QuickChipSpec = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
);

const QUICK_FILTER_SPECS: [QuickChipSpec; 4] = [
    (
        "慢请求",
        "Slow",
        "slow:",
        SLOW_ALIASES,
        "过滤耗时 ≥ 1s 或进行中的慢请求（slow:）",
        "Filter slow requests >= 1s (slow:)",
    ),
    (
        "出错",
        "Error",
        "status:4xx|5xx|err",
        ERR_ALIASES,
        "过滤 4xx / 5xx / 连接失败请求（status:4xx|5xx|err）",
        "Filter 4xx / 5xx / failed requests (status:4xx|5xx|err)",
    ),
    (
        "JSON",
        "JSON",
        "type:json",
        JSON_ALIASES,
        "过滤 JSON 请求/响应（type:json）",
        "Filter JSON traffic (type:json)",
    ),
    (
        "星标",
        "Star",
        "pin:",
        PIN_ALIASES,
        "只看已星标请求（pin:）",
        "Show starred requests only (pin:)",
    ),
];

pub(super) fn quick_filter_toggle_group(filter: Signal<String>, wrap: bool) -> impl IntoElement {
    let base = if wrap {
        toggle_group()
            .axis(Some(Axis::Horizontal))
            .w_full()
            .flex_row()
            .flex_wrap()
            .gap(px(3.0))
    } else {
        toggle_group()
            .axis(Some(Axis::Horizontal))
            .flex_row()
            .items_center()
            .gap_1()
    };
    base.children(QUICK_FILTER_SPECS.into_iter().map(
        move |(zh, en, token, aliases, tip_zh, tip_en)| {
            drawer_quick_chip(filter, zh, en, token, aliases, tip_zh, tip_en)
        },
    ))
}

pub(super) fn pick_tr(
    cond: bool,
    a: (&'static str, &'static str),
    b: (&'static str, &'static str),
    langs: Signal<Option<Lang>>,
) -> SharedString {
    let (zh, en) = ui_pick(cond, a, b);
    t(ui_lang(langs), zh, en).into()
}

pub(super) fn tip_box(tip: impl IntoReactive<SharedString>, child: impl IntoElement) -> View {
    view().flex_shrink_0().tooltip(ui_tooltip(tip)).child(child)
}

pub(super) fn facet_count_text(count: impl Fn() -> usize + 'static) -> Text {
    ui_mono_xs(move || -> SharedString { present::format_thousands(count() as u64).into() })
        .tabular_nums()
        .text_color(fg_muted())
}

fn list_clear_button(controls: Arc<Controls>, on_clear: Rc<dyn Fn()>) -> impl IntoElement {
    let langs = ui_langs();
    let (guard_controls, disabled_controls) = (controls.clone(), controls.clone());
    let is_ro = move || is_active_tab_read_only(&guard_controls);
    tip_box(
        move || {
            pick_tr(
                is_ro(),
                (
                    "当前为只读导入标签，无法清空（请切回实时会话）",
                    "Read-only imported tab cannot be cleared (switch to Live)",
                ),
                ("清空会话（Cmd/Ctrl+K）", "Clear session (Cmd/Ctrl+K)"),
                langs,
            )
        },
        ui_icon_button(ButtonVariant::Ghost, ControlSize::Sm)
            .w(px(CONTROL_H))
            .h(px(CONTROL_H))
            .hover(move |style| {
                let guard = controls.clone();
                style.bg(move || {
                    ui_pick(
                        is_active_tab_read_only(&guard),
                        AdaptiveColor::TRANSPARENT,
                        bg_control_hover(),
                    )
                })
            })
            .disabled(move || is_active_tab_read_only(&disabled_controls))
            .disabled_style(|s| s.opacity(0.4))
            .accessibility_label(tr_opt("清空会话", "Clear session"))
            .on_press(move || on_clear())
            .child(glyph_px(
                ControlSize::Sm.icon_size(),
                || Glyph::Trash,
                || color(fg_secondary()),
            )),
    )
}

fn list_non_http_toggle(
    show_non_http: Signal<bool>,
    hidden_non_http: Signal<usize>,
    selected: Signal<Option<u64>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    let label_text = move || -> String {
        let lang = ui_lang(langs);
        let hidden = hidden_non_http.get();
        if show_non_http.get() {
            t(
                lang,
                "隐藏非 HTTP（TCP/TLS）连接",
                "Hide non-HTTP (TCP/TLS) connections",
            )
            .to_string()
        } else if hidden > 0 {
            match lang {
                Lang::Zh => format!("显示 {hidden} 条已捕获的非 HTTP（TCP/TLS）连接"),
                Lang::En => format!("Show {hidden} captured non-HTTP (TCP/TLS) connections"),
            }
        } else {
            t(
                lang,
                "显示非 HTTP（TCP/TLS）连接（默认隐藏）",
                "Show non-HTTP (TCP/TLS) connections (hidden by default)",
            )
            .to_string()
        }
    };
    tip_box(
        move || SharedString::from(label_text()),
        ui_toggle_button(ControlSize::Sm, move || show_non_http.get())
            .h(px(CONTROL_H))
            .px_2()
            .gap_1()
            .border_color(move || {
                if show_non_http.get() {
                    accent_blue_border()
                } else if hidden_non_http.get() > 0 {
                    border_control()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .accessibility_label(move || Some(SharedString::from(label_text())))
            .on_press(move || {
                let next = !show_non_http.get_untracked();
                set_show_non_http(show_non_http, selected, &controls, next);
            })
            .child(
                compact_control_text(tr("非 HTTP", "Non-HTTP"), TEXT_XS).text_color(move || {
                    ui_pick(show_non_http.get(), accent_blue_text(), fg_secondary())
                }),
            )
            .child(when(
                move || !show_non_http.get() && hidden_non_http.get() > 0,
                move || {
                    ui_badge(
                        move || SharedString::from(hidden_non_http.get().to_string()),
                        BadgeTone::Accent,
                    )
                    .px_1()
                },
            )),
    )
}

fn list_filter_box(
    list_filter: Signal<String>,
    filter_focus: ElementRef,
    has_active_main: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let tip = move || {
        pick_tr(
            has_active_main(),
            ("清空二次过滤", "Clear secondary filter"),
            ("清空过滤", "Clear filter"),
            langs,
        )
    };
    ui_row()
        .flex_1()
        .min_w(px(0.0))
        .relative()
        .child(filter_assist_input(
            list_filter,
            move || {
                pick_tr(
                    has_active_main(),
                    (
                        "在主过滤结果中二次过滤（主机、路径、状态、body:…）",
                        "Filter within primary results (host, path, status, body:…)",
                    ),
                    (
                        "过滤请求（主机、路径、状态、body:…）",
                        "Filter requests (host, path, status, body:…)",
                    ),
                    langs,
                )
                .to_string()
            },
            30.0,
            28.0,
            filter_focus,
        ))
        .child(when(
            move || !list_filter.get().is_empty(),
            move || {
                tip_box(
                    tip,
                    ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .accessibility_label(move || Some(tip()))
                        .on_press(move || list_filter.set(String::new()))
                        .child(
                            control_text("×")
                                .text_size(px(TEXT_MD))
                                .text_color(fg_secondary()),
                        ),
                )
                .absolute()
                .right(px(4.0))
                .top(px(4.0))
            },
        ))
}

fn list_merge_filter_button(
    main_filter: Signal<String>,
    filter_enabled: Signal<bool>,
    list_filter: Signal<String>,
    merge_controls: Arc<Controls>,
    has_active_main: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let label = move || {
        pick_tr(
            has_active_main(),
            ("并入主过滤", "Merge"),
            ("设为主过滤", "Pin filter"),
            langs,
        )
    };
    when(
        move || !list_filter.get().trim().is_empty(),
        move || {
            let merge_controls = merge_controls.clone();
            tip_box(
                move || {
                    pick_tr(
                        has_active_main(),
                        (
                            "将当前二次过滤并入顶栏主过滤（可保存进预设）",
                            "Merge secondary filter into primary filter",
                        ),
                        (
                            "将当前过滤条件固定到顶栏主过滤（可保存进预设）",
                            "Pin current filter to toolbar primary filter",
                        ),
                        langs,
                    )
                },
                ui_button(ButtonVariant::Outline, ControlSize::Sm)
                    .h(px(CONTROL_H))
                    .px_2()
                    .border_color(accent_blue_border())
                    .bg(accent_blue_soft())
                    .hover(|style| style.bg(accent_blue_soft_hover()))
                    .accessibility_label(move || Some(label()))
                    .on_press(move || {
                        let merged = merge_secondary_filter(&main_filter.get(), &list_filter.get());
                        main_filter.set(merged.clone());
                        filter_enabled.set(true);
                        list_filter.set(String::new());
                        ui_save_pref(&merge_controls, PrefName::Filter, |cfg| cfg.filter = merged);
                    })
                    .child(compact_control_text(label, TEXT_SM).text_color(accent_blue_text())),
            )
        },
    )
}

fn flow_list_root(slot_managed: bool, profiles: ProfileSignals) -> View {
    if slot_managed {
        return view()
            .flex_1()
            .w_full()
            .h_full()
            .min_w(px(0.0))
            .min_h(px(0.0));
    }
    let is_top_bottom = move || profiles.layout_mode.get() == config::LayoutMode::TopBottom;
    view()
        .w(move || -> DefiniteLength {
            if is_top_bottom() {
                relative(1.0)
            } else {
                let mode = profiles.layout_mode.get();
                let collapsed = sidebar_effectively_collapsed(
                    profiles.sidebar_collapsed.get(),
                    window().width.0,
                );
                let side = effective_sidebar_px(mode, profiles.sidebar_width.get(), collapsed);
                px(clamp_list_px_for_layout(
                    profiles.list_width.get(),
                    window().width.0,
                    mode,
                    side,
                ))
                .into()
            }
        })
        .h(move || -> DefiniteLength {
            if is_top_bottom() {
                px(clamp_list_height_for_window(
                    profiles.list_height.get(),
                    window().height.0,
                ))
                .into()
            } else {
                relative(1.0)
            }
        })
        .flex_shrink_0()
}

fn drawer_popup_width(profiles: ProfileSignals) -> f32 {
    let max_w = (window().width.0 - 24.0).max(240.0);
    let mode = profiles.layout_mode.get();
    if mode == config::LayoutMode::TopBottom {
        return max_w.min(420.0);
    }
    let collapsed =
        sidebar_effectively_collapsed(profiles.sidebar_collapsed.get(), window().width.0);
    let side = effective_sidebar_px(mode, profiles.sidebar_width.get(), collapsed);
    let eff_w = clamp_list_px_for_layout(profiles.list_width.get(), window().width.0, mode, side);
    (eff_w.max(280.0) - 12.0).clamp(260.0, max_w.min(420.0))
}

fn flow_list_toolbar(
    profiles: ProfileSignals,
    empty_state: EmptyFilterState,
    selected: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    filter_focus: ElementRef,
    on_clear: Rc<dyn Fn()>,
) -> impl IntoElement {
    let (main_filter, list_filter, filter_enabled) = (
        empty_state.main_filter,
        empty_state.list_filter,
        profiles.filter_enabled,
    );
    let has_active_main = move || filter_enabled.get() && !main_filter.get().trim().is_empty();
    let non_http_controls = controls.clone();
    ui_row()
        .w_full()
        .h(px(46.0))
        .flex_shrink_0()
        .gap_1p5()
        .pl(px(LIST_INSET))
        .pr(px(LIST_PAD_END))
        .bg(bg_chrome())
        .border_b_1()
        .border_b_color(border_strong())
        .child(list_filter_box(list_filter, filter_focus, has_active_main))
        .child(list_merge_filter_button(
            main_filter,
            filter_enabled,
            list_filter,
            controls.clone(),
            has_active_main,
        ))
        .child(when(
            move || profiles.show_non_http.get() || profiles.hidden_non_http.get() > 0,
            move || {
                list_non_http_toggle(
                    profiles.show_non_http,
                    profiles.hidden_non_http,
                    selected,
                    non_http_controls.clone(),
                )
            },
        ))
        .child(column_menu(columns, controls.clone(), profiles, selected))
        .child(list_clear_button(controls, on_clear))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flow_list(
    rows: Signal<Vec<Arc<RowLine>>>,
    facets: Signal<session::SessionFacets>,
    facets_open: Signal<bool>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    empty_state: EmptyFilterState,
    profiles: ProfileSignals,
    columns: Signal<ListColumns>,
    sort: Signal<Option<ListSort>>,
    controls: Arc<Controls>,
    shown: Shown,
    baseline: Signal<Option<u64>>,
    filter_focus: ElementRef,
    on_clear: Rc<dyn Fn()>,
) -> impl IntoElement {
    let list_filter = empty_state.list_filter;
    let (picked, menu_open, menu_at, facet_tab) = (
        signal(None::<u64>),
        signal(false),
        signal(Point::<Points>::default()),
        signal(0_u8),
    );
    bind_popover_dismiss(facets_open);
    let slot_managed = use_context::<FlowListSlotSizing>().is_some();
    let is_drawer_layout = move || {
        profiles.layout_mode.get() == config::LayoutMode::TopBottom
            || sidebar_effectively_collapsed(profiles.sidebar_collapsed.get(), window().width.0)
    };
    flow_list_root(slot_managed, profiles)
        .overflow_hidden()
        .bg(bg_list())
        .child(session_tab_bar())
        .child(flow_list_toolbar(
            profiles,
            empty_state.clone(),
            selected,
            columns,
            controls.clone(),
            filter_focus,
            on_clear,
        ))
        .child(filter_syntax_error_strip(list_filter))
        .child(when(is_drawer_layout, move || {
            facet_quick_bar(facets, facets_open, facet_tab, list_filter)
        }))
        .child(tls_failure_banner_from_context())
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .relative()
                .child(list_menu(
                    rows,
                    selected,
                    paused,
                    compose,
                    columns,
                    sort,
                    controls,
                    empty_state,
                    shown,
                    baseline,
                    profiles,
                    picked,
                    menu_open,
                    menu_at,
                ))
                .child(facet_drawer_overlay(
                    facets,
                    facets_open,
                    facet_tab,
                    list_filter,
                    move || is_drawer_layout() && facets_open.get(),
                    move || drawer_popup_width(profiles),
                )),
        )
}

/// Left-edge Sheet hosting the narrow/top-bottom domain and app filter drawer.
pub(crate) fn facet_drawer_overlay(
    facets: Signal<session::SessionFacets>,
    facets_open: Signal<bool>,
    facet_tab: Signal<u8>,
    filter: Signal<String>,
    open: impl Fn() -> bool + Copy + 'static,
    popup_width: impl Fn() -> f32 + Copy + 'static,
) -> impl IntoElement {
    bind_escape_while(open, nsh_core::keymap::When::Always, move || {
        facets_open.set(false);
    });
    sheet()
        .open(move || Some(open()))
        .side(Placement::Left)
        .close_on_escape(true)
        .close_on_backdrop_press(true)
        .on_open_change(move |event: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = event {
                facets_open.set(*next);
            }
        })
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.bg(bg_card())
                .border_r_1()
                .border_r_color(border_strong())
                .shadow_lg()
                .overflow_hidden()
        })
        .accessibility_label(tr_opt("域名与应用过滤", "Domains & Apps Filter"))
        .child(
            ui_col()
                .w(move || px(popup_width()))
                .max_w(move || px((window().width.0 - 24.0).max(240.0)))
                .h_full()
                .overflow_hidden()
                .child(facet_drawer(facets, facets_open, facet_tab, filter)),
        )
}

pub(crate) fn facet_tab_has_filter(filter: &str, tab: u8) -> bool {
    if tab == 0 {
        !extract_host_or(filter).is_empty() || !extract_exclude_or(filter).is_empty()
    } else {
        !extract_app_or(filter).is_empty()
    }
}

fn style_facet_pill<E: Styled + ComponentBuilder>(
    el: E,
    on: impl Fn() -> bool + Copy + 'static,
    rest_border: AdaptiveColor,
    rest_bg: AdaptiveColor,
) -> E {
    style_facet_row_interactive(
        el.h(px(ControlSize::Xs.height()))
            .px_2()
            .flex_shrink_0()
            .rounded(px(RADIUS_SM))
            .flex_row()
            .items_center()
            .gap_1()
            .border_1()
            .border_color(move || ui_pick(on(), accent_blue_border(), rest_border))
            .bg(move || ui_pick(on(), accent_blue_soft(), rest_bg))
            .hover(move |s| {
                s.bg(move || ui_pick(on(), accent_blue_soft_hover(), bg_control_hover()))
            }),
    )
}

type FacetTabSpec = (
    u8,
    &'static str,
    &'static str,
    fn(&session::SessionFacets) -> usize,
);

fn facet_quick_tab_btn(
    facets: Signal<session::SessionFacets>,
    facets_open: Signal<bool>,
    facet_tab: Signal<u8>,
    filter: Signal<String>,
    spec: FacetTabSpec,
) -> impl IntoElement {
    let (idx, zh, en, count_fn) = spec;
    let langs = ui_langs();
    let open_tab = move || facets_open.get() && facet_tab.get() == idx;
    let highlighted = move || open_tab() || filter.with(|f| facet_tab_has_filter(f, idx));
    style_facet_pill(button(), highlighted, border_control(), bg_control())
        .on_press(move |_: &()| {
            if facets_open.get() && facet_tab.get() == idx {
                facets_open.set(false);
            } else {
                facet_tab.set(idx);
                facets_open.set(true);
            }
        })
        .child(
            compact_control_text(
                move || -> SharedString {
                    let count = present::format_thousands(facets.with(count_fn) as u64);
                    format!("{} ({count})", t(ui_lang(langs), zh, en)).into()
                },
                TEXT_XS,
            )
            .tabular_nums()
            .text_color(move || ui_pick(highlighted(), accent_blue_text(), fg_secondary())),
        )
        .child(glyph_px(
            10.0,
            move || ui_pick(open_tab(), Glyph::ChevronUp, Glyph::Chevron),
            move || color(ui_pick(highlighted(), accent_blue_text(), fg_muted())),
        ))
}

pub(crate) fn facet_quick_bar(
    facets: Signal<session::SessionFacets>,
    facets_open: Signal<bool>,
    facet_tab: Signal<u8>,
    filter: Signal<String>,
) -> impl IntoElement {
    let tab_specs: [FacetTabSpec; 2] = [
        (0, "域名", "Domains", |f| f.domains.len()),
        (1, "应用", "Apps", |f| f.apps.len()),
    ];
    ui_row()
        .w_full()
        .h(px(30.0))
        .flex_shrink_0()
        .bg(bg_chrome())
        .border_b_1()
        .border_b_color(border_strong())
        .pl(px(LIST_INSET))
        .pr(px(LIST_PAD_END))
        .gap_1()
        .overflow_hidden()
        .child(
            ui_row()
                .flex_shrink_0()
                .gap_1()
                .children(tab_specs.into_iter().map(move |spec| {
                    facet_quick_tab_btn(facets, facets_open, facet_tab, filter, spec)
                })),
        )
        .child(view().w(px(1.0)).h(px(14.0)).mx_0p5().bg(border_subtle()))
        .child(
            view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                scroll()
                    .horizontal()
                    .w_full()
                    .child(quick_filter_toggle_group(filter, false)),
            ),
        )
}

fn facet_sheet_tab(
    facet_tab: Signal<u8>,
    idx: u8,
    zh: &'static str,
    en: &'static str,
    count: impl Fn() -> usize + Copy + 'static,
) -> impl IntoElement {
    let selected = move || facet_tab.get() == idx;
    style_facet_pill(
        tab()
            .selected(selected)
            .on_press(move |_: &()| facet_tab.set(idx)),
        selected,
        AdaptiveColor::TRANSPARENT,
        AdaptiveColor::TRANSPARENT,
    )
    .child(
        compact_control_text(tr(zh, en), TEXT_XS)
            .text_color(move || ui_pick(selected(), accent_blue_text(), fg_secondary())),
    )
    .child(
        facet_count_text(count)
            .text_color(move || ui_pick(selected(), accent_blue_text(), fg_muted())),
    )
}

fn facet_drawer_empty_hint(
    facets: Signal<session::SessionFacets>,
    facet_tab: Signal<u8>,
    drawer_query: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    let has_query = !drawer_query.get().trim().is_empty();
    let any_total = facets.with(|f| {
        ui_pick(
            facet_tab.get() == 0,
            !f.domains.is_empty(),
            !f.apps.is_empty(),
        )
    });
    view().pr(px(LIST_PAD_END)).py_2().child(
        text(move || {
            pick_tr(
                has_query && any_total,
                ("无匹配的域名或应用", "No matching domains or apps"),
                ("暂无捕获到的域名或应用", "No captured domains or apps yet"),
                langs,
            )
        })
        .text_size(px(TEXT_SM))
        .text_color(fg_muted()),
    )
}

fn facet_drawer_body(
    facets: Signal<session::SessionFacets>,
    facet_tab: Signal<u8>,
    filter: Signal<String>,
    drawer_query: Signal<String>,
    collapsed_roots: Signal<std::collections::HashSet<String>>,
) -> impl IntoElement {
    let items_list = move || {
        let q = drawer_query.get();
        facets
            .with(|f| filter_facet_entries(ui_pick(facet_tab.get() == 0, &f.domains, &f.apps), &q))
    };
    let grouped_domains =
        move || facets.with(|f| group_domains_by_root(&f.domains, &drawer_query.get()));
    when(
        move || items_list().is_empty(),
        move || facet_drawer_empty_hint(facets, facet_tab, drawer_query),
    )
    .otherwise(move || {
        view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .child(
                scroll().w_full().h_full().child(
                    view()
                        .w_full()
                        .pr(px(LIST_PAD_END))
                        .gap_0p5()
                        .child(when(
                            move || facet_tab.get() == 0,
                            move || {
                                view().w_full().gap_0p5().child(each(
                                    grouped_domains,
                                    |group| group.root.clone(),
                                    move |group, _| {
                                        sidebar_domain_group_view(
                                            group,
                                            filter,
                                            drawer_query,
                                            collapsed_roots,
                                        )
                                    },
                                ))
                            },
                        ))
                        .child(when(
                            move || facet_tab.get() != 0,
                            move || {
                                view().w_full().gap_0p5().child(each(
                                    items_list,
                                    |entry| entry.token.clone(),
                                    move |entry, _| sidebar_app_row(entry, filter),
                                ))
                            },
                        )),
                ),
            )
    })
}

fn facet_drawer_top_pad() -> Points {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let edges = nsh_core::element::desktop::title_bar();
        px(ui_pick(edges.left.0 > 0.0, edges.top.0.max(36.0), 8.0))
    }
    #[cfg(target_arch = "wasm32")]
    {
        px(8.0)
    }
}

pub(crate) fn facet_drawer(
    facets: Signal<session::SessionFacets>,
    facets_open: Signal<bool>,
    facet_tab: Signal<u8>,
    filter: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    let (drawer_query, collapsed_roots) = (
        signal(String::new()),
        signal(std::collections::HashSet::<String>::new()),
    );
    ui_col()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .pl(px(LIST_INSET))
        .pt(facet_drawer_top_pad)
        .pb_2()
        .gap_1p5()
        .child(
            ui_row_between()
                .pr(px(LIST_PAD_END))
                .flex_shrink_0()
                .child(
                    tabs()
                        .orientation(Axis::Horizontal)
                        .accessibility_label(tr_opt("过滤维度", "Filter facets"))
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(facet_sheet_tab(
                            facet_tab,
                            0,
                            "域名",
                            "Domains",
                            move || facets.with(|f| f.domains.len()),
                        ))
                        .child(facet_sheet_tab(facet_tab, 1, "应用", "Apps", move || {
                            facets.with(|f| f.apps.len())
                        })),
                )
                .child(
                    ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .accessibility_label(tr_opt("关闭", "Close"))
                        .on_press(move |_: &()| facets_open.set(false))
                        .child(glyph_px(10.0, || Glyph::Close, || color(fg_muted()))),
                ),
        )
        .child(
            view()
                .pr(px(LIST_PAD_END))
                .flex_shrink_0()
                .gap_1()
                .child(facet_search_box(drawer_query, true))
                .child(ui_muted_xs(move || {
                    pick_tr(
                        facet_tab.get() == 0,
                        ("点击只看 · × 屏蔽", "Click to filter · × to mute"),
                        ("点击按进程/来源过滤", "Click to filter by app/client"),
                        langs,
                    )
                })),
        )
        .child(facet_drawer_body(
            facets,
            facet_tab,
            filter,
            drawer_query,
            collapsed_roots,
        ))
}

pub(crate) const JSON_ALIASES: &[&str] = &["type:json", "ct:json"];
#[cfg(test)]
pub(crate) const FAIL_ALIASES: &[&str] = &["失败", "fail", "err", "error"];
pub(crate) const ERR_ALIASES: &[&str] = &[
    "status:4xx|5xx|err",
    "status:4xx,5xx,err",
    "4xx|5xx|err",
    "4xx,5xx,err",
];
pub(crate) const PIN_ALIASES: &[&str] = &["pin:"];
pub(crate) const SLOW_ALIASES: &[&str] = &["slow:"];

pub(crate) fn remember_filter(controls: &Controls, current: &str) {
    let current = current.trim().to_string();
    if saved_config().filter == current {
        return;
    }
    save_config_or_notify(controls, PrefName::Filter, |config| {
        config.filter = current.clone()
    });
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct WindowPlacementSnapshot {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) x: Option<i32>,
    pub(crate) y: Option<i32>,
    pub(crate) display_id: Option<String>,
    pub(crate) mode: String,
}

pub(crate) fn remember_window_placement(controls: &Controls, snap: &WindowPlacementSnapshot) {
    let width = config::clamp_window_width(snap.width);
    let height = config::clamp_window_height(snap.height);
    let mode = config::normalize_window_mode(&snap.mode);
    let display_id = snap
        .display_id
        .as_deref()
        .and_then(config::parse_window_display_id)
        .map(config::format_window_display_id);
    let (x, y) = match (snap.x, snap.y) {
        (Some(x), Some(y)) => (Some(x), Some(y)),
        _ => (None, None),
    };
    let current = saved_config();
    if current.window_width == width
        && current.window_height == height
        && current.window_x == x
        && current.window_y == y
        && current.window_display_id == display_id
        && current.window_mode == mode
    {
        return;
    }
    save_config_or_notify(controls, PrefName::Window, |config| {
        config.window_width = width;
        config.window_height = height;
        config.window_x = x;
        config.window_y = y;
        config.window_display_id = display_id.clone();
        config.window_mode = mode.clone();
    });
}
