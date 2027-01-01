#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct QuickRuleModeSignals {
    /// Kinds `0` (Replace), `6` (Header), `11` (Json): `false` = Req, `true` = Res.
    pub(crate) req_res: Signal<bool>,
    /// Kind `2` (Local): `false` = Local, `true` = Fallback.
    pub(crate) local_fallback: Signal<bool>,
    /// Kind `3` (Delay): `false` = Req, `true` = Res.
    pub(crate) delay_res: Signal<bool>,
    /// Kind `10` (Cert): `false` = MITM, `true` = mTLS.
    pub(crate) mitm_mtls: Signal<bool>,
    /// Kind `13` (Block): `false` = Status, `true` = Drop.
    pub(crate) status_drop: Signal<bool>,
    /// Kind `18` (ReplayHar): `false` = Strict 404, `true` = Fallback.
    pub(crate) replay_fallback: Signal<bool>,
}

impl QuickRuleModeSignals {
    pub(crate) fn new() -> Self {
        Self {
            req_res: signal(true),
            local_fallback: signal(false),
            delay_res: signal(false),
            mitm_mtls: signal(false),
            status_drop: signal(false),
            replay_fallback: signal(false),
        }
    }

    pub(crate) fn reset(self) {
        self.req_res.set(true);
        self.local_fallback.set(false);
        self.delay_res.set(false);
        self.mitm_mtls.set(false);
        self.status_drop.set(false);
        self.replay_fallback.set(false);
    }

    pub(crate) fn signal_for(self, kind: u8) -> Signal<bool> {
        match kind % 19 {
            2 => self.local_fallback,
            3 => self.delay_res,
            10 => self.mitm_mtls,
            13 => self.status_drop,
            18 => self.replay_fallback,
            _ => self.req_res,
        }
    }

    pub(crate) fn mode_for(self, kind: u8) -> bool {
        self.signal_for(kind).get()
    }
}

/// Filters `from` and `to` down to the inputs actually rendered for `(kind, mode)`,
/// so hidden leftover text from another rule tab cannot mutate `ready_to_add` or `draft_rules`.
pub(crate) fn effective_quick_inputs<'a>(
    kind: u8,
    mode: bool,
    from: &'a str,
    to: &'a str,
) -> (&'a str, &'a str) {
    let k = kind % 19;
    let from_used = !matches!(k, 8 | 12) && !(k == 13 && mode);
    let to_used = matches!(k, 0 | 2 | 4 | 5 | 6 | 7 | 9 | 10 | 11 | 14 | 15 | 17);
    (
        if from_used { from } else { "" },
        if to_used { to } else { "" },
    )
}

pub(crate) fn effective_quick_path(kind: u8, path: &str) -> &str {
    if matches!(kind % 19, 10 | 14) {
        ""
    } else {
        path
    }
}

pub(crate) fn effective_quick_op(kind: u8, op: &str) -> &str {
    if quick_kind(kind).supports_graphql_op() {
        op
    } else {
        ""
    }
}

pub(crate) fn kind_shows_body_cond_chip(kind: u8) -> bool {
    matches!(
        kind % 19,
        0 | 1 | 2 | 3 | 6 | 7 | 11 | 12 | 13 | 15 | 16 | 18
    )
}

pub(crate) fn effective_quick_req_cond<'a>(
    kind: u8,
    req_body: &'a str,
    req_header: &'a str,
) -> (&'a str, &'a str) {
    if matches!(
        kind % 19,
        0 | 1 | 2 | 3 | 5 | 6 | 7 | 11 | 12 | 13 | 15 | 16 | 18
    ) {
        (req_body, req_header)
    } else {
        ("", "")
    }
}

pub(crate) fn clear_working_setup_config(config: &mut config::Config) {
    config.active_profile.clear();
    config.filter.clear();
    config.bypass_hosts.clear();
    config.rules.clear();
    config.upstream_proxy.clear();
    config.rules_enabled = true;
    config.breaks_enabled = true;
    config.show_tunnel_failures = false;
}

fn reset_working_profile_state(profiles: ProfileSignals, controls: &Controls) {
    profiles.name.set(String::new());
    profiles.filter.set(String::new());
    profiles.filter_enabled.set(true);
    profiles.bypass.set(String::new());
    profiles.rules.set(String::new());
    profiles.upstream.set(String::new());
    profiles.rules_on.set(true);
    profiles.breaks_on.set(true);
    profiles.show_tunnels.set(false);
    controls.hub.set_bypass("");
    controls.hub.set_rules("");
    controls.hub.set_upstream("");
    controls.hub.set_rules_enabled(true);
    controls.hub.set_breaks_enabled(true);
    controls.hub.set_show_tunnel_failures(false);
    save_config_or_notify(controls, PrefName::Profiles, clear_working_setup_config);
}

pub(crate) fn deselect_active_profile(profiles: ProfileSignals, controls: &Controls) {
    record_profile_history(
        &profiles.name.get(),
        &profiles.filter.get(),
        &profiles.bypass.get(),
        &profiles.rules.get(),
        &profiles.upstream.get(),
        profiles.rules_on.get(),
        profiles.breaks_on.get(),
        profiles.show_tunnels.get(),
        profiles.history,
    );
    profiles
        .deselect_rev
        .update(|rev| *rev = rev.wrapping_add(1));
    reset_working_profile_state(profiles, controls);
}

pub(crate) fn blank_working_setup(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    controls: &Controls,
) {
    profiles.editing_group.set(None);
    profiles.focused_rule_line.set(None);
    clear_quick_draft(draft);
    reset_working_profile_state(profiles, controls);
}

#[cfg(test)]
pub(crate) const SAVED_FILTER_CAP: usize = 16;

#[cfg(test)]
pub(crate) fn split_saved_filter(entry: &str) -> (&str, &str) {
    match entry.split_once('\t') {
        Some((name, expr)) => (name.trim(), expr.trim()),
        None => ("", entry.trim()),
    }
}

#[cfg(test)]
pub(crate) fn format_saved_filter(name: &str, expr: &str) -> String {
    let name = name.trim().replace('\t', " ");
    let name = name.trim();
    let expr = expr.trim();
    if name.is_empty() {
        expr.to_string()
    } else {
        format!("{name}\t{expr}")
    }
}

#[cfg(test)]
pub(crate) fn push_saved_filter_named(saved: &[String], name: &str, current: &str) -> Vec<String> {
    let expr = current.trim();
    if expr.is_empty() {
        return saved.to_vec();
    }
    let clean_name = name.trim().replace('\t', " ");
    let clean_name = clean_name.trim();
    let mut next: Vec<String> = saved
        .iter()
        .filter(|item| {
            let (existing_name, existing_expr) = split_saved_filter(item);
            existing_expr != expr
                && (clean_name.is_empty() || !existing_name.eq_ignore_ascii_case(clean_name))
        })
        .cloned()
        .collect();
    next.insert(0, format_saved_filter(clean_name, expr));
    next.truncate(SAVED_FILTER_CAP);
    next
}

#[cfg(test)]
pub(crate) fn push_saved_filter(saved: &[String], current: &str) -> Vec<String> {
    push_saved_filter_named(saved, "", current)
}

pub(crate) fn rule_preset_preview(rules: &str) -> String {
    let first = rules
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or("");
    let count = crate::rules::parse_rules(rules).len();
    if count > 1 {
        format!("({count}) {first}")
    } else {
        first.to_string()
    }
}

#[cfg(test)]
pub(crate) fn push_saved_rule(
    saved: &[config::SavedRuleSet],
    name: &str,
    rules: &str,
) -> Vec<config::SavedRuleSet> {
    let rules = rules.trim();
    if rules.is_empty() {
        return saved.to_vec();
    }
    let name = name.trim();
    let resolved_name = if name.is_empty() {
        rules
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .unwrap_or("规则")
            .chars()
            .take(28)
            .collect::<String>()
    } else {
        name.to_string()
    };
    let mut next: Vec<config::SavedRuleSet> = saved
        .iter()
        .filter(|item| {
            item.rules.trim() != rules && !item.name.eq_ignore_ascii_case(&resolved_name)
        })
        .cloned()
        .collect();
    next.insert(
        0,
        config::SavedRuleSet {
            name: resolved_name,
            rules: rules.to_string(),
        },
    );
    next.truncate(SAVED_RULE_CAP);
    next
}

pub(crate) fn profile_preview(profile: &config::SavedProfile) -> String {
    let mut parts = Vec::new();
    let filter = profile.filter.trim();
    if !filter.is_empty() {
        parts.push(filter.to_string());
    }
    let rules = rule_preset_preview(&profile.rules);
    if !rules.is_empty() {
        parts.push(rules);
    }
    let bypass = profile.bypass_hosts.trim();
    if !bypass.is_empty() {
        parts.push(bypass.to_string());
    }
    let upstream = profile.upstream_proxy.trim();
    if !upstream.is_empty() {
        parts.push(upstream.to_string());
    }
    parts.join(" · ")
}

fn write_active_profile_to_config(config: &mut config::Config, entry: config::SavedProfile) {
    config.active_profile = entry.name;
    config.filter = entry.filter;
    config.bypass_hosts = entry.bypass_hosts;
    config.rules = entry.rules;
    config.upstream_proxy = entry.upstream_proxy;
    config.rules_enabled = entry.rules_enabled;
    config.breaks_enabled = entry.breaks_enabled;
    config.show_tunnel_failures = entry.show_tunnel_failures;
}

fn record_saved_entry_history(
    entry: &config::SavedProfile,
    history: Signal<Vec<config::SavedProfile>>,
) {
    record_profile_history(
        &entry.name,
        &entry.filter,
        &entry.bypass_hosts,
        &entry.rules,
        &entry.upstream_proxy,
        entry.rules_enabled,
        entry.breaks_enabled,
        entry.show_tunnel_failures,
        history,
    );
}

fn persist_saved_profile_config(
    persisted_rules: String,
    saved_entry: Option<config::SavedProfile>,
    next: Vec<config::SavedProfile>,
    changed: bool,
) -> std::io::Result<()> {
    if let Some(entry) = saved_entry {
        save_config(move |config| {
            config.saved_profiles = next;
            write_active_profile_to_config(config, entry);
        })
    } else if changed {
        save_config(move |config| {
            config.rules = persisted_rules;
            config.saved_profiles = next;
        })
    } else {
        save_config(move |config| config.rules = persisted_rules)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn store_saved_profile(
    name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
    saved: Signal<Vec<config::SavedProfile>>,
    history: Signal<Vec<config::SavedProfile>>,
) -> std::io::Result<()> {
    let resolved_name = resolve_profile_name(name, filter.trim(), rules.trim());
    if let Some(old) = saved
        .get()
        .into_iter()
        .find(|item| item.name.eq_ignore_ascii_case(&resolved_name))
    {
        record_saved_entry_history(&old, history);
    }
    record_profile_history(
        &resolved_name,
        filter,
        bypass,
        rules,
        upstream,
        rules_enabled,
        breaks_enabled,
        show_tunnel_failures,
        history,
    );
    let next = push_saved_profile(
        &saved.get(),
        name,
        filter,
        bypass,
        rules,
        upstream,
        rules_enabled,
        breaks_enabled,
        show_tunnel_failures,
    );
    let saved_entry = next
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(&resolved_name))
        .cloned();
    let changed = next != saved.get();
    if changed {
        saved.set(next.clone());
    }
    persist_saved_profile_config(rules.to_string(), saved_entry, next, changed)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_profile_history(
    name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
    history: Signal<Vec<config::SavedProfile>>,
) {
    let next = push_profile_history(
        &history.get(),
        name,
        filter,
        bypass,
        rules,
        upstream,
        rules_enabled,
        breaks_enabled,
        show_tunnel_failures,
    );
    if next == history.get() {
        return;
    }
    history.set(next.clone());
    let _ = save_config(|config| config.profile_history = next);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn push_profile_history(
    history: &[config::SavedProfile],
    name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
) -> Vec<config::SavedProfile> {
    let filter = filter.trim();
    let bypass = bypass.trim();
    let rules = rules.trim();
    let upstream = upstream.trim();
    if filter.is_empty() && bypass.is_empty() && rules.is_empty() && upstream.is_empty() {
        return history.to_vec();
    }
    let resolved_name = resolve_profile_name(name, filter, rules);
    let candidate = config::SavedProfile {
        name: resolved_name,
        filter: filter.to_string(),
        bypass_hosts: bypass.to_string(),
        rules: rules.to_string(),
        upstream_proxy: upstream.to_string(),
        rules_enabled,
        breaks_enabled,
        show_tunnel_failures,
    };
    let mut next: Vec<config::SavedProfile> = history
        .iter()
        .filter(|item| !config::same_profile_content(item, &candidate))
        .cloned()
        .collect();
    next.insert(0, candidate);
    next.truncate(config::PROFILE_HISTORY_CAP);
    next
}

pub(crate) fn apply_saved_profile(
    profile: &config::SavedProfile,
    filter: Signal<String>,
    bypass: Signal<String>,
    rules: Signal<String>,
    upstream: Signal<String>,
    rules_on: Signal<bool>,
    breaks_on: Signal<bool>,
    tunnels: Signal<bool>,
    controls: &Controls,
) -> bool {
    filter.set(profile.filter.clone());
    bypass.set(profile.bypass_hosts.clone());
    rules.set(profile.rules.clone());
    upstream.set(profile.upstream_proxy.clone());
    rules_on.set(profile.rules_enabled);
    breaks_on.set(profile.breaks_enabled);
    tunnels.set(profile.show_tunnel_failures);
    controls.hub.set_bypass(&profile.bypass_hosts);
    controls.hub.set_rules(&profile.rules);
    controls.hub.set_upstream(&profile.upstream_proxy);
    controls.hub.set_rules_enabled(profile.rules_enabled);
    controls.hub.set_breaks_enabled(profile.breaks_enabled);
    controls
        .hub
        .set_show_tunnel_failures(profile.show_tunnel_failures);
    let profile = profile.clone();
    save_config_or_notify(controls, PrefName::Profiles, move |config| {
        write_active_profile_to_config(config, profile);
    })
}

pub(crate) fn drop_saved_profile(
    target: &config::SavedProfile,
    rule_name: Signal<String>,
    saved: Signal<Vec<config::SavedProfile>>,
    history: Signal<Vec<config::SavedProfile>>,
    controls: &Controls,
) {
    record_saved_entry_history(target, history);
    if rule_name.get().trim().eq_ignore_ascii_case(&target.name) {
        rule_name.set(String::new());
    }
    let next: Vec<config::SavedProfile> = saved
        .get()
        .into_iter()
        .filter(|item| item != target)
        .collect();
    saved.set(next.clone());
    let removed_name = target.name.clone();
    save_config_or_notify(controls, PrefName::Profiles, move |config| {
        if config
            .active_profile
            .trim()
            .eq_ignore_ascii_case(&removed_name)
        {
            config.active_profile.clear();
        }
        config.saved_profiles = next;
    });
}

/// Rules after 保存 commits a filled add-rule row. An empty row stays out,
/// so it cannot turn into a global `*`.
#[cfg(test)]
pub(crate) fn draft_rules(
    rules: &str,
    host: &str,
    path: &str,
    from: &str,
    to: &str,
    response: bool,
    kind: u8,
) -> String {
    draft_rules_with_op(rules, host, path, "", from, to, response, kind)
}

#[cfg(test)]
pub(crate) fn draft_rules_with_op(
    rules: &str,
    host: &str,
    path: &str,
    op: &str,
    from: &str,
    to: &str,
    response: bool,
    kind: u8,
) -> String {
    let (from, to) = effective_quick_inputs(kind, response, from, to);
    let path = effective_quick_path(kind, path);
    let op = effective_quick_op(kind, op);
    let touched = !host.trim().is_empty()
        || !path.trim().is_empty()
        || !op.trim().is_empty()
        || !from.trim().is_empty()
        || !to.trim().is_empty();
    if !touched {
        return rules.to_string();
    }
    let combined = crate::rules::combine_rule_pattern(host, path);
    if op.trim().is_empty() {
        crate::rules::append_quick_rule(rules, quick_kind(kind), &combined, response, from, to)
            .unwrap_or_else(|| rules.to_string())
    } else {
        crate::rules::append_quick_rule_with_op(
            rules,
            quick_kind(kind),
            &combined,
            response,
            from,
            to,
            op,
        )
        .unwrap_or_else(|| rules.to_string())
    }
}

/// Builds effective rules text by appending the current Quick Add Rule draft signals to `base`.
pub(crate) fn draft_rules_from_signals(
    base: &str,
    draft: QuickRuleDraftSignals,
    tracked: bool,
) -> String {
    let read = |sig: Signal<String>| {
        if tracked {
            sig.get()
        } else {
            sig.get_untracked()
        }
    };
    let kind = if tracked {
        draft.kind.get()
    } else {
        draft.kind.get_untracked()
    };
    let response = if tracked {
        draft.modes.mode_for(kind)
    } else {
        draft.modes.signal_for(kind).get_untracked()
    };
    let host = read(draft.host);
    let path = read(draft.path);
    let op = read(draft.op);
    let req_body = read(draft.req_body);
    let req_header = read(draft.req_header);
    let from = read(draft.from);
    let to = read(draft.to);
    let (from, to) = effective_quick_inputs(kind, response, &from, &to);
    let path = effective_quick_path(kind, &path);
    let op = effective_quick_op(kind, &op);
    let (req_body, req_header) = effective_quick_req_cond(kind, &req_body, &req_header);
    let touched = !host.trim().is_empty()
        || !path.trim().is_empty()
        || !op.trim().is_empty()
        || !req_body.trim().is_empty()
        || !req_header.trim().is_empty()
        || !from.trim().is_empty()
        || !to.trim().is_empty();
    if !touched {
        return base.to_string();
    }
    let combined = crate::rules::combine_rule_pattern(&host, path);
    crate::rules::append_quick_rule_with_cond(
        base,
        quick_kind(kind),
        &combined,
        response,
        from,
        to,
        crate::rules::QuickRuleExtra {
            op,
            req_body,
            req_header,
        },
    )
    .unwrap_or_else(|| base.to_string())
}

pub(crate) fn resolve_profile_name(name: &str, filter: &str, rules: &str) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    if !filter.is_empty() {
        return filter.chars().take(28).collect();
    }
    let lang = use_context::<Signal<Option<Lang>>>()
        .map(ui_lang)
        .unwrap_or_else(|| load_lang_pref().unwrap_or_else(|| lang_from_tag(locale().as_str())));
    let fallback = t(lang, "配置", "Profile");
    if !rules.is_empty() {
        return rules
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .unwrap_or(fallback)
            .chars()
            .take(28)
            .collect();
    }
    fallback.to_string()
}

fn profile_snapshot_differs(
    saved: &[config::SavedProfile],
    name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
) -> bool {
    let filter = filter.trim();
    let bypass = bypass.trim();
    let rules = rules.trim();
    let upstream = upstream.trim();
    if filter.is_empty() && bypass.is_empty() && rules.is_empty() && upstream.is_empty() {
        return false;
    }
    let resolved = resolve_profile_name(name, filter, rules);
    let Some(preset) = saved
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(&resolved))
    else {
        return true;
    };
    preset.name != resolved
        || preset.filter.trim() != filter
        || preset.bypass_hosts.trim() != bypass
        || preset.rules.trim() != rules
        || preset.upstream_proxy.trim() != upstream
        || preset.rules_enabled != rules_enabled
        || preset.breaks_enabled != breaks_enabled
        || preset.show_tunnel_failures != show_tunnel_failures
}

/// True when 保存 would store a different snapshot. The open setup is the
/// saved profile with the same name; an unchanged one stays disabled.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn profile_save_ready(
    saved: &[config::SavedProfile],
    name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
    draft_host: &str,
    draft_path: &str,
    draft_op: &str,
    draft_from: &str,
    draft_to: &str,
    draft_response: bool,
    draft_kind: u8,
) -> bool {
    let rules = draft_rules_with_op(
        rules,
        draft_host,
        draft_path,
        draft_op,
        draft_from,
        draft_to,
        draft_response,
        draft_kind,
    );
    profile_snapshot_differs(
        saved,
        name,
        filter,
        bypass,
        &rules,
        upstream,
        rules_enabled,
        breaks_enabled,
        show_tunnel_failures,
    )
}

pub(crate) fn profile_save_ready_for_draft(
    saved: &[config::SavedProfile],
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
) -> bool {
    let rules = draft_rules_from_signals(&profiles.rules.get(), draft, true);
    profile_snapshot_differs(
        saved,
        &profiles.name.get(),
        &profiles.filter.get(),
        &profiles.bypass.get(),
        &rules,
        &profiles.upstream.get(),
        profiles.rules_on.get(),
        profiles.breaks_on.get(),
        profiles.show_tunnels.get(),
    )
}

pub(crate) fn push_saved_profile(
    saved: &[config::SavedProfile],
    name: &str,
    filter: &str,
    bypass: &str,
    rules: &str,
    upstream: &str,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
) -> Vec<config::SavedProfile> {
    let filter = filter.trim();
    let bypass = bypass.trim();
    let rules = rules.trim();
    let upstream = upstream.trim();
    if filter.is_empty() && bypass.is_empty() && rules.is_empty() && upstream.is_empty() {
        return saved.to_vec();
    }
    let resolved_name = resolve_profile_name(name, filter, rules);
    let mut next: Vec<config::SavedProfile> = saved
        .iter()
        .filter(|item| !item.name.eq_ignore_ascii_case(&resolved_name))
        .cloned()
        .collect();
    next.insert(
        0,
        config::SavedProfile {
            name: resolved_name,
            filter: filter.to_string(),
            bypass_hosts: bypass.to_string(),
            rules: rules.to_string(),
            upstream_proxy: upstream.to_string(),
            rules_enabled,
            breaks_enabled,
            show_tunnel_failures,
        },
    );
    next.truncate(SAVED_RULE_CAP);
    next
}

pub(crate) const SIDEBAR_WIDTH_DEFAULT: f32 = config::SIDEBAR_WIDTH_DEFAULT as f32;
pub(crate) const SIDEBAR_WIDTH_MIN: f32 = config::SIDEBAR_WIDTH_MIN as f32;
pub(crate) const SIDEBAR_WIDTH_MAX: f32 = config::SIDEBAR_WIDTH_MAX as f32;

pub(crate) fn clamp_sidebar_px(width: f32) -> f32 {
    if width.is_finite() && width > 0.0 {
        width.round().clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX)
    } else {
        SIDEBAR_WIDTH_DEFAULT
    }
}

pub(crate) const SIDEBAR_AUTO_COLLAPSE_PX: f32 = 880.0;

pub(crate) fn sidebar_effectively_collapsed(collapsed: bool, window_w: f32) -> bool {
    collapsed || (window_w.is_finite() && window_w > 0.0 && window_w < SIDEBAR_AUTO_COLLAPSE_PX)
}

pub(crate) fn effective_sidebar_px(
    layout_mode: config::LayoutMode,
    sidebar_w: f32,
    collapsed: bool,
) -> f32 {
    if layout_mode == config::LayoutMode::TopBottom || collapsed {
        0.0
    } else {
        clamp_sidebar_px(sidebar_w)
    }
}

pub(crate) fn clamp_list_px(width: f32) -> f32 {
    let rounded = if width.is_finite() && width > 0.0 {
        width.round().min(u32::MAX as f32) as u32
    } else {
        0
    };
    config::clamp_list_width(rounded) as f32
}

pub(crate) fn clamp_list_px_for_layout(
    width: f32,
    window_w: f32,
    layout_mode: config::LayoutMode,
    sidebar_px: f32,
) -> f32 {
    let base = clamp_list_px(width);
    if window_w.is_finite() && window_w > 0.0 {
        let reserve = if layout_mode == config::LayoutMode::Split && sidebar_px > 0.0 {
            sidebar_px + 406.0
        } else {
            340.0
        };
        let max_for_win = (window_w - reserve)
            .round()
            .clamp(config::LIST_WIDTH_MIN as f32, config::LIST_WIDTH_MAX as f32);
        base.min(max_for_win)
    } else {
        base
    }
}

#[cfg(test)]
pub(crate) fn clamp_list_px_for_window(width: f32, window_w: f32) -> f32 {
    clamp_list_px_for_layout(width, window_w, config::LayoutMode::Split, 0.0)
}

pub(crate) fn clamp_list_height(height: f32) -> f32 {
    let rounded = if height.is_finite() && height > 0.0 {
        height.round().min(u32::MAX as f32) as u32
    } else {
        0
    };
    rounded.clamp(config::LIST_HEIGHT_MIN, config::LIST_HEIGHT_MAX) as f32
}

pub(crate) fn clamp_list_height_for_window(height: f32, window_h: f32) -> f32 {
    let base = clamp_list_height(height);
    if window_h.is_finite() && window_h > 0.0 {
        let max_for_win = (window_h - 240.0).round().clamp(
            config::LIST_HEIGHT_MIN as f32,
            config::LIST_HEIGHT_MAX as f32,
        );
        base.min(max_for_win)
    } else {
        base
    }
}

#[cfg(test)]
pub(crate) fn adaptive_filter_panel_width(window_w: f32, list_w: f32) -> f32 {
    adaptive_filter_panel_width_for_layout(window_w, list_w, config::LayoutMode::Split, 0.0)
}

#[cfg(test)]
pub(crate) fn adaptive_filter_panel_width_for_layout(
    window_w: f32,
    list_w: f32,
    layout_mode: config::LayoutMode,
    sidebar_px: f32,
) -> f32 {
    if window_w.is_finite() && window_w > 0.0 {
        let max_w = (window_w - 20.0).max(280.0);
        let raw = match layout_mode {
            config::LayoutMode::TopBottom => window_w * 0.78,
            config::LayoutMode::Split if sidebar_px > 0.0 => {
                let list_px = clamp_list_px_for_layout(list_w, window_w, layout_mode, sidebar_px);
                (window_w - sidebar_px - list_px * 0.45 - 16.0).max(window_w * 0.72)
            }
            config::LayoutMode::Split => {
                let list_px = clamp_list_px_for_layout(list_w, window_w, layout_mode, 0.0);
                window_w - list_px * 0.7 - 16.0
            }
        };
        raw.round().clamp(680.0, 1360.0).min(max_w)
    } else {
        760.0
    }
}

pub(crate) const FILTER_PANEL_CHROME_CLEARANCE: f32 = 80.0;
#[cfg(test)]
pub(crate) const FILTER_PANEL_DOCK_HEIGHT: f32 = 54.0;
#[cfg(test)]
pub(crate) const FILTER_PANEL_IMPORT_EXTRA_HEIGHT: f32 = 182.0;
#[cfg(test)]
pub(crate) const FILTER_PANEL_RIGHT_FIXED_HEIGHT: f32 = 620.0;

pub(crate) fn adaptive_filter_panel_max_height(window_h: f32) -> f32 {
    if window_h.is_finite() && window_h > 0.0 {
        (window_h - FILTER_PANEL_CHROME_CLEARANCE)
            .round()
            .max(260.0)
    } else {
        672.0
    }
}

#[cfg(test)]
pub(crate) fn adaptive_filter_body_max_height(window_h: f32, import_open: bool) -> f32 {
    let import_h = if import_open {
        FILTER_PANEL_IMPORT_EXTRA_HEIGHT
    } else {
        0.0
    };
    (adaptive_filter_panel_max_height(window_h) - FILTER_PANEL_DOCK_HEIGHT - import_h)
        .round()
        .max(if import_open { 24.0 } else { 120.0 })
}

#[cfg(test)]
pub(crate) fn adaptive_rules_editor_height(window_h: f32) -> f32 {
    adaptive_rules_editor_height_for(window_h, false)
}

#[cfg(test)]
pub(crate) fn adaptive_rules_editor_height_for(window_h: f32, import_open: bool) -> f32 {
    if window_h.is_finite() && window_h > 0.0 {
        let body_budget = adaptive_filter_body_max_height(window_h, import_open);
        let min_h = if import_open { 56.0 } else { 84.0 };
        let max_h = if import_open { 320.0 } else { 460.0 };
        (body_budget - FILTER_PANEL_RIGHT_FIXED_HEIGHT)
            .round()
            .clamp(min_h, max_h)
    } else {
        105.0
    }
}
