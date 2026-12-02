#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct OnboardingProps {
    pub(crate) controls: Arc<Controls>,
    pub(crate) running: Signal<bool>,
    pub(crate) listen: Signal<String>,
    pub(crate) ca_ui: CaSignals,
    pub(crate) use_system_proxy: Signal<bool>,
    pub(crate) adb_count: Signal<usize>,
    pub(crate) flow_total: Signal<usize>,
    pub(crate) onboarding_traffic: Signal<OnboardingTraffic>,
    pub(crate) compose: Compose,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) profiles: ProfileSignals,
    pub(crate) install_ca: Rc<dyn Fn()>,
    pub(crate) toggle_system_proxy: Rc<dyn Fn()>,
    pub(crate) qr_open: Signal<bool>,
    pub(crate) pending_qr: Signal<bool>,
}

/// Returns true when the right detail pane should show the Quick Start onboarding screen.
pub(crate) fn should_show_onboarding(phase: Phase, total_count: usize) -> bool {
    phase == Phase::Empty && total_count == 0
}

/// Returns `1` column when the detail pane narrows below 460pt, otherwise `2`.
pub(crate) fn onboarding_grid_cols(pane_width: f32) -> u16 {
    if pane_width > 0.0 && pane_width < 460.0 {
        1
    } else {
        2
    }
}

/// Frameless empty-state onboarding view rendered directly on the detail canvas.
pub(crate) fn onboarding_card(props: OnboardingProps, pane_width: Signal<f32>) -> impl IntoElement {
    let root = view()
        .w_full()
        .max_w(px(580.0))
        .flex_col()
        .gap_5()
        .child(onboarding_header(&props))
        .child(onboarding_checklist(&props));

    #[cfg(not(target_arch = "wasm32"))]
    let root = root.child(onboarding_primary_section(&props, pane_width));
    #[cfg(target_arch = "wasm32")]
    let root = root.child(onboarding_web_section(&props, pane_width));

    root.child(onboarding_secondary_section(&props, pane_width))
        .child(onboarding_footer_hint())
}

fn onboarding_header(props: &OnboardingProps) -> impl IntoElement {
    let (running, listen) = (props.running, props.listen);
    view()
        .w_full()
        .flex_col()
        .gap_1()
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(tr("快速开始抓包", "Quick Start"))
                        .text_size(px(TEXT_LG))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                )
                .child(when(
                    move || running.get() && !listen.with(String::is_empty),
                    move || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(
                                view()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(status_ok_fg())
                                    .style_with(|s| {
                                        if reduce_motion() {
                                            s
                                        } else {
                                            s.animation(ui_pulse_animation(MOTION_PULSE_MS))
                                        }
                                    }),
                            )
                            .child(
                                mono(move || SharedString::from(listen.get()))
                                    .number_of_lines(1)
                                    .text_size(px(TEXT_XS))
                                    .text_color(fg_muted()),
                            )
                    },
                )),
        )
        .child(
            text(tr(
                "选择免配入口即可捕获流量，无需修改全局代理设置。",
                "Pick a zero-config entry to capture traffic without touching global proxy settings.",
            ))
            .text_size(px(TEXT_SM))
            .text_color(fg_muted()),
        )
}

#[cfg(not(target_arch = "wasm32"))]
fn onboarding_primary_section(
    props: &OnboardingProps,
    pane_width: Signal<f32>,
) -> impl IntoElement {
    let (browser_ctrl, term_ctrl, adb_ctrl, qr_ctrl) = (
        props.controls.clone(),
        props.controls.clone(),
        props.controls.clone(),
        props.controls.clone(),
    );
    let (selected, adb_count, running, qr_open, pending_qr, langs) = (
        props.selected,
        props.adb_count,
        props.running,
        props.qr_open,
        props.pending_qr,
        ui_langs(),
    );
    let grid = onboarding_grid(pane_width)
        .child(onboarding_tile(
            true,
            Glyph::Globe,
            tr("隔离浏览器", "Isolated Browser"),
            tr("独立沙箱，免装系统证书", "SPKI trust, isolated profile"),
            || false,
            move || {
                let url = selected_browser_start_url(&browser_ctrl, selected.get());
                launch_browser_action(browser_ctrl.clone(), url);
            },
        ))
        .child(onboarding_tile(
            true,
            Glyph::Prompt,
            tr("代理终端", "Proxied Terminal"),
            tr("自动注入代理与 CA 变量", "Preloaded proxy & CA env"),
            || false,
            move || launch_terminal_action(term_ctrl.clone()),
        ))
        .child(onboarding_tile(
            true,
            Glyph::DeviceMobile,
            move || -> SharedString {
                let lang = ui_lang(langs);
                let n = adb_count.get();
                if n > 0 {
                    format!("{} · {n}", t(lang, "断开 ADB", "Disconnect ADB")).into()
                } else {
                    t(lang, "Android ADB", "Android ADB").into()
                }
            },
            tr("USB 端口反代并推送证书", "USB reverse proxy & cert"),
            move || adb_count.get() > 0,
            move || toggle_adb_action(adb_ctrl.clone()),
        ))
        .child(onboarding_tile(
            true,
            Glyph::QrCode,
            tr("手机扫码", "Phone QR"),
            tr("Wi-Fi 扫码下载证书与配置", "Scan QR for mobile cert"),
            || false,
            move || trigger_mobile_qr(&qr_ctrl, running, pending_qr, qr_open),
        ));
    capture_section_wrapper("免配入口", "Quick Capture", grid)
}

#[cfg(target_arch = "wasm32")]
fn onboarding_web_section(props: &OnboardingProps, pane_width: Signal<f32>) -> impl IntoElement {
    let (controls, qr_ctrl) = (props.controls.clone(), props.controls.clone());
    let (running, qr_open, pending_qr) = (props.running, props.qr_open, props.pending_qr);
    let grid = onboarding_grid(pane_width)
        .child(onboarding_tile(
            true,
            Glyph::Prompt,
            tr("复制代理地址", "Copy Proxy Address"),
            tr("将客户端代理指向服务端端口", "Point client HTTP proxy here"),
            || false,
            move || {
                set_clipboard(client_proxy_url(&controls));
                set_status(&controls, StatusMsg::CopiedUrl);
            },
        ))
        .child(onboarding_tile(
            true,
            Glyph::QrCode,
            tr("手机扫码", "Phone QR"),
            tr("查看手机安装页与二维码", "Open mobile install QR"),
            || false,
            move || trigger_mobile_qr(&qr_ctrl, running, pending_qr, qr_open),
        ));
    capture_section_wrapper("免配入口", "Quick Capture", grid)
}

/// Imports the built-in demo HAR session so users can explore zniff before configuring a proxy.
pub(crate) fn load_sample_traffic(controls: &Controls, lang: Lang) -> usize {
    let doc = crate::sample_har::sample_har_document();
    let count = controls.hub.import_har(&doc);
    set_status(
        controls,
        StatusMsg::Imported {
            count,
            path: t(lang, "内置示例流量", "Built-in sample traffic").to_string(),
        },
    );
    count
}

fn capture_section_wrapper(title_zh: &'static str, title_en: &'static str, grid: View) -> View {
    view()
        .w_full()
        .flex_col()
        .gap_2()
        .child(section_title(tr(title_zh, title_en)))
        .child(grid)
}

fn onboarding_grid(pane_width: Signal<f32>) -> View {
    view()
        .w_full()
        .grid()
        .grid_cols(move || onboarding_grid_cols(pane_width.get()))
        .gap_2p5()
}

fn onboarding_secondary_section(
    props: &OnboardingProps,
    pane_width: Signal<f32>,
) -> impl IntoElement {
    let (compose, selected, sample_ctrl, langs) = (
        props.compose,
        props.selected,
        props.controls.clone(),
        ui_langs(),
    );
    #[cfg(not(target_arch = "wasm32"))]
    let (import_ctrl, import_profiles) = (props.controls.clone(), props.profiles);
    #[cfg(target_arch = "wasm32")]
    let web_profiles = props.profiles;
    let _ = props.profiles;

    let import_sub = if cfg!(target_arch = "wasm32") {
        tr(
            "Whistle / Charles XML / TOML",
            "Whistle / Charles XML / TOML",
        )
    } else {
        tr(
            "Whistle / Charles / HAR / TOML",
            "Whistle / Charles / HAR / TOML",
        )
    };

    let workflow_grid = onboarding_grid(pane_width)
        .child(onboarding_tile(
            false,
            Glyph::Play,
            tr("构造请求", "New Request"),
            tr(
                "编写请求或粘贴 cURL 发送",
                "Build HTTP request or paste cURL",
            ),
            || false,
            move || begin_new_request(compose, selected),
        ))
        .child(onboarding_tile(
            false,
            Glyph::Download,
            tr("导入规则 / 会话", "Import Rules / Sessions"),
            import_sub,
            || false,
            move || {
                #[cfg(not(target_arch = "wasm32"))]
                prompt_import_migration(import_ctrl.clone(), import_profiles);
                #[cfg(target_arch = "wasm32")]
                {
                    web_profiles.import_open.set(true);
                    web_profiles.preset_panel_open.set(true);
                }
            },
        ));

    let sample_tile = onboarding_tile(
        false,
        Glyph::List,
        tr("加载示例流量", "Load Sample Traffic"),
        tr(
            "导入内置演示会话，无需配置代理即可体验详情、规则与图表",
            "Import demo flows to try inspector, rules & diagrams without proxy setup",
        ),
        || false,
        move || {
            load_sample_traffic(&sample_ctrl, ui_lang(langs));
        },
    );

    let section = view().w_full().flex_col().gap_2p5().child(
        capture_section_wrapper("调试与更多", "Tools & More", workflow_grid).child(sample_tile),
    );

    #[cfg(not(target_arch = "wasm32"))]
    let section = section.child(onboarding_more_connection_disclosure(props));
    section
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn onboarding_more_connection_disclosure(props: &OnboardingProps) -> impl IntoElement {
    let more_open = signal(props.use_system_proxy.get_untracked());
    let strip_props = props.clone();
    collapsible()
        .w_full()
        .flex_col()
        .open(move || more_open.get())
        .reveal(true)
        .content(
            view()
                .w_full()
                .pt_2()
                .child(onboarding_utility_strip(strip_props)),
        )
        .child(
            button()
                .self_start()
                .h(px(ControlSize::Xs.height()))
                .px_1p5()
                .rounded(px(RADIUS_SM))
                .flex_row()
                .items_center()
                .gap_1()
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(tr_opt("更多连接方式", "More connection options"))
                .on_press(move |_: &()| more_open.update(|v| *v = !*v))
                .child(ui_rotating_chevron(
                    10.0,
                    move || more_open.get(),
                    || color(fg_muted()),
                ))
                .child(
                    text(tr("更多连接方式", "More connection options"))
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg_muted()),
                ),
        )
}

#[cfg(not(target_arch = "wasm32"))]
fn onboarding_utility_strip(props: OnboardingProps) -> impl IntoElement {
    let sys_proxy_on = props.use_system_proxy;
    let toggle_sys = Rc::clone(&props.toggle_system_proxy);
    let env_ctrl = props.controls.clone();
    let langs = ui_langs();

    let strip = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(onboarding_utility_chip(
            Glyph::Shield,
            move || -> SharedString {
                let lang = ui_lang(langs);
                let st = if sys_proxy_on.get() {
                    t(lang, "开", "On")
                } else {
                    t(lang, "关", "Off")
                };
                format!("{} · {st}", t(lang, "系统代理", "System Proxy")).into()
            },
            move || sys_proxy_on.get(),
            move || toggle_sys.as_ref()(),
        ));

    #[cfg(target_os = "macos")]
    let strip = {
        let sim_ctrl = props.controls.clone();
        strip.child(onboarding_utility_chip(
            Glyph::Badge,
            tr("iOS 模拟器", "iOS Simulator"),
            || false,
            move || install_ca_ios_sim(sim_ctrl.clone()),
        ))
    };

    strip.child(onboarding_utility_chip(
        Glyph::DeviceDesktop,
        tr("复制代理环境", "Copy Proxy Env"),
        || false,
        move || copy_proxy_env(&env_ctrl),
    ))
}

fn surface_palette(
    active: bool,
    rest_bg: AdaptiveColor,
    rest_border: AdaptiveColor,
) -> (
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
) {
    if active {
        (
            accent_blue_border(),
            accent_blue_soft(),
            accent_blue_soft_hover(),
            accent_blue_border(),
            accent_blue_soft_hover(),
        )
    } else {
        (
            rest_border,
            rest_bg,
            bg_control(),
            border_control(),
            bg_control_active(),
        )
    }
}

fn interactive_surface_button(
    rest_bg: AdaptiveColor,
    rest_border: AdaptiveColor,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    nsh_base::button()
        .selected(active)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .border_1()
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .border_color(move || surface_palette(active(), rest_bg, rest_border).0)
        .bg(move || surface_palette(active(), rest_bg, rest_border).1)
        .hover(move |s| {
            s.bg(move || surface_palette(active(), rest_bg, rest_border).2)
                .border_color(move || surface_palette(active(), rest_bg, rest_border).3)
        })
        .active(move |s| {
            s.scale(move || if reduce_motion() { 1.0_f32 } else { 0.985_f32 })
                .bg(move || surface_palette(active(), rest_bg, rest_border).4)
        })
        .focus_visible(apply_focus_ring)
}

fn onboarding_tile(
    primary: bool,
    icon: Glyph,
    title: impl IntoReactive<SharedString>,
    subtitle: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let icon_well = if primary {
        view()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(RADIUS_MD))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    accent_blue_soft_hover()
                } else {
                    bg_control()
                }
            })
            .child(glyph_px(
                16.0,
                move || icon,
                move || {
                    color(if active() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    })
                },
            ))
    } else {
        view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(glyph_px(14.0, move || icon, || color(fg_muted())))
    };
    let (rest_bg, px_pad, py_pad, gap_sz, radius) = if primary {
        (bg_card(), 14.0, 12.0, 12.0, RADIUS_LG)
    } else {
        (bg_canvas(), 12.0, 10.0, 10.0, RADIUS_MD)
    };
    interactive_surface_button(rest_bg, border_strong(), active, on_press)
        .w_full()
        .min_w(px(0.0))
        .px(px(px_pad))
        .py(px(py_pad))
        .gap(px(gap_sz))
        .rounded(px(radius))
        .child(icon_well)
        .child(onboarding_card_labels(title, subtitle, active))
}

fn onboarding_card_labels(
    title: impl IntoReactive<SharedString>,
    subtitle: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap_0p5()
        .child(
            text(title)
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_MD))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active() {
                        accent_blue_text()
                    } else {
                        fg_primary()
                    }
                }),
        )
        .child(
            text(subtitle)
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
}

#[cfg(not(target_arch = "wasm32"))]
fn onboarding_utility_chip(
    icon: Glyph,
    label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    interactive_surface_button(bg_card(), border_control(), active, on_press)
        .h(px(CONTROL_H))
        .px_2p5()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .child(glyph_px(
            12.0,
            move || icon,
            move || {
                color(if active() {
                    accent_blue_text()
                } else {
                    fg_muted()
                })
            },
        ))
        .child(
            text(label)
                .number_of_lines(1)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}

fn onboarding_footer_hint() -> impl IntoElement {
    #[cfg(target_os = "macos")]
    let tip = tr(
        "提示：支持直接拖拽 .har / .chlsj / Whistle .txt / Charles .xml / .toml 到窗口导入；⌘⇧P 打开命令面板。",
        "Tip: Drop .har, .chlsj, Whistle .txt, Charles .xml, or .toml files to import; press ⌘⇧P for Command Palette.",
    );
    #[cfg(not(target_os = "macos"))]
    let tip = tr(
        "提示：支持直接拖拽 .har / .chlsj / Whistle .txt / Charles .xml / .toml 到窗口导入；Ctrl+Shift+P 打开命令面板。",
        "Tip: Drop .har, .chlsj, Whistle .txt, Charles .xml, or .toml files to import; press Ctrl+Shift+P for Command Palette.",
    );

    view()
        .w_full()
        .pt_3()
        .border_t_1()
        .border_t_color(border_subtle())
        .child(text(tip).text_size(px(TEXT_XS)).text_color(fg_muted()))
}
