//! Capture tab top search & start/stop toolbar and live status strip.
//!
//! ## Motion Inventory
//! - Start <-> Stop button: `Glyph::Play` / `Glyph::Stop` 240ms / `apple_spring_snappy()`
//!   icon crossfade (scale `0.8 <-> 1.0` + opacity) with background color transition;
//!   instant swap under `reduce_motion()`.
//! - Active status dot: 8pt dot opacity pulse (`MOTION_PULSE_MS`); static under `reduce_motion()`.
//! - Search trigger / buttons: `MOTION_PRESS_MS` ease-out press feedback (`PRESS_SCALE`).

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_ui::context::{tr, tr_opt, ui_lang};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, MOTION_PULSE_MS, TOUCH_TARGET_MIN_PT, TypeRole,
    apple_spring_snappy, apply_type_role, control_height_px, touch_hit_slop, ui_button,
    ui_pulse_animation, ui_row, ui_search_trigger,
};
use zniff_ui::theme::{
    accent_blue, accent_blue_active, accent_blue_hover, accent_blue_text, bg_control,
    bg_control_active, bg_control_hover, bg_plain, fg_muted, fg_on_accent, status_err_fg,
    status_ok_fg, status_warn_fg,
};

use crate::host_bridge::MobileCaptureMode;
use crate::state::MobileAppState;

/// Top toolbar of the Capture tab: search capsule + 34pt Start/Stop pill + status strip.
pub fn capture_toolbar_view(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let capturing = state.capturing;
    let filter_sig = state.filter;
    let open_st = state.clone();
    let clear_st = state.clone();
    let toggle_st = state.clone();

    view()
        .w_full()
        .bg(bg_plain())
        .px_4()
        .pt_2()
        .pb_1()
        .gap_1p5()
        .flex_col()
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    ui_search_trigger(
                        move || search_trigger_label(filter_sig, ui_lang(langs)),
                        move || !filter_sig.with(|f| f.trim().is_empty()),
                        move || open_st.open_filter_sheet(),
                        move || clear_st.clear_filter_and_close_sheet(),
                    )
                    .flex_1()
                    .min_w(px(0.0)),
                )
                .child(capture_toggle_button(capturing, langs, move || {
                    toggle_st.toggle_vpn_capture();
                })),
        )
        .child(capture_status_strip(state, langs))
}

fn capture_status_strip(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let capturing = state.capturing;
    let mode = state.capture_mode;
    let passthrough = state.passthrough_all_tls;
    let pressure = state.vpn_memory_pressure;
    let filter_sig = state.filter;
    let total_sig = state.total_flows;
    let flows_sig = state.flows;
    let matched_count = computed(move || flows_sig.with(Vec::len));
    let marker_st = state;

    ui_row()
        .w_full()
        .gap_1p5()
        .items_center()
        .child(
            view()
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(move || {
                    if capturing.get() {
                        if pressure.get() {
                            status_warn_fg()
                        } else {
                            status_ok_fg()
                        }
                    } else {
                        fg_muted()
                    }
                })
                .style_when(
                    move || capturing.get() && !reduce_motion(),
                    |s| s.animation(ui_pulse_animation(MOTION_PULSE_MS)),
                ),
        )
        .child(
            apply_type_role(
                text(move || {
                    status_summary_line(ToolbarStatusArgs {
                        capturing: capturing.get(),
                        mode: mode.get(),
                        passthrough_all_tls: passthrough.get(),
                        memory_pressure: pressure.get(),
                        matched: matched_count.get(),
                        total: total_sig.get(),
                        filtered: !filter_sig.with(|f| f.trim().is_empty()),
                        lang: ui_lang(langs),
                    })
                }),
                TypeRole::Caption,
            )
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .tabular_nums()
            .text_color(fg_muted()),
        )
        .child(when(
            move || capturing.get() || total_sig.get() > 0,
            move || insert_marker_strip_button(marker_st.clone()),
        ))
}

fn insert_marker_strip_button(state: MobileAppState) -> impl IntoElement {
    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
        .test_id("capture-add-marker")
        .accessibility_label(tr_opt("插入分隔标记", "Insert Marker"))
        .hit_slop(move || {
            touch_hit_slop(
                control_height_px(ControlSize::Xs).0,
                Some(TOUCH_TARGET_MIN_PT),
            )
        })
        .on_press(move || {
            let _ = state.insert_session_marker(None);
        })
        .child(glyph_px(12.0, || Glyph::Plus, || color(accent_blue_text())))
        .child(
            apply_type_role(text(tr("插入标记", "Marker")), TypeRole::Caption)
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent_blue_text()),
        )
}

fn capture_toggle_button(
    capturing: Signal<bool>,
    langs: Signal<Option<Lang>>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_button(ButtonVariant::Primary, ControlSize::Sm)
        .bg(move || {
            if capturing.get() {
                bg_control()
            } else {
                accent_blue()
            }
        })
        .hover(|s| {
            s.bg(move || {
                if capturing.get() {
                    bg_control_hover()
                } else {
                    accent_blue_hover()
                }
            })
        })
        .active(|s| {
            s.bg(move || {
                if capturing.get() {
                    bg_control_active()
                } else {
                    accent_blue_active()
                }
            })
        })
        .transition_colors()
        .duration(move || if reduce_motion() { 0.0_f32 } else { 240.0_f32 })
        .on_press(on_press)
        .child(capture_icon_crossfade(capturing))
        .child(
            apply_type_role(
                text(move || match (capturing.get(), ui_lang(langs)) {
                    (true, Lang::Zh) => SharedString::from("停止"),
                    (true, Lang::En) => SharedString::from("Stop"),
                    (false, Lang::Zh) => SharedString::from("开始抓包"),
                    (false, Lang::En) => SharedString::from("Start"),
                }),
                TypeRole::Label,
            )
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || {
                if capturing.get() {
                    status_err_fg()
                } else {
                    fg_on_accent()
                }
            }),
        )
}

fn capture_icon_crossfade(capturing: Signal<bool>) -> View {
    let icon_layer = |kind: Glyph, visible: fn(bool) -> bool, fg: fn() -> AdaptiveColor| {
        view()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .opacity(move || {
                if visible(capturing.get()) {
                    1.0_f32
                } else {
                    0.0_f32
                }
            })
            .scale(move || {
                if reduce_motion() || visible(capturing.get()) {
                    1.0_f32
                } else {
                    0.8_f32
                }
            })
            .transition()
            .style_when(
                move || !reduce_motion(),
                |s| s.ease_spring(apple_spring_snappy()),
            )
            .style_when(reduce_motion, |s| s.duration(0.0_f32))
            .child(glyph_px(13.0, move || kind, move || color(fg())))
    };

    view()
        .w(px(14.0))
        .h(px(14.0))
        .relative()
        .flex_shrink_0()
        .child(icon_layer(Glyph::Play, |active| !active, fg_on_accent))
        .child(icon_layer(Glyph::Stop, |active| active, status_err_fg))
}

fn search_trigger_label(filter: Signal<String>, lang: Lang) -> SharedString {
    filter.with(|f| {
        let trimmed = f.trim();
        if trimmed.is_empty() {
            match lang {
                Lang::Zh => SharedString::from("过滤请求"),
                Lang::En => SharedString::from("Filter flows"),
            }
        } else {
            SharedString::from(trimmed.to_string())
        }
    })
}

struct ToolbarStatusArgs {
    capturing: bool,
    mode: MobileCaptureMode,
    passthrough_all_tls: bool,
    memory_pressure: bool,
    matched: usize,
    total: usize,
    filtered: bool,
    lang: Lang,
}

fn status_summary_line(args: ToolbarStatusArgs) -> SharedString {
    let _ = tr("", "");
    let prefix = match (args.capturing, args.lang) {
        (true, Lang::Zh) => "抓包中",
        (true, Lang::En) => "Capturing",
        (false, Lang::Zh) => "未在抓包",
        (false, Lang::En) => "Not capturing",
    };
    let mode_label = match (
        args.mode,
        args.capturing && args.passthrough_all_tls,
        args.lang,
    ) {
        (MobileCaptureMode::LocalMitm, true, Lang::Zh) => "本机直通（未解密 HTTPS）",
        (MobileCaptureMode::LocalMitm, true, Lang::En) => "TLS Passthrough",
        (MobileCaptureMode::LocalMitm, false, Lang::Zh) => "本机 MITM",
        (MobileCaptureMode::LocalMitm, false, Lang::En) => "Local MITM",
        (MobileCaptureMode::DesktopBridge, _, Lang::Zh) => "桌面桥接",
        (MobileCaptureMode::DesktopBridge, _, Lang::En) => "Bridge",
    };
    let pressure_suffix = match (args.capturing && args.memory_pressure, args.lang) {
        (true, Lang::Zh) => " · 内存保护直通",
        (true, Lang::En) => " · Memory Guard",
        (false, _) => "",
    };
    let m_str = present::format_thousands(args.matched as u64);
    let t_str = present::format_thousands(args.total as u64);
    match (args.filtered, args.lang) {
        (true, Lang::Zh) => SharedString::from(format!(
            "{prefix} · {mode_label} · {m_str} / {t_str} 条流量{pressure_suffix}"
        )),
        (true, Lang::En) => SharedString::from(format!(
            "{prefix} · {mode_label} · {m_str} / {t_str} flows{pressure_suffix}"
        )),
        (false, Lang::Zh) => SharedString::from(format!(
            "{prefix} · {mode_label} · {m_str} 条流量{pressure_suffix}"
        )),
        (false, Lang::En) => {
            let noun = if args.matched == 1 { "flow" } else { "flows" };
            SharedString::from(format!(
                "{prefix} · {mode_label} · {m_str} {noun}{pressure_suffix}"
            ))
        }
    }
}
