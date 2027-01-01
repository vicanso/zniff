//! Tab content builders for Certificate, Network & Upstream, Security, and Relay settings.

#[allow(unused_imports)]
use super::*;

pub(crate) fn settings_card(
    title_zh: &'static str,
    title_en: &'static str,
    body: impl IntoElement,
) -> impl IntoElement {
    view()
        .w_full()
        .gap_1p5()
        .flex_col()
        .child(ui_group_label(tr(title_zh, title_en)))
        .child(ui_card().p_3().gap_2().child(body))
}

pub(crate) fn settings_toggle_row(
    zh: &'static str,
    en: &'static str,
    marked: impl Fn() -> bool + 'static + Clone,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    ui_switch_row(tr(zh, en), marked, move |_| on_toggle())
}

pub(crate) fn bool_pref_row(
    zh: &'static str,
    en: &'static str,
    sig: Signal<bool>,
    pref: PrefName,
    controls: Arc<Controls>,
    save_cfg: impl Fn(&mut config::Config, bool) + 'static,
) -> impl IntoElement {
    bool_pref_row_with(zh, en, sig, pref, controls, |_, _| {}, save_cfg)
}

fn bool_pref_row_with(
    zh: &'static str,
    en: &'static str,
    sig: Signal<bool>,
    pref: PrefName,
    controls: Arc<Controls>,
    on_change: impl Fn(&Controls, bool) + 'static,
    save_cfg: impl Fn(&mut config::Config, bool) + 'static,
) -> impl IntoElement {
    settings_toggle_row(
        zh,
        en,
        move || sig.get(),
        move || {
            let next = !sig.get();
            sig.set(next);
            on_change(&controls, next);
            save_config_or_notify(&controls, pref, |cfg| save_cfg(cfg, next));
        },
    )
}

pub(crate) fn listener_addr_needs_restart(
    active_listen: &str,
    port_text: &str,
    listen_all: bool,
    check_bind_scope: bool,
) -> bool {
    let Some(desired_port) = (!active_listen.is_empty())
        .then(|| present::parse_port(port_text))
        .flatten()
    else {
        return false;
    };
    let active_port = active_listen
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok());
    if active_port != Some(desired_port) {
        return true;
    }
    check_bind_scope
        && (active_listen.starts_with("0.0.0.0:") || active_listen.starts_with("[::]:"))
            != listen_all
}

pub(crate) fn restart_notice_banner(
    msg: (&'static str, &'static str),
    btn: (&'static str, &'static str),
    a11y: (&'static str, &'static str),
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_banner(
        BadgeTone::Accent,
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                text(tr(msg.0, msg.1))
                    .flex_1()
                    .text_size(px(TEXT_XS))
                    .text_color(status_warn_fg()),
            )
            .child(
                ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                    .disabled(disabled)
                    .accessibility_label(tr_opt(a11y.0, a11y.1))
                    .on_press(on_press)
                    .child(
                        compact_control_text(
                            move || SharedString::from(t(ui_lang(langs), btn.0, btn.1)),
                            TEXT_XS,
                        )
                        .text_color(fg_primary()),
                    ),
            ),
    )
    .px_2()
    .py_1p5()
}

pub(crate) fn validation_err_line(zh: &'static str, en: &'static str) -> Text {
    text(tr(zh, en))
        .px_1()
        .text_size(px(TEXT_XS))
        .text_color(status_err_fg())
}

pub(crate) fn settings_certificate_tab(props: SettingsWindowProps) -> impl IntoElement {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let controls = props.controls;
        let ca_ui = props.ca_ui;
        let (install, remove, switch_controls) =
            (props.install_ca, props.remove_ca, controls.clone());
        view()
            .w_full()
            .gap_3()
            .flex_col()
            .child(settings_card(
                "HTTPS 根证书",
                "HTTPS Root Certificate",
                view()
                    .w_full()
                    .gap_1()
                    .flex_col()
                    .child(cert_menu_row(
                        ca_ui,
                        Rc::new(move || (install)()),
                        Rc::new(move || (remove)()),
                        move || use_builtin_ca(switch_controls.clone()),
                    ))
                    .child(external_ca_menu_row(None, ca_ui, controls.clone()))
                    .child(platform_ca_extra_menu_item(&controls)),
            ))
            .child(
                text(tr(
                    "手机或模拟器证书安装请通过底栏「接入」中心扫码或访问代理端口的 /zniff 页面。",
                    "For mobile devices or emulators, use the footer Connect hub or visit /zniff on the proxy port.",
                ))
                .text_size(px(TEXT_SM))
                .line_height(Points(17.0))
                .text_color(fg_muted()),
            )
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = props;
        settings_card(
            "HTTPS 根证书",
            "HTTPS Root Certificate",
            text(tr(
                "Web 操作台模式下，证书由运行 `zniff --web` 的服务器管理。客户端可访问代理端口的 /zniff 页面下载安装根证书。",
                "In Web console mode, certificates are managed on the `zniff --web` host. Clients can install the root CA via /zniff on the proxy port.",
            ))
            .text_size(px(TEXT_SM))
            .line_height(Points(18.0))
            .text_color(fg_secondary()),
        )
    }
}

fn capture_listener_card(props: &SettingsWindowProps) -> impl IntoElement {
    let controls = props.controls.clone();
    let restart_controls = controls.clone();
    let (port_text, listen_all, running, listen) = (
        props.port_text,
        props.listen_all,
        props.running,
        props.listen,
    );
    let listener_row = desktop_child!(
        view()
            .w_full()
            .px_1()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(port_field(port_text, controls)),
        lan_toggle(listen_all, props.controls.clone())
    );
    let port_invalid = move || !present::is_valid_port_input(&port_text.get());
    let needs_restart = move || {
        running.get()
            && !port_invalid()
            && listen.with(|active| {
                listener_addr_needs_restart(
                    active,
                    &port_text.get(),
                    listen_all.get(),
                    !cfg!(target_arch = "wasm32"),
                )
            })
    };

    settings_card(
        "监听地址",
        "Capture Listener",
        view()
            .w_full()
            .gap_1p5()
            .flex_col()
            .child(listener_row)
            .child(
                text(tr(
                    "同一端口同时支持 HTTP(S) 与 SOCKS5（socks5h://）接入。",
                    "The same listener port accepts both HTTP(S) and SOCKS5 (socks5h://) clients.",
                ))
                .text_size(px(TEXT_XS))
                .line_height(Points(17.0))
                .text_color(fg_muted()),
            )
            .child(when(port_invalid, || {
                validation_err_line(
                    "端口无效：请输入 1–65535 之间的数字（当前沿用旧端口）",
                    "Invalid port: enter 1–65535 (previous port remains active)",
                )
            }))
            .child(when(needs_restart, move || {
                let c = restart_controls.clone();
                restart_notice_banner(
                    (
                        "监听端口或范围已修改，重启抓包后生效",
                        "Listener settings changed — restart capture to apply",
                    ),
                    ("重启抓包", "Restart Capture"),
                    ("重启抓包", "Restart Capture"),
                    || false,
                    move || restart_capture(c.clone()),
                )
            })),
    )
}

fn upstream_proxy_card(upstream_text: Signal<String>, controls: Arc<Controls>) -> impl IntoElement {
    let invalid = move || !present::is_valid_upstream_proxy(&upstream_text.get());
    settings_card(
        "上游代理",
        "Upstream Proxy",
        view()
            .w_full()
            .gap_1p5()
            .flex_col()
            .child(
                ui_validated_input(
                    upstream_text,
                    tr("上游代理地址", "Upstream proxy URL"),
                    tr(
                        "http://127.0.0.1:7890 或 socks5h://127.0.0.1:1080",
                        "http://127.0.0.1:7890 or socks5h://127.0.0.1:1080",
                    ),
                    invalid,
                    || false,
                    move |text| {
                        upstream_text.set(text.to_string());
                        if present::is_valid_upstream_proxy(text) {
                            controls.hub.set_upstream(text);
                            save_config_or_notify(&controls, PrefName::Upstream, |cfg| {
                                cfg.upstream_proxy = text.to_string();
                            });
                        }
                    },
                )
                .h(px(30.0))
                .focus(move |s| {
                    s.border_color(move || if invalid() { status_err_fg() } else { accent_blue() })
                }),
            )
            .child(when(invalid, || {
                validation_err_line(
                    "上游代理格式无效，请使用 http://、https://、ntlm://、socks5:// 或 socks5h://host:port（当前沿用旧配置）",
                    "Invalid upstream proxy URL: use http://, https://, ntlm://, socks5://, or socks5h://host:port (previous setting remains active)",
                )
            })),
    )
}

fn network_bypass_card(props: &SettingsWindowProps) -> impl IntoElement {
    let profiles = props.profiles;
    let controls = props.controls.clone();
    let (bypass_controls, tunnel_controls, non_http_controls) =
        (controls.clone(), controls.clone(), controls);
    let (bypass_text, show_tunnels, show_non_http, selected) = (
        profiles.bypass,
        profiles.show_tunnels,
        profiles.show_non_http,
        props.selected,
    );

    settings_card(
        "TLS 直通名单",
        "TLS Bypass",
        view()
            .w_full()
            .gap_2()
            .flex_col()
            .child(side_input(
                bypass_text,
                tr(
                    "每行一个域名，如 *.apple.com 或 only:api.example.com",
                    "One host per line, e.g. *.apple.com or only:api.example.com",
                ),
                72.0,
                true,
                move |text| {
                    bypass_text.set(text.to_string());
                    bypass_controls.hub.set_bypass(text);
                    save_config_or_notify(&bypass_controls, PrefName::Bypass, |cfg| {
                        cfg.bypass_hosts = text.to_string();
                    });
                },
            ))
            .child(bool_pref_row_with(
                "显示隧道失败",
                "Show tunnel failures",
                show_tunnels,
                PrefName::Tunnel,
                tunnel_controls,
                |c, next| c.hub.set_show_tunnel_failures(next),
                |cfg, next| cfg.show_tunnel_failures = next,
            ))
            .child(settings_toggle_row(
                "显示非 HTTP 连接（TCP/TLS）",
                "Show non-HTTP connections (TCP/TLS)",
                move || show_non_http.get(),
                move || {
                    let next = !show_non_http.get();
                    set_show_non_http(show_non_http, selected, &non_http_controls, next);
                },
            )),
    )
}

pub(crate) fn settings_network_tab(props: SettingsWindowProps) -> impl IntoElement {
    let controls = props.controls.clone();
    view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(capture_listener_card(&props))
        .child(reverse_proxy_card(props.controls.clone()))
        .child(upstream_proxy_card(
            props.profiles.upstream,
            controls.clone(),
        ))
        .child(forwarding_timeouts_card(props.profiles.timeouts, controls))
        .child(network_bypass_card(&props))
}

fn security_redaction_card(
    props: &SettingsWindowProps,
    close_on_preview: bool,
) -> impl IntoElement {
    let profiles = props.profiles;
    let controls = props.controls.clone();
    let (redact_controls, strict_controls, preview_controls) =
        (controls.clone(), controls.clone(), controls);
    let seq_builder = props.seq_builder;
    let (rows, compose, selected, shown_phase) =
        (props.rows, props.compose, props.selected, props.shown_phase);

    settings_card(
        "导出与分享脱敏",
        "Export & Share Redaction",
        view()
            .w_full()
            .gap_1p5()
            .flex_col()
            .child(bool_pref_row_with(
                "导出/分享时自动脱敏敏感头与字段",
                "Redact sensitive headers & fields on export/share",
                seq_builder.redact_export,
                PrefName::Redact,
                redact_controls,
                |c, next| *c.redact_export.lock().unwrap_or_else(|e| e.into_inner()) = next,
                |cfg, next| cfg.redact_export = next,
            ))
            .child(bool_pref_row_with(
                "严格遮罩（隐藏无法结构化脱敏的二进制/非结构化正文）",
                "Strict mask (omit unstructured or binary bodies)",
                seq_builder.redact_strict,
                PrefName::Redact,
                strict_controls,
                |c, next| *c.redact_strict.lock().unwrap_or_else(|e| e.into_inner()) = next,
                |cfg, next| cfg.redact_strict = next,
            ))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .justify_end()
                    .pt_0p5()
                    .child(ui_pill_button(
                        tr(
                            "脱敏预览与自定义字段…",
                            "Redaction preview & custom fields…",
                        ),
                        move || seq_builder.redact_open.get(),
                        move || {
                            if close_on_preview {
                                profiles.settings_open.set(false);
                            }
                            begin_redact_preview(
                                &preview_controls,
                                rows,
                                seq_builder,
                                compose,
                                selected,
                                shown_phase,
                            );
                            #[cfg(not(target_arch = "wasm32"))]
                            if !close_on_preview {
                                nsh_core::element::desktop::main_window().focus();
                            }
                        },
                    )),
            ),
    )
}

pub(crate) fn settings_security_tab(
    props: SettingsWindowProps,
    close_on_preview: bool,
) -> impl IntoElement {
    let profiles = props.profiles;
    let controls = props.controls.clone();
    let (allow_controls, denied_controls) = (controls.clone(), controls.clone());

    view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(settings_card(
            "代理访问控制",
            "Proxy Access Control",
            view()
                .w_full()
                .gap_2p5()
                .flex_col()
                .child(proxy_auth_section(profiles.proxy_auth, controls))
                .child(ui_divider().bg(border_subtle()))
                .child(allow_hosts_section(
                    profiles.allow_hosts,
                    profiles.allow_hosts_strict,
                    profiles.allow_hosts_locked,
                    Rc::new(move |raw: &str| {
                        apply_allow_hosts_change(&allow_controls, profiles.allow_hosts, raw);
                    }),
                ))
                .child(allow_denied_summary_section(
                    profiles.allow_denied,
                    profiles.allow_hosts,
                    profiles.allow_hosts_locked,
                    denied_controls,
                )),
        ))
        .child(security_redaction_card(&props, close_on_preview))
        .child(security_tls_keylog_card(&props))
}

pub(crate) fn apply_ssl_keylog_change(
    controls: &Controls,
    ssl_keylog_path: Signal<String>,
    raw: &str,
) {
    let trimmed = raw.trim();
    if let Err(err) = controls.hub.set_ssl_keylog_path(trimmed) {
        ssl_keylog_path.set(controls.hub.ssl_keylog_path());
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::SslKeylog,
                err,
            },
        );
        return;
    }
    let stored = controls.hub.ssl_keylog_path();
    ssl_keylog_path.set(stored.clone());
    if let Err(err) = save_config(|config| config.ssl_keylog_path = stored) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::SslKeylog,
                err: err.to_string(),
            },
        );
    }
}

fn keylog_status_badge(path: Signal<String>, locked: Signal<bool>) -> impl IntoElement {
    let langs = ui_langs();
    ui_row()
        .w_full()
        .justify_between()
        .items_center()
        .child(ui_xs(tr("写入格式: NSS Key Log", "Format: NSS Key Log")).text_color(fg_muted()))
        .child(
            ui_xs(move || -> SharedString {
                let lang = ui_lang(langs);
                let active = !path.get().trim().is_empty();
                match (locked.get(), active) {
                    (true, true) => t(lang, "已锁定 · 已启用", "Locked · Active").into(),
                    (true, false) => t(lang, "已锁定 · 未启用", "Locked · Disabled").into(),
                    (false, true) => t(lang, "已启用", "Active").into(),
                    (false, false) => t(lang, "未启用", "Disabled").into(),
                }
            })
            .text_color(move || {
                if locked.get() {
                    status_warn_fg()
                } else if !path.get().trim().is_empty() {
                    status_ok_fg()
                } else {
                    fg_muted()
                }
            }),
        )
}

pub(crate) fn security_tls_keylog_card(props: &SettingsWindowProps) -> impl IntoElement {
    let profiles = props.profiles;
    let path_sig = profiles.ssl_keylog_path;
    let locked_sig = profiles.ssl_keylog_locked;
    let draft = signal(path_sig.get_untracked());
    sync_draft_from_source(path_sig, draft);
    let is_dirty = move || draft.get().trim() != path_sig.get().trim();
    let apply_ctrl = props.controls.clone();
    let clear_ctrl = props.controls.clone();

    settings_card(
        "TLS 密钥日志 (SSLKEYLOGFILE)",
        "TLS Key Log (SSLKEYLOGFILE)",
        view()
            .w_full()
            .gap_1p5()
            .flex_col()
            .child(
                ui_xs(tr(
                    "配置后将把 MITM 与上游 TLS 会话密钥实时追加到该文件，配合导出的 PCAP 可在 Wireshark 中解密。",
                    "Appends MITM & upstream TLS secrets to this file for Wireshark decryption alongside exported PCAPs.",
                ))
                .text_color(fg_muted()),
            )
            .child(keylog_status_badge(path_sig, locked_sig))
            .child(
                when(move || locked_sig.get(), move || {
                    let langs = ui_langs();
                    ui_card()
                        .p_2()
                        .rounded(px(RADIUS_MD))
                        .border_color(border_control())
                        .bg(bg_code())
                        .child(
                            ui_mono_xs(move || -> SharedString {
                                let raw = path_sig.get();
                                if raw.trim().is_empty() {
                                    t(ui_lang(langs), "（未启用）", "(disabled)").into()
                                } else {
                                    raw.into()
                                }
                            })
                            .text_color(fg_secondary()),
                        )
                })
                .otherwise(move || {
                    let (apply_ctrl, clear_ctrl) = (apply_ctrl.clone(), clear_ctrl.clone());
                    view()
                        .w_full()
                        .gap_1p5()
                        .child(ui_text_input(
                            move || draft.get(),
                            tr("TLS 密钥日志路径", "TLS key log path"),
                            "/tmp/zniff-sslkeylog.log",
                            move |val| draft.set(val.to_string()),
                        ))
                        .child(draft_action_bar(
                            is_dirty,
                            || true,
                            move || !path_sig.get().trim().is_empty(),
                            ("还原", "Reset"),
                            move || draft.set(path_sig.get_untracked()),
                            move || apply_ssl_keylog_change(&apply_ctrl, path_sig, &draft.get_untracked()),
                            move || {
                                draft.set(String::new());
                                apply_ssl_keylog_change(&clear_ctrl, path_sig, "");
                            },
                        ))
                }),
            ),
    )
}

pub(crate) fn settings_relay_tab(props: SettingsWindowProps) -> impl IntoElement {
    view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(relay_settings_card(props.profiles, props.controls))
}
