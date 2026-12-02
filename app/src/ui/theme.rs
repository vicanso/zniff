#[allow(unused_imports)]
use super::*;

macro_rules! rgb_tokens {
    ($($(#[$meta:meta])* $name:ident => ($light:expr, $dark:expr);)*) => {
        $(
            $(#[$meta])*
            pub(crate) fn $name() -> AdaptiveColor {
                AdaptiveColor::rgb($light, $dark)
            }
        )*
    };
}

rgb_tokens! {
    bg_canvas => (0xf8fafc, 0x0d1017);
    bg_chrome => (0xffffff, 0x131822);
    bg_list => (0xffffff, 0x10141d);
    bg_card => (0xffffff, 0x131822);
    bg_code => (0xf8fafc, 0x0f131b);
    bg_control => (0xf1f5f9, 0x1c2331);
    bg_control_hover => (0xe2e8f0, 0x252e40);
    bg_control_active => (0xcbd5e1, 0x2e3a4f);
    border_strong => (0xe2e8f0, 0x222938);
    border_subtle => (0xf1f5f9, 0x19202e);
    border_control => (0xcbd5e1, 0x2b3448);
    border_divider => (0x94a3b8, 0x475670);
    fg_primary => (0x0f172a, 0xf1f5f9);
    fg_secondary => (0x334155, 0xcbd5e1);
    fg_muted => (0x475569, 0x9aa6bd);
    fg_on_accent => (0xffffff, 0xffffff);
    accent_blue => (0x2563eb, 0x2563eb);
    accent_blue_hover => (0x1d4ed8, 0x1d4ed8);
    accent_blue_active => (0x1e40af, 0x1e40af);
    accent_blue_soft => (0xdbeafe, 0x172554);
    accent_blue_soft_hover => (0xbfdbfe, 0x1e3a8a);
    accent_blue_border => (0x93c5fd, 0x1e40af);
    accent_blue_text => (0x1d4ed8, 0x93c5fd);
    /// High-contrast keyboard focus ring color (`>= 3:1` WCAG 2.1 SC 1.4.11 on all surfaces).
    focus_ring => (0x2563eb, 0x60a5fa);
    /// The baseline row's leading bar. Same red as the diff view's old side.
    baseline_mark => (0xdc2626, 0xf87171);
    /// The current row in a diff. Same green as the diff view's new side.
    diff_current_mark => (0x16a34a, 0x4ade80);
    status_ok_fg => (0x047857, 0x34d399);
    status_ok_bg => (0xd1fae5, 0x0a2e26);
    status_ok_bg_hover => (0xc6f6e2, 0x0f3d33);
    status_warn_fg => (0xb45309, 0xfbbf24);
    status_warn_bg => (0xfef3c7, 0x33240b);
    status_warn_bg_hover => (0xfde68a, 0x45300f);
    status_err_fg => (0x9f1239, 0xfb7185);
    status_err_bg => (0xffe4e6, 0x361320);
    status_err_bg_hover => (0xfecdd3, 0x4c1d2e);
    danger_button_bg => (0xdc2626, 0xe11d48);
    danger_button_hover => (0xb91c1c, 0xbe123c);
    danger_button_active => (0x991b1b, 0x9f1239);
    timing_dns => (0x0284c7, 0x38bdf8);
    timing_connect => (0xd97706, 0xfbbf24);
    timing_tls => (0x7c3aed, 0xa78bfa);
    timing_ttfb => (0x059669, 0x34d399);
    timing_transfer => (0x2563eb, 0x60a5fa);
    json_string_fg => (0x047857, 0x4ade80);
    json_number_fg => (0x1d4ed8, 0x60a5fa);
    json_literal_fg => (0x6d28d9, 0xc084fc);
    switch_track_off => (0xcbd5e1, 0x334155);
    switch_thumb => (0xffffff, 0xf8fafc);
    qr_surface => (0xffffff, 0xffffff);
}

pub(crate) fn backdrop_scrim() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0F172A5C), rgba(0x0000008F))
}

fn method_palette(method: &str) -> (AdaptiveColor, AdaptiveColor) {
    let (fl, fd, bl, bd) = match method {
        "GET" => (0x0369a1, 0x38bdf8, 0xe0f2fe, 0x0c2a42),
        "POST" => (0x046c4e, 0x34d399, 0xd1fae5, 0x0a2e26),
        "PUT" | "PATCH" => (0x92400e, 0xfbbf24, 0xfef3c7, 0x33240b),
        "DELETE" => (0x9f1239, 0xfb7185, 0xffe4e6, 0x361320),
        "CONNECT" => (0x6d28d9, 0xa78bfa, 0xede9fe, 0x241842),
        "TCP" => (0x115e59, 0x2dd4bf, 0xccfbf1, 0x0b2c2a),
        "TLS" => (0x4338ca, 0xa5b4fc, 0xe0e7ff, 0x1b2144),
        _ => return (fg_secondary(), bg_control()),
    };
    (AdaptiveColor::rgb(fl, fd), AdaptiveColor::rgb(bl, bd))
}

pub(crate) fn method_fg(method: &str) -> AdaptiveColor {
    method_palette(method).0
}

pub(crate) fn method_bg(method: &str) -> AdaptiveColor {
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

pub(crate) fn http_status_fg(status: Option<u16>, failed: bool) -> AdaptiveColor {
    status_palette(status, failed).0
}

pub(crate) fn http_status_bg(status: Option<u16>, failed: bool) -> AdaptiveColor {
    status_palette(status, failed).1
}

/// Builds an `nsh_base::Theme` synchronized with zniff's semantic tokens and optional font overrides.
pub(crate) fn build_nsh_theme_with_fonts(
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
        ("sidebar", bg_chrome),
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
pub(crate) fn build_nsh_theme(mono_family: Option<&str>) -> nsh_base::Theme {
    build_nsh_theme_with_fonts(None, mono_family)
}

/// Flow DataTable Tailwind utility classes aligned with the semantic surface/border/accent tokens.
pub(crate) fn flow_table_theme_classes() -> DataTableClasses {
    let mut classes = DataTableClasses::default();
    classes.root = Some("bg-white dark:bg-[#10141d]".into());
    classes.header = Some(
        "bg-[#f1f5f9] dark:bg-[#151b26] border-b border-b-[#e2e8f0] dark:border-b-[#222938]".into(),
    );
    classes.header_cell = Some(
        "bg-[#f1f5f9] dark:bg-[#151b26] hover:bg-[#e2e8f0] dark:hover:bg-[#252e40] transition-colors cursor-grab active:cursor-grabbing"
            .into(),
    );
    classes.header_cell_dragging = Some("opacity-60 bg-[#e2e8f0] dark:bg-[#222938]".into());
    classes.move_indicator = Some("bg-[#2563eb] dark:bg-[#3b82f6]".into());
    classes.row = Some(
        "bg-white dark:bg-[#10141d] border-b border-b-[#f1f5f9] dark:border-b-[#19202e]".into(),
    );
    classes.row_odd = Some("bg-[#fafbfd] dark:bg-[#121722]".into());
    classes.row_hover = Some("bg-[#f1f5f9] dark:bg-[#1a2232]".into());
    classes.row_selected = Some("bg-[#eff6ff] dark:bg-[#172542]".into());
    // The table draws a 1px rule after the pinned columns. Painting it made
    // a line only beside the first scrolling column. The drag target stays
    // and shows a thicker 3px bar across the full 5px hit band on hover/drag.
    classes.resize_handle = Some(
        "w-[3px] bg-transparent hover:bg-[#2563eb] group-hover:bg-[#2563eb] group-active:bg-[#2563eb] dark:hover:bg-[#3b82f6] dark:group-hover:bg-[#3b82f6] dark:group-active:bg-[#3b82f6]"
            .into(),
    );
    classes
}
