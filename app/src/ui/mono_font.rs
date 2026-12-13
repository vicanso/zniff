//! UI and monospaced font sets, custom font overrides, and bundled JetBrains Mono NL loading.
//!
//! The NL cut has no ligatures, so `!=`, `->` and `==` stay one column per
//! character in headers, JSON and hex. Regular + Bold cover the family while
//! keeping binary & web font footprint minimal. Native desktop builds inflate
//! zlib-compressed faces embedded by `build.rs`; `wasm32` builds lazily fetch
//! hashed `fonts/*.ttf` assets when bundled mode is active.

#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;

#[cfg(not(target_arch = "wasm32"))]
use flate2::read::ZlibDecoder;

#[allow(unused_imports)]
use super::*;

/// Zlib-compressed JetBrains Mono NL 2.304 faces built by `build.rs`
/// (SIL Open Font License 1.1, `assets/fonts/OFL.txt`).
#[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
const BUNDLED_FACES_ZZ: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/JetBrainsMonoNL-Regular.ttf.zz")),
    include_bytes!(concat!(env!("OUT_DIR"), "/JetBrainsMonoNL-Bold.ttf.zz")),
];

#[cfg(all(not(feature = "desktop"), not(target_arch = "wasm32")))]
const BUNDLED_FACES_ZZ: [&[u8]; 0] = [];

#[cfg(target_arch = "wasm32")]
const WEB_FONT_REL_PATHS: [&str; 2] = [env!("ZNIFF_MONO_REGULAR"), env!("ZNIFF_MONO_BOLD")];

#[cfg(not(target_arch = "wasm32"))]
fn inflate_face(compressed: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(compressed);
    let mut out = Vec::with_capacity(compressed.len() * 2);
    decoder.read_to_end(&mut out)?;
    Ok(out)
}

#[allow(unused_imports)]
pub(crate) use zniff_ui::font::*;

fn spawn_bundled_font_loader(font: MonoFont) {
    #[cfg(not(target_arch = "wasm32"))]
    spawn_detached(async move {
        let mut family = None;
        for compressed in BUNDLED_FACES_ZZ {
            let bytes = match inflate_face(compressed) {
                Ok(bytes) => bytes,
                Err(err) => {
                    log::warn!("解压内置等宽字体失败: {err}");
                    continue;
                }
            };
            match register_font(bytes).await {
                Ok(name) => {
                    family.get_or_insert(name);
                }
                Err(err) => log::warn!("注册内置等宽字体失败: {err}"),
            }
        }
        font.bundled.set(family.map(SharedString::from));
    });
    #[cfg(target_arch = "wasm32")]
    {
        let loading = Rc::new(Cell::new(false));
        let loading_eff = Rc::clone(&loading);
        effect(move || {
            let needs_bundled =
                uses_bundled_mono(font.preset.get(), font.system.get(), &font.mono_font.get());
            if !needs_bundled || font.bundled.get().is_some() || loading_eff.get() {
                return;
            }
            loading_eff.set(true);
            let loading_task = Rc::clone(&loading_eff);
            spawn_detached(async move {
                let mut family = None;
                for rel in WEB_FONT_REL_PATHS {
                    let resp = match fetch(HttpRequest::get(rel)).await {
                        Ok(resp) => resp,
                        Err(err) => {
                            log::warn!("加载内置等宽字体失败 ({rel}): {err}");
                            continue;
                        }
                    };
                    if !resp.ok() {
                        log::warn!("加载内置等宽字体失败 ({rel}): HTTP {}", resp.status());
                        continue;
                    }
                    match register_font(resp.body).await {
                        Ok(name) => {
                            family.get_or_insert(name);
                        }
                        Err(err) => log::warn!("注册内置等宽字体失败 ({rel}): {err}"),
                    }
                }
                if let Some(name) = family {
                    font.bundled.set(Some(SharedString::from(name)));
                } else {
                    loading_task.set(false);
                }
            });
        });
    }
}

pub(crate) fn provide_font_prefs(
    preset: config::FontPreset,
    ui_font: String,
    mono_font: String,
    system: bool,
) -> MonoFont {
    zniff_ui::font::provide_font_prefs_with(
        preset,
        ui_font,
        mono_font,
        system,
        spawn_bundled_font_loader,
    )
}

pub(crate) fn apply_font_preset(controls: &Controls, preset: config::FontPreset) {
    let font = mono_font();
    // Advance revision before dismissing keyboard so a late blur from an active
    // custom-font field cannot overwrite the newly chosen preset.
    font.revision.update(|n| *n += 1);
    dismiss_keyboard();
    let sys = preset == config::FontPreset::System;
    font.preset.set(preset);
    font.ui_font.set(String::new());
    font.mono_font.set(String::new());
    font.system.set(sys);
    save_config_or_notify(controls, PrefName::Font, move |cfg| {
        cfg.font_preset = preset;
        cfg.ui_font.clear();
        cfg.mono_font.clear();
        cfg.system_mono_font = sys;
    });
}

/// Sets or clears the UI font override (`""` follows the selected font set).
pub(crate) fn set_ui_font(controls: &Controls, raw: &str) {
    let cleaned = config::sanitize_font_family(raw);
    let font = mono_font();
    if font.ui_font.get_untracked() == cleaned {
        return;
    }
    font.ui_font.set(cleaned.clone());
    save_config_or_notify(controls, PrefName::Font, move |cfg| {
        cfg.ui_font = cleaned;
    });
}

/// Sets or clears the monospace font override (`""` follows the selected font set).
pub(crate) fn set_mono_font(controls: &Controls, raw: &str) {
    let cleaned = config::sanitize_font_family(raw);
    let font = mono_font();
    if font.mono_font.get_untracked() == cleaned {
        return;
    }
    font.mono_font.set(cleaned.clone());
    let next_sys = effective_system_mono(font.preset.get_untracked(), &cleaned, false);
    font.system.set(next_sys);
    save_config_or_notify(controls, PrefName::Font, move |cfg| {
        cfg.mono_font = cleaned;
        cfg.system_mono_font = next_sys;
    });
}

/// Resets font set and overrides back to `FontPreset::Default`.
pub(crate) fn reset_font_prefs(controls: &Controls) {
    apply_font_preset(controls, config::FontPreset::Default);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
    #[test]
    fn bundled_faces_decompress_to_truetype() {
        for compressed in BUNDLED_FACES_ZZ {
            assert!(
                compressed.len() < 120_000,
                "compressed face should be shrunk: {} bytes",
                compressed.len()
            );
            let face = inflate_face(compressed).expect("valid zlib stream");
            assert!(face.len() > 200_000);
            assert_eq!(&face[..4], &[0, 1, 0, 0]);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn inflate_rejects_corrupt_stream() {
        assert!(inflate_face(b"not-zlib").is_err());
    }
}
