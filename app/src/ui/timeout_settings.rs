//! Settings → Network & Upstream card for configuring proxy forwarding and relay timeouts.

#[allow(unused_imports)]
use super::*;

use crate::config::{
    DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_IDLE_TIMEOUT_SECS, DEFAULT_RELAY_TIMEOUT_SECS,
    DEFAULT_RESPONSE_HEADER_TIMEOUT_SECS, MAX_PROXY_TIMEOUT_SECS, MAX_RELAY_TIMEOUT_SECS,
    ProxyTimeouts,
};
use nsh_base::number_input;
use nsh_core::element::StyleRefinement;

#[derive(Clone, Copy)]
struct TimeoutFieldErrors {
    connect: Signal<bool>,
    response_header: Signal<bool>,
    idle: Signal<bool>,
    relay: Signal<bool>,
}

impl TimeoutFieldErrors {
    fn new() -> Self {
        Self {
            connect: signal(false),
            response_header: signal(false),
            idle: signal(false),
            relay: signal(false),
        }
    }

    fn any(self) -> bool {
        self.connect.get() || self.response_header.get() || self.idle.get() || self.relay.get()
    }

    fn clear_all(self) {
        self.connect.set(false);
        self.response_header.set(false);
        self.idle.set(false);
        self.relay.set(false);
    }
}

#[derive(Clone, Copy)]
enum TimeoutField {
    Connect,
    ResponseHeader,
    Idle,
    Relay,
}

impl TimeoutField {
    fn bounds(self) -> (u64, u64) {
        match self {
            Self::Connect | Self::Idle => (1, MAX_PROXY_TIMEOUT_SECS),
            Self::ResponseHeader => (0, MAX_PROXY_TIMEOUT_SECS),
            Self::Relay => (1, MAX_RELAY_TIMEOUT_SECS),
        }
    }

    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Connect => ("建连与握手（秒）", "Connect & handshake (s)"),
            Self::ResponseHeader => ("上游响应头（秒，0 不限）", "Response header (s, 0 = none)"),
            Self::Idle => ("连接池空闲（秒）", "Idle pool (s)"),
            Self::Relay => ("中继传输（秒）", "Relay I/O (s)"),
        }
    }

    fn placeholder(self) -> String {
        match self {
            Self::Connect => DEFAULT_CONNECT_TIMEOUT_SECS.to_string(),
            Self::ResponseHeader => DEFAULT_RESPONSE_HEADER_TIMEOUT_SECS.to_string(),
            Self::Idle => DEFAULT_IDLE_TIMEOUT_SECS.to_string(),
            Self::Relay => DEFAULT_RELAY_TIMEOUT_SECS.to_string(),
        }
    }

    fn value(self, current: ProxyTimeouts) -> u64 {
        match self {
            Self::Connect => current.connect_secs,
            Self::ResponseHeader => current.response_header_secs,
            Self::Idle => current.idle_secs,
            Self::Relay => current.relay_secs,
        }
    }

    fn apply(self, mut current: ProxyTimeouts, value: u64) -> ProxyTimeouts {
        match self {
            Self::Connect => current.connect_secs = value,
            Self::ResponseHeader => current.response_header_secs = value,
            Self::Idle => current.idle_secs = value,
            Self::Relay => current.relay_secs = value,
        }
        current.sanitized()
    }
}

fn parse_step_value(val: Option<f64>, min: u64, max: u64) -> Option<u64> {
    let n = val?;
    if !n.is_finite() || n.fract() != 0.0 || n < min as f64 || n > max as f64 {
        return None;
    }
    Some(n as u64)
}

pub(crate) fn commit_proxy_timeouts(
    timeouts: Signal<ProxyTimeouts>,
    controls: &Arc<Controls>,
    next: ProxyTimeouts,
) {
    let next = next.sanitized();
    timeouts.set(next);
    controls.hub.set_timeouts(next);
    save_config_or_notify(controls, PrefName::Timeouts, move |cfg| {
        cfg.timeouts = next;
    });
}

fn timeout_field_cell(
    field: TimeoutField,
    invalid: Signal<bool>,
    timeouts: Signal<ProxyTimeouts>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (min, max) = field.bounds();
    let (zh, en) = field.labels();
    let placeholder = SharedString::from(field.placeholder());
    let focused = signal(false);
    let submit_controls = controls.clone();

    let step_btn_style = |s: StyleRefinement, is_left: bool| {
        let s = s
            .w(px(26.0))
            .h_full()
            .items_center()
            .justify_center()
            .bg(AdaptiveColor::TRANSPARENT);
        if is_left {
            s.border_r(px(1.0)).border_r_color(border_subtle())
        } else {
            s.border_l(px(1.0)).border_l_color(border_subtle())
        }
    };

    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap_1()
        .child(
            text(tr(zh, en))
                .text_xs()
                .text_color(fg_secondary())
                .truncate(),
        )
        .child(
            number_input()
                .w_full()
                .h(px(30.0))
                .flex_row()
                .items_center()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(move || {
                    if invalid.get() {
                        status_err_fg()
                    } else if focused.get() {
                        accent_blue()
                    } else {
                        border_control()
                    }
                })
                .bg(bg_control())
                .overflow_hidden()
                .value(move || Some(field.value(timeouts.get()) as f64))
                .min(Some(min as f64))
                .max(Some(max as f64))
                .step(1.0)
                .placeholder(Some(placeholder))
                .accessibility_label(tr_opt(zh, en))
                .input_style(move |s| {
                    s.flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .px_2()
                        .text_center()
                        .text_size(scaled_px(12.0))
                        .text_color(fg_primary())
                        .tabular_nums()
                })
                .decrement_button_class(Some(SharedString::new_static(
                    "hover:opacity-80 active:opacity-60 disabled:opacity-35",
                )))
                .increment_button_class(Some(SharedString::new_static(
                    "hover:opacity-80 active:opacity-60 disabled:opacity-35",
                )))
                .decrement_button_style(move |s| step_btn_style(s, true))
                .increment_button_style(move |s| step_btn_style(s, false))
                .decrement_button(text("−").text_xs().text_color(fg_secondary()))
                .increment_button(text("+").text_xs().text_color(fg_secondary()))
                .on_focus(move || focused.set(true))
                .on_blur(move || {
                    focused.set(false);
                    invalid.set(false);
                })
                .on_change(move |val: &Option<f64>| {
                    if let Some(secs) = parse_step_value(*val, min, max) {
                        invalid.set(false);
                        let next = field.apply(timeouts.get_untracked(), secs);
                        if next != timeouts.get_untracked() {
                            commit_proxy_timeouts(timeouts, &controls, next);
                        }
                    } else {
                        invalid.set(true);
                    }
                })
                .on_submit(move |val: &Option<f64>| {
                    if let Some(secs) = parse_step_value(*val, min, max) {
                        invalid.set(false);
                        let next = field.apply(timeouts.get_untracked(), secs);
                        if next != timeouts.get_untracked() {
                            commit_proxy_timeouts(timeouts, &submit_controls, next);
                        }
                    }
                }),
        )
}

/// Renders the Forwarding Timeouts card inside Settings → Network & Upstream
/// (shared by Desktop & Web Console).
pub(crate) fn forwarding_timeouts_card(
    timeouts: Signal<ProxyTimeouts>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let errors = TimeoutFieldErrors::new();
    let any_invalid = move || errors.any();
    let reset_disabled = move || timeouts.get().is_default() && !any_invalid();
    let reset_controls = controls.clone();

    settings_card(
        "转发超时",
        "Forwarding Timeouts",
        view()
            .w_full()
            .gap_2()
            .flex_col()
            .child(
                text(tr(
                    "应用于正向代理、反向代理、上游代理与中继，修改后立即对新连接生效。",
                    "Applies to forward, reverse, upstream proxy, and relay; takes effect immediately for new connections.",
                ))
                .text_xs()
                .text_color(fg_muted()),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .gap_2p5()
                    .child(timeout_field_cell(
                        TimeoutField::Connect,
                        errors.connect,
                        timeouts,
                        controls.clone(),
                    ))
                    .child(timeout_field_cell(
                        TimeoutField::ResponseHeader,
                        errors.response_header,
                        timeouts,
                        controls.clone(),
                    )),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .gap_2p5()
                    .child(timeout_field_cell(
                        TimeoutField::Idle,
                        errors.idle,
                        timeouts,
                        controls.clone(),
                    ))
                    .child(timeout_field_cell(
                        TimeoutField::Relay,
                        errors.relay,
                        timeouts,
                        controls,
                    )),
            )
            .child(when(any_invalid, || {
                validation_err_line(
                    "请输入有效整数秒：建连/空闲 1–3600，响应头 0–3600（0 不限），中继 1–300（当前沿用上次有效配置）",
                    "Enter integer seconds: Connect/Idle 1–3600, Response header 0–3600 (0 = none), Relay 1–300 (previous setting remains active)",
                )
            }))
            .child(
                ui_row_between()
                    .child(
                        text(tr(
                            "默认：20s / 不限 / 45s / 5s",
                            "Defaults: 20s / none / 45s / 5s",
                        ))
                        .text_xs()
                        .tabular_nums()
                        .text_color(fg_muted()),
                    )
                    .child(
                        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                            .disabled(reset_disabled)
                            .accessibility_label(tr_opt("恢复默认超时配置", "Reset default timeouts"))
                            .on_press(move || {
                                let defaults = ProxyTimeouts::default();
                                errors.clear_all();
                                commit_proxy_timeouts(timeouts, &reset_controls, defaults);
                            })
                            .child(text(tr("恢复默认", "Reset defaults")).text_xs()),
                    ),
            ),
    )
}
