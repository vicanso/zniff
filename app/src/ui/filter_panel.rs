#[allow(unused_imports)]
use super::*;

pub(crate) const SAVED_RULE_CAP: usize = 16;

type OrFieldSpec = (&'static str, fn(&str) -> String, fn(&str, &str) -> String);

const FILTER_OR_FIELDS: &[OrFieldSpec] = &[
    (
        "包含域名|Include Domains|api.example.com | *.cdn.com",
        extract_host_or,
        set_host_or,
    ),
    (
        "包含 Path 前缀|Include Path Prefixes|/api/v1 | /auth | /graphql",
        extract_path_or,
        set_path_or,
    ),
    (
        "排除域名或路径|Exclude Host / Path|ads.example.com | /health",
        extract_exclude_or,
        set_exclude_or,
    ),
];

const QUICK_FILTER_CHIPS: &[(&str, &str, &str, &[&str])] = &[
    ("JSON", "JSON", "type:json", JSON_ALIASES),
    ("出错", "Errors", "status:4xx|5xx|err", ERR_ALIASES),
    ("星标", "Starred", "pin:", PIN_ALIASES),
    ("慢请求", "Slow", "slow:", SLOW_ALIASES),
];

pub(crate) fn saved_filter_menu(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
) -> impl IntoElement {
    let (filter, filter_enabled, open) = (
        profiles.filter,
        profiles.filter_enabled,
        profiles.filter_panel_open,
    );
    let has_filter = move || !filter.get().trim().is_empty();
    let is_paused = move || has_filter() && !filter_enabled.get();
    let is_tinted = move || open.get() || (has_filter() && filter_enabled.get());
    let fg_tint = move || {
        if is_paused() {
            status_warn_fg()
        } else if is_tinted() {
            accent_blue_text()
        } else {
            fg_primary()
        }
    };

    ui_popover_with(open, Placement::Bottom, Align::End, move |next| {
        if next {
            profiles.panel_open.set(false);
            profiles.preset_panel_open.set(false);
        }
    })
    .offset(px(6.0))
    .margin(px(10.0))
    .trigger(
        ui_toolbar_trigger(is_tinted)
            .h(move || scaled_chrome_px(CONTROL_H))
            .pl(px(7.5))
            .pr(px(8.5))
            .border_color(move || {
                if is_paused() {
                    status_warn_fg()
                } else if is_tinted() {
                    accent_blue_border()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .tooltip(label_tip_unless(
                open,
                "视图流量过滤",
                "Traffic view filter",
            ))
            .child(when(is_paused, || ui_status_dot(status_warn_fg)))
            .child(glyph_px(
                ControlSize::Sm.icon_size(),
                || Glyph::List,
                move || {
                    color(if is_paused() || is_tinted() {
                        fg_tint()
                    } else {
                        fg_secondary()
                    })
                },
            ))
            .child(control_text(tr("过滤", "Filter")).text_color(fg_tint)),
    )
    .child(saved_filter_panel(profiles, controls, draft))
}

fn filter_pause_toggle(enabled: Signal<bool>) -> impl IntoElement {
    let langs = ui_langs();
    toggle()
        .pressed(enabled)
        .h(px(ControlSize::Xs.height()))
        .px_2()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(move || {
            if enabled.get() {
                border_control()
            } else {
                status_warn_fg()
            }
        })
        .bg(move || {
            if enabled.get() {
                bg_control()
            } else {
                status_warn_bg()
            }
        })
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .flex_row()
        .items_center()
        .on_change(move |_: &bool| enabled.set(!enabled.get()))
        .child(
            text(move || -> SharedString {
                let lang = ui_lang(langs);
                t(
                    lang,
                    if enabled.get() {
                        "暂停过滤"
                    } else {
                        "恢复过滤"
                    },
                    if enabled.get() { "Pause" } else { "Resume" },
                )
                .into()
            })
            .text_size(px(TEXT_XS))
            .text_color(move || {
                if enabled.get() {
                    fg_secondary()
                } else {
                    status_warn_fg()
                }
            }),
        )
}

fn filter_panel_header(profiles: ProfileSignals, filter: Signal<String>) -> impl IntoElement {
    let has_filter = move || !filter.get().trim().is_empty();
    let enabled = profiles.filter_enabled;
    view()
        .h(px(28.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    text(tr("流量过滤", "Traffic Filter"))
                        .text_size(px(TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                )
                .child(
                    text(tr(
                        "多项用 | 或逗号分隔",
                        "Separate OR items with | or comma",
                    ))
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(when(has_filter, move || filter_pause_toggle(enabled)))
                .child(when(has_filter, move || {
                    ui_pill_button(
                        tr("清空条件", "Reset"),
                        || false,
                        move || {
                            enabled.set(true);
                            filter.set(String::new());
                        },
                    )
                })),
        )
}

fn filter_paused_banner(profiles: ProfileSignals, filter: Signal<String>) -> impl IntoElement {
    when(
        move || !profiles.filter_enabled.get() && !filter.get().trim().is_empty(),
        move || {
            ui_banner(
                BadgeTone::Warn,
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        text(tr(
                            "主过滤当前已暂停，以下条件暂不生效",
                            "Primary filter is paused — conditions below are inactive",
                        ))
                        .flex_1()
                        .text_size(px(TEXT_XS))
                        .text_color(status_warn_fg()),
                    )
                    .child(
                        ui_button(ButtonVariant::Outline, ControlSize::Xs)
                            .on_press(move || profiles.filter_enabled.set(true))
                            .child(control_text(tr("恢复", "Resume")).text_color(fg_primary())),
                    ),
            )
            .px_2p5()
            .py_1p5()
            .border_color(status_warn_fg())
        },
    )
}

fn filter_or_field_row(filter: Signal<String>, spec: &'static OrFieldSpec) -> impl IntoElement {
    let &(meta, extract, apply) = spec;
    let mut p = meta.splitn(3, '|');
    let (zh, en, placeholder) = (
        p.next().unwrap_or(""),
        p.next().unwrap_or(""),
        p.next().unwrap_or(""),
    );
    let field = signal(extract(&filter.get_untracked()));
    effect(move || {
        let current = extract(&filter.get());
        if extract(&apply("", &field.get_untracked())) != current {
            field.set(current);
        }
    });
    config_field(
        zh,
        en,
        side_input(
            field,
            tr(placeholder, placeholder),
            28.0,
            false,
            move |text| {
                field.set(text.to_string());
                filter.set(apply(&filter.get(), text));
            },
        ),
    )
}

fn filter_quick_chips_row(filter: Signal<String>) -> impl IntoElement {
    view()
        .gap_1()
        .w_full()
        .child(ui_group_label(tr("快捷过滤", "Quick Filters")))
        .child(
            toggle_group()
                .axis(Some(Axis::Horizontal))
                .w_full()
                .flex_row()
                .items_center()
                .gap_1p5()
                .children(
                    QUICK_FILTER_CHIPS
                        .iter()
                        .map(move |&(zh, en, tok, aliases)| {
                            filter_chip(filter, zh, en, tok, aliases)
                        }),
                ),
        )
}

pub(crate) fn saved_filter_panel(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
) -> impl IntoElement {
    let filter = profiles.filter;
    let show_sync_bar = computed(move || live_preset_save_state(profiles, draft).show_bar());
    view()
        .w(move || px((window().width.0 - 32.0).clamp(360.0, 480.0)))
        .max_w(move || px((window().width.0 - 16.0).max(280.0)))
        .max_h(move || px(adaptive_filter_panel_max_height(window().height.0)))
        .flex_col()
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || {
                    let reserve = if show_sync_bar.get() {
                        PRESET_SYNC_BAR_HEIGHT
                    } else {
                        0.0
                    };
                    px(
                        (adaptive_filter_panel_max_height(window().height.0) - 2.0 - reserve)
                            .max(120.0),
                    )
                })
                .child(
                    view()
                        .w_full()
                        .p_3()
                        .gap_2()
                        .flex_col()
                        .child(filter_panel_header(profiles, filter))
                        .child(filter_paused_banner(profiles, filter))
                        .children(
                            FILTER_OR_FIELDS
                                .iter()
                                .map(move |spec| filter_or_field_row(filter, spec)),
                        )
                        .child(filter_quick_chips_row(filter))
                        .child(config_field(
                            "过滤表达式",
                            "Filter Expression",
                            view()
                                .w_full()
                                .flex_col()
                                .gap_1()
                                .child(filter_assist_input(
                                    filter,
                                    tr(
                                        "host:a.com path:/api type:json，支持 | 表示 OR",
                                        "host:a.com path:/api type:json, use | for OR",
                                    ),
                                    28.0,
                                    10.0,
                                    element_ref(),
                                ))
                                .child(filter_syntax_error_inline(filter)),
                        )),
                ),
        )
        .child(preset_sync_bar(profiles, draft, controls))
}

pub(crate) fn matched_saved_profile(
    saved: &[config::SavedProfile],
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
) -> Option<String> {
    let (filter, bypass, rules, upstream) =
        (filter.trim(), bypass.trim(), rules.trim(), upstream.trim());
    if filter.is_empty() && bypass.is_empty() && rules.is_empty() && upstream.is_empty() {
        return None;
    }
    saved
        .iter()
        .find(|p| {
            p.filter.trim() == filter
                && p.bypass_hosts.trim() == bypass
                && p.rules.trim() == rules
                && p.upstream_proxy.trim() == upstream
        })
        .map(|p| p.name.clone())
}

pub(crate) fn toolbar_active_profile_name(
    saved: &[config::SavedProfile],
    typed_name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
) -> Option<String> {
    let typed = typed_name.trim();
    if !typed.is_empty() {
        return Some(typed.to_string());
    }
    matched_saved_profile(saved, filter, bypass, rules, upstream)
}

pub(crate) fn redact_upstream_summary(upstream: &str) -> String {
    let trimmed = upstream.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split_once('/')
        .map(|(head, _)| head)
        .unwrap_or(without_scheme);
    if let Some((userinfo, host_port)) = authority.rsplit_once('@') {
        let user = userinfo
            .split_once(':')
            .map(|(u, _)| u)
            .unwrap_or(userinfo)
            .trim();
        return if user.is_empty() {
            host_port.to_string()
        } else {
            format!("{user}@{host_port}")
        };
    }
    authority.to_string()
}

pub(crate) fn toolbar_rules_preview(rules: &str, lang: Lang) -> String {
    let first = rules
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or("");
    let count = crate::rules::parse_rules(rules).len();
    if count > 1 {
        format!("{}×{count}: {first}", t(lang, "规则", "Rules"))
    } else {
        first.to_string()
    }
}

fn collect_extra_conditions(
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    lang: Lang,
) -> Vec<String> {
    let mut parts = Vec::new();
    if rules_enabled {
        let preview = toolbar_rules_preview(rules, lang);
        if !preview.is_empty() {
            parts.push(preview);
        }
    }
    if !bypass.trim().is_empty() {
        parts.push(format!("bypass:{}", bypass.trim()));
    }
    let upstream = redact_upstream_summary(upstream);
    if !upstream.is_empty() {
        parts.push(format!("upstream:{upstream}"));
    }
    parts
}

pub(crate) fn toolbar_filter_conditions(
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    lang: Lang,
) -> (String, bool) {
    if !filter.trim().is_empty() {
        return (filter.trim().to_string(), true);
    }
    let parts = collect_extra_conditions(bypass, rules, upstream, rules_enabled, lang);
    if !parts.is_empty() {
        return (parts.join(" · "), true);
    }
    (
        t(
            lang,
            "全部流量 · 未设置过滤条件",
            "All traffic · No filter set",
        )
        .to_string(),
        false,
    )
}

/// Computes toolbar status bar copy, distinguishing primary filter pause state from secondary list filter.
/// Returns `(display_text, has_condition, dimmed)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn toolbar_status_summary(
    primary_filter: &str,
    effective_filter: &str,
    filter_enabled: bool,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    lang: Lang,
) -> (String, bool, bool) {
    let (primary, effective) = (primary_filter.trim(), effective_filter.trim());
    if !primary.is_empty() && !filter_enabled {
        let extras = if !effective.is_empty() {
            vec![effective.to_string()]
        } else {
            collect_extra_conditions(bypass, rules, upstream, rules_enabled, lang)
        };
        return if extras.is_empty() {
            (
                format!("({}) {primary}", t(lang, "已暂停", "Paused")),
                true,
                true,
            )
        } else {
            (
                format!(
                    "{} · ({}: {primary})",
                    extras.join(" · "),
                    t(lang, "主过滤已暂停", "Filter paused")
                ),
                true,
                false,
            )
        };
    }
    let (summary, has_cond) =
        toolbar_filter_conditions(effective, bypass, rules, upstream, rules_enabled, lang);
    (summary, has_cond, false)
}
