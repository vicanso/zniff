#[allow(unused_imports)]
use super::*;

pub(crate) fn phase_color_dns() -> AdaptiveColor {
    timing_dns()
}

pub(crate) fn phase_color_tcp() -> AdaptiveColor {
    timing_connect()
}

pub(crate) fn phase_color_tls() -> AdaptiveColor {
    timing_tls()
}

pub(crate) fn phase_color_wait() -> AdaptiveColor {
    timing_ttfb()
}

pub(crate) fn phase_color_download() -> AdaptiveColor {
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
        .bg(bg)
        .child(content)
}

fn timing_conn_pills(timing: Signal<present::TimingBreakdown>) -> impl IntoElement {
    ui_row()
        .gap_1p5()
        .child(when(
            move || timing.with(|tb| tb.reused),
            || ui_badge(tr("复用连接", "Reused"), BadgeTone::Ok),
        ))
        .child(when(
            move || {
                timing.with(|tb| {
                    !tb.reused
                        && (tb.dns_ms.is_some() || tb.tcp_ms.is_some() || tb.tls_ms.is_some())
                })
            },
            || ui_badge(tr("新建连接", "New conn"), BadgeTone::Accent),
        ))
}

fn timing_tls_and_peer_pills(timing: Signal<present::TimingBreakdown>) -> impl IntoElement {
    let langs = ui_langs();
    ui_row()
        .flex_wrap()
        .gap_1p5()
        .child(when(
            move || timing.with(|tb| !tb.tls_version.is_empty()),
            move || {
                timing_meta_pill(
                    bg_control(),
                    ui_mono_xs(move || timing.with(|tb| tb.tls_version.clone()))
                        .font_weight(FontWeight::MEDIUM)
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
                        ui_mono_xs(move || {
                            format!(
                                "mTLS {}",
                                cert_display_name(&timing.with(|tb| tb.client_cert.clone()))
                            )
                        })
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent_blue_text()),
                    ),
                )
                .tooltip(
                    tooltip().child(ui_tooltip_surface(
                        mono(move || timing.with(|tb| tb.client_cert.clone()))
                            .text_size(px(TEXT_SM))
                            .text_color(fg_primary()),
                    )),
                )
            },
        ))
        .child(when(
            move || timing.with(|tb| !tb.server_addr.is_empty()),
            move || {
                timing_meta_pill(
                    bg_control(),
                    ui_selectable_text(
                        ui_mono_xs(move || {
                            format!(
                                "{} {}",
                                t(ui_lang(langs), "远端", "Peer"),
                                timing.with(|tb| tb.server_addr.clone())
                            )
                        })
                        .text_color(fg_muted()),
                    ),
                )
            },
        ))
}

pub(crate) fn summary_timing_bar(timing: Signal<present::TimingBreakdown>) -> impl IntoElement {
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
        .px_2p5()
        .py_2()
        .gap_1p5()
        .rounded(px(RADIUS_MD))
        .bg(bg_code())
        .border_1()
        .border_color(border_subtle())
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

pub(crate) fn timing_phase_chip(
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
                    ui_mono_xs(move || {
                        format!("{} {} ms", t(ui_lang(langs), zh, en), get_ms().unwrap_or(0))
                    })
                    .tabular_nums()
                    .text_color(fg_secondary()),
                )
        },
    )
}

pub(crate) fn timing_phase_segment(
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

struct RepeatField {
    sig: Signal<String>,
    placeholder: &'static str,
    width: f32,
    label_zh: &'static str,
    label_en: &'static str,
    a11y_zh: &'static str,
    a11y_en: &'static str,
    padded: bool,
}

fn repeat_field(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    spec: RepeatField,
) -> impl IntoElement {
    let mut lbl = ui_xs(tr(spec.label_zh, spec.label_en))
        .number_of_lines(1)
        .text_color(fg_secondary());
    if spec.padded {
        lbl = lbl.pl_1();
    }
    let sig = spec.sig;
    ui_row().gap_1p5().child(lbl).child(
        view().w(px(spec.width)).flex_shrink_0().child(
            compose_input_on(sig, spec.placeholder, 26.0, false, move |val| {
                sig.set(val.to_string())
            })
            .label(tr(spec.a11y_zh, spec.a11y_en))
            .on_submit(move |val: &str| {
                sig.set(val.to_string());
                repeat_flow_batch(&controls, selected.get(), shown);
            }),
        ),
    )
}

pub(crate) fn repeat_inline_bar(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let fields = [
        RepeatField {
            sig: shown.repeat_count,
            placeholder: "5",
            width: 56.0,
            label_zh: "次数",
            label_en: "Count",
            a11y_zh: "重放次数",
            a11y_en: "Repeat count",
            padded: false,
        },
        RepeatField {
            sig: shown.repeat_concurrency,
            placeholder: "1",
            width: 48.0,
            label_zh: "并发",
            label_en: "Concurrency",
            a11y_zh: "并发数",
            a11y_en: "Concurrency",
            padded: true,
        },
        RepeatField {
            sig: shown.repeat_interval,
            placeholder: "200",
            width: 68.0,
            label_zh: "间隔 ms",
            label_en: "Interval (ms)",
            a11y_zh: "重放间隔（毫秒）",
            a11y_en: "Interval (ms)",
            padded: true,
        },
    ];
    let [count_f, conc_f, int_f] = fields;
    let run_controls = controls.clone();
    let mut row = ui_row()
        .flex_wrap()
        .gap_1p5()
        .px_3()
        .py_2()
        .rounded(px(RADIUS_MD))
        .bg(bg_code())
        .border_1()
        .border_color(border_subtle())
        .child(repeat_field(shown, controls.clone(), selected, count_f));
    for (val, lbl) in [("5", "5×"), ("10", "10×"), ("20", "20×")] {
        row = row.child(repeat_preset_chip(shown.repeat_count, val, lbl));
    }
    row.child(repeat_field(shown, controls.clone(), selected, conc_f))
        .child(repeat_field(shown, controls, selected, int_f))
        .child(view().flex_1())
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                .h(px(CONTROL_H))
                .px_2p5()
                .on_press(move || repeat_flow_batch(&run_controls, selected.get(), shown))
                .child(
                    control_text(tr("开始重放", "Run"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_on_accent()),
                ),
        )
        .child(detail_button(tr("取消", "Cancel"), move || {
            shown.repeating.set(false)
        }))
}

pub(crate) fn repeat_preset_chip(
    count_sig: Signal<String>,
    val: &'static str,
    label: &'static str,
) -> impl IntoElement {
    let is_active = move || count_sig.get().trim() == val;
    ui_toggle_button(ControlSize::Xs, is_active)
        .px_2()
        .rounded(px(RADIUS_SM))
        .border_color(move || {
            if is_active() {
                accent_blue_border()
            } else {
                border_control()
            }
        })
        .bg(move || {
            if is_active() {
                accent_blue_soft()
            } else {
                bg_control()
            }
        })
        .on_press(move || count_sig.set(val.to_string()))
        .child(
            ui_mono_xs(label)
                .tabular_nums()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if is_active() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}
