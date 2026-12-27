//! Onboarding VPN privacy disclosure & capture-gating state transitions for `MobileAppState`.
//!
//! Enforces Apple App Store Guideline 5.4 consent before the first `HostCommand::VpnStart`
//! and centralizes consent persistence and Desktop Bridge prerequisites in a single path.

use zniff_core::rules;

use crate::host_bridge::{BridgeRuleGroup, HostCommand, MobileCaptureMode, VpnStartPayload};
use crate::state::MobileAppState;
use crate::sync_client::PairedDesktop;

impl MobileAppState {
    /// Toggles VPN capture, opening the prominent VPN disclosure sheet before the first start.
    pub fn toggle_vpn_capture(&self) {
        if self.capturing.get_untracked() {
            self.host.post(HostCommand::VpnStop);
            self.capturing.set(false);
            return;
        }
        if !self.vpn_disclosure_accepted.get_untracked() {
            self.vpn_disclosure_open.set(true);
            return;
        }
        self.start_vpn_capture_if_ready();
    }

    /// Dismisses the VPN disclosure sheet without accepting or emitting `VpnStart`.
    pub fn cancel_vpn_disclosure(&self) {
        self.vpn_disclosure_open.set(false);
    }

    /// Records user consent for VPN capture, persists `mobile-prefs.json`, and starts capture.
    pub fn accept_vpn_disclosure(&self) {
        self.vpn_disclosure_accepted.set(true);
        self.vpn_disclosure_open.set(false);
        if !self.start_vpn_capture_if_ready() {
            self.persist_prefs();
        }
    }

    fn start_vpn_capture_if_ready(&self) -> bool {
        let mode = self.capture_mode.get_untracked();
        let bridge = if mode == MobileCaptureMode::DesktopBridge {
            self.paired
                .with_untracked(|p| p.as_ref().map(PairedDesktop::to_bridge_target))
        } else {
            None
        };
        if mode == MobileCaptureMode::DesktopBridge && bridge.is_none() {
            self.notify(
                "请先在「协同」页配对桌面端再启用桌面桥接模式",
                "Pair a desktop in the Sync tab before starting Desktop Bridge",
                true,
            );
            return false;
        }
        let raw_rules = self.rules_text.get_untracked();
        let effective_rules = combine_mobile_rules(&raw_rules, &self.rule_groups.get_untracked());
        self.applied_rules_text.set(raw_rules);
        self.persist_prefs();
        self.host.post(HostCommand::VpnStart(VpnStartPayload {
            mode,
            ring_dir: self.ring_dir.to_string_lossy().into_owned(),
            ca_dir: self.ca_dir.to_string_lossy().into_owned(),
            allow_hosts: self.allow_hosts_text.get_untracked(),
            rules_text: effective_rules,
            dns_mode: self.dns_mode.get_untracked(),
            bridge,
        }));
        self.capturing.set(true);
        true
    }
}

fn combine_mobile_rules(workspace: &str, groups: &[BridgeRuleGroup]) -> String {
    let converted: Vec<zniff_core::config::RuleGroup> = groups
        .iter()
        .map(|g| zniff_core::config::RuleGroup {
            name: g.name.clone(),
            enabled: g.enabled,
            rules: g.rules.clone(),
        })
        .collect();
    rules::combine_effective_rules_text(&converted, workspace)
}
