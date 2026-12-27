//! TLS Decryption Scope bottom sheet (`nsh_base::sheet`): Blacklist vs `only:` Allowlist,
//! Apple/mobile system pinning protection, multiline domain editor, and quick captured-host chips.
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Blacklist <-> Only Decrypt mode toggle: critically damped sliding indicator (`ui_sliding_indicator`)
//!   with semibold/medium font weight transitions; instant under `reduce_motion()`.
//! - Host chips & actions: `MOTION_PRESS_MS` ease-out press highlight without layout jump.

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::kit::{
    RADIUS_SHEET_TOUCH, SegmentedTone, TypeRole, UI_WEIGHT_MEDIUM, apply_type_role,
    bind_escape_while, provide_sheet_surface, touch_sheet_bg, ui_cell_text_input_sized, ui_chip,
    ui_col, ui_group_section, ui_group_text, ui_grouped_page_column, ui_inset_group, ui_pick,
    ui_row, ui_segmented_radio_track, ui_sliding_indicator, ui_switch_row_subtitle,
    ui_touch_sheet_action, ui_touch_sheet_header, ui_tracked_radio,
};
use zniff_ui::theme::{backdrop_scrim, border_divider, fg_muted, fg_primary};

use crate::state::MobileAppState;
use crate::state_tls_bypass::{COMMON_BYPASS_PRESETS, host_in_bypass_text};
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::mobile_sheet_scroll_body;

/// Renders the `TLS Decryption Scope` modal bottom sheet attached to `mobile_root_shell`.
pub fn tls_bypass_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.bypass_sheet_open;
    let esc_st = state.clone();
    let close_st = state.clone();
    let body_st = state.clone();
    let toast_st = state;

    bind_escape_while(
        move || open.get(),
        When::Auto,
        move || {
            esc_st.cancel_tls_bypass_sheet();
        },
    );

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("TLS 解密范围", "TLS Decryption Scope"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整解密范围面板", "Resize TLS decryption sheet"))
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
                close_st.cancel_tls_bypass_sheet();
            }
        })
        .child(dynamic(move || {
            let st = body_st.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(tls_bypass_top_bar(st.clone()))
                    .child(tls_bypass_scroll_body(st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_st, move || open.get()))
}

fn tls_bypass_top_bar(state: MobileAppState) -> impl IntoElement {
    let cancel_st = state.clone();
    let apply_st = state;
    let cancel = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        || false,
        move || {
            cancel_st.cancel_tls_bypass_sheet();
        },
    )
    .test_id("tls-bypass-cancel");
    let apply = ui_touch_sheet_action(
        tr("应用", "Apply"),
        true,
        || false,
        move || {
            apply_st.apply_tls_bypass_sheet();
        },
    )
    .test_id("tls-bypass-apply");

    ui_touch_sheet_header(
        tr("TLS 解密范围", "TLS Decryption"),
        Some(cancel.into_element()),
        Some(apply.into_element()),
    )
}

fn tls_bypass_scroll_body(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let only_sig = state.bypass_sheet.mode_only_draft;
    let pinning_sig = state.bypass_sheet.system_pinning_draft;

    mobile_sheet_scroll_body(
        ui_grouped_page_column()
            .px_4()
            .pb_6()
            .child(bypass_mode_section(only_sig, langs))
            .child(when(
                move || !only_sig.get(),
                move || {
                    ui_group_section(
                        None,
                        None,
                        ui_inset_group(vec![
                            ui_switch_row_subtitle(
                                tr("自动绕过 Apple 推送与 iCloud 钉扎", "Bypass Apple Push & iCloud Pinning"),
                                tr(
                                    "保持推送（APNs）、iCloud 与 App Store 正常联网",
                                    "Keep APNs push, iCloud, and App Store working without TLS errors",
                                ),
                                false,
                                move || pinning_sig.get(),
                                move |next| pinning_sig.set(next),
                            )
                            .into_element(),
                        ]),
                    )
                },
            ))
            .child(bypass_domains_editor_section(state.clone(), langs))
            .child(bypass_quick_chips_section(state, langs)),
    )
}

fn bypass_mode_section(mode_only: Signal<bool>, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let bl_ref = element_ref();
    let only_ref = element_ref();
    let target_ref = move || {
        if mode_only.get() {
            Some(only_ref)
        } else {
            Some(bl_ref)
        }
    };

    let mk_radio = |value: bool,
                    item_ref: ElementRef,
                    zh: &'static str,
                    en: &'static str,
                    id: &'static str| {
        ui_tracked_radio(
            item_ref,
            move || mode_only.get() == value,
            tr_opt(zh, en),
            move || mode_only.set(value),
            apply_type_role(text(tr(zh, en)), TypeRole::Caption)
                .text_size(move || scaled_px(13.0))
                .style_with(move |s| {
                    s.font_weight(if mode_only.get() == value {
                        FontWeight::SEMIBOLD
                    } else {
                        UI_WEIGHT_MEDIUM
                    })
                })
                .number_of_lines(1)
                .text_color(move || {
                    let _ = langs.get();
                    ui_pick(mode_only.get() == value, fg_primary(), fg_muted())
                }),
        )
        .test_id(id)
        .flex_1()
        .min_w(px(0.0))
        .items_stretch()
    };

    ui_group_section(
        ui_group_text(tr("解密策略", "Decryption Strategy")),
        None,
        ui_segmented_radio_track(tr_opt("TLS 解密策略", "TLS Decryption Strategy"))
            .w_full()
            .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
            .child(mk_radio(
                false,
                bl_ref,
                "黑名单直通",
                "Bypass Listed",
                "tls-mode-blacklist",
            ))
            .child(mk_radio(
                true,
                only_ref,
                "白名单解密（only:）",
                "Only Decrypt",
                "tls-mode-only",
            )),
    )
}

fn bypass_domains_editor_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let hosts_sig = state.bypass_sheet.hosts_draft;
    let only_sig = state.bypass_sheet.mode_only_draft;

    let placeholder = move || {
        if only_sig.get() {
            "api.vicanso.dev\nauth.vicanso.dev".to_string()
        } else {
            "api.vicanso.dev\n*.pinned.vicanso.dev".to_string()
        }
    };

    let editor = ui_cell_text_input_sized(
        move || hosts_sig.get(),
        tr("域名列表", "Domain List"),
        placeholder,
        136.0,
        true,
        move |next| hosts_sig.set(next.to_string()),
    )
    .auto_correct(false)
    .auto_capitalize(AutoCapitalize::None)
    .text_size(move || scaled_px(14.0))
    .line_height(move || scaled_px(20.0))
    .style_with(|s| {
        s.font_family(move || {
            nsh_base::theme()
                .font_mono
                .clone()
                .unwrap_or_else(|| "Menlo".into())
        })
    });

    let footer = move || {
        let lang = ui_lang(langs);
        if only_sig.get() {
            SharedString::from(t(
                lang,
                "白名单（only:）模式：仅解密此处列出的域名，其余域名原样直通 TLS；列表为空时安全直通全部 HTTPS（*）。",
                "Only-Decrypt (only:) mode: only listed domains are MITM-decrypted while others pass through untouched; an empty list tunnels all HTTPS (*).",
            ))
        } else {
            SharedString::from(t(
                lang,
                "黑名单直通模式：此处列出的域名（支持 *.example.com 通配）直接透传 TLS，其余域名正常解密。",
                "Blacklist Bypass mode: listed hosts (supports *.example.com wildcards) pass through TLS untouched; all other hosts are decrypted.",
            ))
        }
    };

    ui_group_section(
        ui_group_text(tr(
            "域名（每行或逗号分隔）",
            "Domains (Line or Comma Separated)",
        )),
        Some(footer.into_reactive()),
        ui_inset_group(vec![editor.into_element()]),
    )
}

fn bypass_quick_chips_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let facets_sig = state.facets;
    let only_sig = state.bypass_sheet.mode_only_draft;
    let hosts_sig = state.bypass_sheet.hosts_draft;
    let toggle_st = state;

    let chip_hosts = computed(move || {
        let mut out: Vec<String> =
            facets_sig.with(|f| f.domains.iter().take(10).map(|d| d.label.clone()).collect());
        if !only_sig.get() {
            for preset in COMMON_BYPASS_PRESETS {
                if !out.iter().any(|h| h.eq_ignore_ascii_case(preset)) {
                    out.push((*preset).to_string());
                }
            }
        }
        out
    });

    when(
        move || !chip_hosts.with(Vec::is_empty),
        move || {
            let click_st = toggle_st.clone();
            ui_group_section(
                ui_group_text(move || {
                    SharedString::from(if only_sig.get() {
                        t(
                            ui_lang(langs),
                            "快捷加入已捕获域名",
                            "Quick-Add Captured Hosts",
                        )
                    } else {
                        t(
                            ui_lang(langs),
                            "快捷域名与系统预设",
                            "Captured & Preset Hosts",
                        )
                    })
                }),
                None,
                ui_row().w_full().flex_wrap().gap_2().px_1().child(each(
                    move || chip_hosts.get(),
                    |host| host.clone(),
                    move |item, _| {
                        let host = item.get_untracked();
                        let h_check = host.clone();
                        let h_click = host.clone();
                        let st = click_st.clone();
                        let selected = computed(move || {
                            hosts_sig.with(|raw| host_in_bypass_text(raw, &h_check))
                        });
                        ui_chip(host, move || selected.get(), true).on_press(move || {
                            st.toggle_draft_bypass_host(&h_click);
                        })
                    },
                )),
            )
        },
    )
}
