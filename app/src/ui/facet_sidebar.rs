#[allow(unused_imports)]
use super::*;

#[derive(Clone, PartialEq)]
pub(crate) struct DomainGroup {
    pub(crate) root: String,
    pub(crate) total_count: usize,
    pub(crate) total_errors: usize,
    pub(crate) entries: Vec<session::FacetEntry>,
}

/// Extracts a coarse registrable/root domain for grouping subdomains in the sidebar.
pub(crate) fn root_domain(host: &str) -> String {
    let bare = host.split(':').next().unwrap_or(host).trim();
    if bare.is_empty() || bare.parse::<std::net::IpAddr>().is_ok() {
        return bare.to_string();
    }
    let parts: Vec<&str> = bare.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return bare.to_string();
    }
    let last = parts[parts.len() - 1];
    let second_last = parts[parts.len() - 2];
    let is_cc_second_level = last.len() == 2
        && matches!(
            second_last.to_ascii_lowercase().as_str(),
            "com" | "net" | "org" | "gov" | "edu" | "co" | "ac"
        );
    let keep = if is_cc_second_level && parts.len() >= 3 {
        3
    } else {
        2
    };
    parts[parts.len() - keep..].join(".")
}

/// Groups domain facet entries by `root_domain` while preserving descending count order.
pub(crate) fn group_domains_by_root(
    entries: &[session::FacetEntry],
    query: &str,
) -> Vec<DomainGroup> {
    let q = query.trim().to_ascii_lowercase();
    let mut order: Vec<String> = Vec::new();
    let mut map: std::collections::HashMap<String, Vec<session::FacetEntry>> =
        std::collections::HashMap::new();
    for entry in entries {
        if !q.is_empty()
            && !entry.label.to_ascii_lowercase().contains(&q)
            && !entry.token.to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        let root = root_domain(&entry.token);
        if !map.contains_key(&root) {
            order.push(root.clone());
        }
        map.entry(root).or_default().push(entry.clone());
    }
    let mut groups: Vec<DomainGroup> = order
        .into_iter()
        .filter_map(|root| {
            let items = map.remove(&root)?;
            let total_count = items.iter().map(|e| e.count).sum();
            let total_errors = items.iter().map(|e| e.error_count).sum();
            Some(DomainGroup {
                root,
                total_count,
                total_errors,
                entries: items,
            })
        })
        .collect();
    groups.sort_by(|a, b| {
        b.total_count
            .cmp(&a.total_count)
            .then_with(|| a.root.cmp(&b.root))
    });
    groups
}

fn sidebar_collapsible_group<V: IntoElement + 'static>(
    title: (&'static str, &'static str),
    open: Signal<bool>,
    count: impl Fn() -> usize + 'static,
    empty: impl Fn() -> bool + 'static,
    empty_label: impl Fn() -> SharedString + 'static,
    render_list: impl Fn() -> V + 'static,
) -> impl IntoElement {
    collapsible()
        .w_full()
        .open(move || open.get())
        .reveal(true)
        .content(view().w_full().pt_1().child(
            when(empty, move || ui_muted_xs(empty_label()).px_2p5().py_1()).otherwise(render_list),
        ))
        .child(sidebar_section_header(title.0, title.1, count, open))
}

fn sidebar_tree_scroll(
    facets: Signal<session::SessionFacets>,
    filter: Signal<String>,
    side_query: Signal<String>,
    apps_open: Signal<bool>,
    domains_open: Signal<bool>,
    collapsed_roots: Signal<std::collections::HashSet<String>>,
) -> impl IntoElement {
    let langs = ui_langs();
    let parsed_filter = computed(move || filter.with(|f| ParsedFacetFilter::parse(f)));
    let filtered_apps =
        computed(move || facets.with(|f| filter_facet_entries(&f.apps, &side_query.get())));
    let grouped_domains =
        computed(move || facets.with(|f| group_domains_by_root(&f.domains, &side_query.get())));
    scroll().flex_1().w_full().min_h(px(0.0)).child(
        view()
            .w_full()
            .p_1p5()
            .gap_1()
            .child(sidebar_collapsible_group(
                ("应用 / 来源", "Apps"),
                apps_open,
                move || filtered_apps.with(Vec::len),
                move || filtered_apps.with(Vec::is_empty),
                move || {
                    pick_tr(
                        !side_query.get().trim().is_empty() && facets.with(|f| !f.apps.is_empty()),
                        ("无匹配应用", "No matching apps"),
                        ("暂无应用", "No apps yet"),
                        langs,
                    )
                },
                move || {
                    view().w_full().gap_0p5().child(each(
                        move || filtered_apps.get(),
                        |entry| entry.token.clone(),
                        move |entry, _| sidebar_app_row(entry, filter, parsed_filter),
                    ))
                },
            ))
            .child(view().h(px(4.0)))
            .child(sidebar_collapsible_group(
                ("域名", "Domains"),
                domains_open,
                move || {
                    grouped_domains
                        .with(|groups| groups.iter().map(|g| g.entries.len()).sum::<usize>())
                },
                move || grouped_domains.with(Vec::is_empty),
                move || {
                    pick_tr(
                        !side_query.get().trim().is_empty()
                            && facets.with(|f| !f.domains.is_empty()),
                        ("无匹配域名", "No matching domains"),
                        ("暂无域名", "No domains yet"),
                        langs,
                    )
                },
                move || {
                    view().w_full().gap_0p5().child(each(
                        move || grouped_domains.get(),
                        |group| group.root.clone(),
                        move |group, _| {
                            sidebar_domain_group_view(
                                group,
                                filter,
                                parsed_filter,
                                side_query,
                                collapsed_roots,
                            )
                        },
                    ))
                },
            )),
    )
}

/// Left navigation sidebar for 3-column layout: Apps & Domains vertical tree.
pub(crate) fn facet_sidebar(
    facets: Signal<session::SessionFacets>,
    filter: Signal<String>,
    sidebar_width: Signal<f32>,
    sidebar_collapsed: Signal<bool>,
) -> impl IntoElement {
    let (side_query, apps_open, domains_open, collapsed_roots) = (
        signal(String::new()),
        signal(true),
        signal(true),
        signal(std::collections::HashSet::<String>::new()),
    );
    let slot_managed = use_context::<SidebarSlotSizing>().is_some();

    when(
        move || !sidebar_collapsed.get(),
        move || {
            let root = if slot_managed {
                view().relative().flex_1().w_full().h_full().min_w(px(0.0))
            } else {
                view()
                    .relative()
                    .w(move || px(clamp_sidebar_px(sidebar_width.get())))
                    .h_full()
                    .flex_shrink_0()
            };
            let panel = apply_macos_window_material(
                root.flex_row(),
                nsh_core::MacOsBackdropMaterial::Sidebar,
                bg_sidebar(),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_hidden()
                    .child(
                        view()
                            .w_full()
                            .p_2()
                            .gap_1p5()
                            .border_b_1()
                            .border_b_color(border_subtle())
                            .child(
                                ui_row()
                                    .w_full()
                                    .gap_1()
                                    .child(facet_search_box(side_query, false)),
                            )
                            .child(quick_filter_toggle_group(filter, true)),
                    )
                    .child(sidebar_tree_scroll(
                        facets,
                        filter,
                        side_query,
                        apps_open,
                        domains_open,
                        collapsed_roots,
                    )),
            );
            if slot_managed {
                panel
            } else {
                let layout_ref = use_context::<SidebarLayoutRef>();
                panel.child(
                    axis_splitter(
                        Axis::Horizontal,
                        tr_opt("调整侧栏宽度", "Resize sidebar width"),
                        3.5,
                        sidebar_width,
                        SIDEBAR_WIDTH_DEFAULT,
                        clamp_sidebar_px,
                        move |raw, prev_width| {
                            if raw < 120.0 {
                                if let Some(lr) = layout_ref {
                                    lr.animate();
                                }
                                sidebar_width.set(clamp_sidebar_px(prev_width));
                                sidebar_collapsed.set(true);
                                let _ = save_config(|cfg| cfg.sidebar_collapsed = true);
                            } else {
                                let clamped = clamp_sidebar_px(raw);
                                sidebar_width.set(clamped);
                                let width_u32 = clamped.round() as u32;
                                let _ = save_config(|cfg| cfg.sidebar_width = width_u32);
                            }
                        },
                    )
                    .edge(HandleEdge::Trailing),
                )
            }
        },
    )
}

fn sidebar_section_header(
    zh: &'static str,
    en: &'static str,
    count: impl Fn() -> usize + 'static,
    open: Signal<bool>,
) -> impl IntoElement {
    style_facet_row_interactive(
        button()
            .w_full()
            .h(px(24.0))
            .px_1p5()
            .rounded(px(RADIUS_SM))
            .flex_row()
            .items_center()
            .gap_1()
            .hover(|s| s.bg(bg_control_hover())),
    )
    .accessibility_label(tr_opt(zh, en))
    .on_press(move |_: &()| open.update(|v| *v = !*v))
    .child(ui_rotating_chevron(
        10.0,
        move || open.get(),
        || color(fg_muted()),
    ))
    .child(
        ui_xs(tr(zh, en))
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg_muted()),
    )
    .child(facet_count_text(count))
}

fn sidebar_error_pill(errors: impl Fn() -> usize + Copy + 'static) -> impl IntoElement {
    when(
        move || errors() > 0,
        move || {
            ui_badge(
                move || -> SharedString { present::format_thousands(errors() as u64).into() },
                BadgeTone::Err,
            )
            .h(px(15.0))
            .py(px(0.0))
            .px_1()
        },
    )
}

fn sidebar_mute_button(
    muted: impl Fn() -> bool + Copy + 'static,
    unmute_tip: (&'static str, &'static str),
    mute_tip: (&'static str, &'static str),
    a11y: (&'static str, &'static str),
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    tip_box(
        move || pick_tr(muted(), unmute_tip, mute_tip, langs),
        ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
            .accessibility_label(tr_opt(a11y.0, a11y.1))
            .on_press(move |_: &()| on_press())
            .child(
                text("×")
                    .text_size(move || scaled_px(TEXT_SM))
                    .text_color(move || ui_pick(muted(), status_err_fg(), fg_muted())),
            ),
    )
}

pub(crate) fn sidebar_app_row(
    entry: ReadSignal<session::FacetEntry>,
    filter: Signal<String>,
    parsed_filter: Memo<ParsedFacetFilter>,
) -> impl IntoElement {
    let langs = ui_langs();
    let active = computed(move || entry.with(|e| parsed_filter.with(|p| p.app_active(&e.token))));
    let is_active = move || active.get();
    let display_label = move || -> SharedString {
        entry
            .with(|e| session::format_client_label(&e.label, ui_lang(langs)))
            .into()
    };
    view().w_full().tooltip(ui_tooltip(display_label)).child(
        style_facet_row_interactive(
            button()
                .selected(is_active)
                .w_full()
                .h(px(25.0))
                .pl_3()
                .pr_1p5()
                .rounded(px(RADIUS_SM))
                .flex_row()
                .items_center()
                .gap_1p5()
                .bg(move || facet_row_colors(is_active(), false).0)
                .hover(|s| s.bg(move || facet_row_colors(is_active(), false).1)),
        )
        .accessibility_label(move || Some(display_label()))
        .on_press(move |_: &()| {
            let tok = entry.with(|e| e.token.clone());
            filter.set(toggle_app_facet(&filter.get(), &tok));
        })
        .child(facet_app_or_device_icon(entry, is_active))
        .child(
            text(display_label)
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_SM))
                .text_color(move || facet_row_colors(is_active(), false).3),
        )
        .child(sidebar_error_pill(move || entry.with(|e| e.error_count)))
        .child(facet_count_text(move || entry.with(|e| e.count))),
    )
}

fn domain_group_filter_btn(
    group: ReadSignal<DomainGroup>,
    filter: Signal<String>,
    root_active: impl Fn() -> bool + Copy + 'static,
    root_muted: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .tooltip(label_tip(
            "点击只看此根域及其子域",
            "Click to filter this root domain & subdomains",
        ))
        .child(
            style_facet_row_interactive(
                button()
                    .selected(root_active)
                    .w_full()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .rounded(px(RADIUS_SM)),
            )
            .accessibility_label(move || Some(group.with(|g| g.root.clone()).into()))
            .on_press(move |_: &()| {
                let root = group.with(|g| g.root.clone());
                filter.set(toggle_root_domain_facet(&filter.get(), &root));
            })
            .child(
                mono(move || -> SharedString { group.with(|g| g.root.clone()).into() })
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Middle)
                    .text_size(px(TEXT_SM))
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(move || {
                        ui_pick(
                            root_active() || root_muted(),
                            facet_row_colors(root_active(), root_muted()).3,
                            fg_secondary(),
                        )
                    }),
            )
            .child(sidebar_error_pill(move || group.with(|g| g.total_errors)))
            .child(facet_count_text(move || group.with(|g| g.total_count))),
        )
}

fn sidebar_domain_group_header(
    group: ReadSignal<DomainGroup>,
    filter: Signal<String>,
    parsed_filter: Memo<ParsedFacetFilter>,
    side_query: Signal<String>,
    collapsed_roots: Signal<std::collections::HashSet<String>>,
    is_expanded: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let root_active_memo =
        computed(move || group.with(|g| parsed_filter.with(|p| p.root_domain_active(&g.root))));
    let root_muted_memo =
        computed(move || group.with(|g| parsed_filter.with(|p| p.mute_active(&g.root))));
    let root_active = move || root_active_memo.get();
    let root_muted = move || root_muted_memo.get();
    ui_row()
        .w_full()
        .h(px(24.0))
        .px_1()
        .rounded(px(RADIUS_SM))
        .gap_0p5()
        .bg(move || facet_row_colors(root_active(), root_muted()).0)
        .hover(|s| s.bg(move || facet_row_colors(root_active(), root_muted()).1))
        .child(when(
            move || side_query.get().trim().is_empty(),
            move || {
                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .w(move || scaled_px(18.0))
                    .accessibility_label(tr_opt("展开或收起子域", "Toggle subdomains"))
                    .on_press(move |_: &()| {
                        let root = group.with(|g| g.root.clone());
                        collapsed_roots.update(|set| {
                            if !set.remove(&root) {
                                set.insert(root);
                            }
                        });
                    })
                    .child(ui_rotating_chevron(10.0, is_expanded, || color(fg_muted())))
            },
        ))
        .child(domain_group_filter_btn(
            group,
            filter,
            root_active,
            root_muted,
        ))
        .child(sidebar_mute_button(
            root_muted,
            ("取消屏蔽整组域名", "Unmute root domain group"),
            ("屏蔽整组域名", "Mute root domain group"),
            ("屏蔽或取消屏蔽整组域名", "Toggle mute root domain"),
            move || {
                let root = group.with(|g| g.root.clone());
                filter.set(toggle_mute_facet(&filter.get(), &root));
            },
        ))
}

pub(crate) fn sidebar_domain_group_view(
    group: ReadSignal<DomainGroup>,
    filter: Signal<String>,
    parsed_filter: Memo<ParsedFacetFilter>,
    side_query: Signal<String>,
    collapsed_roots: Signal<std::collections::HashSet<String>>,
) -> impl IntoElement {
    let single = move || group.with(|g| g.entries.len() <= 1);
    let is_expanded = move || {
        !side_query.get().trim().is_empty()
            || !collapsed_roots.with(|set| group.with(|g| set.contains(&g.root)))
    };
    when(single, move || {
        view().w_full().child(each(
            move || group.with(|g| g.entries.clone()),
            |entry| entry.token.clone(),
            move |entry, _| sidebar_domain_leaf_row(entry, false, filter, parsed_filter),
        ))
    })
    .otherwise(move || {
        collapsible()
            .w_full()
            .open(is_expanded)
            .reveal(true)
            .content(view().w_full().pt_0p5().gap_0p5().child(each(
                move || group.with(|g| g.entries.clone()),
                |entry| entry.token.clone(),
                move |entry, _| sidebar_domain_leaf_row(entry, true, filter, parsed_filter),
            )))
            .child(sidebar_domain_group_header(
                group,
                filter,
                parsed_filter,
                side_query,
                collapsed_roots,
                is_expanded,
            ))
    })
}

fn sidebar_domain_leaf_row(
    entry: ReadSignal<session::FacetEntry>,
    indented: bool,
    filter: Signal<String>,
    parsed_filter: Memo<ParsedFacetFilter>,
) -> impl IntoElement {
    let active_memo =
        computed(move || entry.with(|e| parsed_filter.with(|p| p.host_active(&e.token))));
    let muted_memo =
        computed(move || entry.with(|e| parsed_filter.with(|p| p.mute_active(&e.token))));
    let is_active = move || active_memo.get();
    let is_muted = move || muted_memo.get();
    ui_row()
        .w_full()
        .h(px(25.0))
        .pl(px(ui_pick(indented, 18.0, 10.0)))
        .pr_1()
        .rounded(px(RADIUS_SM))
        .gap_1()
        .bg(move || facet_row_colors(is_active(), is_muted()).0)
        .hover(|s| s.bg(move || facet_row_colors(is_active(), is_muted()).1))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .tooltip(ui_tooltip(move || -> SharedString {
                    entry.with(|e| e.label.clone()).into()
                }))
                .child(
                    style_facet_row_interactive(
                        button()
                            .selected(is_active)
                            .w_full()
                            .h_full()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .rounded(px(RADIUS_SM)),
                    )
                    .accessibility_label(move || Some(entry.with(|e| e.label.clone()).into()))
                    .on_press(move |_: &()| {
                        let tok = entry.with(|e| e.token.clone());
                        filter.set(toggle_host_facet(&filter.get(), &tok));
                    })
                    .child(
                        ui_status_dot(move || facet_row_colors(is_active(), is_muted()).2)
                            .flex_shrink_0(),
                    )
                    .child(
                        mono(move || -> SharedString { entry.with(|e| e.label.clone()).into() })
                            .flex_1()
                            .min_w(px(0.0))
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Middle)
                            .text_size(px(TEXT_SM))
                            .text_color(move || facet_row_colors(is_active(), is_muted()).3),
                    )
                    .child(sidebar_error_pill(move || entry.with(|e| e.error_count)))
                    .child(facet_count_text(move || entry.with(|e| e.count))),
                ),
        )
        .child(sidebar_mute_button(
            is_muted,
            ("取消屏蔽此域名", "Unmute this domain"),
            ("屏蔽此域名", "Mute this domain"),
            ("屏蔽或取消屏蔽此域名", "Toggle mute domain"),
            move || {
                let tok = entry.with(|e| e.token.clone());
                filter.set(toggle_mute_facet(&filter.get(), &tok));
            },
        ))
}
