//! Centralized reactive state and single-source-of-truth state transitions for `zniff-mobile`.
//!
//! Enforces explicit retention vs reset invariants across `A -> B` transitions (switching tabs,
//! selecting flows, opening/closing sheets, pairing, clearing sessions) so stale drafts or
//! detail selections cannot leak across contexts.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use nsh_core::prelude::*;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;
use zniff_core::rules;
use zniff_core::session::{Flow, SessionFacets};
use zniff_ui::appearance::AppearancePrefs;
use zniff_ui::context::ui_lang;

use crate::ca_manager::{CaStateSnapshot, load_ca_snapshot};
use crate::host_bridge::{
    BridgeRuleGroup, DiscoveredDesktop, HostBridge, HostCommand, HostEvent, MdnsDiscoverPayload,
    MobileCaptureMode, MobileDnsMode, ShareExportHarPayload, VpnClearRingPayload,
    VpnReloadRulesPayload, VpnSetModePayload, VpnStartPayload,
};
use crate::replay::{ReplayDraft, ReplayOutcome};
use crate::session_store::{MobileFlowRow, MobileSessionStore};
use crate::sync_client::{IncrementalFlowPusher, PairedDesktop, SkippedRuleWarning};

pub const TABLET_SPLIT_MIN_WIDTH_PT: f32 = 768.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobileTab {
    #[default]
    Capture = 0,
    Rules = 1,
    Sync = 2,
    Settings = 3,
}

impl MobileTab {
    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Rules,
            2 => Self::Sync,
            3 => Self::Settings,
            _ => Self::Capture,
        }
    }

    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn title_zh_en(self) -> (&'static str, &'static str) {
        match self {
            Self::Capture => ("抓包", "Capture"),
            Self::Rules => ("规则", "Rules"),
            Self::Sync => ("协同", "Sync"),
            Self::Settings => ("设置", "Settings"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailSection {
    #[default]
    Overview = 0,
    Headers = 1,
    Body = 2,
    Messages = 3,
    Llm = 4,
}

impl DetailSection {
    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Headers,
            2 => Self::Body,
            3 => Self::Messages,
            4 => Self::Llm,
            _ => Self::Overview,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobileRoute {
    Root,
    FlowDetail(u64),
}

/// `PartialEq`-enabled wrapper around a hydrated [`Flow`] keyed by `(id, rev)` for NSH signals.
#[derive(Clone)]
pub struct FlowDetailSnapshot(pub Arc<Flow>);

impl PartialEq for FlowDetailSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id && self.0.rev == other.0.rev
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobileToastItem {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
}

/// Owned reactive state for the entire `zniff-mobile` shell.
#[derive(Clone)]
pub struct MobileAppState {
    pub ring_dir: PathBuf,
    pub ca_dir: PathBuf,
    pub host: Arc<dyn HostBridge>,
    pub store: Rc<RefCell<MobileSessionStore>>,
    pub pusher: Rc<RefCell<IncrementalFlowPusher>>,

    pub langs: Signal<Option<Lang>>,
    pub appearance: AppearancePrefs,
    pub window_width: Signal<f32>,

    pub active_tab: Signal<MobileTab>,
    pub routes: Signal<Vec<MobileRoute>>,
    pub capturing: Signal<bool>,
    pub capture_mode: Signal<MobileCaptureMode>,
    pub dns_mode: Signal<MobileDnsMode>,

    pub filter: Signal<String>,
    pub filter_draft: Signal<String>,
    pub filter_sheet_open: Signal<bool>,
    pub clear_confirm_armed: Signal<bool>,

    pub flows: Signal<Vec<MobileFlowRow>>,
    pub facets: Signal<SessionFacets>,
    pub selected_flow_id: Signal<Option<u64>>,
    pub detail_flow: Signal<Option<FlowDetailSnapshot>>,
    pub detail_section: Signal<DetailSection>,
    pub body_side: Signal<u8>,
    pub body_search: Signal<String>,

    pub replay_open: Signal<bool>,
    pub replay_draft: Signal<ReplayDraft>,
    pub replay_running: Signal<bool>,
    pub replay_result: Signal<Option<Result<ReplayOutcome, String>>>,

    pub rules_text: Signal<String>,
    pub rule_groups: Signal<Vec<BridgeRuleGroup>>,
    pub allow_hosts_text: Signal<String>,
    pub denied_summary: Signal<zniff_core::allow_hosts::AllowDeniedSummary>,
    pub allow_hosts_locked: Signal<bool>,

    pub pair_input: Signal<String>,
    pub paired: Signal<Option<PairedDesktop>>,
    pub discovered_peers: Signal<Vec<DiscoveredDesktop>>,
    pub sync_warnings: Signal<Vec<SkippedRuleWarning>>,
    pub sync_busy: Signal<bool>,

    pub ca_state: Signal<CaStateSnapshot>,
    pub p12_sheet_open: Signal<bool>,
    pub p12_password: Signal<String>,

    pub toasts: Signal<Vec<MobileToastItem>>,
    pub next_toast_id: Signal<u64>,
}

impl MobileAppState {
    pub fn new(
        ring_dir: PathBuf,
        ca_dir: PathBuf,
        host: Arc<dyn HostBridge>,
        langs: Signal<Option<Lang>>,
        appearance: AppearancePrefs,
    ) -> Self {
        let store = MobileSessionStore::open(&ring_dir);
        let rows = store.matching_rows("");
        let facets = store.facets("");
        let ca_state = load_ca_snapshot(&ca_dir);

        Self {
            ring_dir,
            ca_dir,
            host,
            store: Rc::new(RefCell::new(store)),
            pusher: Rc::new(RefCell::new(IncrementalFlowPusher::default())),
            langs,
            appearance,
            window_width: signal(390.0),
            active_tab: signal(MobileTab::Capture),
            routes: signal(vec![MobileRoute::Root]),
            capturing: signal(false),
            capture_mode: signal(MobileCaptureMode::LocalMitm),
            dns_mode: signal(MobileDnsMode::FakeDns),
            filter: signal(String::new()),
            filter_draft: signal(String::new()),
            filter_sheet_open: signal(false),
            clear_confirm_armed: signal(false),
            flows: signal(rows),
            facets: signal(facets),
            selected_flow_id: signal(None),
            detail_flow: signal(None),
            detail_section: signal(DetailSection::Overview),
            body_side: signal(1),
            body_search: signal(String::new()),
            replay_open: signal(false),
            replay_draft: signal(ReplayDraft::default()),
            replay_running: signal(false),
            replay_result: signal(None),
            rules_text: signal(String::new()),
            rule_groups: signal(default_mobile_rule_groups()),
            allow_hosts_text: signal(String::new()),
            denied_summary: signal(zniff_core::allow_hosts::AllowDeniedSummary::default()),
            allow_hosts_locked: signal(false),
            pair_input: signal(String::new()),
            paired: signal(None),
            discovered_peers: signal(Vec::new()),
            sync_warnings: signal(Vec::new()),
            sync_busy: signal(false),
            ca_state: signal(ca_state),
            p12_sheet_open: signal(false),
            p12_password: signal(String::new()),
            toasts: signal(Vec::new()),
            next_toast_id: signal(1),
        }
    }

    pub fn lang(&self) -> Lang {
        ui_lang(self.langs)
    }

    pub fn is_tablet_split(&self) -> bool {
        let win_w = window().width.0;
        let layout_w = self.window_width.get();
        let effective_w = if win_w > 0.0 { win_w } else { layout_w };
        effective_w >= TABLET_SPLIT_MIN_WIDTH_PT && horizontal_size_class() != SizeClass::Compact
    }

    pub fn notify(&self, zh: &str, en: &str, is_error: bool) {
        let msg = match self.lang() {
            Lang::Zh => zh.to_string(),
            Lang::En => en.to_string(),
        };
        self.notify_raw(msg, is_error);
    }

    pub fn notify_raw(&self, message: String, is_error: bool) {
        let id = self.next_toast_id.get_untracked();
        self.next_toast_id.set(id + 1);
        self.toasts.update(|list| {
            list.push(MobileToastItem {
                id,
                message,
                is_error,
            });
            if list.len() > 3 {
                list.remove(0);
            }
        });
    }

    pub fn dismiss_top_toast(&self) -> bool {
        let mut removed = false;
        self.toasts.update(|list| {
            if !list.is_empty() {
                list.pop();
                removed = true;
            }
        });
        removed
    }

    pub fn dismiss_toast(&self, id: u64) -> bool {
        let mut removed = false;
        self.toasts.update(|list| {
            if let Some(pos) = list.iter().position(|item| item.id == id) {
                list.remove(pos);
                removed = true;
            }
        });
        removed
    }

    /// Switches primary tabs and closes transient overlays / confirmation arms.
    pub fn switch_tab(&self, next: MobileTab) {
        self.filter_sheet_open.set(false);
        self.clear_confirm_armed.set(false);
        if self.active_tab.get_untracked() != next {
            self.active_tab.set(next);
        }
    }

    /// Single state transition for selecting a flow (`A -> B` reset vs `A -> A'` refresh).
    pub fn select_flow(&self, flow_id: u64, push_route_on_phone: bool) {
        let prev_id = self.selected_flow_id.get_untracked();
        let hydrated = self
            .store
            .borrow()
            .flow_detail(flow_id)
            .map(|f| FlowDetailSnapshot(Arc::new(f)));
        self.selected_flow_id.set(Some(flow_id));
        self.detail_flow.set(hydrated);

        if prev_id != Some(flow_id) {
            // Reset per-flow ephemeral inspector state on A -> B switch.
            self.detail_section.set(DetailSection::Overview);
            self.body_search.set(String::new());
            self.replay_open.set(false);
            self.replay_result.set(None);
            self.replay_running.set(false);
        }

        if push_route_on_phone && !self.is_tablet_split() {
            self.routes.update(|stack| {
                if !matches!(stack.last(), Some(MobileRoute::FlowDetail(id)) if *id == flow_id) {
                    if stack.len() > 1 {
                        stack.truncate(1);
                    }
                    stack.push(MobileRoute::FlowDetail(flow_id));
                }
            });
        }
    }

    /// Pops phone detail stack cleanly while leaving split-view selection intact.
    pub fn pop_detail_route(&self) {
        self.replay_open.set(false);
        self.routes.update(|stack| {
            if stack.len() > 1 {
                stack.pop();
            }
        });
    }

    /// Opens the filter sheet with a synchronized draft matching the live filter.
    pub fn open_filter_sheet(&self) {
        self.filter_draft.set(self.filter.get_untracked());
        self.clear_confirm_armed.set(false);
        self.filter_sheet_open.set(true);
    }

    /// Applies `filter_draft`, refreshes matching flows, and dismisses the filter sheet.
    pub fn apply_filter_draft(&self) {
        let next = self.filter_draft.get_untracked();
        self.filter.set(next);
        self.refresh_rows_from_store();
        self.filter_sheet_open.set(false);
    }

    /// Resets filter string and closes the sheet cleanly.
    pub fn clear_filter_and_close_sheet(&self) {
        self.filter_draft.set(String::new());
        self.filter.set(String::new());
        self.refresh_rows_from_store();
        self.filter_sheet_open.set(false);
    }

    /// Polls [`MobileSessionStore`] incrementally and updates reactive list + selected detail (`A -> A'`).
    pub fn poll_ring(&self) {
        let summary = self.store.borrow_mut().poll();
        if summary.frames_applied > 0 || summary.epoch_reset {
            self.refresh_rows_from_store();
            if let Some(sel) = self.selected_flow_id.get_untracked() {
                if let Some(updated) = self.store.borrow().flow_detail(sel) {
                    self.detail_flow
                        .set(Some(FlowDetailSnapshot(Arc::new(updated))));
                } else if summary.epoch_reset {
                    self.selected_flow_id.set(None);
                    self.detail_flow.set(None);
                    self.pop_detail_route();
                }
            }
        }
    }

    pub fn refresh_rows_from_store(&self) {
        let query = self.filter.get_untracked();
        let store = self.store.borrow();
        let rows = store.matching_rows(&query);
        let facets = store.facets(&query);
        self.flows.set(rows);
        self.facets.set(facets);
    }

    /// Arms or executes two-step clear session + host ring reset.
    pub fn trigger_clear_session(&self) {
        if !self.clear_confirm_armed.get_untracked() {
            self.clear_confirm_armed.set(true);
            return;
        }
        self.clear_confirm_armed.set(false);
        self.store.borrow_mut().clear();
        self.pusher.borrow_mut().reset();
        self.selected_flow_id.set(None);
        self.detail_flow.set(None);
        self.replay_open.set(false);
        self.pop_detail_route();
        self.refresh_rows_from_store();
        self.host
            .post(HostCommand::VpnClearRing(VpnClearRingPayload {
                ring_dir: self.ring_dir.to_string_lossy().into_owned(),
            }));
        self.notify("已清空当前会话", "Session cleared", false);
    }

    pub fn toggle_vpn_capture(&self) {
        let active = self.capturing.get_untracked();
        if active {
            self.host.post(HostCommand::VpnStop);
            self.capturing.set(false);
        } else {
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
                return;
            }
            let effective_rules = combine_mobile_rules(
                &self.rules_text.get_untracked(),
                &self.rule_groups.get_untracked(),
            );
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
        }
    }

    pub fn switch_capture_mode(&self, next: MobileCaptureMode) {
        let bridge = if next == MobileCaptureMode::DesktopBridge {
            let target = self
                .paired
                .with_untracked(|p| p.as_ref().map(PairedDesktop::to_bridge_target));
            if target.is_none() {
                self.notify(
                    "尚未配对桌面端，请先扫码或手动配对",
                    "Not paired yet — scan QR or paste zniff://pair URI first",
                    true,
                );
                return;
            }
            target
        } else {
            None
        };
        self.capture_mode.set(next);
        self.paired.update(|opt| {
            if let Some(p) = opt {
                p.mode = next;
            }
        });
        self.host.post(HostCommand::VpnSetMode(VpnSetModePayload {
            mode: next,
            bridge,
        }));
    }

    pub fn reload_rules_on_vpn(&self) {
        let rules_text = self.rules_text.get_untracked();
        let groups = self.rule_groups.get_untracked();
        let bad = rules::invalid_rule_lines(&rules_text);
        self.host
            .post(HostCommand::VpnReloadRules(VpnReloadRulesPayload {
                rules_text,
                groups,
            }));
        if bad.is_empty() {
            self.notify(
                "规则已下发至抓包内核",
                "Rules synced to capture engine",
                false,
            );
        } else {
            self.notify(
                "规则已下发，注意存在未识别行",
                "Rules synced with unrecognized lines",
                true,
            );
        }
    }

    pub fn export_har_via_host(&self) {
        let har_json = self.store.borrow().export_har(&self.filter.get_untracked());
        self.host
            .post(HostCommand::ShareExportHar(ShareExportHarPayload {
                filename: "zniff-mobile.har".to_string(),
                har_json,
            }));
        self.notify("已准备 HAR 导出", "HAR export ready", false);
    }

    pub fn open_replay_for_flow(&self, flow_id: u64) {
        if let Some(flow) = self.store.borrow().flow_detail(flow_id) {
            self.replay_draft.set(ReplayDraft::from_flow(&flow));
            self.replay_result.set(None);
            self.replay_running.set(false);
            self.replay_open.set(true);
        }
    }

    pub fn request_mdns_discovery(&self) {
        self.host
            .post(HostCommand::SyncMdnsDiscover(MdnsDiscoverPayload {
                timeout_ms: 2500,
            }));
    }

    pub fn apply_host_event(&self, event: HostEvent) {
        match event {
            HostEvent::VpnStateChanged {
                active,
                mode,
                error,
                ..
            } => {
                self.capturing.set(active);
                self.capture_mode.set(mode);
                if let Some(err) = error {
                    self.notify_raw(err, true);
                }
            }
            HostEvent::RingUpdated { .. } => self.poll_ring(),
            HostEvent::CaTrustChanged { trusted, detail } => {
                self.ca_state.update(|st| {
                    st.os_trusted = trusted;
                    st.trust_status = if trusted {
                        crate::ca_manager::CaStatusKind::Trusted
                    } else {
                        crate::ca_manager::CaStatusKind::InstalledUntrusted
                    };
                    if !detail.is_empty() {
                        st.last_error = (!trusted).then_some(detail.clone());
                    }
                });
            }
            HostEvent::QrScanned { uri } => self.pair_input.set(uri),
            HostEvent::MdnsDiscovered { peers } => self.discovered_peers.set(peers),
            HostEvent::BridgeDisconnected { reason } => {
                self.capture_mode.set(MobileCaptureMode::LocalMitm);
                self.notify_raw(reason, true);
            }
        }
    }

    pub fn set_theme_mode(&self, mode: ThemeMode) {
        self.appearance.theme_mode.set(mode);
    }

    pub fn cycle_theme_mode(&self) {
        let next = match self.appearance.theme_mode.get_untracked() {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        };
        self.set_theme_mode(next);
    }

    pub fn toggle_language(&self) {
        let next = match self.lang() {
            Lang::Zh => Lang::En,
            Lang::En => Lang::Zh,
        };
        self.langs.set(Some(next));
    }

    /// Handles Android hardware back / Esc priority: modals -> sheet -> phone detail stack.
    pub fn handle_back_action(&self) -> bool {
        if self.p12_sheet_open.get_untracked() {
            self.p12_sheet_open.set(false);
            return true;
        }
        if self.replay_open.get_untracked() {
            self.replay_open.set(false);
            return true;
        }
        if self.filter_sheet_open.get_untracked() {
            self.filter_sheet_open.set(false);
            return true;
        }
        if self.routes.with_untracked(|r| r.len() > 1) {
            self.pop_detail_route();
            return true;
        }
        false
    }
}

fn default_mobile_rule_groups() -> Vec<BridgeRuleGroup> {
    vec![
        BridgeRuleGroup {
            name: "CORS Headers".to_string(),
            enabled: false,
            rules: "cors *".to_string(),
        },
        BridgeRuleGroup {
            name: "No Cache".to_string(),
            enabled: false,
            rules: "no-cache *".to_string(),
        },
    ]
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
