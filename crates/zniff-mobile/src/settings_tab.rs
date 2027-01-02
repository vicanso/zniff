//! Settings tab: grouped HTTPS CA management, Session retention/reset, Appearance prefs, and .p12 sheet.
//!
//! ## Motion Inventory
//! - Grouped action rows: `MOTION_PRESS_MS` ease-out press highlight without scale jump.
//! - Switches & Theme segmented control: native spring thumb / critically damped pill slide.

use std::rc::Rc;

use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::{scaled_px, theme_mode_segmented_control};
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, RowTone, RowTrailing, SegmentedTone, TypeRole, UI_WEIGHT_MEDIUM,
    apply_type_role, ui_action_row, ui_col, ui_group_section, ui_group_text,
    ui_grouped_page_column, ui_icon_button, ui_inset_group, ui_pick, ui_row,
    ui_segmented_radio_track, ui_sliding_indicator, ui_switch_row_subtitle, ui_tracked_radio,
    ui_value_slot_row,
};
use zniff_ui::theme::{fg_muted, fg_primary};

use crate::header_actions::{MobileMenuEntry, confirm_destructive};
use crate::host_bridge::MobileDnsMode;
use crate::settings_ca::settings_ca_section;
use crate::settings_p12::p12_sheet_overlay;
use crate::settings_pro::settings_pro_section;
use crate::state::{MobileAppState, PendingMenuSheet};
use crate::state_app_filter::app_filter_summary_label;
use crate::ui_helpers::mobile_tab_scroll_body;

/// Settings root view composed of grouped sections and `.p12` bottom sheet.
pub fn settings_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let split_state = state.clone();
    let col_state = state.clone();
    let commercial_sig = state.pro.commercial_enabled;

    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(mobile_tab_scroll_body(
            move || split_state.is_tablet_split(),
            dynamic(move || {
                let commercial = commercial_sig.get();
                let st = col_state.clone();
                untracked(move || {
                    let mut col = ui_grouped_page_column();
                    if commercial {
                        col = col.child(settings_pro_section(st.clone(), langs));
                    }
                    col.child(settings_ca_section(st.clone(), langs))
                        .child(capture_engine_section(st.clone(), langs))
                        .child(session_section(st.clone(), langs))
                        .child(appearance_section(st, langs))
                        .into_element()
                })
            }),
        ))
        .child(p12_sheet_overlay(state))
}

fn capture_engine_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let filter_supported = state.app_filter.supported;
    let dyn_state = state;

    ui_group_section(
        ui_group_text(tr("抓包网络引擎", "Capture Engine")),
        ui_group_text(tr(
            "调整后在下一次开启抓包时生效；内存超过 50 MB 阈值时将自动切换高开销流为直通。",
            "Changes apply on the next capture start; flows step down to passthrough under 50 MB memory guard.",
        )),
        dynamic(move || {
            let show_target_apps = filter_supported.get();
            let st = dyn_state.clone();
            untracked(move || {
                let mut rows = vec![
                    capture_dns_cell(st.clone(), langs).into_element(),
                    capture_block_quic_row(st.clone()).into_element(),
                ];
                if show_target_apps {
                    rows.push(capture_target_apps_row(st, langs).into_element());
                }
                ui_inset_group(rows).into_element()
            })
        }),
    )
}

fn capture_dns_cell(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    ui_col()
        .w_full()
        .px_4()
        .py_3()
        .gap_2()
        .child(
            apply_type_role(text(tr("DNS 解析模式", "DNS Mode")), TypeRole::Body)
                .text_color(fg_primary()),
        )
        .child(dns_mode_segmented_control(state, langs))
}

fn capture_block_quic_row(state: MobileAppState) -> impl IntoElement {
    let quic_sig = state.block_quic;
    ui_switch_row_subtitle(
        tr("阻止 QUIC (HTTP/3)", "Block QUIC (Force HTTPS)"),
        tr(
            "拦截 UDP:443 促使其回退 HTTPS over TCP，防止漏抓 HTTP/3",
            "Reject UDP:443 to force HTTPS/TCP fallback",
        ),
        false,
        move || quic_sig.get(),
        move |next| state.set_block_quic(next),
    )
}

fn capture_target_apps_row(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let selected_sig = state.app_filter.selected_packages;
    let open_state = state;
    ui_action_row(
        tr("目标应用分流", "Target Apps"),
        RowTone::Default,
        None,
        RowTrailing::None,
    )
    .test_id("settings-target-apps")
    .on_press(move || open_state.open_app_filter_sheet())
    .child(
        ui_row()
            .flex_shrink_0()
            .items_center()
            .gap_1p5()
            .child(
                apply_type_role(
                    text(move || {
                        let count = selected_sig.with(Vec::len);
                        SharedString::from(app_filter_summary_label(count, ui_lang(langs)))
                    }),
                    TypeRole::Body,
                )
                .tabular_nums()
                .number_of_lines(1)
                .text_color(fg_muted()),
            )
            .child(glyph_px(14.0, || Glyph::ChevronRight, || color(fg_muted()))),
    )
}

fn dns_mode_segmented_control(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let dns_sig = state.dns_mode;
    let fake_ref = element_ref();
    let relay_ref = element_ref();
    let target_ref = move || match dns_sig.get() {
        MobileDnsMode::FakeDns => Some(fake_ref),
        MobileDnsMode::RelayAndSnoop => Some(relay_ref),
    };

    let mk_radio = |mode: MobileDnsMode,
                    item_ref: ElementRef,
                    zh: &'static str,
                    en: &'static str,
                    id: &'static str| {
        let st = state.clone();
        ui_tracked_radio(
            item_ref,
            move || dns_sig.get() == mode,
            tr_opt(zh, en),
            move || st.set_dns_mode(mode),
            apply_type_role(text(tr(zh, en)), TypeRole::Caption)
                .text_size(move || scaled_px(13.0))
                .style_with(move |s| {
                    s.font_weight(if dns_sig.get() == mode {
                        FontWeight::SEMIBOLD
                    } else {
                        UI_WEIGHT_MEDIUM
                    })
                })
                .number_of_lines(1)
                .text_color(move || {
                    let _ = langs.get();
                    ui_pick(dns_sig.get() == mode, fg_primary(), fg_muted())
                }),
        )
        .test_id(id)
        .flex_1()
        .min_w(px(0.0))
        .items_stretch()
    };

    ui_segmented_radio_track(tr_opt("DNS 解析模式", "DNS Mode"))
        .w_full()
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
        .child(mk_radio(
            MobileDnsMode::FakeDns,
            fake_ref,
            "FakeDNS（推荐）",
            "FakeDNS",
            "dns-mode-fakedns",
        ))
        .child(mk_radio(
            MobileDnsMode::RelayAndSnoop,
            relay_ref,
            "真实 DNS 嗅探",
            "Relay & Snoop",
            "dns-mode-relay",
        ))
}

fn session_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let redact_sig = state.redact_export;
    let redact_state = state.clone();
    let export_state = state.clone();
    let clear_state = state;

    ui_group_section(
        ui_group_text(tr("会话", "Session")),
        ui_group_text(tr(
            "只保留当前会话；超过内存上限时自动覆盖最早的记录。",
            "Keeps only the current session; the oldest flows are overwritten when memory is full.",
        )),
        ui_inset_group(vec![
            ui_switch_row_subtitle(
                tr("导出时自动脱敏凭证", "Redact Secrets on Export"),
                tr(
                    "自动遮罩 Cookie、Authorization 与常见 Token",
                    "Mask Cookies, Authorization headers, and tokens",
                ),
                false,
                move || redact_sig.get(),
                move |next| redact_state.set_redact_export(next),
            )
            .test_id("settings-redact-export")
            .into_element(),
            ui_action_row(
                tr("导出 HAR", "Export HAR"),
                RowTone::Accent,
                None,
                RowTrailing::None,
            )
            .on_press(move || export_state.export_har_via_host())
            .into_element(),
            ui_action_row(
                tr("清空会话…", "Clear Session…"),
                RowTone::Destructive,
                None,
                RowTrailing::None,
            )
            .on_press(move || {
                let st = clear_state.clone();
                let lang = ui_lang(langs);
                confirm_destructive(
                    &clear_state,
                    t(lang, "清空当前会话？", "Clear this session?"),
                    t(
                        lang,
                        "所有未星标的请求都会被删除，无法恢复。",
                        "All unpinned flows will be removed. This can't be undone.",
                    ),
                    t(lang, "清空", "Clear"),
                    move || st.trigger_clear_session(),
                );
            })
            .into_element(),
        ]),
    )
}

fn appearance_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let theme_state = state.clone();
    let transparency_state = state.clone();
    let lang_state = state.clone();
    let zoom_out_state = state.clone();
    let zoom_in_state = state;
    let prefs = theme_state.appearance;

    let theme_cell = ui_col()
        .w_full()
        .px_4()
        .py_3()
        .gap_2()
        .child(apply_type_role(text(tr("主题", "Theme")), TypeRole::Body).text_color(fg_primary()))
        .child(theme_mode_segmented_control(
            prefs.theme_mode,
            move |mode| theme_state.set_theme_mode(mode),
        ));

    let reduce_transparency_row = ui_switch_row_subtitle(
        tr("降低透明度", "Reduce Transparency"),
        tr(
            "将浮层与弹窗改为实色背景",
            "Use solid backgrounds for sheets and popovers",
        ),
        false,
        move || prefs.reduce_transparency.get(),
        move |next| {
            prefs.reduce_transparency.set(next);
            transparency_state.persist_prefs();
        },
    );

    let language_row = language_menu_row(lang_state, langs);

    let text_size_row = ui_value_slot_row(
        tr("文字大小", "Text Size"),
        ui_row()
            .items_center()
            .gap_4()
            .child(
                apply_type_role(
                    mono(move || SharedString::from(format!("{}%", prefs.ui_zoom.get()))),
                    TypeRole::Body,
                )
                .tabular_nums()
                .text_color(fg_muted()),
            )
            .child(
                ui_icon_button(ButtonVariant::Secondary, ControlSize::Xs)
                    .accessibility_label(tr_opt("减小文字", "Smaller Text"))
                    .on_press(move || {
                        zoom_out_state.appearance.ui_zoom.update(|z| {
                            *z = zniff_ui::appearance::next_zoom_percent(*z, -10);
                        });
                        zoom_out_state.persist_prefs();
                    })
                    .child(glyph_px(13.0, || Glyph::Minus, || color(fg_primary()))),
            )
            .child(
                ui_icon_button(ButtonVariant::Secondary, ControlSize::Xs)
                    .accessibility_label(tr_opt("增大文字", "Larger Text"))
                    .on_press(move || {
                        zoom_in_state.appearance.ui_zoom.update(|z| {
                            *z = zniff_ui::appearance::next_zoom_percent(*z, 10);
                        });
                        zoom_in_state.persist_prefs();
                    })
                    .child(glyph_px(13.0, || Glyph::Plus, || color(fg_primary()))),
            ),
    );

    ui_group_section(
        ui_group_text(tr("外观", "Appearance")),
        None,
        ui_inset_group(vec![
            theme_cell.into_element(),
            reduce_transparency_row.into_element(),
            language_row.into_element(),
            text_size_row.into_element(),
        ]),
    )
}

fn language_menu_row(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let open_state = state;
    ui_action_row(
        tr("语言", "Language"),
        RowTone::Default,
        None,
        RowTrailing::None,
    )
    .on_press(move || {
        let current = ui_lang(langs);
        let st_zh = open_state.clone();
        let st_en = open_state.clone();
        let title = SharedString::from(t(current, "语言", "Language"));
        open_state.pending_menu_sheet.set(Some(PendingMenuSheet {
            tag: Rc::new(()),
            title,
            items: vec![
                MobileMenuEntry::new("简体中文", move || st_zh.set_language(Lang::Zh))
                    .checked(current == Lang::Zh),
                MobileMenuEntry::new("English", move || st_en.set_language(Lang::En))
                    .checked(current == Lang::En),
            ],
        }));
    })
    .child(
        ui_row()
            .flex_shrink_0()
            .items_center()
            .gap_1p5()
            .child(
                apply_type_role(
                    text(move || match ui_lang(langs) {
                        Lang::Zh => SharedString::from("简体中文"),
                        Lang::En => SharedString::from("English"),
                    }),
                    TypeRole::Body,
                )
                .number_of_lines(1)
                .text_color(fg_muted()),
            )
            .child(glyph_px(14.0, || Glyph::ChevronRight, || color(fg_muted()))),
    )
}
