//! Disk persistence (`mobile-prefs.json`) and single-source-of-truth state transitions
//! for mobile saved filters, rule groups, and user preferences.

use std::path::{Path, PathBuf};
use std::time::Duration;

use nsh_core::prelude::*;
use nsh_core::time::{Instant, now};
use serde::{Deserialize, Serialize};
use zniff_core::config::{
    RULE_GROUP_CAP, RuleGroup, ThemeMode, UI_ZOOM_DEFAULT, clamp_ui_zoom, sanitize_rule_groups,
    upsert_rule_group,
};
use zniff_core::i18n::Lang;
use zniff_core::rules;

use crate::host_bridge::{
    BridgeRuleGroup, HostCommand, MobileCaptureMode, MobileDnsMode, VpnReloadRulesPayload,
};
use crate::state::{MobileAppState, default_mobile_rule_groups};
use crate::sync_client::PairedDesktop;

/// Maximum number of saved filter expressions stored in `mobile-prefs.json`.
pub const SAVED_FILTER_CAP: usize = 24;
const PREFS_FILE_NAME: &str = "mobile-prefs.json";
const PREFS_TMP_NAME: &str = ".mobile-prefs.json.tmp";
const PREFS_DEBOUNCE: Duration = Duration::from_millis(400);

fn default_prefs_version() -> u8 {
    1
}

fn default_ui_zoom() -> u16 {
    UI_ZOOM_DEFAULT
}

fn default_auto_push_flows() -> bool {
    true
}

fn default_true() -> bool {
    true
}

/// Persisted mobile user settings, saved filters, and active/custom rule groups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MobilePrefs {
    #[serde(default = "default_prefs_version")]
    pub version: u8,
    pub lang: Option<String>,
    pub theme_mode: ThemeMode,
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: u16,
    pub reduce_transparency: bool,
    pub filter: String,
    pub saved_filters: Vec<String>,
    pub rules_text: String,
    pub applied_rules_text: Option<String>,
    pub rule_groups_initialized: bool,
    pub rule_groups: Vec<BridgeRuleGroup>,
    pub dns_mode: MobileDnsMode,
    pub allow_hosts_text: String,
    #[serde(default = "default_true")]
    pub block_quic: bool,
    #[serde(default)]
    pub bypass_mode_only: bool,
    #[serde(default)]
    pub bypass_hosts_text: String,
    #[serde(default = "default_true")]
    pub system_pinning_bypass: bool,
    #[serde(default)]
    pub paired: Option<PairedDesktop>,
    #[serde(default = "default_auto_push_flows")]
    pub auto_push_flows: bool,
    #[serde(default)]
    pub vpn_disclosure_accepted: bool,
    #[serde(default = "default_true")]
    pub redact_export: bool,
    #[serde(default)]
    pub trial_started_at: u64,
    #[serde(default)]
    pub license_key: String,
}

impl Default for MobilePrefs {
    fn default() -> Self {
        Self {
            version: 1,
            lang: None,
            theme_mode: ThemeMode::System,
            ui_zoom: UI_ZOOM_DEFAULT,
            reduce_transparency: false,
            filter: String::new(),
            saved_filters: Vec::new(),
            rules_text: String::new(),
            applied_rules_text: None,
            rule_groups_initialized: false,
            rule_groups: default_mobile_rule_groups(),
            dns_mode: MobileDnsMode::FakeDns,
            allow_hosts_text: String::new(),
            block_quic: true,
            bypass_mode_only: false,
            bypass_hosts_text: String::new(),
            system_pinning_bypass: true,
            paired: None,
            auto_push_flows: true,
            vpn_disclosure_accepted: false,
            redact_export: true,
            trial_started_at: 0,
            license_key: String::new(),
        }
    }
}

impl MobilePrefs {
    /// Parses a persisted `"zh"` / `"en"` language tag if recognized.
    pub fn parsed_lang(&self) -> Option<Lang> {
        match self.lang.as_deref().map(str::trim) {
            Some(tag) if tag.eq_ignore_ascii_case("zh") => Some(Lang::Zh),
            Some(tag) if tag.eq_ignore_ascii_case("en") => Some(Lang::En),
            _ => None,
        }
    }

    /// Resolves initial `applied_rules_text`, falling back to `rules_text` for legacy files.
    pub fn resolved_applied_rules(&self) -> String {
        self.applied_rules_text
            .clone()
            .unwrap_or_else(|| self.rules_text.clone())
    }

    /// Resolves initial rule groups, seeding built-in groups only before explicit initialization.
    pub fn resolved_rule_groups(&self) -> Vec<BridgeRuleGroup> {
        if !self.rule_groups_initialized && self.rule_groups.is_empty() {
            default_mobile_rule_groups()
        } else {
            self.rule_groups.clone()
        }
    }

    /// Normalizes all persisted fields against domain limits and deduplication invariants.
    pub fn sanitized(mut self) -> Self {
        if self.version == 0 {
            self.version = 1;
        }
        self.lang = self.parsed_lang().map(|l| match l {
            Lang::Zh => "zh".to_string(),
            Lang::En => "en".to_string(),
        });
        self.ui_zoom = clamp_ui_zoom(self.ui_zoom);
        self.filter = self.filter.trim().to_string();
        self.saved_filters = sanitize_saved_filters(self.saved_filters);
        self.rule_groups = sanitize_bridge_rule_groups(self.rule_groups);
        if !self.rule_groups_initialized && self.rule_groups.is_empty() {
            self.rule_groups = default_mobile_rule_groups();
        }
        self.allow_hosts_text = self.allow_hosts_text.trim().to_string();
        self.bypass_hosts_text = self.bypass_hosts_text.trim().to_string();
        self.license_key = self.license_key.trim().to_string();
        self.paired = self.paired.take().and_then(|mut p| {
            p.host = p.host.trim().to_string();
            if p.host.is_empty() || p.control_port == 0 || p.device_token.trim().is_empty() {
                return None;
            }
            if p.proxy_port == 0 {
                p.proxy_port = p.control_port;
            }
            let mut raw = vec![p.host.clone()];
            raw.append(&mut p.candidate_hosts);
            p.candidate_hosts = zniff_core::lan_addrs::order_usb_first_hosts(&raw);
            p.base_url = if p.host.contains(':') && !p.host.starts_with('[') {
                format!("http://[{}]:{}", p.host, p.control_port)
            } else {
                format!("http://{}:{}", p.host, p.control_port)
            };
            p.mode = MobileCaptureMode::LocalMitm;
            Some(p)
        });
        self
    }
}

/// Signals backing the Create / Edit Rule Group bottom sheet and All Examples sheet.
#[derive(Clone, Copy)]
pub struct RuleGroupSheetSignals {
    pub open: Signal<bool>,
    pub examples_open: Signal<bool>,
    pub editing_original_name: Signal<Option<String>>,
    pub name_draft: Signal<String>,
    pub rules_draft: Signal<String>,
    pub from_workspace: Signal<bool>,
    pub clear_workspace_on_save: Signal<bool>,
}

impl RuleGroupSheetSignals {
    pub(crate) fn new() -> Self {
        Self {
            open: signal(false),
            examples_open: signal(false),
            editing_original_name: signal(None),
            name_draft: signal(String::new()),
            rules_draft: signal(String::new()),
            from_workspace: signal(false),
            clear_workspace_on_save: signal(true),
        }
    }
}

pub fn mobile_prefs_path(ca_dir: &Path) -> PathBuf {
    ca_dir.join(PREFS_FILE_NAME)
}

/// Loads persisted preferences from `ca_dir/mobile-prefs.json`, returning sanitized defaults if absent.
pub fn load_mobile_prefs(ca_dir: &Path) -> MobilePrefs {
    load_mobile_prefs_with_commercial(ca_dir, zniff_core::license::is_commercial_build())
}

/// Loads persisted preferences and only initializes `trial_started_at` when `commercial_enabled` is `true`.
pub fn load_mobile_prefs_with_commercial(ca_dir: &Path, commercial_enabled: bool) -> MobilePrefs {
    let path = mobile_prefs_path(ca_dir);
    let mut prefs = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<MobilePrefs>(&bytes).ok())
        .map(MobilePrefs::sanitized)
        .unwrap_or_default();
    if commercial_enabled && prefs.trial_started_at == 0 {
        prefs.trial_started_at = zniff_core::license::clock_unix_secs().max(1);
        let _ = save_mobile_prefs(ca_dir, &prefs);
    }
    prefs
}

/// Atomically persists preferences to `ca_dir/mobile-prefs.json` using write-then-rename.
pub fn save_mobile_prefs(ca_dir: &Path, prefs: &MobilePrefs) -> std::io::Result<()> {
    std::fs::create_dir_all(ca_dir)?;
    let clean = prefs.clone().sanitized();
    let json = serde_json::to_string_pretty(&clean).map_err(std::io::Error::other)?;
    let tmp = ca_dir.join(PREFS_TMP_NAME);
    let target = mobile_prefs_path(ca_dir);
    std::fs::write(&tmp, json.as_bytes())?;
    std::fs::rename(&tmp, &target)?;
    Ok(())
}

/// Trims, deduplicates case-insensitively keeping newest-first order, and caps saved filters.
pub fn sanitize_saved_filters(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty()
            || out
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        out.push(trimmed.to_string());
        if out.len() >= SAVED_FILTER_CAP {
            break;
        }
    }
    out
}

fn to_core_groups(groups: &[BridgeRuleGroup]) -> Vec<RuleGroup> {
    groups
        .iter()
        .map(|g| RuleGroup {
            name: g.name.clone(),
            enabled: g.enabled,
            rules: g.rules.clone(),
        })
        .collect()
}

fn from_core_groups(groups: Vec<RuleGroup>) -> Vec<BridgeRuleGroup> {
    groups
        .into_iter()
        .map(|g| BridgeRuleGroup {
            name: g.name,
            enabled: g.enabled,
            rules: g.rules,
        })
        .collect()
}

pub fn sanitize_bridge_rule_groups(groups: Vec<BridgeRuleGroup>) -> Vec<BridgeRuleGroup> {
    from_core_groups(sanitize_rule_groups(to_core_groups(&groups)))
}

impl MobileAppState {
    /// Captures a serializable snapshot of current preferences and workspaces.
    pub fn snapshot_prefs(&self) -> MobilePrefs {
        MobilePrefs {
            version: 1,
            lang: self.langs.get_untracked().map(|l| match l {
                Lang::Zh => "zh".to_string(),
                Lang::En => "en".to_string(),
            }),
            theme_mode: self.appearance.theme_mode.get_untracked(),
            ui_zoom: self.appearance.ui_zoom.get_untracked(),
            reduce_transparency: self.appearance.reduce_transparency.get_untracked(),
            filter: self.filter.get_untracked(),
            saved_filters: self.saved_filters.get_untracked(),
            rules_text: self.rules_text.get_untracked(),
            applied_rules_text: Some(self.applied_rules_text.get_untracked()),
            rule_groups_initialized: true,
            rule_groups: self.rule_groups.get_untracked(),
            dns_mode: self.dns_mode.get_untracked(),
            allow_hosts_text: self.allow_hosts_text.get_untracked(),
            block_quic: self.block_quic.get_untracked(),
            bypass_mode_only: self.bypass_mode_only.get_untracked(),
            bypass_hosts_text: self.bypass_hosts_text.get_untracked(),
            system_pinning_bypass: self.system_pinning_bypass.get_untracked(),
            paired: self.paired.get_untracked(),
            auto_push_flows: self.auto_push_flows.get_untracked(),
            vpn_disclosure_accepted: self.vpn_disclosure_accepted.get_untracked(),
            redact_export: self.redact_export.get_untracked(),
            trial_started_at: self.pro.trial_started_at.get_untracked(),
            license_key: self.pro.license_key.get_untracked(),
        }
        .sanitized()
    }

    /// Writes `snapshot_prefs()` immediately to `ca_dir/mobile-prefs.json` and cancels pending debounce.
    pub fn persist_prefs(&self) {
        self.prefs_dirty_deadline.set(None);
        self.reschedule_deadline_timer();
        let _ = save_mobile_prefs(&self.ca_dir, &self.snapshot_prefs());
    }

    /// Schedules a debounced `mobile-prefs.json` flush 400ms after text editing settles.
    pub fn schedule_prefs_persist(&self) {
        self.prefs_dirty_deadline
            .set(now().checked_add(PREFS_DEBOUNCE));
        self.reschedule_deadline_timer();
    }

    /// Flushes any pending debounced preferences write once `at` passes its deadline.
    pub fn flush_scheduled_prefs(&self, at: Instant) {
        if let Some(deadline) = self.prefs_dirty_deadline.get()
            && at >= deadline
        {
            self.persist_prefs();
        }
    }

    /// Updates `rules_text` during typing without blocking the UI thread on per-keystroke disk I/O.
    pub fn set_rules_draft_text(&self, next: String) {
        self.rules_text.set(next);
        self.schedule_prefs_persist();
    }

    /// Appends one rule template line to `rules_text` and persists immediately.
    pub fn append_rule_snippet(&self, rule_line: &str) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        self.rules_text.update(|txt| {
            if !txt.trim_end().is_empty() {
                txt.push('\n');
            }
            txt.push_str(rule_line);
        });
        self.persist_prefs();
    }

    /// Returns `true` when the trimmed `filter_draft` matches an entry in `saved_filters`.
    pub fn is_draft_filter_saved(&self) -> bool {
        let draft = self.filter_draft.get();
        let trimmed = draft.trim();
        !trimmed.is_empty()
            && self
                .saved_filters
                .with(|items| items.iter().any(|f| f.eq_ignore_ascii_case(trimmed)))
    }

    /// Saves the current non-empty `filter_draft` into `saved_filters`, or removes it if already saved.
    pub fn toggle_save_filter_draft(&self) {
        let trimmed = self.filter_draft.get_untracked().trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let already = self
            .saved_filters
            .with_untracked(|items| items.iter().any(|f| f.eq_ignore_ascii_case(&trimmed)));
        self.saved_filters.update(|items| {
            items.retain(|f| !f.eq_ignore_ascii_case(&trimmed));
            if !already {
                items.insert(0, trimmed.clone());
            }
            *items = sanitize_saved_filters(std::mem::take(items));
        });
        if self.saved_filters.with_untracked(Vec::is_empty) {
            self.filter_saved_editing.set(false);
        }
        self.persist_prefs();
        if already {
            self.notify("已从常用过滤移除", "Removed from saved filters", false);
        } else {
            self.notify("已保存到常用过滤", "Saved filter", false);
        }
    }

    /// Either deletes `expr` when in edit mode, or toggles it into/out of `filter_draft`.
    pub fn select_or_remove_saved_filter(&self, expr: &str) {
        if self.filter_saved_editing.get_untracked() {
            self.saved_filters.update(|items| {
                items.retain(|f| !f.eq_ignore_ascii_case(expr));
            });
            if self.saved_filters.with_untracked(Vec::is_empty) {
                self.filter_saved_editing.set(false);
            }
            self.persist_prefs();
            self.notify("已删除常用过滤", "Deleted saved filter", false);
            return;
        }
        let is_selected = self
            .filter_draft
            .with_untracked(|cur| cur.trim().eq_ignore_ascii_case(expr));
        self.filter_draft.set(if is_selected {
            String::new()
        } else {
            expr.to_string()
        });
    }

    /// Syncs `applied_rules_text` + `rule_groups` to the host VPN without discarding unapplied drafts.
    pub fn sync_rule_groups_to_vpn(&self) {
        let applied = self.applied_rules_text.get_untracked();
        let groups = self.rule_groups.get_untracked();
        self.host
            .post(HostCommand::VpnReloadRules(VpnReloadRulesPayload {
                rules_text: applied,
                groups,
                bypass_text: self.effective_bypass_text(),
            }));
        self.persist_prefs();
    }

    /// Toggles the enabled switch on `rule_groups[idx]` and immediately syncs to the VPN.
    pub fn toggle_rule_group_at(&self, idx: usize, enabled: bool) {
        if enabled && !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        let mut changed = false;
        self.rule_groups.update(|gs| {
            if let Some(g) = gs.get_mut(idx)
                && g.enabled != enabled
            {
                g.enabled = enabled;
                changed = true;
            }
        });
        if changed {
            self.sync_rule_groups_to_vpn();
        }
    }

    /// Opens the Rule Group modal pre-filled from the scratch workspace editor.
    pub fn open_save_workspace_as_group(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        let trimmed = self.rules_text.get_untracked().trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.rule_group_sheet.editing_original_name.set(None);
        self.rule_group_sheet.name_draft.set(String::new());
        self.rule_group_sheet.rules_draft.set(trimmed);
        self.rule_group_sheet.from_workspace.set(true);
        self.rule_group_sheet.clear_workspace_on_save.set(true);
        self.rule_group_sheet.examples_open.set(false);
        self.rule_group_sheet.open.set(true);
    }

    /// Opens a blank Rule Group modal to create a new reusable group.
    pub fn open_new_rule_group(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        self.rule_group_sheet.editing_original_name.set(None);
        self.rule_group_sheet.name_draft.set(String::new());
        self.rule_group_sheet.rules_draft.set(String::new());
        self.rule_group_sheet.from_workspace.set(false);
        self.rule_group_sheet.clear_workspace_on_save.set(false);
        self.rule_group_sheet.examples_open.set(false);
        self.rule_group_sheet.open.set(true);
    }

    /// Opens the Rule Group modal populated from an existing group (discarding prior stale drafts).
    pub fn open_edit_rule_group(&self, group_name: &str) {
        let found = self.rule_groups.with_untracked(|gs| {
            gs.iter()
                .find(|g| g.name.eq_ignore_ascii_case(group_name))
                .cloned()
        });
        let Some(group) = found else {
            return;
        };
        self.rule_group_sheet
            .editing_original_name
            .set(Some(group.name.clone()));
        self.rule_group_sheet.name_draft.set(group.name);
        self.rule_group_sheet.rules_draft.set(group.rules);
        self.rule_group_sheet.from_workspace.set(false);
        self.rule_group_sheet.clear_workspace_on_save.set(false);
        self.rule_group_sheet.examples_open.set(false);
        self.rule_group_sheet.open.set(true);
    }

    /// Dismisses the Rule Group creation/editing modal.
    pub fn close_rule_group_sheet(&self) {
        self.rule_group_sheet.open.set(false);
    }

    /// Validates and saves the Rule Group modal (`Create` / `Save Workspace as Group` / `Edit`).
    pub fn commit_rule_group_sheet(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        let name = self
            .rule_group_sheet
            .name_draft
            .get_untracked()
            .trim()
            .to_string();
        let rule_body = self
            .rule_group_sheet
            .rules_draft
            .get_untracked()
            .trim()
            .to_string();
        if name.is_empty() || rule_body.is_empty() {
            self.notify(
                "请输入分组名称和规则内容",
                "Enter both a group name and rules",
                true,
            );
            return;
        }
        let orig = self.rule_group_sheet.editing_original_name.get_untracked();
        if let Some(orig_name) = orig {
            let duplicate = self.rule_groups.with_untracked(|gs| {
                gs.iter().any(|g| {
                    !g.name.eq_ignore_ascii_case(&orig_name) && g.name.eq_ignore_ascii_case(&name)
                })
            });
            if duplicate {
                self.notify("分组名称已存在", "Group name already exists", true);
                return;
            }
            self.rule_groups.update(|gs| {
                if let Some(slot) = gs
                    .iter_mut()
                    .find(|g| g.name.eq_ignore_ascii_case(&orig_name))
                {
                    slot.name = name;
                    slot.rules = rule_body.clone();
                }
                *gs = sanitize_bridge_rule_groups(std::mem::take(gs));
            });
            self.rule_group_sheet.open.set(false);
            self.sync_rule_groups_to_vpn();
            let bad = rules::invalid_rule_lines(&rule_body);
            if bad.is_empty() {
                self.notify("已更新规则分组", "Rule group updated", false);
            } else {
                self.notify(
                    "已更新分组（注意存在未识别行）",
                    "Group updated (check unrecognized lines)",
                    true,
                );
            }
            return;
        }

        let current = self.rule_groups.get_untracked();
        let already_exists = current.iter().any(|g| g.name.eq_ignore_ascii_case(&name));
        if !already_exists && current.len() >= RULE_GROUP_CAP {
            self.notify(
                &format!("最多支持 {RULE_GROUP_CAP} 个规则分组"),
                &format!("Up to {RULE_GROUP_CAP} rule groups supported"),
                true,
            );
            return;
        }
        let next = from_core_groups(upsert_rule_group(
            &to_core_groups(&current),
            &name,
            &rule_body,
            true,
        ));
        self.rule_groups.set(next);
        self.rule_group_sheet.open.set(false);

        if self.rule_group_sheet.from_workspace.get_untracked()
            && self
                .rule_group_sheet
                .clear_workspace_on_save
                .get_untracked()
        {
            self.rules_text.set(String::new());
            self.applied_rules_text.set(String::new());
        }
        self.sync_rule_groups_to_vpn();
        let bad = rules::invalid_rule_lines(&rule_body);
        if bad.is_empty() {
            self.notify("已保存并启用分组", "Rule group saved & enabled", false);
        } else {
            self.notify(
                "已保存并启用分组（注意存在未识别行）",
                "Group saved & enabled (check unrecognized lines)",
                true,
            );
        }
    }

    /// Appends the group currently open in Edit Group into the scratch workspace editor.
    pub fn copy_editing_group_to_workspace(&self) {
        let body = self
            .rule_group_sheet
            .rules_draft
            .get_untracked()
            .trim()
            .to_string();
        self.rule_group_sheet.open.set(false);
        if !body.is_empty() {
            self.append_rule_snippet(&body);
        }
        self.notify("已载入到编辑区", "Copied to workspace editor", false);
    }

    /// Deletes the named rule group, closes the edit sheet, and updates VPN + disk prefs.
    pub fn delete_rule_group(&self, group_name: &str) {
        let before = self.rule_groups.with_untracked(Vec::len);
        self.rule_groups.update(|gs| {
            gs.retain(|g| !g.name.eq_ignore_ascii_case(group_name));
        });
        let after = self.rule_groups.with_untracked(Vec::len);
        self.rule_group_sheet.open.set(false);
        if after != before {
            self.sync_rule_groups_to_vpn();
            self.notify("已删除规则分组", "Rule group deleted", false);
        }
    }
}
