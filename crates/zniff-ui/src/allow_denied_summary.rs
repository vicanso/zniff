//! Shared summary of requests blocked by `allow_hosts`, with callback-driven reset and allow actions.

use crate::prelude::*;

const VISIBLE_DENIED_HOSTS: usize = 10;

/// Displays the live count of `allow_hosts`-blocked requests, top denied hosts, a Reset button,
/// and (when not locked by CLI/env) a one-click `+ Allow` button per host.
pub fn allow_denied_summary_view(
    denied: Signal<allow_hosts::AllowDeniedSummary>,
    allow_hosts_locked: Signal<bool>,
    on_reset: impl Fn() + Clone + 'static,
    on_allow_host: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    when(
        move || denied.with(|summary| summary.total > 0),
        move || {
            let reset_cb = on_reset.clone();
            let allow_cb = on_allow_host.clone();
            view()
                .w_full()
                .p_2()
                .gap_1p5()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(status_warn_fg())
                .bg(status_warn_bg())
                .style_with(|s| {
                    if current_density().is_touch() {
                        s.p_3().rounded(px(RADIUS_GROUP_TOUCH)).border(px(0.0))
                    } else {
                        s
                    }
                })
                .child(denied_summary_header(denied, reset_cb))
                .child(denied_hosts_list(denied, allow_hosts_locked, allow_cb))
                .child(denied_overflow_note(denied))
        },
    )
}

fn adaptive_xs_size() -> Points {
    if current_density().is_touch() {
        scaled_px(13.0)
    } else {
        px(TEXT_XS)
    }
}

fn denied_summary_header(
    denied: Signal<allow_hosts::AllowDeniedSummary>,
    on_reset: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(glyph_px(12.0, || Glyph::Alert, || color(status_warn_fg())))
                .child(
                    text(move || -> SharedString {
                        let total = present::format_thousands(denied.with(|summary| summary.total));
                        match ui_lang(langs) {
                            Lang::Zh => format!("已拦截 {total} 次请求").into(),
                            Lang::En => format!("{total} requests denied").into(),
                        }
                    })
                    .tabular_nums()
                    .text_size(adaptive_xs_size)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(status_warn_fg()),
                ),
        )
        .child(
            button()
                .h(move || {
                    if current_density().is_touch() {
                        control_height_px(ControlSize::Xs)
                    } else {
                        px(20.0)
                    }
                })
                .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
                .px(move || {
                    if current_density().is_touch() {
                        px(ControlSize::Xs.padding_x_for(Density::Touch))
                    } else {
                        px(6.0)
                    }
                })
                .rounded(px(RADIUS_SM))
                .border(move || {
                    px(if current_density().is_touch() {
                        0.0
                    } else {
                        1.0
                    })
                })
                .border_color(border_control())
                .bg(move || {
                    if current_density().is_touch() {
                        touch_grouped_cell_bg()
                    } else {
                        bg_card()
                    }
                })
                .style_with(|s| {
                    if current_density().is_touch() {
                        s.rounded_full()
                    } else {
                        s
                    }
                })
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(tr_opt("清零", "Reset"))
                .items_center()
                .justify_center()
                .on_press(move |_: &()| on_reset())
                .child(
                    text(tr("清零", "Reset"))
                        .text_size(adaptive_xs_size)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_secondary()),
                ),
        )
}

fn denied_hosts_list(
    denied: Signal<allow_hosts::AllowDeniedSummary>,
    allow_hosts_locked: Signal<bool>,
    on_allow_host: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    view().w_full().gap_1().child(each(
        move || {
            denied.with(|summary| {
                summary
                    .hosts
                    .iter()
                    .take(VISIBLE_DENIED_HOSTS)
                    .cloned()
                    .collect::<Vec<_>>()
            })
        },
        |(host, _)| host.clone(),
        move |entry, _| denied_host_row(entry, allow_hosts_locked, on_allow_host.clone()),
    ))
}

fn denied_host_row(
    entry: ReadSignal<(String, u64)>,
    allow_hosts_locked: Signal<bool>,
    on_allow_host: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .min_h(move || {
            if current_density().is_touch() {
                scaled_px(TOUCH_ROW_MIN_PT)
            } else {
                control_height_px(ControlSize::Xs)
            }
        })
        .px_1p5()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .bg(move || {
            if current_density().is_touch() {
                touch_grouped_cell_bg()
            } else {
                bg_card()
            }
        })
        .style_with(|s| {
            if current_density().is_touch() {
                s.px_3().py_1p5().rounded(px(RADIUS_MD))
            } else {
                s
            }
        })
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(
            mono(move || entry.with(|(host, _)| host.clone()))
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Middle)
                .text_size(adaptive_xs_size)
                .text_color(fg_primary()),
        )
        .child(
            mono(move || {
                entry.with(|(_, count)| format!("×{}", present::format_thousands(*count)))
            })
            .flex_shrink_0()
            .tabular_nums()
            .text_size(adaptive_xs_size)
            .text_color(fg_muted()),
        )
        .child(when(
            move || !allow_hosts_locked.get(),
            move || {
                let allow_cb = on_allow_host.clone();
                let langs = ui_langs();
                button()
                    .h(move || {
                        if current_density().is_touch() {
                            control_height_px(ControlSize::Xs)
                        } else {
                            px(18.0)
                        }
                    })
                    .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
                    .px(move || {
                        if current_density().is_touch() {
                            px(ControlSize::Xs.padding_x_for(Density::Touch))
                        } else {
                            px(6.0)
                        }
                    })
                    .flex_shrink_0()
                    .rounded(px(RADIUS_SM))
                    .border(move || {
                        px(if current_density().is_touch() {
                            0.0
                        } else {
                            1.0
                        })
                    })
                    .style_with(|s| {
                        if current_density().is_touch() {
                            s.rounded_full()
                        } else {
                            s
                        }
                    })
                    .border_color(accent_blue_border())
                    .bg(accent_blue_soft())
                    .hover(|s| s.bg(accent_blue_soft_hover()))
                    .active(|s| s.bg(bg_control_active()))
                    .transition_colors()
                    .duration(move || motion_ms(MOTION_INSTANT_MS))
                    .ease_out()
                    .focus_visible(apply_focus_ring)
                    .accessibility_label(move || {
                        let host = entry.with(|(host, _)| host.clone());
                        Some(SharedString::from(match ui_lang(langs) {
                            Lang::Zh => format!("允许 {host}"),
                            Lang::En => format!("Allow {host}"),
                        }))
                    })
                    .items_center()
                    .justify_center()
                    .on_press(move |_: &()| {
                        let host = entry.with_untracked(|(host, _)| host.clone());
                        allow_cb(host);
                    })
                    .child(
                        text(tr("+ 允许", "+ Allow"))
                            .number_of_lines(1)
                            .text_size(adaptive_xs_size)
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(accent_blue_text()),
                    )
            },
        ))
}

fn denied_overflow_note(denied: Signal<allow_hosts::AllowDeniedSummary>) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || denied.with(|summary| summary.hosts.len() > VISIBLE_DENIED_HOSTS),
        move || {
            text(move || -> SharedString {
                let extra = present::format_thousands(
                    denied.with(|s| s.hosts.len().saturating_sub(VISIBLE_DENIED_HOSTS)) as u64,
                );
                match ui_lang(langs) {
                    Lang::Zh => format!("另有 {extra} 个被拦截域名未展开").into(),
                    Lang::En => format!("+{extra} more denied hosts").into(),
                }
            })
            .text_size(adaptive_xs_size)
            .text_color(fg_muted())
        },
    )
}
