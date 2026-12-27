//! Capture-list triage actions: session divider markers, host focus/mute filters, and per-row quick actions.

use std::rc::Rc;
use std::sync::Arc;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::session::normalize_filter_pipes;
use zniff_ui::context::set_clipboard;
use zniff_ui::filter_tokens::{extract_host_or, set_host_or, split_ui_or_items};
use zniff_ui::icon::Glyph;

use crate::header_actions::MobileMenuEntry;
use crate::host_bridge::{HostCommand, ShareExportHarPayload};
use crate::session_store::MobileFlowRow;
use crate::state::{MobileAppState, PendingMenuSheet};

/// Removes conflicting positive `host:` / `domain:` entries for `host` and appends
/// `-host:<host>` once when not already negated in `current`.
pub fn append_mute_host_filter(current: &str, host: &str) -> String {
    let target = host.trim();
    if target.is_empty() {
        return current.trim().to_string();
    }
    let mut positive_hosts = split_ui_or_items(&extract_host_or(current));
    positive_hosts.retain(|item| !item.eq_ignore_ascii_case(target));
    let cleaned = set_host_or(current, &positive_hosts.join(" | "));
    let normalized = normalize_filter_pipes(&cleaned);
    let already_muted = normalized.split_whitespace().any(|tok| {
        let lower = tok.to_ascii_lowercase();
        lower
            .strip_prefix("-host:")
            .or_else(|| lower.strip_prefix("-domain:"))
            .is_some_and(|rest| {
                split_ui_or_items(rest)
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(target))
            })
    });
    if already_muted {
        return normalized;
    }
    let token = format!("-host:{target}");
    if normalized.is_empty() {
        token
    } else {
        format!("{normalized} {token}")
    }
}

impl MobileAppState {
    /// Inserts a chronological divider marker row into the session without inflating flow count.
    pub fn insert_session_marker(&self, label: Option<&str>) -> u64 {
        let default_label = match self.lang() {
            Lang::Zh => "分隔标记",
            Lang::En => "Marker",
        };
        let clean = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_label)
            .to_string();
        let id = self.store.borrow_mut().insert_marker(clean);
        self.refresh_rows_from_store();
        self.notify("已插入分隔标记", "Session marker inserted", false);
        id
    }

    /// Toggles pin status on `flow_id` without altering current detail selection or route stack.
    pub fn toggle_flow_pin(&self, flow_id: u64) -> bool {
        let pinned = self.store.borrow_mut().toggle_pin(flow_id);
        let new_rev = self.store.borrow().flow_rev(flow_id);
        self.refresh_rows_from_store();
        self.detail_flow.update(|opt| {
            if let Some(snap) = opt
                && snap.0.id == flow_id
            {
                let flow = Arc::make_mut(&mut snap.0);
                flow.pinned = pinned;
                if let Some(rev) = new_rev {
                    flow.rev = rev;
                }
            }
        });
        pinned
    }

    /// Replaces the active filter with `host:<host>`, updates `filter_draft`, refreshes, and saves prefs.
    pub fn filter_only_host(&self, host: &str) {
        let clean = host.trim();
        if clean.is_empty() {
            return;
        }
        let next = format!("host:{clean}");
        self.filter.set(next.clone());
        self.filter_draft.set(next);
        self.refresh_rows_from_store();
        self.persist_prefs();
        self.notify(
            &format!("已过滤仅看 {clean}"),
            &format!("Filtered to {clean}"),
            false,
        );
    }

    /// Removes positive `host:<host>` conflicts, appends `-host:<host>` once, refreshes, and saves prefs.
    pub fn mute_host_in_filter(&self, host: &str) {
        let clean = host.trim();
        if clean.is_empty() {
            return;
        }
        let next = append_mute_host_filter(&self.filter.get_untracked(), clean);
        self.filter.set(next.clone());
        self.filter_draft.set(next);
        self.refresh_rows_from_store();
        self.persist_prefs();
        self.notify(&format!("已屏蔽 {clean}"), &format!("Muted {clean}"), false);
    }

    /// Copies `flow_id`'s full URL without changing detail selection.
    pub fn copy_flow_url(&self, flow_id: u64) {
        if let Some(flow) = self.store.borrow().flow_meta_detail(flow_id)
            && !flow.url.is_empty()
        {
            set_clipboard(flow.url);
            self.notify("已复制 URL", "Copied URL", false);
        }
    }

    /// Copies `flow_id`'s cURL command without changing detail selection.
    pub fn copy_flow_curl(&self, flow_id: u64) {
        if let Some(cmd) = self.store.borrow().curl_command(flow_id) {
            set_clipboard(cmd);
            self.notify("已复制 cURL", "Copied cURL", false);
        }
    }

    /// Opens the per-row quick actions bottom sheet pre-bound to `row`.
    pub fn open_flow_actions_sheet(&self, row: &MobileFlowRow) {
        if row.is_marker {
            return;
        }
        let lang = self.lang();
        let flow_id = row.id;
        let host = row.host.trim().to_string();
        let title = if host.is_empty() {
            SharedString::from(row.method.clone())
        } else {
            SharedString::from(format!("{} {}", row.method, host))
        };
        let mut items = Vec::with_capacity(8);
        items.push(self.build_pin_entry(flow_id, row.pinned, lang));
        if !host.is_empty() {
            items.push(self.build_only_host_entry(&host, lang));
            items.push(self.build_mute_host_entry(&host, lang));
            items.push(self.build_tls_scope_entry(&host, lang));
            items.push(self.build_quick_rule_entry(flow_id, lang));
        }
        items.push(self.build_copy_url_entry(flow_id, lang));
        items.push(self.build_copy_curl_entry(flow_id, lang));
        items.push(self.build_replay_entry(flow_id, lang));

        self.pending_menu_sheet.set(Some(PendingMenuSheet {
            tag: Rc::new(()),
            title,
            items,
        }));
    }

    fn build_pin_entry(&self, flow_id: u64, pinned: bool, lang: Lang) -> MobileMenuEntry {
        let label = match (pinned, lang) {
            (true, Lang::Zh) => "取消星标",
            (true, Lang::En) => "Unpin",
            (false, Lang::Zh) => "星标",
            (false, Lang::En) => "Pin",
        };
        let (sf_sym, glyph) = if pinned {
            ("star.slash", Glyph::StarFilled)
        } else {
            ("star", Glyph::Star)
        };
        let st = self.clone();
        MobileMenuEntry::new(label, move || {
            let _ = st.toggle_flow_pin(flow_id);
        })
        .symbol(sf_sym, glyph)
    }

    fn build_only_host_entry(&self, host: &str, lang: Lang) -> MobileMenuEntry {
        let label = match lang {
            Lang::Zh => format!("只看该域名（{host}）"),
            Lang::En => format!("Only {host}"),
        };
        let h = host.to_string();
        let st = self.clone();
        MobileMenuEntry::new(label, move || st.filter_only_host(&h))
            .symbol("line.3.horizontal.decrease.circle", Glyph::Search)
    }

    fn build_mute_host_entry(&self, host: &str, lang: Lang) -> MobileMenuEntry {
        let label = match lang {
            Lang::Zh => format!("屏蔽该域名（{host}）"),
            Lang::En => format!("Mute {host}"),
        };
        let h = host.to_string();
        let st = self.clone();
        MobileMenuEntry::new(label, move || st.mute_host_in_filter(&h))
            .symbol("eye.slash", Glyph::Close)
    }

    fn build_tls_scope_entry(&self, host: &str, lang: Lang) -> MobileMenuEntry {
        let mode_only = self.bypass_mode_only.get_untracked();
        let h = host.to_string();
        let st = self.clone();
        if mode_only {
            let label = match lang {
                Lang::Zh => format!("解密该域名（{host}）"),
                Lang::En => format!("Decrypt HTTPS for {host}"),
            };
            MobileMenuEntry::new(label, move || st.append_decrypt_host(&h))
                .symbol("lock.shield", Glyph::Shield)
        } else {
            let label = match lang {
                Lang::Zh => format!("TLS 直通该域名（{host}）"),
                Lang::En => format!("Bypass TLS for {host}"),
            };
            MobileMenuEntry::new(label, move || st.append_bypass_host(&h))
                .symbol("lock.open", Glyph::Shield)
        }
    }

    fn build_copy_url_entry(&self, flow_id: u64, lang: Lang) -> MobileMenuEntry {
        let label = match lang {
            Lang::Zh => "复制 URL",
            Lang::En => "Copy URL",
        };
        let st = self.clone();
        MobileMenuEntry::new(label, move || st.copy_flow_url(flow_id)).symbol("link", Glyph::Copy)
    }

    fn build_copy_curl_entry(&self, flow_id: u64, lang: Lang) -> MobileMenuEntry {
        let label = match lang {
            Lang::Zh => "复制 cURL",
            Lang::En => "Copy cURL",
        };
        let st = self.clone();
        MobileMenuEntry::new(label, move || st.copy_flow_curl(flow_id))
            .symbol("doc.on.doc", Glyph::Copy)
    }

    fn build_replay_entry(&self, flow_id: u64, lang: Lang) -> MobileMenuEntry {
        let label = match lang {
            Lang::Zh => "编辑并重放",
            Lang::En => "Edit & Resend",
        };
        let st = self.clone();
        MobileMenuEntry::new(label, move || st.open_replay_for_flow(flow_id))
            .symbol("arrow.clockwise", Glyph::Replay)
    }

    fn build_quick_rule_entry(&self, flow_id: u64, lang: Lang) -> MobileMenuEntry {
        let label = match lang {
            Lang::Zh => "创建规则…",
            Lang::En => "Create Rule…",
        };
        let st = self.clone();
        MobileMenuEntry::new(label, move || st.open_quick_rule_for_flow(flow_id))
            .symbol("wand.and.stars", Glyph::RuleRewrite)
    }

    /// Updates automatic credential redaction on HAR export and persists `mobile-prefs.json`.
    pub fn set_redact_export(&self, enabled: bool) {
        self.redact_export.set(enabled);
        self.persist_prefs();
    }

    /// Exports active-filter matching flows honoring the `redact_export` user preference.
    pub fn export_har_via_host(&self) {
        self.export_session_har_with_redact(self.redact_export.get_untracked());
    }

    /// Exports all non-marker flows matching the active filter with explicit `redact` control.
    pub fn export_session_har_with_redact(&self, redact: bool) {
        let filter = self.filter.get_untracked();
        let (count, har_json) = self.store.borrow().export_har_with_redact(&filter, redact);
        if count == 0 {
            self.notify("没有可导出的请求", "No matching flows to export", true);
            return;
        }
        let filename = if redact {
            "zniff-mobile-redacted.har"
        } else {
            "zniff-mobile.har"
        };
        self.host
            .post(HostCommand::ShareExportHar(ShareExportHarPayload {
                filename: filename.to_string(),
                har_json,
            }));
        let (zh, en) = format_export_count_toast(count, redact);
        self.notify(&zh, &en, false);
    }

    /// Exports only the currently selected `detail_flow` as a 1-entry HAR 1.2 file.
    pub fn export_selected_har_with_redact(&self, redact: bool) {
        let Some(id) = self
            .detail_flow
            .with_untracked(|opt| opt.as_ref().map(|snap| snap.0.id))
        else {
            self.notify("请先选择一条请求", "Select a flow to export", true);
            return;
        };
        let Some(har_json) = self
            .store
            .borrow()
            .export_single_har_with_redact(id, redact)
        else {
            self.notify(
                "该条目不可导出为 HAR",
                "Selected item cannot be exported as HAR",
                true,
            );
            return;
        };
        self.host
            .post(HostCommand::ShareExportHar(ShareExportHarPayload {
                filename: format!("zniff-flow-{id}.har"),
                har_json,
            }));
        if redact {
            self.notify(
                "已准备导出当前请求 HAR（已脱敏）",
                "Ready to export flow HAR (redacted)",
                false,
            );
        } else {
            self.notify(
                "已准备导出当前请求原始 HAR",
                "Ready to export flow HAR (raw)",
                false,
            );
        }
    }
}

fn format_export_count_toast(count: usize, redact: bool) -> (String, String) {
    let noun = if count == 1 { "flow" } else { "flows" };
    if redact {
        (
            format!("已准备导出 {count} 条请求（已脱敏）"),
            format!("Ready to export {count} {noun} (redacted)"),
        )
    } else {
        (
            format!("已准备导出 {count} 条原始请求"),
            format!("Ready to export {count} {noun} (raw)"),
        )
    }
}
