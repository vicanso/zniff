//! Settings tab: CA trust management (`.p12` import/export, OS profile/KeyChain install,
//! `https://zniff.local/probe` verification), ring retention & reset, and appearance prefs.

use nsh_core::prelude::*;
use zniff_core::ca::mobile_install_guidance;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    BadgeTone, ui_col, ui_modal, ui_modal_footer, ui_modal_header, ui_row, ui_row_between,
    ui_tone_badge, ui_validated_input,
};
use zniff_ui::primitives::section_title;
use zniff_ui::theme::fg_muted;

use crate::ca_manager::{
    CaStatusKind, TlsProbeState, build_export_p12_command, build_install_command,
    import_p12_into_dir, load_ca_snapshot, request_host_p12_import, run_tls_probe, trust_guidance,
};
use crate::host_bridge::decode_base64;
use crate::state::MobileAppState;
use crate::ui_helpers::{
    mobile_kv_row, mobile_outline_button, mobile_page_scroll_body, mobile_primary_button,
    mobile_section_card,
};

pub fn settings_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(mobile_page_scroll_body(
            ui_col()
                .w_full()
                .gap_3()
                .child(ca_trust_card(state.clone(), langs))
                .child(session_retention_card(state.clone(), langs))
                .child(appearance_card(state.clone(), langs)),
        ))
        .child(p12_modal_overlay(state))
}

fn ca_trust_card(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let ca_sig = state.ca_state;

    mobile_section_card()
        .child(ca_trust_header(ca_sig, langs))
        .child(mobile_kv_row(tr("证书名称", "CA Name"), move || {
            SharedString::from(ca_sig.with(|c| c.ca_name.clone()))
        }))
        .child(mobile_kv_row(tr("SHA-256 指纹", "SHA-256"), move || {
            SharedString::from(ca_sig.with(|c| {
                if c.fingerprint_sha256.is_empty() {
                    "-".to_string()
                } else {
                    c.fingerprint_sha256.clone()
                }
            }))
        }))
        .child(mobile_kv_row(
            tr("本地 TLS 探针", "TLS Probe"),
            move || {
                ca_sig.with(|c| match &c.tls_probe {
                    TlsProbeState::Idle => SharedString::from("https://zniff.local/probe"),
                    TlsProbeState::Probing => SharedString::from("Probing..."),
                    TlsProbeState::Trusted(ok) => SharedString::from(ok.clone()),
                    TlsProbeState::Untrusted(err) => SharedString::from(err.clone()),
                })
            },
        ))
        .child(
            text(move || {
                let kind_is_ios = matches!(os(), nsh_core::platform::Os::Ios);
                let _ = mobile_install_guidance(if kind_is_ios {
                    zniff_core::ca::PlatformKind::Ios
                } else {
                    zniff_core::ca::PlatformKind::Android
                });
                SharedString::from(trust_guidance(kind_is_ios))
            })
            .text_size(move || scaled_px(12.0))
            .text_color(fg_muted()),
        )
        .child(ca_trust_actions_row(state))
}

fn ca_trust_header(
    ca_sig: Signal<crate::ca_manager::CaStateSnapshot>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .child(section_title(tr(
            "HTTPS 根证书与信任",
            "HTTPS Root CA & Trust",
        )))
        .child(ui_tone_badge(
            move || {
                let lang = ui_lang(langs);
                ca_sig.with(|ca| match (ca.trust_status, lang) {
                    (CaStatusKind::Trusted, Lang::Zh) => SharedString::from("已信任"),
                    (CaStatusKind::Trusted, Lang::En) => SharedString::from("Trusted"),
                    (CaStatusKind::InstalledUntrusted, Lang::Zh) => {
                        SharedString::from("已安装待信任")
                    }
                    (CaStatusKind::InstalledUntrusted, Lang::En) => {
                        SharedString::from("Needs Trust")
                    }
                    (CaStatusKind::NotInstalled, Lang::Zh) => SharedString::from("未安装"),
                    (CaStatusKind::NotInstalled, Lang::En) => SharedString::from("Not Installed"),
                })
            },
            move || {
                ca_sig.with(|ca| match ca.trust_status {
                    CaStatusKind::Trusted => BadgeTone::Ok,
                    CaStatusKind::InstalledUntrusted => BadgeTone::Warn,
                    CaStatusKind::NotInstalled => BadgeTone::Neutral,
                })
            },
        ))
}

fn ca_trust_actions_row(state: MobileAppState) -> impl IntoElement {
    let install_state = state.clone();
    let probe_state = state.clone();
    let p12_state = state.clone();
    let reload_state = state;

    ui_row()
        .flex_wrap()
        .gap_2()
        .child(mobile_primary_button(
            tr("安装信任配置", "Install CA Profile"),
            move || {
                let lang = install_state.lang();
                match build_install_command(&install_state.ca_dir, lang) {
                    Ok(cmd) => {
                        install_state.host.post(cmd);
                        install_state.notify(
                            "已唤起系统证书安装",
                            "Opened system CA installer",
                            false,
                        );
                    }
                    Err(err) => install_state.notify_raw(err, true),
                }
            },
        ))
        .child(mobile_outline_button(
            tr("验证 HTTPS", "Verify HTTPS"),
            move || {
                let st = probe_state.clone();
                st.ca_state
                    .update(|ca| ca.tls_probe = TlsProbeState::Probing);
                spawn(async move {
                    let res = run_tls_probe(None).await;
                    let trusted = matches!(res, TlsProbeState::Trusted(_));
                    st.ca_state.update(|ca| {
                        ca.tls_probe = res.clone();
                        if trusted {
                            ca.os_trusted = true;
                            ca.trust_status = CaStatusKind::Trusted;
                        }
                    });
                });
            },
        ))
        .child(mobile_outline_button(
            tr("导入 / 导出 .p12", "Import / Export .p12"),
            move || p12_state.p12_sheet_open.set(true),
        ))
        .child(mobile_outline_button(
            tr("刷新 CA", "Reload CA"),
            move || {
                reload_state
                    .ca_state
                    .set(load_ca_snapshot(&reload_state.ca_dir));
            },
        ))
}

fn p12_modal_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.p12_sheet_open;
    let body_state = state;

    ui_modal(
        move || open.get(),
        tr_opt("CA PKCS#12 (.p12)", "CA PKCS#12 (.p12)"),
        move || open.set(false),
    )
    .escape_when(nsh_core::keymap::When::Auto)
    .width(300.0, 480.0)
    .header(move || {
        ui_modal_header(
            tr("导入或导出 CA (.p12)", "Import or Export CA (.p12)"),
            None,
            move || open.set(false),
        )
        .into_element()
    })
    .footer(move || {
        ui_modal_footer(
            None,
            mobile_outline_button(tr("关闭", "Close"), move || open.set(false)),
        )
        .into_element()
    })
    .render(move || p12_modal_body(body_state.clone()))
}

fn p12_modal_body(state: MobileAppState) -> AnyElement {
    let pwd = state.p12_password;
    let export_s = state.clone();
    let host_s = state.clone();
    let paste_b64 = signal(String::new());
    let paste_s = state;

    ui_col()
        .w_full()
        .p_4()
        .gap_3()
        .child(ui_validated_input(
            move || pwd.get(),
            tr(".p12 保护密码", "PKCS#12 Password"),
            "Password (>= 4 chars)",
            move || {
                let cur = pwd.get();
                !cur.is_empty() && cur.chars().count() < 4
            },
            || true,
            move |next| pwd.set(next.to_string()),
        ))
        .child(
            ui_row()
                .flex_wrap()
                .gap_2()
                .child(mobile_primary_button(
                    tr("导出 .p12", "Export .p12"),
                    move || {
                        let pass = export_s.p12_password.get_untracked();
                        match build_export_p12_command(&export_s.ca_dir, &pass) {
                            Ok(cmd) => {
                                export_s.host.post(cmd);
                                export_s.notify(
                                    "已生成 .p12 导出",
                                    "PKCS#12 bundle exported",
                                    false,
                                );
                            }
                            Err(err) => export_s.notify_raw(err, true),
                        }
                    },
                ))
                .child(mobile_outline_button(
                    tr("从文件导入 .p12", "Pick .p12 File"),
                    move || {
                        let pass = host_s.p12_password.get_untracked();
                        host_s.host.post(request_host_p12_import(pass));
                    },
                )),
        )
        .child(
            mono(move || SharedString::from("Base64 .p12 (optional paste):"))
                .text_size(move || scaled_px(11.5))
                .text_color(fg_muted()),
        )
        .child(zniff_ui::kit::ui_text_input(
            move || paste_b64.get(),
            tr("Base64 .p12 内容", "Base64 .p12 payload"),
            "MII...",
            move |next| paste_b64.set(next.to_string()),
        ))
        .child(mobile_outline_button(
            tr("应用 Base64 导入", "Import Base64 .p12"),
            move || {
                let raw = paste_b64.get_untracked();
                let pass = paste_s.p12_password.get_untracked();
                let Some(bytes) = decode_base64(raw.trim()) else {
                    paste_s.notify("Base64 解码失败", "Invalid base64 .p12 data", true);
                    return;
                };
                match import_p12_into_dir(&paste_s.ca_dir, &bytes, &pass) {
                    Ok(snap) => {
                        paste_s.ca_state.set(snap);
                        paste_s.p12_sheet_open.set(false);
                        paste_s.notify("已切换新 CA 证书", "Imported CA from .p12", false);
                    }
                    Err(err) => paste_s.notify_raw(err, true),
                }
            },
        ))
        .into_element()
}

fn session_retention_card(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let armed = state.clear_confirm_armed;
    let clear_state = state.clone();
    let export_state = state;

    mobile_section_card()
        .child(section_title(tr("单会话内存环形日志", "Single-Session Ring Log")))
        .child(
            text(tr(
                "仅保留当前单次活动抓包会话，重启自动恢复未清空日志；超过内存限额后自动按环覆盖。",
                "Keeps one active capture session in bounded memory, auto-recovers on launch until cleared, and overwrites oldest entries at cap.",
            ))
            .text_size(move || scaled_px(12.0))
            .text_color(fg_muted()),
        )
        .child(
            ui_row()
                .flex_wrap()
                .gap_2()
                .child(mobile_outline_button(
                    tr("导出当前 HAR", "Export Active HAR"),
                    move || export_state.export_har_via_host(),
                ))
                .child(mobile_outline_button(
                    move || {
                        let lang = ui_lang(langs);
                        match (armed.get(), lang) {
                            (true, Lang::Zh) => SharedString::from("再次点击确认清空"),
                            (true, Lang::En) => SharedString::from("Tap again to confirm"),
                            (false, Lang::Zh) => SharedString::from("清空会话并重置 Ring"),
                            (false, Lang::En) => SharedString::from("Clear Session & Ring"),
                        }
                    },
                    move || clear_state.trigger_clear_session(),
                )),
        )
}

fn appearance_card(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let theme_state = state.clone();
    let lang_state = state.clone();
    let zoom_out_state = state.clone();
    let zoom_in_state = state.clone();
    let prefs = state.appearance;

    mobile_section_card()
        .child(section_title(tr(
            "外观与无障碍",
            "Appearance & Accessibility",
        )))
        .child(mobile_kv_row(tr("触控密度", "Touch Density"), || {
            SharedString::from("Touch (>= 44pt)")
        }))
        .child(mobile_kv_row(tr("缩放倍率", "Zoom Scale"), move || {
            SharedString::from(format!("{}%", prefs.ui_zoom.get()))
        }))
        .child(
            ui_row()
                .flex_wrap()
                .gap_2()
                .child(mobile_outline_button(
                    move || {
                        let lang = ui_lang(langs);
                        let m = prefs.theme_mode.get();
                        match (m, lang) {
                            (zniff_core::config::ThemeMode::System, Lang::Zh) => {
                                SharedString::from("外观：跟随系统")
                            }
                            (zniff_core::config::ThemeMode::System, Lang::En) => {
                                SharedString::from("Theme: System")
                            }
                            (zniff_core::config::ThemeMode::Light, Lang::Zh) => {
                                SharedString::from("外观：浅色")
                            }
                            (zniff_core::config::ThemeMode::Light, Lang::En) => {
                                SharedString::from("Theme: Light")
                            }
                            (zniff_core::config::ThemeMode::Dark, Lang::Zh) => {
                                SharedString::from("外观：深色")
                            }
                            (zniff_core::config::ThemeMode::Dark, Lang::En) => {
                                SharedString::from("Theme: Dark")
                            }
                        }
                    },
                    move || theme_state.cycle_theme_mode(),
                ))
                .child(mobile_outline_button(
                    tr("语言：中 / EN", "Lang: 中 / EN"),
                    move || {
                        lang_state.toggle_language();
                    },
                ))
                .child(mobile_outline_button("A-", move || {
                    zoom_out_state.appearance.ui_zoom.update(|z| {
                        *z = zniff_ui::appearance::next_zoom_percent(*z, -10);
                    });
                }))
                .child(mobile_outline_button("A+", move || {
                    zoom_in_state.appearance.ui_zoom.update(|z| {
                        *z = zniff_ui::appearance::next_zoom_percent(*z, 10);
                    });
                })),
        )
        .child(
            text(move || {
                SharedString::from(format!(
                    "System font scale: {:.2}x · Target min: 44pt",
                    font_scale()
                ))
            })
            .text_size(move || scaled_px(11.5))
            .text_color(fg_muted()),
        )
}
