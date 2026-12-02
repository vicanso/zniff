//! System tray / menu bar icon and opt-in minimize-to-tray lifecycle (ADR-23).
//!
//! Uses `nsh_core::element::desktop::tray()`, `set_tray()`, and `WindowRef`
//! / `desktop::window()` close hooks on desktop targets; compiles cleanly as a no-op on wasm32.

#[allow(unused_imports)]
use super::*;

const TRAY_ICON_PNG: &[u8] = include_bytes!("../../assets/tray-icon.png");

/// Localized labels for the lightweight system tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrayMenuLabels {
    pub(crate) tooltip: String,
    pub(crate) show_window: &'static str,
    pub(crate) toggle_capture: &'static str,
    pub(crate) system_proxy: &'static str,
    pub(crate) clear_traffic: &'static str,
    pub(crate) quit: &'static str,
}

/// Computes localized tray tooltip and menu labels from live capture state.
pub(crate) fn tray_menu_labels(lang: Lang, running: bool, listen_addr: &str) -> TrayMenuLabels {
    let tooltip = if running {
        let addr = listen_addr.trim();
        if addr.is_empty() {
            t(lang, "zniff · 抓包中", "zniff · Capturing").to_string()
        } else {
            match lang {
                Lang::Zh => format!("zniff · 抓包中（{addr}）"),
                Lang::En => format!("zniff · Capturing ({addr})"),
            }
        }
    } else {
        t(lang, "zniff · 已停止", "zniff · Stopped").to_string()
    };
    TrayMenuLabels {
        tooltip,
        show_window: t(lang, "显示窗口", "Show Window"),
        toggle_capture: if running {
            t(lang, "停止抓包", "Stop Capture")
        } else {
            t(lang, "开始抓包", "Start Capture")
        },
        system_proxy: t(lang, "系统代理", "System Proxy"),
        clear_traffic: t(lang, "清除抓包记录", "Clear Traffic"),
        quit: t(lang, "退出 zniff", "Quit zniff"),
    }
}

/// Returns the tightly cropped 64×64 zniff app icon data URI for the system tray across all platforms.
pub(crate) fn tray_icon_uri() -> String {
    static TRAY_ICON_URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TRAY_ICON_URI
        .get_or_init(|| format!("data:image/png;base64,{}", encode_base64(TRAY_ICON_PNG)))
        .clone()
}

/// Visual ink tone for raster tray menu icons.
///
/// `nsh` only treats SVG menu icons as platform template images (`Natural::Vector`), while zniff
/// builds `nsh-platform-*` without the `svg`/`resvg` feature to keep binaries lean. Raster PNG
/// icons keep their own RGB pixels, so we select light/dark monochrome assets reactively from
/// `dark()` and fall back to balanced neutral ink on macOS when the app theme overrides system
/// appearance (because `NSStatusItem` menus still follow macOS's system appearance).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayIconTone {
    LightMenu,
    DarkMenu,
    Neutral,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum TrayMenuIconKind {
    Show = 0,
    Start = 1,
    Stop = 2,
    Proxy = 3,
    Clear = 4,
    Quit = 5,
}

#[cfg(not(target_arch = "wasm32"))]
macro_rules! tray_icon_set {
    ($dir:literal) => {
        [
            include_bytes!(concat!("../../assets/tray/", $dir, "/show.png")),
            include_bytes!(concat!("../../assets/tray/", $dir, "/start.png")),
            include_bytes!(concat!("../../assets/tray/", $dir, "/stop.png")),
            include_bytes!(concat!("../../assets/tray/", $dir, "/proxy.png")),
            include_bytes!(concat!("../../assets/tray/", $dir, "/clear.png")),
            include_bytes!(concat!("../../assets/tray/", $dir, "/quit.png")),
        ]
    };
}

#[cfg(not(target_arch = "wasm32"))]
const TRAY_ICONS: [[&[u8]; 6]; 3] = [
    tray_icon_set!("light"),
    tray_icon_set!("dark"),
    tray_icon_set!("neutral"),
];

#[cfg(not(target_arch = "wasm32"))]
fn tray_menu_png_uri(tone: TrayIconTone, kind: TrayMenuIconKind) -> String {
    static CACHE: [std::sync::OnceLock<String>; 18] = [const { std::sync::OnceLock::new() }; 18];
    let tone_idx = tone as usize;
    let kind_idx = kind as usize;
    CACHE[tone_idx * 6 + kind_idx]
        .get_or_init(|| {
            format!(
                "data:image/png;base64,{}",
                encode_base64(TRAY_ICONS[tone_idx][kind_idx])
            )
        })
        .clone()
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_tray_icon_tone(
    is_macos: bool,
    theme_mode: config::ThemeMode,
    is_dark: bool,
) -> TrayIconTone {
    if is_macos && theme_mode != config::ThemeMode::System {
        TrayIconTone::Neutral
    } else if is_dark {
        TrayIconTone::DarkMenu
    } else {
        TrayIconTone::LightMenu
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn active_tray_icon_tone() -> TrayIconTone {
    let theme_mode = appearance_prefs()
        .map(|prefs| prefs.theme_mode.get())
        .unwrap_or(config::ThemeMode::System);
    resolve_tray_icon_tone(cfg!(target_os = "macos"), theme_mode, dark())
}

/// Returns crisp 32×32 (16pt @2x) embedded PNG data URIs for the 5 tray menu items:
/// `[show, start/stop, proxy, clear, quit]`.
#[cfg(not(target_arch = "wasm32"))]
fn tray_menu_icons(running: bool, tone: TrayIconTone) -> [String; 5] {
    let cap = if running {
        TrayMenuIconKind::Stop
    } else {
        TrayMenuIconKind::Start
    };
    [
        TrayMenuIconKind::Show,
        cap,
        TrayMenuIconKind::Proxy,
        TrayMenuIconKind::Clear,
        TrayMenuIconKind::Quit,
    ]
    .map(|kind| tray_menu_png_uri(tone, kind))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct TrayProps {
    pub(crate) controls: Arc<Controls>,
    pub(crate) langs: Signal<Option<Lang>>,
    pub(crate) show_tray: Signal<bool>,
    pub(crate) main_win: Signal<Option<nsh_core::element::desktop::WindowRef>>,
    pub(crate) main_open: Signal<bool>,
    pub(crate) running: Signal<bool>,
    pub(crate) listen: Signal<String>,
    pub(crate) use_system_proxy: Signal<bool>,
    pub(crate) on_clear: Rc<dyn Fn()>,
}

/// Installs the reactive desktop system tray / menu bar icon and lightweight menu.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install_system_tray(props: TrayProps) {
    use nsh_core::element::desktop::{MenuItem, quit, set_tray, tray};

    effect(move || {
        if !props.show_tray.get() {
            set_tray(None);
            return;
        }
        let is_running = props.running.get();
        let labels = tray_menu_labels(ui_lang(props.langs), is_running, &props.listen.get());
        let [show_i, cap_i, proxy_i, clear_i, quit_i] =
            tray_menu_icons(is_running, active_tray_icon_tone());
        let (main_win, main_open) = (props.main_win, props.main_open);
        let (cap_c, proxy_c, clear_cb) = (
            props.controls.clone(),
            props.controls.clone(),
            props.on_clear.clone(),
        );
        let items = [
            MenuItem::new(labels.show_window)
                .icon(show_i)
                .on_select(move || reveal_main_window(main_win, main_open)),
            MenuItem::separator(),
            MenuItem::new(labels.toggle_capture)
                .icon(cap_i)
                .on_select(move || toggle_capture(cap_c.clone())),
            MenuItem::new(labels.system_proxy)
                .icon(proxy_i)
                .checked(props.use_system_proxy.get())
                .on_select(move || toggle_system_proxy(proxy_c.clone())),
            MenuItem::new(labels.clear_traffic)
                .icon(clear_i)
                .on_select(move || {
                    reveal_main_window(main_win, main_open);
                    clear_cb();
                }),
            MenuItem::separator(),
            MenuItem::new(labels.quit).icon(quit_i).on_select(quit),
        ];
        set_tray(
            tray()
                .icon(tray_icon_uri())
                .tooltip(labels.tooltip)
                .menu(items),
        );
    });
    cleanup(|| set_tray(None));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_labels_reflect_capture_state_and_language() {
        let zh_idle = tray_menu_labels(Lang::Zh, false, "");
        assert_eq!(zh_idle.tooltip, "zniff · 已停止");
        assert_eq!(zh_idle.show_window, "显示窗口");
        assert_eq!(zh_idle.toggle_capture, "开始抓包");
        assert_eq!(zh_idle.system_proxy, "系统代理");
        assert_eq!(zh_idle.clear_traffic, "清除抓包记录");
        assert_eq!(zh_idle.quit, "退出 zniff");

        let zh_on = tray_menu_labels(Lang::Zh, true, "127.0.0.1:8877");
        assert_eq!(zh_on.tooltip, "zniff · 抓包中（127.0.0.1:8877）");
        assert_eq!(zh_on.toggle_capture, "停止抓包");

        let en_idle = tray_menu_labels(Lang::En, false, "");
        assert_eq!(en_idle.tooltip, "zniff · Stopped");
        assert_eq!(en_idle.show_window, "Show Window");
        assert_eq!(en_idle.toggle_capture, "Start Capture");
        assert_eq!(en_idle.system_proxy, "System Proxy");
        assert_eq!(en_idle.clear_traffic, "Clear Traffic");
        assert_eq!(en_idle.quit, "Quit zniff");

        let en_on = tray_menu_labels(Lang::En, true, "127.0.0.1:8877");
        assert_eq!(en_on.tooltip, "zniff · Capturing (127.0.0.1:8877)");
        assert_eq!(en_on.toggle_capture, "Stop Capture");
    }

    #[test]
    fn tray_icon_uri_is_embedded_png_data_uri() {
        assert!(TRAY_ICON_PNG.len() < 20_000);
        assert!(TRAY_ICON_PNG.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&TRAY_ICON_PNG[16..20], &64u32.to_be_bytes());
        assert_eq!(&TRAY_ICON_PNG[20..24], &64u32.to_be_bytes());

        let uri = tray_icon_uri();
        assert!(uri.starts_with("data:image/png;base64,"));
        assert!(uri.len() > 64);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tray_menu_icons_are_valid_embedded_png_data_uris() {
        let tones = [
            TrayIconTone::LightMenu,
            TrayIconTone::DarkMenu,
            TrayIconTone::Neutral,
        ];
        for tone in tones {
            let icons_idle = tray_menu_icons(false, tone);
            let icons_running = tray_menu_icons(true, tone);
            assert_eq!(icons_idle[0], icons_running[0]);
            assert_ne!(icons_idle[1], icons_running[1]);
            assert_eq!(icons_idle[2], icons_running[2]);
            assert_eq!(icons_idle[3], icons_running[3]);
            assert_eq!(icons_idle[4], icons_running[4]);

            for uri in icons_idle.iter().chain(icons_running.iter()) {
                assert!(
                    uri.starts_with("data:image/png;base64,"),
                    "expected PNG data URI, got prefix: {}",
                    &uri[..uri.len().min(32)]
                );
                assert!(!uri.contains("image/svg+xml"));

                let payload = uri
                    .strip_prefix("data:image/png;base64,")
                    .expect("PNG data URI prefix");
                let decoded_session =
                    crate::session::base64_decode(payload).expect("valid base64 payload");
                let (mime, decoded_nsh) =
                    nsh_core::image::decode_data_uri(uri).expect("nsh_core decodes data URI");
                assert_eq!(mime, "image/png");
                assert_eq!(decoded_nsh, decoded_session);
                assert!(decoded_nsh.len() >= 33 && decoded_nsh.len() < 4_096);
                assert!(decoded_nsh.starts_with(b"\x89PNG\r\n\x1a\n"));
                assert_eq!(&decoded_nsh[12..16], b"IHDR");
                assert_eq!(&decoded_nsh[16..20], &32u32.to_be_bytes());
                assert_eq!(&decoded_nsh[20..24], &32u32.to_be_bytes());
                assert_eq!(decoded_nsh[24], 8, "expected 8-bit PNG depth");
                assert_eq!(decoded_nsh[25], 6, "expected RGBA PNG color type");
                assert_eq!(
                    nsh_core::image::Natural::of(&decoded_nsh),
                    Some(nsh_core::image::Natural::Pixels(32, 32))
                );
                assert!(!nsh_core::svg::sniff(&decoded_nsh));
            }
        }

        let light = tray_menu_icons(false, TrayIconTone::LightMenu);
        let dark = tray_menu_icons(false, TrayIconTone::DarkMenu);
        let neutral = tray_menu_icons(false, TrayIconTone::Neutral);
        assert_ne!(light, dark);
        assert_ne!(light, neutral);
        assert_ne!(dark, neutral);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tray_icon_tone_matches_platform_and_theme_mode() {
        // macOS status bar menus stay in the OS appearance: follow `dark()` in System mode,
        // and use balanced neutral ink when app theme overrides the OS appearance.
        assert_eq!(
            resolve_tray_icon_tone(true, config::ThemeMode::System, false),
            TrayIconTone::LightMenu
        );
        assert_eq!(
            resolve_tray_icon_tone(true, config::ThemeMode::System, true),
            TrayIconTone::DarkMenu
        );
        assert_eq!(
            resolve_tray_icon_tone(true, config::ThemeMode::Light, false),
            TrayIconTone::Neutral
        );
        assert_eq!(
            resolve_tray_icon_tone(true, config::ThemeMode::Dark, true),
            TrayIconTone::Neutral
        );

        // Non-macOS menus (Windows HMENU) follow the app's resolved `dark()` appearance.
        assert_eq!(
            resolve_tray_icon_tone(false, config::ThemeMode::Light, false),
            TrayIconTone::LightMenu
        );
        assert_eq!(
            resolve_tray_icon_tone(false, config::ThemeMode::Dark, true),
            TrayIconTone::DarkMenu
        );
    }
}
