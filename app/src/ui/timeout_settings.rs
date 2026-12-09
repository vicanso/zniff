//! Settings → Network & Upstream card for configuring proxy forwarding and relay timeouts.

#[allow(unused_imports)]
use super::*;

use crate::config::{
    DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_IDLE_TIMEOUT_SECS, DEFAULT_RELAY_TIMEOUT_SECS,
    DEFAULT_RESPONSE_HEADER_TIMEOUT_SECS, MAX_PROXY_TIMEOUT_SECS, MAX_RELAY_TIMEOUT_SECS,
    ProxyTimeouts,
};

#[derive(Clone, Copy)]
struct TimeoutDrafts {
    connect: Signal<String>,
    response_header: Signal<String>,
    idle: Signal<String>,
    relay: Signal<String>,
}

impl TimeoutDrafts {
    fn from_timeouts(current: ProxyTimeouts) -> Self {
        Self {
            connect: signal(current.connect_secs.to_string()),
            response_header: signal(current.response_header_secs.to_string()),
            idle: signal(current.idle_secs.to_string()),
            relay: signal(current.relay_secs.to_string()),
        }
    }

    fn sync_from(&self, next: ProxyTimeouts) {
        if ProxyTimeouts::parse_secs(&self.connect.get_untracked(), 1, MAX_PROXY_TIMEOUT_SECS)
            != Some(next.connect_secs)
        {
            self.connect.set(next.connect_secs.to_string());
        }
        if ProxyTimeouts::parse_secs(
            &self.response_header.get_untracked(),
            0,
            MAX_PROXY_TIMEOUT_SECS,
        ) != Some(next.response_header_secs)
        {
            self.response_header
                .set(next.response_header_secs.to_string());
        }
        if ProxyTimeouts::parse_secs(&self.idle.get_untracked(), 1, MAX_PROXY_TIMEOUT_SECS)
            != Some(next.idle_secs)
        {
            self.idle.set(next.idle_secs.to_string());
        }
        if ProxyTimeouts::parse_secs(&self.relay.get_untracked(), 1, MAX_RELAY_TIMEOUT_SECS)
            != Some(next.relay_secs)
        {
            self.relay.set(next.relay_secs.to_string());
        }
    }

    fn reset_to(&self, defaults: ProxyTimeouts) {
        self.connect.set(defaults.connect_secs.to_string());
        self.response_header
            .set(defaults.response_header_secs.to_string());
        self.idle.set(defaults.idle_secs.to_string());
        self.relay.set(defaults.relay_secs.to_string());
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
    draft: Signal<String>,
    timeouts: Signal<ProxyTimeouts>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (min, max) = field.bounds();
    let (zh, en) = field.labels();
    let placeholder = field.placeholder();
    let invalid = move || ProxyTimeouts::parse_secs(&draft.get(), min, max).is_none();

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
            ui_validated_input(
                draft,
                tr(zh, en),
                placeholder,
                invalid,
                || false,
                move |raw| {
                    draft.set(raw.to_string());
                    if let Some(secs) = ProxyTimeouts::parse_secs(raw, min, max) {
                        let next = field.apply(timeouts.get_untracked(), secs);
                        commit_proxy_timeouts(timeouts, &controls, next);
                    }
                },
            )
            .h(px(30.0))
            .tabular_nums()
            .focus(move |s| {
                s.border_color(move || {
                    if invalid() {
                        status_err_fg()
                    } else {
                        accent_blue()
                    }
                })
            }),
        )
}

/// Renders the Forwarding Timeouts card inside Settings → Network & Upstream
/// (shared by Desktop & Web Console).
pub(crate) fn forwarding_timeouts_card(
    timeouts: Signal<ProxyTimeouts>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let drafts = TimeoutDrafts::from_timeouts(timeouts.get_untracked());
    effect(move || {
        drafts.sync_from(timeouts.get());
    });

    let any_invalid = move || {
        ProxyTimeouts::parse_secs(&drafts.connect.get(), 1, MAX_PROXY_TIMEOUT_SECS).is_none()
            || ProxyTimeouts::parse_secs(&drafts.response_header.get(), 0, MAX_PROXY_TIMEOUT_SECS)
                .is_none()
            || ProxyTimeouts::parse_secs(&drafts.idle.get(), 1, MAX_PROXY_TIMEOUT_SECS).is_none()
            || ProxyTimeouts::parse_secs(&drafts.relay.get(), 1, MAX_RELAY_TIMEOUT_SECS).is_none()
    };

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
                        drafts.connect,
                        timeouts,
                        controls.clone(),
                    ))
                    .child(timeout_field_cell(
                        TimeoutField::ResponseHeader,
                        drafts.response_header,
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
                        drafts.idle,
                        timeouts,
                        controls.clone(),
                    ))
                    .child(timeout_field_cell(
                        TimeoutField::Relay,
                        drafts.relay,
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
                                drafts.reset_to(defaults);
                                commit_proxy_timeouts(timeouts, &reset_controls, defaults);
                            })
                            .child(text(tr("恢复默认", "Reset defaults")).text_xs()),
                    ),
            ),
    )
}
