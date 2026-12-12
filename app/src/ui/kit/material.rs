//! Layered material hierarchy, macOS `NSVisualEffectView` window chrome,
//! anti-stacking modal surface guards, and scroll-edge fade overlays.

#[allow(unused_imports)]
use super::super::*;

use nsh_core::element::StyleRefinement;

/// Elevation & blur tier for floating UI surfaces (`apple-design §12`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MaterialTier {
    Tooltip,
    Popover,
    Sheet,
    Modal,
    StickyBar,
}

impl MaterialTier {
    pub(crate) const fn blur_radius(self) -> f32 {
        match self {
            Self::Tooltip => 14.0,
            Self::Popover => 22.0,
            Self::Sheet => 26.0,
            Self::Modal => 28.0,
            Self::StickyBar => 20.0,
        }
    }

    pub(crate) const fn saturate(self) -> f32 {
        match self {
            Self::Tooltip => 1.6,
            Self::Popover | Self::StickyBar => 1.8,
            Self::Sheet => 1.7,
            Self::Modal => 1.6,
        }
    }

    pub(crate) fn translucent_bg(self) -> AdaptiveColor {
        match self {
            Self::Tooltip | Self::Popover | Self::Sheet => bg_material_popover(),
            Self::Modal => bg_material_modal(),
            Self::StickyBar => bg_material_sticky(),
        }
    }

    pub(crate) fn solid_bg(self) -> AdaptiveColor {
        match self {
            Self::Tooltip | Self::Popover | Self::Sheet => bg_popover_solid(),
            Self::Modal => bg_modal_solid(),
            Self::StickyBar => bg_chrome(),
        }
    }
}

/// Context marker provided inside `ui_modal_shell` so secondary popovers/menus
/// opened inside a translucent modal downgrade to high-contrast solid surfaces
/// rather than stacking blur over blur (`apple-design §12`).
#[derive(Clone, Copy)]
pub(crate) struct InsideModalSurface;

/// Returns whether a floating surface should use high-contrast opaque fills
/// (either user `reduce_transparency` is active or it is nested inside a modal).
pub(crate) fn use_solid_surface(nested_in_modal: bool) -> bool {
    nested_in_modal || reduce_transparency()
}

/// Styles a floating overlay surface by [`MaterialTier`], respecting `reduce_transparency`
/// and preventing translucent-on-translucent stacking inside modals.
pub(crate) fn style_floating_material(
    s: StyleRefinement,
    tier: MaterialTier,
    nested_in_modal: bool,
) -> StyleRefinement {
    let solid = use_solid_surface(nested_in_modal);
    let bg = if solid {
        tier.solid_bg()
    } else {
        tier.translucent_bg()
    };
    let border = if reduce_transparency() {
        border_high_contrast()
    } else if nested_in_modal {
        border_control()
    } else {
        border_material()
    };
    let s = s.bg(bg).border_color(border);
    if solid {
        s
    } else {
        s.backdrop_blur(px(tier.blur_radius()))
            .backdrop_saturate(tier.saturate())
    }
}

/// Applies reactive floating surface styling (`move ||`) for `View` containers such as tooltips or sticky bars.
pub(crate) fn apply_floating_surface(v: View, tier: MaterialTier, nested_in_modal: bool) -> View {
    v.bg(move || {
        if use_solid_surface(nested_in_modal) {
            tier.solid_bg()
        } else {
            tier.translucent_bg()
        }
    })
    .border_color(move || {
        if reduce_transparency() {
            border_high_contrast()
        } else if nested_in_modal {
            border_control()
        } else {
            border_material()
        }
    })
    .style_with(move |s| {
        if use_solid_surface(nested_in_modal) {
            s
        } else {
            s.backdrop_blur(px(tier.blur_radius()))
                .backdrop_saturate(tier.saturate())
        }
    })
}

/// Applies native macOS `BehindWindow` `NSVisualEffectView` material when running on macOS
/// with transparency enabled, falling back cleanly to solid `fallback_bg` on Linux/Windows/Web
/// or when `reduce_transparency()` is active.
pub(crate) fn apply_macos_window_material(
    v: View,
    material: nsh_core::MacOsBackdropMaterial,
    fallback_bg: AdaptiveColor,
) -> View {
    v.macos_backdrop(move || {
        (cfg!(target_os = "macos") && !reduce_transparency()).then(|| {
            let mut backdrop = nsh_core::MacOsBackdrop::default();
            backdrop.material = material;
            backdrop.blending = nsh_core::MacOsBackdropBlending::BehindWindow;
            backdrop.state = nsh_core::MacOsBackdropState::FollowsWindowActiveState;
            backdrop
        })
    })
    .bg(move || {
        if cfg!(target_os = "macos") && !reduce_transparency() {
            AdaptiveColor::TRANSPARENT
        } else {
            fallback_bg
        }
    })
}

/// Context marker provided by desktop child windows (`settings`, `scripts`) when mounted natively.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Clone, Copy)]
pub(crate) struct DesktopChildChrome;

/// Native child window attributes (`TitleBarStyle::Hidden` + macOS window transparency when enabled).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn macos_child_window_attrs(titlebar_h: f32) -> nsh_core::desktop::WindowAttributes {
    let mut attrs = nsh_core::desktop::WindowAttributes::default();
    if cfg!(target_os = "macos") {
        let mut title_bar = nsh_core::desktop::TitleBarOptions::default();
        title_bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
        title_bar.height = Some(px(titlebar_h));
        attrs.title_bar = Some(title_bar);
        attrs.transparent = Some(!reduce_transparency());
    }
    attrs
}

/// Soft gradient fade anchored to the top or bottom edge of a scroll viewport,
/// easing scrolling content underneath chrome without a hard 1px divider (`apple-design §12`).
pub(crate) fn ui_scroll_edge_fade(
    top: bool,
    from_color: AdaptiveColor,
    clear_color: AdaptiveColor,
    height_px: f32,
) -> View {
    let base = view()
        .absolute()
        .left_0()
        .right_0()
        .h(px(height_px))
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .gradient_from(from_color)
        .gradient_to(clear_color);
    if top {
        base.top_0().bg_linear_to_b()
    } else {
        base.bottom_0().bg_linear_to_t()
    }
}
