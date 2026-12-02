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
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn cli_info_output(args: &[String]) -> Option<String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Some(format!(
            concat!(
                "zniff {}\n",
                "\n",
                "Usage:\n",
                "  zniff [--data-dir <dir>] [--proxy-auth <user:pass>]         Open desktop window\n",
                "  zniff --web [--web-bind <ip>] [--web-port <port>] [--web-prefix <path>]\n",
                "              [--web-auth <user:pass>] [--bind <ip>] [-p|--port <port>]\n",
                "              [--reverse <route>]... [--reverse-port <port>] [--reverse-bind <ip>]\n",
                "              [--data-dir <dir>] [--proxy-auth <user:pass>]\n",
                "              [--relay --token <secret> [--relay-bind <ip>] [--relay-port <port>]\n",
                "               [--relay-prefix <path>] [--view-auth <user:pass>] [--no-capture]]\n",
                "  zniff --relay --token <secret> [--prefix <path>] [--view-auth <user:pass>]\n",
                "              [--bind <ip>] [-p|--port <port>] [--data-dir <dir>]\n",
                "  zniff --mcp [-p|--port <port>] [--data-dir <dir>]\n",
                "\n",
                "Options:\n",
                "  --data-dir <dir>         Override CA & config directory (env: ZNIFF_DATA_DIR)\n",
                "  --proxy-auth <user:pass> Require Basic auth on capture port (env: ZNIFF_PROXY_AUTH)\n",
                "  --allow-hosts <hosts>    Restrict proxied domains, comma/line separated (env: ZNIFF_ALLOW_HOSTS)\n",
                "  --strict-allow-hosts     Deny all proxied domains when allow_hosts is empty (env: ZNIFF_STRICT_ALLOW_HOSTS)\n",
                "  --web-prefix <path>      URL path prefix for --web console (env: ZNIFF_WEB_PREFIX)\n",
                "  --web-auth <user:pass>   Require Basic auth on the --web console\n",
                "                           (env: ZNIFF_WEB_AUTH, config: web_auth)\n",
                "  --reverse <route>        Enable plain-HTTP reverse proxy MITM route (repeatable;\n",
                "                           e.g. 'vicanso.dev -> https://origin.vicanso.dev preserve-host';\n",
                "                           env: ZNIFF_REVERSE)\n",
                "  --reverse-port <port>    Reverse proxy port next to --web (default 8880,\n",
                "                           env: ZNIFF_REVERSE_PORT)\n",
                "  --reverse-bind <ip>      Reverse proxy bind address (default 127.0.0.1,\n",
                "                           env: ZNIFF_REVERSE_BIND)\n",
                "  --relay-port <port>      Relay port next to --web (default 8879, bind 0.0.0.0)\n",
                "  --relay-prefix <path>    URL path prefix for relay (--prefix on standalone --relay,\n",
                "                           env: ZNIFF_RELAY_PREFIX)\n",
                "  --no-capture             With --web --relay or --web --reverse: never open forward capture port\n",
                "  --view-auth <user:pass>  Require Basic auth to view relay share pages\n",
                "                           (env: ZNIFF_RELAY_VIEW_AUTH, config: relay_view_auth)\n",
                "  -V, --version            Print version and exit\n",
                "  -h, --help               Print help and exit"
            ),
            env!("CARGO_PKG_VERSION"),
        ));
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        return Some(format!("zniff {}", env!("CARGO_PKG_VERSION")));
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn apply_global_cli_flags(args: &[String]) -> std::result::Result<(), String> {
    let take_val = |idx: &mut usize, flag: &str, trim: bool, err: &str| {
        let arg = args[*idx].as_str();
        let raw = if let Some(v) = arg.strip_prefix(flag).and_then(|s| s.strip_prefix('=')) {
            v
        } else if arg == flag {
            *idx += 1;
            args.get(*idx)
                .map(String::as_str)
                .ok_or_else(|| err.to_string())?
        } else {
            return Ok(None);
        };
        let val = if trim { raw.trim() } else { raw };
        (!trim || !val.is_empty())
            .then_some(Some(val))
            .ok_or_else(|| err.to_string())
    };
    let mut idx = 0;
    while idx < args.len() {
        if let Some(v) = take_val(
            &mut idx,
            "--data-dir",
            true,
            "缺少数据目录路径 (--data-dir)",
        )? {
            ca::set_data_dir_override(v);
        } else if let Some(v) = take_val(
            &mut idx,
            "--proxy-auth",
            false,
            "缺少代理认证参数 (--proxy-auth <user:pass>)",
        )? {
            config::set_proxy_auth_override(v);
        } else if let Some(v) = take_val(
            &mut idx,
            "--allow-hosts",
            true,
            "缺少允许域名列表 (--allow-hosts <hosts>)",
        )? {
            config::set_allow_hosts_override(v);
        } else {
            let arg = args[idx].as_str();
            if arg == "--strict-allow-hosts" {
                config::set_strict_allow_hosts_override(true);
            } else if matches!(arg, "--reverse" | "--reverse-port" | "--reverse-bind") {
                idx += 1;
            }
        }
        idx += 1;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn apply_runtime_cli_flags_best_effort() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = apply_global_cli_flags(&args);
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_mcp_port(args: &[String], default_port: u16) -> u16 {
    let mut port = default_port;
    let mut idx = 0usize;
    while idx < args.len() {
        let arg = args[idx].as_str();
        if let Some(raw) = arg.strip_prefix("--port=").or_else(|| {
            matches!(arg, "--port" | "-p")
                .then(|| {
                    idx += 1;
                    args.get(idx).map(String::as_str)
                })
                .flatten()
        }) {
            if let Some(parsed) = present::parse_port(raw) {
                port = parsed;
            }
        } else if matches!(
            arg,
            "--data-dir" | "--proxy-auth" | "--reverse" | "--reverse-port" | "--reverse-bind"
        ) {
            idx += 1;
        }
        idx += 1;
    }
    port
}

/// Headless modes exit before the desktop window. `--web` serves the operator
/// console and leaves the capture port closed. `--relay` and `--mcp` are separate.
#[cfg(not(target_arch = "wasm32"))]
pub fn maybe_run_cli_mode() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(info) = cli_info_output(&args) {
        println!("{info}");
        return Some(0);
    }
    if let Err(err) = apply_global_cli_flags(&args) {
        eprintln!("{err}");
        return Some(2);
    }
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    let (web, relay_mode, mcp) = (has("--web"), has("--relay"), has("--mcp"));
    if has("--no-capture") && !web {
        eprintln!("--no-capture 只用于 zniff --web --relay 或 zniff --web --reverse");
        return Some(2);
    }
    if mcp && (web || relay_mode) {
        eprintln!("zniff --mcp 不能和 --web 或 --relay 一起用");
        return Some(2);
    }
    let saved = saved_config();
    if web {
        return Some(web::run_cli(&args, saved.listen_port));
    }
    if relay_mode {
        return Some(relay::run_cli(
            &args,
            saved.listen_port,
            &saved.relay_token,
            &saved.relay_view_auth,
        ));
    }
    mcp.then(|| mcp::run_stdio_bridge(parse_mcp_port(&args, saved.listen_port)))
}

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
    pub(crate) relay_url: Signal<String>,
    pub(crate) relay_accept: Signal<bool>,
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
    pub(crate) marker_modal_open: Signal<bool>,
    pub(crate) watch_open: Signal<bool>,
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
            relay_url: signal(saved.relay_url.clone()),
            relay_accept: signal(saved.relay_accept),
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
            marker_modal_open: signal(false),
            watch_open: signal(false),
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
    pub(crate) status: Signal<String>,
    pub(crate) draft_saved: Signal<ComposeDraft>,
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
            status: signal(String::new()),
            draft_saved: signal(Default::default()),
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
pub(crate) const LIST_INSET: f32 = 14.0;
/// Most checked flows the sequence-diagram previews draw. Copy keeps them all.
pub(crate) const SEQ_PREVIEW_CAP: usize = 200;
pub(crate) const LIST_PAD_END: f32 = 12.0;
/// A set bit collapses that detail card. All content cards persist in config; only diff stays window-only.
pub(crate) const FOLD_QUERY: u8 = 1;
pub(crate) const FOLD_DIFF: u8 = 1 << 1;
pub(crate) const FOLD_MESSAGES: u8 = 1 << 2;
pub(crate) const FOLD_RES_BODY: u8 = 1 << 3;
pub(crate) const FOLD_RES_HEADERS: u8 = 1 << 4;
pub(crate) const FOLD_REQ_HEADERS: u8 = 1 << 5;
pub(crate) const FOLD_REQ_BODY: u8 = 1 << 6;
/// Toolbar controls share one compact desktop size tier (`ControlSize::Sm`).
pub(crate) const CONTROL_H: f32 = ControlSize::Sm.height();
pub(crate) const CONTROL_TEXT: f32 = TEXT_SM;

pub(crate) fn ui_langs() -> Signal<Option<Lang>> {
    use_context().expect("language signal")
}

pub(crate) fn ui_lang(langs: Signal<Option<Lang>>) -> Lang {
    langs
        .get()
        .unwrap_or_else(|| lang_from_tag(locale().as_str()))
}

pub(crate) fn tr(zh: &'static str, en: &'static str) -> impl Fn() -> String + 'static {
    let langs = ui_langs();
    move || t(ui_lang(langs), zh, en).to_string()
}

pub(crate) fn tr_opt(
    zh: &'static str,
    en: &'static str,
) -> impl Fn() -> Option<SharedString> + Copy + 'static {
    let langs = ui_langs();
    move || Some(SharedString::from(t(ui_lang(langs), zh, en)))
}
