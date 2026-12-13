//! Shared numeric scales and semantic control variants for the zniff UI layer.

use std::cell::Cell;

use nsh_core::element::{StyleRefinement, Styled};
use nsh_core::prelude::{Points, px};

pub(crate) const TEXT_XS: f32 = 11.0;
pub(crate) const TEXT_SM: f32 = 12.0;
pub(crate) const TEXT_MD: f32 = 13.0;
pub(crate) const TEXT_LG: f32 = 15.0;

pub(crate) const RADIUS_SM: f32 = 5.0;
pub(crate) const RADIUS_MD: f32 = 8.0;
pub(crate) const RADIUS_LG: f32 = 12.0;
pub(crate) const RADIUS_XL: f32 = 14.0;

/// Optical typography weight for medium UI labels (`Label` / `Caption` / controls).
///
/// On macOS, `.SFNS-Medium`'s native OpenType `wght` coordinate is `510`, while
/// `FontWeight::MEDIUM` (`500`) triggers CoreText CJK fallback `.PingFangUITextSC-Medium`
/// vertical metric collapse (`boxH` shrinks, shifting pure CJK text up by ~1px).
#[cfg(target_os = "macos")]
pub(crate) const UI_WEIGHT_MEDIUM: nsh_core::prelude::FontWeight =
    nsh_core::prelude::FontWeight(510);
#[cfg(not(target_os = "macos"))]
pub(crate) const UI_WEIGHT_MEDIUM: nsh_core::prelude::FontWeight =
    nsh_core::prelude::FontWeight::MEDIUM;

/// Optical typography letter-spacing tokens (`apple-design`: tighten titles, open small captions).
pub(crate) const TRACKING_TITLE: f32 = -0.35;
pub(crate) const TRACKING_HEADING: f32 = -0.15;
pub(crate) const TRACKING_CAPTION: f32 = 0.25;

/// Semantic optical typography roles bundling size, inverse leading, tracking, and weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypeRole {
    Title,
    Heading,
    Body,
    Label,
    Caption,
    Mono,
}

impl TypeRole {
    pub(crate) const fn font_size_pt(self) -> f32 {
        match self {
            Self::Title => TEXT_LG,
            Self::Heading => TEXT_MD,
            Self::Body | Self::Label | Self::Mono => TEXT_SM,
            Self::Caption => TEXT_XS,
        }
    }

    pub(crate) const fn line_height_pt(self) -> f32 {
        match self {
            Self::Title => 19.0,
            Self::Heading | Self::Mono => 18.0,
            Self::Body => 17.5,
            Self::Label | Self::Caption => 16.0,
        }
    }

    pub(crate) const fn tracking_pt(self) -> f32 {
        match self {
            Self::Title => TRACKING_TITLE,
            Self::Heading => TRACKING_HEADING,
            Self::Body | Self::Label | Self::Mono => 0.0,
            Self::Caption => TRACKING_CAPTION,
        }
    }

    pub(crate) const fn weight(self) -> nsh_core::prelude::FontWeight {
        match self {
            Self::Title | Self::Heading => nsh_core::prelude::FontWeight::SEMIBOLD,
            Self::Body | Self::Mono => nsh_core::prelude::FontWeight::NORMAL,
            Self::Label | Self::Caption => UI_WEIGHT_MEDIUM,
        }
    }
}

/// Applies reactive optical size, leading, tracking, and weight for a [`TypeRole`].
pub(crate) fn apply_type_role(
    t: nsh_core::prelude::Text,
    role: TypeRole,
) -> nsh_core::prelude::Text {
    let t = t
        .text_size(move || crate::ui::scaled_px(role.font_size_pt()))
        .line_height(move || crate::ui::scaled_px(role.line_height_pt()))
        .font_weight(role.weight());
    let tracking = role.tracking_pt();
    if tracking != 0.0 {
        t.letter_spacing(nsh_core::prelude::px(tracking))
    } else {
        t
    }
}

pub(crate) const MOTION_PRESS_MS: f32 = 90.0;
pub(crate) const MOTION_EXIT_MS: f32 = 110.0;
pub(crate) const MOTION_INSTANT_MS: f32 = 120.0;
pub(crate) const MOTION_FAST_MS: f32 = 160.0;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const MOTION_BASE_MS: f32 = 220.0;
pub(crate) const MOTION_PULSE_MS: f32 = 1400.0;
pub(crate) const PRESS_SCALE: f32 = 0.97;
pub(crate) const PRESS_SCALE_ICON: f32 = 0.94;

/// Critically damped (no overshoot) Apple spring for crisp UI controls, popovers, and disclosures.
pub(crate) fn apple_spring_snappy() -> nsh_core::prelude::Spring {
    nsh_core::prelude::Spring::new(260.0)
}

/// Critically damped Apple spring for modal sheet / card materialization.
pub(crate) fn apple_spring_smooth() -> nsh_core::prelude::Spring {
    nsh_core::prelude::Spring::new(340.0)
}

/// Critically damped Apple spring for structural workspace layout transitions.
pub(crate) fn apple_spring_layout() -> nsh_core::prelude::Spring {
    nsh_core::prelude::Spring::new(320.0)
}

/// Slightly under-damped Apple spring reserved exclusively for gesture-momentum interactions.
pub(crate) fn apple_spring_momentum() -> nsh_core::prelude::Spring {
    nsh_core::prelude::Spring::new(300.0).damping_ratio(0.82)
}

/// Returns `0.0` when the system "Reduce motion" accessibility setting is enabled.
pub(crate) fn motion_ms(ms: f32) -> f32 {
    if nsh_core::prelude::reduce_motion() {
        0.0
    } else {
        ms
    }
}

/// Minimum interactive hit target dimension in points for touch interfaces (Apple HIG 44pt floor).
pub(crate) const TOUCH_TARGET_MIN_PT: f32 = 44.0;

/// Cross-platform UI interaction density tier adapting hit targets, spacing, and typography.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Density {
    /// Dense desktop/web pointer UI preserving compact control dimensions (`22 / 28 / 32 pt`).
    #[default]
    Compact,
    /// Touch-friendly mobile/tablet UI enforcing `>= 44.0 pt` minimum interactive targets.
    Touch,
}

impl Density {
    /// Returns `true` when operating in touch target density.
    pub(crate) const fn is_touch(self) -> bool {
        matches!(self, Self::Touch)
    }

    /// Returns `true` when operating in compact desktop density.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn is_compact(self) -> bool {
        matches!(self, Self::Compact)
    }

    /// Minimum interactive hit target dimension in points (`0.0` for `Compact`, `44.0` for `Touch`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn min_target_pt(self) -> f32 {
        match self {
            Self::Compact => 0.0,
            Self::Touch => TOUCH_TARGET_MIN_PT,
        }
    }
}

/// Context-scoped reactive [`Density`] override signal for subtrees and headless tests.
#[derive(Clone, Copy)]
pub(crate) struct DensityContext(pub(crate) nsh_core::prelude::Signal<Option<Density>>);

/// Provides a reactive [`Density`] override signal to descendant UI components.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn provide_density(
    initial: Option<Density>,
) -> nsh_core::prelude::Signal<Option<Density>> {
    let sig = nsh_core::prelude::signal(initial);
    nsh_core::prelude::provide_context(DensityContext(sig));
    sig
}

thread_local! {
    static DENSITY_OVERRIDE: Cell<Option<Density>> = const { Cell::new(None) };
}

/// Sets or clears the thread-local [`Density`] override (deterministic test hook).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn set_density_override(density: Option<Density>) {
    DENSITY_OVERRIDE.with(|cell| cell.set(density));
}

/// Returns the active thread-local [`Density`] override, if any.
pub(crate) fn density_override() -> Option<Density> {
    DENSITY_OVERRIDE.with(Cell::get)
}

/// Runs `f` with a scoped thread-local [`Density`] override, restoring the prior value on exit.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn with_density<R>(density: Density, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Density>);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_density_override(self.0);
        }
    }
    let prev = DENSITY_OVERRIDE.with(|cell| cell.replace(Some(density)));
    let _guard = Restore(prev);
    f()
}

/// Returns the platform default [`Density`] derived from NSH's environment (`is_desktop()`).
///
/// Inside an active NSH runtime, subscribes to `idiom()` and evaluates `is_desktop()` so
/// desktop/web-desktop resolve to [`Density::Compact`] and mobile/touch resolve to
/// [`Density::Touch`]. Outside an NSH runtime, falls back cleanly by compile-time target OS.
pub(crate) fn platform_density() -> Density {
    if nsh_core::prelude::try_os().is_some() {
        let _ = nsh_core::prelude::idiom();
        if nsh_core::prelude::is_desktop() {
            Density::Compact
        } else {
            Density::Touch
        }
    } else {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            Density::Touch
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            Density::Compact
        }
    }
}

/// Returns the effective [`Density`] for the current context, override scope, or platform.
pub(crate) fn current_density() -> Density {
    if nsh_core::prelude::try_os().is_some()
        && let Some(DensityContext(sig)) = nsh_core::prelude::use_context::<DensityContext>()
        && let Some(override_density) = sig.get()
    {
        return override_density;
    }
    density_override().unwrap_or_else(platform_density)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlSize {
    Xs,
    Sm,
    Md,
}

impl ControlSize {
    pub(crate) const fn height_for(self, density: Density) -> f32 {
        match (density, self) {
            (Density::Compact, Self::Xs) => 22.0,
            (Density::Compact, Self::Sm) => 28.0,
            (Density::Compact, Self::Md) => 32.0,
            (Density::Touch, Self::Xs) => TOUCH_TARGET_MIN_PT,
            (Density::Touch, Self::Sm) => 48.0,
            (Density::Touch, Self::Md) => 52.0,
        }
    }

    pub(crate) const fn padding_x_for(self, density: Density) -> f32 {
        match (density, self) {
            (Density::Compact, Self::Xs) => 8.0,
            (Density::Compact, Self::Sm) => 10.0,
            (Density::Compact, Self::Md) => 12.0,
            (Density::Touch, Self::Xs) => 12.0,
            (Density::Touch, Self::Sm) => 16.0,
            (Density::Touch, Self::Md) => 20.0,
        }
    }

    pub(crate) const fn text_size_for(self, density: Density) -> f32 {
        match (density, self) {
            (Density::Compact, Self::Xs) => TEXT_XS,
            (Density::Compact, Self::Sm | Self::Md) => TEXT_SM,
            (Density::Touch, Self::Xs) => TEXT_MD,
            (Density::Touch, Self::Sm) => 14.0,
            (Density::Touch, Self::Md) => TEXT_LG,
        }
    }

    pub(crate) const fn icon_size_for(self, density: Density) -> f32 {
        match (density, self) {
            (Density::Compact, Self::Xs) => 12.0,
            (Density::Compact, Self::Sm) => 14.0,
            (Density::Compact, Self::Md) => 16.0,
            (Density::Touch, Self::Xs) => 16.0,
            (Density::Touch, Self::Sm) => 18.0,
            (Density::Touch, Self::Md) => 20.0,
        }
    }

    pub(crate) const fn radius_for(self, density: Density) -> f32 {
        match (density, self) {
            (Density::Compact, Self::Xs) => RADIUS_SM,
            (Density::Compact, Self::Sm | Self::Md) => RADIUS_MD,
            (Density::Touch, Self::Xs) => RADIUS_MD,
            (Density::Touch, Self::Sm | Self::Md) => RADIUS_LG,
        }
    }

    pub(crate) const fn gap_for(self, density: Density) -> f32 {
        match (density, self) {
            (Density::Compact, Self::Xs | Self::Sm) => 4.0,
            (Density::Compact, Self::Md) => 6.0,
            (Density::Touch, Self::Xs) => 6.0,
            (Density::Touch, Self::Sm | Self::Md) => 8.0,
        }
    }

    pub(crate) const fn height(self) -> f32 {
        self.height_for(Density::Compact)
    }

    pub(crate) const fn padding_x(self) -> f32 {
        self.padding_x_for(Density::Compact)
    }

    pub(crate) const fn text_size(self) -> f32 {
        self.text_size_for(Density::Compact)
    }

    pub(crate) const fn icon_size(self) -> f32 {
        self.icon_size_for(Density::Compact)
    }

    pub(crate) const fn radius(self) -> f32 {
        self.radius_for(Density::Compact)
    }

    pub(crate) const fn gap(self) -> f32 {
        self.gap_for(Density::Compact)
    }
}

fn safe_scaled_px(base: f32) -> Points {
    if nsh_core::prelude::try_os().is_some() {
        crate::ui::scaled_px(base)
    } else {
        px(base)
    }
}

fn safe_scaled_chrome_px(base: f32) -> Points {
    if nsh_core::prelude::try_os().is_some() {
        crate::ui::scaled_chrome_px(base)
    } else {
        px(base)
    }
}

/// Computes scaled control height for `size` under `density`, enforcing `>= 44.0 pt` on touch.
pub(crate) fn control_height_for(size: ControlSize, density: Density) -> Points {
    let scaled = safe_scaled_px(size.height_for(density));
    if density.is_touch() {
        px(scaled.0.max(TOUCH_TARGET_MIN_PT))
    } else {
        scaled
    }
}

/// Reactive control height reading [`current_density()`] and `ui_zoom` / `font_scale()`.
pub(crate) fn control_height_px(size: ControlSize) -> Points {
    control_height_for(size, current_density())
}

/// Reactive chrome-capped control height on desktop, or touch-minimum height on touch platforms.
pub(crate) fn control_height_chrome_px(size: ControlSize) -> Points {
    let density = current_density();
    if density.is_touch() {
        control_height_for(size, density)
    } else {
        safe_scaled_chrome_px(size.height_for(Density::Compact))
    }
}

/// Reactive control label size reading [`current_density()`] and `ui_zoom` / `font_scale()`.
pub(crate) fn control_text_px(size: ControlSize) -> Points {
    safe_scaled_px(size.text_size_for(current_density()))
}

/// Applies `Touch` padding, gap, radius, and optional `>= 44pt` min width; leaves `Compact` untouched.
pub(crate) fn apply_touch_control_chrome(
    s: StyleRefinement,
    size: ControlSize,
    enforce_min_w: bool,
) -> StyleRefinement {
    let density = current_density();
    if !density.is_touch() {
        return s;
    }
    let s = s
        .px(px(size.padding_x_for(density)))
        .gap(px(size.gap_for(density)))
        .rounded(px(size.radius_for(density)));
    if enforce_min_w {
        s.min_w(px(TOUCH_TARGET_MIN_PT))
    } else {
        s
    }
}

/// Applies `Touch` corner radius for square icon buttons; leaves `Compact` untouched.
pub(crate) fn apply_touch_icon_chrome(s: StyleRefinement, size: ControlSize) -> StyleRefinement {
    let density = current_density();
    if !density.is_touch() {
        return s;
    }
    s.rounded(px(size.radius_for(density)))
}

/// Applies `Touch` minimum hit height and comfortable padding for rows/headers; leaves `Compact` untouched.
pub(crate) fn apply_touch_row_chrome(s: StyleRefinement) -> StyleRefinement {
    if !current_density().is_touch() {
        return s;
    }
    s.min_h(px(TOUCH_TARGET_MIN_PT)).px_3().py_2()
}

/// Applies `Touch` padding and corner radius for text inputs; leaves `Compact` untouched.
pub(crate) fn apply_touch_input_chrome(s: StyleRefinement, size: ControlSize) -> StyleRefinement {
    let density = current_density();
    if !density.is_touch() {
        return s;
    }
    s.px(px(size.padding_x_for(density)))
        .rounded(px(size.radius_for(density)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonVariant {
    Primary,
    Secondary,
    Outline,
    Ghost,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadgeTone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Err,
}
