//! Mobile Pro license state, Play Billing v7 synchronization, offline Ed25519 verification,
//! and unified Pro feature-gating transitions for `MobileAppState`.

use std::cell::Cell;
use std::rc::Rc;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::license::{
    LicenseSummary, LicenseTier, ProFeature, clock_unix_secs, default_public_key,
    evaluate_license_with_pubkey,
};

use crate::host_bridge::{BillingPurchasePayload, BillingSnapshotPayload, HostCommand};
use crate::state::{MobileAppState, MobileTab};

pub const PLAY_PRODUCT_YEARLY: &str = "zniff_pro_yearly";
pub const PLAY_PRODUCT_LIFETIME: &str = "zniff_pro_lifetime";

/// Cached Google Play Billing inventory and entitlement snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayBillingState {
    pub billing_supported: bool,
    pub active: bool,
    pub product_id: String,
    pub formatted_price_yearly: String,
    pub formatted_price_lifetime: String,
}

/// Signal group owning dual-channel distribution state (`play` vs `github` / `ios`).
#[derive(Clone)]
pub struct ProStateSignals {
    pub commercial_enabled: Signal<bool>,
    pub distribution_channel: Signal<String>,
    pub trial_started_at: Signal<u64>,
    pub license_key: Signal<String>,
    pub license_draft: Signal<String>,
    pub license_error: Signal<Option<String>>,
    pub license_pubkey: Rc<Cell<[u8; 32]>>,
    pub play_billing: Signal<PlayBillingState>,
    pub billing_busy: Signal<bool>,
    pub license_summary: Signal<LicenseSummary>,
}

impl ProStateSignals {
    pub(crate) fn new(
        channel: String,
        trial_started_at: u64,
        license_key: String,
        commercial_enabled: bool,
    ) -> Self {
        let pubkey = default_public_key();
        let summary = if commercial_enabled {
            let key_arg = if channel == "play" {
                ""
            } else {
                license_key.as_str()
            };
            evaluate_license_with_pubkey(trial_started_at, key_arg, clock_unix_secs(), &pubkey)
        } else {
            LicenseSummary::unrestricted()
        };
        Self {
            commercial_enabled: signal(commercial_enabled),
            distribution_channel: signal(channel),
            trial_started_at: signal(trial_started_at),
            license_key: signal(license_key),
            license_draft: signal(String::new()),
            license_error: signal(None),
            license_pubkey: Rc::new(Cell::new(pubkey)),
            play_billing: signal(PlayBillingState::default()),
            billing_busy: signal(false),
            license_summary: signal(summary),
        }
    }
}

impl MobileAppState {
    pub fn is_play_channel(&self) -> bool {
        self.pro
            .distribution_channel
            .with_untracked(|c| c == "play")
    }

    pub fn set_license_pubkey(&self, pubkey: [u8; 32]) {
        self.pro.license_pubkey.set(pubkey);
        self.recompute_license_summary();
    }

    pub fn recompute_license_summary(&self) {
        if !self.pro.commercial_enabled.get_untracked() {
            self.pro.license_summary.set(LicenseSummary::unrestricted());
            return;
        }
        let channel = self.pro.distribution_channel.get_untracked();
        let trial = self.pro.trial_started_at.get_untracked();
        let key = self.pro.license_key.get_untracked();
        let pubkey = self.pro.license_pubkey.get();
        let play = self.pro.play_billing.get_untracked();

        let offline_arg = if channel == "play" { "" } else { key.as_str() };
        let mut summary =
            evaluate_license_with_pubkey(trial, offline_arg, clock_unix_secs(), &pubkey);
        if channel == "play" && play.active {
            summary.tier = LicenseTier::ProLicensed;
            summary.invalid_error = None;
        }
        self.pro.license_summary.set(summary);
    }

    pub fn apply_billing_snapshot(&self, snap: &BillingSnapshotPayload) {
        let norm = snap.channel.trim().to_ascii_lowercase();
        if matches!(norm.as_str(), "play" | "github" | "ios") {
            self.pro.distribution_channel.set(norm);
        }
        self.pro.play_billing.set(PlayBillingState {
            billing_supported: snap.billing_supported,
            active: snap.active,
            product_id: snap.product_id.clone(),
            formatted_price_yearly: snap.formatted_price_yearly.clone(),
            formatted_price_lifetime: snap.formatted_price_lifetime.clone(),
        });
        self.recompute_license_summary();
    }

    pub fn sync_billing_on_init(&self) {
        if !self.pro.commercial_enabled.get_untracked() {
            return;
        }
        let st = self.clone();
        self.root_owner.run(move || {
            spawn(async move {
                if let Ok(val) = st.host.call(HostCommand::BillingStatus).await
                    && let Ok(snap) = serde_json::from_value::<BillingSnapshotPayload>(val)
                {
                    st.apply_billing_snapshot(&snap);
                }
            });
        });
    }

    pub fn trigger_play_purchase(&self, product_id: &'static str) {
        if self.pro.billing_busy.get_untracked() {
            return;
        }
        self.pro.billing_busy.set(true);
        let st = self.clone();
        self.root_owner.run(move || {
            spawn(async move {
                let res = st
                    .host
                    .call(HostCommand::BillingPurchase(BillingPurchasePayload {
                        product_id: product_id.to_string(),
                    }))
                    .await;
                st.pro.billing_busy.set(false);
                match res {
                    Ok(val) => {
                        if let Ok(snap) = serde_json::from_value::<BillingSnapshotPayload>(val) {
                            st.apply_billing_snapshot(&snap);
                            if snap.active {
                                st.notify("Pro 授权已激活", "Pro unlocked", false);
                            } else {
                                st.notify(
                                    "购买正在确认中，请在 Google Play 完成后点击恢复购买",
                                    "Purchase not completed yet — tap Restore Purchases once confirmed",
                                    true,
                                );
                            }
                        }
                    }
                    Err(err) => st.notify_raw(err, true),
                }
            });
        });
    }

    pub fn trigger_play_restore(&self) {
        if self.pro.billing_busy.get_untracked() {
            return;
        }
        self.pro.billing_busy.set(true);
        let st = self.clone();
        self.root_owner.run(move || {
            spawn(async move {
                let res = st.host.call(HostCommand::BillingRestore).await;
                st.pro.billing_busy.set(false);
                match res {
                    Ok(val) => {
                        if let Ok(snap) = serde_json::from_value::<BillingSnapshotPayload>(val) {
                            st.apply_billing_snapshot(&snap);
                            if snap.active {
                                st.notify(
                                    "已恢复 Google Play 购买记录",
                                    "Purchases restored",
                                    false,
                                );
                            } else {
                                st.notify(
                                    "未找到有效的 Google Play 购买记录",
                                    "No active purchases found",
                                    true,
                                );
                            }
                        }
                    }
                    Err(err) => st.notify_raw(err, true),
                }
            });
        });
    }

    pub fn activate_offline_license(&self) {
        if self.is_play_channel() {
            return;
        }
        let trimmed = self.pro.license_draft.get_untracked().trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let trial = self.pro.trial_started_at.get_untracked();
        let pubkey = self.pro.license_pubkey.get();
        let evaluated = evaluate_license_with_pubkey(trial, &trimmed, clock_unix_secs(), &pubkey);
        if evaluated.tier != LicenseTier::ProLicensed {
            let err = evaluated
                .invalid_error
                .unwrap_or_else(|| "Invalid license key".to_string());
            self.pro.license_error.set(Some(err.clone()));
            self.notify_raw(err, true);
            return;
        }
        self.pro.license_key.set(trimmed);
        self.pro.license_draft.set(String::new());
        self.pro.license_error.set(None);
        self.recompute_license_summary();
        self.persist_prefs();
        self.notify("Pro 许可证已激活", "Pro license activated", false);
    }

    pub fn deactivate_offline_license(&self) {
        self.pro.license_key.set(String::new());
        self.pro.license_error.set(None);
        self.recompute_license_summary();
        self.persist_prefs();
        self.notify("已移除此设备许可证", "License deactivated", false);
    }

    pub fn allows_pro_feature(&self, feature: ProFeature) -> bool {
        if !self.pro.commercial_enabled.get_untracked() {
            return true;
        }
        self.pro
            .license_summary
            .with_untracked(|s| s.allows(feature))
    }

    pub fn require_pro_feature(&self, feature: ProFeature) -> bool {
        if !self.pro.commercial_enabled.get_untracked() {
            return true;
        }
        if self.allows_pro_feature(feature) {
            return true;
        }
        let msg = match self.lang() {
            Lang::Zh => format!(
                "「{}」为 Pro 功能，试用期已结束；请激活 Pro 后使用。",
                feature.label_zh()
            ),
            Lang::En => format!(
                "{} requires zniff Pro after the 14-day trial.",
                feature.label_en()
            ),
        };
        self.notify_raw(msg, true);
        self.switch_tab(MobileTab::Settings);
        false
    }
}
