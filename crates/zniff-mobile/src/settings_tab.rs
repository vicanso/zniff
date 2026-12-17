//! Settings tab: CA trust management (`.p12` import/export, OS profile/KeyChain install,
//! `https://zniff.local/probe` verification), ring retention & reset, and appearance prefs.

use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::ca::MIN_P12_EXPORT_PASSWORD_LEN;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::{scaled_px, theme_mode_segmented_control};
use zniff_ui::context::{set_clipboard, tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, ControlSize, RADIUS_MD, ui_button, ui_col, ui_confirm_danger_button,
    ui_group_label, ui_modal, ui_modal_footer, ui_modal_header, ui_row, ui_row_between,
    ui_switch_row, ui_text_input, ui_tone_badge, ui_validated_input,
};
use zniff_ui::primitives::section_title;
use zniff_ui::theme::{
    accent_blue_text, bg_code, border_subtle, fg_muted, fg_primary, status_err_fg, status_ok_fg,
};

use crate::ca_manager::{
    CaStatusKind, TlsProbeState, build_export_p12_command_in, build_install_command,
    import_p12_into_dir_in, load_ca_snapshot, request_host_p12_import, run_tls_probe,
    trust_guidance_in,
};
use crate::host_bridge::decode_base64;
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::{
    mobile_kv_row, mobile_outline_button, mobile_primary_button, mobile_section_card,
    mobile_tab_scroll_body,
};

pub fn settings_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let split_state = state.clone();
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(mobile_tab_scroll_body(
            move || split_state.is_tablet_split(),
            ui_col()
                .w_full()
                .gap_3()
                .child(ca_trust_card(state.clone(), langs))
                .child(session_retention_card(state.clone()))
                .child(appearance_card(state.clone(), langs)),
        ))
        .child(p12_modal_overlay(state))
}

fn ca_trust_card(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let ca_sig = state.ca_state;
    let fp_state = state.clone();

    mobile_section_card()
        .child(ca_trust_header(ca_sig, langs))
        .child(mobile_kv_row(tr("证书名称", "CA Name"), move || {
            SharedString::from(ca_sig.with(|c| c.ca_name.clone()))
        }))
        .child(ca_fingerprint_block(fp_state, ca_sig, langs))
        .child(mobile_kv_row(
            tr("本地 TLS 探针", "TLS Probe"),
            move || {
                let lang = ui_lang(langs);
                ca_sig.with(|c| match &c.tls_probe {
                    TlsProbeState::Idle => SharedString::from("https://zniff.local/probe"),
                    TlsProbeState::Probing => match lang {
                        Lang::Zh => SharedString::from("探测中…"),
                        Lang::En => SharedString::from("Probing…"),
                    },
                    TlsProbeState::Trusted(ok) => SharedString::from(ok.clone()),
                    TlsProbeState::Untrusted(err) => SharedString::from(err.clone()),
                })
            },
        ))
        .child(
            text(move || {
                let kind_is_ios = matches!(os(), nsh_core::platform::Os::Ios);
                SharedString::from(trust_guidance_in(kind_is_ios, ui_lang(langs)))
            })
            .text_size(move || scaled_px(12.0))
            .text_color(fg_muted()),
        )
        .child(ca_trust_actions_row(state))
}

fn format_sha256_two_lines(raw: &str) -> String {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() == 32 {
        format!("{}\n{}", parts[..16].join(":"), parts[16..].join(":"))
    } else {
        raw.to_string()
    }
}

fn ca_fingerprint_block(
    state: MobileAppState,
    ca_sig: Signal<crate::ca_manager::CaStateSnapshot>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let done = signal(false);
    let timer = std::rc::Rc::new(std::cell::RefCell::new(None::<Spawned<()>>));
    let timer_cleanup = std::rc::Rc::clone(&timer);
    cleanup(move || {
        if let Some(prev) = timer_cleanup.borrow_mut().take() {
            prev.cancel();
        }
    });
    ui_col()
        .w_full()
        .gap_1p5()
        .child(
            ui_row_between()
                .w_full()
                .gap_2()
                .child(
                    text(tr("SHA-256 指纹", "SHA-256 Fingerprint"))
                        .text_size(move || scaled_px(12.5))
                        .text_color(fg_muted()),
                )
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .style_with(|s| s.px_2p5())
                        .accessibility_label(move || {
                            let lang = ui_lang(langs);
                            let label = match (done.get(), lang) {
                                (true, Lang::Zh) => "✓ 已复制",
                                (true, Lang::En) => "✓ Copied",
                                (false, Lang::Zh) => "复制 SHA-256 指纹",
                                (false, Lang::En) => "Copy SHA-256 Fingerprint",
                            };
                            Some(SharedString::from(label))
                        })
                        .on_press(move || {
                            let fp = ca_sig.with_untracked(|c| c.fingerprint_sha256.clone());
                            if !fp.is_empty() {
                                set_clipboard(fp);
                                let _ = done.try_set(true);
                                if let Some(prev) = timer.borrow_mut().replace(set_timeout(
                                    Duration::from_millis(1800),
                                    move || {
                                        let _ = done.try_set(false);
                                    },
                                )) {
                                    prev.cancel();
                                }
                                state.notify(
                                    "已复制 SHA-256 指纹",
                                    "Copied SHA-256 fingerprint",
                                    false,
                                );
                            }
                        })
                        .child(
                            text(move || match (done.get(), ui_lang(langs)) {
                                (true, Lang::Zh) => SharedString::from("✓ 已复制"),
                                (true, Lang::En) => SharedString::from("✓ Copied"),
                                (false, Lang::Zh) => SharedString::from("复制"),
                                (false, Lang::En) => SharedString::from("Copy"),
                            })
                            .text_size(move || scaled_px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || {
                                if done.get() {
                                    status_ok_fg()
                                } else {
                                    accent_blue_text()
                                }
                            }),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_code())
                .px_2p5()
                .py_2()
                .child(
                    mono(move || {
                        SharedString::from(ca_sig.with(|c| {
                            if c.fingerprint_sha256.is_empty() {
                                "-".to_string()
                            } else {
                                format_sha256_two_lines(&c.fingerprint_sha256)
                            }
                        }))
                    })
                    .select_text()
                    .text_size(move || scaled_px(10.5))
                    .line_height(move || scaled_px(16.0))
                    .text_color(fg_primary()),
                ),
        )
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

    ui_col()
        .w_full()
        .gap_2()
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .child(
                    mobile_primary_button(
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
                    )
                    .flex_1(),
                )
                .child(
                    mobile_outline_button(tr("验证 HTTPS", "Verify HTTPS"), move || {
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
                    })
                    .flex_1(),
                ),
        )
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .child(
                    mobile_outline_button(
                        tr("导入 / 导出 .p12", "Import / Export .p12"),
                        move || p12_state.p12_sheet_open.set(true),
                    )
                    .flex_1(),
                )
                .child(
                    mobile_outline_button(tr("刷新 CA", "Reload CA"), move || {
                        reload_state
                            .ca_state
                            .set(load_ca_snapshot(&reload_state.ca_dir));
                    })
                    .flex_1(),
                ),
        )
}

fn p12_modal_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.p12_sheet_open;
    let body_state = state;

    ui_modal(
        move || open.get(),
        tr_opt("CA PKCS#12（.p12）", "CA PKCS#12 (.p12)"),
        move || open.set(false),
    )
    .escape_when(nsh_core::keymap::When::Always)
    .width(300.0, 480.0)
    .header(move || {
        ui_modal_header(
            tr("导入或导出 CA（.p12）", "Import or Export CA (.p12)"),
            None,
            move || open.set(false),
        )
        .into_element()
    })
    .footer(move || {
        ui_modal_footer(
            None,
            mobile_outline_button(tr("完成", "Done"), move || open.set(false)),
        )
        .into_element()
    })
    .render(move || p12_modal_body(body_state.clone()))
}

fn p12_modal_body(state: MobileAppState) -> AnyElement {
    let open = state.p12_sheet_open;
    let pwd = state.p12_password;
    let export_s = state.clone();
    let host_s = state.clone();
    let paste_b64 = signal(String::new());
    let paste_s = state.clone();
    let toast_state = state;

    ui_col()
        .w_full()
        .p_4()
        .gap_3()
        .child(
            ui_col()
                .w_full()
                .gap_1()
                .child(ui_group_label(tr(
                    ".p12 保护口令（至少 6 位）",
                    "PKCS#12 Password (>= 6 chars)",
                )))
                .child(
                    ui_validated_input(
                        move || pwd.get(),
                        tr(".p12 保护密码", "PKCS#12 Password"),
                        tr("输入口令（至少 6 位）", "Password (>= 6 chars)"),
                        move || {
                            let cur = pwd.get();
                            !cur.is_empty() && cur.chars().count() < MIN_P12_EXPORT_PASSWORD_LEN
                        },
                        || true,
                        move |next| pwd.set(next.to_string()),
                    )
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            open.set(false);
                        }
                    }),
                )
                .child(when(
                    move || {
                        let cur = pwd.get();
                        !cur.is_empty() && cur.chars().count() < MIN_P12_EXPORT_PASSWORD_LEN
                    },
                    move || {
                        text(tr(
                            "口令至少需要 6 个字符",
                            "Password must be at least 6 characters",
                        ))
                        .text_size(move || scaled_px(11.5))
                        .text_color(status_err_fg())
                    },
                )),
        )
        .child(
            ui_row()
                .flex_wrap()
                .gap_2()
                .child(mobile_primary_button(
                    tr("导出 .p12", "Export .p12"),
                    move || {
                        let pass = export_s.p12_password.get_untracked();
                        match build_export_p12_command_in(&export_s.ca_dir, &pass, export_s.lang())
                        {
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
            ui_col()
                .w_full()
                .gap_1()
                .child(ui_group_label(tr(
                    "Base64 .p12 内容（可选粘贴）",
                    "Base64 .p12 (optional paste)",
                )))
                .child(
                    ui_text_input(
                        move || paste_b64.get(),
                        tr("Base64 .p12 内容", "Base64 .p12 payload"),
                        "MII...",
                        move |next| paste_b64.set(next.to_string()),
                    )
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            open.set(false);
                        }
                    }),
                ),
        )
        .child(mobile_outline_button(
            tr("应用 Base64 导入", "Import Base64 .p12"),
            move || {
                let raw = paste_b64.get_untracked();
                let pass = paste_s.p12_password.get_untracked();
                let Some(bytes) = decode_base64(raw.trim()) else {
                    paste_s.notify("Base64 解码失败", "Invalid base64 .p12 data", true);
                    return;
                };
                match import_p12_into_dir_in(&paste_s.ca_dir, &bytes, &pass, paste_s.lang()) {
                    Ok(snap) => {
                        paste_s.ca_state.set(snap);
                        paste_s.p12_sheet_open.set(false);
                        paste_s.notify("已切换新 CA 证书", "Imported CA from .p12", false);
                    }
                    Err(err) => paste_s.notify_raw(err, true),
                }
            },
        ))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
        .into_element()
}

fn session_retention_card(state: MobileAppState) -> impl IntoElement {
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
                .w_full()
                .gap_2()
                .child(
                    mobile_outline_button(tr("导出当前 HAR", "Export Active HAR"), move || {
                        export_state.export_har_via_host();
                    })
                    .flex_1(),
                )
                .child(
                    ui_confirm_danger_button(
                        ControlSize::Xs,
                        move || armed.get(),
                        tr("清空会话并重置 Ring", "Clear Session & Ring"),
                        tr("再次点击确认清空", "Tap again to confirm"),
                        move || clear_state.trigger_clear_session(),
                    )
                    .flex_1(),
                ),
        )
}

fn appearance_card(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let theme_state = state.clone();
    let lang_state = state.clone();
    let zoom_out_state = state.clone();
    let zoom_in_state = state;
    let prefs = theme_state.appearance;

    mobile_section_card()
        .child(section_title(tr(
            "外观与无障碍",
            "Appearance & Accessibility",
        )))
        .child(mobile_kv_row(
            tr("触控密度", "Touch Density"),
            tr("触控（≥ 44pt）", "Touch (>= 44pt)"),
        ))
        .child(mobile_kv_row(tr("缩放倍率", "Zoom Scale"), move || {
            SharedString::from(format!("{}%", prefs.ui_zoom.get()))
        }))
        .child(
            ui_row_between()
                .w_full()
                .flex_wrap()
                .gap_2()
                .child(
                    text(tr("主题外观", "Theme"))
                        .text_size(move || scaled_px(12.5))
                        .text_color(fg_muted()),
                )
                .child(theme_mode_segmented_control(
                    prefs.theme_mode,
                    move |mode| theme_state.set_theme_mode(mode),
                )),
        )
        .child(ui_switch_row(
            tr("降低透明度", "Reduce transparency"),
            move || prefs.reduce_transparency.get(),
            move |next| prefs.reduce_transparency.set(next),
        ))
        .child(
            ui_row_between()
                .w_full()
                .gap_2()
                .child(mobile_outline_button(
                    tr("语言：中 / EN", "Lang: 中 / EN"),
                    move || {
                        lang_state.toggle_language();
                    },
                ))
                .child(
                    ui_row()
                        .gap_2()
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
                ),
        )
        .child(
            text(move || {
                let scale = font_scale();
                match ui_lang(langs) {
                    Lang::Zh => SharedString::from(format!(
                        "系统字体倍率：{scale:.2}x · 最小触控热区：44pt"
                    )),
                    Lang::En => SharedString::from(format!(
                        "System font scale: {scale:.2}x · Min target: 44pt"
                    )),
                }
            })
            .text_size(move || scaled_px(11.5))
            .text_color(fg_muted()),
        )
}
