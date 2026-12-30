//! High-leverage styled input, code-editor, card, banner, badge, and disclosure primitives.
//!
//! Pill, chip, row, copy, and timed confirm-danger buttons live in [`super::button`].
//! Example (`ui_code_editor`):
//! ```ignore
//! ui_code_editor(
//!     move || SharedString::from(src.get()),
//!     "tsx",
//!     CodeEditorOpts::default(),
//!     move |next| src.set(next.to_string()),
//! )
//! ```

#[allow(unused_imports)]
use crate::prelude::*;

use nsh_core::element::IntoProp;

use super::surface::{badge_tone_colors, style_switch_parts, ui_input_a11y, ui_rotating_chevron};
use super::tokens::{
    BadgeTone, ControlSize, MOTION_INSTANT_MS, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_SM, TEXT_XS,
    TOUCH_TARGET_MIN_PT, TRACKING_CAPTION, TypeRole, apply_touch_input_chrome,
    apply_touch_row_chrome, apply_type_role, control_height_px, control_text_px, current_density,
    motion_ms,
};

type EditorChangeCb = Box<dyn Fn(&SharedString)>;

fn text_input_core(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    on_change: impl Fn(&str) + 'static,
    cell: bool,
) -> Input {
    ui_input_a11y(input(), a11y_label)
        .value(value)
        .placeholder(placeholder)
        .placeholder_color(move || color(fg_muted()))
        // Technical inputs (URLs, hostnames, filter DSL, headers, credentials) must
        // suppress OS autocorrect, autocapitalization, and spellcheck squiggles by default;
        // static setters let callers override explicitly when prose input is desired.
        .auto_capitalize(AutoCapitalize::None)
        .auto_correct(false)
        .spell_check(false)
        .w_full()
        .h(move || {
            if current_density().is_touch() {
                control_height_px(ControlSize::Md)
            } else {
                control_height_px(ControlSize::Sm)
            }
        })
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .style_with(move |s| {
            if cell && current_density().is_touch() {
                s.px_4().rounded(px(0.0))
            } else {
                apply_touch_input_chrome(s, ControlSize::Sm)
            }
        })
        .bg(move || {
            if !current_density().is_touch() {
                bg_code()
            } else if cell {
                AdaptiveColor::TRANSPARENT
            } else {
                super::touch_sheet::touch_control_bg()
            }
        })
        .border(move || {
            px(if current_density().is_touch() {
                0.0
            } else {
                1.0
            })
        })
        .border_color(border_control())
        .focus(move |s| {
            if cell && current_density().is_touch() {
                s
            } else {
                s.border(move || {
                    px(if current_density().is_touch() {
                        2.0
                    } else {
                        1.0
                    })
                })
                .border_color(move || {
                    if current_density().is_touch() {
                        focus_ring()
                    } else {
                        accent_blue()
                    }
                })
            }
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .text_size(move || control_text_px(ControlSize::Md))
        .text_color(fg_primary())
        .on_change(on_change)
}

fn sized_text_input_core(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
    cell: bool,
) -> Input {
    let field = text_input_core(value, a11y_label, placeholder, on_change, cell)
        .h(move || {
            let base = scaled_px(height);
            if !multiline && current_density().is_touch() {
                px(base.0.max(TOUCH_TARGET_MIN_PT))
            } else {
                base
            }
        })
        .multiline(multiline);
    if multiline {
        if cell { field.py_3() } else { field.py_2() }
    } else {
        field
    }
}

/// Standard single-line styled `nsh_base::Input` (`28px` on `Compact`, `44px` borderless `RADIUS_LG` on `Touch`),
/// with autocorrect, autocapitalization, and spellcheck disabled by default.
pub fn ui_text_input(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    text_input_core(value, a11y_label, placeholder, on_change, false)
}

/// Borderless, transparent grouped-cell `nsh_base::Input` aligned with `px_4` touch rows,
/// with technical-input defaults (`auto_capitalize(None)`, `auto_correct(false)`, `spell_check(false)`).
pub fn ui_cell_text_input(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    text_input_core(value, a11y_label, placeholder, on_change, true)
}

/// Height-customizable styled `Input` supporting single-line or multiline modes with technical-input defaults.
pub fn ui_text_input_sized(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    sized_text_input_core(
        value,
        a11y_label,
        placeholder,
        height,
        multiline,
        on_change,
        false,
    )
}

/// Height-customizable grouped-cell `Input` aligned with `px_4` touch rows with technical-input defaults.
pub fn ui_cell_text_input_sized(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    sized_text_input_core(
        value,
        a11y_label,
        placeholder,
        height,
        multiline,
        on_change,
        true,
    )
}

/// Validated `Input` supporting dynamic invalid borders, optional password masking, and technical-input defaults.
pub fn ui_validated_input(
    value: impl IntoReactive<String> + 'static,
    a11y_label: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    invalid: impl Fn() -> bool + Copy + 'static,
    masked: impl Fn() -> bool + Copy + 'static,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    ui_text_input(value, a11y_label, placeholder, on_change)
        .masked(masked)
        .border(move || {
            px(if !current_density().is_touch() || invalid() {
                1.0
            } else {
                0.0
            })
        })
        .border_color(move || {
            if invalid() {
                status_err_fg()
            } else {
                border_control()
            }
        })
        .focus(move |s| {
            s.border(move || {
                px(if current_density().is_touch() && !invalid() {
                    2.0
                } else {
                    1.0
                })
            })
            .border_color(move || {
                if invalid() {
                    status_err_fg()
                } else if current_density().is_touch() {
                    focus_ring()
                } else {
                    accent_blue()
                }
            })
        })
}

/// Layout and behavior options for [`ui_code_editor`] and [`ui_readonly_code_editor`].
#[derive(Debug, Clone, Copy)]
pub struct CodeEditorOpts {
    pub read_only: bool,
    pub line_numbers: bool,
    pub folding: bool,
    pub soft_wrap: bool,
    pub font_size: f32,
    pub line_height: f32,
}

impl Default for CodeEditorOpts {
    fn default() -> Self {
        Self {
            read_only: false,
            line_numbers: true,
            folding: true,
            soft_wrap: false,
            font_size: TEXT_SM,
            line_height: 19.0,
        }
    }
}

impl CodeEditorOpts {
    /// Compact editor preset suitable for inline key/value blocks (`11px`, no gutter).
    pub const fn compact() -> Self {
        Self {
            read_only: false,
            line_numbers: false,
            folding: false,
            soft_wrap: false,
            font_size: TEXT_XS,
            line_height: 17.0,
        }
    }

    /// Read-only code preview preset (`soft_wrap: true`, no line numbers).
    pub const fn readonly_preview() -> Self {
        Self {
            read_only: true,
            line_numbers: false,
            folding: false,
            soft_wrap: true,
            font_size: TEXT_SM,
            line_height: 18.0,
        }
    }
}

fn build_guarded_code_editor<V, Mv, L, Ml>(
    value: V,
    language: L,
    opts: CodeEditorOpts,
    on_change: Option<EditorChangeCb>,
) -> View
where
    V: IntoProp<Option<SharedString>, Mv>,
    L: IntoProp<Option<SharedString>, Ml>,
{
    ensure_highlighters_registered();
    guard_culled_pointer_events(view()).size_full().child({
        let mut ed = editor()
            .value(value)
            .language(language)
            .read_only(opts.read_only)
            .line_numbers(opts.line_numbers)
            .folding(opts.folding)
            .soft_wrap(opts.soft_wrap)
            .font_size(move || scaled_px(opts.font_size))
            .line_height(move || scaled_px(opts.line_height))
            .scroll_beyond_last_line(false)
            .size_full();
        if let Some(cb) = on_change {
            ed = ed.on_change(move |next: &nsh_base::EditorChange| cb(&next.value));
        }
        ed
    })
}

/// Editable syntax-highlighted `nsh_base::editor()` wrapped in `guard_culled_pointer_events(view())`.
pub fn ui_code_editor<V, Mv, L, Ml>(
    value: V,
    language: L,
    opts: CodeEditorOpts,
    on_change: impl Fn(&SharedString) + 'static,
) -> View
where
    V: IntoProp<Option<SharedString>, Mv>,
    L: IntoProp<Option<SharedString>, Ml>,
{
    build_guarded_code_editor(value, language, opts, Some(Box::new(on_change)))
}

/// Read-only syntax-highlighted `nsh_base::editor()` wrapped in `guard_culled_pointer_events(view())`.
pub fn ui_readonly_code_editor<V, Mv, L, Ml>(value: V, language: L, opts: CodeEditorOpts) -> View
where
    V: IntoProp<Option<SharedString>, Mv>,
    L: IntoProp<Option<SharedString>, Ml>,
{
    build_guarded_code_editor(value, language, opts, None)
}

/// Reactive semantic badge whose background & text colors track `tone()`.
pub fn ui_tone_badge(
    label: impl IntoReactive<SharedString>,
    tone: impl Fn() -> BadgeTone + Copy + 'static,
) -> View {
    let weight = if current_density().is_touch() {
        FontWeight::SEMIBOLD
    } else {
        UI_WEIGHT_MEDIUM
    };
    view()
        .px_1p5()
        .py(px(1.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .style_with(|s| {
            if current_density().is_touch() {
                s.h(scaled_px(20.0)).px_2().py_0().rounded_full()
            } else {
                s
            }
        })
        .bg(move || badge_tone_colors(tone()).0)
        .child(
            text(label)
                .number_of_lines(1)
                .text_size(move || {
                    scaled_px(if current_density().is_touch() {
                        12.0
                    } else {
                        TEXT_XS
                    })
                })
                .font_weight(weight)
                .text_color(move || badge_tone_colors(tone()).1),
        )
}

/// Touch/mobile grouped list header (`Caption` 13pt, `SEMIBOLD`, `fg_muted()`, non-uppercase).
pub fn ui_group_header(title: impl IntoReactive<SharedString>) -> Text {
    apply_type_role(text(title), TypeRole::Caption)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg_muted())
}

/// Compact muted group heading (`TEXT_XS`, `SEMIBOLD`).
pub fn ui_group_label(title: impl IntoReactive<SharedString>) -> Text {
    text(title)
        .text_size(move || scaled_px(TEXT_XS))
        .letter_spacing(px(TRACKING_CAPTION))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg_muted())
}

/// Horizontal key-value row with label and right-aligned value element.
pub fn ui_kv_row(label: impl IntoReactive<SharedString>, trailing: impl IntoElement) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || scaled_px(TEXT_SM))
                .text_color(fg_secondary()),
        )
        .child(trailing)
}

/// Rounded bordered card surface (`bg_card()`, `RADIUS_LG`).
pub fn ui_card() -> View {
    view()
        .w_full()
        .p_3()
        .gap_2p5()
        .flex_col()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_card())
        .shadow_xs()
}

fn banner_colors(tone: BadgeTone) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match tone {
        BadgeTone::Neutral => (bg_chrome(), border_subtle(), fg_secondary()),
        BadgeTone::Accent => (accent_blue_soft(), accent_blue_border(), accent_blue_text()),
        BadgeTone::Ok => (status_ok_bg(), border_subtle(), status_ok_fg()),
        BadgeTone::Warn => (status_warn_bg(), border_subtle(), status_warn_fg()),
        BadgeTone::Err => (status_err_bg(), border_subtle(), status_err_fg()),
    }
}

/// Inline status banner container styled by static [`BadgeTone`].
pub fn ui_banner(tone: BadgeTone, content: impl IntoElement) -> View {
    ui_reactive_banner(move || tone, content)
}

/// Inline banner container whose colors react to `tone()`.
pub fn ui_reactive_banner(
    tone: impl Fn() -> BadgeTone + Copy + 'static,
    content: impl IntoElement,
) -> View {
    view()
        .w_full()
        .px_3()
        .py_2()
        .gap_1p5()
        .flex_col()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(move || banner_colors(tone()).1)
        .bg(move || banner_colors(tone()).0)
        .child(content)
}

/// Standard 11px body text colored for a [`BadgeTone`] banner.
pub fn ui_banner_text(tone: BadgeTone, label: impl IntoReactive<SharedString>) -> Text {
    text(label)
        .text_size(move || scaled_px(TEXT_XS))
        .line_height(move || scaled_px(16.0))
        .text_color(banner_colors(tone).2)
}

/// Animated `nsh_base::collapsible().reveal(true)` section with rotating chevron header.
pub fn ui_collapsible_section(
    open: impl Fn() -> bool + Copy + 'static,
    on_toggle: impl Fn() + 'static,
    a11y_label: impl Fn() -> Option<SharedString> + Copy + 'static,
    header_content: impl IntoElement,
    content: impl IntoElement,
) -> nsh_base::CollapsibleElement {
    collapsible()
        .open(open)
        .reveal(true)
        .w_full()
        .border_t_1()
        .border_t_color(border_subtle())
        .bg(bg_chrome())
        .overflow_hidden()
        .content(content)
        .child(
            button()
                .w_full()
                .px_3()
                .py_2()
                .style_with(apply_touch_row_chrome)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(a11y_label)
                .expanded(move || Some(open()))
                .on_press(move |_: &()| on_toggle())
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(ui_rotating_chevron(10.0, open, || color(fg_secondary())))
                        .child(header_content),
                ),
        )
}

/// Compact `28x16` toggle switch (`nsh_base::switch()`) sharing track/thumb tokens with [`ui_switch_row`].
pub fn ui_compact_switch(
    checked: impl Fn() -> bool + 'static,
    a11y_label: impl Fn() -> Option<SharedString> + Copy + 'static,
    on_toggle: impl Fn(bool) + 'static,
) -> nsh_base::SwitchElement {
    style_switch_parts(
        switch()
            .flex_shrink_0()
            .p_0p5()
            .rounded_full()
            .focus_visible(apply_focus_ring)
            .accessibility_label(a11y_label)
            .checked(checked)
            .on_change(move |next: &bool| on_toggle(*next)),
        false,
    )
}

fn build_checkbox_indicator(
    box_size: f32,
    radius: f32,
    glyph_size: f32,
    checked: impl Fn() -> bool + Copy + 'static,
    uncheck_bg: AdaptiveColor,
    on_toggle: impl Fn(bool) + 'static,
) -> nsh_base::CheckboxElement {
    checkbox()
        .checked(checked)
        .flex_shrink_0()
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_change(move |next: &bool| on_toggle(*next))
        .indicator_style(move |s| {
            s.w(px(box_size))
                .h(px(box_size))
                .rounded(px(radius))
                .border_1()
                .border_color(border_strong())
                .bg(uncheck_bg)
                .items_center()
                .justify_center()
                .checked(|c| c.border_color(accent_blue()).bg(accent_blue()))
        })
        .indicator(when(checked, move || {
            glyph_px(glyph_size, || Glyph::Check, || color(fg_on_accent()))
        }))
}

/// Standalone `16x16` checkbox built on `nsh_base::checkbox()` with themed check glyph.
pub fn ui_checkbox(
    checked: impl Fn() -> bool + Copy + 'static,
    a11y_label: impl Fn() -> Option<SharedString> + Copy + 'static,
    on_toggle: impl Fn(bool) + 'static,
) -> nsh_base::CheckboxElement {
    build_checkbox_indicator(16.0, RADIUS_SM, 10.0, checked, bg_control(), on_toggle)
        .w(px(16.0))
        .h(px(16.0))
        .hit_slop(move || {
            if current_density().is_touch() {
                EdgeInsets::all(px(14.0))
            } else {
                EdgeInsets::default()
            }
        })
        .accessibility_label(a11y_label)
}
