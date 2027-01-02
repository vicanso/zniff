//! Settings CA trust section: certificate status, tappable SHA-256 copy row, and CA actions.
//!
//! ## Motion Inventory
//! - Grouped CA action rows: `MOTION_PRESS_MS` ease-out press highlight without scale jump.
//! - Fingerprint copy feedback: animated badge/label transition upon clipboard copy.

use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{set_clipboard, tr, ui_lang};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    MOTION_PRESS_MS, RowTone, RowTrailing, TOUCH_ROW_MIN_PT, TypeRole, apply_touch_micro,
    apply_type_role, motion_ms, ui_action_row, ui_col, ui_group_section, ui_group_text,
    ui_inset_group, ui_row, ui_value_row_mono, ui_value_slot_row,
};
use zniff_ui::theme::{
    accent_blue_text, bg_cell_pressed, fg_muted, fg_primary, status_ok_fg, status_warn_fg,
};

use crate::ca_manager::{CaStatusKind, TlsProbeState, trust_guidance_in};
use crate::state::MobileAppState;
use crate::state_tls_bypass::tls_bypass_scope_status;

/// Renders the grouped `HTTPS Certificate` settings section.
pub fn settings_ca_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let guide_supported = state.ca_guide.supported;
    let dyn_state = state;
    let footer = move || {
        let kind_is_ios = !guide_supported.get();
        SharedString::from(trust_guidance_in(kind_is_ios, ui_lang(langs)))
    };

    ui_group_section(
        ui_group_text(tr("HTTPS 证书", "HTTPS Certificate")),
        Some(footer.into_reactive()),
        dynamic(move || {
            let show_android_guide = guide_supported.get();
            let st = dyn_state.clone();
            untracked(move || ca_section_group(st, langs, show_android_guide).into_element())
        }),
    )
}

fn ca_section_group(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
    show_android_guide: bool,
) -> impl IntoElement {
    let ca_sig = state.ca_state;
    let mut rows = vec![
        ca_status_row(ca_sig, langs).into_element(),
        ui_value_row_mono(tr("证书名称", "CA Name"), move || {
            SharedString::from(ca_sig.with(|c| c.ca_name.clone()))
        })
        .into_element(),
        ca_fingerprint_row(state.clone(), ca_sig, langs).into_element(),
        ca_probe_row(ca_sig, langs).into_element(),
        ca_tls_scope_row(&state, langs).into_element(),
        ca_install_row(state.clone(), langs, show_android_guide).into_element(),
        ca_verify_row(state.clone()).into_element(),
    ];
    if show_android_guide {
        let guide_st = state.clone();
        rows.push(
            ui_action_row(
                tr("Android 证书配置指南", "Android CA Setup Guide"),
                RowTone::Default,
                None,
                RowTrailing::Chevron,
            )
            .test_id("ca-android-guide")
            .on_press(move || guide_st.open_android_ca_guide_sheet())
            .into_element(),
        );
    }
    rows.push(ca_p12_row(state.clone()).into_element());
    rows.push(ca_reload_row(state).into_element());
    ui_inset_group(rows)
}

fn ca_probe_row(
    ca_sig: Signal<crate::ca_manager::CaStateSnapshot>,
    langs: Signal<Option<Lang>>,
) -> View {
    ui_value_row_mono(tr("本地 TLS 探针", "TLS Probe"), move || {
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
    })
}

fn ca_install_row(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
    is_android: bool,
) -> nsh_base::ButtonElement {
    let (zh, en) = if is_android {
        ("安装根证书", "Install CA Certificate")
    } else {
        ("安装描述文件", "Install CA Profile")
    };
    ui_action_row(
        move || SharedString::from(t(ui_lang(langs), zh, en)),
        RowTone::Accent,
        None,
        RowTrailing::None,
    )
    .test_id("ca-install-profile")
    .on_press(move || state.install_ca_profile())
}

fn ca_verify_row(state: MobileAppState) -> nsh_base::ButtonElement {
    let ca_sig = state.ca_state;
    let probing_guide = state.ca_guide.probing;
    let probing_check: Rc<dyn Fn() -> bool> = Rc::new(move || {
        ca_sig.with(|c| matches!(c.tls_probe, TlsProbeState::Probing)) || probing_guide.get()
    });
    ui_action_row(
        tr("验证 HTTPS", "Verify HTTPS"),
        RowTone::Accent,
        None,
        RowTrailing::Busy(probing_check),
    )
    .test_id("ca-verify-https")
    .on_press(move || state.verify_https_ca())
}

fn ca_p12_row(state: MobileAppState) -> nsh_base::ButtonElement {
    ui_action_row(
        tr("导入 / 导出 .p12", "Import / Export .p12"),
        RowTone::Accent,
        None,
        RowTrailing::None,
    )
    .on_press(move || state.p12_sheet_open.set(true))
}

fn ca_reload_row(state: MobileAppState) -> nsh_base::ButtonElement {
    ui_action_row(
        tr("重新载入证书", "Reload CA"),
        RowTone::Accent,
        None,
        RowTrailing::None,
    )
    .on_press(move || state.reload_ca_preserving_trust())
}

fn ca_tls_scope_row(
    state: &MobileAppState,
    langs: Signal<Option<Lang>>,
) -> nsh_base::ButtonElement {
    let only_sig = state.bypass_mode_only;
    let hosts_sig = state.bypass_hosts_text;
    let pin_sig = state.system_pinning_bypass;
    let open_st = state.clone();
    ui_action_row(
        tr("TLS 解密范围", "TLS Decryption Scope"),
        RowTone::Default,
        None,
        RowTrailing::Value(
            (move || {
                SharedString::from(tls_bypass_scope_status(
                    only_sig.get(),
                    &hosts_sig.get(),
                    pin_sig.get(),
                    ui_lang(langs),
                ))
            })
            .into_reactive(),
        ),
    )
    .test_id("tls-bypass-open")
    .on_press(move || open_st.open_tls_bypass_sheet())
}

fn ca_status_row(
    ca_sig: Signal<crate::ca_manager::CaStateSnapshot>,
    langs: Signal<Option<Lang>>,
) -> View {
    ui_value_slot_row(
        tr("信任状态", "Status"),
        ui_row()
            .gap_1p5()
            .items_center()
            .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(move || {
                match ca_sig.with(|ca| ca.trust_status) {
                    CaStatusKind::Trusted => status_ok_fg(),
                    CaStatusKind::InstalledUntrusted => status_warn_fg(),
                    CaStatusKind::NotInstalled => fg_muted(),
                }
            }))
            .child(
                apply_type_role(
                    text(move || {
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
                            (CaStatusKind::NotInstalled, Lang::En) => {
                                SharedString::from("Not Installed")
                            }
                        })
                    }),
                    TypeRole::Body,
                )
                .text_color(move || match ca_sig.with(|ca| ca.trust_status) {
                    CaStatusKind::Trusted => status_ok_fg(),
                    CaStatusKind::InstalledUntrusted => status_warn_fg(),
                    CaStatusKind::NotInstalled => fg_muted(),
                }),
            ),
    )
}

fn format_sha256_two_lines(raw: &str) -> String {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() == 32 {
        format!("{}\n{}", parts[..16].join(":"), parts[16..].join(":"))
    } else {
        raw.to_string()
    }
}

fn ca_fingerprint_row(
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

    nsh_base::button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_3()
        .flex_row()
        .items_center()
        .justify_between()
        .active(|s| s.bg(bg_cell_pressed()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .accessibility_label(move || {
            let label = match (done.get(), ui_lang(langs)) {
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
                state.notify("已复制 SHA-256 指纹", "Copied SHA-256 fingerprint", false);
            }
        })
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    apply_type_role(
                        text(tr("SHA-256 指纹", "SHA-256 Fingerprint")),
                        TypeRole::Caption,
                    )
                    .text_color(fg_muted()),
                )
                .child(
                    apply_touch_micro(mono(move || {
                        SharedString::from(ca_sig.with(|c| {
                            if c.fingerprint_sha256.is_empty() {
                                "-".to_string()
                            } else {
                                format_sha256_two_lines(&c.fingerprint_sha256)
                            }
                        }))
                    }))
                    .line_height(move || scaled_px(17.0))
                    .text_color(fg_primary()),
                ),
        )
        .child(glyph_px(
            16.0,
            move || {
                if done.get() {
                    Glyph::Check
                } else {
                    Glyph::Copy
                }
            },
            move || {
                color(if done.get() {
                    status_ok_fg()
                } else {
                    accent_blue_text()
                })
            },
        ))
}
