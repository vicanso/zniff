//! Thin desktop/web facade re-exporting cross-platform `zniff_ui::kit` primitives
//! plus desktop-only window chrome and config persistence helpers.

mod material;
mod surface;

#[allow(unused_imports)]
pub(crate) use self::material::*;
#[allow(unused_imports)]
pub(crate) use self::surface::*;
#[allow(unused_imports)]
pub(crate) use zniff_ui::kit::*;
