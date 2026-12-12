//! Shared numeric scales and semantic control variants for the zniff UI layer.

use nsh_core::element::Styled;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlSize {
    Xs,
    Sm,
    Md,
}

impl ControlSize {
    pub(crate) const fn height(self) -> f32 {
        match self {
            Self::Xs => 22.0,
            Self::Sm => 28.0,
            Self::Md => 32.0,
        }
    }

    pub(crate) const fn padding_x(self) -> f32 {
        match self {
            Self::Xs => 8.0,
            Self::Sm => 10.0,
            Self::Md => 12.0,
        }
    }

    pub(crate) const fn text_size(self) -> f32 {
        match self {
            Self::Xs => TEXT_XS,
            Self::Sm | Self::Md => TEXT_SM,
        }
    }

    pub(crate) const fn icon_size(self) -> f32 {
        match self {
            Self::Xs => 12.0,
            Self::Sm => 14.0,
            Self::Md => 16.0,
        }
    }

    pub(crate) const fn radius(self) -> f32 {
        match self {
            Self::Xs => RADIUS_SM,
            Self::Sm | Self::Md => RADIUS_MD,
        }
    }

    pub(crate) const fn gap(self) -> f32 {
        match self {
            Self::Xs | Self::Sm => 4.0,
            Self::Md => 6.0,
        }
    }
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
