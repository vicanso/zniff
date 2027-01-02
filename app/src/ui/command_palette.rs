#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use nsh_base::{CommandEntry, CommandGroup, CommandItem};

pub(crate) struct CommandPaletteState {
    pub(crate) lang: Lang,
    pub(crate) running: bool,
    pub(crate) proxy_on: bool,
    pub(crate) has_rows: bool,
    pub(crate) has_selection: bool,
    pub(crate) selected_color: Option<session::FlowColor>,
    pub(crate) active_tab_read_only: bool,
    pub(crate) layout_mode: config::LayoutMode,
    pub(crate) sidebar_collapsed: bool,
    pub(crate) pretty: bool,
    pub(crate) default_json_tree: bool,
    pub(crate) show_non_http: bool,
    pub(crate) adb_count: usize,
    pub(crate) network_preset: Option<NetworkPreset>,
    pub(crate) theme_mode: config::ThemeMode,
    pub(crate) action_scripts: Vec<crate::script_spec::ScriptSummary>,
    pub(crate) shortcut_overrides: BTreeMap<String, String>,
}

const CAPTURE_CMDS: &[&str] = &[
    "open_watch|打开匹配提醒（Watch）|Open Watch Alerts|watch alert notify monitor 提醒 监控 告警",
    "new_request|构造请求|New request|compose request curl http 构造 请求",
    "add_marker|插入会话标记|Insert session marker|marker mark divider timeline 标记 分隔线",
    "replay_selected|重放当前选中流量|Replay selected flow|replay resend repeat 重放 重发",
    "focus_filter|聚焦列表过滤输入框|Focus list filter input|filter search find 过滤 过滤框 搜索",
    "clear_all|清空全部流量|Clear all flows|clear reset trash 清空",
    "clear_unpinned|清空未星标流量|Clear unstarred flows|clear unstarred pin 星标 清空",
    "restore_to_live|恢复到主会话|Restore to live session|restore tab live session merge 恢复 主会话 实时",
];

#[cfg(not(target_arch = "wasm32"))]
const LAUNCH_CMDS: &[&str] = &[
    "launch_browser|启动免证书隔离浏览器（Chromium）|Launch isolated browser|browser chrome chromium spki 浏览器",
    "launch_terminal|启动预注入代理终端|Launch proxied terminal|terminal shell term env 终端",
    "copy_env|复制代理环境变量|Copy proxy env|env export proxy 环境变量",
    "copy_mcp|复制 MCP 配置 JSON|Copy MCP config|mcp ai claude cursor 配置",
];

const COPY_CMDS: &[&str] = &[
    "copy_for_ai|复制给 AI（脱敏 Markdown 上下文）|Copy for AI (redacted Markdown)|ai llm markdown prompt copy redact debug 复制 脱敏",
    "copy_httpie|复制为 HTTPie 命令|Copy as HTTPie|copy httpie http cli 复制",
    "copy_powershell|复制为 PowerShell（Invoke-RestMethod）|Copy as PowerShell (Invoke-RestMethod)|copy powershell ps invoke-restmethod windows 复制",
    "copy_axios|复制为 JS（axios）|Copy as JS (axios)|copy axios js javascript node 复制",
    "copy_kotlin_okhttp|复制为 Kotlin（OkHttp）|Copy as Kotlin (OkHttp)|copy kotlin okhttp android jvm 复制",
    "copy_swift_urlsession|复制为 Swift（URLSession）|Copy as Swift (URLSession)|copy swift urlsession ios macos 复制",
];

const EXPORT_CMDS: &[&str] = &[
    "save_session|保存会话…|Save session…|save session har export 保存 会话 存档",
    "export_har|导出 HAR 1.2|Export HAR 1.2|har export 导出",
    "export_pcap|导出 PCAP 抓包|Export PCAP capture|pcap tcpdump wireshark export 导出",
    "export_diagnostics|导出诊断包…|Export Diagnostics…|diagnostics debug issue bug support export 诊断 排查 导出",
    "export_html|导出 HTML 快照|Export HTML snapshot|html snapshot export 快照 导出",
    "export_openapi_json|导出 OpenAPI 3.0 JSON|Export OpenAPI 3.0 JSON|openapi swagger json api 导出",
    "export_openapi_yaml|导出 OpenAPI 3.0 YAML|Export OpenAPI 3.0 YAML|openapi swagger yaml yml api 导出",
    "export_postman|导出 Postman Collection v2.1|Export Postman Collection v2.1|postman collection json api export 导出",
    "export_bruno|导出 Bruno（.bru）|Export Bruno (.bru)|bruno bru collection api export 导出",
    "export_http|导出 .http（REST Client）|Export .http (REST Client)|http rest vscode jetbrains collection export 导出",
    "sequence_diagram|生成时序图 / 瀑布图 / 依赖图|Sequence / waterfall / dependency diagram|sequence mermaid waterfall graph 时序图 瀑布图",
];

#[cfg(not(target_arch = "wasm32"))]
const EXPORT_DESKTOP_CMDS: &[&str] = &[
    "init_scripts|初始化脚本目录（zniff-script.d.ts）|Initialize scripts dir (zniff-script.d.ts)|script tsx dts init 脚本",
    "copy_openapi_yaml|复制 OpenAPI 3.0 YAML|Copy OpenAPI 3.0 YAML|openapi swagger yaml copy 复制",
    "export_mock_dir|生成本地 Mock 目录…|Export local Mock directory…|mock map-local stub 本地 目录",
    "open_session|打开会话…|Open session…|open load session har chlsj 打开 会话",
    "import_har|导入 HAR / Charles 会话…|Import HAR / .chlsj…|import har chlsj charles 导入",
    "import_rules|导入 Whistle / Charles 规则…|Import Whistle / Charles rules…|import whistle charles xml txt 迁移 导入",
];

const VIEW_CMDS: &[&str] = &[
    "show_summary|回到当前列表统计视图|Show filtered summary|summary stats 统计",
    "zoom_in|放大界面与字体|Zoom in UI & font|zoom font scale larger 放大 缩放 字体",
    "zoom_out|缩小界面与字体|Zoom out UI & font|zoom font scale smaller 缩小 缩放 字体",
    "zoom_reset|重置界面缩放（100%）|Reset UI zoom (100%)|zoom reset 100% 重置 缩放",
    "open_settings|打开设置|Open Settings|settings preferences config 设置 偏好 证书 上游 安全 中继",
    "open_scripts|脚本管理…|Scripts…|script tsx interceptor inspector action 脚本",
    "open_shortcuts|快捷键速查|Keyboard shortcuts|shortcut key keymap help 快捷键 帮助",
    "open_about|关于 zniff|About zniff|about version 关于 版本",
];

const VIEW_TOGGLES: &[&str] = &[
    "toggle_layout|切换为上下分栏布局|Switch to Top/Bottom layout|切换为左右分栏布局|Switch to Split layout|layout split topbottom 布局 分栏",
    "toggle_sidebar|展开域名/应用分面侧栏|Show domains & apps sidebar|收起域名/应用分面侧栏|Hide domains & apps sidebar|sidebar facets domains 侧栏 域名",
    "toggle_pretty|切换为原文展示|Switch to Raw body view|切换为默认美化展示|Switch to Pretty body view|pretty raw format 美化 原文",
    "toggle_json_tree|关闭默认 JSON 树形视图|Disable JSON tree by default|开启默认 JSON 树形视图|Enable JSON tree by default|json tree 树形",
    "toggle_non_http|隐藏非 HTTP 连接（TCP/TLS）|Hide non-HTTP connections (TCP/TLS)|显示非 HTTP 连接（TCP/TLS）|Show non-HTTP connections (TCP/TLS)|tcp tls tunnel non-http 非 http 隧道",
];

const THEME_CMDS: &[(&str, config::ThemeMode)] = &[
    (
        "theme_system|主题：跟随系统|Theme: Follow System|theme system appearance 主题 系统",
        config::ThemeMode::System,
    ),
    (
        "theme_light|主题：浅色模式|Theme: Light|theme light appearance 主题 浅色",
        config::ThemeMode::Light,
    ),
    (
        "theme_dark|主题：深色模式|Theme: Dark|theme dark appearance 主题 深色",
        config::ThemeMode::Dark,
    ),
];

fn resolve_cmd_shortcut(id: &str, overrides: &BTreeMap<String, String>) -> Option<String> {
    if id == "show_summary" {
        return Some("escape".to_string());
    }
    let action = match id {
        "add_marker" => ShortcutAction::InsertMarker,
        "save_session" => ShortcutAction::SaveSession,
        #[cfg(not(target_arch = "wasm32"))]
        "open_session" => ShortcutAction::OpenSession,
        "replay_selected" => ShortcutAction::ReplayFlow,
        "focus_filter" => ShortcutAction::FocusFilter,
        "clear_all" => ShortcutAction::ClearSession,
        "zoom_in" => ShortcutAction::ZoomIn,
        "zoom_out" => ShortcutAction::ZoomOut,
        "zoom_reset" => ShortcutAction::ZoomReset,
        "open_settings" => ShortcutAction::OpenSettings,
        "open_shortcuts" => ShortcutAction::OpenShortcuts,
        _ => return None,
    };
    match overrides.get(action.id()) {
        Some(spec) if spec.is_empty() => None,
        Some(spec) => Some(spec.clone()),
        None => Some(action.default_spec().to_string()),
    }
}

fn make_cmd(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    group: &'static str,
    kw: &str,
) -> CommandItem {
    let words: Vec<SharedString> = kw
        .split_whitespace()
        .map(|w| SharedString::from(w.to_string()))
        .collect();
    CommandItem::new(id, label).group(group).keywords(words)
}

fn push_packed_cmds(
    items: &mut Vec<CommandItem>,
    rows: &[&'static str],
    group: &'static str,
    state: &CommandPaletteState,
) {
    for &row in rows {
        let mut p = row.splitn(4, '|');
        let (Some(id), Some(zh), Some(en), Some(kw)) = (p.next(), p.next(), p.next(), p.next())
        else {
            continue;
        };
        let disabled = match id {
            "sequence_diagram" => !state.has_rows,
            "restore_to_live" => !state.active_tab_read_only || !state.has_rows,
            "replay_selected" | "show_summary" => !state.has_selection,
            s if s.starts_with("copy_")
                && !matches!(s, "copy_env" | "copy_mcp" | "copy_openapi_yaml") =>
            {
                !state.has_selection
            }
            _ => false,
        };
        let mut item = make_cmd(id, t(state.lang, zh, en), group, kw).disabled(disabled);
        if let Some(sc) = resolve_cmd_shortcut(id, &state.shortcut_overrides) {
            item = item.shortcut(sc);
        }
        items.push(item);
    }
}

fn push_capture_and_script_items(items: &mut Vec<CommandItem>, state: &CommandPaletteState) {
    let lang = state.lang;
    let g_cap = t(lang, "抓包", "Capture");
    let cap_lbl = if state.running {
        t(lang, "停止抓包", "Stop capture")
    } else {
        t(lang, "开始抓包", "Start capture")
    };
    items.push(make_cmd(
        "toggle_capture",
        cap_lbl,
        g_cap,
        "capture start stop proxy 抓包 开始 停止",
    ));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let sys_lbl = if state.proxy_on {
            t(lang, "关闭系统代理", "Disable system proxy")
        } else {
            t(lang, "开启系统代理", "Enable system proxy")
        };
        items.push(
            make_cmd(
                "toggle_sysproxy",
                sys_lbl,
                g_cap,
                "system proxy sysproxy 系统代理",
            )
            .checked(state.proxy_on),
        );
        let adb_lbl = if state.adb_count > 0 {
            format!(
                "{} (ADB · {})",
                t(
                    lang,
                    "断开 Android ADB 代理",
                    "Disconnect Android ADB proxy"
                ),
                state.adb_count
            )
        } else {
            t(lang, "配置 Android ADB 代理", "Configure Android ADB proxy").to_string()
        };
        items.push(
            make_cmd(
                "toggle_adb",
                adb_lbl,
                t(lang, "免配抓包", "Launch"),
                "adb android usb mobile 安卓",
            )
            .checked(state.adb_count > 0),
        );
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (state.proxy_on, state.adb_count);
    let g_exp = t(lang, "导出与分析", "Export & Tools");
    for s in state.action_scripts.iter().filter(|s| s.exports.on_action) {
        let title = s
            .meta
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(&s.id);
        items.push(make_cmd(
            format!("run_script:{}", s.id),
            format!("{}: {title}", t(lang, "执行动作脚本", "Run action script")),
            g_exp,
            &format!("script action run {} 脚本 动作", s.id),
        ));
    }
}

fn push_network_and_view_items(items: &mut Vec<CommandItem>, state: &CommandPaletteState) {
    let (lang, g_net, g_view) = (
        state.lang,
        t(state.lang, "网络条件", "Network"),
        t(state.lang, "视图与设置", "View & Settings"),
    );
    for &p in NetworkPreset::ALL {
        items.push(
            make_cmd(
                p.command_id(),
                format!("{}: {}", t(lang, "网络条件", "Network"), p.label(lang)),
                g_net,
                "network throttle 3g slow latency offline 网络 弱网 限速 延迟 离线",
            )
            .checked(state.network_preset == Some(p)),
        );
    }
    let flags = [
        (state.layout_mode == config::LayoutMode::Split, false),
        (state.sidebar_collapsed, false),
        (state.pretty, true),
        (state.default_json_tree, true),
        (state.show_non_http, true),
    ];
    for (&row, (flag, checkable)) in VIEW_TOGGLES.iter().zip(flags) {
        let mut p = row.splitn(6, '|');
        let (Some(id), Some(zt), Some(et), Some(zf), Some(ef), Some(kw)) =
            (p.next(), p.next(), p.next(), p.next(), p.next(), p.next())
        else {
            continue;
        };
        let mut item = make_cmd(
            id,
            if flag {
                t(lang, zt, et)
            } else {
                t(lang, zf, ef)
            },
            g_view,
            kw,
        );
        if checkable {
            item = item.checked(flag);
        }
        items.push(item);
    }
    for &(row, mode) in THEME_CMDS {
        let mut p = row.splitn(4, '|');
        if let (Some(id), Some(zh), Some(en), Some(kw)) = (p.next(), p.next(), p.next(), p.next()) {
            items.push(make_cmd(id, t(lang, zh, en), g_view, kw).checked(state.theme_mode == mode));
        }
    }
}

fn push_color_items(items: &mut Vec<CommandItem>, state: &CommandPaletteState) {
    let lang = state.lang;
    let group = t(lang, "标记颜色", "Highlight");
    let can_highlight = state.has_selection && !state.active_tab_read_only;
    for color in session::FlowColor::ALL {
        let lbl = format!(
            "{}: {}",
            t(lang, "标记颜色", "Highlight color"),
            color.label_full(lang)
        );
        let kw = format!(
            "color highlight tag {} {} 颜色 标记 高亮",
            color.as_str(),
            color.label_full(Lang::Zh)
        );
        items.push(
            make_cmd(format!("color_{}", color.as_str()), lbl, group, &kw)
                .checked(state.selected_color == Some(color))
                .disabled(!can_highlight),
        );
    }
    items.push(
        make_cmd(
            "color_clear",
            t(lang, "清除颜色标记", "Clear highlight color"),
            group,
            "color highlight clear remove 颜色 标记 清除",
        )
        .disabled(!can_highlight || state.selected_color.is_none()),
    );
}

pub(crate) fn build_command_items(state: CommandPaletteState) -> Vec<CommandItem> {
    let lang = state.lang;
    let mut items = Vec::with_capacity(72);
    let groups: &[(&[&'static str], &'static str, &'static str)] = &[
        (CAPTURE_CMDS, "抓包", "Capture"),
        #[cfg(not(target_arch = "wasm32"))]
        (LAUNCH_CMDS, "免配抓包", "Launch"),
        (COPY_CMDS, "复制代码片段", "Copy as Code"),
        (EXPORT_CMDS, "导出与分析", "Export & Tools"),
        #[cfg(not(target_arch = "wasm32"))]
        (EXPORT_DESKTOP_CMDS, "导出与分析", "Export & Tools"),
        (VIEW_CMDS, "视图与设置", "View & Settings"),
    ];
    for &(cmds, zh, en) in groups {
        push_packed_cmds(&mut items, cmds, t(lang, zh, en), &state);
    }
    push_capture_and_script_items(&mut items, &state);
    push_color_items(&mut items, &state);
    push_network_and_view_items(&mut items, &state);
    items
}

fn load_action_scripts(controls: &Controls) -> Vec<crate::script_spec::ScriptSummary> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::script_store::list_script_summaries(controls.hub.ca.dir(), &controls.hub.scripts())
    }
    #[cfg(target_arch = "wasm32")]
    {
        controls.hub.script_summaries()
    }
}

#[derive(Clone)]
struct PaletteCtx {
    open: Signal<bool>,
    shortcuts_open: Signal<bool>,
    filter_focus: ElementRef,
    controls: Arc<Controls>,
    running: Signal<bool>,
    proxy_on: Signal<bool>,
    rows: Signal<Vec<Arc<RowLine>>>,
    has_rows: Memo<bool>,
    filter: Signal<String>,
    pretty: Signal<bool>,
    profiles: ProfileSignals,
    compose: Compose,
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    has_selection: Memo<bool>,
    shown: Shown,
    action_scripts: Vec<crate::script_spec::ScriptSummary>,
    baseline: Signal<Option<u64>>,
    layout_ui: Option<LayoutUiState>,
    scripts_ui: Option<ScriptsUiState>,
    langs: Signal<Option<Lang>>,
}

impl PaletteCtx {
    fn snapshot_items(&self) -> Vec<CommandItem> {
        #[cfg(not(target_arch = "wasm32"))]
        let adb_count = launcher::configured_adb_count();
        #[cfg(target_arch = "wasm32")]
        let adb_count = 0usize;
        let network_preset = if self.profiles.rules_on.get() {
            self.profiles
                .rule_groups
                .with(|g| active_preset_from_state(detect_network_group_state(g)))
        } else {
            Some(NetworkPreset::None)
        };
        let selected_color = self.selected.get().and_then(|id| {
            with_active_session(&self.controls, |s| {
                s.get(id).and_then(session::Flow::flow_color)
            })
        });
        build_command_items(CommandPaletteState {
            lang: ui_lang(self.langs),
            running: self.running.get(),
            proxy_on: self.proxy_on.get(),
            has_rows: self.has_rows.get(),
            has_selection: self.has_selection.get(),
            selected_color,
            active_tab_read_only: is_active_tab_read_only(&self.controls),
            layout_mode: self.profiles.layout_mode.get(),
            sidebar_collapsed: self.profiles.sidebar_collapsed.get(),
            pretty: self.pretty.get(),
            default_json_tree: self.profiles.default_json_tree.get(),
            show_non_http: self.profiles.show_non_http.get(),
            adb_count,
            network_preset,
            theme_mode: appearance_prefs()
                .map(|p| p.theme_mode.get())
                .unwrap_or(config::ThemeMode::System),
            action_scripts: self.action_scripts.clone(),
            shortcut_overrides: self.profiles.shortcuts.overrides.get(),
        })
    }
}

fn dispatch_palette_toggles(id: &str, ctx: &PaletteCtx) -> bool {
    let c = &ctx.controls;
    match id {
        "toggle_layout" => {
            let next = if ctx.profiles.layout_mode.get_untracked() == config::LayoutMode::Split {
                config::LayoutMode::TopBottom
            } else {
                config::LayoutMode::Split
            };
            apply_builtin_layout_mode(ctx.layout_ui, ctx.profiles.layout_mode, next, c);
        }
        "toggle_sidebar" => {
            let next = !ctx.profiles.sidebar_collapsed.get();
            ctx.profiles.sidebar_collapsed.set(next);
            save_config_or_notify(c, PrefName::List, |cfg| cfg.sidebar_collapsed = next);
        }
        "toggle_pretty" | "toggle_json_tree" => {
            let is_tree = id == "toggle_json_tree";
            let next = if is_tree {
                !ctx.profiles.default_json_tree.get()
            } else {
                !ctx.pretty.get()
            };
            if is_tree {
                ctx.profiles.default_json_tree.set(next);
            }
            if !is_tree || next {
                ctx.pretty.set(next || is_tree);
                ctx.shown.pretty.set(next || is_tree);
            }
            save_config_or_notify(c, PrefName::Pretty, |cfg| {
                if is_tree {
                    cfg.default_json_tree = next;
                    if next {
                        cfg.default_pretty = true;
                    }
                } else {
                    cfg.default_pretty = next;
                }
            });
            publish_detail_for_controls(
                &ctx.shown,
                c,
                ctx.selected.get(),
                ui_lang(ctx.langs),
                ctx.baseline.get(),
            );
        }
        "toggle_non_http" => set_show_non_http(
            ctx.profiles.show_non_http,
            ctx.selected,
            c,
            !ctx.profiles.show_non_http.get(),
        ),
        _ => return false,
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
fn dispatch_desktop_command(id: &str, ctx: &PaletteCtx) -> bool {
    let c = ctx.controls.clone();
    match id {
        "toggle_sysproxy" => toggle_system_proxy(c),
        "launch_browser" => {
            let url = selected_browser_start_url(&c, ctx.selected.get());
            launch_browser_action(c, url);
        }
        "launch_terminal" => launch_terminal_action(c),
        "toggle_adb" => toggle_adb_action(c),
        "copy_env" => copy_proxy_env(&c),
        "copy_mcp" => copy_mcp_config(&c),
        "copy_openapi_yaml" => copy_openapi_yaml(&c, Some(ctx.profiles), &ctx.filter.get()),
        "export_mock_dir" => export_mock_dir(c, &ctx.filter.get(), ctx.profiles.rules),
        #[cfg(not(target_arch = "wasm32"))]
        "open_session" => open_session_file(c),
        "import_har" => prompt_import_har(c),
        "import_rules" => prompt_import_migration(c, ctx.profiles),
        "init_scripts" => {
            if let Some(ui) = ctx.scripts_ui {
                initialize_scripts_dir_action(ui, c);
            } else {
                match crate::script_store::ensure_script_types(c.hub.ca.dir()) {
                    Ok(dts) => {
                        let path = dts
                            .parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| dts.display().to_string());
                        set_clipboard(path.clone());
                        set_status(&c, StatusMsg::ScriptsInitialized { path });
                    }
                    Err(err) => set_status(&c, StatusMsg::ScriptActionFailed(err.to_string())),
                }
            }
        }
        _ => return false,
    }
    true
}

fn dispatch_general_command(id: &str, ctx: &PaletteCtx) {
    let c = ctx.controls.clone();
    match id {
        "toggle_capture" => toggle_capture(c),
        "new_request" => begin_new_request(ctx.compose, ctx.selected),
        "replay_selected" => replay_flow(&c, ctx.selected.get(), ReplayOverride::default()),
        "focus_filter" => ctx.filter_focus.focus(),
        "clear_all" => clear_captured(
            &c,
            ctx.selected,
            ctx.baseline,
            ctx.compose,
            ctx.seq_builder,
            ctx.shown,
        ),
        "clear_unpinned" => clear_unpinned_captured(
            &c,
            ctx.selected,
            ctx.baseline,
            ctx.compose,
            ctx.seq_builder,
            ctx.shown,
        ),
        "restore_to_live" => restore_active_imported_tab(
            &c,
            ctx.selected,
            ctx.baseline,
            ctx.compose,
            ctx.seq_builder,
        ),
        "save_session" => save_session_file(c),
        "export_har" => export_har_file(c, &ctx.filter.get()),
        "export_pcap" => export_pcap_file(c, Some(ctx.profiles), &ctx.filter.get()),
        "export_diagnostics" => export_diagnostics_file(c),
        "export_html" => export_html_file(c, &ctx.filter.get(), ui_lang(ctx.langs) == Lang::Zh),
        "export_openapi_json" | "export_openapi_yaml" => export_openapi_file(
            c,
            Some(ctx.profiles),
            &ctx.filter.get(),
            id.ends_with("yaml"),
        ),
        "sequence_diagram" => begin_sequence_diagram(
            &c,
            ctx.rows,
            ctx.seq_builder,
            ctx.compose,
            ctx.selected,
            ctx.shown.phase,
        ),
        "show_summary" => {
            ctx.selected.set(None);
            reset_compose(ctx.compose);
            clear_shown(ctx.shown);
        }
        "zoom_in" => step_ui_zoom(&c, config::UI_ZOOM_STEP as i16),
        "zoom_out" => step_ui_zoom(&c, -(config::UI_ZOOM_STEP as i16)),
        "zoom_reset" => reset_ui_zoom(&c),
        "open_settings" => open_settings_tab(ctx.profiles, SettingsTab::General),
        "open_scripts" => open_scripts_window(ctx.profiles, ctx.scripts_ui, &c),
        "color_clear" => set_flow_color(&c, ctx.selected.get(), None),
        other => {
            if let Some(color_name) = other.strip_prefix("color_")
                && let Some(color) = session::FlowColor::parse(color_name)
            {
                set_flow_color(&c, ctx.selected.get(), Some(color));
            } else if let Some(sid) = other.strip_prefix("run_script:") {
                launch_run_script(
                    c,
                    Some(ctx.profiles),
                    sid.to_string(),
                    ctx.filter.get_untracked(),
                    ctx.selected.get_untracked(),
                );
            } else if let Some(preset) = NetworkPreset::from_command_id(other) {
                apply_network_preset(ctx.profiles, &c, preset);
            }
        }
    }
}

fn execute_palette_command(id: &str, ctx: &PaletteCtx) {
    let snippets = [
        ("copy_for_ai", Snippet::AiContext),
        ("copy_httpie", Snippet::Httpie),
        ("copy_powershell", Snippet::PowerShell),
        ("copy_axios", Snippet::Axios),
        ("copy_kotlin_okhttp", Snippet::KotlinOkHttp),
        ("copy_swift_urlsession", Snippet::SwiftUrlSession),
    ];
    let collections = [
        ("export_postman", collections::CollectionFormat::Postman),
        ("export_bruno", collections::CollectionFormat::Bruno),
        ("export_http", collections::CollectionFormat::Http),
    ];
    let themes = [
        ("theme_system", config::ThemeMode::System),
        ("theme_light", config::ThemeMode::Light),
        ("theme_dark", config::ThemeMode::Dark),
    ];
    let modals = [
        ("open_shortcuts", ctx.shortcuts_open),
        ("add_marker", ctx.profiles.marker_modal_open),
        ("open_watch", ctx.profiles.watch_open),
        ("open_about", ctx.profiles.about_open),
    ];
    let c = ctx.controls.clone();
    if let Some(&(_, s)) = snippets.iter().find(|(k, _)| *k == id) {
        copy_snippet(&c, ctx.selected.get(), s);
    } else if let Some(&(_, fmt)) = collections.iter().find(|(k, _)| *k == id) {
        export_collection_file(c, &ctx.filter.get(), fmt);
    } else if let Some(&(_, m)) = themes.iter().find(|(k, _)| *k == id) {
        set_theme_mode(&c, m);
    } else if let Some(&(_, sig)) = modals.iter().find(|(k, _)| *k == id) {
        sig.set(true);
    } else if !dispatch_palette_toggles(id, ctx) {
        #[cfg(not(target_arch = "wasm32"))]
        if dispatch_desktop_command(id, ctx) {
            return;
        }
        dispatch_general_command(id, ctx);
    }
}

fn render_palette_entry(entry: &CommandEntry) -> AnyElement {
    let fg = if entry.disabled {
        fg_muted()
    } else {
        fg_primary()
    };
    let check = if entry.checked {
        glyph_px(12.0, || Glyph::Check, || color(accent_blue_text())).into_element()
    } else {
        view().into_element()
    };
    let row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(check),
        )
        .child(
            text(entry.label.clone())
                .flex_1()
                .number_of_lines(1)
                .text_size(px(TEXT_SM))
                .text_color(fg),
        );
    if let Some(shortcut) = entry.shortcut_label.clone() {
        row.child(
            ui_badge(shortcut, BadgeTone::Neutral)
                .border_1()
                .border_color(border_control()),
        )
        .into_element()
    } else {
        row.into_element()
    }
}

fn build_palette_widget(ctx: PaletteCtx) -> impl IntoElement {
    let (items_ctx, open, exec_open) = (ctx.clone(), ctx.open, ctx.open);
    nsh_base::command()
        .auto_focus(true)
        .items(move || items_ctx.snapshot_items())
        .placeholder(move || {
            Some(SharedString::from(tr(
                "输入命令或关键词…（↑↓ 选择，Enter 执行，Esc 关闭）",
                "Type a command or keyword… (↑↓ navigate, Enter run, Esc close)",
            )()))
        })
        .search_bar_class("flex flex-row items-center gap-2 px-3 py-2.5 border-b border-border")
        .search_class("flex-1 text-sm bg-transparent")
        .list_style(|s| s.max_h(px(360.0)))
        .item_class("w-full px-3 py-2 rounded-md focus:bg-accent hover:bg-accent")
        .group_class("px-3 pt-2 pb-1 text-xs font-semibold text-muted-foreground")
        .separator_class("my-1 h-px bg-border")
        .render_group(|g: &CommandGroup| {
            text(g.heading.clone())
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_muted())
                .into_element()
        })
        .render_item(render_palette_entry)
        .empty(
            view()
                .w_full()
                .py_6()
                .items_center()
                .justify_center()
                .child(
                    text(tr("没有匹配的命令", "No matching commands"))
                        .text_size(px(TEXT_SM))
                        .text_color(fg_muted()),
                ),
        )
        .on_cancel(move || open.set(false))
        .on_select(move |id: &SharedString| {
            exec_open.set(false);
            execute_palette_command(id.as_str(), &ctx);
        })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn command_palette_modal(
    open: Signal<bool>,
    shortcuts_open: Signal<bool>,
    filter_focus: ElementRef,
    controls: Arc<Controls>,
    running: Signal<bool>,
    proxy_on: Signal<bool>,
    rows: Signal<Vec<Arc<RowLine>>>,
    filter: Signal<String>,
    pretty: Signal<bool>,
    profiles: ProfileSignals,
    compose: Compose,
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    shown: Shown,
) -> impl IntoElement {
    let has_rows = computed(move || !rows.with(Vec::is_empty));
    let has_selection = computed(move || selected.with(Option::is_some));
    ui_modal_shell(
        move || open.get(),
        nsh_core::keymap::When::Always,
        tr_opt("命令面板", "Command Palette"),
        move || open.set(false),
        Some(72.0),
        move || {
            let ctx = PaletteCtx {
                open,
                shortcuts_open,
                filter_focus,
                controls: controls.clone(),
                running,
                proxy_on,
                rows,
                has_rows,
                filter,
                pretty,
                profiles,
                compose,
                seq_builder,
                selected,
                has_selection,
                shown,
                action_scripts: load_action_scripts(&controls),
                baseline,
                layout_ui: use_context::<LayoutUiState>(),
                scripts_ui: use_context::<ScriptsUiState>(),
                langs: ui_langs(),
            };
            ui_modal_card()
                .w(move || px((window().width.0 - 32.0).clamp(300.0, 560.0)))
                .max_h(move || px((window().height.0 - 110.0).max(200.0)))
                .child(build_palette_widget(ctx))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn command_palette_items_have_unique_ids_and_reflect_state() {
        let items = build_command_items(CommandPaletteState {
            lang: Lang::Zh,
            running: true,
            proxy_on: true,
            has_rows: true,
            has_selection: true,
            selected_color: None,
            active_tab_read_only: false,
            layout_mode: config::LayoutMode::Split,
            sidebar_collapsed: false,
            pretty: true,
            default_json_tree: false,
            show_non_http: false,
            adb_count: 2,
            network_preset: Some(NetworkPreset::Slow3g),
            theme_mode: config::ThemeMode::Dark,
            action_scripts: vec![crate::script_spec::ScriptSummary {
                id: "audit-vicanso".into(),
                exports: crate::script_spec::ScriptExports {
                    on_action: true,
                    ..Default::default()
                },
                ..Default::default()
            }],
            shortcut_overrides: Default::default(),
        });
        let ids: HashSet<&str> = items.iter().map(|it| it.id.as_str()).collect();
        assert!(
            items
                .iter()
                .find(|it| it.id == "theme_dark")
                .unwrap()
                .checked
        );
        assert!(
            !items
                .iter()
                .find(|it| it.id == "theme_light")
                .unwrap()
                .checked
        );
        assert_eq!(ids.len(), items.len(), "command ids must be unique");
        assert!(ids.contains("network_none"));
        assert!(ids.contains("network_3g"));
        assert!(ids.contains("network_slow_3g"));
        assert!(ids.contains("network_high_latency"));
        assert!(ids.contains("network_offline"));
        assert!(
            items
                .iter()
                .find(|it| it.id == "network_slow_3g")
                .unwrap()
                .checked
        );
        assert!(ids.contains("toggle_capture"));
        assert!(ids.contains("export_openapi_yaml"));
        assert!(ids.contains("export_postman"));
        assert!(ids.contains("export_bruno"));
        assert!(ids.contains("export_http"));
        assert!(ids.contains("open_scripts"));
        assert!(ids.contains("run_script:audit-vicanso"));
        assert!(!ids.iter().any(|id| id.contains("hook")));
        assert!(ids.contains("toggle_layout"));
        assert!(ids.contains("open_shortcuts"));
        assert!(ids.contains("focus_filter"));
        assert!(ids.contains("replay_selected"));
        for copy_id in [
            "copy_for_ai",
            "copy_httpie",
            "copy_powershell",
            "copy_axios",
            "copy_kotlin_okhttp",
            "copy_swift_urlsession",
        ] {
            assert!(ids.contains(copy_id), "missing {copy_id}");
            let item = items.iter().find(|it| it.id == copy_id).unwrap();
            assert!(!item.disabled, "{copy_id} should be enabled when selected");
        }
        for (id, expected_shortcut) in [
            ("add_marker", "mod+shift+m"),
            ("clear_all", "mod+k"),
            ("focus_filter", "mod+f"),
            ("replay_selected", "mod+r"),
            ("show_summary", "escape"),
            ("open_settings", "mod+,"),
            ("open_shortcuts", "mod+/"),
        ] {
            let item = items.iter().find(|it| it.id == id).unwrap();
            assert_eq!(item.shortcut.as_deref(), Some(expected_shortcut));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let adb = items.iter().find(|it| it.id == "toggle_adb").unwrap();
            assert!(adb.label.contains("ADB · 2"), "{}", adb.label);
            assert!(adb.checked);
        }
    }

    #[test]
    fn command_palette_applies_shortcut_overrides() {
        let custom_items = build_command_items(CommandPaletteState {
            lang: Lang::En,
            running: false,
            proxy_on: false,
            has_rows: true,
            has_selection: true,
            selected_color: None,
            active_tab_read_only: false,
            layout_mode: config::LayoutMode::Split,
            sidebar_collapsed: false,
            pretty: true,
            default_json_tree: false,
            show_non_http: false,
            adb_count: 0,
            network_preset: None,
            theme_mode: config::ThemeMode::System,
            action_scripts: Vec::new(),
            shortcut_overrides: BTreeMap::from([
                ("focus_filter".to_string(), "mod+shift+f".to_string()),
                ("clear_session".to_string(), String::new()),
            ]),
        });
        assert_eq!(
            custom_items
                .iter()
                .find(|it| it.id == "focus_filter")
                .and_then(|it| it.shortcut.as_deref()),
            Some("mod+shift+f")
        );
        assert_eq!(
            custom_items
                .iter()
                .find(|it| it.id == "clear_all")
                .and_then(|it| it.shortcut.as_deref()),
            None
        );
    }
}
