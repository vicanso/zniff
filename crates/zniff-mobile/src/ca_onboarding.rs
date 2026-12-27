//! 3-step HTTPS CA setup banner (`Capture` tab) and Untrusted CA Start Guard sheet.
//!
//! ## Motion Inventory
//! - Setup banner mount/dismiss & controls: `when(...)` mount/unmount and `MOTION_PRESS_MS` ease-out
//!   press highlight (`PRESS_SCALE` / `PRESS_SCALE_ICON`); instant under `reduce_motion()`.
//! - Guard bottom sheet & swipe dismiss: `nsh_base::sheet` native `SheetDetent::Large` spring physics;
//!   option rows highlight with `MOTION_PRESS_MS` ease-out background without scale jump.

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, RADIUS_GROUP_TOUCH, TypeRole, apply_type_role, ui_button, ui_col,
    ui_group_section, ui_group_text, ui_grouped_page_column, ui_icon_button, ui_inset_group,
    ui_pick, ui_row, ui_row_between,
};
use zniff_ui::theme::{
    accent_blue_soft, accent_blue_soft_hover, accent_blue_text, bg_control, bg_grouped_elevated,
    border_subtle, fg_muted, fg_primary, status_err_fg, status_ok_bg, status_ok_fg, status_warn_bg,
    status_warn_fg,
};

use crate::ca_manager::CaStatusKind;
use crate::host_bridge::MobileCaptureMode;
use crate::state::MobileAppState;
use crate::ui_helpers::{
    MobileSheetChrome, mobile_cta_button, mobile_grouped_option_row, mobile_large_sheet,
    mobile_sheet_scroll_body,
};

/// Compact 3-step HTTPS CA readiness card below the Capture toolbar until trusted or dismissed.
pub fn ca_setup_banner_view(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let vis = state.clone();
    let visible = move || {
        vis.capture_mode.get() == MobileCaptureMode::LocalMitm
            && vis
                .ca_state
                .with(|c| c.trust_status != CaStatusKind::Trusted)
            && !vis.ca_banner_dismissed.get()
    };

    when(visible, move || {
        view().w_full().px_4().pb_2().child(
            ui_col()
                .w_full()
                .rounded(px(RADIUS_GROUP_TOUCH))
                .bg(bg_grouped_elevated())
                .border_1()
                .border_color(border_subtle())
                .px_3()
                .py_2p5()
                .gap_2()
                .child(banner_header(state.clone()))
                .child(banner_steps(state.clone(), langs))
                .child(banner_footer(state.clone(), langs)),
        )
    })
}

fn banner_header(state: MobileAppState) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_1p5()
                .items_center()
                .child(glyph_px(
                    14.0,
                    || Glyph::Shield,
                    || color(accent_blue_text()),
                ))
                .child(
                    apply_type_role(
                        text(tr("开启 HTTPS 解密还差这几步", "Finish HTTPS Setup")),
                        TypeRole::Label,
                    )
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_primary()),
                ),
        )
        .child(
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                .test_id("ca-banner-dismiss")
                .accessibility_label(tr_opt("关闭 HTTPS 设置提示", "Dismiss HTTPS setup banner"))
                .on_press(move || state.dismiss_ca_banner())
                .child(glyph_px(12.0, || Glyph::Close, || color(fg_muted()))),
        )
}

fn banner_steps(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let s1 = state.vpn_disclosure_accepted;
    let ca = state.ca_state;
    let mut col = ui_col().w_full().gap_1();
    for (idx, title, id) in [
        (
            1_u8,
            ("本地 VPN 权限已就绪", "Local VPN Ready"),
            "ca-banner-step-1",
        ),
        (
            2,
            ("安装 CA 描述文件", "Install CA Profile"),
            "ca-banner-step-2",
        ),
        (
            3,
            ("开启根证书完全信任", "Enable Root Certificate Full Trust"),
            "ca-banner-step-3",
        ),
    ] {
        let done = move || match idx {
            1 => s1.get(),
            2 => ca.with(|c| c.trust_status != CaStatusKind::NotInstalled),
            _ => ca.with(|c| c.trust_status == CaStatusKind::Trusted),
        };
        col = col.child(step_row(idx, langs, title, id, done));
    }
    col
}

fn banner_footer(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let ca = state.ca_state;
    let install_st = state.clone();
    let guide_st = state;
    let not_installed = move || ca.with(|c| c.trust_status == CaStatusKind::NotInstalled);

    ui_row_between()
        .w_full()
        .items_center()
        .gap_2()
        .pt_0p5()
        .child(
            apply_type_role(
                text(move || {
                    SharedString::from(banner_hint(ca.with(|c| c.trust_status), ui_lang(langs)))
                }),
                TypeRole::Caption,
            )
            .flex_1()
            .min_w(px(0.0))
            .text_color(fg_muted()),
        )
        .child(
            when(not_installed, move || {
                let st = install_st.clone();
                banner_pill(
                    tr("安装证书", "Install CA"),
                    "ca-banner-install",
                    move || {
                        st.install_ca_profile();
                    },
                )
            })
            .otherwise(move || {
                let st = guide_st.clone();
                banner_pill(
                    tr("去设置查看指引", "Trust Guide"),
                    "ca-banner-guide",
                    move || st.open_ca_settings_guide(),
                )
            }),
        )
}

fn banner_hint(status: CaStatusKind, lang: Lang) -> &'static str {
    match (status, lang) {
        (CaStatusKind::NotInstalled, Lang::Zh) => "安装并信任根证书后才能本地解密 HTTPS",
        (CaStatusKind::NotInstalled, Lang::En) => "Install and trust the CA to decrypt HTTPS",
        (_, Lang::Zh) => "前往设置 -> 通用 -> 关于本机 -> 证书信任设置",
        (_, Lang::En) => "Enable Full Trust in Certificate Trust Settings",
    }
}

fn step_row(
    num: u8,
    langs: Signal<Option<Lang>>,
    title: (&'static str, &'static str),
    id: &'static str,
    done: impl Fn() -> bool + Copy + 'static,
) -> View {
    let badge = view()
        .w(px(18.0))
        .h(px(18.0))
        .rounded_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(move || ui_pick(done(), status_ok_bg(), bg_control()))
        .child(when(done, move || {
            glyph_px(11.0, || Glyph::Check, || color(status_ok_fg()))
        }))
        .child(when(
            move || !done(),
            move || {
                text(num.to_string())
                    .text_size(move || scaled_px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .tabular_nums()
                    .text_color(fg_muted())
            },
        ));

    ui_row()
        .w_full()
        .gap_2()
        .items_center()
        .test_id(id)
        .label(move || {
            let label = if ui_lang(langs) == Lang::Zh {
                title.0
            } else {
                title.1
            };
            SharedString::from(format!("{} {label}", if done() { "✓" } else { "•" }))
        })
        .child(badge)
        .child(
            apply_type_role(text(tr(title.0, title.1)), TypeRole::Caption)
                .flex_1()
                .min_w(px(0.0))
                .text_color(move || ui_pick(done(), fg_primary(), fg_muted())),
        )
}

fn banner_pill(
    label: impl IntoReactive<SharedString>,
    id: &'static str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_button(ButtonVariant::Secondary, ControlSize::Xs)
        .bg(accent_blue_soft())
        .hover(|s| s.bg(accent_blue_soft_hover()))
        .test_id(id)
        .on_press(on_press)
        .child(
            apply_type_role(text(label), TypeRole::Label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent_blue_text()),
        )
}

/// Bottom sheet intercepting `LocalMitm` start when `zniff CA` is untrusted so HTTPS won't break silently.
pub fn ca_guard_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.ca_guard_open;
    let close_st = state.clone();
    let body_st = state.clone();
    mobile_large_sheet(
        state,
        open,
        MobileSheetChrome {
            title: ("HTTPS 尚未就绪", "HTTPS Not Trusted"),
            sheet_a11y: ("HTTPS 解密提示", "HTTPS Capture Guard"),
            grabber_a11y: ("调整提示面板高度", "Resize HTTPS guard sheet"),
            cancel_test_id: "ca-guard-cancel",
        },
        move || close_st.cancel_ca_guard(),
        move || guard_scroll_body(body_st.clone()).into_element(),
    )
}

fn guard_scroll_body(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let ca_sig = state.ca_state;
    let setup_st = state.clone();
    let pass_st = state.clone();
    let mitm_st = state;

    let setup_btn = mobile_cta_button(
        tr(
            "配置 HTTPS 根证书（推荐）",
            "Set Up HTTPS Certificate (Recommended)",
        ),
        move || setup_st.setup_ca_from_guard(),
    )
    .test_id("ca-guard-setup");

    let fallback_group = ui_group_section(
        ui_group_text(tr("或先开始抓包", "Or Start Capture Now")),
        ui_group_text(tr(
            "安全直通仅记录域名（CONNECT SNI）与明文 HTTP，不会因缺少根证书信任而导致应用断网。",
            "Safe passthrough logs HTTPS hostnames (SNI) and plain HTTP without triggering TLS certificate errors.",
        )),
        ui_inset_group(vec![
            mobile_grouped_option_row(
                Glyph::Globe,
                accent_blue_text(),
                (
                    "仅抓域名与明文 HTTP（防断网）",
                    "Capture Domains & HTTP Only (Safe)",
                ),
                (
                    "HTTPS 流量直通源站，不会中断联网",
                    "Passthrough HTTPS TLS without breaking apps",
                ),
                "ca-guard-passthrough",
                move || pass_st.start_passthrough_from_guard(),
            ),
            mobile_grouped_option_row(
                Glyph::Alert,
                status_err_fg(),
                ("仍然开启 HTTPS 解密", "Start HTTPS MITM Anyway"),
                (
                    "尝试本地解密 HTTPS；未受信任应用可能报错",
                    "Attempt HTTPS decryption; untrusted apps may fail TLS",
                ),
                "ca-guard-mitm-anyway",
                move || mitm_st.start_mitm_anyway_from_guard(),
            ),
        ]),
    );

    mobile_sheet_scroll_body(
        ui_grouped_page_column()
            .px_4()
            .pb_6()
            .child(guard_hero(ca_sig, langs))
            .child(setup_btn)
            .child(fallback_group),
    )
}

fn guard_hero(
    ca_sig: Signal<crate::ca_manager::CaStateSnapshot>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_col()
        .w_full()
        .px_2()
        .pt_1()
        .items_center()
        .gap_2()
        .child(
            view()
                .w(px(52.0))
                .h(px(52.0))
                .rounded_full()
                .bg(status_warn_bg())
                .items_center()
                .justify_center()
                .child(glyph_px(26.0, || Glyph::Shield, || color(status_warn_fg()))),
        )
        .child(
            apply_type_role(
                text(tr("根证书尚未受信任", "HTTPS Certificate Not Trusted Yet")),
                TypeRole::Title,
            )
            .text_center()
            .text_color(fg_primary()),
        )
        .child(
            apply_type_role(
                text(move || {
                    SharedString::from(guard_hero_subtitle(
                        ca_sig.with(|c| c.trust_status),
                        ui_lang(langs),
                    ))
                }),
                TypeRole::Caption,
            )
            .text_center()
            .text_color(fg_muted()),
        )
}

fn guard_hero_subtitle(status: CaStatusKind, lang: Lang) -> &'static str {
    match (status, lang) {
        (CaStatusKind::InstalledUntrusted, Lang::Zh) => {
            "已安装 zniff CA，但尚未在系统信任设置中启用完全信任，直接解密 HTTPS 会导致应用报错。"
        }
        (CaStatusKind::InstalledUntrusted, Lang::En) => {
            "zniff CA is installed, but Full Trust is not enabled yet. Decrypting HTTPS now may break app connections."
        }
        (_, Lang::Zh) => {
            "尚未安装并信任 zniff CA，直接开启 HTTPS 解密会导致多数应用提示证书错误或断网。"
        }
        (_, Lang::En) => {
            "zniff CA is not installed or trusted yet. Intercepting HTTPS now can cause TLS failures in apps."
        }
    }
}
