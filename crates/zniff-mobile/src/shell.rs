//! Adaptive Phone + Tablet NSH 0.11 root shell (`NavStack`, `TabBar`, `SplitView`, `ToastStack`).
//!
//! ## Motion Inventory (Design Guides)
//! - Tab switch & press feedback: `MOTION_PRESS_MS` (90ms) ease-out background/opacity, `ui_sliding_indicator` (`apple_spring_snappy`) on tablet split switcher; `reduce_motion()` instant.
//! - Detail page push / pop: native `UINavigationController` / Android predictive-back inside `nav_stack()`.
//! - Filter, replay, .p12, and action bottom sheets: native spring detent / swipe tracking via `nsh_base::sheet()`.
//! - Master-Detail layout shift (`< 768pt` <-> `>= 768pt`): reactive branch preserving signal-owned selection & drafts.
//! - Destructive alerts: native `UIAlertController` / Android `AlertDialog` via `nsh_base::alert_dialog()`.
//! - Toasts: `apple_spring_smooth()` critically damped enter/exit via `ui_toast_card`.

use std::rc::Rc;

use nsh_base::{ColumnVisibility, SplitColumnWidth, nav_page, nav_stack, split_view};
use nsh_core::EllipsizeMode;
use nsh_core::mobile::{TabBarItem, tab_bar};
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    SegmentedTone, UI_WEIGHT_MEDIUM, ui_col, ui_pick, ui_row, ui_segmented_tabs_track,
    ui_sliding_indicator, ui_tracked_tab,
};
use zniff_ui::theme::{bg_chrome, bg_grouped, bg_plain, fg_muted, fg_primary, separator_hairline};

use crate::android_ca_guide_sheet::android_ca_guide_sheet_overlay;
use crate::app_filter_sheet::app_filter_sheet_overlay;
use crate::ca_onboarding::ca_guard_sheet_overlay;
use crate::capture_tab::capture_tab_view;
use crate::detail_page::detail_inspector_view;
use crate::header_actions::{
    MobileHeaderButton, MobileMenuEntry, confirm_destructive, fallback_header_buttons,
    mobile_menu_sheet_host, native_header_items,
};
use crate::quick_rule_sheet::quick_rule_sheet_overlay;
use crate::replay_modal::replay_modal_overlay;
use crate::rules_tab::rules_tab_view;
use crate::settings_tab::settings_tab_view;
use crate::state::{MobileAppState, MobileRoute, MobileTab};
use crate::sync_tab::sync_tab_view;
use crate::tls_bypass_sheet::tls_bypass_sheet_overlay;
use crate::toast_host::mobile_root_toast_host;
use crate::ui_helpers::mobile_nav_header;
use crate::vpn_disclosure_sheet::vpn_disclosure_sheet_overlay;

/// Adaptive root view choosing between Phone Tab+NavStack (`< 768pt` or `SizeClass::Compact`)
/// and Tablet SplitView Master-Detail (`>= 768pt`).
pub fn mobile_root_shell(state: MobileAppState) -> impl IntoElement {
    let back_guard_state = state.clone();
    let back_press_state = state.clone();

    let bg_state = state.clone();
    let layout_state = state.clone();
    let disclosure_state = state.clone();
    let guard_state = state.clone();
    let ca_guide_state = state.clone();
    let app_filter_state = state.clone();
    let bypass_state = state.clone();
    let quick_rule_state = state.clone();
    let replay_state = state.clone();
    let menu_sheet_state = state.clone();
    let toast_state = state.clone();

    view()
        .size_full()
        .bg(move || {
            if bg_state.active_tab.get() == MobileTab::Capture {
                bg_plain()
            } else {
                bg_grouped()
            }
        })
        .flex_col()
        .on_layout(move |bounds: &nsh_core::geometry::Bounds<Points>| {
            if (layout_state.window_width.get_untracked() - bounds.size.width.0).abs() > 0.5 {
                layout_state.window_width.set(bounds.size.width.0);
            }
            if layout_state.is_tablet_split_untracked() {
                layout_state.refresh_detail_if_dirty();
            }
        })
        .child(when(
            move || back_guard_state.has_custom_back_overlay(),
            move || {
                let s = back_press_state.clone();
                on_back_press(move || s.handle_back_action());
                view().absolute().size(px(0.0))
            },
        ))
        .child(dynamic(move || {
            if state.is_tablet_split() {
                tablet_split_shell(state.clone()).into_element()
            } else {
                phone_navigation_shell(state.clone()).into_element()
            }
        }))
        .child(vpn_disclosure_sheet_overlay(disclosure_state))
        .child(ca_guard_sheet_overlay(guard_state))
        .child(android_ca_guide_sheet_overlay(ca_guide_state))
        .child(app_filter_sheet_overlay(app_filter_state))
        .child(tls_bypass_sheet_overlay(bypass_state))
        .child(quick_rule_sheet_overlay(quick_rule_state))
        .child(replay_modal_overlay(replay_state))
        .child(mobile_menu_sheet_host(menu_sheet_state))
        .child(mobile_root_toast_host(toast_state))
}

fn tablet_split_shell(state: MobileAppState) -> impl IntoElement {
    let visibility = signal(ColumnVisibility::All);
    let langs = ui_langs();
    let title_state = state.clone();
    let hdr_state = state.clone();
    let android_state = state.clone();
    let fallback_state = state.clone();
    let fallback_title_state = state.clone();
    let hdr_bg_state = state.clone();

    let sidebar_page = nav_page()
        .header_shadow_visible(false)
        .header_style_with(move |s| {
            s.bg(if hdr_bg_state.active_tab.get() == MobileTab::Capture {
                bg_plain()
            } else {
                bg_grouped()
            })
        })
        .title(move || tab_title_string(title_state.active_tab.get(), ui_lang(langs)))
        .header_right_items(move || {
            native_header_items(&hdr_state, tab_header_buttons(&hdr_state, langs))
        })
        .header_right(when(
            || !matches!(os(), nsh_core::platform::Os::Ios),
            move || {
                let s = android_state.clone();
                fallback_header_buttons(move || tab_header_buttons(&s, langs))
            },
        ))
        .header(mobile_nav_header(
            move || {
                SharedString::from(tab_title_string(
                    fallback_title_state.active_tab.get(),
                    ui_lang(langs),
                ))
            },
            None,
            Some(
                fallback_header_buttons(move || tab_header_buttons(&fallback_state, langs))
                    .into_element(),
            ),
        ))
        .child(
            ui_col()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(tablet_sidebar_tab_switcher(state.clone(), langs))
                .child(persistent_tab_panels(state.clone())),
        );

    let detail_state = state.clone();
    let detail_native_state = state.clone();
    let detail_android_state = state.clone();
    let detail_fallback_state = state;
    let detail_page = nav_page()
        .header_shadow_visible(false)
        .header_style_with(|s| s.bg(bg_grouped()))
        .title(tr("请求详情", "Flow Detail"))
        .header_right_items(move || {
            native_header_items(
                &detail_native_state,
                detail_header_buttons(&detail_native_state, langs),
            )
        })
        .header_right(when(
            || !matches!(os(), nsh_core::platform::Os::Ios),
            move || {
                let s = detail_android_state.clone();
                fallback_header_buttons(move || detail_header_buttons(&s, langs))
            },
        ))
        .header(mobile_nav_header(
            tr("请求详情", "Flow Detail"),
            None,
            Some(
                fallback_header_buttons(move || {
                    detail_header_buttons(&detail_fallback_state, langs)
                })
                .into_element(),
            ),
        ))
        .child(
            view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bg(bg_grouped())
                .child(detail_inspector_view(detail_state)),
        );

    split_view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .sidebar_width(
            SplitColumnWidth::new()
                .min(px(280.0))
                .ideal(px(340.0))
                .max(px(440.0)),
        )
        .column_visibility(move || Some(visibility.get()))
        .on_column_visibility_change(move |next: &ColumnVisibility| visibility.set(*next))
        .sidebar(nav_stack().flex_1().child(sidebar_page))
        .detail(nav_stack().flex_1().child(detail_page))
}

fn phone_navigation_shell(state: MobileAppState) -> impl IntoElement {
    let routes = state.routes;
    let langs = ui_langs();
    let stack_state = state.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(nav_stack().flex_1().min_h(px(0.0)).w_full().child(each(
            move || routes.get().into_iter().enumerate().collect::<Vec<_>>(),
            |(_, r)| format!("{r:?}"),
            move |entry, _| {
                let (idx, route) = entry.get_untracked();
                let st = stack_state.clone();
                let page = match route {
                    MobileRoute::Root => phone_root_tab_page(st.clone(), langs),
                    MobileRoute::FlowDetail(flow_id) => phone_detail_page(st.clone(), flow_id),
                };
                page.on_dismiss(move |_: &()| {
                    st.replay_open.set(false);
                    st.routes.update(|r| r.truncate(idx.max(1)));
                })
            },
        )))
        .child(phone_bottom_bar_host(state, langs))
}

fn phone_root_tab_page(state: MobileAppState, langs: Signal<Option<Lang>>) -> NavPage {
    let title_state = state.clone();
    let hdr_state = state.clone();
    let android_state = state.clone();
    let fallback_state = state.clone();
    let fallback_title_state = state.clone();
    let hdr_bg_state = state.clone();
    nav_page()
        .key("root")
        .header_shadow_visible(false)
        .header_style_with(move |s| {
            s.bg(if hdr_bg_state.active_tab.get() == MobileTab::Capture {
                bg_plain()
            } else {
                bg_grouped()
            })
        })
        .title(move || tab_title_string(title_state.active_tab.get(), ui_lang(langs)))
        .header_right_items(move || {
            native_header_items(&hdr_state, tab_header_buttons(&hdr_state, langs))
        })
        .header_right(when(
            || !matches!(os(), nsh_core::platform::Os::Ios),
            move || {
                let s = android_state.clone();
                fallback_header_buttons(move || tab_header_buttons(&s, langs))
            },
        ))
        .header(mobile_nav_header(
            move || {
                SharedString::from(tab_title_string(
                    fallback_title_state.active_tab.get(),
                    ui_lang(langs),
                ))
            },
            None,
            Some(
                fallback_header_buttons(move || tab_header_buttons(&fallback_state, langs))
                    .into_element(),
            ),
        ))
        .child(persistent_tab_panels(state))
}

fn phone_detail_page(state: MobileAppState, flow_id: u64) -> NavPage {
    let pop_state = state.clone();
    let back_cb: Rc<dyn Fn()> = Rc::new(move || {
        pop_state.pop_detail_route();
    });
    let title_state = state.clone();
    let hdr_state = state.clone();
    let android_state = state.clone();
    let fallback_state = state.clone();
    let langs = ui_langs();
    let title = move || {
        let lang = ui_lang(langs);
        title_state.detail_flow.with(|opt| match opt {
            Some(snap) if !snap.0.host.is_empty() => format!("{} {}", snap.0.method, snap.0.host),
            _ => match lang {
                Lang::Zh => format!("请求 #{flow_id}"),
                Lang::En => format!("Flow #{flow_id}"),
            },
        })
    };
    nav_page()
        .key(format!("flow-{flow_id}"))
        .hides_bottom_bar_when_pushed(true)
        .header_shadow_visible(false)
        .header_style_with(|s| s.bg(bg_grouped()))
        .title(title)
        .header_right_items(move || {
            native_header_items(&hdr_state, detail_header_buttons(&hdr_state, langs))
        })
        .header_right(when(
            || !matches!(os(), nsh_core::platform::Os::Ios),
            move || {
                let s = android_state.clone();
                fallback_header_buttons(move || detail_header_buttons(&s, langs))
            },
        ))
        .header(mobile_nav_header(
            title,
            Some(back_cb),
            Some(
                fallback_header_buttons(move || detail_header_buttons(&fallback_state, langs))
                    .into_element(),
            ),
        ))
        .child(
            view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bg(bg_grouped())
                .child(detail_inspector_view(state)),
        )
}

fn tab_header_buttons(
    state: &MobileAppState,
    langs: Signal<Option<Lang>>,
) -> Vec<MobileHeaderButton> {
    let lang = ui_lang(langs);
    match state.active_tab.get() {
        MobileTab::Capture => capture_tab_header_buttons(state, lang),
        MobileTab::Rules => rules_tab_header_buttons(state, lang),
        MobileTab::Sync | MobileTab::Settings => Vec::new(),
    }
}

fn capture_tab_header_buttons(state: &MobileAppState, lang: Lang) -> Vec<MobileHeaderButton> {
    let poll_st = state.clone();
    let marker_st = state.clone();
    let sample_st = state.clone();
    let har_redacted_st = state.clone();
    let har_raw_st = state.clone();
    let clear_st = state.clone();
    vec![MobileHeaderButton::Menu {
        key: "capture-more",
        sf_symbol: "ellipsis.circle",
        glyph: Glyph::Ellipsis,
        label: SharedString::from(t(lang, "更多操作", "More")),
        items: vec![
            MobileMenuEntry::new(t(lang, "刷新", "Refresh"), move || poll_st.poll_ring())
                .symbol("arrow.clockwise", Glyph::Refresh),
            MobileMenuEntry::new(t(lang, "插入分隔标记", "Insert Marker"), move || {
                let _ = marker_st.insert_session_marker(None);
            })
            .symbol("bookmark", Glyph::Plus),
            MobileMenuEntry::new(
                t(lang, "载入示例会话", "Load Sample Session"),
                move || sample_st.load_sample_session(),
            )
            .symbol("tray.and.arrow.down", Glyph::List),
            MobileMenuEntry::new(
                t(lang, "导出会话 HAR（脱敏）", "Export HAR (Redacted)"),
                move || har_redacted_st.export_session_har_with_redact(true),
            )
            .symbol("lock.doc", Glyph::Download),
            MobileMenuEntry::new(t(lang, "导出原始 HAR", "Export Raw HAR"), move || {
                har_raw_st.export_session_har_with_redact(false)
            })
            .symbol("square.and.arrow.up", Glyph::Download),
            MobileMenuEntry::new(t(lang, "清空会话…", "Clear Session…"), move || {
                let st = clear_st.clone();
                let l = st.lang();
                confirm_destructive(
                    &clear_st,
                    t(l, "清空当前会话？", "Clear this session?"),
                    t(
                        l,
                        "所有未星标的请求都会被删除，无法恢复。",
                        "All unpinned flows will be removed. This can't be undone.",
                    ),
                    t(l, "清空", "Clear"),
                    move || st.trigger_clear_session(),
                );
            })
            .symbol("trash", Glyph::Trash)
            .destructive(true),
        ],
    }]
}

fn rules_tab_header_buttons(state: &MobileAppState, lang: Lang) -> Vec<MobileHeaderButton> {
    let apply_st = state.clone();
    let save_st = state.clone();
    let new_st = state.clone();
    let ex_st = state.clone();
    let clear_st = state.clone();
    let dirty = state.rules_dirty.get();
    let has_workspace_rules = state.rules_text.with(|txt| !txt.trim().is_empty());
    let mut items = Vec::new();
    if has_workspace_rules {
        items.push(
            MobileMenuEntry::new(
                t(lang, "保存为分组…", "Save as Group…"),
                move || save_st.open_save_workspace_as_group(),
            )
            .symbol("folder.badge.plus", Glyph::Plus),
        );
    }
    items.push(
        MobileMenuEntry::new(
            t(lang, "新建规则分组…", "New Rule Group…"),
            move || new_st.open_new_rule_group(),
        )
        .symbol("plus.circle", Glyph::Plus),
    );
    items.push(
        MobileMenuEntry::new(
            t(lang, "全部规则示例…", "Browse Rule Examples…"),
            move || ex_st.rule_group_sheet.examples_open.set(true),
        )
        .symbol("list.bullet.rectangle", Glyph::List),
    );
    items.push(
        MobileMenuEntry::new(t(lang, "清空规则…", "Clear Rules…"), move || {
            let st = clear_st.clone();
            let l = st.lang();
            confirm_destructive(
                &clear_st,
                t(l, "清空规则？", "Clear all rules?"),
                t(
                    l,
                    "当前工作区编辑的所有规则将被清空。",
                    "All rules in the editor will be cleared.",
                ),
                t(l, "清空", "Clear"),
                move || st.clear_rules_workspace(),
            );
        })
        .symbol("trash", Glyph::Trash)
        .destructive(true),
    );
    vec![
        MobileHeaderButton::Menu {
            key: "rules-more",
            sf_symbol: "ellipsis.circle",
            glyph: Glyph::Ellipsis,
            label: SharedString::from(t(lang, "更多操作", "More")),
            items,
        },
        MobileHeaderButton::Text {
            key: "rules-apply",
            label: SharedString::from(t(lang, "应用", "Apply")),
            disabled: !dirty,
            on_press: Rc::new(move || apply_st.reload_rules_on_vpn()),
        },
    ]
}

fn detail_header_buttons(
    state: &MobileAppState,
    langs: Signal<Option<Lang>>,
) -> Vec<MobileHeaderButton> {
    let lang = ui_lang(langs);
    let Some(snap) = state.detail_flow.get() else {
        return Vec::new();
    };
    let pinned = snap.0.pinned;
    let flow_id = snap.0.id;
    let has_host = !snap.0.host.trim().is_empty() && !snap.0.is_marker();
    let pin_st = state.clone();
    let rule_st = state.clone();
    let curl_st = state.clone();
    let url_st = state.clone();
    let har_redacted_st = state.clone();
    let har_raw_st = state.clone();
    let mut items = Vec::with_capacity(5);
    if has_host {
        items.push(
            MobileMenuEntry::new(
                t(lang, "为此请求创建规则…", "Create Rule for Flow…"),
                move || rule_st.open_quick_rule_for_flow(flow_id),
            )
            .symbol("wand.and.stars", Glyph::RuleRewrite),
        );
    }
    items.extend([
        MobileMenuEntry::new(t(lang, "复制 cURL", "Copy cURL"), move || {
            curl_st.copy_selected_curl()
        })
        .symbol("doc.on.doc", Glyph::Copy),
        MobileMenuEntry::new(t(lang, "复制 URL", "Copy URL"), move || {
            url_st.copy_selected_url()
        })
        .symbol("link", Glyph::Copy),
        MobileMenuEntry::new(
            t(lang, "导出此请求 HAR（脱敏）", "Export Flow HAR (Redacted)"),
            move || har_redacted_st.export_selected_har_with_redact(true),
        )
        .symbol("lock.doc", Glyph::Download),
        MobileMenuEntry::new(
            t(lang, "导出此请求原始 HAR", "Export Flow HAR (Raw)"),
            move || har_raw_st.export_selected_har_with_redact(false),
        )
        .symbol("square.and.arrow.up", Glyph::Download),
    ]);
    vec![
        MobileHeaderButton::Symbol {
            key: "detail-pin",
            sf_symbol: if pinned { "star.fill" } else { "star" },
            glyph: if pinned {
                Glyph::StarFilled
            } else {
                Glyph::Star
            },
            label: SharedString::from(if pinned {
                t(lang, "取消星标", "Unpin")
            } else {
                t(lang, "星标", "Pin")
            }),
            active: pinned,
            on_press: Rc::new(move || pin_st.toggle_selected_pin()),
        },
        MobileHeaderButton::Menu {
            key: "detail-more",
            sf_symbol: "ellipsis.circle",
            glyph: Glyph::Ellipsis,
            label: SharedString::from(t(lang, "更多操作", "More")),
            items,
        },
    ]
}

/// Mounts all 4 primary tabs simultaneously and hides inactive panels so draft text & scroll state survive switching.
fn persistent_tab_panels(state: MobileAppState) -> impl IntoElement {
    let active = state.active_tab;
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bg(bg_plain())
                .style_when(move || active.get() != MobileTab::Capture, |s| s.hidden())
                .child(capture_tab_view(state.clone())),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bg(bg_grouped())
                .style_when(move || active.get() != MobileTab::Rules, |s| s.hidden())
                .child(rules_tab_view(state.clone())),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bg(bg_grouped())
                .style_when(move || active.get() != MobileTab::Sync, |s| s.hidden())
                .child(sync_tab_view(state.clone())),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bg(bg_grouped())
                .style_when(move || active.get() != MobileTab::Settings, |s| s.hidden())
                .child(settings_tab_view(state)),
        )
}

fn phone_bottom_bar_host(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let active = state.active_tab;
    let route_len = computed(move || state.routes.with(Vec::len));
    let tab_items = computed(move || {
        let lang = ui_lang(langs);
        let title = |tab: MobileTab| -> String { tab_title_string(tab, lang) };
        vec![
            TabBarItem::new(title(MobileTab::Capture)).icon("waveform"),
            TabBarItem::new(title(MobileTab::Rules)).icon("slider.horizontal.3"),
            TabBarItem::new(title(MobileTab::Sync)).icon("arrow.triangle.2.circlepath"),
            TabBarItem::new(title(MobileTab::Settings)).icon("gearshape"),
        ]
    });

    let bar_state = state.clone();
    let fallback_state = state;

    view()
        .test_id("mobile-tab-bar")
        .on_press(|| {})
        .w_full()
        .style_when(move || route_len.get() > 1, |s| s.hidden())
        .child(
            tab_bar()
                .items(move || tab_items.get())
                .selected_index(move || active.get().index())
                .hidden(move || route_len.get() > 1)
                .on_change(move |idx: &u32| {
                    bar_state.switch_tab(MobileTab::from_index(*idx));
                }),
        )
        .child(when(
            || {
                !matches!(
                    os(),
                    nsh_core::platform::Os::Ios | nsh_core::platform::Os::Android
                ) || std::env::var_os("ZNIFF_MOBILE_FALLBACK_TABS").is_some()
            },
            move || mobile_tab_strip(fallback_state.clone(), langs, true),
        ))
}

fn tablet_sidebar_tab_switcher(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    mobile_tab_strip(state, langs, false)
}

fn tab_glyph(tab_kind: MobileTab) -> Glyph {
    match tab_kind {
        MobileTab::Capture => Glyph::Globe,
        MobileTab::Rules => Glyph::RuleRewrite,
        MobileTab::Sync => Glyph::Refresh,
        MobileTab::Settings => Glyph::Sliders,
    }
}

fn mobile_tab_strip(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
    bottom_bar: bool,
) -> impl IntoElement {
    let active = state.active_tab;
    let insets = safe_area();
    let (r_cap, r_rules, r_sync, r_set) =
        (element_ref(), element_ref(), element_ref(), element_ref());
    let target_ref = move || match active.get() {
        MobileTab::Capture => Some(r_cap),
        MobileTab::Rules => Some(r_rules),
        MobileTab::Sync => Some(r_sync),
        MobileTab::Settings => Some(r_set),
    };
    let all_tabs = [
        (MobileTab::Capture, r_cap),
        (MobileTab::Rules, r_rules),
        (MobileTab::Sync, r_sync),
        (MobileTab::Settings, r_set),
    ];

    let mut track = ui_segmented_tabs_track(tr_opt("主导航标签", "Primary Tabs"))
        .w_full()
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Card));

    for (tab_kind, item_ref) in all_tabs {
        let st = state.clone();
        let selected = move || active.get() == tab_kind;
        track = track.child(
            ui_tracked_tab(
                item_ref,
                selected,
                move || st.switch_tab(tab_kind),
                ui_row()
                    .gap_1p5()
                    .items_center()
                    .child(glyph_px(
                        13.0,
                        move || tab_glyph(tab_kind),
                        move || color(ui_pick(selected(), fg_primary(), fg_muted())),
                    ))
                    .child(
                        text(move || {
                            SharedString::from(tab_title_string(tab_kind, ui_lang(langs)))
                        })
                        .text_size(move || scaled_px(13.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .style_with(move |s| {
                            s.font_weight(if selected() {
                                FontWeight::SEMIBOLD
                            } else {
                                UI_WEIGHT_MEDIUM
                            })
                        })
                        .text_color(move || ui_pick(selected(), fg_primary(), fg_muted())),
                    ),
            )
            .flex_1()
            .min_w(px(0.0))
            .items_stretch(),
        );
    }

    let padded = view().w_full().bg(bg_chrome()).child(track);
    let strip = if bottom_bar {
        padded.px_3().pt_2().pb(px(insets.bottom.0.max(8.0)))
    } else {
        padded.px_3().py_2()
    };

    if bottom_bar {
        ui_col()
            .w_full()
            .child(view().w_full().h(px(0.5)).bg(separator_hairline()))
            .child(strip)
    } else {
        ui_col()
            .w_full()
            .child(strip)
            .child(view().w_full().h(px(0.5)).bg(separator_hairline()))
    }
}

fn tab_title_string(tab: MobileTab, lang: Lang) -> String {
    let (zh, en) = tab.title_zh_en();
    match lang {
        Lang::Zh => zh.to_string(),
        Lang::En => en.to_string(),
    }
}
