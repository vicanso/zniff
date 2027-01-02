//! Onboarding VPN disclosure, 3-step CA setup, untrusted start guard, offline trust verification,
//! `.p12` reload, and sample/HAR import state transitions for `MobileAppState`.

use nsh_core::{JsonValue, prelude::*};
use zniff_core::i18n::{Lang, t};
use zniff_core::{rules, sample_har};

use crate::ca_manager::{
    CaStateSnapshot, CaStatusKind, TlsProbeState, build_install_command, load_ca_snapshot,
    run_tls_probe,
};
use crate::host_bridge::{
    BridgeRuleGroup, CaProbePlatformPayload, HostCommand, MobileCaptureMode, MobileDnsMode,
    VpnStartPayload,
};
use crate::state::{MobileAppState, MobileTab};
use crate::state_tls_bypass::effective_mobile_bypass_text;
use crate::sync_client::PairedDesktop;

impl MobileAppState {
    /// Toggles VPN capture, gating first start on privacy disclosure and Local MITM on CA trust.
    pub fn toggle_vpn_capture(&self) {
        if self.capturing.get_untracked() {
            self.host.post(HostCommand::VpnStop);
            self.capturing.set(false);
            self.passthrough_all_tls.set(false);
            self.vpn_memory_pressure.set(false);
            return;
        }
        if !self.vpn_disclosure_accepted.get_untracked() {
            self.vpn_disclosure_open.set(true);
            return;
        }
        if self.should_open_ca_guard() {
            self.ca_guard_open.set(true);
            return;
        }
        self.start_vpn_capture_with_passthrough(false);
    }

    /// Dismisses the VPN disclosure sheet without accepting or emitting `VpnStart`.
    pub fn cancel_vpn_disclosure(&self) {
        self.vpn_disclosure_open.set(false);
    }

    /// Records user consent for VPN capture, persists `mobile-prefs.json`, and guards untrusted MITM.
    pub fn accept_vpn_disclosure(&self) {
        self.vpn_disclosure_accepted.set(true);
        self.vpn_disclosure_open.set(false);
        if self.should_open_ca_guard() {
            self.persist_prefs();
            self.ca_guard_open.set(true);
            return;
        }
        if !self.start_vpn_capture_with_passthrough(false) {
            self.persist_prefs();
        }
    }

    /// Hides the 3-step HTTPS setup banner for the current session.
    pub fn dismiss_ca_banner(&self) {
        self.ca_banner_dismissed.set(true);
    }

    /// Closes the Untrusted CA Start Guard sheet without emitting `VpnStart`.
    pub fn cancel_ca_guard(&self) {
        self.ca_guard_open.set(false);
    }

    /// Switches directly to the Settings tab to review CA installation & trust instructions.
    pub fn open_ca_settings_guide(&self) {
        self.switch_tab(MobileTab::Settings);
    }

    /// Opens the Android CA Setup Guide sheet and triggers a silent `AndroidCAStore` refresh.
    pub fn open_android_ca_guide_sheet(&self) {
        self.ca_guide.open.set(true);
        self.probe_android_ca_store(false);
    }

    /// Dismisses the Android CA Setup Guide sheet cleanly.
    pub fn close_android_ca_guide_sheet(&self) {
        self.ca_guide.open.set(false);
    }

    /// Runs `HostCommand::CaProbePlatform` (`AndroidCAStore`) first; if unhandled (`iOS`/mock),
    /// falls back to `https://zniff.local/probe` when capturing or offline guidance when idle.
    pub fn verify_https_ca(&self) {
        if self.ca_guide.probing.get_untracked()
            || self
                .ca_state
                .with_untracked(|c| matches!(c.tls_probe, TlsProbeState::Probing))
        {
            return;
        }
        self.ca_guide.probing.set(true);
        self.ca_state
            .update(|ca| ca.tls_probe = TlsProbeState::Probing);
        let st = self.clone();
        let sha256_fingerprint = self
            .ca_state
            .with_untracked(|c| c.fingerprint_sha256.clone());
        self.root_owner.run(move || {
            spawn(async move {
                let cmd =
                    HostCommand::CaProbePlatform(CaProbePlatformPayload { sha256_fingerprint });
                let res = st.host.call(cmd).await;
                st.ca_guide.probing.set(false);
                if let Ok(reply) = res
                    && reply.get("handled").and_then(JsonValue::as_bool) == Some(true)
                {
                    st.apply_platform_ca_probe_reply(&reply, true);
                    return;
                }
                if !st.capturing.get_untracked() {
                    st.verify_https_offline();
                    return;
                }
                let probe = run_tls_probe(None).await;
                let trusted = matches!(probe, TlsProbeState::Trusted(_));
                st.ca_state.update(|ca| {
                    ca.tls_probe = probe.clone();
                    if trusted {
                        ca.os_trusted = true;
                        ca.trust_status = CaStatusKind::Trusted;
                    }
                });
            });
        });
    }

    /// Queries native platform CA store (`AndroidCAStore`) via `CaProbePlatform` without local probe.
    pub fn probe_android_ca_store(&self, notify_toast: bool) {
        if self.ca_guide.probing.get_untracked() {
            return;
        }
        self.ca_guide.probing.set(true);
        let st = self.clone();
        let sha256_fingerprint = self
            .ca_state
            .with_untracked(|c| c.fingerprint_sha256.clone());
        self.root_owner.run(move || {
            spawn(async move {
                let cmd =
                    HostCommand::CaProbePlatform(CaProbePlatformPayload { sha256_fingerprint });
                let res = st.host.call(cmd).await;
                st.ca_guide.probing.set(false);
                if let Ok(reply) = res
                    && reply.get("handled").and_then(JsonValue::as_bool) == Some(true)
                {
                    st.apply_platform_ca_probe_reply(&reply, notify_toast);
                }
            });
        });
    }

    fn apply_platform_ca_probe_reply(&self, reply: &JsonValue, notify_toast: bool) {
        let lang = self.lang();
        let trusted = reply
            .get("trusted")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let scope = reply
            .get("scope")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if trusted { "user" } else { "none" })
            .to_string();
        let detail = reply
            .get("detail")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .unwrap_or("");
        if let Some(allow) = reply
            .get("allow_root_ca_helper")
            .and_then(JsonValue::as_bool)
        {
            self.ca_guide.allow_root_ca_helper.set(allow);
        }
        if let Some(info) = reply.get("helper_info").and_then(JsonValue::as_str) {
            self.ca_guide.helper_info.set(info.to_string());
        }
        self.ca_guide.trust_scope.set(Some(scope.clone()));
        let probe_msg = if trusted {
            android_trusted_scope_label(&scope, lang).to_string()
        } else if !detail.is_empty() {
            detail.to_string()
        } else {
            t(
                lang,
                "未在 AndroidCAStore 中检测到 zniff CA",
                "zniff CA not found in AndroidCAStore",
            )
            .to_string()
        };
        self.ca_state.update(|ca| {
            ca.os_trusted = trusted;
            if trusted {
                ca.trust_status = CaStatusKind::Trusted;
                ca.tls_probe = TlsProbeState::Trusted(probe_msg.clone());
                ca.last_error = None;
            } else {
                ca.trust_status = CaStatusKind::NotInstalled;
                ca.tls_probe = TlsProbeState::Untrusted(probe_msg.clone());
                ca.last_error = Some(probe_msg.clone());
            }
        });
        if notify_toast {
            self.notify_raw(probe_msg, false);
        }
    }

    /// Dispatches the OS root CA profile/KeyChain installer command and shows confirmation.
    pub fn install_ca_profile(&self) {
        let lang = self.lang();
        match build_install_command(&self.ca_dir, lang) {
            Ok(cmd) => {
                self.host.post(cmd);
                self.notify("已唤起系统证书安装", "Opened system CA installer", false);
            }
            Err(err) => self.notify_raw(err, true),
        }
    }

    /// Handles `Set Up HTTPS Certificate (Recommended)` from the Untrusted CA Start Guard.
    pub fn setup_ca_from_guard(&self) {
        self.ca_guard_open.set(false);
        let not_installed = self
            .ca_state
            .with_untracked(|c| c.trust_status == CaStatusKind::NotInstalled);
        self.switch_tab(MobileTab::Settings);
        if not_installed {
            self.install_ca_profile();
        }
    }

    /// Starts VPN capture in TLS passthrough (`bypass_text = "*"`) without breaking HTTPS apps.
    pub fn start_passthrough_from_guard(&self) {
        self.ca_guard_open.set(false);
        self.start_vpn_capture_with_passthrough(true);
    }

    /// Starts full `LocalMitm` capture even though `zniff CA` is not yet marked trusted.
    pub fn start_mitm_anyway_from_guard(&self) {
        self.ca_guard_open.set(false);
        self.start_vpn_capture_with_passthrough(false);
    }

    /// Reloads CA metadata from `ca_dir` while preserving host-reported trust for the same cert.
    pub fn reload_ca_preserving_trust(&self) {
        let next = self.load_ca_snapshot_preserving_trust();
        self.ca_state.set(next);
    }

    /// Performs an offline CA trust check without probing `https://zniff.local/probe` when VPN is off.
    pub fn verify_https_offline(&self) {
        let mut next = self.load_ca_snapshot_preserving_trust();
        let lang = self.lang();
        if next.os_trusted {
            let msg = match lang {
                Lang::Zh => "系统已信任（开启抓包可做连通探测）",
                Lang::En => "Trusted by OS (start capture for live probe)",
            }
            .to_string();
            next.tls_probe = TlsProbeState::Trusted(msg.clone());
            self.ca_state.set(next);
            self.notify_raw(msg, false);
        } else {
            let msg = match (next.trust_status, lang) {
                (CaStatusKind::InstalledUntrusted, Lang::Zh) => {
                    "请在「证书信任设置」中启用完全信任"
                }
                (CaStatusKind::InstalledUntrusted, Lang::En) => {
                    "Enable Full Trust in Certificate Trust Settings"
                }
                (_, Lang::Zh) => "请先安装描述文件并在系统设置中完全信任",
                (_, Lang::En) => "Install CA profile and enable Full Trust in Settings",
            }
            .to_string();
            next.tls_probe = TlsProbeState::Untrusted(msg.clone());
            self.ca_state.set(next);
            self.notify_raw(msg, false);
        }
    }

    /// Completes a `.p12` CA swap (file picker or Base64), clears sensitive inputs,
    /// refreshes fingerprint immediately, and restarts an active `LocalMitm` tunnel.
    pub(crate) async fn finish_ca_p12_import(&self, trusted_override: Option<bool>) {
        let mut snap = load_ca_snapshot(&self.ca_dir);
        apply_ca_trust_override(&mut snap, trusted_override);
        self.ca_state.set(snap);
        self.p12_sheet_open.set(false);
        self.p12_password.set(String::new());
        self.p12_paste_b64.set(String::new());

        if self.capturing.get_untracked()
            && self.capture_mode.get_untracked() == MobileCaptureMode::LocalMitm
        {
            let was_passthrough = self.passthrough_all_tls.get_untracked();
            match self.host.call(HostCommand::VpnStop).await {
                Ok(_) => {
                    let _ = self.start_vpn_capture_with_passthrough(was_passthrough);
                    self.notify(
                        "已切换 CA 证书并重载 VPN",
                        "Imported CA & reloaded VPN",
                        false,
                    );
                }
                Err(err) => self.notify_raw(err, true),
            }
        } else {
            self.notify("已切换新 CA 证书", "Imported CA from .p12", false);
        }
    }

    /// Loads the built-in 7-flow `*.vicanso.dev` sample session for zero-setup exploration.
    pub fn load_sample_session(&self) {
        let count = self
            .store
            .borrow_mut()
            .import_flows(sample_har::sample_har_flows());
        self.apply_imported_session_view();
        self.notify(
            &format!("已载入 {count} 条示例请求"),
            &format!("Loaded {count} sample flows"),
            false,
        );
    }

    /// Imports an external `.har` document sent from iOS / Android Open-in-App handlers.
    pub fn import_external_har(&self, filename: &str, har_json: &str) {
        let res = self.store.borrow_mut().import_har_json(har_json);
        match res {
            Ok(0) => {
                self.notify(
                    "HAR 文件中未包含可导入的请求",
                    "No importable HTTP flows found in HAR file",
                    true,
                );
            }
            Ok(count) => {
                self.apply_imported_session_view();
                let label = filename.trim();
                let display = if label.is_empty() {
                    "capture.har"
                } else {
                    label
                };
                self.notify(
                    &format!("已导入 {count} 条请求（{display}）"),
                    &format!("Imported {count} flows ({display})"),
                    false,
                );
            }
            Err(err) => {
                self.notify(
                    &format!("导入 HAR 失败：{err}"),
                    &format!("Failed to import HAR: {err}"),
                    true,
                );
            }
        }
    }

    fn apply_imported_session_view(&self) {
        self.switch_tab(MobileTab::Capture);
        self.pop_detail_route();
        let had_filter = self.filter.with_untracked(|f| !f.trim().is_empty())
            || self.filter_draft.with_untracked(|f| !f.trim().is_empty());
        if had_filter {
            self.filter.set(String::new());
            self.filter_draft.set(String::new());
            self.persist_prefs();
        }
        self.refresh_rows_from_store();
        let facets = self.store.borrow().facets("");
        self.facets.set(facets);
        self.facets_dirty.set(false);
        let catalog = self.store.borrow().filter_catalog();
        self.filter_catalog.set(catalog);
        self.catalog_dirty.set(false);
    }

    fn should_open_ca_guard(&self) -> bool {
        self.capture_mode.get_untracked() == MobileCaptureMode::LocalMitm
            && self
                .ca_state
                .with_untracked(|c| c.trust_status != CaStatusKind::Trusted)
    }

    fn load_ca_snapshot_preserving_trust(&self) -> CaStateSnapshot {
        let prev = self.ca_state.get_untracked();
        let mut next = load_ca_snapshot(&self.ca_dir);
        if next.loaded
            && !next.fingerprint_sha256.is_empty()
            && next.fingerprint_sha256 == prev.fingerprint_sha256
            && next.trust_status != CaStatusKind::Trusted
        {
            if prev.os_trusted || prev.trust_status == CaStatusKind::Trusted {
                next.os_trusted = true;
                next.trust_status = CaStatusKind::Trusted;
            } else if prev.trust_status == CaStatusKind::InstalledUntrusted
                && next.trust_status == CaStatusKind::NotInstalled
            {
                next.trust_status = CaStatusKind::InstalledUntrusted;
            }
        }
        next
    }

    fn start_vpn_capture_with_passthrough(&self, passthrough_tls: bool) -> bool {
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
        let passthrough = passthrough_tls && mode == MobileCaptureMode::LocalMitm;
        let raw_rules = self.rules_text.get_untracked();
        let effective_rules = combine_mobile_rules(&raw_rules, &self.rule_groups.get_untracked());
        self.applied_rules_text.set(raw_rules);
        self.passthrough_all_tls.set(passthrough);
        self.persist_prefs();
        self.host.post(HostCommand::VpnStart(VpnStartPayload {
            mode,
            ring_dir: self.ring_dir.to_string_lossy().into_owned(),
            ca_dir: self.ca_dir.to_string_lossy().into_owned(),
            allow_hosts: self.allow_hosts_text.get_untracked(),
            rules_text: effective_rules,
            bypass_text: effective_mobile_bypass_text(
                self.bypass_mode_only.get_untracked(),
                &self.bypass_hosts_text.get_untracked(),
                self.system_pinning_bypass.get_untracked(),
                passthrough,
            ),
            dns_mode: self.dns_mode.get_untracked(),
            drop_quic_on_fakedns: self.block_quic.get_untracked(),
            bridge,
        }));
        self.capturing.set(true);
        true
    }

    /// Updates DNS strategy (`FakeDNS` vs `RelayAndSnoop`), persisting immediately and warning if capturing.
    pub fn set_dns_mode(&self, next: MobileDnsMode) {
        if self.dns_mode.get_untracked() != next {
            self.dns_mode.set(next);
            self.persist_prefs();
            self.notify_capture_restart_if_active();
        }
    }

    /// Toggles QUIC (`UDP:443`) fallback blocking, persisting immediately and warning if capturing.
    pub fn set_block_quic(&self, enabled: bool) {
        if self.block_quic.get_untracked() != enabled {
            self.block_quic.set(enabled);
            self.persist_prefs();
            self.notify_capture_restart_if_active();
        }
    }

    fn notify_capture_restart_if_active(&self) {
        if self.capturing.get_untracked() {
            self.notify(
                "已保存设置，重启抓包后生效",
                "Saved; restart capture to apply",
                false,
            );
        }
    }
}

/// Returns localized Android CA store label matching `CaTrustHelper.TrustProbeResult.scope`.
pub fn android_trusted_scope_label(scope: &str, lang: Lang) -> &'static str {
    match (scope, lang) {
        ("system", Lang::Zh) => "Android 系统证书库（System CA）",
        ("system", Lang::En) => "Android System CA Store",
        (_, Lang::Zh) => "Android 用户证书库（User CA）",
        (_, Lang::En) => "Android User CA Store",
    }
}

fn apply_ca_trust_override(snap: &mut CaStateSnapshot, trusted_override: Option<bool>) {
    match trusted_override {
        Some(true) => {
            snap.os_trusted = true;
            snap.trust_status = CaStatusKind::Trusted;
        }
        Some(false) => {
            snap.os_trusted = false;
            if snap.trust_status == CaStatusKind::Trusted {
                snap.trust_status = CaStatusKind::NotInstalled;
            }
        }
        None => {}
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
