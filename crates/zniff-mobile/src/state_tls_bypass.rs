//! Mobile TLS bypass & `only:` allowlist state transitions, system pinning guard, and prefs sync.

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;

use crate::host_bridge::{HostCommand, VpnReloadRulesPayload};
use crate::mobile_prefs::MobilePrefs;
use crate::state::MobileAppState;

/// Built-in mobile/Apple endpoints protected from accidental MITM breakage when `system_pinning_bypass` is enabled.
pub const SYSTEM_PINNING_BYPASS_HOSTS: &[&str] = &[
    "*.push.apple.com",
    "*.icloud.com",
    "gateway.icloud.com",
    "*.mzstatic.com",
    "itunes.apple.com",
    "xp.apple.com",
    "albert.apple.com",
    "captive.apple.com",
];

/// Quick-toggle Apple wildcard presets offered alongside live captured domain facets in Blacklist mode.
pub const COMMON_BYPASS_PRESETS: &[&str] = &[
    "*.apple.com",
    "*.icloud.com",
    "*.mzstatic.com",
    "captive.apple.com",
];

/// Draft signals backing the `TLS Decryption Scope` modal bottom sheet.
#[derive(Clone, Copy)]
pub struct TlsBypassSheetSignals {
    pub mode_only_draft: Signal<bool>,
    pub hosts_draft: Signal<String>,
    pub system_pinning_draft: Signal<bool>,
}

impl TlsBypassSheetSignals {
    pub(crate) fn new(prefs: &MobilePrefs) -> Self {
        Self {
            mode_only_draft: signal(prefs.bypass_mode_only),
            hosts_draft: signal(prefs.bypass_hosts_text.clone()),
            system_pinning_draft: signal(prefs.system_pinning_bypass),
        }
    }
}

/// Normalizes multiline / comma / semicolon / pipe host tokens into deduplicated lowercase entries.
pub fn normalize_bypass_hosts(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in raw.split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '|')) {
        let mut token = piece.trim();
        if let Some(rest) = strip_only_prefix_ci(token) {
            token = rest.trim();
        }
        if token.is_empty() || token.eq_ignore_ascii_case("only") {
            continue;
        }
        let cleaned = token
            .trim_matches(|ch| ch == '[' || ch == ']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if !cleaned.is_empty() && !out.iter().any(|existing: &String| existing == &cleaned) {
            out.push(cleaned);
        }
    }
    out
}

fn strip_only_prefix_ci(token: &str) -> Option<&str> {
    let prefix = token.get(..5)?;
    prefix.eq_ignore_ascii_case("only:").then(|| &token[5..])
}

/// Computes the wire `bypass_text` string consumed by `zniff_core::bypass::BypassRules::parse`.
pub fn effective_mobile_bypass_text(
    bypass_mode_only: bool,
    bypass_hosts_text: &str,
    system_pinning_bypass: bool,
    passthrough_all_tls: bool,
) -> String {
    if passthrough_all_tls {
        return "*".to_string();
    }
    let mut hosts = normalize_bypass_hosts(bypass_hosts_text);
    if bypass_mode_only {
        if hosts.is_empty() {
            "*".to_string()
        } else {
            format!("only: {}", hosts.join(", "))
        }
    } else {
        if system_pinning_bypass {
            for sys in SYSTEM_PINNING_BYPASS_HOSTS {
                if !hosts.iter().any(|h| h.eq_ignore_ascii_case(sys)) {
                    hosts.push((*sys).to_string());
                }
            }
        }
        hosts.join(", ")
    }
}

/// Localized compact status label rendered on the Settings / Rules `TLS Decryption Scope` row.
pub fn tls_bypass_scope_status(
    bypass_mode_only: bool,
    bypass_hosts_text: &str,
    system_pinning_bypass: bool,
    lang: Lang,
) -> String {
    let count = normalize_bypass_hosts(bypass_hosts_text).len();
    match (bypass_mode_only, system_pinning_bypass, lang) {
        (true, _, Lang::Zh) => format!("仅解密 {count} 个白名单域名"),
        (true, _, Lang::En) => format!("Only {count} Listed Hosts"),
        (false, _, Lang::Zh) if count > 0 => format!("绕过 {count} 个域名"),
        (false, _, Lang::En) if count > 0 => format!("Bypass {count} Hosts"),
        (false, true, Lang::Zh) => "默认：绕过系统钉扎".to_string(),
        (false, true, Lang::En) => "Bypass System Pinning".to_string(),
        (false, false, Lang::Zh) => "解密全部 HTTPS".to_string(),
        (false, false, Lang::En) => "Decrypt All HTTPS".to_string(),
    }
}

/// Checks whether `host` currently exists in `raw` host list text (case-insensitive).
pub fn host_in_bypass_text(raw: &str, host: &str) -> bool {
    let needle = normalize_single_host(host);
    !needle.is_empty() && normalize_bypass_hosts(raw).iter().any(|h| h == &needle)
}

fn normalize_single_host(host: &str) -> String {
    normalize_bypass_hosts(host)
        .into_iter()
        .next()
        .unwrap_or_default()
}

impl MobileAppState {
    /// Returns the effective `bypass_text` wire value for the current mobile state.
    pub fn effective_bypass_text(&self) -> String {
        effective_mobile_bypass_text(
            self.bypass_mode_only.get_untracked(),
            &self.bypass_hosts_text.get_untracked(),
            self.system_pinning_bypass.get_untracked(),
            self.passthrough_all_tls.get_untracked(),
        )
    }

    /// Synchronizes current live bypass draft from active state and opens the TLS Scope sheet.
    pub fn open_tls_bypass_sheet(&self) {
        if self.facets_dirty.replace(false) {
            let facets = self.store.borrow().facets("");
            self.facets.set(facets);
        }
        self.bypass_sheet
            .mode_only_draft
            .set(self.bypass_mode_only.get_untracked());
        self.bypass_sheet
            .hosts_draft
            .set(self.bypass_hosts_text.get_untracked());
        self.bypass_sheet
            .system_pinning_draft
            .set(self.system_pinning_bypass.get_untracked());
        self.bypass_sheet_open.set(true);
    }

    /// Dismisses the TLS Scope sheet without altering live bypass preferences or emitting IPC.
    pub fn cancel_tls_bypass_sheet(&self) {
        self.bypass_sheet_open.set(false);
    }

    /// Commits draft TLS decryption scope to live state, persists `mobile-prefs.json`, and reloads VPN.
    pub fn apply_tls_bypass_sheet(&self) {
        let mode_only = self.bypass_sheet.mode_only_draft.get_untracked();
        let pinning = self.bypass_sheet.system_pinning_draft.get_untracked();
        let normalized = normalize_bypass_hosts(&self.bypass_sheet.hosts_draft.get_untracked());
        let joined = normalized.join("\n");

        self.bypass_mode_only.set(mode_only);
        self.bypass_hosts_text.set(joined);
        self.system_pinning_bypass.set(pinning);
        self.bypass_sheet_open.set(false);
        self.sync_tls_bypass_to_vpn();
        self.notify("已更新 TLS 解密范围", "TLS decryption scope updated", false);
    }

    /// Hot-reloads rules + effective `bypass_text` on the VPN tunnel and persists prefs.
    pub fn sync_tls_bypass_to_vpn(&self) {
        let rules_text = self.applied_rules_text.get_untracked();
        let groups = self.rule_groups.get_untracked();
        let bypass_text = self.effective_bypass_text();
        self.persist_prefs();
        self.host
            .post(HostCommand::VpnReloadRules(VpnReloadRulesPayload {
                rules_text,
                groups,
                bypass_text,
            }));
    }

    /// Toggles `host` inside the sheet's multiline draft host list.
    pub fn toggle_draft_bypass_host(&self, host: &str) {
        let needle = normalize_single_host(host);
        if needle.is_empty() {
            return;
        }
        self.bypass_sheet.hosts_draft.update(|raw| {
            let mut list = normalize_bypass_hosts(raw);
            if let Some(pos) = list.iter().position(|h| h == &needle) {
                list.remove(pos);
            } else {
                list.push(needle);
            }
            *raw = list.join("\n");
        });
    }

    /// 1-tap action from failed flow detail: bypass TLS interception for `host` in Blacklist mode.
    pub fn append_bypass_host(&self, host: &str) {
        if self.add_host_to_live_list(host, false) {
            let h = normalize_single_host(host);
            self.notify(
                &format!("已将 {h} 加入 TLS 直通"),
                &format!("Bypassed TLS for {h}"),
                false,
            );
        }
    }

    /// 1-tap action from passthrough flow detail: allow decrypting `host` in `only:` mode.
    pub fn append_decrypt_host(&self, host: &str) {
        if self.add_host_to_live_list(host, true) {
            let h = normalize_single_host(host);
            self.notify(
                &format!("已将 {h} 加入 HTTPS 解密白名单"),
                &format!("Added {h} to HTTPS decrypt allowlist"),
                false,
            );
        }
    }

    fn add_host_to_live_list(&self, host: &str, expect_mode_only: bool) -> bool {
        let needle = normalize_single_host(host);
        if needle.is_empty() || self.bypass_mode_only.get_untracked() != expect_mode_only {
            return false;
        }
        let mut list = normalize_bypass_hosts(&self.bypass_hosts_text.get_untracked());
        if !list.iter().any(|h| h == &needle) {
            list.push(needle);
        }
        let updated = list.join("\n");
        self.bypass_hosts_text.set(updated.clone());
        if self.bypass_sheet_open.get_untracked() {
            self.bypass_sheet.hosts_draft.set(updated);
        }
        self.sync_tls_bypass_to_vpn();
        true
    }
}
