#[allow(unused_imports)]
use super::*;

pub fn initial_window_size() -> (i32, i32) {
    let cfg = saved_config();
    (cfg.window_width as i32, cfg.window_height as i32)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn apply_initial_window_options(options: &mut nsh_core::desktop::MainWindowOptions) {
    use nsh_core::desktop::{DisplayId, WindowMode, WindowPosition};
    let cfg = saved_config();
    options.default_size = Some(Size {
        width: px(cfg.window_width as f32),
        height: px(cfg.window_height as f32),
    });
    if let Some(id) = cfg
        .window_display_id
        .as_deref()
        .and_then(config::parse_window_display_id)
    {
        options.display = Some(DisplayId(id));
    }
    if let (Some(x), Some(y)) = (cfg.window_x, cfg.window_y) {
        options.default_position = Some(WindowPosition::At(Point {
            x: px(x as f32),
            y: px(y as f32),
        }));
    }
    options.default_mode = match cfg.window_mode.as_str() {
        "maximized" => Some(WindowMode::Maximized),
        "fullscreen" => Some(WindowMode::FullScreen),
        _ => None,
    };
    #[cfg(target_os = "macos")]
    {
        options.attributes.transparent = Some(!cfg.reduce_transparency);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use crate::cli::{apply_runtime_cli_flags_best_effort, cli_info_output, maybe_run_cli_mode};

#[derive(Clone, Copy)]
pub(crate) struct CaSignals {
    pub(crate) status: Signal<ca::CaStatus>,
    pub(crate) active_external: Signal<Option<ca::ExternalCaSummary>>,
    pub(crate) detected_external: Signal<Vec<ca::ExternalCaSummary>>,
}

pub(crate) struct Controls {
    pub(crate) hub: Arc<Hub>,
    pub(crate) capture: Mutex<Option<Capture>>,
    pub(crate) status: Mutex<StatusMsg>,
    pub(crate) running: Mutex<bool>,
    pub(crate) listen: Mutex<String>,
    pub(crate) listen_port: Mutex<u16>,
    pub(crate) ca_status: Mutex<ca::CaStatus>,
    pub(crate) active_external_ca: Mutex<Option<ca::ExternalCaSummary>>,
    pub(crate) external_cas: Mutex<Vec<ca::ExternalCaSummary>>,
    /// User preference. Off until they turn on 「系统代理」.
    pub(crate) use_system_proxy: Mutex<bool>,
    /// True only after this session's `sysproxy::enable` returned `Applied`.
    pub(crate) proxy_applied: Mutex<bool>,
    /// Start, stop, and the proxy switch share this so they cannot interleave.
    pub(crate) ops: Mutex<()>,
    /// Next 「开始」binds `0.0.0.0` when this is on.
    pub(crate) listen_all: Mutex<bool>,
    pub(crate) update_state: Mutex<UpdateState>,
    pub(crate) redact_export: Mutex<bool>,
    pub(crate) redact_strict: Mutex<bool>,
    pub(crate) redact_fields: Mutex<String>,
    pub(crate) relay_url: Mutex<String>,
    pub(crate) relay_token: Mutex<String>,
    pub(crate) update_mirror_url: Mutex<String>,
    pub(crate) commercial_enabled: Mutex<bool>,
    pub(crate) license: Mutex<license::LicenseSummary>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) trial_started_at: Mutex<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) license_pubkey: Mutex<[u8; 32]>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) relay_push: Mutex<Option<relay::PushHandle>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) reverse_capture: Mutex<Option<crate::proxy::ReverseCapture>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) reverse_error: Mutex<String>,
    pub(crate) toast_seq: std::sync::atomic::AtomicU64,
    pub(crate) toast_queue: Mutex<Vec<(u64, StatusMsg)>>,
    pub(crate) config_error: Mutex<Option<String>>,
    pub(crate) config_path: Mutex<String>,
    /// Pending `(source_id, replayed_id)` pair for automatic post-replay diffing (E2).
    pub(crate) pending_replay_diff: Mutex<Option<(u64, u64)>>,
    /// Pending `onAction` report waiting for modal presentation in the UI frame tick.
    pub(crate) pending_action_run: Mutex<Option<ActionRunModalData>>,
    /// Session tabs (Live + read-only imported `.har`/`.chlsj` tabs) and cross-tab baseline (E10).
    pub(crate) session_tabs: Mutex<SessionTabsStore>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) enum UpdatePhase {
    #[default]
    Idle,
    Checking,
    Downloading {
        version: String,
        received: u64,
        total: u64,
    },
    Installing {
        version: String,
    },
    ReadyToRestart {
        version: String,
    },
    OpenedInstaller {
        version: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateCheckNotice {
    UpToDate(String),
    Available(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct UpdateState {
    pub(crate) phase: UpdatePhase,
    pub(crate) nudge: Option<String>,
    pub(crate) ignored: Option<String>,
    pub(crate) notes: Option<String>,
    pub(crate) published_at: Option<String>,
    pub(crate) last_check: Option<UpdateCheckNotice>,
}

impl UpdateState {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_disk() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            nudge: updater::nudge(),
            ignored: updater::ignored(),
            notes: updater::nudge_notes(),
            published_at: updater::nudge_published_at(),
            last_check: None,
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Checking
                | UpdatePhase::Downloading { .. }
                | UpdatePhase::Installing { .. }
        )
    }

    pub(crate) fn has_toolbar_pill(&self) -> bool {
        match &self.phase {
            UpdatePhase::Downloading { .. }
            | UpdatePhase::Installing { .. }
            | UpdatePhase::ReadyToRestart { .. }
            | UpdatePhase::OpenedInstaller { .. } => true,
            UpdatePhase::Idle | UpdatePhase::Checking => self.nudge.is_some(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ProfileSignals {
    pub(crate) saved: Signal<Vec<config::SavedProfile>>,
    pub(crate) history: Signal<Vec<config::SavedProfile>>,
    pub(crate) name: Signal<String>,
    pub(crate) filter: Signal<String>,
    pub(crate) filter_enabled: Signal<bool>,
    pub(crate) bypass: Signal<String>,
    pub(crate) rules: Signal<String>,
    pub(crate) rule_groups: Signal<Vec<config::RuleGroup>>,
    pub(crate) editing_group: Signal<Option<String>>,
    /// Optional `(group_name, 1-based line_no)` highlighted when jumping from a detail rule badge.
    pub(crate) focused_rule_line: Signal<Option<(Option<String>, usize)>>,
    pub(crate) upstream: Signal<String>,
    pub(crate) timeouts: Signal<config::ProxyTimeouts>,
    pub(crate) max_body_mb: Signal<u8>,
    pub(crate) rules_on: Signal<bool>,
    pub(crate) breaks_on: Signal<bool>,
    pub(crate) show_tunnels: Signal<bool>,
    pub(crate) show_non_http: Signal<bool>,
    pub(crate) hidden_non_http: Signal<usize>,
    pub(crate) proxy_auth: Signal<String>,
    pub(crate) allow_hosts: Signal<String>,
    pub(crate) allow_hosts_strict: Signal<bool>,
    pub(crate) allow_hosts_locked: Signal<bool>,
    pub(crate) allow_denied: Signal<allow_hosts::AllowDeniedSummary>,
    pub(crate) ssl_keylog_path: Signal<String>,
    pub(crate) ssl_keylog_locked: Signal<bool>,
    pub(crate) relay_url: Signal<String>,
    pub(crate) relay_accept: Signal<bool>,
    pub(crate) update_mirror_url: Signal<String>,
    pub(crate) commercial_enabled: Signal<bool>,
    pub(crate) license: Signal<license::LicenseSummary>,
    pub(crate) list_width: Signal<f32>,
    pub(crate) list_height: Signal<f32>,
    pub(crate) sidebar_width: Signal<f32>,
    pub(crate) sidebar_collapsed: Signal<bool>,
    pub(crate) layout_mode: Signal<config::LayoutMode>,
    pub(crate) panel_open: Signal<bool>,
    pub(crate) rules_panel_tab: Signal<u8>,
    pub(crate) filter_panel_open: Signal<bool>,
    pub(crate) preset_panel_open: Signal<bool>,
    pub(crate) import_open: Signal<bool>,
    pub(crate) access_open: Signal<bool>,
    pub(crate) quick_rule_prefill: Signal<Option<QuickRulePrefill>>,
    pub(crate) machine_settings_open: Signal<bool>,
    pub(crate) settings_open: Signal<bool>,
    pub(crate) settings_tab: Signal<SettingsTab>,
    pub(crate) scripts_open: Signal<bool>,
    pub(crate) shortcuts_open: Signal<bool>,
    pub(crate) shortcuts: ShortcutBindings,
    pub(crate) marker_modal_open: Signal<bool>,
    pub(crate) watch_open: Signal<bool>,
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) watch_rules: Signal<Vec<config::WatchRule>>,
    pub(crate) about_open: Signal<bool>,
    pub(crate) default_json_tree: Signal<bool>,
    pub(crate) show_tray: Signal<bool>,
    pub(crate) minimize_to_tray: Signal<bool>,
    pub(crate) onboarding_strip_dismissed: Signal<bool>,
    pub(crate) deselect_rev: Signal<u64>,
}

impl ProfileSignals {
    pub(crate) fn from_runtime(
        rt: &AppRuntime,
        saved: &config::Config,
        snap: &WorkspaceInitialSnapshot,
        default_json_tree: Signal<bool>,
    ) -> Self {
        let saved_sig = signal(saved.saved_profiles.clone());
        let name = if !saved.active_profile.trim().is_empty() {
            saved.active_profile.clone()
        } else {
            matched_saved_profile(
                &saved_sig.get(),
                &saved.filter,
                &saved.bypass_hosts,
                &saved.rules,
                &saved.upstream_proxy,
            )
            .unwrap_or_default()
        };
        #[cfg(not(target_arch = "wasm32"))]
        let (rules_val, groups_val) = (rt.controls.hub.rules_text(), rt.controls.hub.rule_groups());
        #[cfg(target_arch = "wasm32")]
        let (rules_val, groups_val) = (saved.rules.clone(), saved.rule_groups.clone());
        let allow_rt = config::runtime_allow_hosts(&saved.allow_hosts);
        let keylog_rt = config::runtime_ssl_keylog(&saved.ssl_keylog_path);
        Self {
            saved: saved_sig,
            history: signal(saved.profile_history.clone()),
            name: signal(name),
            filter: rt.filter,
            filter_enabled: rt.filter_enabled,
            bypass: signal(saved.bypass_hosts.clone()),
            rules: signal(rules_val),
            rule_groups: signal(groups_val),
            editing_group: signal(None),
            focused_rule_line: signal(None),
            upstream: signal(saved.upstream_proxy.clone()),
            timeouts: signal(saved.timeouts),
            max_body_mb: signal(config::clamp_max_body_mb(saved.max_body_mb)),
            rules_on: signal(saved.rules_enabled),
            breaks_on: signal(saved.breaks_enabled),
            show_tunnels: signal(saved.show_tunnel_failures),
            show_non_http: rt.show_non_http,
            hidden_non_http: signal(snap.hidden_non_http),
            proxy_auth: signal(config::runtime_proxy_auth(&saved.proxy_auth)),
            allow_hosts: signal(allow_rt.text),
            allow_hosts_strict: signal(allow_rt.strict),
            allow_hosts_locked: signal(allow_rt.locked),
            allow_denied: signal(snap.allow_denied.clone()),
            ssl_keylog_path: signal(keylog_rt.path),
            ssl_keylog_locked: signal(keylog_rt.locked),
            relay_url: signal(saved.relay_url.clone()),
            relay_accept: signal(saved.relay_accept),
            update_mirror_url: signal(saved.update_mirror_url.clone()),
            commercial_enabled: signal(lock_bool(&rt.controls.commercial_enabled)),
            license: signal(lock_get(&rt.controls.license)),
            list_width: signal(saved.list_width as f32),
            list_height: signal(saved.list_height as f32),
            sidebar_width: signal(config::clamp_sidebar_width(saved.sidebar_width) as f32),
            sidebar_collapsed: signal(saved.sidebar_collapsed),
            layout_mode: signal(saved.layout_mode),
            panel_open: signal(false),
            rules_panel_tab: signal(0),
            filter_panel_open: signal(false),
            preset_panel_open: signal(false),
            import_open: signal(false),
            access_open: signal(false),
            quick_rule_prefill: signal(None),
            machine_settings_open: signal(false),
            settings_open: rt.settings_open,
            settings_tab: signal(SettingsTab::General),
            scripts_open: rt.scripts_open,
            shortcuts_open: signal(false),
            shortcuts: ShortcutBindings::new(&saved.shortcuts),
            marker_modal_open: signal(false),
            watch_open: signal(false),
            watch_rules: rt.watch_rules,
            about_open: rt.about_open,
            default_json_tree,
            show_tray: rt.show_tray,
            minimize_to_tray: rt.minimize_to_tray,
            onboarding_strip_dismissed: signal(saved.onboarding_strip_dismissed),
            deselect_rev: signal(0),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DiagramResumeRows(pub(crate) Signal<Vec<Arc<RowLine>>>);

pub(crate) type ComposeDraft = (String, String, String, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ComposeBodyMode {
    #[default]
    Raw,
    Multipart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComposeMultipartRow {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) kind: multipart_build::MultipartPartKind,
    pub(crate) value: String,
    pub(crate) filename: String,
    pub(crate) content_type: String,
}

pub(crate) fn next_multipart_part_id() -> u64 {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl ComposeMultipartRow {
    pub(crate) fn new_text() -> Self {
        Self {
            id: next_multipart_part_id(),
            name: String::new(),
            kind: multipart_build::MultipartPartKind::Text,
            value: String::new(),
            filename: String::new(),
            content_type: String::new(),
        }
    }

    pub(crate) fn from_curl(part: &present::CurlFormPart) -> Self {
        Self {
            id: next_multipart_part_id(),
            name: part.name.clone(),
            kind: multipart_build::MultipartPartKind::from(part.kind),
            value: part.value.clone(),
            filename: part.filename.clone().unwrap_or_default(),
            content_type: part.content_type.clone().unwrap_or_default(),
        }
    }

    pub(crate) fn to_core_part(&self) -> multipart_build::MultipartPart {
        let filename = (!self.filename.trim().is_empty()).then(|| self.filename.clone());
        let content_type =
            (!self.content_type.trim().is_empty()).then(|| self.content_type.clone());
        multipart_build::MultipartPart {
            name: self.name.clone(),
            kind: self.kind,
            value: self.value.clone(),
            filename,
            content_type,
        }
    }
}

pub(crate) type MultipartDraftSaved = (ComposeBodyMode, Vec<ComposeMultipartRow>);

#[derive(Clone, Copy)]
pub(crate) struct Compose {
    pub(crate) composing: Signal<bool>,
    /// True when the open editor is the paused response, not the request.
    pub(crate) response: Signal<bool>,
    /// Flow id when Compose is actively editing a paused breakpoint flow.
    pub(crate) paused_id: Signal<Option<u64>>,
    pub(crate) method: Signal<String>,
    pub(crate) url: Signal<String>,
    pub(crate) headers: Signal<String>,
    pub(crate) body: Signal<String>,
    pub(crate) body_mode: Signal<ComposeBodyMode>,
    pub(crate) multipart_parts: Signal<Vec<ComposeMultipartRow>>,
    pub(crate) multipart_error: Signal<String>,
    pub(crate) status: Signal<String>,
    pub(crate) draft_saved: Signal<ComposeDraft>,
    pub(crate) multipart_draft_saved: Signal<MultipartDraftSaved>,
    pub(crate) recent: Signal<Vec<ComposeDraft>>,
    pub(crate) inline_mock: InlineMockSignals,
}

impl Compose {
    pub(crate) fn from_config(saved: &config::Config) -> Self {
        Self {
            composing: signal(false),
            response: signal(false),
            paused_id: signal(None),
            method: signal(String::new()),
            url: signal(String::new()),
            headers: signal(String::new()),
            body: signal(String::new()),
            body_mode: signal(ComposeBodyMode::Raw),
            multipart_parts: signal(Vec::new()),
            multipart_error: signal(String::new()),
            status: signal(String::new()),
            draft_saved: signal(Default::default()),
            multipart_draft_saved: signal(Default::default()),
            recent: signal(
                saved
                    .compose_history
                    .iter()
                    .map(|i| {
                        (
                            i.method.clone(),
                            i.url.clone(),
                            i.headers.clone(),
                            i.body.clone(),
                        )
                    })
                    .collect(),
            ),
            inline_mock: InlineMockSignals::new(),
        }
    }
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct SeqCandidate {
    pub(crate) id: u64,
    pub(crate) method: String,
    pub(crate) host: String,
    pub(crate) path: String,
    pub(crate) status: Option<u16>,
    pub(crate) failed: bool,
    pub(crate) elapsed: String,
    pub(crate) comment: String,
    pub(crate) checked: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct SeqBuilder {
    pub(crate) open: Signal<bool>,
    pub(crate) items: Signal<Vec<SeqCandidate>>,
    pub(crate) resume_ids: Signal<Vec<u64>>,
    pub(crate) resume_view_mode: Signal<u8>,
    pub(crate) include_response: Signal<bool>,
    pub(crate) include_query: Signal<bool>,
    pub(crate) output: Signal<String>,
    pub(crate) diagram: Signal<present::SequenceDiagramData>,
    pub(crate) view_mode: Signal<u8>,
    pub(crate) source_flowchart: Signal<bool>,
    pub(crate) hover_bar: Signal<Option<usize>>,
    pub(crate) redact_open: Signal<bool>,
    pub(crate) redact_export: Signal<bool>,
    pub(crate) redact_strict: Signal<bool>,
    pub(crate) redact_fields: Signal<String>,
    pub(crate) redact_flow_id: Signal<Option<u64>>,
    /// Created with the app, not inside a panel. Virtualized rows can still read
    /// these for a frame after the panel closes, so they must outlive it.
    pub(crate) viewport_w: Signal<f32>,
    pub(crate) track_w: Signal<f32>,
    pub(crate) layout: Memo<(Vec<f32>, f32)>,
    pub(crate) flat_rows: Memo<Vec<DepFlatRow>>,
}

impl SeqBuilder {
    pub(crate) fn from_config(saved: &config::Config) -> Self {
        let diagram = signal(present::SequenceDiagramData::default());
        let viewport_w = signal(0.0_f32);
        Self {
            open: signal(false),
            items: signal(Vec::new()),
            resume_ids: signal(Vec::new()),
            resume_view_mode: signal(0),
            include_response: signal(true),
            include_query: signal(false),
            output: signal(String::new()),
            diagram,
            view_mode: signal(0),
            source_flowchart: signal(false),
            hover_bar: signal(None),
            redact_open: signal(false),
            redact_export: signal(saved.redact_export),
            redact_strict: signal(saved.redact_strict),
            redact_fields: signal(saved.redact_fields.clone()),
            redact_flow_id: signal(None),
            viewport_w,
            track_w: signal(0.0_f32),
            layout: computed(move || diagram.with(|d| swimlane_layout(d, viewport_w.get()))),
            flat_rows: computed(move || diagram.with(build_dep_flat_rows)),
        }
    }
}

/// Header and rows keep a 2pt selection bar plus `px_3` (12pt). The filter uses the same inset.
pub(crate) const SEQ_PREVIEW_CAP: usize = 200;
pub(crate) const LIST_PAD_END: f32 = 12.0;
/// A set bit collapses that detail card. All content cards persist in config; only diff stays window-only.
#[allow(unused_imports)]
pub(crate) use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
#[allow(unused_imports)]
pub(crate) use zniff_ui::primitives::{
    CONTROL_H, CONTROL_TEXT, FOLD_DIFF, FOLD_MESSAGES, FOLD_QUERY, FOLD_REQ_BODY, FOLD_REQ_HEADERS,
    FOLD_RES_BODY, FOLD_RES_HEADERS, FOLD_RES_TRAILERS, LIST_INSET,
};
