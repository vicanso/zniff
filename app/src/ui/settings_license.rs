//! Settings License tab: 14-day Pro trial banner, verified Ed25519 claims, and offline key activation.

#[allow(unused_imports)]
use super::*;

const PRICING_URL: &str = "https://zniff.dev/pricing";

/// Renders the `License` settings section (`14`-day trial, Pro claims, offline activation & deactivation).
pub(crate) fn settings_license_tab(props: SettingsWindowProps) -> impl IntoElement {
    let controls = props.controls;
    let profiles = props.profiles;
    let license_sig = profiles.license;
    let busy = signal(false);
    let claims_controls = controls.clone();

    view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(tier_status_card(license_sig))
        .child(dynamic(move || {
            let summary = license_sig.get();
            if summary.tier == license::LicenseTier::ProLicensed {
                summary.claims.as_ref().map(|claims| {
                    verified_claims_card(claims, &summary, claims_controls.clone(), profiles, busy)
                        .into_element()
                })
            } else {
                None
            }
        }))
        .child(activation_card(
            controls.clone(),
            profiles,
            license_sig,
            busy,
        ))
        .child(free_forever_card(controls))
}

fn tier_status_card(license_sig: Signal<license::LicenseSummary>) -> impl IntoElement {
    settings_card(
        "当前授权",
        "License Status",
        dynamic(move || {
            let summary = license_sig.get();
            let (badge, headline, detail) = tier_copy(&summary);
            let mut col = ui_col()
                .w_full()
                .gap_1p5()
                .child(
                    ui_row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            ui_sm_text(headline)
                                .tabular_nums()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_primary()),
                        )
                        .child(badge),
                )
                .child(ui_xs(detail).tabular_nums().text_color(fg_secondary()));
            if let Some(ver) = summary.maintenance_expired_for_version.as_deref() {
                col = col.child(maintenance_notice_strip(ver));
            }
            Some(col)
        }),
    )
}

fn tier_copy(summary: &license::LicenseSummary) -> (View, SharedString, SharedString) {
    let lang = ui_lang(ui_langs());
    match summary.tier {
        license::LicenseTier::ProLicensed => (
            ui_badge(t(lang, "Pro 已激活", "Pro Active"), BadgeTone::Ok)
                .test_id("settings-license-tier-badge"),
            SharedString::from(t(lang, "Pro 正式版已激活", "Pro License Active")),
            SharedString::from(t(
                lang,
                "已解锁规则引擎、断点调试、TSX 脚本、透明抓包、MCP 服务与高级导出。",
                "All Pro capabilities are unlocked: rules, breakpoints, scripts, transparent proxy, MCP, and exports.",
            )),
        ),
        license::LicenseTier::ProTrial => {
            let days = summary.trial_days_left.max(1);
            let end_date = if summary.trial_expires_at > 0 {
                license::format_unix_date_utc(summary.trial_expires_at)
            } else {
                String::new()
            };
            let badge_lbl = match lang {
                Lang::Zh => format!("试用 · 剩余 {days} 天"),
                Lang::En => format!("Trial · {days}d left"),
            };
            let head = match lang {
                Lang::Zh => format!("14 天全功能试用 · 剩余 {days} 天"),
                Lang::En => format!("14-day Pro Trial · {days} days left"),
            };
            let detail = if end_date.is_empty() {
                t(
                    lang,
                    "试用期间可使用全部 Pro 能力；到期后自动回退为基础免费版。",
                    "All Pro features are unlocked during your trial; core capture remains free afterward.",
                )
                .to_string()
            } else {
                match lang {
                    Lang::Zh => {
                        format!("试用期将于 {end_date}（UTC）结束；到期后核心抓包仍永久免费。")
                    }
                    Lang::En => format!(
                        "Trial ends on {end_date} (UTC); core capture stays free afterward."
                    ),
                }
            };
            (
                ui_badge(badge_lbl, BadgeTone::Accent).test_id("settings-license-tier-badge"),
                SharedString::from(head),
                SharedString::from(detail),
            )
        }
        license::LicenseTier::Free => (
            ui_badge(t(lang, "基础免费版", "Free Edition"), BadgeTone::Neutral)
                .test_id("settings-license-tier-badge"),
            SharedString::from(t(lang, "基础免费版", "Free Edition")),
            SharedString::from(t(
                lang,
                "14 天试用已结束。核心抓包、过滤、详情、CA、单条重放与 HAR 导出永久免费；输入 Pro 许可证可恢复全部高级功能。",
                "Your 14-day trial has ended. Core capture, filtering, inspection, CA, replay, and HAR remain free forever; enter a Pro key to unlock Pro features.",
            )),
        ),
    }
}

fn maintenance_notice_strip(ver: &str) -> impl IntoElement {
    let lang = ui_lang(ui_langs());
    let msg = match lang {
        Lang::Zh => format!(
            "当前许可证更新维护期早于 v{ver}；请先续期更新再升级，现有版本与授权仍可正常使用。"
        ),
        Lang::En => format!(
            "Update maintenance expired before v{ver}; renew before upgrading while keeping your current version."
        ),
    };
    view()
        .w_full()
        .mt_1()
        .px_2p5()
        .py_1p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(status_warn_fg())
        .bg(status_warn_bg())
        .flex_row()
        .items_center()
        .gap_2()
        .child(glyph_px(12.0, || Glyph::Alert, || color(status_warn_fg())))
        .child(ui_xs(msg).flex_1().text_color(status_warn_fg()))
}

fn verified_claims_card(
    claims: &license::LicenseClaims,
    summary: &license::LicenseSummary,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    busy: Signal<bool>,
) -> impl IntoElement {
    let lang = ui_lang(ui_langs());
    let plan_text = match claims.plan {
        license::LicensePlan::ProLifetime => t(lang, "Pro 买断版（永久使用）", "Pro Lifetime"),
        license::LicensePlan::ProSubscription => t(lang, "Pro 订阅版", "Pro Subscription"),
    };
    let seats_text = match lang {
        Lang::Zh => format!("{} 台设备", claims.seats),
        Lang::En => format!("{} seat(s)", claims.seats),
    };
    let updates_text = match summary.updates_until.or(claims.updates_until) {
        Some(ts) => license::format_unix_date_utc(ts),
        None => t(lang, "永久更新", "Lifetime updates").to_string(),
    };

    let mut body = ui_col()
        .w_full()
        .gap_1()
        .child(claim_row(
            tr("授权邮箱", "Licensed To"),
            claims.email.clone(),
            false,
        ))
        .child(claim_row(
            tr("许可证编号", "License ID"),
            claims.license_id.clone(),
            true,
        ))
        .child(claim_row(
            tr("授权方案", "Plan"),
            plan_text.to_string(),
            false,
        ))
        .child(claim_row(tr("授权席位", "Seats"), seats_text, true))
        .child(claim_row(
            tr("更新维护期", "Updates Until"),
            updates_text,
            true,
        ));

    if let Some(exp) = claims.expires_at {
        body = body.child(claim_row(
            tr("到期时间", "Expires At"),
            license::format_unix_date_utc(exp),
            true,
        ));
    }

    body = body.child(
        view()
            .w_full()
            .pt_1p5()
            .flex_row()
            .justify_end()
            .child(deactivate_button(controls, profiles, busy)),
    );

    settings_card("已验证授权信息", "Verified License", body)
}

fn claim_row(
    label: impl IntoReactive<SharedString>,
    value: String,
    tabular: bool,
) -> impl IntoElement {
    let val = if tabular {
        ui_mono_xs(value).tabular_nums().text_color(fg_primary())
    } else {
        ui_mono_xs(value).text_color(fg_primary())
    };
    ui_row()
        .w_full()
        .py_0p5()
        .items_center()
        .justify_between()
        .gap_2()
        .child(ui_xs(label).text_color(fg_muted()))
        .child(val)
}

fn deactivate_button(
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    busy: Signal<bool>,
) -> impl IntoElement {
    ui_timed_confirm_danger_button(
        ControlSize::Sm,
        tr("移除此设备许可证", "Deactivate"),
        tr("再次点击确认移除", "Confirm deactivate"),
        move || {
            #[cfg(not(target_arch = "wasm32"))]
            deactivate_license_native(&controls, profiles);
            #[cfg(target_arch = "wasm32")]
            deactivate_license_web(controls.clone(), profiles, busy);
        },
    )
    .test_id("settings-license-deactivate")
    .disabled(move || busy.get())
}

fn activation_card(
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    license_sig: Signal<license::LicenseSummary>,
    busy: Signal<bool>,
) -> impl IntoElement {
    let draft = signal(String::new());
    let err_sig = signal(None::<String>);
    let submit_ctrl = controls.clone();
    let press_ctrl = controls;

    let input = ui_text_input(
        move || draft.get(),
        tr("离线许可证密钥", "Offline License Key"),
        "ZNIFF1.eyJ...",
        move |next| {
            draft.set(next.to_string());
            if err_sig.with_untracked(Option::is_some) {
                err_sig.set(None);
            }
        },
    )
    .test_id("settings-license-key-input")
    .h(move || scaled_px(30.0))
    .on_submit(move |_: &str| {
        submit_license_activation(&submit_ctrl, profiles, draft, err_sig, busy);
    });

    let err_line = when(
        move || err_sig.with(Option::is_some) || license_sig.with(|s| s.invalid_error.is_some()),
        move || {
            text(move || {
                err_sig
                    .get()
                    .or_else(|| license_sig.with(|s| s.invalid_error.clone()))
                    .map(SharedString::from)
                    .unwrap_or_default()
            })
            .test_id("settings-license-error")
            .px_1()
            .text_size(px(TEXT_XS))
            .text_color(status_err_fg())
        },
    );

    let actions = ui_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            ui_xs(tr(
                "Ed25519 纯离线验签，激活过程不发送任何网络请求。",
                "Verified locally with Ed25519 — zero network calls.",
            ))
            .flex_1()
            .text_color(fg_muted()),
        )
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                .test_id("settings-license-activate")
                .disabled(move || busy.get() || draft.get().trim().is_empty())
                .on_press(move || {
                    submit_license_activation(&press_ctrl, profiles, draft, err_sig, busy);
                })
                .child(
                    compact_control_text(tr("激活", "Activate"), TEXT_XS)
                        .text_color(fg_on_accent()),
                ),
        );

    settings_card(
        "激活许可证",
        "Activate License",
        ui_col()
            .w_full()
            .gap_1p5()
            .child(input)
            .child(err_line)
            .child(actions),
    )
}

fn submit_license_activation(
    controls: &Arc<Controls>,
    profiles: ProfileSignals,
    draft: Signal<String>,
    err_sig: Signal<Option<String>>,
    busy: Signal<bool>,
) {
    let raw = draft.get_untracked();
    if raw.trim().is_empty() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = busy;
        match activate_license_native(controls, profiles, &raw) {
            Ok(_) => {
                draft.set(String::new());
                err_sig.set(None);
            }
            Err(msg) => err_sig.set(Some(msg)),
        }
    }
    #[cfg(target_arch = "wasm32")]
    activate_license_web(controls.clone(), profiles, raw, err_sig, draft, busy);
}

fn free_forever_card(controls: Arc<Controls>) -> impl IntoElement {
    let link_row = link()
        .href(PRICING_URL)
        .open_with(LinkOpenWith::App)
        .test_id("settings-license-buy-link")
        .on_open(move |_: &SharedString| open_about_link(controls.clone(), PRICING_URL))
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
                .child(glyph_px(
                    13.0,
                    || Glyph::Globe,
                    || color(accent_blue_text()),
                ))
                .child(
                    control_text(tr("购买 Pro 许可证", "Buy Pro License"))
                        .text_color(accent_blue_text()),
                ),
        )
        .child(
            ui_row()
                .items_center()
                .gap_1p5()
                .child(ui_mono_xs(PRICING_URL).text_color(fg_muted()))
                .child(glyph_px(11.0, || Glyph::ChevronRight, || color(fg_muted()))),
        );

    settings_card(
        "免费版与 Pro 对比",
        "Free vs Pro",
        ui_col()
            .w_full()
            .gap_1p5()
            .child(
                ui_xs(tr(
                    "永久免费：HTTP(S)/WebSocket 抓包、过滤语法、请求/响应详情、zniff CA 证书、单条重放与 HAR 导出。",
                    "Forever Free: HTTP(S)/WebSocket capture, filtering, detail inspection, zniff CA, single replay & HAR export.",
                ))
                .text_color(fg_secondary()),
            )
            .child(
                ui_xs(tr(
                    "Pro 专属：规则引擎与 Mock、断点调试、TSX 脚本工作区、按进程透明抓包、MCP 调试服务与 PCAP/OpenAPI 导出。",
                    "Pro Unlocked: Rules & Mock, breakpoints, TSX scripts, per-app transparent proxy, MCP server & PCAP/OpenAPI export.",
                ))
                .text_color(fg_secondary()),
            )
            .child(link_row),
    )
}
