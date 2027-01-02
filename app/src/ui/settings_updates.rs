//! Settings Updates tab: version, software update controls, optional mirror fallback, and About & Legal links.

#[allow(unused_imports)]
use super::*;

const LEGAL_LINKS: [(Glyph, &str, &str, &str, &str); 4] = [
    (
        Glyph::Globe,
        "官网",
        "Website",
        "https://zniff.dev",
        "legal-link-website",
    ),
    (
        Glyph::List,
        "文档",
        "Documentation",
        "https://zniff.dev/docs",
        "legal-link-docs",
    ),
    (
        Glyph::Shield,
        "隐私政策",
        "Privacy Policy",
        "https://zniff.dev/privacy",
        "legal-link-privacy",
    ),
    (
        Glyph::Info,
        "服务条款 / EULA",
        "Terms / EULA",
        "https://zniff.dev/terms",
        "legal-link-terms",
    ),
];

/// Renders the `Updates` settings section (extracted cleanly from `settings_window.rs`).
pub(crate) fn settings_updates_tab(props: SettingsWindowProps) -> impl IntoElement {
    let controls = props.controls;
    let mirror_sig = props.profiles.update_mirror_url;
    let root = view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(version_card(props.profiles))
        .child(maintenance_warning_banner(
            props.profiles.license,
            props.profiles.commercial_enabled,
        ));
    let root = desktop_child!(
        root,
        settings_card(
            "软件更新",
            "Software Update",
            update_menu_section(None, props.update_state, controls.clone()),
        )
    );
    root.child(update_mirror_card(mirror_sig, controls.clone()))
        .child(about_and_legal_card(controls))
}

fn maintenance_warning_banner(
    license_sig: Signal<license::LicenseSummary>,
    commercial_enabled: Signal<bool>,
) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || {
            commercial_enabled.get()
                && license_sig.with(|s| s.maintenance_expired_for_version.is_some())
        },
        move || {
            let text_rx = move || -> SharedString {
                let ver = license_sig
                    .with(|s| s.maintenance_expired_for_version.clone())
                    .unwrap_or_default();
                match ui_lang(langs) {
                    Lang::Zh => format!(
                        "当前许可证的更新维护期早于 v{ver} 发布日期；请先续期更新或购买新许可证后再升级，当前版本与已激活授权仍可正常使用。"
                    ),
                    Lang::En => format!(
                        "Your license update maintenance expired before v{ver} was released. Renew maintenance before upgrading; your current version remains active."
                    ),
                }
                .into()
            };
            view()
                .test_id("settings-updates-maintenance-banner")
                .w_full()
                .p_2p5()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(status_warn_fg())
                .bg(status_warn_bg())
                .flex_row()
                .items_center()
                .gap_2()
                .child(glyph_px(13.0, || Glyph::Alert, || color(status_warn_fg())))
                .child(ui_xs(text_rx).flex_1().text_color(status_warn_fg()))
        },
    )
}

fn version_card(profiles: ProfileSignals) -> impl IntoElement {
    settings_card(
        "当前版本",
        "Version",
        view()
            .w_full()
            .px_2p5()
            .py_1()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                mono(format!("zniff v{}", env!("CARGO_PKG_VERSION")))
                    .text_size(px(TEXT_MD))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_primary()),
            )
            .child(ui_pill_button(
                tr("关于 zniff", "About zniff"),
                || false,
                move || {
                    profiles.about_open.set(true);
                    #[cfg(not(target_arch = "wasm32"))]
                    nsh_core::element::desktop::main_window().focus();
                    #[cfg(target_arch = "wasm32")]
                    profiles.settings_open.set(false);
                },
            )),
    )
}

/// Single state-transition helper saving or clearing the normalized updater mirror URL.
fn apply_update_mirror_change(
    controls: &Controls,
    mirror_sig: Signal<String>,
    draft: Signal<String>,
    err_sig: Signal<Option<(&'static str, &'static str)>>,
    normalized: &str,
) {
    let stored = normalized.to_string();
    mirror_sig.set(stored.clone());
    draft.set(stored.clone());
    err_sig.set(None);
    lock_set(&controls.update_mirror_url, stored.clone());
    save_config_or_notify(controls, PrefName::UpdateMirror, move |cfg| {
        cfg.update_mirror_url = stored;
    });
}

fn save_update_mirror_draft(
    controls: &Controls,
    mirror_sig: Signal<String>,
    draft: Signal<String>,
    err_sig: Signal<Option<(&'static str, &'static str)>>,
) {
    let raw = draft.get_untracked();
    match config::normalize_update_mirror_url(&raw) {
        Ok(normalized) => {
            apply_update_mirror_change(controls, mirror_sig, draft, err_sig, &normalized);
        }
        Err(_) => {
            err_sig.set(Some((
                "镜像地址无效：请使用 https://…（仅本机回环测试允许 http://）",
                "Invalid mirror URL: use https://… (http:// is allowed only for loopback)",
            )));
        }
    }
}

fn update_mirror_card(mirror_sig: Signal<String>, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let draft = signal(mirror_sig.get_untracked());
    sync_draft_from_source(mirror_sig, draft);
    let err_sig = signal(None::<(&'static str, &'static str)>);
    let submit_ctrl = controls.clone();
    let save_ctrl = controls.clone();
    let clear_ctrl = controls;

    let input = ui_text_input(
        move || draft.get(),
        tr("更新镜像源（可选）", "Update Mirror URL (Optional)"),
        "https://...",
        move |next| {
            draft.set(next.to_string());
            if err_sig.with_untracked(Option::is_some) {
                err_sig.set(None);
            }
        },
    )
    .test_id("settings-update-mirror-input")
    .h(move || scaled_px(30.0))
    .focus(move |s| {
        s.border_color(move || {
            if err_sig.with(Option::is_some) {
                status_err_fg()
            } else {
                accent_blue()
            }
        })
    })
    .on_submit(move |_: &str| {
        save_update_mirror_draft(&submit_ctrl, mirror_sig, draft, err_sig);
    });

    let actions = mirror_actions_row(save_ctrl, clear_ctrl, mirror_sig, draft, err_sig);

    let err_line = when(
        move || err_sig.with(Option::is_some),
        move || {
            text(move || {
                err_sig
                    .get()
                    .map(|(zh, en)| SharedString::from(t(ui_lang(langs), zh, en)))
                    .unwrap_or_default()
            })
            .test_id("settings-update-mirror-error")
            .px_1()
            .text_size(px(TEXT_XS))
            .text_color(status_err_fg())
        },
    );

    settings_card(
        "更新镜像源（可选）",
        "Update Mirror URL (Optional)",
        view()
            .w_full()
            .gap_1p5()
            .flex_col()
            .child(
                ui_xs(tr(
                    "检查更新与下载失败时，将在镜像之后自动回退至 GitHub 官方发布（仍强制校验 SHA256SUMS）。",
                    "Checked and downloaded before falling back to GitHub Releases; SHA256SUMS is always enforced.",
                ))
                .text_color(fg_muted()),
            )
            .child(input)
            .child(err_line)
            .child(actions),
    )
}

fn mirror_actions_row(
    save_ctrl: Arc<Controls>,
    clear_ctrl: Arc<Controls>,
    mirror_sig: Signal<String>,
    draft: Signal<String>,
    err_sig: Signal<Option<(&'static str, &'static str)>>,
) -> impl IntoElement {
    ui_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(update_mirror_env_hint(mirror_sig))
        .child(
            ui_row()
                .items_center()
                .gap_1p5()
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Sm)
                        .test_id("settings-update-mirror-clear")
                        .disabled(move || {
                            draft.get().trim().is_empty() && mirror_sig.get().trim().is_empty()
                        })
                        .on_press(move || {
                            apply_update_mirror_change(&clear_ctrl, mirror_sig, draft, err_sig, "");
                        })
                        .child(
                            compact_control_text(tr("清空", "Clear"), TEXT_XS)
                                .text_color(fg_secondary()),
                        ),
                )
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Sm)
                        .test_id("settings-update-mirror-save")
                        .disabled(move || {
                            draft.get().trim() == mirror_sig.get().trim()
                                && err_sig.with(Option::is_none)
                        })
                        .on_press(move || {
                            save_update_mirror_draft(&save_ctrl, mirror_sig, draft, err_sig);
                        })
                        .child(
                            compact_control_text(tr("保存", "Save"), TEXT_XS)
                                .text_color(fg_on_accent()),
                        ),
                ),
        )
}

fn update_mirror_env_hint(mirror_sig: Signal<String>) -> View {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mirror_sig;
        let has_env = std::env::var(config::UPDATE_MIRROR_ENV)
            .ok()
            .and_then(|v| config::normalize_update_mirror_url(&v).ok())
            .is_some_and(|v| !v.is_empty());
        if has_env {
            return view().flex_1().min_w(px(0.0)).child(
                ui_muted_xs(tr(
                    "已由环境变量 ZNIFF_UPDATE_MIRROR 接管",
                    "Overridden by ZNIFF_UPDATE_MIRROR env var",
                ))
                .number_of_lines(1),
            );
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = mirror_sig;
    view().flex_1().min_w(px(0.0))
}

fn about_and_legal_card(controls: Arc<Controls>) -> impl IntoElement {
    let mut col = ui_col().w_full().gap_1();
    for (glyph, zh, en, url, test_id) in LEGAL_LINKS {
        let open_ctrl = controls.clone();
        let row = link()
            .href(url)
            .open_with(LinkOpenWith::App)
            .test_id(test_id)
            .on_open(move |_: &SharedString| open_about_link(open_ctrl.clone(), url))
            .w_full()
            .min_h(move || scaled_px(ControlSize::Sm.height()))
            .px_2p5()
            .py_1p5()
            .gap_2()
            .flex_row()
            .items_center()
            .justify_between()
            .rounded(px(RADIUS_MD))
            .hover(|s| s.bg(bg_control_hover()))
            .active(|s| s.bg(bg_control_active()))
            .transition_colors()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .focus_visible(apply_focus_ring)
            .child(
                ui_row()
                    .items_center()
                    .gap_2()
                    .child(glyph_px(13.0, move || glyph, || color(fg_muted())))
                    .child(control_text(tr(zh, en)).text_color(fg_primary())),
            )
            .child(
                ui_row()
                    .items_center()
                    .gap_1p5()
                    .child(ui_mono_xs(url).text_color(fg_muted()))
                    .child(glyph_px(11.0, || Glyph::ChevronRight, || color(fg_muted()))),
            );
        col = col.child(row);
    }

    settings_card("关于与法务信息", "About & Legal", col)
}
