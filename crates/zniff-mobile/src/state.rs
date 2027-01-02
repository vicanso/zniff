//! Centralized reactive state and single-source-of-truth state transitions for `zniff-mobile`.
//!
//! Enforces explicit retention vs reset invariants across `A -> B` transitions (switching tabs,
//! selecting flows, opening/closing sheets, pairing, clearing sessions) so stale drafts or
//! detail selections cannot leak across contexts.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use nsh_base::{ToastManager, ToastMotion, ToastOptions, ToastTransitionStatus};
use nsh_core::prelude::*;
use nsh_core::time::{Instant, now};
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;
use zniff_core::{llm_stream, present, rules};
use zniff_ui::appearance::AppearancePrefs;
use zniff_ui::context::{set_clipboard, ui_lang};
use zniff_ui::filter_autocomplete::FilterSuggestionsCatalog;
use zniff_ui::json_tree::JsonBody;
use zniff_ui::primitives::HeaderLine;

use crate::android_ca_guide_sheet::AndroidCaGuideSignals;
use crate::ca_manager::{CaStateSnapshot, load_ca_snapshot};
use crate::host_bridge::{
    BridgeRuleGroup, DiscoveredDesktop, HostBridge, HostCommand, HostEvent, MdnsDiscoverPayload,
    MobileCaptureMode, MobileDnsMode, VpnClearRingPayload, VpnReloadRulesPayload,
    VpnSetModePayload,
};
use crate::mobile_prefs::{MobilePrefs, RuleGroupSheetSignals, load_mobile_prefs};
use crate::pin_pair_sheet::PinPairSheetSignals;
use crate::replay::{ReplayDraft, ReplayOutcome};
use crate::session_store::{MobileFlowRow, MobileSessionStore};
use crate::state_app_filter::AppFilterSheetSignals;
use crate::state_pro::ProStateSignals;
use crate::state_quick_rule::QuickRuleSheetSignals;
use crate::state_tls_bypass::TlsBypassSheetSignals;
use crate::sync_client::{IncrementalFlowPusher, PairedDesktop, SkippedRuleWarning};

use zniff_core::session::{Flow, RuleHit, SessionFacets};

pub const TABLET_SPLIT_MIN_WIDTH_PT: f32 = 768.0;
pub const MDNS_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(2800);
pub const TOAST_INFO_TIMEOUT: Duration = Duration::from_millis(2800);
pub const TOAST_ERR_TIMEOUT: Duration = Duration::from_millis(4200);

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
    pub status: ToastTransitionStatus,
}

#[derive(Clone)]
pub struct PendingMenuSheet {
    pub tag: Rc<()>,
    pub title: SharedString,
    pub items: Vec<crate::header_actions::MobileMenuEntry>,
}

impl PartialEq for PendingMenuSheet {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.tag, &other.tag)
    }
}

/// Signal bundle derived directly from `detail_flow` & `body_side` on state transitions (zero `effect`s).
#[derive(Clone, Copy)]
pub struct DetailDerivedSignals {
    pub timing: Signal<present::TimingBreakdown>,
    pub rule_hits: Signal<Vec<RuleHit>>,
    pub rule_hit_summary: Signal<String>,
    pub graphql_op: Signal<String>,
    pub llm_summary: Signal<Option<llm_stream::LlmStreamSummary>>,
    pub query_params: Signal<Vec<(String, String)>>,
    pub body_image_uri: Signal<Option<SharedString>>,
    pub body_image_meta: Signal<Option<String>>,
    pub body_text: Signal<String>,
    pub body_empty: Signal<bool>,
    pub body_json: Signal<Option<JsonBody>>,
    pub body_lang: Signal<Option<SharedString>>,
    pub body_hex: Signal<Vec<u8>>,
    pub body_form: Signal<Vec<HeaderLine>>,
}

impl DetailDerivedSignals {
    fn new() -> Self {
        Self {
            timing: signal(present::TimingBreakdown::default()),
            rule_hits: signal(Vec::new()),
            rule_hit_summary: signal(String::new()),
            graphql_op: signal(String::new()),
            llm_summary: signal(None),
            query_params: signal(Vec::new()),
            body_image_uri: signal(None),
            body_image_meta: signal(None),
            body_text: signal(String::new()),
            body_empty: signal(true),
            body_json: signal(None),
            body_lang: signal(Some(SharedString::from("txt"))),
            body_hex: signal(Vec::new()),
            body_form: signal(Vec::new()),
        }
    }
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
    pub vpn_disclosure_accepted: Signal<bool>,
    pub vpn_disclosure_open: Signal<bool>,
    pub ca_banner_dismissed: Signal<bool>,
    pub ca_guard_open: Signal<bool>,
    pub passthrough_all_tls: Signal<bool>,
    pub vpn_memory_pressure: Signal<bool>,
    pub capture_mode: Signal<MobileCaptureMode>,
    pub dns_mode: Signal<MobileDnsMode>,
    pub block_quic: Signal<bool>,

    pub filter: Signal<String>,
    pub filter_draft: Signal<String>,
    pub filter_sheet_open: Signal<bool>,
    pub saved_filters: Signal<Vec<String>>,
    pub filter_saved_editing: Signal<bool>,
    pub mdns_discovering: Signal<bool>,

    pub flows: Signal<Vec<MobileFlowRow>>,
    pub total_flows: Signal<usize>,
    pub filter_catalog: Signal<FilterSuggestionsCatalog>,
    pub facets: Signal<SessionFacets>,
    pub selected_flow_id: Signal<Option<u64>>,
    pub detail_flow: Signal<Option<FlowDetailSnapshot>>,
    pub detail_derived: DetailDerivedSignals,
    pub detail_section: Signal<DetailSection>,
    pub body_side: Signal<u8>,
    pub body_raw_mode: Signal<bool>,
    pub body_tree_mode: Signal<bool>,
    pub body_search: Signal<String>,

    pub replay_open: Signal<bool>,
    pub replay_draft: Signal<ReplayDraft>,
    pub replay_running: Signal<bool>,
    pub replay_result: Signal<Option<Result<ReplayOutcome, String>>>,

    pub rules_text: Signal<String>,
    pub applied_rules_text: Signal<String>,
    pub rules_dirty: Memo<bool>,
    pub rule_groups: Signal<Vec<BridgeRuleGroup>>,
    pub rule_group_sheet: RuleGroupSheetSignals,
    pub quick_rule: QuickRuleSheetSignals,
    pub allow_hosts_text: Signal<String>,
    pub denied_summary: Signal<zniff_core::allow_hosts::AllowDeniedSummary>,
    pub allow_hosts_locked: Signal<bool>,
    pub bypass_mode_only: Signal<bool>,
    pub bypass_hosts_text: Signal<String>,
    pub system_pinning_bypass: Signal<bool>,
    pub bypass_sheet_open: Signal<bool>,
    pub bypass_sheet: TlsBypassSheetSignals,
    pub app_filter: AppFilterSheetSignals,

    pub pair_input: Signal<String>,
    pub paired: Signal<Option<PairedDesktop>>,
    pub pin_pair_sheet: PinPairSheetSignals,
    pub discovered_peers: Signal<Vec<DiscoveredDesktop>>,
    pub sync_warnings: Signal<Vec<SkippedRuleWarning>>,
    pub sync_busy: Signal<bool>,
    pub auto_push_flows: Signal<bool>,
    pub redact_export: Signal<bool>,

    pub ca_state: Signal<CaStateSnapshot>,
    pub ca_guide: AndroidCaGuideSignals,
    pub pro: ProStateSignals,
    pub p12_sheet_open: Signal<bool>,
    pub p12_password: Signal<String>,
    pub p12_paste_b64: Signal<String>,
    pub pending_menu_sheet: Signal<Option<PendingMenuSheet>>,

    pub toasts: Signal<Vec<MobileToastItem>>,
    pub next_toast_id: Signal<u64>,
    pub toast_expanded: Signal<bool>,
    pub(crate) toast_manager: Rc<RefCell<ToastManager<u64, (String, bool)>>>,
    pub(crate) mdns_deadline: Rc<RefCell<Option<Instant>>>,
    pub(crate) root_owner: Owner,
    pub alert_open: Signal<bool>,
    active_alert_closer: Rc<RefCell<Option<DialogCloser>>>,
    pub(crate) prefs_dirty_deadline: Rc<Cell<Option<Instant>>>,
    pub(crate) auto_push_in_flight: Rc<Cell<bool>>,
    pub(crate) next_auto_push_at: Rc<Cell<Option<Instant>>>,
    pub(crate) deadline_timer: Rc<RefCell<Option<Spawned<()>>>>,
    pub(crate) scheduled_deadline: Rc<Cell<Option<Instant>>>,
    pub(crate) toast_timer: Rc<RefCell<Option<Spawned<()>>>>,
    pub(crate) facets_dirty: Rc<Cell<bool>>,
    pub(crate) catalog_dirty: Rc<Cell<bool>>,
    pub(crate) detail_flow_dirty: Rc<Cell<bool>>,
    pub(crate) detail_needs_hydration: Rc<Cell<bool>>,
    pub(crate) detail_body_dirty: Rc<Cell<bool>>,
    pub(crate) detail_llm_dirty: Rc<Cell<bool>>,
}

impl MobileAppState {
    pub fn new(
        ring_dir: PathBuf,
        ca_dir: PathBuf,
        host: Arc<dyn HostBridge>,
        langs: Signal<Option<Lang>>,
        appearance: AppearancePrefs,
        filter_catalog: Signal<FilterSuggestionsCatalog>,
    ) -> Self {
        let prefs = load_mobile_prefs(&ca_dir);
        Self::new_with_prefs(
            ring_dir,
            ca_dir,
            host,
            langs,
            appearance,
            filter_catalog,
            prefs,
        )
    }

    pub fn new_with_prefs(
        ring_dir: PathBuf,
        ca_dir: PathBuf,
        host: Arc<dyn HostBridge>,
        langs: Signal<Option<Lang>>,
        appearance: AppearancePrefs,
        filter_catalog: Signal<FilterSuggestionsCatalog>,
        prefs: MobilePrefs,
    ) -> Self {
        let prefs = prefs.sanitized();
        let store = MobileSessionStore::open(&ring_dir);
        let mut pusher = IncrementalFlowPusher::default();
        pusher.seed_baseline_iter(store.iter_ring_flows());
        let rows = store.matching_rows(&prefs.filter);
        let total = store.total_flow_count();
        if total > 0 {
            filter_catalog.set(store.filter_catalog());
        }
        let ca_state = load_ca_snapshot(&ca_dir);

        let applied_rules = prefs.resolved_applied_rules();
        let initial_groups = prefs.resolved_rule_groups();
        let bypass_sheet = TlsBypassSheetSignals::new(&prefs);
        let rules_text = signal(prefs.rules_text);
        let applied_rules_text = signal(applied_rules);
        let rules_dirty =
            computed(move || rules_text.with(|a| applied_rules_text.with(|b| a != b)));
        let app_filter =
            AppFilterSheetSignals::new(!matches!(try_os(), Some(nsh_core::platform::Os::Ios)));
        let ca_guide =
            AndroidCaGuideSignals::new(matches!(try_os(), Some(nsh_core::platform::Os::Android)));
        let pro = ProStateSignals::new(
            crate::default_distribution_channel(),
            prefs.trial_started_at,
            prefs.license_key.clone(),
            zniff_core::license::is_commercial_build(),
        );

        Self {
            ring_dir,
            ca_dir,
            host,
            store: Rc::new(RefCell::new(store)),
            pusher: Rc::new(RefCell::new(pusher)),
            langs,
            appearance,
            window_width: signal(390.0),
            active_tab: signal(MobileTab::Capture),
            routes: signal(vec![MobileRoute::Root]),
            capturing: signal(false),
            vpn_disclosure_accepted: signal(prefs.vpn_disclosure_accepted),
            vpn_disclosure_open: signal(false),
            ca_banner_dismissed: signal(false),
            ca_guard_open: signal(false),
            passthrough_all_tls: signal(false),
            vpn_memory_pressure: signal(false),
            capture_mode: signal(MobileCaptureMode::LocalMitm),
            dns_mode: signal(prefs.dns_mode),
            block_quic: signal(prefs.block_quic),
            filter: signal(prefs.filter.clone()),
            filter_draft: signal(prefs.filter),
            filter_sheet_open: signal(false),
            saved_filters: signal(prefs.saved_filters),
            filter_saved_editing: signal(false),
            mdns_discovering: signal(false),
            flows: signal(rows),
            total_flows: signal(total),
            filter_catalog,
            facets: signal(SessionFacets::default()),
            selected_flow_id: signal(None),
            detail_flow: signal(None),
            detail_derived: DetailDerivedSignals::new(),
            detail_section: signal(DetailSection::Overview),
            body_side: signal(1),
            body_raw_mode: signal(false),
            body_tree_mode: signal(true),
            body_search: signal(String::new()),
            replay_open: signal(false),
            replay_draft: signal(ReplayDraft::default()),
            replay_running: signal(false),
            replay_result: signal(None),
            rules_text,
            applied_rules_text,
            rules_dirty,
            rule_groups: signal(initial_groups),
            rule_group_sheet: RuleGroupSheetSignals::new(),
            quick_rule: QuickRuleSheetSignals::new(),
            allow_hosts_text: signal(prefs.allow_hosts_text),
            denied_summary: signal(zniff_core::allow_hosts::AllowDeniedSummary::default()),
            allow_hosts_locked: signal(false),
            bypass_mode_only: signal(prefs.bypass_mode_only),
            bypass_hosts_text: signal(prefs.bypass_hosts_text),
            system_pinning_bypass: signal(prefs.system_pinning_bypass),
            bypass_sheet_open: signal(false),
            bypass_sheet,
            app_filter,
            pair_input: signal(String::new()),
            paired: signal(prefs.paired.clone()),
            pin_pair_sheet: PinPairSheetSignals::new(),
            discovered_peers: signal(Vec::new()),
            sync_warnings: signal(Vec::new()),
            sync_busy: signal(false),
            auto_push_flows: signal(prefs.auto_push_flows),
            redact_export: signal(prefs.redact_export),
            ca_state: signal(ca_state),
            ca_guide,
            pro,
            p12_sheet_open: signal(false),
            p12_password: signal(String::new()),
            p12_paste_b64: signal(String::new()),
            pending_menu_sheet: signal(None),
            toasts: signal(Vec::new()),
            next_toast_id: signal(1),
            toast_expanded: signal(false),
            toast_manager: Rc::new(RefCell::new(ToastManager::new(ToastMotion::sonner()))),
            mdns_deadline: Rc::new(RefCell::new(None)),
            root_owner: Owner::current(),
            alert_open: signal(false),
            active_alert_closer: Rc::new(RefCell::new(None)),
            prefs_dirty_deadline: Rc::new(Cell::new(None)),
            auto_push_in_flight: Rc::new(Cell::new(false)),
            next_auto_push_at: Rc::new(Cell::new(None)),
            deadline_timer: Rc::new(RefCell::new(None)),
            scheduled_deadline: Rc::new(Cell::new(None)),
            toast_timer: Rc::new(RefCell::new(None)),
            facets_dirty: Rc::new(Cell::new(total > 0)),
            catalog_dirty: Rc::new(Cell::new(false)),
            detail_flow_dirty: Rc::new(Cell::new(false)),
            detail_needs_hydration: Rc::new(Cell::new(false)),
            detail_body_dirty: Rc::new(Cell::new(false)),
            detail_llm_dirty: Rc::new(Cell::new(false)),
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

    pub fn is_tablet_split_untracked(&self) -> bool {
        untracked(|| {
            let win_w = window().width.0;
            let layout_w = self.window_width.get_untracked();
            let effective_w = if win_w > 0.0 { win_w } else { layout_w };
            effective_w >= TABLET_SPLIT_MIN_WIDTH_PT
                && horizontal_size_class() != SizeClass::Compact
        })
    }

    pub(crate) fn is_detail_visible(&self) -> bool {
        self.is_tablet_split_untracked() || self.routes.with_untracked(|r| r.len() > 1)
    }

    pub fn notify(&self, zh: &str, en: &str, is_error: bool) {
        let msg = match self.lang() {
            Lang::Zh => zh.to_string(),
            Lang::En => en.to_string(),
        };
        self.notify_raw(msg, is_error);
    }

    pub(crate) fn sync_visible_toasts(&self) {
        let next: Vec<MobileToastItem> = self
            .toast_manager
            .borrow()
            .visible(3)
            .map(|(id, (message, is_error), status)| MobileToastItem {
                id: *id,
                message: message.clone(),
                is_error: *is_error,
                status,
            })
            .collect();
        self.toasts.set(next);
    }

    pub fn notify_raw(&self, message: String, is_error: bool) {
        let id = self.next_toast_id.get_untracked();
        self.next_toast_id.set(id + 1);
        let timeout = if is_error {
            TOAST_ERR_TIMEOUT
        } else {
            TOAST_INFO_TIMEOUT
        };
        let t = now();
        {
            let mut mgr = self.toast_manager.borrow_mut();
            mgr.push(
                id,
                (message, is_error),
                ToastOptions::timeout(Some(timeout)),
                t,
            );
            let active_ids: Vec<u64> = mgr
                .iter()
                .filter(|(_, _, status)| *status != ToastTransitionStatus::Ending)
                .map(|(eid, _, _)| *eid)
                .collect();
            if active_ids.len() > 3 {
                for old_id in &active_ids[..active_ids.len() - 3] {
                    mgr.dismiss(old_id, t);
                }
            }
        }
        self.sync_visible_toasts();
        self.sync_toast_timer();
    }

    pub fn dismiss_top_toast(&self) -> bool {
        let top_id = self
            .toast_manager
            .borrow()
            .iter()
            .rfind(|(_, _, status)| *status != ToastTransitionStatus::Ending)
            .map(|(id, _, _)| *id);
        let Some(id) = top_id else {
            return false;
        };
        self.dismiss_toast(id)
    }

    pub fn dismiss_toast(&self, id: u64) -> bool {
        let changed = self.toast_manager.borrow_mut().dismiss(&id, now());
        if changed {
            self.sync_visible_toasts();
            self.sync_toast_timer();
        }
        changed
    }

    /// Tracks the active native alert closer so hardware Back can dismiss it cleanly.
    pub fn set_active_alert_closer(&self, closer: Option<DialogCloser>) {
        self.alert_open.set(closer.is_some());
        *self.active_alert_closer.borrow_mut() = closer;
    }

    /// Returns `true` while an in-app overlay, sheet, or alert needs `BackPress` interception.
    pub fn has_custom_back_overlay(&self) -> bool {
        self.alert_open.get()
            || self.pending_menu_sheet.with(Option::is_some)
            || self.vpn_disclosure_open.get()
            || self.ca_guard_open.get()
            || self.ca_guide.open.get()
            || self.app_filter.open.get()
            || self.bypass_sheet_open.get()
            || self.quick_rule.open.get()
            || self.pin_pair_sheet.open.get()
            || self.p12_sheet_open.get()
            || self.rule_group_sheet.examples_open.get()
            || self.rule_group_sheet.open.get()
            || self.replay_open.get()
            || self.filter_sheet_open.get()
    }

    /// Switches primary tabs and closes transient overlays.
    pub fn switch_tab(&self, next: MobileTab) {
        self.pending_menu_sheet.set(None);
        self.replay_open.set(false);
        self.filter_sheet_open.set(false);
        self.rule_group_sheet.open.set(false);
        self.rule_group_sheet.examples_open.set(false);
        self.close_quick_rule_sheet();
        self.close_pin_pair_sheet();
        self.cancel_vpn_disclosure();
        self.cancel_ca_guard();
        self.close_android_ca_guide_sheet();
        self.close_app_filter_sheet();
        self.cancel_tls_bypass_sheet();
        if self.active_tab.get_untracked() != next {
            self.active_tab.set(next);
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
        if self.facets_dirty.replace(false) {
            let query = self.filter.get_untracked();
            let facets = self.store.borrow().facets(&query);
            self.facets.set(facets);
        }
        if self.catalog_dirty.replace(false) {
            let catalog = self.store.borrow().filter_catalog();
            self.filter_catalog.set(catalog);
        }
        self.filter_saved_editing.set(false);
        self.filter_draft.set(self.filter.get_untracked());
        self.filter_sheet_open.set(true);
    }

    /// Clears only `filter_draft` while keeping the filter sheet open.
    pub fn reset_filter_draft(&self) {
        self.filter_draft.set(String::new());
    }

    /// Applies `filter_draft`, refreshes matching flows, dismisses the filter sheet, and persists prefs.
    pub fn apply_filter_draft(&self) {
        let next = self.filter_draft.get_untracked();
        self.filter.set(next);
        self.refresh_rows_from_store();
        self.filter_saved_editing.set(false);
        self.filter_sheet_open.set(false);
        self.persist_prefs();
    }

    /// Resets filter string, closes the sheet cleanly, and persists prefs.
    pub fn clear_filter_and_close_sheet(&self) {
        self.filter_draft.set(String::new());
        self.filter.set(String::new());
        self.refresh_rows_from_store();
        self.filter_saved_editing.set(false);
        self.filter_sheet_open.set(false);
        self.persist_prefs();
    }

    /// Copies the currently selected flow's cURL command to clipboard.
    pub fn copy_selected_curl(&self) {
        if let Some(id) = self
            .detail_flow
            .with_untracked(|o| o.as_ref().map(|s| s.0.id))
            && let Some(cmd) = self.store.borrow().curl_command(id)
        {
            set_clipboard(cmd);
            self.notify("已复制 cURL", "Copied cURL", false);
        }
    }

    /// Copies the currently selected flow's URL to clipboard.
    pub fn copy_selected_url(&self) {
        if let Some(url) = self
            .detail_flow
            .with_untracked(|o| o.as_ref().map(|s| s.0.url.clone()))
        {
            set_clipboard(url);
            self.notify("已复制 URL", "Copied URL", false);
        }
    }

    /// Polls [`MobileSessionStore`] incrementally and updates reactive list + selected detail (`A -> A'`).
    pub fn poll_ring(&self) {
        let summary = self.store.borrow_mut().poll();
        if summary.frames_applied > 0 || summary.epoch_reset {
            self.refresh_rows_from_store();
            if self.filter_sheet_open.get_untracked() {
                let catalog = self.store.borrow().filter_catalog();
                self.filter_catalog.set(catalog);
                self.catalog_dirty.set(false);
            } else {
                self.catalog_dirty.set(true);
            }
            if let Some(sel) = self.selected_flow_id.get_untracked() {
                let store_rev = self.store.borrow().flow_rev(sel);
                let cur_rev = self
                    .detail_flow
                    .with_untracked(|o| o.as_ref().map(|s| (s.0.id, s.0.rev)));
                if let Some(new_rev) = store_rev {
                    if cur_rev != Some((sel, new_rev)) {
                        self.refresh_selected_flow_on_poll(sel);
                    }
                } else if summary.epoch_reset {
                    self.selected_flow_id.set(None);
                    self.clear_detail_state();
                    self.pop_detail_route();
                }
            }
            if summary.frames_applied > 0 {
                self.schedule_auto_push(Duration::from_millis(600));
            }
        }
    }

    pub fn refresh_rows_from_store(&self) {
        let query = self.filter.get_untracked();
        let store = self.store.borrow();
        let rows = store.matching_rows(&query);
        let total = store.total_flow_count();
        self.flows.set(rows);
        self.total_flows.set(total);
        if self.filter_sheet_open.get_untracked() {
            let facets = store.facets(&query);
            self.facets.set(facets);
            self.facets_dirty.set(false);
        } else {
            self.facets_dirty.set(true);
        }
    }

    /// Clears the active session and resets the host ring buffer immediately.
    pub fn trigger_clear_session(&self) {
        self.store.borrow_mut().clear();
        self.pusher.borrow_mut().reset();
        self.selected_flow_id.set(None);
        self.clear_detail_state();
        self.replay_open.set(false);
        self.pop_detail_route();
        self.refresh_rows_from_store();
        self.facets.set(SessionFacets::default());
        self.facets_dirty.set(false);
        self.filter_catalog.set(FilterSuggestionsCatalog::default());
        self.catalog_dirty.set(false);
        self.host
            .post(HostCommand::VpnClearRing(VpnClearRingPayload {
                ring_dir: self.ring_dir.to_string_lossy().into_owned(),
            }));
        self.notify("已清空当前会话", "Session cleared", false);
    }

    pub fn switch_capture_mode(&self, next: MobileCaptureMode) {
        if next == MobileCaptureMode::DesktopBridge
            && !self.require_pro_feature(zniff_core::license::ProFeature::DesktopBridge)
        {
            return;
        }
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
        if next == MobileCaptureMode::DesktopBridge {
            self.passthrough_all_tls.set(false);
        }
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

    pub fn update_paired_desktop(&self, mut next: Option<PairedDesktop>) {
        let prev = self.paired.get_untracked();
        let endpoint_changed = prev
            .as_ref()
            .map(|p| (&p.host, p.control_port, p.proxy_port))
            != next
                .as_ref()
                .map(|p| (&p.host, p.control_port, p.proxy_port));
        let bridge_active = self.capture_mode.get_untracked() == MobileCaptureMode::DesktopBridge;
        if bridge_active && let Some(ref mut p) = next {
            p.mode = MobileCaptureMode::DesktopBridge;
        }
        self.paired.set(next.clone());
        self.persist_prefs();
        if bridge_active {
            if let Some(p) = next.as_ref() {
                if endpoint_changed {
                    self.host.post(HostCommand::VpnSetMode(VpnSetModePayload {
                        mode: MobileCaptureMode::DesktopBridge,
                        bridge: Some(p.to_bridge_target()),
                    }));
                }
            } else {
                self.switch_capture_mode(MobileCaptureMode::LocalMitm);
            }
        }
        if self.paired.with_untracked(Option::is_some) {
            self.schedule_auto_push(Duration::from_millis(300));
        } else {
            self.next_auto_push_at.set(None);
            self.reschedule_deadline_timer();
        }
    }

    pub fn schedule_auto_push(&self, delay: Duration) {
        if self.auto_push_flows.get_untracked() && self.paired.with_untracked(Option::is_some) {
            self.next_auto_push_at.set(now().checked_add(delay));
            self.reschedule_deadline_timer();
        }
    }

    pub fn set_auto_push_flows(&self, enabled: bool) {
        self.auto_push_flows.set(enabled);
        self.persist_prefs();
        if enabled {
            self.schedule_auto_push(Duration::from_millis(200));
        } else {
            self.next_auto_push_at.set(None);
            self.reschedule_deadline_timer();
        }
    }

    pub(crate) fn sync_rules_to_vpn(&self) -> usize {
        let rules_text = self.rules_text.get_untracked();
        let groups = self.rule_groups.get_untracked();
        let bad = rules::invalid_rule_lines(&rules_text);
        self.applied_rules_text.set(rules_text);
        self.persist_prefs();
        self.host
            .post(HostCommand::VpnReloadRules(VpnReloadRulesPayload {
                rules_text: self.applied_rules_text.get_untracked(),
                groups,
                bypass_text: self.effective_bypass_text(),
            }));
        bad.len()
    }

    pub fn reload_rules_on_vpn(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::RulesAndMock) {
            return;
        }
        if self.sync_rules_to_vpn() == 0 {
            self.notify("已应用规则", "Rules applied", false);
        } else {
            self.notify(
                "规则已下发，注意存在未识别行",
                "Rules synced with unrecognized lines",
                true,
            );
        }
    }

    pub fn clear_rules_workspace(&self) {
        self.rules_text.set(String::new());
        self.reload_rules_on_vpn();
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
        self.mdns_discovering.set(true);
        *self.mdns_deadline.borrow_mut() = now().checked_add(MDNS_DISCOVERY_TIMEOUT);
        self.reschedule_deadline_timer();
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
                memory_pressure,
                error,
                ..
            } => {
                self.capturing.set(active);
                self.capture_mode.set(mode);
                self.vpn_memory_pressure.set(active && memory_pressure);
                if !active || mode == MobileCaptureMode::DesktopBridge {
                    self.passthrough_all_tls.set(false);
                }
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
            HostEvent::QrScanned { uri } => {
                let should_auto = !self.sync_busy.get_untracked()
                    && uri.trim().starts_with("zniff://pair")
                    && !uri.contains("id=mac-preview&name=zniff-mac.local&token=preview");
                self.pair_input.set(uri);
                #[cfg(not(test))]
                if should_auto {
                    crate::sync_tab::trigger_pair_exchange(self.clone());
                }
                #[cfg(test)]
                let _ = should_auto;
            }
            HostEvent::MdnsDiscovered { peers } => {
                *self.mdns_deadline.borrow_mut() = None;
                self.reschedule_deadline_timer();
                self.mdns_discovering.set(false);
                self.discovered_peers
                    .set(crate::sync_client::dedup_discovered_peers(peers));
            }
            HostEvent::BridgeDisconnected { reason } => {
                self.capture_mode.set(MobileCaptureMode::LocalMitm);
                self.notify_raw(reason, true);
            }
            HostEvent::HarImported { filename, har_json } => {
                self.import_external_har(&filename, &har_json);
            }
            HostEvent::BillingUpdated {
                channel,
                billing_supported,
                active,
                product_id,
                formatted_price_yearly,
                formatted_price_lifetime,
            } => {
                self.apply_billing_snapshot(&crate::host_bridge::BillingSnapshotPayload {
                    channel,
                    billing_supported,
                    active,
                    product_id,
                    formatted_price_yearly,
                    formatted_price_lifetime,
                });
            }
        }
    }

    pub fn set_theme_mode(&self, mode: ThemeMode) {
        self.appearance.theme_mode.set(mode);
        self.persist_prefs();
    }

    pub fn cycle_theme_mode(&self) {
        let next = match self.appearance.theme_mode.get_untracked() {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        };
        self.set_theme_mode(next);
    }

    pub fn set_language(&self, next: Lang) {
        if self.langs.get_untracked() != Some(next) {
            self.langs.set(Some(next));
            self.persist_prefs();
        }
    }

    pub fn toggle_language(&self) {
        let next = match self.lang() {
            Lang::Zh => Lang::En,
            Lang::En => Lang::Zh,
        };
        self.langs.set(Some(next));
        self.persist_prefs();
    }

    /// Handles Android hardware back / Esc priority: alert -> menu sheet -> modals -> sheet -> phone detail stack.
    pub fn handle_back_action(&self) -> bool {
        if let Some(closer) = self.active_alert_closer.borrow_mut().take() {
            closer.close();
            return true;
        }
        if self.pending_menu_sheet.with_untracked(Option::is_some) {
            self.pending_menu_sheet.set(None);
            return true;
        }
        if self.vpn_disclosure_open.get_untracked() {
            self.cancel_vpn_disclosure();
            return true;
        }
        if self.ca_guard_open.get_untracked() {
            self.cancel_ca_guard();
            return true;
        }
        if self.ca_guide.open.get_untracked() {
            self.close_android_ca_guide_sheet();
            return true;
        }
        if self.app_filter.open.get_untracked() {
            self.close_app_filter_sheet();
            return true;
        }
        if self.bypass_sheet_open.get_untracked() {
            self.cancel_tls_bypass_sheet();
            return true;
        }
        if self.quick_rule.open.get_untracked() {
            self.close_quick_rule_sheet();
            return true;
        }
        if self.pin_pair_sheet.open.get_untracked() {
            self.close_pin_pair_sheet();
            return true;
        }
        if self.p12_sheet_open.get_untracked() {
            self.p12_sheet_open.set(false);
            return true;
        }
        if self.rule_group_sheet.examples_open.get_untracked() {
            self.rule_group_sheet.examples_open.set(false);
            return true;
        }
        if self.rule_group_sheet.open.get_untracked() {
            self.rule_group_sheet.open.set(false);
            return true;
        }
        if self.replay_open.get_untracked() {
            self.replay_open.set(false);
            return true;
        }
        if self.filter_sheet_open.get_untracked() {
            self.filter_saved_editing.set(false);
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

pub(crate) fn default_mobile_rule_groups() -> Vec<BridgeRuleGroup> {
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
