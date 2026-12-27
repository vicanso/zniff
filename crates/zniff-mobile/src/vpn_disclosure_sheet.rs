//! App Store Guideline 5.4 prominent VPN disclosure & consent bottom sheet (`nsh_base::sheet`).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics (`SheetDetent::Large`).
//! - Header Cancel action (`ui_touch_sheet_action`): `MOTION_PRESS_MS` ease-out opacity feedback.
//! - Primary Agree & Continue CTA (`mobile_cta_button`): `MOTION_PRESS_MS` ease-out highlight & `PRESS_SCALE`;
//!   instant state swaps under `reduce_motion()`.

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_ui::context::{tr, tr_opt};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    RADIUS_SHEET_TOUCH, TypeRole, apply_type_role, bind_escape_while, provide_sheet_surface,
    touch_sheet_bg, ui_col, ui_group_section, ui_group_text, ui_grouped_page_column,
    ui_inset_group, ui_row, ui_touch_sheet_action, ui_touch_sheet_header,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{
    accent_blue_soft, accent_blue_text, backdrop_scrim, border_divider, fg_muted, fg_primary,
    separator_hairline,
};

use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::mobile_cta_button;

/// Bottom sheet presenting mandatory local VPN, CA privacy, and optional desktop sync disclosure
/// before the first `HostCommand::VpnStart`.
pub fn vpn_disclosure_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.vpn_disclosure_open;
    let esc_state = state.clone();
    let change_state = state.clone();
    let footer_state = state.clone();
    let body_state = state.clone();
    let toast_state = state;

    bind_escape_while(
        move || open.get(),
        When::Auto,
        move || esc_state.cancel_vpn_disclosure(),
    );

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("本地 VPN 抓包说明", "Local VPN & Privacy Notice"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt(
            "调整隐私说明面板高度",
            "Resize VPN disclosure sheet",
        ))
        .grabber_style(|s| s.w_full().pt_2().pb_1().items_center().justify_center())
        .grabber_content(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded_full()
                .bg(border_divider()),
        )
        .close_on_swipe(true)
        .close_on_backdrop_press(true)
        .on_open_change(move |ev: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = ev
                && !*next
            {
                change_state.cancel_vpn_disclosure();
            }
        })
        .footer(disclosure_footer(footer_state))
        .child(dynamic(move || {
            let st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(disclosure_top_bar(st))
                    .child(disclosure_scroll_body())
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn disclosure_top_bar(state: MobileAppState) -> impl IntoElement {
    let cancel_btn = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        || false,
        move || state.cancel_vpn_disclosure(),
    )
    .test_id("vpn-disclosure-cancel");

    ui_touch_sheet_header(
        tr("隐私说明", "Privacy Notice"),
        Some(cancel_btn.into_element()),
        None,
    )
}

fn disclosure_scroll_body() -> impl IntoElement {
    let points = ui_inset_group(vec![
        disclosure_point_row(
            Glyph::DeviceMobile,
            "本机虚拟网卡抓包",
            "On-Device Virtual VPN Capture",
            "通过系统虚拟网卡（NEPacketTunnelProvider / 本地 VpnService）拦截的流量仅在本机内存与环形缓冲解析，绝不上传至任何第三方或云端服务器。",
            "Traffic intercepted via the local virtual interface (NEPacketTunnelProvider / local VpnService) is parsed only in on-device memory and the ring buffer, and is never uploaded to any third-party or cloud server.",
        ),
        disclosure_point_row(
            Glyph::Shield,
            "HTTPS 证书安全",
            "HTTPS Certificate Safety",
            "本地独立生成 zniff CA 私钥，仅在用户主动安装并信任根证书后才在设备本地解密 HTTPS。",
            "A unique zniff CA private key is generated locally on this device. HTTPS traffic is decrypted on-device only after you install and trust the root certificate.",
        ),
        disclosure_point_row(
            Glyph::DeviceDesktop,
            "可选桌面协同",
            "Optional Desktop Sync",
            "仅当用户主动扫码配对并开启「桌面桥接 / 同步」时，流量才发往用户指定的局域网或 USB 桌面端。",
            "Traffic is sent to your designated LAN or USB desktop only when you actively pair and enable Desktop Bridge or Sync.",
        ),
    ]);

    let content = ui_grouped_page_column()
        .px_4()
        .pb_6()
        .child(disclosure_hero())
        .child(ui_group_section(
            ui_group_text(tr("数据处理说明", "Data Handling")),
            ui_group_text(tr(
                "点击「同意并继续」后即可在本机创建本地抓包隧道；你可以随时停止抓包，未同意前不会发送任何 VPN 启动请求。",
                "Tap Agree & Continue to allow creating the local capture tunnel. You can stop capture at any time, and no VPN tunnel starts until you agree.",
            )),
            points,
        ));

    scroll()
        .w_full()
        .max_h(move || {
            let insets = safe_area();
            px((window().height.0 - insets.top.0 - insets.bottom.0 - 156.0).max(200.0))
        })
        .child(uncull_nested_scroll(content))
}

fn disclosure_hero() -> impl IntoElement {
    ui_col()
        .w_full()
        .px_2()
        .pt_1()
        .items_center()
        .gap_2p5()
        .child(
            view()
                .w(px(56.0))
                .h(px(56.0))
                .rounded_full()
                .bg(accent_blue_soft())
                .items_center()
                .justify_center()
                .child(glyph_px(
                    28.0,
                    || Glyph::Shield,
                    || color(accent_blue_text()),
                )),
        )
        .child(
            apply_type_role(
                text(tr("本机 VPN 抓包与隐私说明", "Local VPN & Privacy Notice")),
                TypeRole::Title,
            )
            .text_center()
            .text_color(fg_primary()),
        )
        .child(
            apply_type_role(
                text(tr(
                    "首次开启抓包前，请了解本地抓包、证书解密与可选桌面协同的数据边界。",
                    "Review how local capture, HTTPS decryption, and optional desktop sync handle your traffic before first start.",
                )),
                TypeRole::Caption,
            )
            .text_center()
            .text_color(fg_muted()),
        )
}

fn disclosure_point_row(
    icon: Glyph,
    title_zh: &'static str,
    title_en: &'static str,
    body_zh: &'static str,
    body_en: &'static str,
) -> AnyElement {
    ui_row()
        .w_full()
        .px_4()
        .py_3()
        .gap_3()
        .items_start()
        .child(
            view()
                .w(px(32.0))
                .h(px(32.0))
                .rounded_full()
                .bg(accent_blue_soft())
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(glyph_px(16.0, move || icon, || color(accent_blue_text()))),
        )
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    apply_type_role(text(tr(title_zh, title_en)), TypeRole::Body)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                )
                .child(
                    apply_type_role(text(tr(body_zh, body_en)), TypeRole::Caption)
                        .text_color(fg_muted()),
                ),
        )
        .into_element()
}

fn disclosure_footer(state: MobileAppState) -> impl IntoElement {
    ui_col()
        .w_full()
        .bg(touch_sheet_bg())
        .child(view().w_full().h(px(0.5)).bg(separator_hairline()))
        .child(
            view()
                .w_full()
                .px_4()
                .pt_3()
                .pb(move || px(safe_area().bottom.0.max(16.0)))
                .child(
                    mobile_cta_button(tr("同意并继续", "Agree & Continue"), move || {
                        state.accept_vpn_disclosure();
                    })
                    .test_id("vpn-disclosure-agree"),
                ),
        )
}
