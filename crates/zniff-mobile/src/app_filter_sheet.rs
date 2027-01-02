//! Android per-app VPN capture filter bottom sheet (`github` full picker vs `play` manual IDs).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Row & button press feedback: `MOTION_PRESS_MS` ease-out highlight without layout jump.

use std::hash::Hash;

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::{EllipsizeMode, keymap::When, prelude::*};
use zniff_core::i18n::Lang;
use zniff_ui::a11y::apply_focus_ring;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::*;
use zniff_ui::theme::*;

use crate::host_bridge::CapturableAppEntry;
use crate::state::MobileAppState;
use crate::state_app_filter::{AppFilterSheetSignals, app_filter_selection_header};
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::{empty_cell_row, mobile_sheet_scroll_body};

/// Renders the `Target Apps` per-app VPN capture filter bottom sheet attached to `mobile_root_shell`.
pub fn app_filter_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.app_filter.open;
    let (esc_st, close_st, body_st) = (state.clone(), state.clone(), state.clone());
    bind_escape_while(
        move || open.get(),
        When::Auto,
        move || esc_st.close_app_filter_sheet(),
    );
    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("目标应用分流", "Target Apps"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整目标应用面板", "Resize target apps sheet"))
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
            if let SheetEvent::OpenChange(false, _) = ev {
                close_st.close_app_filter_sheet();
            }
        })
        .child(dynamic(move || {
            let st = body_st.clone();
            untracked(move || build_sheet_content(st).into_element())
        }))
        .child(mobile_modal_toast_host(state, move || open.get()))
}

fn build_sheet_content(state: MobileAppState) -> impl IntoElement {
    provide_sheet_surface();
    let (langs, af, saving) = (ui_langs(), state.app_filter, state.app_filter.saving);
    let (cancel_st, save_st, scroll_st) = (state.clone(), state.clone(), state);
    let cancel = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        move || saving.get(),
        move || cancel_st.close_app_filter_sheet(),
    )
    .test_id("app-filter-cancel");
    let save = ui_touch_sheet_action(
        tr("保存", "Save"),
        true,
        move || saving.get(),
        move || save_st.save_app_filter_sheet(),
    )
    .test_id("app-filter-save");
    let header = ui_touch_sheet_header(
        tr("目标应用分流", "Target Apps"),
        Some(cancel.into_element()),
        Some(save.into_element()),
    );
    let body = mobile_sheet_scroll_body(ui_grouped_page_column().px_4().pb_6().child(dynamic(
        move || {
            let (full, b_st) = (af.full_list.get(), scroll_st.clone());
            untracked(move || {
                if full {
                    github_app_filter_body(b_st, langs).into_element()
                } else {
                    play_app_filter_body(b_st, langs).into_element()
                }
            })
        },
    )));
    ui_col().w_full().child(header).child(body)
}

fn separated_list_card<T, K, R>(
    items: impl Fn() -> Vec<T> + 'static,
    key_fn: impl Fn(&T) -> K + 'static,
    placeholder: impl IntoElement,
    row_fn: impl Fn(T) -> R + 'static,
) -> View
where
    T: Clone + PartialEq + 'static,
    K: Hash + Eq + Clone + 'static,
    R: IntoElement + 'static,
{
    view()
        .w_full()
        .flex_col()
        .rounded(px(RADIUS_GROUP_TOUCH))
        .bg(touch_grouped_cell_bg())
        .overflow_hidden()
        .child(placeholder)
        .child(each(
            move || items().into_iter().enumerate().collect::<Vec<_>>(),
            move |(_, item)| key_fn(item),
            move |entry, _| {
                let (_, item) = entry.get_untracked();
                ui_col()
                    .w_full()
                    .child(when(move || entry.get().0 > 0, ui_list_separator))
                    .child(row_fn(item))
            },
        ))
}

fn reset_all_apps_row(af: AppFilterSheetSignals) -> nsh_base::ButtonElement {
    ui_action_row(
        tr("重置为全部应用", "All Apps"),
        RowTone::Accent,
        None,
        RowTrailing::None,
    )
    .test_id("app-filter-reset-all")
    .disabled(move || af.draft_packages.with(Vec::is_empty))
    .on_press(move || {
        af.draft_packages.set(Vec::new());
        af.package_error.set(None);
    })
}

fn tail_text(txt: Text, col: AdaptiveColor) -> Text {
    txt.number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_color(col)
}

fn github_app_filter_body(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let af = state.app_filter;
    let search_input = ui_cell_text_input(
        move || af.search_query.get(),
        tr("搜索应用", "Search Apps"),
        tr("搜索应用名称或包名…", "Search app name or package ID…"),
        move |next| af.search_query.set(next.to_string()),
    )
    .test_id("app-filter-search");
    let hide_sys_row = ui_switch_row_subtitle(
        tr("隐藏系统应用", "Hide System Apps"),
        tr("仅显示用户安装的应用", "Show user-installed apps only"),
        false,
        move || af.hide_system.get(),
        move |next| af.hide_system.set(next),
    )
    .test_id("app-filter-hide-system");
    let controls = ui_inset_group(vec![
        search_input.into_element(),
        hide_sys_row.into_element(),
        reset_all_apps_row(af).into_element(),
    ]);
    ui_col()
        .w_full()
        .gap_6()
        .child(ui_group_section(
            ui_group_text(tr("应用检索", "Filter Apps")),
            None,
            controls,
        ))
        .child(github_apps_list_section(state, langs))
}

fn github_apps_list_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let af = state.app_filter;
    let filtered = computed(move || {
        let q = af.search_query.with(|s| s.trim().to_ascii_lowercase());
        let hide = af.hide_system.get();
        af.apps.with(|apps| {
            apps.iter()
                .filter(|e| !(hide && e.is_system))
                .filter(|e| {
                    q.is_empty()
                        || e.display_name.to_ascii_lowercase().contains(&q)
                        || e.package_name.to_ascii_lowercase().contains(&q)
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let placeholder = ui_col()
        .w_full()
        .child(when(
            move || af.loading.get() && af.apps.with(Vec::is_empty),
            move || empty_cell_row(tr("正在读取已安装应用…", "Loading installed apps…")),
        ))
        .child(when(
            move || !af.loading.get() && filtered.with(Vec::is_empty),
            move || {
                let empty = tr("未找到匹配的应用", "No matching apps");
                empty_cell_row(move || -> SharedString {
                    af.load_error
                        .get()
                        .map_or_else(|| empty().into(), Into::into)
                })
            },
        ));
    let list_card = separated_list_card(
        move || filtered.get(),
        |e| e.package_name.clone(),
        placeholder,
        move |entry| github_app_row(state.clone(), entry, af.draft_packages),
    );
    let hdr = move || {
        SharedString::from(app_filter_selection_header(
            af.draft_packages.with(Vec::len),
            ui_lang(langs),
        ))
    };
    let ftr = tr(
        "未选择任何应用时将抓包全部流量；勾选后仅拦截所选应用。",
        "Leave all unchecked to capture all apps; when selected, only checked apps route through VPN.",
    );
    ui_group_section(ui_group_text(hdr), ui_group_text(ftr), list_card)
}

fn github_app_row(
    state: MobileAppState,
    entry: CapturableAppEntry,
    draft_sig: Signal<Vec<String>>,
) -> impl IntoElement {
    let pkg = entry.package_name;
    let (pkg_c, pkg_p, pkg_l) = (pkg.clone(), pkg.clone(), pkg.clone());
    let (display, is_sys) = (entry.display_name, entry.is_system);
    let sel = computed(move || draft_sig.with(|list| list.iter().any(|p| p == &pkg_c)));
    let name_el = tail_text(apply_type_role(text(display), TypeRole::Body), fg_primary())
        .flex_shrink_1()
        .min_w(px(0.0));
    let title_row = ui_row()
        .w_full()
        .gap_1p5()
        .items_center()
        .child(name_el)
        .child(when(
            move || is_sys,
            || ui_badge(tr("系统", "System"), BadgeTone::Neutral),
        ));
    let pkg_el = tail_text(apply_type_role(mono(pkg_l), TypeRole::Mono), fg_muted()).w_full();
    let info = ui_col()
        .flex_1()
        .min_w(px(0.0))
        .gap_0p5()
        .child(title_row)
        .child(pkg_el);
    let check = view()
        .w(px(20.0))
        .h(px(20.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(when(
            move || sel.get(),
            || glyph_px(16.0, || Glyph::Check, || color(accent_blue_text())),
        ));
    nsh_base::button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_3()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(touch_cell_pressed_bg())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .selected(move || sel.get())
        .test_id(&format!("app-filter-item-{pkg}"))
        .on_press(move || state.toggle_app_filter_package(&pkg_p))
        .child(info)
        .child(check)
}

fn play_app_filter_body(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let af = state.app_filter;
    let selected_card = separated_list_card(
        move || af.draft_packages.get(),
        |pkg| pkg.clone(),
        when(
            move || af.draft_packages.with(Vec::is_empty),
            move || {
                empty_cell_row(tr(
                    "全部应用（未限定特定包名）",
                    "All Apps (no package filter)",
                ))
            },
        ),
        move |pkg| play_selected_package_row(af, pkg, langs),
    );
    let hdr = move || {
        SharedString::from(app_filter_selection_header(
            af.draft_packages.with(Vec::len),
            ui_lang(langs),
        ))
    };
    ui_col()
        .w_full()
        .gap_6()
        .child(play_package_input_section(state))
        .child(ui_group_section(ui_group_text(hdr), None, selected_card))
        .child(when(
            move || !af.draft_packages.with(Vec::is_empty),
            move || ui_inset_group(vec![reset_all_apps_row(af).into_element()]),
        ))
}

fn play_package_input_section(state: MobileAppState) -> impl IntoElement {
    let af = state.app_filter;
    let (submit_st, add_st) = (state.clone(), state);
    let pkg_input = ui_text_input(
        move || af.package_input.get(),
        tr("Android 包名", "Android Package ID"),
        "com.vicanso.dev.demo",
        move |next| {
            af.package_input.set(next.to_string());
            if af.package_error.with_untracked(Option::is_some) {
                af.package_error.set(None);
            }
        },
    )
    .test_id("app-filter-pkg-input")
    .flex_1()
    .min_w(px(0.0))
    .style_with(|s| {
        s.font_family(move || {
            nsh_base::theme()
                .font_mono
                .clone()
                .unwrap_or_else(|| "Menlo".into())
        })
    })
    .on_submit(move |_: &str| submit_st.add_app_filter_package());
    let add_btn = ui_button(ButtonVariant::Primary, ControlSize::Sm)
        .test_id("app-filter-pkg-add")
        .disabled(move || af.package_input.with(|s| s.trim().is_empty()))
        .on_press(move || add_st.add_app_filter_package())
        .child(
            apply_type_role(text(tr("添加", "Add")), TypeRole::Label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_on_accent()),
        );
    let entry_row = ui_row()
        .w_full()
        .px_3()
        .py_2()
        .gap_2()
        .items_center()
        .child(pkg_input)
        .child(add_btn);
    let hint = tr(
        "Google Play 版本遵循平台包可见性规范，不扫描已安装应用列表。请手动输入需抓包的 Android 包名；留空时将抓包全部应用。",
        "Google Play edition complies with package visibility rules and does not scan installed apps. Enter Android package IDs manually, or leave empty to capture all apps.",
    );
    let err_row = when(
        move || af.package_error.with(Option::is_some),
        move || {
            let err_txt = move || SharedString::from(af.package_error.get().unwrap_or_default());
            view().w_full().px_4().child(
                apply_type_role(text(err_txt), TypeRole::Caption)
                    .test_id("app-filter-pkg-error")
                    .text_color(status_err_fg()),
            )
        },
    );
    ui_col()
        .w_full()
        .gap_1p5()
        .child(ui_group_section(
            ui_group_text(tr("添加目标应用包名", "Add Target Package ID")),
            ui_group_text(hint),
            ui_inset_group(vec![entry_row.into_element()]),
        ))
        .child(err_row)
}

fn play_selected_package_row(
    af: AppFilterSheetSignals,
    pkg: String,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let (pkg_l, pkg_a, pkg_r) = (pkg.clone(), pkg.clone(), pkg.clone());
    let label_el = tail_text(apply_type_role(mono(pkg_l), TypeRole::Mono), fg_primary())
        .flex_1()
        .min_w(px(0.0));
    let rm_btn = ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
        .test_id(&format!("app-filter-remove-{pkg}"))
        .accessibility_label(move || {
            let p = match ui_lang(langs) {
                Lang::Zh => "移除",
                Lang::En => "Remove",
            };
            Some(SharedString::from(format!("{p} {pkg_a}")))
        })
        .on_press(move || {
            af.draft_packages
                .update(|l| l.retain(|x| x != pkg_r.trim()))
        })
        .child(glyph_px(13.0, || Glyph::Close, || color(fg_muted())));
    ui_row_between()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .pl_4()
        .pr_2()
        .py_2()
        .gap_2()
        .items_center()
        .child(label_el)
        .child(rm_btn)
}
