#[allow(unused_imports)]
use super::*;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const GIT_SHA: &str = env!("ZNIFF_GIT_SHA");
const BUILD_YEAR: &str = env!("ZNIFF_BUILD_YEAR");
const ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

const GITHUB_URL: &str = "https://github.com/vicanso/zniff";
const DOCS_URL: &str = "https://github.com/vicanso/zniff#readme";
const ISSUES_URL: &str = "https://github.com/vicanso/zniff/issues";

#[cfg(not(target_arch = "wasm32"))]
static GPU_INFO: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg_attr(
    any(target_arch = "wasm32", not(target_os = "macos")),
    allow(dead_code)
)]
pub(crate) fn parse_macos_gpu_info(info: &str) -> Option<String> {
    info.lines()
        .filter_map(|l| l.trim().strip_prefix("Chipset Model:"))
        .map(str::trim)
        .find(|m| !m.is_empty())
        .map(str::to_string)
}

#[cfg_attr(
    any(target_arch = "wasm32", not(target_os = "windows")),
    allow(dead_code)
)]
pub(crate) fn parse_windows_gpu_info(info: &str) -> Option<String> {
    info.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.eq_ignore_ascii_case("Name"))
        .map(str::to_string)
}

#[cfg_attr(
    any(target_arch = "wasm32", not(target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn parse_linux_gpu_info(info: &str) -> Option<String> {
    let trimmed = info.trim();
    let name = trimmed.rsplit(": ").next().unwrap_or(trimmed).trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn probe_basic_gpu_info() -> &'static str {
    GPU_INFO
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            if let Ok(out) = std::process::Command::new("system_profiler")
                .arg("SPDisplaysDataType")
                .output()
                && let Some(m) = parse_macos_gpu_info(&String::from_utf8_lossy(&out.stdout))
            {
                return m;
            }
            #[cfg(target_os = "windows")]
            if let Ok(out) = crate::background_command("wmic")
                .args(["path", "win32_VideoController", "get", "name"])
                .output()
                && let Some(n) = parse_windows_gpu_info(&String::from_utf8_lossy(&out.stdout))
            {
                return n;
            }
            #[cfg(target_os = "linux")]
            if let Ok(out) = std::process::Command::new("sh")
                .args(["-c", "lspci | grep -i vga"])
                .output()
                && let Some(n) = parse_linux_gpu_info(&String::from_utf8_lossy(&out.stdout))
            {
                return n;
            }
            "Unknown GPU".to_string()
        })
        .as_str()
}

#[cfg(not(target_arch = "wasm32"))]
fn get_basic_gpu_info() -> &'static str {
    GPU_INFO.get().map_or("—", String::as_str)
}

#[cfg(target_arch = "wasm32")]
fn get_basic_gpu_info() -> &'static str {
    "Browser Web"
}

pub(crate) fn copyright_notice(build_year: &str) -> String {
    let years = if build_year == "2026" || build_year.is_empty() {
        "2026".to_string()
    } else {
        format!("2026 - {build_year}")
    };
    format!("© {years} Tree xie. All rights reserved.")
}

fn renderer_label() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        "NSH Web (Wasm)"
    } else {
        "NSH Desktop"
    }
}

fn system_info_rows(lang: Lang) -> Vec<(&'static str, String)> {
    let win = window();
    let ratio = pixel_ratio();
    let theme = if dark() {
        t(lang, "深色（Dark）", "Dark")
    } else {
        t(lang, "浅色（Light）", "Light")
    };
    let (os_major, os_minor) = os_version();
    let os_line = if os_major > 0 {
        format!("{} {os_major}.{os_minor}", platform_name())
    } else {
        platform_name().to_string()
    };
    let loc = locale().to_string();
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut rows = vec![
        ("Version", format!("v{APP_VERSION}")),
        ("Git SHA", GIT_SHA.to_string()),
        ("Renderer", renderer_label().to_string()),
        ("OS", os_line),
        ("Arch", std::env::consts::ARCH.to_string()),
        ("GPU", get_basic_gpu_info().to_string()),
        (
            "Window",
            format!("{:.0}×{:.0} @ {ratio:.2}x", win.width.0, win.height.0),
        ),
        ("Theme", theme.to_string()),
        (
            "Locale",
            if loc.is_empty() {
                "unknown".to_string()
            } else {
                loc
            },
        ),
    ];
    #[cfg(not(target_arch = "wasm32"))]
    rows.push(("Data Dir", ca::data_dir().display().to_string()));
    rows
}

pub(crate) fn format_system_info_text(lang: Lang) -> String {
    system_info_rows(lang)
        .into_iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn open_about_link(controls: Arc<Controls>, url: &'static str) {
    spawn(async move {
        if !open_url(url).await {
            set_clipboard(url);
            set_status(&controls, StatusMsg::CopiedUrl);
        }
    });
}

pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | (chunk.get(2).copied().unwrap_or(0) as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub(crate) fn about_logo_uri() -> String {
    static LOGO_URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LOGO_URI
        .get_or_init(|| format!("data:image/png;base64,{}", encode_base64(ICON_PNG)))
        .clone()
}

pub(crate) fn about_link_chip(
    glyph: Glyph,
    label: impl IntoReactive<SharedString>,
    url: &'static str,
    controls: Arc<Controls>,
) -> impl IntoElement {
    link()
        .href(url)
        .open_with(LinkOpenWith::App)
        .on_open(move |_: &SharedString| open_about_link(controls.clone(), url))
        .h(px(ControlSize::Sm.height()))
        .px_2p5()
        .gap_1p5()
        .flex_row()
        .items_center()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_control())
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .ease_out()
        .focus_visible(apply_focus_ring)
        .child(glyph_px(12.0, move || glyph, || color(fg_muted())))
        .child(control_text(label).text_color(fg_primary()))
}

#[cfg(target_os = "macos")]
pub(crate) fn install_macos_application_menu(
    about_open: Signal<bool>,
    settings_open: Signal<bool>,
    main_win: Signal<Option<nsh_core::element::desktop::WindowRef>>,
    main_open: Signal<bool>,
) {
    use nsh_core::desktop::MenuRole;
    use nsh_core::element::desktop::{MenuItem, set_application_menu};

    let langs = ui_langs();
    effect(move || {
        let lang = ui_lang(langs);
        let edit_roles = [
            MenuRole::Undo,
            MenuRole::Redo,
            MenuRole::Cut,
            MenuRole::Copy,
            MenuRole::Paste,
            MenuRole::SelectAll,
        ];
        let mut edit = vec![
            MenuItem::role(edit_roles[0]),
            MenuItem::role(edit_roles[1]),
            MenuItem::separator(),
        ];
        edit.extend(edit_roles[2..].iter().copied().map(MenuItem::role));
        set_application_menu(vec![
            MenuItem::submenu(
                "zniff",
                [
                    MenuItem::new(t(lang, "关于 zniff", "About zniff")).on_select(move || {
                        about_open.set(true);
                        reveal_main_window(main_win, main_open);
                    }),
                    MenuItem::new(t(lang, "设置…", "Settings…"))
                        .shortcut("cmd+,")
                        .on_select(move || {
                            settings_open.set(true);
                            reveal_main_window(main_win, main_open);
                        }),
                    MenuItem::separator(),
                    MenuItem::role(MenuRole::Hide),
                    MenuItem::role(MenuRole::HideOthers),
                    MenuItem::role(MenuRole::ShowAll),
                    MenuItem::separator(),
                    MenuItem::role(MenuRole::Quit),
                ],
            ),
            MenuItem::submenu(t(lang, "编辑", "Edit"), edit),
            MenuItem::submenu(
                t(lang, "窗口", "Window"),
                [
                    MenuItem::role(MenuRole::Minimize),
                    MenuItem::role(MenuRole::Zoom),
                    MenuItem::role(MenuRole::ToggleFullScreen),
                    MenuItem::separator(),
                    MenuItem::role(MenuRole::Close),
                ],
            ),
        ]);
    });
}

pub(crate) fn update_banner_visuals(
    st: &UpdateState,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, Glyph) {
    if matches!(st.phase, UpdatePhase::Checking) {
        return (bg_code(), border_subtle(), fg_secondary(), Glyph::Download);
    }
    match &st.last_check {
        Some(UpdateCheckNotice::UpToDate(_)) => {
            (status_ok_bg(), status_ok_fg(), status_ok_fg(), Glyph::Check)
        }
        Some(UpdateCheckNotice::Available(_)) => (
            accent_blue_soft(),
            accent_blue_border(),
            accent_blue_text(),
            Glyph::Download,
        ),
        Some(UpdateCheckNotice::Failed(_)) => (
            status_warn_bg(),
            status_warn_fg(),
            status_warn_fg(),
            Glyph::Alert,
        ),
        None => (bg_code(), border_subtle(), fg_secondary(), Glyph::Download),
    }
}

fn about_hero_section() -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_3p5()
        .child(
            view()
                .w(px(64.0))
                .h(px(64.0))
                .flex_shrink_0()
                .rounded(px(RADIUS_LG))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_control())
                .overflow_hidden()
                .child(
                    image(about_logo_uri())
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Contain),
                ),
        )
        .child(
            view()
                .flex_1()
                .gap_1()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            text("zniff")
                                .text_size(px(18.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(fg_primary()),
                        )
                        .child(
                            ui_badge(format!("v{APP_VERSION}"), BadgeTone::Accent)
                                .border_1()
                                .border_color(accent_blue_border()),
                        )
                        .child(
                            ui_badge(format!("@{GIT_SHA}"), BadgeTone::Neutral)
                                .border_1()
                                .border_color(border_subtle()),
                        ),
                )
                .child(
                    text(tr(
                        "轻量级桌面与 Web HTTP(S) 抓包调试工具",
                        "Lightweight desktop & web HTTP(S) traffic inspector",
                    ))
                    .text_size(px(TEXT_MD))
                    .text_color(fg_secondary()),
                )
                .child(
                    view()
                        .pt_0p5()
                        .flex_row()
                        .flex_wrap()
                        .gap_1p5()
                        .child(ui_badge(
                            format!("Rust & {}", renderer_label()),
                            BadgeTone::Neutral,
                        ))
                        .child(ui_badge("Apache License 2.0", BadgeTone::Neutral)),
                ),
        )
}

#[cfg(not(target_arch = "wasm32"))]
fn update_notice_text(cur: UpdateState, lang: Lang) -> String {
    if matches!(cur.phase, UpdatePhase::Checking) {
        return StatusMsg::UpdateChecking.text(lang);
    }
    match cur.last_check {
        Some(UpdateCheckNotice::UpToDate(v)) => StatusMsg::UpdateUpToDate(v).text(lang),
        Some(UpdateCheckNotice::Available(v)) => match lang {
            Lang::Zh => format!("发现新版本 {v}"),
            Lang::En => format!("New version {v} available"),
        },
        Some(UpdateCheckNotice::Failed(err)) => StatusMsg::UpdateCheckFailed(err).text(lang),
        None => String::new(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn about_update_banner(
    profiles: ProfileSignals,
    update_state: Signal<UpdateState>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || {
            let st = update_state.get();
            matches!(st.phase, UpdatePhase::Checking) || st.last_check.is_some()
        },
        move || {
            let controls_up = controls.clone();
            let visuals = move || update_banner_visuals(&update_state.get());
            view()
                .w_full()
                .px_3()
                .py_2()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(move || visuals().1)
                .bg(move || visuals().0)
                .transition_colors()
                .duration(MOTION_INSTANT_MS)
                .ease_out()
                .flex_row()
                .items_center()
                .gap_2()
                .child(glyph_px(
                    14.0,
                    move || visuals().3,
                    move || color(visuals().2),
                ))
                .child(
                    text(move || update_notice_text(update_state.get(), ui_lang(langs)))
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(2)
                        .text_size(px(TEXT_SM))
                        .text_color(move || visuals().2),
                )
                .child(when(
                    move || {
                        matches!(
                            update_state.get().last_check,
                            Some(UpdateCheckNotice::Available(_))
                        )
                    },
                    move || {
                        let controls_go = controls_up.clone();
                        ui_button(ButtonVariant::Primary, ControlSize::Xs)
                            .h(px(24.0))
                            .px_2p5()
                            .accessibility_label(tr_opt("升级", "Upgrade"))
                            .on_press(move || {
                                if let Some(UpdateCheckNotice::Available(ver)) =
                                    update_state.get().last_check
                                {
                                    profiles.about_open.set(false);
                                    start_upgrade(controls_go.clone(), ver);
                                }
                            })
                            .child(
                                compact_control_text(tr("升级", "Upgrade"), TEXT_XS)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg_on_accent()),
                            )
                    },
                ))
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn start_gpu_probe_polling(about_open: Signal<bool>, gpu_label: Signal<String>) {
    let gpu_poll = stored(None::<Spawned<()>>);
    effect(move || {
        if !about_open.get() {
            gpu_poll.replace(None);
            return;
        }
        if let Some(ready) = GPU_INFO.get().map(String::as_str) {
            gpu_label.set(ready.to_string());
            gpu_poll.replace(None);
            return;
        }
        std::thread::spawn(|| {
            let _ = probe_basic_gpu_info();
        });
        gpu_poll.replace(Some(set_interval(Duration::from_millis(40), move || {
            if let Some(ready) = GPU_INFO.get().map(String::as_str) {
                gpu_label.set(ready.to_string());
                gpu_poll.replace(None);
            }
        })));
    });
}

fn about_system_card(lang: Lang, gpu_label: Signal<String>, controls_copy: Arc<Controls>) -> View {
    let langs = ui_langs();
    let sys_header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .child(ui_group_label(tr("系统与运行环境", "System & Runtime")))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .h(px(24.0))
                .accessibility_label(tr_opt("复制环境信息", "Copy System Info"))
                .on_press(move || {
                    set_clipboard(format_system_info_text(ui_lang(langs)));
                    set_status(&controls_copy, StatusMsg::CopiedSystemInfo);
                })
                .child(
                    compact_control_text(tr("复制环境信息", "Copy System Info"), TEXT_XS)
                        .text_color(fg_primary()),
                ),
        );
    let rows_list =
        system_info_rows(lang)
            .into_iter()
            .fold(view().w_full().gap_1(), |col, (key, val)| {
                let is_gpu = key == "GPU";
                col.child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_baseline()
                        .gap_2()
                        .child(
                            text(key)
                                .w(px(76.0))
                                .flex_shrink_0()
                                .text_size(px(TEXT_XS))
                                .text_color(fg_muted()),
                        )
                        .child(ui_selectable_text(
                            mono(move || {
                                if is_gpu {
                                    SharedString::from(gpu_label.get())
                                } else {
                                    SharedString::from(val.clone())
                                }
                            })
                            .flex_1()
                            .text_size(px(TEXT_XS))
                            .text_color(fg_primary()),
                        )),
                )
            });
    ui_card()
        .bg(bg_code())
        .gap_2()
        .child(sys_header)
        .child(rows_list)
}

fn about_modal_footer(
    profiles: ProfileSignals,
    update_state: Signal<UpdateState>,
    controls_footer: &Arc<Controls>,
) -> AnyElement {
    #[cfg(not(target_arch = "wasm32"))]
    let (langs, controls_check) = (ui_langs(), controls_footer.clone());
    #[cfg(target_arch = "wasm32")]
    let _ = (update_state, controls_footer);
    let actions = view().flex_row().items_center().gap_2();
    #[cfg(not(target_arch = "wasm32"))]
    let actions = actions.child(
        ui_button(ButtonVariant::Outline, ControlSize::Sm)
            .bg(bg_control())
            .disabled(move || update_state.get().is_busy())
            .disabled_style(|s| s.opacity(0.55))
            .accessibility_label(tr_opt("检查更新", "Check for Updates"))
            .on_press(move || check_update_manual(controls_check.clone()))
            .child(
                control_text(move || -> SharedString {
                    let lang = ui_lang(langs);
                    if matches!(update_state.get().phase, UpdatePhase::Checking) {
                        t(lang, "检查中…", "Checking…").into()
                    } else {
                        t(lang, "检查更新", "Check for Updates").into()
                    }
                })
                .text_color(fg_primary()),
            ),
    );
    let actions = actions.child(
        ui_button(ButtonVariant::Secondary, ControlSize::Sm)
            .px_3p5()
            .border_color(accent_blue_border())
            .bg(accent_blue_soft())
            .hover(|s| s.bg(accent_blue_soft_hover()))
            .accessibility_label(tr_opt("关闭", "Close"))
            .on_press(move || profiles.about_open.set(false))
            .child(control_text(tr("关闭", "Close")).text_color(accent_blue_text())),
    );
    ui_modal_footer(None, actions).py_3().into_element()
}

fn about_links_row(controls: &Arc<Controls>) -> View {
    const LINKS: [(Glyph, &str, &str, &str); 3] = [
        (Glyph::ChevronRight, "GitHub", "GitHub", GITHUB_URL),
        (Glyph::List, "文档", "Documentation", DOCS_URL),
        (Glyph::Alert, "反馈问题", "Report Issue", ISSUES_URL),
    ];
    LINKS.into_iter().fold(
        view().w_full().flex_row().flex_wrap().gap_2(),
        |row, (glyph, zh, en, url)| {
            row.child(about_link_chip(glyph, tr(zh, en), url, controls.clone()))
        },
    )
}

/// Modal dialog displaying zniff branding, build metadata, project links, and runtime environment info.
pub(crate) fn about_modal(
    profiles: ProfileSignals,
    update_state: Signal<UpdateState>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    #[cfg(target_arch = "wasm32")]
    let _ = update_state;
    let gpu_label = signal(get_basic_gpu_info().to_string());
    #[cfg(not(target_arch = "wasm32"))]
    start_gpu_probe_polling(profiles.about_open, gpu_label);

    let controls_body = controls.clone();
    let controls_footer = controls;
    ui_modal(
        move || profiles.about_open.get(),
        tr_opt("关于 zniff", "About zniff"),
        move || profiles.about_open.set(false),
    )
    .width(340.0, 520.0)
    .header(move || {
        ui_modal_icon_header(
            Glyph::Badge,
            tr("关于 zniff", "About zniff"),
            None::<AnyElement>,
            move || profiles.about_open.set(false),
        )
        .bg(bg_card())
        .into_element()
    })
    .footer(move || about_modal_footer(profiles, update_state, &controls_footer))
    .render(move || {
        let langs = ui_langs();
        let body = view()
            .w_full()
            .p_4()
            .gap_3p5()
            .flex_col()
            .child(about_hero_section())
            .child(about_links_row(&controls_body))
            .child(about_system_card(
                ui_lang(langs),
                gpu_label,
                controls_body.clone(),
            ))
            .child(
                text(copyright_notice(BUILD_YEAR))
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
            );
        #[cfg(not(target_arch = "wasm32"))]
        let body = body.child(about_update_banner(
            profiles,
            update_state,
            controls_body.clone(),
        ));
        body.into_element()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_banner_visuals_reflect_all_phases() {
        let checking = UpdateState {
            phase: UpdatePhase::Checking,
            last_check: Some(UpdateCheckNotice::Failed("stale".into())),
            ..UpdateState::default()
        };
        assert_eq!(
            update_banner_visuals(&checking),
            (bg_code(), border_subtle(), fg_secondary(), Glyph::Download)
        );

        let up_to_date = UpdateState {
            phase: UpdatePhase::Idle,
            last_check: Some(UpdateCheckNotice::UpToDate("0.4.0".into())),
            ..UpdateState::default()
        };
        assert_eq!(
            update_banner_visuals(&up_to_date),
            (status_ok_bg(), status_ok_fg(), status_ok_fg(), Glyph::Check)
        );

        let available = UpdateState {
            phase: UpdatePhase::Idle,
            last_check: Some(UpdateCheckNotice::Available("0.5.0".into())),
            ..UpdateState::default()
        };
        assert_eq!(
            update_banner_visuals(&available),
            (
                accent_blue_soft(),
                accent_blue_border(),
                accent_blue_text(),
                Glyph::Download
            )
        );

        let failed = UpdateState {
            phase: UpdatePhase::Idle,
            last_check: Some(UpdateCheckNotice::Failed("timeout".into())),
            ..UpdateState::default()
        };
        assert_eq!(
            update_banner_visuals(&failed),
            (
                status_warn_bg(),
                status_warn_fg(),
                status_warn_fg(),
                Glyph::Alert
            )
        );
    }
}
