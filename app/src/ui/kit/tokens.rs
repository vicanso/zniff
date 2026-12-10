//! Shared numeric scales and semantic control variants for the zniff UI layer.

pub(crate) const TEXT_XS: f32 = 11.0;
pub(crate) const TEXT_SM: f32 = 12.0;
pub(crate) const TEXT_MD: f32 = 13.0;
pub(crate) const TEXT_LG: f32 = 15.0;

pub(crate) const RADIUS_SM: f32 = 5.0;
pub(crate) const RADIUS_MD: f32 = 8.0;
pub(crate) const RADIUS_LG: f32 = 12.0;
pub(crate) const RADIUS_XL: f32 = 14.0;

/// Optical typography letter-spacing tokens (`apple-design`: tighten titles, open small captions).
pub(crate) const TRACKING_TITLE: f32 = -0.35;
pub(crate) const TRACKING_HEADING: f32 = -0.15;
pub(crate) const TRACKING_CAPTION: f32 = 0.25;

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
