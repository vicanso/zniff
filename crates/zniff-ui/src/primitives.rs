use nsh_core::prelude::*;

use crate::appearance::scaled_px;
use crate::context::tr;
use crate::kit::{
    ButtonVariant, ControlSize, TEXT_SM, TRACKING_HEADING, UI_WEIGHT_MEDIUM, control_height_px,
    current_density, ui_button, ui_pick,
};
use crate::theme::{
    accent_blue_text, bg_control, border_control, fg_muted, fg_primary, fg_secondary,
};

#[allow(unused_imports)]
pub use crate::detail_cards::*;

pub const LIST_INSET: f32 = 14.0;
pub const CONTROL_H: f32 = ControlSize::Sm.height();
pub const CONTROL_TEXT: f32 = TEXT_SM;

pub const FOLD_QUERY: u8 = 1;
pub const FOLD_DIFF: u8 = 1 << 1;
pub const FOLD_MESSAGES: u8 = 1 << 2;
pub const FOLD_RES_BODY: u8 = 1 << 3;
pub const FOLD_RES_HEADERS: u8 = 1 << 4;
pub const FOLD_REQ_HEADERS: u8 = 1 << 5;
pub const FOLD_REQ_BODY: u8 = 1 << 6;

pub const BODY_LINE_H: f32 = 18.0;
pub const BODY_LINES: usize = 15;
pub const BODY_CHROME: f32 = 16.0;
/// One page of a UTF-8 body in the detail pane. The record can be up to 1 MB.
pub const BODY_DISPLAY_CAP: usize = 256 * 1024;

/// `ready_detail` padding (`pl_3p5` + `pr_5`) and the card border, between the pane and the hex area.
pub const HEX_AREA_CHROME: f32 = 14.0 + 20.0 + 2.0;
/// Horizontal padding of the hex text (`pl_3p5` + `pr_5`).
pub const HEX_TEXT_PAD: f32 = 14.0 + 20.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Empty,
    Gone,
    Ready,
}

#[derive(Clone, PartialEq)]
pub struct HeaderLine {
    pub key: u32,
    pub name: String,
    pub value: String,
    pub hint: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextWindow {
    pub offset: usize,
    pub end: usize,
    pub total: usize,
}

impl TextWindow {
    pub fn has_prev(self) -> bool {
        self.offset > 0
    }

    pub fn has_more(self) -> bool {
        self.end < self.total
    }
}

pub fn compact_control_text(label: impl IntoReactive<SharedString>, size: f32) -> Text {
    text(label)
        .number_of_lines(1)
        .text_size(move || scaled_px(size))
        .font_weight(UI_WEIGHT_MEDIUM)
}

pub fn control_text(label: impl IntoReactive<SharedString>) -> Text {
    compact_control_text(label, CONTROL_TEXT)
}

pub fn detail_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Outline, ControlSize::Sm)
        .h(move || {
            if current_density().is_touch() {
                control_height_px(ControlSize::Xs)
            } else {
                control_height_px(ControlSize::Sm)
            }
        })
        .hit_slop(|| {
            crate::kit::touch_hit_slop(
                if current_density().is_touch() {
                    control_height_px(ControlSize::Xs).0
                } else {
                    control_height_px(ControlSize::Sm).0
                },
                None,
            )
        })
        .style_with(|s| {
            if current_density().is_touch() {
                s.px_2p5()
                    .bg(AdaptiveColor::TRANSPARENT)
                    .border_color(AdaptiveColor::TRANSPARENT)
                    .shadow_none()
            } else {
                s.px_2()
                    .bg(bg_control())
                    .border_color(border_control())
                    .shadow_2xs()
            }
        })
        .on_press(move |_: &()| on_press())
        .child(
            control_text(label)
                .text_size(move || {
                    if current_density().is_touch() {
                        crate::kit::control_text_px(ControlSize::Xs)
                    } else {
                        scaled_px(CONTROL_TEXT)
                    }
                })
                .text_color(move || {
                    if current_density().is_touch() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}

pub fn section_title(label: impl IntoReactive<SharedString>) -> Text {
    text(label)
        .text_size(move || {
            scaled_px(if current_density().is_touch() {
                13.5
            } else {
                TEXT_SM
            })
        })
        .letter_spacing(px(TRACKING_HEADING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || {
            if current_density().is_touch() {
                fg_primary()
            } else {
                fg_secondary()
            }
        })
}

pub fn muted_line(label: impl IntoReactive<SharedString>) -> Text {
    text(label)
        .text_size(move || scaled_px(TEXT_SM))
        .text_color(fg_muted())
}

pub fn label_tip(zh: &'static str, en: &'static str) -> impl IntoTooltip {
    crate::kit::ui_tooltip(tr(zh, en))
}

pub fn label_tip_unless(
    open: Signal<bool>,
    zh: &'static str,
    en: &'static str,
) -> impl IntoTooltip {
    crate::kit::ui_tooltip_disabled(move || open.get(), tr(zh, en))
}

pub fn cert_display_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(path)
}

/// Ensures class-driven `pointer_events` (`PointerEvents::None` / `BoxNone`) on internal
/// child overlays of `editor()` and `diff_view()` are emitted as `MountItem::ViewProps`
/// even when `pace_hold` (`PACE_AFTER = 64`) defers view creation inside a `scroll()`.
pub fn guard_culled_pointer_events(el: View) -> View {
    let ready = signal(false);
    el.pointer_events(move || ui_pick(ready.get(), PointerEvents::Auto, PointerEvents::None))
        .on_layout(move |_: &Bounds<Points>| {
            if !ready.get_untracked() {
                ready.set(true);
            }
        })
}

/// Opts an outer `scroll()`'s content subtree out of `nsh-core` `cull_scope`
/// and `pace::sight` deferral while keeping `Transform::is_identity() == true`.
pub fn uncull_nested_scroll(el: View) -> View {
    el.translate_x(px(0.0))
}

/// Formats compact badge text for HTTP status codes, tunnels, and errors.
pub fn http_status_badge_label(status: Option<u16>, has_error: bool, is_tunnel: bool) -> String {
    if let Some(code) = status {
        code.to_string()
    } else if is_tunnel {
        "TUN".to_string()
    } else if has_error {
        "ERR".to_string()
    } else {
        "...".to_string()
    }
}

/// Formats a short protocol pill label (`HTTP/1.1`, `HTTP/2`, `WS`, `TUN`, `MARK`).
pub fn short_protocol_badge(proto: zniff_core::session::Protocol) -> &'static str {
    match proto {
        zniff_core::session::Protocol::Http11 => "HTTP/1.1",
        zniff_core::session::Protocol::Http2 => "HTTP/2",
        zniff_core::session::Protocol::WebSocket => "WS",
        zniff_core::session::Protocol::Tunnel => "TUN",
        zniff_core::session::Protocol::Marker => "MARK",
    }
}

pub fn body_line_count(text: &str) -> usize {
    text.lines().count().max(1)
}

pub fn body_box_height(lines: usize) -> f32 {
    (lines.clamp(1, BODY_LINES) as f32) * BODY_LINE_H + BODY_CHROME
}

const EDITOR_CHAR_W: f32 = 7.2;
const EDITOR_GUTTER_W: f32 = 84.0;
const EDITOR_FALLBACK_COLS: usize = 80;

pub fn editor_wrap_cols(width: f32) -> usize {
    if width <= EDITOR_GUTTER_W {
        EDITOR_FALLBACK_COLS
    } else {
        (((width - EDITOR_GUTTER_W) / EDITOR_CHAR_W).floor() as usize).max(20)
    }
}

pub fn wrapped_line_count(text: &str, cols: usize) -> usize {
    let cols = cols.max(1);
    let mut rows = 0usize;
    for line in text.lines() {
        rows += line.chars().count().div_ceil(cols).max(1);
        if rows > BODY_LINES {
            break;
        }
    }
    rows.max(1)
}

pub fn editor_box_height(text: &str, width: f32) -> f32 {
    body_box_height(wrapped_line_count(text, editor_wrap_cols(width)))
}

/// `0001  ` plus `per_row` bytes. A 32-byte row leaves one extra space after
/// the 16th byte.
pub fn hex_display_rows(body: &[u8], per_row: usize) -> String {
    let per_row = per_row.max(1);
    let mut out = String::with_capacity(body.len() * 4);
    for (index, byte) in body.iter().enumerate() {
        if index % per_row == 0 {
            if index > 0 {
                out.push('\n');
            }
            let row = index / per_row + 1;
            out.push_str(&format!("{row:04}  "));
        } else if per_row > 16 && index % 16 == 0 {
            out.push(' ');
        }
        out.push_str(&format!("{byte:02x} "));
    }
    out
}

pub fn hex_line_width(bytes: usize) -> f32 {
    const CHAR: f32 = 7.25;
    let gaps = if bytes > 16 {
        (bytes / 16 - 1) as f32
    } else {
        0.0
    };
    (6.0 + 3.0 * bytes as f32 + gaps) * CHAR
}

pub fn hex_row_bytes(width: f32) -> usize {
    if width + 0.01 >= hex_line_width(32) {
        32
    } else {
        16
    }
}

pub fn hex_area_width(pane: f32) -> f32 {
    (pane - HEX_AREA_CHROME).max(0.0)
}

pub fn hex_cols_for_pane(pane: f32) -> usize {
    if pane <= 0.0 {
        16
    } else {
        hex_row_bytes(hex_area_width(pane) - HEX_TEXT_PAD)
    }
}

/// Builds a valid whitespace-free `mark:<token>` filter term for a marker label.
pub fn marker_filter_token(label: &str) -> String {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return "mark:".to_string();
    }
    let token = trimmed
        .split_whitespace()
        .max_by_key(|part| part.chars().count())
        .unwrap_or(trimmed);
    format!("mark:{token}")
}

/// Splits a filter expression into atomic AND tokens using the same pipe/comma OR
/// joining rules as `session::FlowStage::parse`.
pub fn split_filter_tokens(filter: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in filter
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let normalized = zniff_core::session::normalize_filter_pipes(line);
        for token in join_comma_or_tokens(&normalized) {
            if !token.is_empty() {
                out.push(token);
            }
        }
    }
    out
}

fn join_comma_or_tokens(normalized: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut join_next = false;
    for raw in zniff_core::session::split_filter_words(normalized) {
        if raw == "," {
            join_next = true;
            continue;
        }
        if let Some(rest) = raw.strip_prefix(',') {
            if let Some(last) = tokens.last_mut() {
                last.push(',');
                last.push_str(rest);
            } else if !rest.is_empty() {
                tokens.push(rest.to_string());
            }
            join_next = raw.ends_with(',');
            continue;
        }
        if join_next {
            if let Some(last) = tokens.last_mut() {
                if !last.ends_with(',') {
                    last.push(',');
                }
                last.push_str(&raw);
            } else {
                tokens.push(raw);
            }
            join_next = tokens.last().is_some_and(|t| t.ends_with(','));
            continue;
        }
        join_next = raw.ends_with(',');
        tokens.push(raw);
    }
    tokens
}
