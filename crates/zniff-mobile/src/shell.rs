//! Adaptive Phone + Tablet NSH 0.10 root shell (`NavStack`, `TabBar`, `SplitView`, `ToastStack`).
//!
//! ## Motion Inventory (Design Guides)
//! - Tab switch & press feedback: `MOTION_PRESS_MS` (80ms) ease-out scale / opacity, `reduce_motion()` instant.
//! - Detail page push / pop: native `UINavigationController` / Android predictive-back inside `nav_stack()`.
//! - Filter & action bottom sheet: native spring detent / swipe tracking via `nsh_base::sheet()`.
//! - Master-Detail layout shift (`< 768pt` <-> `>= 768pt`): reactive branch preserving signal-owned selection & drafts.
//! - Modals (Replay / .p12): 110ms interruptible fade/scale via `zniff_ui::kit::ui_modal`.

use nsh_base::{
    ColumnVisibility, ToastTransitionStatus, nav_page, nav_stack, split_view, toast, toast_stack,
};
use nsh_core::mobile::{TabBarItem, tab_bar};
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, ui_lang, ui_langs};
use zniff_ui::kit::{MOTION_PRESS_MS, RADIUS_MD, TOUCH_TARGET_MIN_PT, motion_ms, ui_col, ui_row};
use zniff_ui::theme::{
    accent_blue_soft, accent_blue_text, bg_canvas, bg_chrome, border_strong, fg_muted, fg_primary,
    status_err_bg, status_err_fg,
};

use crate::capture_tab::capture_tab_view;
use crate::detail_page::detail_inspector_view;
use crate::rules_tab::rules_tab_view;
use crate::settings_tab::settings_tab_view;
use crate::state::{MobileAppState, MobileRoute, MobileTab};
use crate::sync_tab::sync_tab_view;
use crate::ui_helpers::mobile_nav_header;

/// Adaptive root view choosing between Phone Tab+NavStack (`< 768pt` or `SizeClass::Compact`)
/// and Tablet SplitView Master-Detail (`>= 768pt`).
pub fn mobile_root_shell(state: MobileAppState) -> impl IntoElement {
    let back_state = state.clone();
    on_back_press(move || back_state.handle_back_action());

    let layout_state = state.clone();
    let toast_state = state.clone();

    view()
        .size_full()
        .bg(bg_canvas())
        .flex_col()
        .on_layout(move |bounds: &nsh_core::geometry::Bounds<Points>| {
            if (layout_state.window_width.get_untracked() - bounds.size.width.0).abs() > 0.5 {
                layout_state.window_width.set(bounds.size.width.0);
            }
        })
        .child(dynamic(move || {
            if state.is_tablet_split() {
                tablet_split_shell(state.clone()).into_element()
            } else {
                phone_navigation_shell(state.clone()).into_element()
            }
        }))
        .child(toast_overlay(toast_state))
}

fn tablet_split_shell(state: MobileAppState) -> impl IntoElement {
    let visibility = signal(ColumnVisibility::All);
    let langs = ui_langs();

    let sidebar_page = nav_page()
        .title(move || tab_title_string(state.active_tab.get(), ui_lang(langs)))
        .header(mobile_nav_header(
            move || SharedString::from(tab_title_string(state.active_tab.get(), ui_lang(langs))),
            None,
            None,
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
    let detail_page = nav_page()
        .title(tr("请求详情", "Flow Detail"))
        .header(mobile_nav_header(tr("请求详情", "Flow Detail"), None, None))
        .child(detail_inspector_view(detail_state));

    split_view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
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
                    st.routes.update(|r| r.truncate(idx.max(1)));
                })
            },
        )))
        .child(phone_bottom_bar_host(state, langs))
}

fn phone_root_tab_page(state: MobileAppState, langs: Signal<Option<Lang>>) -> NavPage {
    nav_page()
        .key("root")
        .title(move || tab_title_string(state.active_tab.get(), ui_lang(langs)))
        .header(mobile_nav_header(
            move || SharedString::from(tab_title_string(state.active_tab.get(), ui_lang(langs))),
            None,
            None,
        ))
        .child(persistent_tab_panels(state))
}

fn phone_detail_page(state: MobileAppState, flow_id: u64) -> NavPage {
    let pop_state = state.clone();
    let back_cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
        pop_state.pop_detail_route();
    });
    let title_state = state.clone();
    let title = move || {
        title_state.detail_flow.with(|opt| match opt {
            Some(snap) if !snap.0.host.is_empty() => format!("{} {}", snap.0.method, snap.0.host),
            _ => format!("Flow #{flow_id}"),
        })
    };
    nav_page()
        .key(format!("flow-{flow_id}"))
        .hides_bottom_bar_when_pushed(true)
        .title(title)
        .header(mobile_nav_header(title, Some(back_cb), None))
        .child(detail_inspector_view(state))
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
                .style_when(move || active.get() != MobileTab::Capture, |s| s.hidden())
                .child(capture_tab_view(state.clone())),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .style_when(move || active.get() != MobileTab::Rules, |s| s.hidden())
                .child(rules_tab_view(state.clone())),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .style_when(move || active.get() != MobileTab::Sync, |s| s.hidden())
                .child(sync_tab_view(state.clone())),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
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
        let count_badge = state.flows.with(|list| {
            if list.is_empty() {
                None
            } else {
                Some(list.len().to_string())
            }
        });
        let mut capture_item = TabBarItem::new(title(MobileTab::Capture)).icon("waveform");
        if let Some(b) = count_badge {
            capture_item = capture_item.badge(b);
        }
        vec![
            capture_item,
            TabBarItem::new(title(MobileTab::Rules)).icon("slider.horizontal.3"),
            TabBarItem::new(title(MobileTab::Sync)).icon("arrow.triangle.2.circlepath"),
            TabBarItem::new(title(MobileTab::Settings)).icon("gearshape"),
        ]
    });

    let bar_state = state.clone();
    let fallback_state = state;

    view()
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
                )
            },
            move || fallback_bottom_tab_bar(fallback_state.clone(), langs),
        ))
}

fn fallback_bottom_tab_bar(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let active = state.active_tab;
    let insets = safe_area();
    let tab_btn = |tab: MobileTab| {
        let st = state.clone();
        let selected = move || active.get() == tab;
        nsh_base::button()
            .flex_1()
            .min_h(move || scaled_px(TOUCH_TARGET_MIN_PT))
            .py_1p5()
            .rounded(px(RADIUS_MD))
            .bg(move || {
                if selected() {
                    accent_blue_soft()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .transition_colors()
            .duration(move || motion_ms(MOTION_PRESS_MS))
            .on_press(move || st.switch_tab(tab))
            .child(
                text(move || SharedString::from(tab_title_string(tab, ui_lang(langs))))
                    .text_size(move || scaled_px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if selected() {
                            accent_blue_text()
                        } else {
                            fg_muted()
                        }
                    }),
            )
    };

    ui_row()
        .w_full()
        .px_2()
        .pt_1p5()
        .pb(px(insets.bottom.0.max(8.0)))
        .gap_1()
        .bg(bg_chrome())
        .border_t_1()
        .border_color(border_strong())
        .child(tab_btn(MobileTab::Capture))
        .child(tab_btn(MobileTab::Rules))
        .child(tab_btn(MobileTab::Sync))
        .child(tab_btn(MobileTab::Settings))
}

fn tablet_sidebar_tab_switcher(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let active = state.active_tab;
    let tab_btn = |tab: MobileTab| {
        let st = state.clone();
        let selected = move || active.get() == tab;
        nsh_base::button()
            .flex_1()
            .min_h(move || scaled_px(TOUCH_TARGET_MIN_PT))
            .px_2()
            .rounded(px(RADIUS_MD))
            .bg(move || {
                if selected() {
                    accent_blue_soft()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .on_press(move || st.switch_tab(tab))
            .child(
                text(move || SharedString::from(tab_title_string(tab, ui_lang(langs))))
                    .text_size(move || scaled_px(12.5))
                    .text_color(move || {
                        if selected() {
                            accent_blue_text()
                        } else {
                            fg_muted()
                        }
                    }),
            )
    };

    ui_row()
        .w_full()
        .px_3()
        .py_2()
        .gap_1()
        .border_b_1()
        .border_color(border_strong())
        .bg(bg_chrome())
        .child(tab_btn(MobileTab::Capture))
        .child(tab_btn(MobileTab::Rules))
        .child(tab_btn(MobileTab::Sync))
        .child(tab_btn(MobileTab::Settings))
}

fn toast_overlay(state: MobileAppState) -> impl IntoElement {
    let toasts = state.toasts;
    let cancel_state = state;
    toast_stack()
        .w(px(320.0))
        .on_cancel(move || {
            cancel_state.dismiss_top_toast();
        })
        .child(each(
            move || toasts.get(),
            |item| item.id,
            move |entry, _| {
                let item = entry.get_untracked();
                toast()
                    .transition_status(ToastTransitionStatus::Present)
                    .child(
                        view()
                            .px_3p5()
                            .py_2p5()
                            .rounded(px(RADIUS_MD))
                            .border_1()
                            .border_color(border_strong())
                            .bg(if item.is_error {
                                status_err_bg()
                            } else {
                                bg_chrome()
                            })
                            .child(
                                text(item.message)
                                    .text_size(move || scaled_px(13.0))
                                    .text_color(if item.is_error {
                                        status_err_fg()
                                    } else {
                                        fg_primary()
                                    }),
                            ),
                    )
            },
        ))
}

fn tab_title_string(tab: MobileTab, lang: Lang) -> String {
    let (zh, en) = tab.title_zh_en();
    match lang {
        Lang::Zh => zh.to_string(),
        Lang::En => en.to_string(),
    }
}
