#[allow(unused_imports)]
use crate::prelude::*;

macro_rules! rgb_tokens {
    ($($(#[$meta:meta])* $name:ident => ($light:expr, $dark:expr);)*) => {
        $(
            $(#[$meta])*
            pub fn $name() -> AdaptiveColor {
                AdaptiveColor::rgb($light, $dark)
            }
        )*
    };
}

rgb_tokens! {
    bg_canvas => (0xf5f5f7, 0x141416);
    bg_plain => (0xffffff, 0x000000);
    bg_grouped => (0xf2f2f7, 0x000000);
    bg_grouped_cell => (0xffffff, 0x1c1c1e);
    bg_cell_pressed => (0xd1d1d6, 0x2c2c2e);
    bg_grouped_elevated => (0xf2f2f7, 0x1c1c1e);
    bg_grouped_cell_elevated => (0xffffff, 0x2c2c2e);
    bg_control_elevated => (0xe5e5ea, 0x3a3a3c);
    bg_cell_pressed_elevated => (0xd1d1d6, 0x3a3a3c);
    bg_segmented_track_touch => (0xe5e5ea, 0x1c1c1e);
    bg_segmented_thumb_touch => (0xffffff, 0x3a3a3c);
    separator_hairline => (0xc6c6c8, 0x38383a);
    bg_chrome => (0xffffff, 0x1c1c1e);
    bg_sidebar => (0xf2f2f7, 0x18181a);
    bg_list => (0xffffff, 0x141416);
    bg_card => (0xffffff, 0x1e1e20);
    bg_code => (0xf5f5f7, 0x161618);
    bg_control => (0xefeff4, 0x28282b);
    bg_control_hover => (0xe5e5ea, 0x323236);
    bg_control_active => (0xd6d6dc, 0x3b3b40);
    border_strong => (0xdddde2, 0x2e2e32);
    border_subtle => (0xececf0, 0x242428);
    border_control => (0xcfcfd6, 0x3e3e44);
    border_divider => (0xc7c7cc, 0x48484d);
    fg_primary => (0x1d1d1f, 0xf5f5f7);
    fg_secondary => (0x3a3a3c, 0xd1d1d6);
    fg_muted => (0x4d4d52, 0xb4b4ba);
    fg_on_accent => (0xffffff, 0xffffff);
    accent_blue => (0x0071e3, 0x0071e3);
    accent_blue_hover => (0x0060c4, 0x0060c4);
    accent_blue_active => (0x004fa3, 0x004fa3);
    accent_blue_soft => (0xe8f2ff, 0x142a47);
    accent_blue_soft_hover => (0xd4e6ff, 0x1b385e);
    accent_blue_border => (0x8ec0ff, 0x28548a);
    accent_blue_text => (0x0058b8, 0x64b5ff);
    /// High-contrast keyboard focus ring color (`>= 3:1` WCAG 2.1 SC 1.4.11 on all surfaces).
    focus_ring => (0x0071e3, 0x409cff);
    /// The baseline row's leading bar. Same red as the diff view's old side.
    baseline_mark => (0xd70015, 0xff6961);
    /// The current row in a diff. Same green as the diff view's new side.
    diff_current_mark => (0x147034, 0x32d74b);
    status_ok_fg => (0x147034, 0x32d74b);
    status_ok_bg => (0xe6f7ec, 0x122d1c);
    status_ok_bg_hover => (0xd3f0dd, 0x183d26);
    status_warn_fg => (0x9e4b00, 0xff9f0a);
    status_warn_bg => (0xfff4e5, 0x33230b);
    status_warn_bg_hover => (0xffe8c8, 0x443010);
    status_err_fg => (0xb81424, 0xff6961);
    status_err_bg => (0xfdecef, 0x38151a);
    status_err_bg_hover => (0xfad7dd, 0x4d1d24);
    danger_button_bg => (0xd70015, 0xd70015);
    danger_button_hover => (0xb80012, 0xb80012);
    danger_button_active => (0x99000f, 0x99000f);
    timing_dns => (0x0071e3, 0x5ac8fa);
    timing_connect => (0xd97706, 0xff9f0a);
    timing_tls => (0x8944ab, 0xda8fff);
    timing_ttfb => (0x248a3d, 0x32d74b);
    timing_transfer => (0x0058b8, 0x64b5ff);
    json_string_fg => (0x147034, 0x32d74b);
    json_number_fg => (0x0058b8, 0x64b5ff);
    json_literal_fg => (0x6e27b8, 0xda8fff);
    switch_track_off => (0xc7c7cc, 0x3a3a3c);
    switch_thumb => (0xffffff, 0xffffff);
    qr_surface => (0xffffff, 0xffffff);
    bg_popover_solid => (0xffffff, 0x222226);
    bg_modal_solid => (0xffffff, 0x1e1e21);
    border_high_contrast => (0xb8b8c0, 0x48484f);
}

pub fn backdrop_scrim() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x00000038), rgba(0x00000078))
}

pub fn bg_material_popover() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xFFFFFFEC), rgba(0x222226EE))
}

pub fn bg_material_modal() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xFFFFFFF2), rgba(0x1E1E21F4))
}

pub fn bg_material_sticky() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xFFFFFFE6), rgba(0x1E1E21E8))
}

pub fn bg_canvas_fade_clear() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xF5F5F700), rgba(0x14141600))
}

pub fn border_material() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x00000018), rgba(0xFFFFFF1F))
}

fn method_palette(method: &str) -> (AdaptiveColor, AdaptiveColor) {
    let (fl, fd, bl, bd) = match method {
        "GET" => (0x005ea8, 0x5ac8fa, 0xe5f4fd, 0x112b3e),
        "POST" => (0x147034, 0x32d74b, 0xe6f7ec, 0x122d1c),
        "PUT" | "PATCH" => (0x9e4b00, 0xff9f0a, 0xfff4e5, 0x33230b),
        "DELETE" => (0xb81424, 0xff6961, 0xfdecef, 0x38151a),
        "CONNECT" => (0x6e27b8, 0xda8fff, 0xf3eafc, 0x26183a),
        "TCP" => (0x0e6b6b, 0x40c8e0, 0xe3f6f6, 0x102c30),
        "TLS" => (0x3d37b5, 0xa29eff, 0xecebfe, 0x1d1e42),
        _ => return (fg_secondary(), bg_control()),
    };
    (AdaptiveColor::rgb(fl, fd), AdaptiveColor::rgb(bl, bd))
}

pub fn method_fg(method: &str) -> AdaptiveColor {
    method_palette(method).0
}

pub fn method_bg(method: &str) -> AdaptiveColor {
    method_palette(method).1
}

fn status_palette(status: Option<u16>, failed: bool) -> (AdaptiveColor, AdaptiveColor) {
    match status {
        _ if failed => (status_err_fg(), status_err_bg()),
        Some(code) if code >= 400 => (status_err_fg(), status_err_bg()),
        Some(code) if (300..400).contains(&code) => (status_warn_fg(), status_warn_bg()),
        Some(code) if (200..300).contains(&code) => (status_ok_fg(), status_ok_bg()),
        _ => (fg_muted(), bg_control()),
    }
}

pub fn http_status_fg(status: Option<u16>, failed: bool) -> AdaptiveColor {
    status_palette(status, failed).0
}

pub fn http_status_bg(status: Option<u16>, failed: bool) -> AdaptiveColor {
    status_palette(status, failed).1
}

/// Pill palette `(fg, bg)` used for compact HTTP status badges (distinguishing 5xx errors,
/// 4xx warnings, 2xx/3xx ok, and tunnel passthrough).
pub fn http_status_pill_palette(
    status: Option<u16>,
    has_error: bool,
    is_tunnel: bool,
) -> (AdaptiveColor, AdaptiveColor) {
    if has_error && !is_tunnel {
        return (status_err_fg(), status_err_bg());
    }
    match status {
        Some(s) if s >= 500 => (status_err_fg(), status_err_bg()),
        Some(s) if s >= 400 => (status_warn_fg(), status_warn_bg()),
        Some(s) if (200..400).contains(&s) => (status_ok_fg(), status_ok_bg()),
        _ => (fg_secondary(), bg_control()),
    }
}

/// Palette `(fg, bg)` for gRPC status badges (`0` = OK green, `1..=16` = warning/error).
pub fn grpc_status_palette(code: i32) -> (AdaptiveColor, AdaptiveColor) {
    match code {
        0 => (status_ok_fg(), status_ok_bg()),
        // Client-cancelled / deadline / transient / permission-ish warnings vs server/internal errors.
        1 | 4 | 5 | 6 | 8 | 9 | 10 | 11 | 14 => (status_warn_fg(), status_warn_bg()),
        _ => (status_err_fg(), status_err_bg()),
    }
}

pub fn grpc_status_fg(code: i32) -> AdaptiveColor {
    grpc_status_palette(code).0
}

pub fn grpc_status_bg(code: i32) -> AdaptiveColor {
    grpc_status_palette(code).1
}

/// Builds an `nsh_base::Theme` synchronized with zniff's semantic tokens and optional font overrides.
pub fn build_nsh_theme_with_fonts(
    ui_family: Option<&str>,
    mono_family: Option<&str>,
) -> nsh_base::Theme {
    type ColorEntry = (&'static str, fn() -> AdaptiveColor);
    const TOKEN_COLORS: [ColorEntry; 26] = [
        ("background", bg_canvas),
        ("foreground", fg_primary),
        ("card", bg_card),
        ("card-foreground", fg_primary),
        ("popover", bg_card),
        ("popover-foreground", fg_primary),
        ("primary", accent_blue),
        ("primary-foreground", fg_on_accent),
        ("secondary", bg_control),
        ("secondary-foreground", fg_primary),
        ("muted", bg_control),
        ("muted-foreground", fg_muted),
        ("accent", bg_control_hover),
        ("accent-foreground", fg_primary),
        ("destructive", danger_button_bg),
        ("border", border_strong),
        ("input", border_control),
        ("ring", focus_ring),
        ("sidebar", bg_sidebar),
        ("sidebar-foreground", fg_primary),
        ("sidebar-primary", accent_blue),
        ("sidebar-primary-foreground", fg_on_accent),
        ("sidebar-accent", bg_control_hover),
        ("sidebar-accent-foreground", fg_primary),
        ("sidebar-border", border_strong),
        ("sidebar-ring", focus_ring),
    ];
    let mut theme = nsh_base::Theme::default();
    for (name, color_fn) in TOKEN_COLORS {
        theme.set_color(name, color_fn());
    }
    theme.set_number("radius", RADIUS_MD);
    if let Some(family) = ui_family {
        theme.set_font(nsh_core::element::FONT_SANS, family);
    }
    if let Some(family) = mono_family {
        theme.set_font(nsh_core::element::FONT_MONO, family);
    }
    theme
}

/// Builds an `nsh_base::Theme` synchronized with zniff's semantic tokens and radius scale.
#[allow(dead_code)]
pub fn build_nsh_theme(mono_family: Option<&str>) -> nsh_base::Theme {
    build_nsh_theme_with_fonts(None, mono_family)
}

/// Flow highlight color swatch / indicator dot (adaptive light/dark contrast).
pub fn flow_color_dot(color: zniff_core::session::FlowColor) -> AdaptiveColor {
    use zniff_core::session::FlowColor;
    match color {
        FlowColor::Red => AdaptiveColor::rgb(0xd70015, 0xff453a),
        FlowColor::Orange => AdaptiveColor::rgb(0xc95200, 0xff9f0a),
        FlowColor::Yellow => AdaptiveColor::rgb(0xc28a00, 0xffd60a),
        FlowColor::Green => AdaptiveColor::rgb(0x147034, 0x30d158),
        FlowColor::Blue => AdaptiveColor::rgb(0x0066cc, 0x409cff),
        FlowColor::Purple => AdaptiveColor::rgb(0x7d33b8, 0xbf5af2),
    }
}

/// Flow highlight accessible row background tint (preserves WCAG AA text/status contrast).
pub fn flow_color_row_bg(color: zniff_core::session::FlowColor) -> AdaptiveColor {
    use zniff_core::session::FlowColor;
    match color {
        FlowColor::Red => AdaptiveColor::rgb(0xfdf1f2, 0x2c1618),
        FlowColor::Orange => AdaptiveColor::rgb(0xfef5ed, 0x2b1e12),
        FlowColor::Yellow => AdaptiveColor::rgb(0xfefae8, 0x292411),
        FlowColor::Green => AdaptiveColor::rgb(0xeff9f2, 0x14291b),
        FlowColor::Blue => AdaptiveColor::rgb(0xf0f6ff, 0x152336),
        FlowColor::Purple => AdaptiveColor::rgb(0xf7f1fc, 0x23182e),
    }
}

/// Flow DataTable Tailwind utility classes aligned with the semantic surface/border/accent tokens.
pub fn flow_table_theme_classes() -> DataTableClasses {
    let mut classes = DataTableClasses::default();
    classes.root = Some("bg-white dark:bg-[#141416]".into());
    classes.header = Some(
        "bg-[#f5f5f7] dark:bg-[#1c1c1e] border-b border-b-[#dddde2] dark:border-b-[#2e2e32]".into(),
    );
    classes.header_cell = Some(
        "bg-[#f5f5f7] dark:bg-[#1c1c1e] hover:bg-[#e5e5ea] dark:hover:bg-[#323236] transition-colors cursor-grab active:cursor-grabbing"
            .into(),
    );
    classes.header_cell_dragging = Some("opacity-60 bg-[#e5e5ea] dark:bg-[#2e2e32]".into());
    classes.move_indicator = Some("bg-[#0071e3] dark:bg-[#409cff]".into());
    classes.row = Some(
        "bg-white dark:bg-[#141416] border-b border-b-[#ececf0] dark:border-b-[#242428]".into(),
    );
    classes.row_odd = Some("bg-[#fafafa] dark:bg-[#171719]".into());
    classes.row_hover = Some("bg-[#f2f2f7] dark:bg-[#222226]".into());
    classes.row_selected = Some("bg-[#e8f2ff] dark:bg-[#142a47]".into());
    // The table draws a 1px rule after the pinned columns. Painting it made
    // a line only beside the first scrolling column. The drag target stays
    // and shows a thicker 3px bar across the full 5px hit band on hover/drag.
    classes.resize_handle = Some(
        "w-[3px] bg-transparent hover:bg-[#0071e3] group-hover:bg-[#0071e3] group-active:bg-[#0071e3] dark:hover:bg-[#409cff] dark:group-hover:bg-[#409cff] dark:group-active:bg-[#409cff]"
            .into(),
    );
    classes
}
