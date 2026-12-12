//! Built-in network condition presets (E3), backed by a managed `RuleGroup`
//! using `throttle`, `delay`, and `block` rules.

#[allow(unused_imports)]
use super::*;

/// Name of the managed rule group storing the active network condition preset.
pub(crate) const NETWORK_PRESET_GROUP_NAME: &str = "Network";

/// Built-in network throttling / latency / offline condition presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NetworkPreset {
    None,
    Fast3g,
    Slow3g,
    HighLatency,
    Offline,
}

struct PresetSpec(
    NetworkPreset,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const PRESET_SPECS: &[PresetSpec] = &[
    PresetSpec(
        NetworkPreset::None,
        "network_none",
        "无限制",
        "No throttling",
        "",
        "",
        "恢复正常网络速度",
        "Restore normal network speed",
        "",
    ),
    PresetSpec(
        NetworkPreset::Fast3g,
        "network_3g",
        "3G",
        "3G",
        "3G",
        "3G",
        "下行 96 KB/s · 上行 32 KB/s · +150ms",
        "96 KB/s down · 32 KB/s up · +150ms",
        "throttle * 3g\ndelay * 150ms",
    ),
    PresetSpec(
        NetworkPreset::Slow3g,
        "network_slow_3g",
        "弱网（Slow 3G）",
        "Slow 3G",
        "弱网",
        "Slow 3G",
        "下行 50 KB/s · 上行 20 KB/s · +400ms",
        "50 KB/s down · 20 KB/s up · +400ms",
        "throttle * slow-3g\ndelay * 400ms",
    ),
    PresetSpec(
        NetworkPreset::HighLatency,
        "network_high_latency",
        "高延迟",
        "High latency",
        "高延迟",
        "1.5s",
        "全部请求增加 1500ms 延迟",
        "Add 1500ms delay to all",
        "delay * 1500ms",
    ),
    PresetSpec(
        NetworkPreset::Offline,
        "network_offline",
        "离线",
        "Offline",
        "离线",
        "Offline",
        "断开全部网络连接",
        "Drop all connections",
        "block * drop",
    ),
];

impl NetworkPreset {
    pub(crate) const ALL: &'static [Self] = &[
        Self::None,
        Self::Fast3g,
        Self::Slow3g,
        Self::HighLatency,
        Self::Offline,
    ];

    fn spec(self) -> &'static PresetSpec {
        &PRESET_SPECS[self as usize]
    }

    pub(crate) fn command_id(self) -> &'static str {
        self.spec().1
    }

    pub(crate) fn from_command_id(id: &str) -> Option<Self> {
        PRESET_SPECS.iter().find(|s| s.1 == id).map(|s| s.0)
    }

    pub(crate) fn label(self, lang: Lang) -> &'static str {
        let s = self.spec();
        t(lang, s.2, s.3)
    }

    pub(crate) fn badge_label(self, lang: Lang) -> &'static str {
        let s = self.spec();
        t(lang, s.4, s.5)
    }

    pub(crate) fn description(self, lang: Lang) -> &'static str {
        let s = self.spec();
        t(lang, s.6, s.7)
    }

    pub(crate) fn rules_text(self) -> &'static str {
        self.spec().8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NetworkGroupState {
    None,
    Preset(NetworkPreset),
    Custom,
}

/// Inspects the `Network` group state (`None`, matching built-in `Preset`, or `Custom` tweaked rules).
pub(crate) fn detect_network_group_state(groups: &[config::RuleGroup]) -> NetworkGroupState {
    let Some(group) = groups
        .iter()
        .find(|g| g.name.eq_ignore_ascii_case(NETWORK_PRESET_GROUP_NAME))
    else {
        return NetworkGroupState::None;
    };
    if !group.enabled {
        return NetworkGroupState::None;
    }
    let normalized = normalize_preset_rules(&group.rules);
    if normalized.is_empty() {
        return NetworkGroupState::None;
    }
    NetworkPreset::ALL
        .iter()
        .copied()
        .find(|&p| p != NetworkPreset::None && normalize_preset_rules(p.rules_text()) == normalized)
        .map_or(NetworkGroupState::Custom, NetworkGroupState::Preset)
}

/// Detects which built-in [`NetworkPreset`] is currently active in `groups`.
#[cfg(test)]
pub(crate) fn detect_active_network_preset(groups: &[config::RuleGroup]) -> NetworkPreset {
    match detect_network_group_state(groups) {
        NetworkGroupState::Preset(preset) => preset,
        NetworkGroupState::None | NetworkGroupState::Custom => NetworkPreset::None,
    }
}

fn normalize_preset_rules(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Returns a new rule-groups list with `preset` applied to the managed `Network` group.
pub(crate) fn apply_network_preset_to_groups(
    groups: &[config::RuleGroup],
    preset: NetworkPreset,
) -> Vec<config::RuleGroup> {
    if preset != NetworkPreset::None {
        return config::upsert_rule_group(
            groups,
            NETWORK_PRESET_GROUP_NAME,
            preset.rules_text(),
            true,
        );
    }
    let is_custom = matches!(
        detect_network_group_state(groups),
        NetworkGroupState::Custom
    );
    let kept: Vec<config::RuleGroup> = groups
        .iter()
        .filter_map(|g| {
            let matches = g.name.eq_ignore_ascii_case(NETWORK_PRESET_GROUP_NAME);
            if matches && !is_custom {
                return None;
            }
            let mut copy = g.clone();
            if matches {
                copy.enabled = false;
            }
            Some(copy)
        })
        .collect();
    config::sanitize_rule_groups(kept)
}

/// Applies `preset` to the live `Hub`, reactive UI signals, and persisted `config.toml`.
pub(crate) fn apply_network_preset(
    profiles: ProfileSignals,
    controls: &Controls,
    preset: NetworkPreset,
) {
    let existing = profiles.rule_groups.get_untracked();
    let has_group = existing
        .iter()
        .any(|g| g.name.eq_ignore_ascii_case(NETWORK_PRESET_GROUP_NAME));
    if preset != NetworkPreset::None && !has_group && existing.len() >= config::RULE_GROUP_CAP {
        set_status(
            controls,
            StatusMsg::RuleGroupLimitReached(config::RULE_GROUP_CAP),
        );
        return;
    }
    let was_custom = preset == NetworkPreset::None
        && matches!(
            detect_network_group_state(&existing),
            NetworkGroupState::Custom
        );
    let next = apply_network_preset_to_groups(&existing, preset);
    if preset == NetworkPreset::None
        && !was_custom
        && profiles.editing_group.with_untracked(|g| {
            g.as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(NETWORK_PRESET_GROUP_NAME))
        })
    {
        profiles.editing_group.set(None);
    }
    profiles.rule_groups.set(next.clone());
    controls.hub.set_rule_groups(&next);
    let re_enabled = preset != NetworkPreset::None && !profiles.rules_on.get_untracked();
    if re_enabled {
        profiles.rules_on.set(true);
        controls.hub.set_rules_enabled(true);
    }
    ui_save_pref(controls, PrefName::Rules, |cfg| {
        cfg.rule_groups = next;
        if re_enabled {
            cfg.rules_enabled = true;
        }
    });
    let lang = use_context::<Signal<Option<Lang>>>()
        .map(ui_lang)
        .unwrap_or_else(|| load_lang_pref().unwrap_or(Lang::En));
    set_status(
        controls,
        if preset == NetworkPreset::None {
            StatusMsg::NetworkPresetCleared {
                kept_custom: was_custom,
            }
        } else {
            StatusMsg::NetworkPresetApplied {
                name: preset.label(lang).to_string(),
                re_enabled,
            }
        },
    );
}

/// Toolbar network condition preset switcher popover (`3G` / `Slow 3G` / `High latency` / `Offline`).
pub(crate) fn active_preset_from_state(state: NetworkGroupState) -> Option<NetworkPreset> {
    match state {
        NetworkGroupState::Preset(p) => Some(p),
        NetworkGroupState::None => Some(NetworkPreset::None),
        NetworkGroupState::Custom => None,
    }
}

fn footer_network_preset_trigger(
    group_state: Memo<NetworkGroupState>,
    open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> View {
    let is_throttled = move || !matches!(group_state.get(), NetworkGroupState::None);
    let fg = move || {
        ui_pick(
            is_throttled(),
            status_warn_fg(),
            ui_pick(open.get(), accent_blue_text(), fg_muted()),
        )
    };
    footer_warn_trigger_pill(is_throttled, move || open.get())
        .label(tr("网络条件预设", "Network conditions"))
        .tooltip(label_tip_unless(
            open,
            "网络条件预设（3G / 弱网 / 高延迟 / 离线）",
            "Network conditions (3G / Slow 3G / High latency / Offline)",
        ))
        .child(glyph_px(
            ControlSize::Xs.icon_size(),
            || Glyph::Gauge,
            move || color(fg()),
        ))
        .child(
            text(move || -> SharedString {
                let lang = ui_lang(langs);
                match group_state.get() {
                    NetworkGroupState::Preset(p) => p.badge_label(lang).into(),
                    NetworkGroupState::Custom => t(lang, "自定义", "Custom").into(),
                    NetworkGroupState::None => t(lang, "弱网", "Network").into(),
                }
            })
            .number_of_lines(1)
            .text_size(move || scaled_px(TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .style_with(move |s| {
                if is_throttled() {
                    s.font_weight(FontWeight::SEMIBOLD)
                } else {
                    s
                }
            })
            .text_color(fg),
        )
}

fn network_preset_trigger(
    group_state: Memo<NetworkGroupState>,
    open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> View {
    let is_throttled = move || !matches!(group_state.get(), NetworkGroupState::None);
    let fg = move || {
        ui_pick(
            is_throttled(),
            status_warn_fg(),
            ui_pick(open.get(), accent_blue_text(), fg_muted()),
        )
    };
    ui_toolbar_trigger(move || open.get() || is_throttled())
        .h(move || scaled_chrome_px(CONTROL_H))
        .gap_1()
        .border_color(move || {
            ui_pick(
                is_throttled(),
                status_warn_fg(),
                ui_pick(open.get(), accent_blue_border(), AdaptiveColor::TRANSPARENT),
            )
        })
        .bg(move || {
            ui_pick(
                is_throttled(),
                status_warn_bg(),
                ui_pick(open.get(), accent_blue_soft(), AdaptiveColor::TRANSPARENT),
            )
        })
        .hover(move |s| {
            s.bg(move || {
                ui_pick(
                    is_throttled(),
                    status_warn_bg_hover(),
                    ui_pick(open.get(), accent_blue_soft_hover(), bg_control_hover()),
                )
            })
        })
        .label(tr("网络条件预设", "Network conditions"))
        .tooltip(label_tip_unless(
            open,
            "网络条件预设（3G / 弱网 / 高延迟 / 离线）",
            "Network conditions (3G / Slow 3G / High latency / Offline)",
        ))
        .child(glyph_px(
            ControlSize::Sm.icon_size(),
            || Glyph::Gauge,
            move || color(fg()),
        ))
        .child(when(is_throttled, move || {
            text(move || -> SharedString {
                let lang = ui_lang(langs);
                match group_state.get() {
                    NetworkGroupState::Preset(p) => p.badge_label(lang).into(),
                    NetworkGroupState::Custom => t(lang, "自定义", "Custom").into(),
                    NetworkGroupState::None => SharedString::default(),
                }
            })
            .number_of_lines(1)
            .text_size(move || scaled_px(TEXT_SM))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(status_warn_fg())
        }))
}

fn build_network_preset_popover(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    placement: Placement,
    in_footer: bool,
) -> impl IntoElement {
    let open = signal(false);
    let langs = ui_langs();
    let group_state = computed(move || {
        if !profiles.rules_on.get() {
            return NetworkGroupState::None;
        }
        profiles
            .rule_groups
            .with(|groups| detect_network_group_state(groups))
    });
    let active_preset = computed(move || active_preset_from_state(group_state.get()));
    let trigger = if in_footer {
        footer_network_preset_trigger(group_state, open, langs)
    } else {
        network_preset_trigger(group_state, open, langs)
    };

    ui_popover_with(open, placement, Align::End, move |next| {
        if next {
            profiles.filter_panel_open.set(false);
            profiles.panel_open.set(false);
            profiles.preset_panel_open.set(false);
        }
    })
    .trigger(trigger)
    .child(network_preset_menu(
        profiles,
        controls,
        active_preset,
        group_state,
        open,
        langs,
    ))
}

pub(crate) fn toolbar_network_preset_popover(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    build_network_preset_popover(profiles, controls, Placement::Bottom, false)
}

/// Active-only warning chip shown inside the toolbar center island while throttling/offline rules are active.
pub(crate) fn toolbar_active_network_alert(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let is_throttled = computed(move || {
        profiles.rules_on.get()
            && profiles
                .rule_groups
                .with(|g| !matches!(detect_network_group_state(g), NetworkGroupState::None))
    });
    when(
        move || is_throttled.get(),
        move || toolbar_network_preset_popover(profiles, controls.clone()),
    )
}

/// Always-accessible network condition preset popover mounted in the workspace footer.
pub(crate) fn footer_network_preset_popover(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    build_network_preset_popover(profiles, controls, Placement::Top, true)
}

fn network_preset_row(
    preset: NetworkPreset,
    profiles: ProfileSignals,
    controls: &Arc<Controls>,
    active_preset: Memo<Option<NetworkPreset>>,
    open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let ctrl = controls.clone();
    let is_sel = move || active_preset.get() == Some(preset);
    menu_item()
        .w_full()
        .px_2()
        .py_1p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .flex_row()
        .items_center()
        .transition_colors()
        .duration(move || motion_ms(MOTION_FAST_MS))
        .bg(move || ui_pick(is_sel(), accent_blue_soft(), AdaptiveColor::TRANSPARENT))
        .hover(move |s| {
            s.bg(move || ui_pick(is_sel(), accent_blue_soft_hover(), bg_control_hover()))
        })
        .on_select(move || {
            open.set(false);
            apply_network_preset(profiles, &ctrl, preset);
        })
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_0p5()
                .child(
                    ui_sm_text(move || SharedString::from(preset.label(ui_lang(langs))))
                        .text_color(move || ui_pick(is_sel(), accent_blue_text(), fg_primary())),
                )
                .child(
                    ui_muted_xs(move || SharedString::from(preset.description(ui_lang(langs))))
                        .number_of_lines(1),
                ),
        )
        .child(when(is_sel, move || {
            glyph_px(
                ControlSize::Xs.icon_size(),
                || Glyph::Check,
                || color(accent_blue_text()),
            )
        }))
}

fn network_preset_menu(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
    active_preset: Memo<Option<NetworkPreset>>,
    group_state: Memo<NetworkGroupState>,
    open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let menu = view()
        .w(px(236.0))
        .p_1p5()
        .gap_0p5()
        .flex_col()
        .child(ui_menu_group_label("网络条件预设", "Network Conditions"))
        .child(when(
            move || group_state.get() == NetworkGroupState::Custom,
            move || {
                ui_banner(
                    BadgeTone::Warn,
                    ui_banner_text(
                        BadgeTone::Warn,
                        tr("当前使用自定义网络规则", "Custom network rules active"),
                    ),
                )
                .mx_1()
                .mb_1()
                .px_2()
                .py_1()
            },
        ));
    NetworkPreset::ALL.iter().copied().fold(menu, |m, preset| {
        m.child(network_preset_row(
            preset,
            profiles,
            &controls,
            active_preset,
            open,
            langs,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_network_presets_parse_cleanly_into_expected_rules() {
        for &preset in NetworkPreset::ALL {
            let text = preset.rules_text();
            let invalid = crate::rules::invalid_rule_lines(text);
            assert!(
                invalid.is_empty(),
                "preset {:?} had invalid rule lines {:?}",
                preset,
                invalid
            );
            let parsed = crate::rules::parse_rules(text);
            match preset {
                NetworkPreset::None => assert!(parsed.is_empty()),
                NetworkPreset::Fast3g | NetworkPreset::Slow3g => {
                    assert_eq!(parsed.len(), 2);
                    assert!(matches!(parsed[0], crate::rules::Rule::Throttle { .. }));
                    assert!(matches!(parsed[1], crate::rules::Rule::Delay { .. }));
                }
                NetworkPreset::HighLatency => {
                    assert_eq!(parsed.len(), 1);
                    assert!(matches!(parsed[0], crate::rules::Rule::Delay { .. }));
                }
                NetworkPreset::Offline => {
                    assert_eq!(parsed.len(), 1);
                    assert!(matches!(
                        parsed[0],
                        crate::rules::Rule::Block {
                            drop_conn: true,
                            ..
                        }
                    ));
                }
            }
        }
    }

    #[test]
    fn apply_and_detect_network_presets_roundtrip_and_preserve_user_groups() {
        let user_group = config::RuleGroup {
            name: "Dev API".into(),
            enabled: true,
            rules: "cors *".into(),
        };
        let initial = vec![user_group.clone()];
        assert_eq!(detect_active_network_preset(&initial), NetworkPreset::None);

        for &preset in &[
            NetworkPreset::Fast3g,
            NetworkPreset::Slow3g,
            NetworkPreset::HighLatency,
            NetworkPreset::Offline,
        ] {
            let updated = apply_network_preset_to_groups(&initial, preset);
            assert_eq!(detect_active_network_preset(&updated), preset);
            assert!(
                updated
                    .iter()
                    .any(|g| g.name == "Dev API" && g.rules == "cors *"),
                "unrelated user group must be preserved"
            );
            let cleared = apply_network_preset_to_groups(&updated, NetworkPreset::None);
            assert_eq!(detect_active_network_preset(&cleared), NetworkPreset::None);
            assert_eq!(cleared, initial);
        }
    }

    #[test]
    fn disabled_network_group_reports_none() {
        let groups = vec![config::RuleGroup {
            name: NETWORK_PRESET_GROUP_NAME.into(),
            enabled: false,
            rules: NetworkPreset::Slow3g.rules_text().into(),
        }];
        assert_eq!(detect_active_network_preset(&groups), NetworkPreset::None);
    }

    #[test]
    fn command_ids_roundtrip_for_every_preset() {
        for &preset in NetworkPreset::ALL {
            assert_eq!(
                NetworkPreset::from_command_id(preset.command_id()),
                Some(preset)
            );
        }
        assert_eq!(NetworkPreset::from_command_id("unknown"), None);
    }

    #[test]
    fn custom_network_group_never_selects_no_throttling() {
        assert_eq!(
            active_preset_from_state(NetworkGroupState::None),
            Some(NetworkPreset::None)
        );
        assert_eq!(
            active_preset_from_state(NetworkGroupState::Preset(NetworkPreset::Slow3g)),
            Some(NetworkPreset::Slow3g)
        );
        assert_eq!(active_preset_from_state(NetworkGroupState::Custom), None);
    }
}
