//! Settings → Network & Upstream card for configuring and controlling
//! zniff's plain-HTTP reverse proxy MITM listener (`--reverse` / `/api/reverse`).

#[allow(unused_imports)]
use super::*;

#[cfg(not(target_arch = "wasm32"))]
use crate::reverse_proxy::ReverseProxyConfig;
use crate::reverse_proxy::{
    REVERSE_DEFAULT_PORT, ReverseRuntimeStatus, format_reverse_errors, parse_reverse_routes,
};

#[cfg(target_arch = "wasm32")]
#[path = "reverse_settings_web.rs"]
mod web_api;

#[derive(Clone, Copy)]
pub(crate) struct ReverseUiState {
    pub(crate) loaded: Signal<bool>,
    pub(crate) busy: Signal<bool>,
    pub(crate) running: Signal<bool>,
    pub(crate) listen: Signal<String>,
    pub(crate) saved_port: Signal<u16>,
    pub(crate) saved_listen_all: Signal<bool>,
    pub(crate) saved_routes: Signal<String>,
    pub(crate) draft_port: Signal<String>,
    pub(crate) draft_listen_all: Signal<bool>,
    pub(crate) draft_routes: Signal<String>,
    pub(crate) action_error: Signal<String>,
    pub(crate) saved_notice: Signal<bool>,
}

/// Initializes reactive UI state for the Reverse Proxy Settings card (zero disk/socket work at mount).
pub(crate) fn init_reverse_ui_state() -> ReverseUiState {
    ReverseUiState {
        loaded: signal(false),
        busy: signal(false),
        running: signal(false),
        listen: signal(String::new()),
        saved_port: signal(REVERSE_DEFAULT_PORT),
        saved_listen_all: signal(false),
        saved_routes: signal(String::new()),
        draft_port: signal(REVERSE_DEFAULT_PORT.to_string()),
        draft_listen_all: signal(false),
        draft_routes: signal(String::new()),
        action_error: signal(String::new()),
        saved_notice: signal(false),
    }
}

/// Single state-transition helper syncing runtime status and, optionally, draft editor fields.
pub(crate) fn apply_reverse_status(
    state: ReverseUiState,
    status: ReverseRuntimeStatus,
    sync_draft: bool,
) {
    state.loaded.set(true);
    state.running.set(status.running);
    state.listen.set(status.listen);
    state.saved_port.set(status.port);
    state.saved_listen_all.set(status.listen_all);
    state.saved_routes.set(status.routes.clone());
    state.action_error.set(status.error);
    if sync_draft {
        state.draft_port.set(status.port.to_string());
        state.draft_listen_all.set(status.listen_all);
        state.draft_routes.set(status.routes);
    }
}

pub(crate) fn reverse_is_dirty(state: ReverseUiState) -> bool {
    let draft_port_val = present::parse_port(&state.draft_port.get());
    draft_port_val != Some(state.saved_port.get())
        || state.draft_listen_all.get() != state.saved_listen_all.get()
        || state.draft_routes.get() != state.saved_routes.get()
}

pub(crate) fn reverse_needs_restart(state: ReverseUiState) -> bool {
    if !state.running.get() {
        return false;
    }
    let active = state.listen.get();
    if active.is_empty() {
        return false;
    }
    let Some(desired_port) = present::parse_port(&state.draft_port.get()) else {
        return false;
    };
    let active_port = active
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok());
    if active_port != Some(desired_port) {
        return true;
    }
    let active_all = active.starts_with("0.0.0.0:") || active.starts_with("[::]:");
    active_all != state.draft_listen_all.get()
}

#[cfg(not(target_arch = "wasm32"))]
fn desktop_reverse_status(controls: &Controls) -> ReverseRuntimeStatus {
    let saved = saved_config().reverse_proxy.sanitized();
    let cap = controls
        .reverse_capture
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let listen = cap.as_ref().map(|c| c.addr.to_string()).unwrap_or_default();
    let error = controls
        .reverse_error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let routes_text = controls.hub.reverse_routes_text();
    let routes = if routes_text.is_empty() && !saved.routes.is_empty() {
        controls.hub.set_reverse_routes(&saved.routes);
        saved.routes
    } else {
        routes_text
    };
    let bind_ip = if let Some(c) = cap.as_ref() {
        c.addr.ip().to_string()
    } else if saved.listen_all {
        "0.0.0.0".to_string()
    } else {
        "127.0.0.1".to_string()
    };
    ReverseRuntimeStatus {
        running: cap.is_some(),
        listen,
        port: saved.port,
        listen_all: saved.listen_all,
        bind_ip,
        routes,
        route_count: controls.hub.reverse_route_count(),
        error,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_and_save_desktop(
    state: ReverseUiState,
    controls: &Controls,
    lang: Lang,
) -> Option<(u16, bool, String)> {
    let port_raw = state.draft_port.get_untracked();
    let Some(port) = present::parse_port(&port_raw) else {
        state.action_error.set(
            t(
                lang,
                "反向代理端口无效：请输入 1–65535",
                "Invalid reverse proxy port: enter 1–65535",
            )
            .to_string(),
        );
        return None;
    };
    let routes = state.draft_routes.get_untracked();
    let parsed = parse_reverse_routes(&routes);
    if !parsed.errors.is_empty() {
        state.action_error.set(format!(
            "{}: {}",
            t(lang, "路由语法错误", "Invalid route syntax"),
            format_reverse_errors(&parsed.errors)
        ));
        return None;
    }
    let listen_all = state.draft_listen_all.get_untracked();
    controls.hub.set_reverse_routes(&routes);
    let next_cfg = ReverseProxyConfig {
        port,
        listen_all,
        routes: routes.clone(),
    }
    .sanitized();
    save_config_or_notify(controls, PrefName::ReverseProxy, |cfg| {
        cfg.reverse_proxy = next_cfg;
    });
    *controls
        .reverse_error
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = String::new();
    Some((port, listen_all, routes))
}

#[cfg(not(target_arch = "wasm32"))]
fn desktop_start_reverse(state: ReverseUiState, controls: &Controls, lang: Lang) {
    let Some((port, listen_all, _)) = validate_and_save_desktop(state, controls, lang) else {
        return;
    };
    if controls.hub.reverse_route_count() == 0 {
        state.action_error.set(
            t(
                lang,
                "请至少配置一条有效路由后再启动",
                "Add at least one valid route before starting",
            )
            .to_string(),
        );
        return;
    }
    let active_capture_port = controls
        .capture
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|c| c.addr.port());
    if active_capture_port == Some(port) {
        let msg = match lang {
            Lang::Zh => format!("端口 {port} 已被抓包监听占用，请更换反向代理端口"),
            Lang::En => format!("Port {port} is already used by forward capture"),
        };
        *controls
            .reverse_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = msg;
        apply_reverse_status(state, desktop_reverse_status(controls), false);
        return;
    }
    let ip: [u8; 4] = if listen_all {
        [0, 0, 0, 0]
    } else {
        [127, 0, 0, 1]
    };
    let addr = std::net::SocketAddr::from((ip, port));
    match crate::proxy::ReverseCapture::spawn(Arc::clone(&controls.hub), addr) {
        Ok(cap) => {
            *controls
                .reverse_capture
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(cap);
            *controls
                .reverse_error
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = String::new();
            state.saved_notice.set(false);
            apply_reverse_status(state, desktop_reverse_status(controls), true);
        }
        Err(err) => {
            *controls
                .reverse_error
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = format!("{err:#}");
            apply_reverse_status(state, desktop_reverse_status(controls), false);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn desktop_stop_reverse(controls: &Controls) {
    if let Some(cap) = controls
        .reverse_capture
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        cap.stop();
    }
    *controls
        .reverse_error
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = String::new();
}

pub(crate) fn save_reverse_action(
    state: ReverseUiState,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if validate_and_save_desktop(state, &controls, ui_lang(langs)).is_some() {
            apply_reverse_status(state, desktop_reverse_status(&controls), true);
            state.saved_notice.set(true);
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (controls, langs);
        run_web_reverse_op(state, "save", true);
    }
}

pub(crate) fn toggle_reverse_action(
    state: ReverseUiState,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) {
    let running = state.running.get_untracked();
    #[cfg(not(target_arch = "wasm32"))]
    {
        if running {
            desktop_stop_reverse(&controls);
            apply_reverse_status(state, desktop_reverse_status(&controls), false);
        } else {
            desktop_start_reverse(state, &controls, ui_lang(langs));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (controls, langs);
        if running {
            run_web_reverse_op(state, "stop", false);
        } else {
            run_web_reverse_op(state, "start", true);
        }
    }
}

pub(crate) fn restart_reverse_action(
    state: ReverseUiState,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        desktop_stop_reverse(&controls);
        desktop_start_reverse(state, &controls, ui_lang(langs));
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (controls, langs);
        run_web_reverse_op(state, "restart", true);
    }
}

pub(crate) fn reset_reverse_draft(state: ReverseUiState) {
    state
        .draft_port
        .set(state.saved_port.get_untracked().to_string());
    state
        .draft_listen_all
        .set(state.saved_listen_all.get_untracked());
    state.draft_routes.set(state.saved_routes.get_untracked());
    state.action_error.set(String::new());
    state.saved_notice.set(false);
}

#[cfg(target_arch = "wasm32")]
fn run_web_reverse_op(state: ReverseUiState, op: &'static str, include_draft: bool) {
    use serde_json::json;

    state.busy.set(true);
    state.action_error.set(String::new());
    state.saved_notice.set(false);
    let body = if include_draft {
        let port = present::parse_port(&state.draft_port.get_untracked()).unwrap_or(0);
        json!({
            "op": op,
            "port": port,
            "listen_all": state.draft_listen_all.get_untracked(),
            "routes": state.draft_routes.get_untracked(),
        })
    } else {
        json!({ "op": op })
    };
    spawn_detached(async move {
        match web_api::post_reverse_op(body).await {
            Ok(status) => {
                apply_reverse_status(state, status, include_draft);
                if op == "save" {
                    state.saved_notice.set(true);
                }
            }
            Err(err) => state.action_error.set(err),
        }
        state.busy.set(false);
    });
}

fn hydrate_reverse_on_mount(state: ReverseUiState, controls: &Controls) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let first = !state.loaded.get_untracked();
        apply_reverse_status(state, desktop_reverse_status(controls), first);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = controls;
        if state.loaded.get_untracked() || state.busy.get_untracked() {
            return;
        }
        state.loaded.set(true);
        spawn_detached(async move {
            if let Ok(status) = web_api::fetch_reverse_status().await {
                apply_reverse_status(state, status, true);
            }
        });
    }
}

fn reverse_status_header(state: ReverseUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let toggle_controls = controls;
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    view()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(move || {
                            if state.running.get() {
                                status_ok_fg()
                            } else {
                                fg_muted()
                            }
                        }),
                )
                .child(
                    text(move || -> SharedString {
                        let lang = ui_lang(langs);
                        if state.running.get() {
                            let addr = state.listen.get();
                            match lang {
                                Lang::Zh => format!("运行中 http://{addr}"),
                                Lang::En => format!("Running http://{addr}"),
                            }
                            .into()
                        } else {
                            t(lang, "未启动", "Stopped").into()
                        }
                    })
                    .number_of_lines(1)
                    .tabular_nums()
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if state.running.get() {
                            fg_primary()
                        } else {
                            fg_secondary()
                        }
                    }),
                ),
        )
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(move || -> Option<SharedString> {
                    let lang = ui_lang(langs);
                    Some(
                        if state.running.get() {
                            t(lang, "停止反向代理", "Stop reverse proxy")
                        } else {
                            t(lang, "启动反向代理", "Start reverse proxy")
                        }
                        .into(),
                    )
                })
                .on_press(move || toggle_reverse_action(state, toggle_controls.clone(), langs))
                .child(
                    text(move || -> SharedString {
                        let lang = ui_lang(langs);
                        if state.running.get() {
                            t(lang, "停止", "Stop").into()
                        } else {
                            t(lang, "启动", "Start").into()
                        }
                    })
                    .number_of_lines(1)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg_primary()),
                ),
        )
}

fn reverse_port_and_lan_row(state: ReverseUiState) -> impl IntoElement {
    let port_invalid = move || !present::is_valid_port_input(&state.draft_port.get());
    view()
        .w_full()
        .gap_2()
        .flex_col()
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2p5()
                .child(
                    text(tr("端口", "Port"))
                        .text_size(px(TEXT_XS))
                        .text_color(move || {
                            if port_invalid() {
                                status_err_fg()
                            } else {
                                fg_muted()
                            }
                        }),
                )
                .child(
                    ui_input_a11y(input(), tr("反向代理端口", "Reverse proxy port"))
                        .value(state.draft_port)
                        .placeholder(REVERSE_DEFAULT_PORT.to_string())
                        .placeholder_color(move || color(fg_muted()))
                        .w(px(84.0))
                        .h(px(28.0))
                        .px_2()
                        .rounded(px(RADIUS_MD))
                        .bg(bg_code())
                        .border_1()
                        .border_color(move || {
                            if port_invalid() {
                                status_err_fg()
                            } else {
                                border_control()
                            }
                        })
                        .focus(|style| {
                            style.border_color(move || {
                                if port_invalid() {
                                    status_err_fg()
                                } else {
                                    accent_blue()
                                }
                            })
                        })
                        .text_size(px(TEXT_SM))
                        .text_color(fg_primary())
                        .on_change(move |next: &str| {
                            state.draft_port.set(next.to_string());
                            state.saved_notice.set(false);
                            state.action_error.set(String::new());
                        }),
                )
                .child(view().flex_1().min_w(px(180.0)).child(ui_switch_row(
                    tr("允许外部访问 (0.0.0.0)", "Allow external access (0.0.0.0)"),
                    move || state.draft_listen_all.get(),
                    move |next| {
                        state.draft_listen_all.set(next);
                        state.saved_notice.set(false);
                        state.action_error.set(String::new());
                    },
                ))),
        )
        .child(when(port_invalid, || {
            text(tr(
                "反向代理端口无效：请输入 1–65535 之间的数字",
                "Invalid reverse proxy port: enter 1–65535",
            ))
            .text_size(px(TEXT_XS))
            .text_color(status_err_fg())
        }))
}

fn reverse_restart_banner(state: ReverseUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .w_full()
        .px_2()
        .py_1p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(accent_blue_border())
        .bg(accent_blue_soft())
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text(tr(
                "反向代理端口或绑定范围已修改，重启后生效",
                "Reverse proxy listener settings changed — restart to apply",
            ))
            .flex_1()
            .text_size(px(TEXT_XS))
            .text_color(status_warn_fg()),
        )
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .disabled(move || state.busy.get())
                .accessibility_label(tr_opt("重启反向代理", "Restart Reverse Proxy"))
                .on_press(move || restart_reverse_action(state, controls.clone(), langs))
                .child(
                    text(move || -> SharedString {
                        t(ui_lang(langs), "重启生效", "Restart").into()
                    })
                    .number_of_lines(1)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg_primary()),
                ),
        )
}

fn reverse_routes_section(state: ReverseUiState, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let save_controls = controls;
    let route_parse = computed(move || parse_reverse_routes(&state.draft_routes.get()));
    let routes_invalid = move || !route_parse.with(|p| p.errors.is_empty());
    let port_invalid = move || !present::is_valid_port_input(&state.draft_port.get());

    view()
        .w_full()
        .gap_1p5()
        .flex_col()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(tr(
                        "路由映射（每行一条，支持默认地址或按 Host 分发）",
                        "Routes (one per line: default URL or host -> upstream [preserve-host])",
                    ))
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
                )
                .child(
                    text(move || -> SharedString {
                        let n = route_parse.with(|p| p.routes.len());
                        match ui_lang(langs) {
                            Lang::Zh => format!("{n} 条路由"),
                            Lang::En => {
                                if n == 1 {
                                    "1 route".to_string()
                                } else {
                                    format!("{n} routes")
                                }
                            }
                        }
                        .into()
                    })
                    .tabular_nums()
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
                ),
        )
        .child(
            ui_input_a11y(input(), tr("反向代理路由配置", "Reverse proxy routes"))
                .value(state.draft_routes)
                .placeholder(tr(
                    "vicanso.dev -> https://origin.vicanso.dev\n*.vicanso.dev -> https://10.0.0.5 preserve-host",
                    "vicanso.dev -> https://origin.vicanso.dev\n*.vicanso.dev -> https://10.0.0.5 preserve-host",
                ))
                .placeholder_color(move || color(fg_muted()))
                .w_full()
                .h(px(96.0))
                .px_2p5()
                .py_2()
                .rounded(px(RADIUS_MD))
                .bg(bg_code())
                .border_1()
                .border_color(move || {
                    if routes_invalid() {
                        status_err_fg()
                    } else {
                        border_control()
                    }
                })
                .focus(|style| {
                    style.border_color(move || {
                        if routes_invalid() {
                            status_err_fg()
                        } else {
                            accent_blue()
                        }
                    })
                })
                .text_size(px(TEXT_XS))
                .text_color(fg_primary())
                .multiline(true)
                .on_change(move |next: &str| {
                    state.draft_routes.set(next.to_string());
                    state.saved_notice.set(false);
                    state.action_error.set(String::new());
                }),
        )
        .child(when(routes_invalid, move || {
            text(move || -> SharedString {
                let err_summary = route_parse.with(|p| format_reverse_errors(&p.errors));
                match ui_lang(langs) {
                    Lang::Zh => format!("路由格式有误：{err_summary}"),
                    Lang::En => format!("Invalid route syntax: {err_summary}"),
                }
                .into()
            })
            .text_size(px(TEXT_XS))
            .text_color(status_err_fg())
        }))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(
                            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                                .disabled(move || {
                                    state.busy.get()
                                        || !reverse_is_dirty(state)
                                        || port_invalid()
                                        || routes_invalid()
                                })
                                .accessibility_label(tr_opt("保存反向代理配置", "Save reverse proxy"))
                                .on_press(move || {
                                    save_reverse_action(state, save_controls.clone(), langs)
                                })
                                .child(
                                    text(move || -> SharedString {
                                        t(ui_lang(langs), "保存配置", "Save").into()
                                    })
                                    .number_of_lines(1)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg_primary()),
                                ),
                        )
                        .child(when(
                            move || reverse_is_dirty(state) && !state.busy.get(),
                            move || {
                                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                                    .on_press(move || reset_reverse_draft(state))
                                    .child(
                                        text(tr("撤销更改", "Reset"))
                                            .number_of_lines(1)
                                            .text_size(px(TEXT_XS))
                                            .text_color(fg_secondary()),
                                    )
                            },
                        ))
                        .child(when(
                            move || state.saved_notice.get(),
                            || {
                                text(tr("✓ 已保存", "✓ Saved"))
                                    .text_size(px(TEXT_XS))
                                    .text_color(status_ok_fg())
                            },
                        )),
                ),
        )
}

/// Renders the Reverse Proxy card inside Settings → Network & Upstream (Desktop & Web Console).
pub(crate) fn reverse_proxy_card(controls: Arc<Controls>) -> impl IntoElement {
    let state = use_context::<ReverseUiState>().unwrap_or_else(init_reverse_ui_state);
    hydrate_reverse_on_mount(state, &controls);
    let langs = ui_langs();
    let restart_controls = controls.clone();
    let routes_controls = controls.clone();
    let has_err = move || !state.action_error.get().is_empty();

    settings_card(
        "反向代理",
        "Reverse Proxy",
        view()
            .w_full()
            .gap_2()
            .flex_col()
            .child(reverse_status_header(state, controls))
            .child(reverse_port_and_lan_row(state))
            .child(when(move || reverse_needs_restart(state), move || {
                reverse_restart_banner(state, restart_controls.clone())
            }))
            .child(reverse_routes_section(state, routes_controls))
            .child(when(has_err, move || {
                text(move || SharedString::from(state.action_error.get()))
                    .text_size(px(TEXT_XS))
                    .text_color(status_err_fg())
            }))
            .child(
                mono(move || -> SharedString {
                    let port = present::parse_port(&state.draft_port.get())
                        .unwrap_or(REVERSE_DEFAULT_PORT);
                    match ui_lang(langs) {
                        Lang::Zh => format!(
                            "前置 Nginx / 网关（TLS 终结后明文回源）：proxy_pass http://127.0.0.1:{port}; proxy_set_header Host $host;"
                        ),
                        Lang::En => format!(
                            "Upstream Nginx/gateway (after TLS termination): proxy_pass http://127.0.0.1:{port}; proxy_set_header Host $host;"
                        ),
                    }
                    .into()
                })
                .text_size(px(TEXT_XS))
                .line_height(Points(16.0))
                .text_color(fg_muted()),
            ),
    )
}
