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
use zniff_ui::json_tree::{JsonBody, update_json_body_signal};
use zniff_ui::primitives::HeaderLine;

use crate::ca_manager::{CaStateSnapshot, load_ca_snapshot};
use crate::host_bridge::{
    BridgeRuleGroup, DiscoveredDesktop, HostBridge, HostCommand, HostEvent, MdnsDiscoverPayload,
    MobileCaptureMode, MobileDnsMode, ShareExportHarPayload, VpnClearRingPayload,
    VpnReloadRulesPayload, VpnSetModePayload, VpnStartPayload,
};
use crate::mobile_prefs::{MobilePrefs, RuleGroupSheetSignals, load_mobile_prefs};
use crate::pin_pair_sheet::PinPairSheetSignals;
use crate::replay::{ReplayDraft, ReplayOutcome};
use crate::session_store::{MobileFlowRow, MobileSessionStore};
use crate::sync_client::{IncrementalFlowPusher, PairedDesktop, SkippedRuleWarning};

use zniff_core::session::{Flow, RuleHit, SessionFacets};

pub const TABLET_SPLIT_MIN_WIDTH_PT: f32 = 768.0;
pub const MDNS_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(2800);
pub const TOAST_INFO_TIMEOUT: Duration = Duration::from_millis(2800);
pub const TOAST_ERR_TIMEOUT: Duration = Duration::from_millis(4200);
pub const SHEET_TO_CONFIRM_DELAY: Duration = Duration::from_millis(380);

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
pub struct PendingConfirm {
    pub title: SharedString,
    pub message: SharedString,
    pub action_label: SharedString,
    pub on_confirm: Rc<dyn Fn()>,
}

impl PartialEq for PendingConfirm {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.message == other.message
            && self.action_label == other.action_label
    }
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
    pub capture_mode: Signal<MobileCaptureMode>,
    pub dns_mode: Signal<MobileDnsMode>,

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
    pub allow_hosts_text: Signal<String>,
    pub denied_summary: Signal<zniff_core::allow_hosts::AllowDeniedSummary>,
    pub allow_hosts_locked: Signal<bool>,

    pub pair_input: Signal<String>,
    pub paired: Signal<Option<PairedDesktop>>,
    pub pin_pair_sheet: PinPairSheetSignals,
    pub discovered_peers: Signal<Vec<DiscoveredDesktop>>,
    pub sync_warnings: Signal<Vec<SkippedRuleWarning>>,
    pub sync_busy: Signal<bool>,
    pub auto_push_flows: Signal<bool>,

    pub ca_state: Signal<CaStateSnapshot>,
    pub p12_sheet_open: Signal<bool>,
    pub p12_password: Signal<String>,
    pub p12_paste_b64: Signal<String>,
    pub pending_confirm: Signal<Option<PendingConfirm>>,
    pub pending_menu_sheet: Signal<Option<PendingMenuSheet>>,

    pub toasts: Signal<Vec<MobileToastItem>>,
    pub next_toast_id: Signal<u64>,
    pub toast_expanded: Signal<bool>,
    toast_manager: Rc<RefCell<ToastManager<u64, (String, bool)>>>,
    mdns_deadline: Rc<RefCell<Option<Instant>>>,
    deferred_confirm: Rc<RefCell<Option<(Instant, PendingConfirm)>>>,
    pub(crate) prefs_dirty_deadline: Rc<Cell<Option<Instant>>>,
    pub(crate) auto_push_in_flight: Rc<Cell<bool>>,
    pub(crate) next_auto_push_at: Rc<Cell<Option<Instant>>>,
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
        pusher.seed_baseline(&store.all_flows());
        let rows = store.matching_rows(&prefs.filter);
        let total = store.total_flow_count();
        let facets = store.facets(&prefs.filter);
        filter_catalog.set(store.filter_catalog());
        let ca_state = load_ca_snapshot(&ca_dir);

        let applied_rules = prefs.resolved_applied_rules();
        let initial_groups = prefs.resolved_rule_groups();
        let rules_text = signal(prefs.rules_text);
        let applied_rules_text = signal(applied_rules);
        let rules_dirty =
            computed(move || rules_text.with(|a| applied_rules_text.with(|b| a != b)));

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
            capture_mode: signal(MobileCaptureMode::LocalMitm),
            dns_mode: signal(prefs.dns_mode),
            filter: signal(prefs.filter.clone()),
            filter_draft: signal(prefs.filter),
            filter_sheet_open: signal(false),
            saved_filters: signal(prefs.saved_filters),
            filter_saved_editing: signal(false),
            mdns_discovering: signal(false),
            flows: signal(rows),
            total_flows: signal(total),
            filter_catalog,
            facets: signal(facets),
            selected_flow_id: signal(None),
            detail_flow: signal(None),
            detail_derived: DetailDerivedSignals::new(),
            detail_section: signal(DetailSection::Overview),
            body_side: signal(1),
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
            allow_hosts_text: signal(prefs.allow_hosts_text),
            denied_summary: signal(zniff_core::allow_hosts::AllowDeniedSummary::default()),
            allow_hosts_locked: signal(false),
            pair_input: signal(String::new()),
            paired: signal(prefs.paired.clone()),
            pin_pair_sheet: PinPairSheetSignals::new(),
            discovered_peers: signal(Vec::new()),
            sync_warnings: signal(Vec::new()),
            sync_busy: signal(false),
            auto_push_flows: signal(prefs.auto_push_flows),
            ca_state: signal(ca_state),
            p12_sheet_open: signal(false),
            p12_password: signal(String::new()),
            p12_paste_b64: signal(String::new()),
            pending_confirm: signal(None),
            pending_menu_sheet: signal(None),
            toasts: signal(Vec::new()),
            next_toast_id: signal(1),
            toast_expanded: signal(false),
            toast_manager: Rc::new(RefCell::new(ToastManager::new(ToastMotion::sonner()))),
            mdns_deadline: Rc::new(RefCell::new(None)),
            deferred_confirm: Rc::new(RefCell::new(None)),
            prefs_dirty_deadline: Rc::new(Cell::new(None)),
            auto_push_in_flight: Rc::new(Cell::new(false)),
            next_auto_push_at: Rc::new(Cell::new(None)),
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

    fn sync_visible_toasts(&self) {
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
        }
        changed
    }

    /// Periodic UI timer tick advancing discovery timeout and toast lifecycle.
    pub fn tick_timers(&self) {
        self.advance_timers_at(now());
    }

    /// Opens a destructive confirmation dialog immediately, or queues it right after
    /// an active `pending_menu_sheet` finishes its UIKit dismissal transition.
    pub fn request_confirm(&self, pending: PendingConfirm) {
        if self.pending_menu_sheet.with_untracked(Option::is_some) {
            self.pending_menu_sheet.set(None);
            *self.deferred_confirm.borrow_mut() = Some((now() + SHEET_TO_CONFIRM_DELAY, pending));
        } else {
            *self.deferred_confirm.borrow_mut() = None;
            self.pending_confirm.set(Some(pending));
        }
    }

    /// Deterministic timer progression entry point shared by the interval loop and headless tests.
    pub fn advance_timers_at(&self, at: Instant) {
        let due_confirm = self
            .deferred_confirm
            .borrow()
            .as_ref()
            .is_some_and(|(deadline, _)| at >= *deadline);
        if due_confirm && let Some((_, pending)) = self.deferred_confirm.borrow_mut().take() {
            self.pending_confirm.set(Some(pending));
        }
        let mdns_expired = self
            .mdns_deadline
            .borrow()
            .is_some_and(|deadline| at >= deadline);
        if mdns_expired {
            *self.mdns_deadline.borrow_mut() = None;
            if self.mdns_discovering.get_untracked() {
                self.mdns_discovering.set(false);
            }
        }
        self.flush_scheduled_prefs(at);
        if let Some(deadline) = self.next_auto_push_at.get()
            && at >= deadline
        {
            self.next_auto_push_at.set(None);
            #[cfg(not(test))]
            crate::sync_tab::spawn_auto_push_if_needed(self);
        }
        if self.toast_manager.borrow().is_empty() {
            return;
        }
        let paused = self.toast_expanded.get_untracked();
        let changed = self.toast_manager.borrow_mut().advance(at, paused).changed;
        if changed {
            self.sync_visible_toasts();
        }
    }

    /// Switches primary tabs and closes transient overlays.
    pub fn switch_tab(&self, next: MobileTab) {
        self.filter_sheet_open.set(false);
        self.rule_group_sheet.open.set(false);
        self.rule_group_sheet.examples_open.set(false);
        self.close_pin_pair_sheet();
        if self.active_tab.get_untracked() != next {
            self.active_tab.set(next);
        }
    }

    fn set_detail_flow(&self, next: Option<FlowDetailSnapshot>) {
        let has_messages = next
            .as_ref()
            .is_some_and(|snap| !snap.0.messages.is_empty());
        self.detail_flow.set(next);
        self.sync_detail_inspector();
        self.sync_detail_body();
        let has_llm = self
            .detail_derived
            .llm_summary
            .with_untracked(Option::is_some);
        let cur_sec = self.detail_section.get_untracked();
        if (cur_sec == DetailSection::Messages && !has_messages)
            || (cur_sec == DetailSection::Llm && !has_llm)
        {
            self.detail_section.set(DetailSection::Overview);
        }
    }

    /// Synchronizes overview & LLM derived signals directly from `detail_flow` (zero `effect`).
    pub fn sync_detail_inspector(&self) {
        let d = self.detail_derived;
        let (timing, hits, summary, gql, llm) = self.detail_flow.with_untracked(|opt| match opt {
            Some(snap) => {
                let f = &snap.0;
                let ttfb = f.response_at.and_then(|t| t.duration_since(f.started).ok());
                let total = f.finished_at.and_then(|t| t.duration_since(f.started).ok());
                (
                    present::flow_timing_breakdown(f),
                    f.rule_hits.clone(),
                    f.rule_hit.clone(),
                    present::graphql_operation_label(&f.path, &f.request_body).unwrap_or_default(),
                    llm_stream::parse_llm_sse_body(
                        &f.response_headers,
                        &f.response_body,
                        ttfb,
                        total,
                    ),
                )
            }
            None => (
                present::TimingBreakdown::default(),
                Vec::new(),
                String::new(),
                String::new(),
                None,
            ),
        });
        d.timing.set(timing);
        d.rule_hits.set(hits);
        d.rule_hit_summary.set(summary);
        d.graphql_op.set(gql);
        d.llm_summary.set(llm);
    }

    /// Synchronizes body editor / JSON tree derived signals directly from `detail_flow` & `body_side`.
    pub fn sync_detail_body(&self) {
        let d = self.detail_derived;
        let is_res = self.body_side.get_untracked() != 0;
        self.detail_flow.with_untracked(|opt| {
            let Some(snap) = opt else {
                d.body_empty.set(true);
                d.body_lang.set(Some(SharedString::from("txt")));
                d.body_text.set(String::new());
                d.body_hex.set(Vec::new());
                d.body_form.set(Vec::new());
                d.body_json.set(None);
                return;
            };
            let f = &snap.0;
            let (raw, headers) = if is_res {
                (&f.response_body, &f.response_headers)
            } else {
                (&f.request_body, &f.request_headers)
            };
            let ct = present::content_type(headers);
            match std::str::from_utf8(raw) {
                Ok(txt) => {
                    let pretty = present::pretty_body(ct, txt);
                    let empty = raw.is_empty() && pretty.trim().is_empty();
                    let lang = present::editor_language(ct, &pretty).unwrap_or("txt");
                    d.body_empty.set(empty);
                    d.body_lang.set(Some(SharedString::from(lang)));
                    d.body_text.set(pretty);
                    d.body_hex.set(Vec::new());
                }
                Err(_) => {
                    if let Some(decoded) = present::pretty_binary_body(ct, raw) {
                        let lang = present::editor_language(ct, &decoded).unwrap_or("json");
                        d.body_empty.set(false);
                        d.body_lang.set(Some(SharedString::from(lang)));
                        d.body_text.set(decoded);
                        d.body_hex.set(Vec::new());
                    } else {
                        d.body_empty.set(raw.is_empty());
                        d.body_lang.set(Some(SharedString::from("txt")));
                        d.body_text.set(String::new());
                        d.body_hex.set(raw[..raw.len().min(65_536)].to_vec());
                    }
                }
            }
            d.body_form.set(Vec::new());
            update_json_body_signal(d.body_json, f.id, ct, raw, false);
        });
    }

    /// Updates `body_side` (`0` = Request, `1` = Response) and refreshes derived body signals.
    pub fn set_body_side(&self, side: u8) {
        self.body_side.set(side);
        self.sync_detail_body();
    }

    /// Toggles pin status on the selected flow and refreshes both list and inspector snapshots.
    pub fn toggle_selected_pin(&self) {
        let Some(id) = self
            .detail_flow
            .with_untracked(|o| o.as_ref().map(|snap| snap.0.id))
        else {
            return;
        };
        self.store.borrow_mut().toggle_pin(id);
        self.refresh_rows_from_store();
        let updated = self
            .store
            .borrow()
            .flow_detail(id)
            .map(|f| FlowDetailSnapshot(Arc::new(f)));
        self.set_detail_flow(updated);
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

        if prev_id != Some(flow_id) {
            // Reset per-flow ephemeral inspector state on A -> B switch.
            self.detail_section.set(DetailSection::Overview);
            self.body_side.set(1);
            self.body_search.set(String::new());
            self.replay_open.set(false);
            self.replay_result.set(None);
            self.replay_running.set(false);
        }
        self.set_detail_flow(hydrated);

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
            let catalog = self.store.borrow().filter_catalog();
            self.filter_catalog.set(catalog);
            if let Some(sel) = self.selected_flow_id.get_untracked() {
                if let Some(updated) = self.store.borrow().flow_detail(sel) {
                    self.set_detail_flow(Some(FlowDetailSnapshot(Arc::new(updated))));
                } else if summary.epoch_reset {
                    self.selected_flow_id.set(None);
                    self.set_detail_flow(None);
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
        let facets = store.facets(&query);
        self.flows.set(rows);
        self.total_flows.set(total);
        self.facets.set(facets);
    }

    /// Clears the active session and resets the host ring buffer immediately.
    pub fn trigger_clear_session(&self) {
        self.store.borrow_mut().clear();
        self.pusher.borrow_mut().reset();
        self.selected_flow_id.set(None);
        self.set_detail_flow(None);
        self.replay_open.set(false);
        self.pop_detail_route();
        self.refresh_rows_from_store();
        let catalog = self.store.borrow().filter_catalog();
        self.filter_catalog.set(catalog);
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
            let raw_rules = self.rules_text.get_untracked();
            let effective_rules =
                combine_mobile_rules(&raw_rules, &self.rule_groups.get_untracked());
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
        }
    }

    pub fn schedule_auto_push(&self, delay: Duration) {
        if self.auto_push_flows.get_untracked() && self.paired.with_untracked(Option::is_some) {
            self.next_auto_push_at.set(now().checked_add(delay));
        }
    }

    pub fn set_auto_push_flows(&self, enabled: bool) {
        self.auto_push_flows.set(enabled);
        self.persist_prefs();
        if enabled {
            self.schedule_auto_push(Duration::from_millis(200));
        } else {
            self.next_auto_push_at.set(None);
        }
    }

    pub fn reload_rules_on_vpn(&self) {
        let rules_text = self.rules_text.get_untracked();
        let groups = self.rule_groups.get_untracked();
        let bad = rules::invalid_rule_lines(&rules_text);
        self.applied_rules_text.set(rules_text.clone());
        self.persist_prefs();
        self.host
            .post(HostCommand::VpnReloadRules(VpnReloadRulesPayload {
                rules_text,
                groups,
            }));
        if bad.is_empty() {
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
        self.mdns_discovering.set(true);
        *self.mdns_deadline.borrow_mut() = now().checked_add(MDNS_DISCOVERY_TIMEOUT);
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
                self.mdns_discovering.set(false);
                self.discovered_peers
                    .set(crate::sync_client::dedup_discovered_peers(peers));
            }
            HostEvent::BridgeDisconnected { reason } => {
                self.capture_mode.set(MobileCaptureMode::LocalMitm);
                self.notify_raw(reason, true);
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
        if self.lang() != next {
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

    /// Handles Android hardware back / Esc priority: confirm -> menu sheet -> modals -> sheet -> phone detail stack.
    pub fn handle_back_action(&self) -> bool {
        if self.pending_confirm.with_untracked(Option::is_some) {
            self.pending_confirm.set(None);
            return true;
        }
        if self.deferred_confirm.borrow().is_some() {
            *self.deferred_confirm.borrow_mut() = None;
            return true;
        }
        if self.pending_menu_sheet.with_untracked(Option::is_some) {
            self.pending_menu_sheet.set(None);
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
