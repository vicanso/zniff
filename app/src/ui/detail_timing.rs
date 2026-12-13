#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::detail_timing::*;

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
                .h(move || scaled_px(CONTROL_H))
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
