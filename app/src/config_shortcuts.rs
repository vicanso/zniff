//! Rebindable keyboard shortcut defaults and config sanitization (UI-independent).

use std::collections::{BTreeMap, HashSet};

pub const SHORTCUT_DEFAULTS: &[(&str, &str)] = &[
    ("focus_filter", "mod+f"),
    ("clear_session", "mod+k"),
    ("replay_flow", "mod+r"),
    ("insert_marker", "mod+shift+m"),
    ("save_session", "mod+s"),
    ("open_session", "mod+o"),
    ("command_palette", "mod+shift+p"),
    ("open_settings", "mod+,"),
    ("open_shortcuts", "mod+/"),
    ("zoom_in", "mod+="),
    ("zoom_out", "mod+-"),
    ("zoom_reset", "mod+0"),
];

/// Validates a custom keystroke string loaded from `config.toml` without UI dependencies.
pub fn is_valid_shortcut_override(spec: &str) -> bool {
    if spec.is_empty() {
        return true;
    }
    if spec.len() > 48 || !spec.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    let Some(key) = spec.rsplit('+').next() else {
        return false;
    };
    if key.is_empty() {
        return false;
    }
    let has_mod = spec
        .split('+')
        .any(|p| matches!(p, "mod" | "cmd" | "ctrl" | "alt"));
    if has_mod {
        return !matches!(
            spec,
            "mod+c" | "mod+v" | "mod+x" | "mod+a" | "mod+z" | "mod+q" | "mod+w" | "mod+h" | "mod+m"
        );
    }
    key.strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

/// Normalizes persisted shortcut overrides: keeps known action IDs, preserves empty
/// strings (explicit unbinds), drops entries matching defaults, and deduplicates bindings.
pub fn sanitize_shortcuts(raw: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut used = HashSet::new();
    for (id, value) in raw {
        let Some(&(canon_id, default_spec)) = SHORTCUT_DEFAULTS
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(id.trim()))
        else {
            continue;
        };
        let norm = value.trim().to_ascii_lowercase();
        if norm == default_spec || !is_valid_shortcut_override(&norm) {
            continue;
        }
        if !norm.is_empty() && !used.insert(norm.clone()) {
            continue;
        }
        out.insert(canon_id.to_string(), norm);
    }
    out
}
