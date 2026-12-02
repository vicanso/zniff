#[allow(unused_imports)]
use super::*;

const IOS_QR_STEPS: &[(&str, &str)] = &[
    (
        "用系统相机扫码并在 Safari 中打开安装页，点「下载根证书」并允许下载描述文件（勿用微信或第三方浏览器）。",
        "Scan with Camera to open the page in Safari, tap Download the root certificate, and allow the configuration profile (other browsers only save the file).",
    ),
    (
        "打开「设置」→「已下载描述文件」（或「设置」→「通用」→「VPN 与设备管理」），安装 zniff CA。",
        "Open Settings → Profile Downloaded (or Settings → General → VPN & Device Management) and install zniff CA.",
    ),
    (
        "安装完成后，才会在「设置」→「通用」→「关于本机」→「证书信任设置」里看到 zniff CA，打开它的完全信任。",
        "Once installed, zniff CA appears in Settings → General → About → Certificate Trust Settings. Enable full trust for it.",
    ),
    (
        "「设置」→「无线局域网」→ 当前网络右侧 ⓘ →「配置代理」→「手动」。服务器和端口填上面的地址。",
        "Settings → Wi-Fi → the ⓘ beside this network → Configure Proxy → Manual. Use the server and port above.",
    ),
];

const ANDROID_QR_STEPS: &[(&str, &str)] = &[
    (
        "扫码打开安装页，点下载并保存 zniff-ca.crt。",
        "Scan to open the page, then download and save zniff-ca.crt.",
    ),
    (
        "打开「设置」→「安全」→「加密与凭据」→「安装证书」→「CA 证书」。",
        "Open Settings → Security → Encryption & credentials → Install a certificate → CA certificate.",
    ),
    (
        "打开当前 WLAN 的详情，或「修改网络」→「高级选项」。代理选「手动」，主机名和端口填上面的地址。",
        "Open this WLAN's details, or Modify network → Advanced. Set Proxy to Manual and use the hostname and port above.",
    ),
];

/// Shared footer popover trigger pill supporting an elevated warning tint over active accent tint.
pub(crate) fn footer_warn_trigger_pill(
    warn: impl Fn() -> bool + Copy + 'static,
    active: impl Fn() -> bool + Copy + 'static,
) -> View {
    ui_footer_trigger_pill(active)
        .border_color(move || {
            if warn() {
                status_warn_fg()
            } else if active() {
                accent_blue_border()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .bg(move || {
            if warn() {
                status_warn_bg()
            } else if active() {
                accent_blue_soft()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(move |style| {
            style.bg(move || {
                if warn() {
                    status_warn_bg_hover()
                } else if active() {
                    accent_blue_soft_hover()
                } else {
                    bg_control_hover()
                }
            })
        })
}

pub(crate) fn footer_config_error_button(
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
) -> impl IntoElement {
    when(
        move || config_broken.get().is_some(),
        move || {
            view()
                .flex_shrink_0()
                .tooltip(
                    tooltip().child(ui_tooltip_surface(
                        text(move || config_broken.get().unwrap_or_default())
                            .text_size(px(TEXT_SM))
                            .text_color(fg_primary()),
                    )),
                )
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .rounded(px(RADIUS_SM))
                        .border_color(status_warn_fg())
                        .bg(status_warn_bg())
                        .on_press(move || config_broken_dismissed.set(false))
                        .child(glyph_px(
                            ControlSize::Xs.icon_size(),
                            || Glyph::Alert,
                            || color(status_warn_fg()),
                        ))
                        .child(
                            compact_control_text(tr("配置错误", "Config error"), TEXT_XS)
                                .text_color(status_warn_fg()),
                        ),
                )
        },
    )
}

fn footer_listen_status(
    running: Signal<bool>,
    listen: Signal<String>,
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
) -> impl IntoElement {
    view()
        .flex_1()
        .flex_row()
        .items_center()
        .gap_2()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            ui_status_dot(move || {
                if running.get() {
                    status_ok_fg()
                } else {
                    fg_muted()
                }
            })
            .flex_shrink_0()
            .style_with(move |s| {
                if running.get() && !reduce_motion() {
                    s.animation(ui_pulse_animation(MOTION_PULSE_MS))
                } else {
                    s
                }
            }),
        )
        .child(
            when(
                move || listen.get().is_empty(),
                move || {
                    text(tr("监听尚未开始", "Not listening"))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted())
                },
            )
            .otherwise(move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(
                        text(tr("监听", "Listening"))
                            .flex_shrink_0()
                            .number_of_lines(1)
                            .text_size(px(TEXT_XS))
                            .text_color(fg_muted()),
                    )
                    .child(
                        mono(move || listen.get())
                            .min_w(px(0.0))
                            .tabular_nums()
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                            .text_size(px(TEXT_XS))
                            .text_color(fg_muted()),
                    )
            }),
        )
        .child(footer_config_error_button(
            config_broken,
            config_broken_dismissed,
        ))
}

fn footer_mem_stats(memory: Signal<String>, dropped: Signal<u64>) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap_1()
        .tooltip(label_tip(
            "当前会话占用的估计内存；超过上限时优先淘汰未星标旧流量",
            "Estimated session memory footprint; oldest unstarred flows evict first at the cap",
        ))
        .child(
            text(tr("内存", "Mem"))
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .child(
            mono(move || memory.get())
                .tabular_nums()
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .child(
            text(tr("· 已丢弃", "· dropped"))
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .child(
            mono(move || present::format_thousands(dropped.get()))
                .tabular_nums()
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn footer(
    listen: Signal<String>,
    running: Signal<bool>,
    memory: Signal<String>,
    dropped: Signal<u64>,
    port_text: Signal<String>,
    lan_url: Signal<String>,
    lan_choice: Signal<String>,
    lan_addrs: Signal<Vec<LanAddr>>,
    qr_path: Signal<String>,
    listen_all: Signal<bool>,
    access: AccessControlProps,
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
    connect_hub: ConnectHubProps,
    watch: WatchPopoverProps,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (port_controls, lan_controls, qr_controls) = (controls.clone(), controls.clone(), controls);
    let qr_open = connect_hub.qr_open;
    view()
        .h(px(32.0))
        .pl(px(LIST_INSET))
        .pr_3()
        .gap_3()
        .flex_row()
        .items_center()
        .bg(bg_chrome())
        .border_t_1()
        .border_t_color(border_strong())
        .child(footer_listen_status(
            running,
            listen,
            config_broken,
            config_broken_dismissed,
        ))
        .child(when(
            move || running.get(),
            move || {
                cert_qr(
                    listen,
                    lan_url,
                    lan_choice,
                    lan_addrs,
                    qr_path,
                    listen_all,
                    qr_open,
                    qr_controls.clone(),
                )
            },
        ))
        .child(when(
            move || !running.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(port_field(port_text, port_controls.clone()))
                    .child(lan_toggle(listen_all, lan_controls.clone()))
            },
        ))
        .child(watch_popover(watch))
        .child(connect_hub_popover(connect_hub))
        .child(access_control_popover(access))
        .child(footer_mem_stats(memory, dropped))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cert_qr(
    listen: Signal<String>,
    lan_url: Signal<String>,
    lan_choice: Signal<String>,
    lan_addrs: Signal<Vec<LanAddr>>,
    qr_path: Signal<String>,
    listen_all: Signal<bool>,
    open: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ui_popover(open, Placement::Top, Align::End)
        .trigger(qr_trigger(listen, lan_url, lan_choice, open))
        .child(qr_panel(
            listen, lan_url, lan_choice, lan_addrs, qr_path, listen_all, controls,
        ))
}

pub(crate) fn qr_trigger(
    listen: Signal<String>,
    lan_url: Signal<String>,
    choice: Signal<String>,
    open: Signal<bool>,
) -> impl IntoElement {
    let has_lan = move || is_listening_lan(&listen.get()) && !lan_url.get().is_empty();
    let is_tinted = move || open.get() || has_lan();
    let langs = ui_langs();
    ui_footer_trigger_pill(is_tinted)
        .child(ui_status_dot(move || {
            if has_lan() { accent_blue() } else { fg_muted() }
        }))
        .child(
            text(move || -> SharedString {
                let label = t(ui_lang(langs), "扫码", "Scan");
                if has_lan() {
                    format!("{label} {}", choice.get()).into()
                } else {
                    label.into()
                }
            })
            .tabular_nums()
            .number_of_lines(1)
            .text_size(px(TEXT_XS))
            .text_color(move || {
                if is_tinted() {
                    accent_blue_text()
                } else {
                    fg_secondary()
                }
            }),
        )
}

pub(crate) fn qr_panel(
    listen: Signal<String>,
    lan_url: Signal<String>,
    lan_choice: Signal<String>,
    lan_addrs: Signal<Vec<LanAddr>>,
    qr_path: Signal<String>,
    listen_all: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    view()
        .w(move || {
            px((window().width.0 - 20.0).clamp(
                280.0,
                if is_listening_lan(&listen.get()) {
                    612.0
                } else {
                    380.0
                },
            ))
        })
        .max_h(move || px((window().height.0 - 50.0).max(200.0)))
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 52.0).max(198.0)))
                .child(
                    view()
                        .w_full()
                        .p_3()
                        .gap_2()
                        .items_center()
                        .child(
                            text(tr("手机安装页", "Phone install page"))
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_secondary()),
                        )
                        .child(
                            when(
                                move || !is_listening_lan(&listen.get()),
                                move || qr_local_only_notice(listen, listen_all, controls.clone()),
                            )
                            .otherwise(move || {
                                view()
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        ui_card()
                                            .p_2()
                                            .rounded(px(RADIUS_MD))
                                            .border_color(border_strong())
                                            .bg(bg_code())
                                            .child(ui_selectable_text(
                                                mono(move || lan_url.get())
                                                    .number_of_lines(1)
                                                    .text_overflow(EllipsizeMode::Middle)
                                                    .text_size(px(TEXT_SM))
                                                    .text_color(fg_primary()),
                                            )),
                                    )
                                    .child(
                                        view()
                                            .w_full()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_stretch()
                                            .gap_3()
                                            .child(qr_code_side(
                                                listen, lan_url, lan_choice, lan_addrs, qr_path,
                                            ))
                                            .child(qr_phone_steps()),
                                    )
                            }),
                        ),
                ),
        )
}

pub(crate) fn qr_local_only_notice(
    listen: Signal<String>,
    listen_all: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .w_full()
        .gap_2p5()
        .child(
            ui_banner(
                BadgeTone::Warn,
                view()
                    .w_full()
                    .gap_1p5()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(glyph_px(ControlSize::Sm.icon_size(), || Glyph::Alert, || color(status_warn_fg())))
                            .child(
                                text(tr("当前仅监听本机", "Listening on localhost only"))
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg_primary()),
                            ),
                    )
                    .child(
                        text(move || -> SharedString {
                            let addr = listen.get();
                            match ui_lang(langs) {
                                Lang::Zh => format!("代理当前只监听 {addr}，手机等局域网设备无法连接。请切换为「局域网监听（0.0.0.0）」后再扫码。"),
                                Lang::En => format!("The proxy is bound to {addr}, so LAN devices cannot reach it. Switch to LAN listening (0.0.0.0) to scan and connect."),
                            }
                            .into()
                        })
                        .text_size(px(TEXT_SM))
                        .line_height(Points(18.0))
                        .text_color(fg_secondary()),
                    ),
            )
            .p_3()
            .border_color(status_warn_fg()),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .w_full()
                .border_color(accent_blue_border())
                .bg(accent_blue_soft())
                .hover(|style| style.bg(accent_blue_soft_hover()))
                .active(|style| style.bg(bg_control_active()))
                .on_press(move || {
                    listen_all.set(true);
                    switch_to_lan(controls.clone());
                })
                .child(control_text(tr("切换为局域网监听", "Switch to LAN listening")).text_color(accent_blue_text())),
        )
}

fn qr_lan_hint(
    lang: Lang,
    lan_choice: Signal<String>,
    lan_addrs: Signal<Vec<LanAddr>>,
) -> SharedString {
    let ip = lan_choice.get();
    let name = lan_addrs.with(|addrs| {
        addrs
            .iter()
            .find(|a| a.ip.to_string() == ip)
            .map(|a| a.name.clone())
            .unwrap_or_default()
    });
    if lan_addrs.with(Vec::len) > 1 {
        t(
            lang,
            "点下面换一张网卡。手机要和这个地址在同一网络。",
            "Pick a network below. The phone must be on that network.",
        )
        .into()
    } else if name.is_empty() {
        t(
            lang,
            "手机要能访问这个地址。",
            "The phone must be able to reach this address.",
        )
        .into()
    } else if lang == Lang::Zh {
        format!("网卡 {name}。手机要和它在同一网络。").into()
    } else {
        format!("Interface {name}. The phone must be on that network.").into()
    }
}

pub(crate) fn qr_code_side(
    listen: Signal<String>,
    lan_url: Signal<String>,
    lan_choice: Signal<String>,
    lan_addrs: Signal<Vec<LanAddr>>,
    qr_path: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .w(px(236.0))
        .max_w(move || px((window().width.0 - 44.0).clamp(200.0, 236.0)))
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .child(
            view().w_full().child(
                text(move || qr_lan_hint(ui_lang(langs), lan_choice, lan_addrs))
                    .text_size(px(TEXT_SM))
                    .text_color(fg_muted()),
            ),
        )
        .child(when(
            move || lan_addrs.with(Vec::len) > 1,
            move || {
                view().w_full().gap_1().child(each(
                    move || lan_addrs.get(),
                    |addr: &LanAddr| addr.ip.to_string(),
                    move |addr, _| {
                        lan_choice_row(addr, listen, lan_addrs, lan_choice, lan_url, qr_path)
                    },
                ))
            },
        ))
        .child(
            view()
                .w_full()
                .flex_grow(1.0)
                .flex_shrink_0()
                .pt_2()
                .items_center()
                .justify_center()
                .child(when(
                    move || !qr_path.get().is_empty(),
                    move || {
                        view()
                            .p_2()
                            .rounded(px(RADIUS_MD))
                            .bg(qr_surface())
                            .child(image(move || qr_path.get()).w(px(168.0)).h(px(168.0)))
                    },
                ))
                .child(when(
                    move || qr_path.get().is_empty(),
                    move || muted_line(tr("二维码没有生成", "QR code was not generated")),
                )),
        )
}

fn qr_os_steps(title: &'static str, steps: &'static [(&'static str, &str)]) -> impl IntoElement {
    view().w_full().gap_1p5().child(qr_os_heading(title)).child(
        view().w_full().gap_2().children(
            steps
                .iter()
                .enumerate()
                .map(|(i, &(zh, en))| qr_step(format!("{}.", i + 1), tr(zh, en))),
        ),
    )
}

/// Steps shown beside the QR. Same path as the phone install page, plus the
/// Wi-Fi proxy the page only mentions in one sentence.
pub(crate) fn qr_phone_steps() -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(240.0))
        .gap_3()
        .child(qr_os_steps("iOS", IOS_QR_STEPS))
        .child(qr_os_steps("Android", ANDROID_QR_STEPS))
}

pub(crate) fn qr_step(
    index: impl IntoReactive<SharedString> + 'static,
    body: impl IntoReactive<SharedString> + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_start()
        .gap_1p5()
        .child(
            view().w(px(18.0)).flex_shrink_0().child(
                text(index)
                    .text_size(px(TEXT_SM))
                    .line_height(Points(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_secondary()),
            ),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                text(body)
                    .text_size(px(TEXT_SM))
                    .line_height(Points(18.0))
                    .text_color(fg_muted()),
            ),
        )
}

pub(crate) fn qr_os_heading(title: &'static str) -> Text {
    text(title)
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg_primary())
}

pub(crate) fn lan_choice_row(
    addr: ReadSignal<LanAddr>,
    listen: Signal<String>,
    lan_addrs: Signal<Vec<LanAddr>>,
    lan_choice: Signal<String>,
    lan_url: Signal<String>,
    qr_path: Signal<String>,
) -> impl IntoElement {
    let picked = move || lan_choice.get() == addr.with(|item| item.ip.to_string());
    ui_row_button(picked, move || {
        let ip = addr.with(|item| item.ip.to_string());
        publish_lan(&listen.get(), &ip, lan_addrs, lan_choice, lan_url, qr_path);
    })
    .h(px(ControlSize::Sm.height()))
    .px_2()
    .py_0()
    .justify_start()
    .border_color(move || {
        if picked() {
            accent_blue_border()
        } else {
            border_control()
        }
    })
    .bg(move || {
        if picked() {
            accent_blue_soft()
        } else {
            bg_control()
        }
    })
    .child(ui_status_dot(move || if picked() { accent_blue() } else { fg_muted() }).flex_shrink_0())
    .child(
        mono(move || -> SharedString {
            let item = addr.get();
            if item.name.is_empty() {
                item.ip.to_string().into()
            } else {
                format!("{}  {}", item.name, item.ip).into()
            }
        })
        .flex_1()
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(px(TEXT_SM))
        .text_color(fg_primary()),
    )
}

fn port_field_tooltip(
    port_invalid: impl Fn() -> bool + Copy + 'static,
) -> nsh_base::TooltipElement {
    let langs = ui_langs();
    tooltip().child(ui_tooltip_surface(
        text(move || -> SharedString {
            let lang = ui_lang(langs);
            if port_invalid() {
                t(
                    lang,
                    "端口无效：请输入 1–65535 之间的数字（当前沿用旧端口）",
                    "Invalid port: enter 1–65535 (previous port remains active)",
                )
            } else {
                t(lang, "监听端口（1–65535）", "Listen port (1–65535)")
            }
            .into()
        })
        .text_size(px(TEXT_SM))
        .text_color(fg_primary()),
    ))
}

pub(crate) fn port_field(port_text: Signal<String>, controls: Arc<Controls>) -> impl IntoElement {
    let dismiss = popover_dismiss_context();
    let port_invalid = move || !present::is_valid_port_input(&port_text.get());
    view()
        .flex_row()
        .items_center()
        .gap_1p5()
        .flex_shrink_0()
        .tooltip(port_field_tooltip(port_invalid))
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
            ui_validated_input(
                port_text,
                tr("监听端口", "Listen port"),
                config::default_listen_port(config::is_dev_mode()).to_string(),
                port_invalid,
                || false,
                move |text| {
                    port_text.set(text.to_string());
                    if let Some(port) = present::parse_port(text) {
                        set_port(&controls.listen_port, port);
                        if let Err(err) = store_listen_port(port) {
                            set_status(
                                &controls,
                                StatusMsg::PrefUnsaved {
                                    name: PrefName::Port,
                                    err: err.to_string(),
                                },
                            );
                        }
                    }
                },
            )
            .w(px(72.0))
            .h(px(ControlSize::Xs.height()))
            .px_2()
            .rounded(px(RADIUS_SM))
            .text_size(px(TEXT_XS))
            .focus(move |s| {
                s.border_color(move || {
                    if port_invalid() {
                        status_err_fg()
                    } else {
                        accent_blue()
                    }
                })
            })
            .on_focus(move || {
                if let Some(d) = dismiss {
                    d.dismiss();
                }
            }),
        )
}

pub(crate) fn control_text(label: impl IntoReactive<SharedString>) -> Text {
    compact_control_text(label, CONTROL_TEXT)
}

pub(crate) fn compact_control_text(label: impl IntoReactive<SharedString>, size: f32) -> Text {
    text(label)
        .number_of_lines(1)
        .text_size(move || scaled_px(size))
        .font_weight(FontWeight::MEDIUM)
}
