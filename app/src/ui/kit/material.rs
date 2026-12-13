#[allow(unused_imports)]
use super::super::*;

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
