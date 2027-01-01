#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct ConnectHubProps {
    pub(crate) controls: Arc<Controls>,
    pub(crate) running: Signal<bool>,
    pub(crate) listen: Signal<String>,
    pub(crate) listen_all: Signal<bool>,
    pub(crate) proxy_auth: Signal<String>,
    pub(crate) ca_ui: CaSignals,
    pub(crate) use_system_proxy: Signal<bool>,
    pub(crate) adb_count: Signal<usize>,
    pub(crate) tp_active: Signal<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) tp_status: Signal<crate::transparent_proxy::TransparentProxyStatus>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) tp_apps: Signal<Vec<crate::transparent_proxy::RunningApp>>,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) install_ca: Rc<dyn Fn()>,
    pub(crate) toggle_system_proxy: Rc<dyn Fn()>,
    pub(crate) qr_open: Signal<bool>,
    pub(crate) pending_qr: Signal<bool>,
}

/// Formats the compact footer Connect Hub trigger text.
pub(crate) fn connect_hub_trigger_label(lang: Lang, adb_count: usize, tp_active: bool) -> String {
    let mut parts: Vec<String> = vec![t(lang, "接入", "Connect").to_string()];
    if tp_active {
        parts.push(t(lang, "透明", "TP").to_string());
    }
    if adb_count > 0 {
        parts.push(format!("ADB {adb_count}"));
    }
    parts.join(" · ")
}

/// Opens the mobile QR popover, starting capture automatically when idle.
pub(crate) fn trigger_mobile_qr(
    controls: &Arc<Controls>,
    running: Signal<bool>,
    pending_qr: Signal<bool>,
    qr_open: Signal<bool>,
) {
    if running.get_untracked() {
        qr_open.set(true);
    } else {
        pending_qr.set(true);
        toggle_capture(controls.clone());
    }
}

/// Connect Hub popover synchronized with the footer QR popover's active mode (`0 = cert`, `1 = sync pair`).
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
pub(crate) fn connect_hub_popover_with_mode(
    props: ConnectHubProps,
    qr_mode: Signal<u8>,
) -> impl IntoElement {
    let open = signal(false);
    #[cfg(not(target_arch = "wasm32"))]
    let paired_devices = signal(props.controls.hub.mobile_sync().list_devices());
    #[cfg(not(target_arch = "wasm32"))]
    let refresh_controls = props.controls.clone();
    let (adb_count, tp_active, running, ca_status, use_system_proxy) = (
        props.adb_count,
        props.tp_active,
        props.running,
        props.ca_ui.status,
        props.use_system_proxy,
    );
    ui_popover_with(open, Placement::Top, Align::End, move |next| {
        #[cfg(not(target_arch = "wasm32"))]
        if next {
            refresh_transparent_proxy_state_async();
            paired_devices.set(refresh_controls.hub.mobile_sync().list_devices());
        }
        #[cfg(target_arch = "wasm32")]
        let _ = next;
    })
    .trigger(connect_hub_trigger(
        open,
        running,
        adb_count,
        tp_active,
        ca_status,
        use_system_proxy,
    ))
    .child(connect_hub_panel(
        props,
        open,
        #[cfg(not(target_arch = "wasm32"))]
        qr_mode,
        #[cfg(not(target_arch = "wasm32"))]
        paired_devices,
    ))
}

fn hub_tooltip_text(lang: Lang, sys_proxy: bool, running: bool, ca_warn: bool) -> SharedString {
    let mut parts = vec![t(
        lang,
        "接入中心：免配浏览器 / 终端 / ADB / 手机扫码",
        "Connect Hub: Browser / Terminal / ADB / Mobile QR",
    )];
    if sys_proxy {
        parts.push(if running {
            t(lang, "系统代理已接管", "System proxy active")
        } else {
            t(
                lang,
                "系统代理已开启（启动抓包后生效）",
                "System proxy armed (applies when started)",
            )
        });
    }
    if ca_warn {
        parts.push(t(
            lang,
            "本机根证书未安装或未信任",
            "Host root CA not installed or untrusted",
        ));
    }
    parts.join(" · ").into()
}

fn connect_hub_trigger(
    open: Signal<bool>,
    running: Signal<bool>,
    adb_count: Signal<usize>,
    tp_active: Signal<bool>,
    ca_status: Signal<ca::CaStatus>,
    use_system_proxy: Signal<bool>,
) -> impl IntoElement {
    let langs = ui_langs();
    let active =
        move || open.get() || adb_count.get() > 0 || tp_active.get() || use_system_proxy.get();
    let ca_warn = move || {
        !cfg!(target_arch = "wasm32")
            && (ca_status.get() == ca::CaStatus::InstalledUntrusted
                || (use_system_proxy.get() && ca_status.get() != ca::CaStatus::Trusted))
    };

    ui_footer_trigger_pill(active)
        .tooltip(ui_tooltip_disabled(
            move || open.get(),
            move || {
                hub_tooltip_text(
                    ui_lang(langs),
                    use_system_proxy.get(),
                    running.get(),
                    ca_warn(),
                )
            },
        ))
        .child(when(
            move || ca_warn() || use_system_proxy.get(),
            move || ui_status_dot(move || ui_pick(ca_warn(), status_warn_fg(), accent_blue())),
        ))
        .child(glyph_px(
            ControlSize::Xs.icon_size(),
            || Glyph::Globe,
            move || {
                color(if active() {
                    accent_blue_text()
                } else {
                    ui_pick(running.get(), fg_secondary(), fg_muted())
                })
            },
        ))
        .child(
            ui_xs(move || {
                SharedString::from(connect_hub_trigger_label(
                    ui_lang(langs),
                    adb_count.get(),
                    tp_active.get(),
                ))
            })
            .tabular_nums()
            .number_of_lines(1)
            .text_color(move || ui_pick(active(), accent_blue_text(), fg_secondary())),
        )
}

fn connect_hub_panel(
    props: ConnectHubProps,
    open: Signal<bool>,
    #[cfg(not(target_arch = "wasm32"))] qr_mode: Signal<u8>,
    #[cfg(not(target_arch = "wasm32"))] paired_devices: Signal<
        Vec<crate::mobile_sync::PairedDevicePublic>,
    >,
) -> impl IntoElement {
    let body = uncull_nested_scroll(ui_col())
        .w_full()
        .p_3()
        .gap_2p5()
        .child(
            ui_row_between()
                .child(ui_section_header(tr("接入中心", "Connect Hub")))
                .child(ui_muted_xs(tr("免配一键抓包", "Zero-config capture"))),
        )
        .child(hub_status_strip(
            props.controls.clone(),
            props.running,
            props.listen,
            props.ca_ui,
            props.install_ca.clone(),
        ));
    #[cfg(not(target_arch = "wasm32"))]
    let body = body
        .child(hub_desktop_section(&props, open))
        .child(hub_docker_section(&props))
        .child(hub_runtime_env_section(&props))
        .child(ui_divider())
        .child(hub_mobile_section(&props, open, qr_mode, paired_devices));
    #[cfg(target_arch = "wasm32")]
    let body = body
        .child(hub_web_section(&props, open))
        .child(hub_docker_section(&props))
        .child(hub_runtime_env_section(&props));

    view()
        .w(move || px((window().width.0 - 20.0).clamp(290.0, 372.0)))
        .max_h(move || px((window().height.0 - 72.0).max(200.0)))
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 74.0).max(198.0)))
                .child(body),
        )
}

fn hub_status_strip(
    controls: Arc<Controls>,
    running: Signal<bool>,
    listen: Signal<String>,
    ca_ui: CaSignals,
    install_ca: Rc<dyn Fn()>,
) -> impl IntoElement {
    let langs = ui_langs();
    let cap_controls = controls.clone();
    let strip = ui_col()
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .bg(bg_code())
        .child(
            ui_row_between()
                .child(
                    ui_row()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1p5()
                        .child(ui_status_dot(move || {
                            ui_pick(running.get(), status_ok_fg(), fg_muted())
                        }))
                        .child(
                            mono(move || -> SharedString {
                                let addr = listen.get();
                                if addr.is_empty() {
                                    t(ui_lang(langs), "未监听", "Stopped").into()
                                } else {
                                    addr.into()
                                }
                            })
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                            .text_size(px(TEXT_SM))
                            .text_color(fg_primary()),
                        ),
                )
                .child(ui_pill_button(
                    move || {
                        let on = running.get();
                        SharedString::from(t(
                            ui_lang(langs),
                            ui_pick(on, "停止", "开始"),
                            ui_pick(on, "Stop", "Start"),
                        ))
                    },
                    move || running.get(),
                    move || toggle_capture(cap_controls.clone()),
                )),
        );
    #[cfg(not(target_arch = "wasm32"))]
    let strip = strip.child(hub_ca_row(controls, ca_ui, install_ca));
    #[cfg(target_arch = "wasm32")]
    let _ = (ca_ui, install_ca);
    strip
}

#[cfg(not(target_arch = "wasm32"))]
fn ca_status_label(lang: Lang, ca_ui: CaSignals) -> SharedString {
    if let Some(ext) = ca_ui.active_external.get() {
        return match lang {
            Lang::Zh => format!("根证书：已复用 {}", ext.tool_name).into(),
            Lang::En => format!("Root CA: {}", ext.tool_name).into(),
        };
    }
    match ca_ui.status.get() {
        ca::CaStatus::Trusted => t(lang, "根证书：已信任", "Root CA: Trusted"),
        ca::CaStatus::InstalledUntrusted => t(lang, "根证书：未信任", "Root CA: Untrusted"),
        ca::CaStatus::NotInstalled => t(lang, "根证书：未安装", "Root CA: Not installed"),
    }
    .into()
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_ca_actions(
    controls: Arc<Controls>,
    ca_ui: CaSignals,
    install_ca: Rc<dyn Fn()>,
) -> impl IntoElement {
    let langs = ui_langs();
    let (reset_controls, reuse_controls) = (controls.clone(), controls);
    when(
        move || ca_ui.active_external.get().is_some(),
        move || {
            let cb = reset_controls.clone();
            ui_pill_button(
                tr("切回", "Reset"),
                || false,
                move || use_builtin_ca(cb.clone()),
            )
        },
    )
    .otherwise(move || {
        let reuse_cb = reuse_controls.clone();
        let install = Rc::clone(&install_ca);
        when(
            move || ca_ui.status.get() != ca::CaStatus::Trusted,
            move || {
                let reuse_cb = reuse_cb.clone();
                let install = Rc::clone(&install);
                ui_row()
                    .gap_1()
                    .child(when(
                        move || ca_ui.detected_external.with(|items| !items.is_empty()),
                        move || {
                            let cb = reuse_cb.clone();
                            ui_pill_button(
                                move || -> SharedString {
                                    let tool = ca_ui
                                        .detected_external
                                        .with(|i| i.first().map(|x| x.tool_name.clone()))
                                        .unwrap_or_default();
                                    match ui_lang(langs) {
                                        Lang::Zh => format!("复用 {tool}").into(),
                                        Lang::En => format!("Reuse {tool}").into(),
                                    }
                                },
                                || true,
                                move || {
                                    if let Some(first) =
                                        ca_ui.detected_external.with(|i| i.first().cloned())
                                    {
                                        use_external_ca(cb.clone(), first.id);
                                    }
                                },
                            )
                        },
                    ))
                    .child(ui_pill_button(
                        move || {
                            let (zh, en) = ui_pick(
                                ca_ui.status.get() == ca::CaStatus::InstalledUntrusted,
                                ("信任", "Trust"),
                                ("安装", "Install"),
                            );
                            SharedString::from(t(ui_lang(langs), zh, en))
                        },
                        move || ca_ui.detected_external.with(Vec::is_empty),
                        move || install.as_ref()(),
                    ))
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_ca_row(
    controls: Arc<Controls>,
    ca_ui: CaSignals,
    install_ca: Rc<dyn Fn()>,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_row_between()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_1p5()
                .child(ui_status_dot(move || {
                    ui_pick(
                        ca_ui.status.get() == ca::CaStatus::Trusted,
                        status_ok_fg(),
                        status_warn_fg(),
                    )
                }))
                .child(
                    text(move || ca_status_label(ui_lang(langs), ca_ui))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(TEXT_SM))
                        .text_color(move || {
                            ui_pick(
                                ca_ui.active_external.get().is_none()
                                    && ca_ui.status.get() == ca::CaStatus::InstalledUntrusted,
                                status_warn_fg(),
                                fg_secondary(),
                            )
                        }),
                ),
        )
        .child(hub_ca_actions(controls, ca_ui, install_ca))
}

fn hub_close_action(
    open: Signal<bool>,
    icon: Glyph,
    title: (&'static str, &'static str),
    subtitle: (&'static str, &'static str),
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    hub_action_row(
        icon,
        tr(title.0, title.1),
        tr(subtitle.0, subtitle.1),
        || false,
        move || {
            open.set(false);
            on_press();
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_desktop_section(props: &ConnectHubProps, open: Signal<bool>) -> impl IntoElement {
    let (browser_controls, term_controls, env_controls, tp_controls) = (
        props.controls.clone(),
        props.controls.clone(),
        props.controls.clone(),
        props.controls.clone(),
    );
    let (tp_status, tp_apps, selected) = (props.tp_status, props.tp_apps, props.selected);
    ui_col()
        .w_full()
        .gap_1p5()
        .child(ui_group_label(tr("桌面免配抓包", "Desktop Zero-Config")))
        .child(when(
            move || tp_status.with(|st| st.embedded),
            move || transparent_proxy_card(tp_controls.clone(), tp_status, tp_apps, open),
        ))
        .child(hub_close_action(
            open,
            Glyph::Globe,
            ("隔离浏览器（Chromium）", "Isolated Browser (Chromium)"),
            ("免装系统证书，独立沙箱", "SPKI trust, isolated profile"),
            move || {
                let url = selected_browser_start_url(&browser_controls, selected.get());
                launch_browser_action(browser_controls.clone(), url);
            },
        ))
        .child(hub_close_action(
            open,
            Glyph::Prompt,
            ("预注入代理终端", "Proxied Terminal"),
            ("自动注入代理与 CA 变量", "Preloaded proxy & CA env vars"),
            move || launch_terminal_action(term_controls.clone()),
        ))
        .child(hub_close_action(
            open,
            Glyph::DeviceDesktop,
            ("复制代理环境变量", "Copy Proxy Env"),
            ("复制 export 命令至剪贴板", "Copy shell export variables"),
            move || copy_proxy_env(&env_controls),
        ))
        .child(hub_app_launcher_section(props.controls.clone(), open))
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_sys_proxy_row(sys_proxy_on: Signal<bool>, toggle_sys: Rc<dyn Fn()>) -> impl IntoElement {
    let langs = ui_langs();
    hub_action_row(
        Glyph::Shield,
        move || -> SharedString {
            let lang = ui_lang(langs);
            let on = sys_proxy_on.get();
            let st = t(
                lang,
                ui_pick(on, "已开启", "未开启"),
                ui_pick(on, "On", "Off"),
            );
            format!("{} · {st}", t(lang, "系统代理", "System Proxy")).into()
        },
        tr("接管本机系统全局 HTTP 代理", "Route OS HTTP/HTTPS proxy"),
        move || sys_proxy_on.get(),
        move || toggle_sys.as_ref()(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_mobile_section(
    props: &ConnectHubProps,
    open: Signal<bool>,
    qr_mode: Signal<u8>,
    paired_devices: Signal<Vec<crate::mobile_sync::PairedDevicePublic>>,
) -> impl IntoElement {
    let (adb_controls, qr_controls, pair_controls) = (
        props.controls.clone(),
        props.controls.clone(),
        props.controls.clone(),
    );
    let (adb_count, running, qr_open, pending_qr, sys_proxy_on) = (
        props.adb_count,
        props.running,
        props.qr_open,
        props.pending_qr,
        props.use_system_proxy,
    );
    let toggle_sys = Rc::clone(&props.toggle_system_proxy);
    let langs = ui_langs();

    let sec = ui_col()
        .w_full()
        .gap_1p5()
        .child(ui_group_label(tr("移动端与系统", "Mobile & System")))
        .child(hub_action_row(
            Glyph::DeviceMobile,
            move || -> SharedString {
                let lang = ui_lang(langs);
                let n = adb_count.get();
                if n > 0 {
                    format!(
                        "{} (ADB · {n})",
                        t(lang, "断开 Android ADB", "Disconnect ADB")
                    )
                    .into()
                } else {
                    t(lang, "Android ADB 反向代理", "Android ADB Reverse").into()
                }
            },
            tr("USB 线直连端口反代", "USB reverse proxy via adb"),
            move || adb_count.get() > 0,
            move || {
                open.set(false);
                toggle_adb_action(adb_controls.clone());
            },
        ))
        .child(hub_android_cert_guide(props.controls.clone()));

    #[cfg(target_os = "macos")]
    let sec = {
        let sim_controls = props.controls.clone();
        sec.child(hub_close_action(
            open,
            Glyph::Badge,
            ("iOS 模拟器证书与代理", "iOS Simulator Cert & Proxy"),
            ("写入全部 Booted 模拟器", "Configure booted simulators"),
            move || install_ca_ios_sim(sim_controls.clone()),
        ))
    };

    let cards_controls = props.controls.clone();
    let pac_controls = props.controls.clone();
    sec.child(hub_close_action(
        open,
        Glyph::DeviceMobile,
        ("手机扫码安装页", "Phone QR Install"),
        ("局域网扫码下发证书与地址", "Scan QR for mobile CA & proxy"),
        move || {
            qr_mode.set(0);
            trigger_mobile_qr(&qr_controls, running, pending_qr, qr_open);
        },
    ))
    .child(hub_pair_sync_row(
        pair_controls,
        open,
        running,
        pending_qr,
        qr_open,
        qr_mode,
        paired_devices,
    ))
    .child(when(
        move || paired_devices.with(|d| !d.is_empty()),
        move || hub_paired_devices_card(cards_controls.clone(), paired_devices),
    ))
    .child(hub_pac_row(pac_controls, open))
    .child(hub_sys_proxy_row(sys_proxy_on, toggle_sys))
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_pair_sync_row(
    controls: Arc<Controls>,
    open: Signal<bool>,
    running: Signal<bool>,
    pending_qr: Signal<bool>,
    qr_open: Signal<bool>,
    qr_mode: Signal<u8>,
    paired_devices: Signal<Vec<crate::mobile_sync::PairedDevicePublic>>,
) -> impl IntoElement {
    let langs = ui_langs();
    hub_action_row(
        Glyph::QrCode,
        move || -> SharedString {
            let lang = ui_lang(langs);
            let n = paired_devices.with(Vec::len);
            if n > 0 {
                format!("{} ({n})", t(lang, "手机协同配对", "Mobile Sync Pairing")).into()
            } else {
                t(lang, "手机协同配对", "Mobile Sync Pairing").into()
            }
        },
        tr(
            "扫码互推流量、同步规则与桥接抓包",
            "Pair iOS/Android for live sync & bridge",
        ),
        move || paired_devices.with(|d| !d.is_empty()),
        move || {
            open.set(false);
            qr_mode.set(1);
            trigger_mobile_qr(&controls, running, pending_qr, qr_open);
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn paired_device_row(
    controls: Arc<Controls>,
    paired_devices: Signal<Vec<crate::mobile_sync::PairedDevicePublic>>,
    dev_sig: ReadSignal<crate::mobile_sync::PairedDevicePublic>,
    confirm_zh: &'static str,
    confirm_en: &'static str,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_row_between()
        .gap_1p5()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_1p5()
                .child(ui_status_dot(status_ok_fg).flex_shrink_0())
                .child(
                    ui_xs(move || -> SharedString {
                        let d = dev_sig.get();
                        let lang = ui_lang(langs);
                        if d.platform.is_empty() {
                            d.device_label.into()
                        } else {
                            let p = if d.platform.eq_ignore_ascii_case("ios") {
                                "iOS"
                            } else if d.platform.eq_ignore_ascii_case("android") {
                                "Android"
                            } else {
                                t(lang, "移动端", "Mobile")
                            };
                            format!("{} · {p}", d.device_label).into()
                        }
                    })
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_color(fg_primary()),
                ),
        )
        .child(ui_timed_confirm_danger_button(
            ControlSize::Xs,
            tr("撤销", "Revoke"),
            tr(confirm_zh, confirm_en),
            move || {
                let id = dev_sig.with(|d| d.device_id.clone());
                let sync = controls.hub.mobile_sync();
                if sync.revoke_device(&id) {
                    controls.hub.touch();
                    paired_devices.set(sync.list_devices());
                }
            },
        ))
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_paired_devices_card(
    controls: Arc<Controls>,
    paired_devices: Signal<Vec<crate::mobile_sync::PairedDevicePublic>>,
) -> impl IntoElement {
    ui_col()
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .bg(bg_code())
        .child(
            ui_row_between()
                .child(ui_muted_xs(tr("已配对设备", "Paired Devices")))
                .child(
                    ui_xs(move || -> SharedString {
                        paired_devices.with(Vec::len).to_string().into()
                    })
                    .tabular_nums()
                    .text_color(fg_secondary()),
                ),
        )
        .child(each(
            move || paired_devices.get(),
            |dev| dev.device_id.clone(),
            move |dev_sig, _| {
                paired_device_row(
                    controls.clone(),
                    paired_devices,
                    dev_sig,
                    "确认？",
                    "Confirm?",
                )
            },
        ))
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_android_cert_guide_body(controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let (xml_cb, all_cb) = (controls.clone(), controls);
    ui_col()
        .w_full()
        .px_2p5()
        .pb_2()
        .pt_1()
        .gap_1p5()
        .border_t_1()
        .border_color(border_subtle())
        .child(ui_muted_xs(tr(
            "Android 7+ 应用默认忽略用户 CA。在 Debug 构建添加 res/xml/network_security_config.xml 并在 AndroidManifest.xml 引用：",
            "Android 7+ apps ignore user CAs by default. Add res/xml/network_security_config.xml for debug builds and reference it in AndroidManifest.xml:",
        )))
        .child(
            ui_card().p_2().rounded(px(RADIUS_MD)).child(
                mono(crate::android_guide::connect_hub_preview())
                    .text_size(px(TEXT_XS))
                    .text_color(fg_primary()),
            ),
        )
        .child(
            mono(crate::android_guide::MANIFEST_APPLICATION_ATTR)
                .text_size(px(TEXT_XS))
                .text_color(fg_secondary()),
        )
        .child(
            ui_row()
                .w_full()
                .gap_1p5()
                .child(ui_pill_button(tr("复制 XML", "Copy XML"), || true, move || {
                    set_clipboard(crate::android_guide::NETWORK_SECURITY_CONFIG_XML.to_string());
                    set_status(&xml_cb, StatusMsg::CopiedAndroidCertGuide);
                }))
                .child(ui_pill_button(
                    tr("复制完整指引（含模拟器命令）", "Copy Full Guide (+ Emulator)"),
                    || false,
                    move || {
                        set_clipboard(crate::android_guide::full_clipboard_guide(ui_lang(langs)));
                        set_status(&all_cb, StatusMsg::CopiedAndroidCertGuide);
                    },
                )),
        )
}

#[cfg(not(target_arch = "wasm32"))]
fn hub_android_cert_guide(controls: Arc<Controls>) -> impl IntoElement {
    let expanded = signal(false);
    view()
        .w_full()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .overflow_hidden()
        .child(
            ui_collapsible_section(
                move || expanded.get(),
                move || expanded.update(|v| *v = !*v),
                tr_opt("Android 7+ 证书配置", "Android 7+ Cert Guide"),
                ui_row()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap_1p5()
                    .child(glyph_px(
                        ControlSize::Xs.icon_size(),
                        || Glyph::Shield,
                        || color(fg_secondary()),
                    ))
                    .child(
                        ui_xs(tr(
                            "Android 7+ 证书配置（network_security_config）",
                            "Android 7+ Cert Guide (network_security_config)",
                        ))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_secondary()),
                    ),
                hub_android_cert_guide_body(controls),
            )
            .border_t(px(0.0))
            .bg(bg_code()),
        )
}

#[cfg(target_arch = "wasm32")]
fn hub_web_section(props: &ConnectHubProps, open: Signal<bool>) -> impl IntoElement {
    let (controls, qr_controls) = (props.controls.clone(), props.controls.clone());
    let (running, qr_open, pending_qr) = (props.running, props.qr_open, props.pending_qr);
    ui_col()
        .w_full()
        .gap_1p5()
        .child(ui_group_label(tr("客户端接入", "Client Setup")))
        .child(hub_close_action(
            open,
            Glyph::Prompt,
            ("复制代理地址", "Copy Proxy Address"),
            (
                "配置客户端 HTTP 代理指向服务端",
                "Point client HTTP proxy to server",
            ),
            move || {
                set_clipboard(client_proxy_url(&controls));
                set_status(&controls, StatusMsg::CopiedUrl);
            },
        ))
        .child(hub_close_action(
            open,
            Glyph::DeviceMobile,
            ("手机扫码安装页", "Phone QR Install"),
            ("打开手机安装页二维码", "Open mobile install QR page"),
            move || trigger_mobile_qr(&qr_controls, running, pending_qr, qr_open),
        ))
        .child(hub_pac_row(props.controls.clone(), open))
}

fn hub_pac_row(controls: Arc<Controls>, open: Signal<bool>) -> impl IntoElement {
    hub_close_action(
        open,
        Glyph::Sliders,
        ("复制 PAC 自动代理地址", "Copy PAC Auto-Proxy URL"),
        (
            "按直通名单动态生成 /proxy.pac 脚本",
            "Dynamic /proxy.pac following TLS bypass list",
        ),
        move || {
            set_clipboard(format!("{}/proxy.pac", share_base(&controls).0));
            set_status(&controls, StatusMsg::CopiedUrl);
        },
    )
}

fn hub_action_row(
    icon: Glyph,
    title: impl IntoReactive<SharedString>,
    subtitle: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + 'static + Copy,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_row_button(active, on_press)
        .justify_start()
        .child(glyph_px(
            ControlSize::Sm.icon_size(),
            move || icon,
            move || color(ui_pick(active(), accent_blue_text(), fg_secondary())),
        ))
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    ui_sm_text(title)
                        .text_color(move || ui_pick(active(), accent_blue_text(), fg_primary())),
                )
                .child(
                    ui_muted_xs(subtitle)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail),
                ),
        )
}
