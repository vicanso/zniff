//! State management and `A -> B` transition reset/retention for the 1-tap
//! "Create Rule for This Flow" builder sheet.

use nsh_core::prelude::*;

pub use crate::quick_rule_syntax::{
    BLOCK_PRESETS, DELAY_PRESETS, HEADER_PRESETS, JSON_MOCK_PRESETS, MOCK_STATUS_PRESETS,
    MockSubKind, QuickRuleDraftSnapshot, QuickRuleKind, build_quick_rule_line, normalize_rule_path,
    quick_rule_target,
};
use crate::quick_rule_syntax::{DEFAULT_BLOCK_MODE, DEFAULT_DELAY_SPEC, DEFAULT_MOCK_STATUS};
use crate::state::MobileAppState;

/// Reactive signals backing the "Create Rule for This Flow" modal bottom sheet.
#[derive(Clone, Copy)]
pub struct QuickRuleSheetSignals {
    pub open: Signal<bool>,
    pub source_flow_id: Signal<Option<u64>>,
    pub host: Signal<String>,
    pub path: Signal<String>,
    pub match_path_too: Signal<bool>,
    pub kind: Signal<QuickRuleKind>,
    pub delay_spec: Signal<String>,
    pub block_mode: Signal<String>,
    pub header_res: Signal<bool>,
    pub header_del: Signal<bool>,
    pub header_key: Signal<String>,
    pub header_val: Signal<String>,
    pub mock_sub: Signal<MockSubKind>,
    pub mock_status: Signal<String>,
    pub mock_json_path: Signal<String>,
    pub mock_json_val: Signal<String>,
    pub mock_replace_from: Signal<String>,
    pub mock_replace_to: Signal<String>,
}

fn read_sig<T: Clone + 'static>(sig: Signal<T>, tracked: bool) -> T {
    if tracked {
        sig.get()
    } else {
        sig.get_untracked()
    }
}

impl QuickRuleSheetSignals {
    pub(crate) fn new() -> Self {
        Self {
            open: signal(false),
            source_flow_id: signal(None),
            host: signal(String::new()),
            path: signal("/".to_string()),
            match_path_too: signal(false),
            kind: signal(QuickRuleKind::Delay),
            delay_spec: signal(DEFAULT_DELAY_SPEC.to_string()),
            block_mode: signal(DEFAULT_BLOCK_MODE.to_string()),
            header_res: signal(true),
            header_del: signal(false),
            header_key: signal(String::new()),
            header_val: signal(String::new()),
            mock_sub: signal(MockSubKind::Status),
            mock_status: signal(DEFAULT_MOCK_STATUS.to_string()),
            mock_json_path: signal(String::new()),
            mock_json_val: signal(String::new()),
            mock_replace_from: signal(String::new()),
            mock_replace_to: signal(String::new()),
        }
    }

    fn snapshot_with(&self, tracked: bool) -> QuickRuleDraftSnapshot {
        QuickRuleDraftSnapshot {
            host: read_sig(self.host, tracked),
            path: read_sig(self.path, tracked),
            match_path_too: read_sig(self.match_path_too, tracked),
            kind: read_sig(self.kind, tracked),
            delay_spec: read_sig(self.delay_spec, tracked),
            block_mode: read_sig(self.block_mode, tracked),
            header_res: read_sig(self.header_res, tracked),
            header_del: read_sig(self.header_del, tracked),
            header_key: read_sig(self.header_key, tracked),
            header_val: read_sig(self.header_val, tracked),
            mock_sub: read_sig(self.mock_sub, tracked),
            mock_status: read_sig(self.mock_status, tracked),
            mock_json_path: read_sig(self.mock_json_path, tracked),
            mock_json_val: read_sig(self.mock_json_val, tracked),
            mock_replace_from: read_sig(self.mock_replace_from, tracked),
            mock_replace_to: read_sig(self.mock_replace_to, tracked),
        }
    }

    pub(crate) fn snapshot_tracked(&self) -> QuickRuleDraftSnapshot {
        self.snapshot_with(true)
    }

    pub(crate) fn snapshot_untracked(&self) -> QuickRuleDraftSnapshot {
        self.snapshot_with(false)
    }

    fn reset_action_fields(&self) {
        self.delay_spec.set(DEFAULT_DELAY_SPEC.to_string());
        self.block_mode.set(DEFAULT_BLOCK_MODE.to_string());
        self.header_res.set(true);
        self.header_del.set(false);
        self.header_key.set(String::new());
        self.header_val.set(String::new());
        self.reset_mock_subfields();
        self.mock_sub.set(MockSubKind::Status);
    }

    fn reset_mock_subfields(&self) {
        self.mock_status.set(DEFAULT_MOCK_STATUS.to_string());
        self.mock_json_path.set(String::new());
        self.mock_json_val.set(String::new());
        self.mock_replace_from.set(String::new());
        self.mock_replace_to.set(String::new());
    }
}

impl MobileAppState {
    /// Opens the 1-tap rule builder sheet pre-seeded from `flow_id`, resetting incompatible prior drafts.
    pub fn open_quick_rule_for_flow(&self, flow_id: u64) {
        self.pending_menu_sheet.set(None);
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        let Some(flow) = self.store.borrow().flow_meta_detail(flow_id) else {
            return;
        };
        let host = flow.host.trim().to_string();
        if flow.is_marker() || host.is_empty() {
            self.notify(
                "该条目缺少域名，无法生成规则",
                "Selected flow has no host for rules",
                true,
            );
            return;
        }
        dismiss_keyboard();
        self.quick_rule.source_flow_id.set(Some(flow_id));
        self.quick_rule.host.set(host);
        self.quick_rule.path.set(normalize_rule_path(&flow.path));
        self.quick_rule.match_path_too.set(false);
        self.quick_rule.kind.set(QuickRuleKind::Delay);
        self.quick_rule.reset_action_fields();
        self.quick_rule.open.set(true);
    }

    /// Single transition entrypoint switching `QuickRuleKind` (`A -> B`),
    /// preserving target identity (`host`/`path`/`match_path_too`) while resetting action fields.
    pub fn switch_quick_rule_kind(&self, next: QuickRuleKind) {
        if self.quick_rule.kind.get_untracked() == next {
            return;
        }
        dismiss_keyboard();
        self.quick_rule.reset_action_fields();
        self.quick_rule.kind.set(next);
    }

    /// Switches `MockSubKind` while preserving target identity and resetting sibling mock inputs.
    pub fn switch_mock_subkind(&self, next: MockSubKind) {
        if self.quick_rule.mock_sub.get_untracked() == next {
            return;
        }
        dismiss_keyboard();
        self.quick_rule.reset_mock_subfields();
        self.quick_rule.mock_sub.set(next);
    }

    /// Toggles whether the generated rule targets `host` alone or `host + normalized path`.
    pub fn set_quick_rule_match_path(&self, match_path_too: bool) {
        self.quick_rule.match_path_too.set(match_path_too);
    }

    /// Dismisses keyboard focus and closes the quick rule builder sheet cleanly.
    pub fn close_quick_rule_sheet(&self) {
        dismiss_keyboard();
        self.quick_rule.open.set(false);
    }

    /// Tracked helper returning the live validated rule line (for reactive previews & Save enablement).
    pub fn generated_quick_rule_line(&self) -> Option<String> {
        build_quick_rule_line(&self.quick_rule.snapshot_tracked())
    }

    /// Appends the validated generated rule to `rules_text`, persists prefs, and hot-reloads VPN.
    pub fn apply_quick_rule_sheet(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        let Some(line) = build_quick_rule_line(&self.quick_rule.snapshot_untracked()) else {
            self.notify(
                "请填写完整且合法的规则参数",
                "Enter valid rule parameters first",
                true,
            );
            return;
        };
        let mut updated = self.rules_text.get_untracked();
        if !updated.trim().is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&line);
        self.rules_text.set(updated);
        self.close_quick_rule_sheet();
        let _ = self.sync_rules_to_vpn();
        self.notify("已添加规则并生效", "Rule added & applied", false);
    }
}
