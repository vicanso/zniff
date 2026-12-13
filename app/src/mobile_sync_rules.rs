//! Bidirectional desktop <-> mobile rule and preset sync with structured desktop-only filtering.

use serde::{Deserialize, Serialize};
use zniff_core::config::{RuleGroup, sanitize_rule_groups};
use zniff_core::proxy::Hub;
use zniff_core::rules::{Rule, parse_rules};

use crate::config::SavedProfile;
use crate::mobile_sync::MobileSyncManager;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedRuleWarning {
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub line: usize,
    pub verb: String,
    pub reason: String,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRulesExport {
    pub ok: bool,
    pub rules_revision: u64,
    pub rules_enabled: bool,
    pub bypass_hosts: String,
    pub rules: String,
    pub rule_groups: Vec<RuleGroup>,
    pub presets: Vec<SavedProfile>,
    pub skipped_rules: Vec<SkippedRuleWarning>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SyncRulesUpdate {
    #[serde(default)]
    pub rules: Option<String>,
    #[serde(default)]
    pub rule_groups: Option<Vec<RuleGroup>>,
    #[serde(default)]
    pub presets: Option<Vec<SavedProfile>>,
    #[serde(default)]
    pub bypass_hosts: Option<String>,
    #[serde(default)]
    pub rules_enabled: Option<bool>,
    #[serde(default)]
    pub preserve_desktop_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRulesApplyResult {
    pub ok: bool,
    pub rules_revision: u64,
    pub rules_enabled: bool,
    pub rules: String,
    pub rule_groups_count: usize,
    pub presets_count: usize,
    pub skipped_rules: Vec<SkippedRuleWarning>,
}

pub(crate) fn export_rules_state(sync: &MobileSyncManager, hub: &Hub) -> SyncRulesExport {
    let mut skipped = Vec::new();
    let (rules, ws_skipped) = filter_portable_rules(&hub.rules_text(), "workspace", None, false);
    skipped.extend(ws_skipped);
    let mut portable_groups = Vec::new();
    for group in hub.rule_groups() {
        let (filtered, group_skipped) =
            filter_portable_rules(&group.rules, "group", Some(&group.name), false);
        skipped.extend(group_skipped);
        portable_groups.push(RuleGroup {
            name: group.name,
            enabled: group.enabled,
            rules: filtered,
        });
    }
    let mut portable_presets = Vec::new();
    for preset in sync.presets() {
        let (filtered, preset_skipped) =
            filter_portable_rules(&preset.rules, "preset", Some(&preset.name), false);
        skipped.extend(preset_skipped);
        portable_presets.push(SavedProfile {
            rules: filtered,
            ..preset
        });
    }
    SyncRulesExport {
        ok: true,
        rules_revision: hub.rules_revision(),
        rules_enabled: hub.rules_enabled(),
        bypass_hosts: hub.bypass_text(),
        rules,
        rule_groups: portable_groups,
        presets: portable_presets,
        skipped_rules: skipped,
    }
}

pub(crate) fn apply_rules_state(
    sync: &MobileSyncManager,
    hub: &Hub,
    update: SyncRulesUpdate,
) -> SyncRulesApplyResult {
    let mut skipped = Vec::new();
    if let Some(raw_rules) = update.rules {
        let (portable, mut warns) = filter_portable_rules(&raw_rules, "workspace", None, false);
        skipped.append(&mut warns);
        let final_rules = if update.preserve_desktop_only {
            merge_preserving_desktop_only(&hub.rules_text(), &portable)
        } else {
            portable
        };
        hub.set_rules(&final_rules);
    }
    if let Some(groups) = update.rule_groups {
        let existing = hub.rule_groups();
        let mut next_groups = Vec::new();
        for group in sanitize_rule_groups(groups) {
            let (portable, mut warns) =
                filter_portable_rules(&group.rules, "group", Some(&group.name), false);
            skipped.append(&mut warns);
            let final_group_rules = if update.preserve_desktop_only {
                let prev = existing
                    .iter()
                    .find(|g| g.name.eq_ignore_ascii_case(&group.name))
                    .map(|g| g.rules.as_str())
                    .unwrap_or("");
                merge_preserving_desktop_only(prev, &portable)
            } else {
                portable
            };
            next_groups.push(RuleGroup {
                name: group.name,
                enabled: group.enabled,
                rules: final_group_rules,
            });
        }
        hub.set_rule_groups(&next_groups);
    }
    if let Some(presets) = update.presets {
        let mut next_presets = Vec::new();
        for preset in presets.into_iter().take(16) {
            let name = preset.name.trim().to_string();
            if name.is_empty() {
                continue;
            }
            let (portable, mut warns) =
                filter_portable_rules(&preset.rules, "preset", Some(&name), false);
            skipped.append(&mut warns);
            next_presets.push(SavedProfile {
                name,
                rules: portable,
                ..preset
            });
        }
        sync.set_presets(&next_presets);
    }
    if let Some(bypass) = update.bypass_hosts {
        hub.set_bypass(&bypass);
    }
    if let Some(enabled) = update.rules_enabled {
        hub.set_rules_enabled(enabled);
    }
    hub.touch();
    SyncRulesApplyResult {
        ok: true,
        rules_revision: hub.rules_revision(),
        rules_enabled: hub.rules_enabled(),
        rules: hub.rules_text(),
        rule_groups_count: hub.rule_groups().len(),
        presets_count: sync.presets().len(),
        skipped_rules: skipped,
    }
}

/// Filters out desktop-only rules (`map-local` filesystem path, loopback `webhook`,
/// `cert`, `client-cert`, `proto`, and optionally `break`/`break-res`), returning portable
/// rule text and structured [`SkippedRuleWarning`] entries.
pub fn filter_portable_rules(
    raw: &str,
    scope: &str,
    group: Option<&str>,
    allow_breaks: bool,
) -> (String, Vec<SkippedRuleWarning>) {
    let mut kept = Vec::new();
    let mut warnings = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            kept.push(line);
            continue;
        }
        let parsed = parse_rules(line);
        if let Some(rule) = parsed.first()
            && let Some((verb, reason)) = desktop_only_reason(rule, allow_breaks)
        {
            warnings.push(SkippedRuleWarning {
                scope: scope.to_string(),
                group: group.map(ToOwned::to_owned),
                line: idx + 1,
                verb: verb.to_string(),
                reason: reason.to_string(),
                raw: trimmed.to_string(),
            });
            continue;
        }
        kept.push(line);
    }
    (kept.join("\n").trim().to_string(), warnings)
}

fn desktop_only_reason(rule: &Rule, allow_breaks: bool) -> Option<(&'static str, &'static str)> {
    match rule {
        Rule::MapLocal { file: Some(_), .. } => Some(("map-local", "host_filesystem_path")),
        Rule::Hook { .. } => Some(("webhook", "loopback_webhook")),
        Rule::Cert { .. } => Some(("cert", "host_filesystem_path")),
        Rule::ClientCert { .. } => Some(("client-cert", "host_filesystem_path")),
        Rule::Proto { .. } => Some(("proto", "host_filesystem_path")),
        Rule::Break { .. } if !allow_breaks => Some(("break", "desktop_breakpoint")),
        Rule::BreakResponse { .. } if !allow_breaks => Some(("break-res", "desktop_breakpoint")),
        _ => None,
    }
}

fn merge_preserving_desktop_only(existing_raw: &str, portable_incoming: &str) -> String {
    let mut preserved = Vec::new();
    for line in existing_raw.lines() {
        let parsed = parse_rules(line);
        if let Some(rule) = parsed.first()
            && desktop_only_reason(rule, false).is_some()
        {
            preserved.push(line.trim());
        }
    }
    let clean_in = portable_incoming.trim();
    if preserved.is_empty() {
        return clean_in.to_string();
    }
    if clean_in.is_empty() {
        return preserved.join("\n");
    }
    format!("{clean_in}\n{}", preserved.join("\n"))
}
