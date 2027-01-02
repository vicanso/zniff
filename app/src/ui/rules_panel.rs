//! Dedicated Rules popover (`规则`) and unified SavedProfile preset pill (`预设`) per ADR-17.

#[allow(unused_imports)]
use super::*;

/// Counts how many rule groups are currently enabled.
pub(crate) fn count_enabled_rule_groups(groups: &[config::RuleGroup]) -> usize {
    groups.iter().filter(|group| group.enabled).count()
}

/// Formats the compact top-bar rules badge (`N 条 · M 组` / `N · Mg`).
pub(crate) fn format_rules_indicator(
    rule_count: usize,
    enabled_groups: usize,
    lang: Lang,
) -> String {
    if rule_count == 0 && enabled_groups == 0 {
        return String::new();
    }
    let rules_str = present::format_thousands(rule_count as u64);
    let groups_str = present::format_thousands(enabled_groups as u64);
    match (enabled_groups > 0, lang) {
        (true, Lang::Zh) => format!("{rules_str} 条 · {groups_str} 组"),
        (true, Lang::En) => format!("{rules_str} · {groups_str}g"),
        (false, Lang::Zh) => format!("{rules_str} 条"),
        (false, Lang::En) => rules_str,
    }
}

/// Formats the full hover tooltip for the top-bar rules button.
pub(crate) fn format_rules_pill_tooltip(
    rule_count: usize,
    enabled_groups: usize,
    rules_on: bool,
    breaks_on: bool,
    lang: Lang,
) -> String {
    let hint = t(
        lang,
        "规则、分组、直通与上游代理",
        "Rules, groups, TLS bypass & upstream",
    );
    if rule_count == 0 && enabled_groups == 0 && breaks_on {
        return hint.to_string();
    }
    let rules_str = present::format_thousands(rule_count as u64);
    let groups_str = present::format_thousands(enabled_groups as u64);
    let mut summary = match (rules_on, enabled_groups > 0, lang) {
        (true, true, Lang::Zh) => {
            format!("已启用 {rules_str} 条规则 · {groups_str} 个分组")
        }
        (true, false, Lang::Zh) => format!("已启用 {rules_str} 条规则"),
        (false, true, Lang::Zh) => {
            format!("规则已暂停（{rules_str} 条规则 · {groups_str} 个分组）")
        }
        (false, false, Lang::Zh) => format!("规则已暂停（{rules_str} 条规则）"),
        (true, true, Lang::En) => {
            format!("{rules_str} active rules · {groups_str} groups")
        }
        (true, false, Lang::En) => format!("{rules_str} active rules"),
        (false, true, Lang::En) => {
            format!("Rules paused ({rules_str} rules · {groups_str} groups)")
        }
        (false, false, Lang::En) => format!("Rules paused ({rules_str} rules)"),
    };
    if !breaks_on {
        summary.push_str(t(lang, " · 断点已暂停", " · Breaks paused"));
    }
    format!("{summary}\n{hint}")
}

/// Formats the full hover tooltip for the top-bar preset pill.
pub(crate) fn format_preset_pill_tooltip(
    active_name: Option<&str>,
    dirty: bool,
    lang: Lang,
) -> String {
    let hint = t(
        lang,
        "切换或保存配置预设（包含过滤与规则）",
        "Switch or save presets (filter + rules)",
    );
    match active_name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) if dirty => match lang {
            Lang::Zh => format!(
                "当前预设: {name}（有未保存修改）\n点击打开预设面板保存，或在过滤/规则面板底部直接更新"
            ),
            Lang::En => format!(
                "Active preset: {name} (unsaved changes)\nOpen Presets to save, or update from Filter/Rules"
            ),
        },
        Some(name) => {
            let prefix = t(lang, "当前预设: ", "Active preset: ");
            format!("{prefix}{name}\n{hint}")
        }
        None => hint.to_string(),
    }
}

fn warn_dot(shrink_0: bool) -> View {
    let dot = view()
        .w(px(6.0))
        .h(px(6.0))
        .rounded_full()
        .bg(status_warn_fg());
    if shrink_0 { dot.flex_shrink_0() } else { dot }
}

fn rules_trigger_badge(
    muted: impl Fn() -> bool + Copy + 'static,
    active_count: Memo<usize>,
    groups_count: Memo<usize>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    view()
        .h(px(16.0))
        .max_w(px(120.0))
        .px_1p5()
        .rounded(px(RADIUS_SM))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(move || ui_pick(!muted(), accent_blue_soft(), status_warn_bg()))
        .child(
            ui_mono_xs(move || {
                SharedString::from(format_rules_indicator(
                    active_count.get(),
                    groups_count.get(),
                    ui_lang(langs),
                ))
            })
            .min_w(px(0.0))
            .flex_shrink(1.0)
            .text_overflow(EllipsizeMode::Tail)
            .tabular_nums()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || ui_pick(!muted(), accent_blue_text(), status_warn_fg())),
        )
}

fn rules_trigger_pill(
    profiles: ProfileSignals,
    active_count: Memo<usize>,
    groups_count: Memo<usize>,
    has_cfg: impl Fn() -> bool + Copy + 'static,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let (open, rules_on, breaks_on) = (profiles.panel_open, profiles.rules_on, profiles.breaks_on);
    let muted = move || capture_muted(rules_on, breaks_on);
    let tinted = move || open.get() || active_count.get() > 0;
    ui_toolbar_trigger(tinted)
        .h(move || scaled_chrome_px(CONTROL_H))
        .pl(px(7.5))
        .pr(px(8.5))
        .border_color(move || {
            if muted() {
                status_warn_fg()
            } else if open.get() || has_cfg() {
                accent_blue_border()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .tooltip(ui_tooltip_disabled(
            move || open.get(),
            move || -> SharedString {
                format_rules_pill_tooltip(
                    active_count.get(),
                    groups_count.get(),
                    rules_on.get(),
                    breaks_on.get(),
                    ui_lang(langs),
                )
                .into()
            },
        ))
        .child(when(muted, move || warn_dot(false)))
        .child(glyph_px(
            ControlSize::Sm.icon_size(),
            || Glyph::Sliders,
            move || {
                color(if muted() {
                    status_warn_fg()
                } else if tinted() || has_cfg() {
                    accent_blue_text()
                } else {
                    fg_secondary()
                })
            },
        ))
        .child(control_text(tr("规则", "Rules")).text_color(move || {
            if muted() {
                status_warn_fg()
            } else if tinted() {
                accent_blue_text()
            } else {
                fg_primary()
            }
        }))
        .child(when(
            move || active_count.get() > 0 || groups_count.get() > 0,
            move || rules_trigger_badge(muted, active_count, groups_count, langs),
        ))
}

/// Top-bar `规则` / `Rules` popover entry hosting rule groups, editor, quick add, TLS bypass, and upstream.
pub(crate) fn rules_menu_popover(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
) -> impl IntoElement {
    let langs = ui_langs();
    let (bypass_text, rules_text, rule_groups, upstream_text, open) = (
        profiles.bypass,
        profiles.rules,
        profiles.rule_groups,
        profiles.upstream,
        profiles.panel_open,
    );
    let active_rules_count = computed(move || {
        let effective = effective_rules_text(&rules_text.get(), &rule_groups.get());
        crate::rules::parse_rules(&effective).len()
    });
    let enabled_groups_count =
        computed(move || rule_groups.with(|groups| count_enabled_rule_groups(groups)));
    let has_rules_config = move || {
        config_set(bypass_text, rules_text, upstream_text)
            || has_enabled_group_rules(&rule_groups.get())
            || enabled_groups_count.get() > 0
    };
    ui_popover_with(open, Placement::Bottom, Align::End, move |next| {
        if next {
            profiles.filter_panel_open.set(false);
            profiles.preset_panel_open.set(false);
        }
    })
    .offset(px(6.0))
    .margin(px(10.0))
    .trigger(rules_trigger_pill(
        profiles,
        active_rules_count,
        enabled_groups_count,
        has_rules_config,
        langs,
    ))
    .child(rules_panel(profiles, controls, draft))
}

fn bind_rules_panel_effects(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    active_tab: Signal<u8>,
    quick_add_open: Signal<bool>,
) {
    let prefill = profiles.quick_rule_prefill;
    effect(move || {
        if let Some(next) = prefill.get() {
            untracked(|| {
                apply_quick_rule_prefill(next, draft);
                active_tab.set(0);
                quick_add_open.set(true);
                prefill.set(None);
            });
        }
    });
    let focused = profiles.focused_rule_line;
    effect(move || {
        if focused.with(Option::is_some) {
            untracked(|| active_tab.set(0));
        }
    });
}

/// Inner content panel shared by the rules popover and unit/headless UI tests.
pub(crate) fn rules_panel(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
) -> impl IntoElement {
    let langs = ui_langs();
    let rule_target = RuleEditTarget::from_profiles(profiles);
    let parsed_rules_count = computed(move || {
        let effective =
            effective_rules_text(&rule_target.workspace.get(), &rule_target.groups.get());
        crate::rules::parse_rules(&effective).len()
    });
    let invalid_lines =
        computed(move || crate::rules::invalid_rule_lines(&rule_target.current_text()));
    let active_tab = profiles.rules_panel_tab;
    let quick_add_open = signal(false);
    bind_rules_panel_effects(profiles, draft, active_tab, quick_add_open);
    let show_sync_bar = computed(move || live_preset_save_state(profiles, draft).show_bar());
    let (top_c, tab0_c, tab1_c, sync_c) = (
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls,
    );

    ui_col()
        .w(move || px((window().width.0 - 32.0).clamp(480.0, 680.0)))
        .max_w(move || px((window().width.0 - 16.0).max(280.0)))
        .max_h(move || px(adaptive_filter_panel_max_height(window().height.0)))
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
                    uncull_nested_scroll(ui_col())
                        .w_full()
                        .p_3()
                        .gap_2p5()
                        .child(rules_panel_top_bar(
                            profiles,
                            active_tab,
                            parsed_rules_count,
                            top_c,
                        ))
                        .child(when(
                            move || active_tab.get() == 0,
                            move || {
                                rules_tab_body(
                                    profiles,
                                    rule_target,
                                    invalid_lines,
                                    tab0_c.clone(),
                                    draft,
                                    quick_add_open,
                                    langs,
                                )
                            },
                        ))
                        .child(when(
                            move || active_tab.get() == 1,
                            move || proxy_tab_body(profiles, tab1_c.clone()),
                        )),
                ),
        )
        .child(preset_sync_bar(profiles, draft, sync_c))
}

fn hub_pref_switch(
    sig: Signal<bool>,
    zh: &'static str,
    en: &'static str,
    controls: Arc<Controls>,
    pref: PrefName,
    gate: Option<(ProfileSignals, license::ProFeature)>,
    apply: impl Fn(&Controls, &mut config::Config, bool) + 'static,
) -> impl IntoElement {
    mini_toggle_switch(sig, zh, en, move |on| {
        if on
            && let Some((profiles, feature)) = gate
            && !require_pro_feature(&controls, profiles, feature)
        {
            sig.set(false);
            return;
        }
        ui_save_pref(&controls, pref, |cfg| apply(&controls, cfg, on));
    })
}

fn rules_panel_top_bar(
    profiles: ProfileSignals,
    active_tab: Signal<u8>,
    parsed_rules_count: Memo<usize>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (rules_on, breaks_on, bypass, upstream, show_tunnels) = (
        profiles.rules_on,
        profiles.breaks_on,
        profiles.bypass,
        profiles.upstream,
        profiles.show_tunnels,
    );
    let (rules_c, breaks_c) = (controls.clone(), controls);
    let has_proxy_cfg = move || {
        !bypass.get().trim().is_empty() || !upstream.get().trim().is_empty() || show_tunnels.get()
    };
    ui_row_between()
        .pb_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .flex_wrap()
        .child(
            tabs()
                .flex_row()
                .items_center()
                .gap_4()
                .indicator_style(|s| {
                    s.bottom(px(0.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(accent_blue())
                })
                .child(rules_panel_tab_button(
                    active_tab,
                    0,
                    "规则",
                    "Rules",
                    move || parsed_rules_count.get(),
                    || false,
                ))
                .child(rules_panel_tab_button(
                    active_tab,
                    1,
                    "直通与上游",
                    "Bypass & Proxy",
                    || 0,
                    has_proxy_cfg,
                )),
        )
        .child(
            ui_row()
                .gap_1p5()
                .child(hub_pref_switch(
                    rules_on,
                    "启用",
                    "Enabled",
                    rules_c,
                    PrefName::Rules,
                    Some((profiles, license::ProFeature::RulesAndMock)),
                    |c, cfg, on| {
                        c.hub.set_rules_enabled(on);
                        cfg.rules_enabled = on;
                    },
                ))
                .child(hub_pref_switch(
                    breaks_on,
                    "断点",
                    "Breaks",
                    breaks_c,
                    PrefName::Rules,
                    Some((profiles, license::ProFeature::Breakpoints)),
                    |c, cfg, on| {
                        c.hub.set_breaks_enabled(on);
                        cfg.breaks_enabled = on;
                    },
                )),
        )
}

fn rules_panel_tab_button(
    active_tab: Signal<u8>,
    tab_idx: u8,
    zh: &'static str,
    en: &'static str,
    badge_count: impl Fn() -> usize + Copy + 'static,
    show_dot: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let selected = move || active_tab.get() == tab_idx;
    tab()
        .selected(selected)
        .on_press(move |_: &()| active_tab.set(tab_idx))
        .h(px(26.0))
        .px_0p5()
        .pb_1()
        .flex_row()
        .items_center()
        .gap_1p5()
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .child(
            text(tr(zh, en))
                .number_of_lines(1)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || ui_pick(selected(), fg_primary(), fg_muted())),
        )
        .child(when(
            move || badge_count() > 0,
            move || {
                view()
                    .h(px(16.0))
                    .px_1p5()
                    .rounded(px(RADIUS_SM))
                    .flex_row()
                    .items_center()
                    .bg(bg_control())
                    .child(
                        ui_mono_xs(move || present::format_thousands(badge_count() as u64))
                            .tabular_nums()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg_secondary()),
                    )
            },
        ))
        .child(when(show_dot, move || {
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(accent_blue())
        }))
}

fn live_dry_run_input(draft: QuickRuleDraftSignals, quick_add_open: Signal<bool>) -> DryRunInput {
    if !quick_add_open.get() {
        return DryRunInput::Existing;
    }
    let line = draft_rules_from_signals("", draft, true);
    if !line.trim().is_empty() {
        DryRunInput::Draft(line)
    } else if quick_draft_has_input(draft) {
        DryRunInput::IncompleteDraft
    } else {
        DryRunInput::Existing
    }
}

fn rules_tab_body(
    profiles: ProfileSignals,
    rule_target: RuleEditTarget,
    invalid_lines: Memo<Vec<usize>>,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let (groups_c, toolbar_c, editor_c, strip_c, dry_c, quick_c) = (
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls,
    );
    ui_col()
        .w_full()
        .gap_2()
        .child(
            ui_row_between()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(rule_groups_bar(rule_target, groups_c)),
                )
                .child(rules_editor_toolbar(
                    rule_target,
                    invalid_lines,
                    toolbar_c,
                    draft,
                    quick_add_open,
                    langs,
                )),
        )
        .child(rules_editor(rule_target, editor_c, quick_add_open))
        .child(rule_line_strip(rule_target, strip_c, draft, quick_add_open))
        .child(rule_dry_run_strip_live(
            rule_target,
            Some(profiles.rules_on),
            dry_c,
            move || live_dry_run_input(draft, quick_add_open),
        ))
        .child(quick_add_section(
            rule_target,
            quick_c,
            draft,
            quick_add_open,
        ))
}

fn format_invalid_rules_msg(bad: &[usize], lang: Lang) -> String {
    let preview = bad
        .iter()
        .take(2)
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    match (lang, bad.len()) {
        (Lang::Zh, 0..=2) => format!("第 {preview} 行语法有误"),
        (Lang::Zh, n) => format!("第 {preview} 等 {n} 行语法有误"),
        (Lang::En, 0..=2) => format!("Syntax error on line {preview}"),
        (Lang::En, n) => format!("Syntax errors on {preview} (+{})", n - 2),
    }
}

fn invalid_rules_badge(
    invalid_lines: Memo<Vec<usize>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_row()
        .h(px(20.0))
        .max_w(px(190.0))
        .px_1p5()
        .rounded(px(RADIUS_SM))
        .overflow_hidden()
        .bg(status_warn_bg())
        .child(
            ui_xs(move || invalid_lines.with(|bad| format_invalid_rules_msg(bad, ui_lang(langs))))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(status_warn_fg()),
        )
}

fn clear_rules_confirm_btn(
    rule_target: RuleEditTarget,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let confirm_key = signal(None::<(Option<String>, String)>);
    let current_key = move || (rule_target.editing.get(), rule_target.current_text());
    let is_confirming = move || confirm_key.with(|k| k.as_ref() == Some(&current_key()));
    view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "清空当前规则内容（点击两次确认）",
            "Clear current rules (click twice to confirm)",
        ))
        .child(
            ui_confirm_danger_button(
                ControlSize::Xs,
                is_confirming,
                tr("清空", "Clear"),
                tr("确认清空？", "Confirm clear?"),
                move || {
                    let key = current_key();
                    if confirm_key.with_untracked(|k| k.as_ref() == Some(&key)) {
                        confirm_key.set(None);
                        rule_target.commit(&controls, String::new());
                        set_status(&controls, StatusMsg::RulesCleared);
                    } else {
                        confirm_key.set(Some(key));
                    }
                },
            )
            .accessibility_label(move || -> Option<SharedString> {
                let lang = ui_lang(langs);
                Some(
                    if is_confirming() {
                        t(
                            lang,
                            "再次点击确认清空当前规则",
                            "Click again to clear rules",
                        )
                    } else {
                        t(lang, "清空", "Clear")
                    }
                    .into(),
                )
            }),
        )
}

fn rules_editor_toolbar(
    rule_target: RuleEditTarget,
    invalid_lines: Memo<Vec<usize>>,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let (templates_c, clear_c) = (controls.clone(), controls);
    ui_row()
        .flex_shrink_0()
        .gap_1p5()
        .child(when(
            move || !invalid_lines.with(Vec::is_empty),
            move || invalid_rules_badge(invalid_lines, langs),
        ))
        .child(rule_templates_menu(
            rule_target,
            templates_c,
            draft,
            quick_add_open,
        ))
        .child(when(
            move || !rule_target.current_text().trim().is_empty(),
            move || clear_rules_confirm_btn(rule_target, clear_c.clone(), langs),
        ))
}

fn proxy_tunnels_card(show_tunnels: Signal<bool>, controls: Arc<Controls>) -> impl IntoElement {
    ui_row_between()
        .px_2p5()
        .py_2()
        .gap_3()
        .rounded(px(RADIUS_MD))
        .bg(bg_canvas())
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_0p5()
                .child(
                    text(tr("显示隧道失败", "Show tunnel failures"))
                        .text_size(px(TEXT_SM))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_primary()),
                )
                .child(ui_muted_xs(tr(
                    "在流量列表显示直通或源站 TLS 握手失败的隧道记录",
                    "Show bypassed or failed TLS CONNECT tunnels in the flow list",
                ))),
        )
        .child(hub_pref_switch(
            show_tunnels,
            "开启",
            "On",
            controls,
            PrefName::Tunnel,
            None,
            |c, cfg, on| {
                c.hub.set_show_tunnel_failures(on);
                cfg.show_tunnel_failures = on;
            },
        ))
}

fn proxy_tab_body(profiles: ProfileSignals, controls: Arc<Controls>) -> impl IntoElement {
    let (bypass_text, upstream_text, show_tunnels) =
        (profiles.bypass, profiles.upstream, profiles.show_tunnels);
    let (bypass_c, upstream_c, tunnel_c) = (controls.clone(), controls.clone(), controls);
    ui_col()
        .w_full()
        .gap_2p5()
        .child(config_field(
            "直通名单（不解密）",
            "TLS Bypass (No MITM)",
            side_input(
                bypass_text,
                tr(
                    "每行或用 | 分隔：example.com | *.pin.dev 或 only:api.example.com",
                    "example.com | *.pin.dev or only:api.example.com",
                ),
                72.0,
                true,
                move |text| {
                    bypass_text.set(text.to_string());
                    bypass_c.hub.set_bypass(text);
                    ui_save_pref(&bypass_c, PrefName::Bypass, |cfg| {
                        cfg.bypass_hosts = text.to_string();
                    });
                },
            ),
        ))
        .child(config_field(
            "上游代理",
            "Upstream Proxy",
            side_input(
                upstream_text,
                tr(
                    "http://127.0.0.1:7890 或 socks5h://127.0.0.1:1080",
                    "http://127.0.0.1:7890 or socks5h://127.0.0.1:1080",
                ),
                28.0,
                false,
                move |text| {
                    upstream_text.set(text.to_string());
                    upstream_c.hub.set_upstream(text);
                    ui_save_pref(&upstream_c, PrefName::Upstream, |cfg| {
                        cfg.upstream_proxy = text.to_string();
                    });
                },
            ),
        ))
        .child(proxy_tunnels_card(show_tunnels, tunnel_c))
}

fn preset_trigger_pill(
    open: Signal<bool>,
    is_active: impl Fn() -> bool + Copy + 'static,
    is_dirty: impl Fn() -> bool + Copy + 'static,
    active_name: impl Fn() -> Option<String> + Copy + 'static,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_toolbar_trigger(is_active)
        .h(move || scaled_chrome_px(CONTROL_H))
        .max_w(px(140.0))
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .overflow_hidden()
        .border_color(move || {
            if is_dirty() && !open.get() {
                status_warn_fg()
            } else if is_active() {
                accent_blue_border()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .tooltip(ui_tooltip_disabled(
            move || open.get(),
            move || -> SharedString {
                format_preset_pill_tooltip(active_name().as_deref(), is_dirty(), ui_lang(langs))
                    .into()
            },
        ))
        .child(when(is_dirty, move || warn_dot(true)))
        .child(when(
            move || !is_dirty(),
            move || {
                glyph_px(
                    12.0,
                    move || ui_pick(active_name().is_some(), Glyph::Check, Glyph::Badge),
                    move || color(ui_pick(is_active(), accent_blue_text(), fg_muted())),
                )
            },
        ))
        .child(
            text(move || {
                active_name().unwrap_or_else(|| t(ui_lang(langs), "预设", "Presets").to_string())
            })
            .min_w(px(0.0))
            .flex_shrink(1.0)
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || ui_pick(is_active(), accent_blue_text(), fg_secondary())),
        )
        .child(glyph_px(
            10.0,
            || Glyph::Chevron,
            move || color(ui_pick(is_active(), accent_blue_text(), fg_muted())),
        ))
}

/// Unified top-bar Preset pill hosting `SavedProfile` switching, saving, new setup, and TOML import/export.
pub(crate) fn preset_pill_popover(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
) -> impl IntoElement {
    let langs = ui_langs();
    let (open, import_open) = (profiles.preset_panel_open, profiles.import_open);
    let active_name = move || {
        toolbar_active_profile_name(
            &profiles.saved.get(),
            &profiles.name.get(),
            &profiles.filter.get(),
            &profiles.bypass.get(),
            &profiles.rules.get(),
            &profiles.upstream.get(),
        )
    };
    let is_active = move || open.get() || active_name().is_some();
    let save_state = computed(move || live_preset_save_state(profiles, draft));
    let is_dirty = move || save_state.with(PresetSaveState::is_dirty);

    ui_popover_with(open, Placement::Bottom, Align::Start, move |next| {
        if next {
            profiles.filter_panel_open.set(false);
            profiles.panel_open.set(false);
        }
    })
    .offset(px(6.0))
    .margin(px(10.0))
    .trigger(preset_trigger_pill(open, is_active, is_dirty, active_name, langs))
    .child(
        ui_col()
            .w(move || px((window().width.0 - 32.0).clamp(520.0, 680.0)))
            .max_w(move || px((window().width.0 - 16.0).max(280.0)))
            .overflow_hidden()
            .child(
                ui_row_between().px_3().py_2().child(
                    text(tr(
                        "预设（保存过滤、当前规则、直通与上游；规则分组全局共享）",
                        "Presets (saves filter, workspace rules, bypass & upstream; groups stay global)",
                    ))
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_secondary()),
                ),
            )
            .child(profile_dock(profiles, draft, import_open, controls)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_indicator_formats_counts_and_groups() {
        assert_eq!(format_rules_indicator(0, 0, Lang::Zh), "");
        assert_eq!(format_rules_indicator(0, 0, Lang::En), "");
        assert_eq!(format_rules_indicator(4, 0, Lang::Zh), "4 条");
        assert_eq!(format_rules_indicator(4, 0, Lang::En), "4");
        assert_eq!(format_rules_indicator(5, 2, Lang::Zh), "5 条 · 2 组");
        assert_eq!(format_rules_indicator(5, 2, Lang::En), "5 · 2g");
        assert_eq!(format_rules_indicator(0, 1, Lang::Zh), "0 条 · 1 组");
        assert_eq!(format_rules_indicator(0, 1, Lang::En), "0 · 1g");
        assert!(
            format_rules_pill_tooltip(1234, 12, true, true, Lang::En)
                .starts_with("1,234 active rules · 12 groups\n")
        );
        assert!(
            format_rules_pill_tooltip(1234, 0, false, true, Lang::Zh)
                .starts_with("规则已暂停（1,234 条规则）\n")
        );
        assert!(format_rules_pill_tooltip(3, 0, true, false, Lang::Zh).contains("断点已暂停"));
    }

    #[test]
    fn count_enabled_rule_groups_ignores_disabled() {
        let groups = vec![
            config::RuleGroup {
                name: "a".into(),
                enabled: true,
                rules: String::new(),
            },
            config::RuleGroup {
                name: "b".into(),
                enabled: false,
                rules: String::new(),
            },
            config::RuleGroup {
                name: "c".into(),
                enabled: true,
                rules: String::new(),
            },
        ];
        assert_eq!(count_enabled_rule_groups(&groups), 2);
    }
}
