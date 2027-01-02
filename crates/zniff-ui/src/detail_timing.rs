#[allow(unused_imports)]
use crate::prelude::*;

pub fn phase_color_dns() -> AdaptiveColor {
    timing_dns()
}

pub fn phase_color_tcp() -> AdaptiveColor {
    timing_connect()
}

pub fn phase_color_tls() -> AdaptiveColor {
    timing_tls()
}

pub fn phase_color_wait() -> AdaptiveColor {
    timing_ttfb()
}

pub fn phase_color_download() -> AdaptiveColor {
    timing_transfer()
}

type TimingPhaseSpec = (
    &'static str,
    &'static str,
    fn() -> AdaptiveColor,
    fn(&present::TimingBreakdown) -> Option<u64>,
);

const TIMING_PHASES: [TimingPhaseSpec; 5] = [
    ("DNS", "DNS", phase_color_dns, |tb| tb.dns_ms),
    ("TCP", "TCP", phase_color_tcp, |tb| tb.tcp_ms),
    ("TLS", "TLS", phase_color_tls, |tb| tb.tls_ms),
    ("等待", "Wait", phase_color_wait, |tb| tb.wait_ms),
    ("下载", "Download", phase_color_download, |tb| {
        tb.download_ms
    }),
];

fn timing_meta_pill(bg: AdaptiveColor, content: impl IntoElement) -> View {
    view()
        .px_1p5()
        .py(px(1.5))
        .rounded(px(RADIUS_SM))
        .style_with(|s| {
            if current_density().is_touch() {
                s.h(scaled_px(20.0)).px_2().py_0().rounded_full()
            } else {
                s
            }
        })
        .items_center()
        .justify_center()
        .bg(bg)
        .child(content)
}

fn timing_conn_pills(timing: Signal<present::TimingBreakdown>) -> impl IntoElement {
    ui_row()
        .gap_1p5()
        .child(when(
            move || timing.with(|tb| tb.reused),
            || {
                when(
                    || current_density().is_touch(),
                    || ui_tone_badge(tr("复用连接", "Reused"), || BadgeTone::Ok),
                )
                .otherwise(|| ui_badge(tr("复用连接", "Reused"), BadgeTone::Ok))
            },
        ))
        .child(when(
            move || {
                timing.with(|tb| {
                    !tb.reused
                        && (tb.dns_ms.is_some() || tb.tcp_ms.is_some() || tb.tls_ms.is_some())
                })
            },
            || {
                when(
                    || current_density().is_touch(),
                    || ui_tone_badge(tr("新建连接", "New conn"), || BadgeTone::Accent),
                )
                .otherwise(|| ui_badge(tr("新建连接", "New conn"), BadgeTone::Accent))
            },
        ))
}

fn timing_tls_and_peer_pills(timing: Signal<present::TimingBreakdown>) -> impl IntoElement {
    let langs = ui_langs();
    let meta_size = || {
        scaled_px(if current_density().is_touch() {
            12.0
        } else {
            TEXT_XS
        })
    };
    ui_row()
        .flex_wrap()
        .gap_1p5()
        .child(when(
            move || timing.with(|tb| !tb.tls_version.is_empty()),
            move || {
                timing_meta_pill(
                    bg_control(),
                    mono(move || timing.with(|tb| tb.tls_version.clone()))
                        .number_of_lines(1)
                        .text_size(meta_size)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_secondary()),
                )
            },
        ))
        .child(when(
            move || timing.with(|tb| !tb.client_cert.is_empty()),
            move || {
                timing_meta_pill(
                    accent_blue_soft(),
                    ui_selectable_text(
                        mono(move || {
                            format!(
                                "mTLS {}",
                                cert_display_name(&timing.with(|tb| tb.client_cert.clone()))
                            )
                        })
                        .number_of_lines(1)
                        .text_size(meta_size)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(accent_blue_text()),
                    ),
                )
                .tooltip(
                    ui_tooltip_box(
                        mono(move || timing.with(|tb| tb.client_cert.clone()))
                            .text_size(move || scaled_px(TEXT_SM))
                            .text_color(fg_primary()),
                    )
                    .disabled(|| current_density().is_touch()),
                )
            },
        ))
        .child(when(
            move || timing.with(|tb| !tb.server_addr.is_empty()),
            move || {
                timing_meta_pill(
                    bg_control(),
                    ui_selectable_text(
                        mono(move || {
                            format!(
                                "{} {}",
                                t(ui_lang(langs), "远端", "Peer"),
                                timing.with(|tb| tb.server_addr.clone())
                            )
                        })
                        .number_of_lines(1)
                        .text_size(meta_size)
                        .text_color(fg_muted()),
                    ),
                )
            },
        ))
}

pub fn summary_timing_bar(timing: Signal<present::TimingBreakdown>) -> impl IntoElement {
    let mut chips = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_x_2p5()
        .gap_y_1();
    for (zh, en, color_fn, field) in TIMING_PHASES {
        chips = chips.child(timing_phase_chip(zh, en, color_fn(), move || {
            timing.with(field)
        }));
    }
    view()
        .style_with(|s| {
            if current_density().is_touch() {
                s.px_4().py_3().gap_1p5()
            } else {
                s.px_2p5()
                    .py_2()
                    .gap_1p5()
                    .rounded(px(RADIUS_MD))
                    .bg(bg_code())
                    .border_1()
                    .border_color(border_subtle())
            }
        })
        .child(
            ui_col()
                .w_full()
                .min_w(px(0.0))
                .gap_1p5()
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(timing_conn_pills(timing))
                        .child(timing_tls_and_peer_pills(timing)),
                )
                .child(chips),
        )
        .child(when(
            move || timing.with(present::TimingBreakdown::has_phases),
            move || {
                let mut bar = view()
                    .w_full()
                    .h(px(5.0))
                    .rounded_full()
                    .bg(bg_control())
                    .overflow_hidden()
                    .flex_row()
                    .gap(px(1.0));
                for (_, _, color_fn, field) in TIMING_PHASES {
                    bar = bar.child(timing_phase_segment(color_fn(), move || timing.with(field)));
                }
                bar
            },
        ))
}

pub fn timing_phase_chip(
    zh: &'static str,
    en: &'static str,
    color: AdaptiveColor,
    get_ms: impl Fn() -> Option<u64> + Copy + 'static,
) -> impl IntoElement {
    when(
        move || get_ms().is_some(),
        move || {
            let langs = ui_langs();
            ui_row()
                .flex_shrink_0()
                .gap_1()
                .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(color))
                .child(
                    mono(move || {
                        format!("{} {} ms", t(ui_lang(langs), zh, en), get_ms().unwrap_or(0))
                    })
                    .number_of_lines(1)
                    .text_size(move || {
                        scaled_px(if current_density().is_touch() {
                            12.0
                        } else {
                            TEXT_XS
                        })
                    })
                    .tabular_nums()
                    .text_color(fg_secondary()),
                )
        },
    )
}

pub fn timing_phase_segment(
    color: AdaptiveColor,
    get_ms: impl Fn() -> Option<u64> + Copy + 'static,
) -> impl IntoElement {
    when(
        move || get_ms().is_some(),
        move || {
            view()
                .h_full()
                .min_w(px(3.0))
                .flex_grow(move || (get_ms().unwrap_or(0).max(1)) as f32)
                .bg(color)
        },
    )
}
