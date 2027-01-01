//! Desktop <-> mobile rule compatibility filtering and merge helpers.
//!
//! Strips rules that depend on host-only facilities (local filesystem paths,
//! loopback webhooks, interactive desktop breakpoints) while preserving portable
//! matching/rewrite/throttle rules across all targets.

use serde::{Deserialize, Serialize};

use crate::rules::{Rule, parse_single_rule};

/// Structured warning emitted when a rule cannot be applied on a target runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedRuleWarning {
    #[serde(default)]
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, alias = "line_no")]
    pub line: usize,
    #[serde(default)]
    pub verb: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default, alias = "line_text")]
    pub raw: String,
}

/// Filters out desktop-only rules (`map-local` host filesystem paths, `webhook`,
/// `cert`, `client-cert`, `proto`, and optionally `break`/`break-res`), returning
/// portable rule text and structured [`SkippedRuleWarning`] entries.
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
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            kept.push(line);
            continue;
        }
        if let Some(rule) = parse_single_rule(line)
            && let Some((verb, reason)) = desktop_only_reason(&rule, allow_breaks)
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

/// Returns `(verb, reason_code)` when `rule` relies on a desktop-only capability.
pub fn desktop_only_reason(
    rule: &Rule,
    allow_breaks: bool,
) -> Option<(&'static str, &'static str)> {
    match rule {
        Rule::MapLocal { file: Some(_), .. } => Some(("map-local", "host_filesystem_path")),
        Rule::ReplayHar { .. } => Some(("replay-har", "host_filesystem_path")),
        Rule::Hook { .. } => Some(("webhook", "loopback_webhook")),
        Rule::Cert { .. } => Some(("cert", "host_filesystem_path")),
        Rule::ClientCert { .. } => Some(("client-cert", "host_filesystem_path")),
        Rule::Proto { .. } => Some(("proto", "host_filesystem_path")),
        Rule::Break { .. } if !allow_breaks => Some(("break", "desktop_breakpoint")),
        Rule::BreakResponse { .. } if !allow_breaks => Some(("break-res", "desktop_breakpoint")),
        _ => None,
    }
}

/// Combines incoming portable rules with any desktop-only rules preserved from `existing_raw`.
pub fn merge_preserving_desktop_only(existing_raw: &str, portable_incoming: &str) -> String {
    let mut preserved = Vec::new();
    for line in existing_raw.lines() {
        if let Some(rule) = parse_single_rule(line)
            && desktop_only_reason(&rule, false).is_some()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_rule_warning_deserializes_legacy_aliases() {
        let json = r#"{"scope":"workspace","line_no":7,"verb":"map-local","reason":"host_filesystem_path","line_text":"map-local api.vicanso.dev /tmp/a.json"}"#;
        let warning: SkippedRuleWarning = serde_json::from_str(json).expect("deserialize warning");
        assert_eq!(warning.line, 7);
        assert_eq!(warning.raw, "map-local api.vicanso.dev /tmp/a.json");
        assert_eq!(warning.reason, "host_filesystem_path");
    }

    #[test]
    fn filter_and_merge_preserve_portable_and_desktop_only_rules() {
        let raw = "\
# comment
// js-style comment
map-local api.vicanso.dev/health status=200
map-local cdn.vicanso.dev /tmp/cdn.json
webhook pay.vicanso.dev http://127.0.0.1:9000/hook
break auth.vicanso.dev
cors *.vicanso.dev";
        let (portable, warnings) = filter_portable_rules(raw, "workspace", None, false);
        assert!(portable.contains("map-local api.vicanso.dev/health status=200"));
        assert!(portable.contains("cors *.vicanso.dev"));
        assert!(!portable.contains("/tmp/cdn.json"));
        assert_eq!(warnings.len(), 3);
        assert_eq!(warnings[0].reason, "host_filesystem_path");
        assert_eq!(warnings[1].reason, "loopback_webhook");
        assert_eq!(warnings[2].reason, "desktop_breakpoint");

        let merged = merge_preserving_desktop_only(raw, "delay api.vicanso.dev 25ms");
        assert!(merged.contains("delay api.vicanso.dev 25ms"));
        assert!(merged.contains("map-local cdn.vicanso.dev /tmp/cdn.json"));
        assert!(!merged.contains("cors *.vicanso.dev"));
    }
}
