//! Reusable styled UI component kit layered on top of `nsh_base` and `theme`.

mod button;
mod controls;
mod material;
mod modal;
mod popup;
mod segmented;
mod surface;
mod tokens;

#[allow(unused_imports)]
pub(crate) use self::button::*;
#[allow(unused_imports)]
pub(crate) use self::controls::*;
#[allow(unused_imports)]
pub(crate) use self::material::*;
#[allow(unused_imports)]
pub(crate) use self::modal::*;
#[allow(unused_imports)]
pub(crate) use self::popup::*;
#[allow(unused_imports)]
pub(crate) use self::segmented::*;
#[allow(unused_imports)]
pub(crate) use self::surface::*;
#[allow(unused_imports)]
pub(crate) use self::tokens::*;

#[cfg(test)]
mod tests;
